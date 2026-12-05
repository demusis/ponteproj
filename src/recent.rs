//! P6a (`desenho-fechamento-v4.md` §5): "Alterações recentes". Uma lista local
//! do que chegou nas últimas sincronizações: o quê, por quem e quando. Não há
//! dado novo no arquivo: na transação da adoção compara-se o que este acervo
//! tinha (`item_versions`, a Lixeira) com o que ficou. É cache de exibição,
//! como `draft_conferences`: fora do retrato e fora do inventário.
//!
//! O autor de uma remoção só vem de uma prova (a marca de exclusão definitiva
//! da F4c, com a mesma chave e a versão que este acervo tinha ou uma maior);
//! sem prova a linha diz que o item não está mais no acervo, sem autor, nunca
//! o de quem o editou por último. Uma falha da montagem desfaz só o
//! `SAVEPOINT recentes` e a adoção conclui.

use crate::intranet::{CabinetSnapshot, VersionMeta};
use crate::protection::{seal, unseal};
use crate::storage::Store;
use anyhow::Result;
use chrono::{DateTime, Duration, Local, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const RECENT_ARRIVALS_SQL: &str = "CREATE TABLE IF NOT EXISTS recent_arrivals(id INTEGER PRIMARY KEY, arrived_at TEXT NOT NULL, revision INTEGER NOT NULL, kind TEXT NOT NULL, key TEXT NOT NULL, version INTEGER NOT NULL, event TEXT NOT NULL, payload BLOB NOT NULL, UNIQUE(kind,key,version,event));";

/// O que o relatório diz quando a montagem falhou.
pub(crate) const FAILED: &str =
    "A lista de alterações recentes não pôde ser atualizada nesta sincronização.";

/// Retenção: 30 dias ou 1.000 linhas.
pub(crate) const KEPT_ROWS: i64 = 1000;
const KEPT_DAYS: i64 = 30;

/// O que a lista acompanha: os registros e as tarefas, por identidade, e os
/// projetos e as categorias, por uid.
const BY_IDENT: &[(&str, &str)] = &[("document", "documents"), ("task", "tasks")];
const BY_UID: &[(&str, &str)] = &[("project", "projects"), ("category", "categories")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    New,
    Changed,
    Trashed,
    /// Saiu, com a marca de exclusão definitiva como prova do autor.
    Purged,
    /// Saiu, sem prova de quem o tirou.
    Gone,
    /// A época mudou: uma linha só.
    Epoch,
}

impl Event {
    pub fn key(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Changed => "changed",
            Self::Trashed => "trashed",
            Self::Purged => "purged",
            Self::Gone => "gone",
            Self::Epoch => "epoch",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        [
            Self::New,
            Self::Changed,
            Self::Trashed,
            Self::Purged,
            Self::Gone,
            Self::Epoch,
        ]
        .into_iter()
        .find(|e| e.key() == key)
    }
}

/// O que se guarda selado de cada linha.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Payload {
    label: String,
    by: String,
    at: String,
}

/// Uma linha da lista, como o celular (P6b) e o computador a leem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub id: i64,
    pub arrived_at: String,
    pub revision: i64,
    pub kind: String,
    /// A identidade do item (a chave que acha o item aqui, quando existe).
    pub key: String,
    pub event: Event,
    pub label: String,
    pub by: String,
    pub at: String,
}

fn moment(value: &str) -> String {
    DateTime::parse_from_rfc3339(value.trim()).map_or_else(
        |_| String::new(),
        |at| at.with_timezone(&Local).format("%d/%m %H:%M").to_string(),
    )
}

impl Arrival {
    /// A linha como a pessoa a lê: "Tarefa “X” · novo · por ANA · 28/11 14:32".
    pub fn words(&self) -> String {
        let what = match self.event {
            Event::New => "novo",
            Event::Changed => "alterado",
            Event::Trashed => "movido para a Lixeira",
            Event::Purged => "apagado de vez",
            Event::Gone => return format!("{} · não está mais no acervo", self.label),
            Event::Epoch => return self.label.clone(),
        };
        let mut line = format!("{} · {what}", self.label);
        if !self.by.trim().is_empty() {
            line.push_str(&format!(" · por {}", self.by.trim()));
        }
        let when = moment(&self.at);
        if !when.is_empty() {
            line.push_str(&format!(" · {when}"));
        }
        line
    }
}

/// O que a adoção fez com a lista, para o relatório.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Outcome {
    pub added: usize,
    pub failed: bool,
}

impl Outcome {
    /// "12 alterações chegaram de outros aparelhos", ou nada.
    pub(crate) fn sentence(self) -> Option<String> {
        (self.added > 0).then(|| {
            if self.added == 1 {
                "1 alteração chegou de outros aparelhos".to_owned()
            } else {
                format!("{} alterações chegaram de outros aparelhos", self.added)
            }
        })
    }
}

// ---------------------------------------------------------------- state --

struct Seen {
    row: i64,
    /// A chave do item em `item_versions`.
    vid: i64,
    version: i64,
    trashed: bool,
}

type Key = (String, String);
type State = BTreeMap<Key, Seen>;

/// Cada item acompanhado, com a versão dele e se está na Lixeira. Só números:
/// os metadados e o rótulo se leem depois, só do que vai para a lista.
fn read_state(conn: &Connection) -> Result<State> {
    let mut out = State::new();
    if !crate::idents::has_idents(conn)? {
        return Ok(out);
    }
    let mut versions =
        conn.prepare("SELECT version FROM item_versions WHERE kind=?1 AND item_id=?2")?;
    let mut version = |kind: &str, vid: i64| -> Result<i64> {
        Ok(versions
            .query_row(params![kind, vid], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    };
    for (kind, table) in BY_IDENT {
        let mut statement = conn.prepare(&format!(
            "SELECT t.id,i.ident,EXISTS(SELECT 1 FROM trash r WHERE r.kind=?1 AND r.item_id=t.id)
             FROM {table} t JOIN item_ident i ON i.kind=?1 AND i.row_id=t.id"
        ))?;
        let rows = statement
            .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String, bool)>>>()?;
        for (row, ident, trashed) in rows {
            let seen = Seen {
                row,
                vid: row,
                version: version(kind, row)?,
                trashed,
            };
            out.insert(((*kind).to_owned(), ident), seen);
        }
    }
    for (kind, table) in BY_UID {
        let mut statement = conn.prepare(&format!(
            "SELECT t.id,t.uid,EXISTS(SELECT 1 FROM trash r WHERE r.kind=?1 AND r.uid=t.uid) FROM {table} t"
        ))?;
        let rows = statement
            .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<(i64, String, bool)>>>()?;
        for (row, uid, trashed) in rows {
            let vid = crate::work_templates::version_key(&uid);
            let seen = Seen {
                row,
                vid,
                version: version(kind, vid)?,
                trashed,
            };
            out.insert(((*kind).to_owned(), uid), seen);
        }
    }
    Ok(out)
}

/// Quem e quando da versão de um item, lido só para o que vai à lista; uma
/// linha ilegível não tem linha na lista.
fn meta(conn: &Connection, kind: &str, vid: i64) -> Option<VersionMeta> {
    crate::intranet::read_version_tx(conn, kind, vid).ok()
}

fn named<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    row: i64,
    name: impl Fn(T) -> String,
) -> Option<String> {
    let blob: Vec<u8> = conn.query_row(sql, [row], |r| r.get(0)).ok()?;
    Some(name(serde_json::from_slice(&unseal(&blob).ok()?).ok()?))
}

/// O rótulo do item daqui: o número e o título que este acervo mostra,
/// nunca o número da linha.
fn label(conn: &Connection, kind: &str, row: i64) -> Option<String> {
    match kind {
        "task" => named(
            conn,
            "SELECT payload FROM tasks WHERE id=?1",
            row,
            |t: crate::tasks::Task| format!("Tarefa “{}”", t.title.trim()),
        ),
        "project" => named(
            conn,
            "SELECT payload FROM projects WHERE id=?1",
            row,
            |p: crate::projects::Project| format!("Projeto “{}”", p.name.trim()),
        ),
        "category" => named(
            conn,
            "SELECT payload FROM categories WHERE id=?1",
            row,
            |c: crate::categories::Category| format!("Categoria “{}”", c.name.trim()),
        ),
        _ => named(
            conn,
            "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",
            row,
            |c: crate::model::Capture| {
                let what = if c.is_manual() {
                    "Registro manual"
                } else {
                    "Documento"
                };
                let title = c.title.trim();
                if title.is_empty() {
                    format!("{what} {}", c.document_number)
                } else {
                    format!("{what} {} — “{title}”", c.document_number)
                }
            },
        ),
    }
}

// ------------------------------------------------------------ adoption --

/// O que esta adoção deve a este computador: o que a alteração que ele acabou
/// de enviar ao principal fez voltar no retrato (`since`: de antes do envio),
/// ou o que a fila dele deixou aqui sem ter chegado (`queued`). Não é chegada.
#[derive(Clone, Debug)]
pub(crate) struct Own {
    pub by: String,
    pub since: String,
    pub queued: bool,
}

impl Own {
    /// Esta versão é do que este computador enviou agora (o autor pode ser
    /// vazio: as tarefas que o Ponte cria sozinho).
    fn made(&self, by: &str, at: &str) -> bool {
        if self.since.is_empty() {
            return false;
        }
        // The tasks the Ponte makes by itself carry no author and no date.
        if by.trim().is_empty() {
            return at.is_empty() || at >= self.since.as_str();
        }
        at >= self.since.as_str() && by.trim().eq_ignore_ascii_case(self.by.trim())
    }
}

/// O que este acervo tinha antes da adoção.
pub(crate) struct Before {
    state: State,
    /// Os itens que a cópia não tem, lidos antes de saírem: rótulo e versão.
    leaving: BTreeMap<Key, (String, VersionMeta)>,
    epoch_changed: bool,
}

/// Lê o estado antes de qualquer coisa sair. `None`: nada se compara, porque
/// a cópia não diz as identidades dos itens (formato 8) ou este acervo não tem
/// o que comparar (nenhum item com identidade: o principal acabou de passar a
/// mandá-las, ou o acervo nasceu agora).
pub(crate) fn before(
    conn: &Connection,
    snapshot: &CabinetSnapshot,
    same_epoch: bool,
) -> Result<Option<Before>> {
    if snapshot.idents.is_empty() {
        return Ok(None);
    }
    let state = read_state(conn)?;
    // Without a document or a task that has an identity there is nothing to
    // compare (a project or a category alone is not enough).
    if !state
        .keys()
        .any(|(kind, _)| kind == "document" || kind == "task")
    {
        return Ok(None);
    }
    let idents: BTreeSet<(&str, &str)> = snapshot
        .idents
        .iter()
        .map(|crate::idents::IdentRow(kind, _, ident)| (kind.as_str(), ident.as_str()))
        .collect();
    // Uma cópia de antes dos projetos e das categorias não fala deles.
    let projects: BTreeSet<&str> = snapshot.projects.iter().map(|p| p.uid.as_str()).collect();
    let categories: BTreeSet<&str> = snapshot.categories.iter().map(|c| c.uid.as_str()).collect();
    let held = |kind: &str, key: &str| match kind {
        "project" => {
            snapshot.schema_version < crate::intranet::PROJECTS_SCHEMA || projects.contains(key)
        }
        "category" => {
            snapshot.schema_version < crate::intranet::CATEGORIES_SCHEMA || categories.contains(key)
        }
        _ => idents.contains(&(kind, key)),
    };
    let mut leaving = BTreeMap::new();
    if same_epoch {
        for ((kind, key), seen) in &state {
            if held(kind, key) {
                continue;
            }
            if let (Some(text), Some(m)) = (label(conn, kind, seen.row), meta(conn, kind, seen.vid))
            {
                leaving.insert((kind.clone(), key.clone()), (text, m));
            }
        }
    }
    Ok(Some(Before {
        epoch_changed: !same_epoch,
        state,
        leaving,
    }))
}

fn insert(
    tx: &Connection,
    revision: i64,
    (kind, key, version): (&str, &str, i64),
    event: Event,
    payload: &Payload,
) -> Result<usize> {
    Ok(tx.execute(
        "INSERT OR IGNORE INTO recent_arrivals(arrived_at,revision,kind,key,version,event,payload) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            revision,
            kind,
            key,
            version,
            event.key(),
            seal(&serde_json::to_vec(payload)?)?
        ],
    )?)
}

/// A marca de exclusão definitiva do item que prova quem o apagou: a mesma
/// chave, de uma versão que este acervo tinha ou maior.
fn proof(tx: &Connection, kind: &str, key: &str, held: i64) -> Option<(String, String)> {
    tx.query_row(
        "SELECT coalesce(purged_by,''),coalesce(purged_at,'') FROM purge_marks WHERE kind=?1 AND key=?2 AND purged_version>=?3",
        params![kind, key, held],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|(by, _)| !by.trim().is_empty())
}

fn build(
    tx: &Connection,
    before: Before,
    snapshot: &CabinetSnapshot,
    own: Option<&Own>,
) -> Result<usize> {
    tx.execute_batch(RECENT_ARRIVALS_SQL)?;
    let revision = snapshot.revision;
    if before.epoch_changed {
        // A lista recomeça aqui.
        tx.execute("DELETE FROM recent_arrivals", [])?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let line = format!(
            "O acervo da pasta foi substituído por outro (época nova) em {}; a lista recomeça a partir daqui.",
            moment(&now)
        );
        insert(
            tx,
            revision,
            ("epoch", &snapshot.ident_epoch, revision),
            Event::Epoch,
            &Payload {
                label: line,
                by: String::new(),
                at: now,
            },
        )?;
        return Ok(0);
    }
    let after = read_state(tx)?;
    // Só o que muda tem linha, e no máximo o que a lista guarda: o resto nem
    // é lido.
    let mut changes = Vec::new();
    for (key, seen) in &after {
        let event = match before.state.get(key) {
            None => Event::New,
            Some(old) if seen.trashed && !old.trashed && seen.version > old.version => {
                Event::Trashed
            }
            Some(old) if seen.version > old.version => Event::Changed,
            Some(_) => continue,
        };
        changes.push((key, seen, event));
    }
    changes.truncate(KEPT_ROWS as usize);
    let mut added = 0;
    for (key, seen, event) in changes {
        let (Some(text), Some(m)) = (label(tx, &key.0, seen.row), meta(tx, &key.0, seen.vid))
        else {
            continue;
        };
        if own.is_some_and(|own| own.made(&m.updated_by, &m.updated_at)) {
            continue;
        }
        added += insert(
            tx,
            revision,
            (&key.0, &key.1, seen.version),
            event,
            &Payload {
                label: text,
                by: m.updated_by,
                at: m.updated_at,
            },
        )?;
        #[cfg(any(test, feature = "test-support"))]
        if crate::idents::hooks::FAIL_ARRIVALS.with(|c| c.replace(false)) {
            anyhow::bail!("falha injetada na lista de alterações recentes (teste)");
        }
    }
    for (key, old) in &before.state {
        let Some((text, held)) = before.leaving.get(key).filter(|_| !after.contains_key(key))
        else {
            continue;
        };
        let (event, by, at) = match proof(tx, &key.0, &key.1, old.version) {
            Some((by, at)) => (Event::Purged, by, at),
            None => (Event::Gone, String::new(), String::new()),
        };
        let mine = own.is_some_and(|own| match event {
            Event::Purged => own.made(&by, &at),
            _ => own.queued && held.updated_by.trim().eq_ignore_ascii_case(own.by.trim()),
        });
        if mine || added >= KEPT_ROWS as usize {
            continue;
        }
        added += insert(
            tx,
            revision,
            (&key.0, &key.1, old.version),
            event,
            &Payload {
                label: text.clone(),
                by,
                at,
            },
        )?;
    }
    let cutoff =
        (Utc::now() - Duration::days(KEPT_DAYS)).to_rfc3339_opts(SecondsFormat::Millis, true);
    tx.execute("DELETE FROM recent_arrivals WHERE arrived_at<?1", [cutoff])?;
    tx.execute(
        "DELETE FROM recent_arrivals WHERE id NOT IN (SELECT id FROM recent_arrivals ORDER BY id DESC LIMIT ?1)",
        [KEPT_ROWS],
    )?;
    Ok(added)
}

/// Monta a lista dentro de um `SAVEPOINT recentes` da transação da adoção:
/// uma falha em qualquer passo desfaz só ele, e a adoção continua.
pub(crate) fn finish(
    tx: &Connection,
    before: Option<Result<Option<Before>>>,
    snapshot: &CabinetSnapshot,
    own: Option<&Own>,
) -> Outcome {
    let failed = Outcome {
        added: 0,
        failed: true,
    };
    let before = match before {
        None | Some(Ok(None)) => return Outcome::default(),
        Some(Err(_)) => return failed,
        Some(Ok(Some(before))) => before,
    };
    if tx.execute_batch("SAVEPOINT recentes").is_err() {
        return failed;
    }
    match build(tx, before, snapshot, own) {
        Ok(added) if tx.execute_batch("RELEASE recentes").is_ok() => Outcome {
            added,
            failed: false,
        },
        _ => {
            let _ = tx.execute_batch("ROLLBACK TO recentes; RELEASE recentes");
            failed
        }
    }
}

// -------------------------------------------------------------- reading --

impl Store {
    /// As linhas da lista, as mais novas primeiro; uma linha ilegível é
    /// pulada. Um acervo sem a tabela não tem lista.
    pub fn recent_arrivals(&self, limit: usize) -> Result<Vec<Arrival>> {
        let has: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('recent_arrivals'))",
            [],
            |r| r.get(0),
        )?;
        if !has {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            "SELECT id,arrived_at,revision,kind,key,event,payload FROM recent_arrivals ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Vec<u8>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, arrived_at, revision, kind, key, event, blob) = row?;
            let (Some(event), Ok(plain)) = (Event::from_key(&event), unseal(&blob)) else {
                continue;
            };
            let Ok(payload) = serde_json::from_slice::<Payload>(&plain) else {
                continue;
            };
            out.push(Arrival {
                id,
                arrived_at,
                revision,
                kind,
                key,
                event,
                label: payload.label,
                by: payload.by,
                at: payload.at,
            });
        }
        Ok(out)
    }

    /// O número do item de uma linha neste acervo, quando ele existe (para
    /// "Abrir").
    pub fn recent_arrival_row(&self, arrival: &Arrival) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT row_id FROM item_ident i WHERE kind=?1 AND ident=?2
                 AND NOT EXISTS(SELECT 1 FROM trash t WHERE t.kind=i.kind AND t.item_id=i.row_id)",
                [&arrival.kind, &arrival.key],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }
}
