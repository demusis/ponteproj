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

/// O que a lista acompanha: os registros e as tarefas, por identidade.
const TRACKED: &[(&str, &str)] = &[("document", "documents"), ("task", "tasks")];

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
    fn key(self) -> &'static str {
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
    version: VersionMeta,
    trashed: bool,
}

type Key = (String, String);
type State = BTreeMap<Key, Seen>;

/// Cada item acompanhado, com a versão dele e se está na Lixeira. Só números e
/// metadados de versão: o rótulo se lê depois, só do que vai para a lista.
fn read_state(conn: &Connection) -> Result<State> {
    let mut out = State::new();
    if !crate::idents::has_idents(conn)? {
        return Ok(out);
    }
    for (kind, table) in TRACKED {
        let mut statement = conn.prepare(&format!(
            "SELECT t.id,i.ident,v.version,v.payload,
                    EXISTS(SELECT 1 FROM trash r WHERE r.kind=?1 AND r.item_id=t.id)
             FROM {table} t
             JOIN item_ident i ON i.kind=?1 AND i.row_id=t.id
             LEFT JOIN item_versions v ON v.kind=?1 AND v.item_id=t.id"
        ))?;
        let rows = statement.query_map([kind], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<Vec<u8>>>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (row, ident, version, payload, trashed) = row?;
            // Uma linha ilegível é pulada.
            let mut meta = match payload.as_deref().map(unseal) {
                Some(Ok(plain)) => match serde_json::from_slice::<VersionMeta>(&plain) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                },
                Some(Err(_)) => continue,
                None => VersionMeta::default(),
            };
            meta.version = version.unwrap_or(0);
            out.insert(
                ((*kind).to_owned(), ident),
                Seen {
                    row,
                    version: meta,
                    trashed,
                },
            );
        }
    }
    Ok(out)
}

/// O rótulo do item daqui: o número e o título que este acervo mostra,
/// nunca o número da linha.
fn label(conn: &Connection, kind: &str, row: i64) -> Option<String> {
    if kind == "task" {
        let blob: Vec<u8> = conn
            .query_row("SELECT payload FROM tasks WHERE id=?1", [row], |r| r.get(0))
            .ok()?;
        let task: crate::tasks::Task = serde_json::from_slice(&unseal(&blob).ok()?).ok()?;
        return Some(format!("Tarefa “{}”", task.title.trim()));
    }
    let blob: Vec<u8> = conn
        .query_row(
            "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",
            [row],
            |r| r.get(0),
        )
        .ok()?;
    let capture: crate::model::Capture = serde_json::from_slice(&unseal(&blob).ok()?).ok()?;
    let what = if capture.is_manual() {
        "Registro manual"
    } else {
        "Documento"
    };
    let title = capture.title.trim();
    Some(if title.is_empty() {
        format!("{what} {}", capture.document_number)
    } else {
        format!("{what} {} — “{title}”", capture.document_number)
    })
}

// ------------------------------------------------------------ adoption --

/// O que este acervo tinha antes da adoção.
pub(crate) struct Before {
    state: State,
    /// Os rótulos dos itens que a cópia não tem (lidos antes de saírem).
    leaving: BTreeMap<Key, String>,
    epoch_changed: bool,
}

/// Whether this computer never adopted a copy (its configuration says no
/// revision was ever taken).
fn never_synced(conn: &Connection) -> bool {
    conn.query_row("SELECT payload FROM intranet_config WHERE id=1", [], |r| {
        r.get::<_, Vec<u8>>(0)
    })
    .optional()
    .ok()
    .flatten()
    .and_then(|blob| {
        serde_json::from_slice::<crate::intranet::IntranetConfig>(&unseal(&blob).ok()?).ok()
    })
    .is_some_and(|cfg| cfg.synced_revision == 0)
}

/// Lê o estado antes de qualquer coisa sair. `None`: a cópia não diz as
/// identidades dos itens (uma cópia do formato 8), e então nada se compara.
pub(crate) fn before(
    conn: &Connection,
    snapshot: &CabinetSnapshot,
    same_epoch: bool,
) -> Result<Option<Before>> {
    if snapshot.idents.is_empty() {
        return Ok(None);
    }
    let state = read_state(conn)?;
    // The first exchange of a computer with nothing to compare (its library
    // was born empty): everything that arrives is not a change, it is the
    // library.
    if state.is_empty() && never_synced(conn) {
        return Ok(None);
    }
    let held: BTreeSet<(&str, &str)> = snapshot
        .idents
        .iter()
        .map(|crate::idents::IdentRow(kind, _, ident)| (kind.as_str(), ident.as_str()))
        .collect();
    let mut leaving = BTreeMap::new();
    if same_epoch {
        for ((kind, ident), seen) in &state {
            if !held.contains(&(kind.as_str(), ident.as_str())) {
                if let Some(text) = label(conn, kind, seen.row) {
                    leaving.insert((kind.clone(), ident.clone()), text);
                }
            }
        }
    }
    Ok(Some(Before {
        epoch_changed: !same_epoch && !state.is_empty(),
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

fn build(tx: &Connection, before: Before, snapshot: &CabinetSnapshot) -> Result<usize> {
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
    let mut added = 0;
    for (key, seen) in &after {
        let event = match before.state.get(key) {
            None => Event::New,
            Some(old)
                if seen.trashed && !old.trashed && seen.version.version > old.version.version =>
            {
                Event::Trashed
            }
            Some(old) if seen.version.version > old.version.version => Event::Changed,
            Some(_) => continue,
        };
        let Some(text) = label(tx, &key.0, seen.row) else {
            continue;
        };
        added += insert(
            tx,
            revision,
            (&key.0, &key.1, seen.version.version),
            event,
            &Payload {
                label: text,
                by: seen.version.updated_by.clone(),
                at: seen.version.updated_at.clone(),
            },
        )?;
        #[cfg(any(test, feature = "test-support"))]
        if crate::idents::hooks::FAIL_ARRIVALS.with(|c| c.replace(false)) {
            anyhow::bail!("falha injetada na lista de alterações recentes (teste)");
        }
    }
    for (key, old) in &before.state {
        let Some(text) = before.leaving.get(key).filter(|_| !after.contains_key(key)) else {
            continue;
        };
        let (event, by, at) = match proof(tx, &key.0, &key.1, old.version.version) {
            Some((by, at)) => (Event::Purged, by, at),
            None => (Event::Gone, String::new(), String::new()),
        };
        added += insert(
            tx,
            revision,
            (&key.0, &key.1, old.version.version),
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
    match build(tx, before, snapshot) {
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
