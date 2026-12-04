//! As marcas de exclusão definitiva (F4c, contrato C5): o que foi apagado de
//! vez, em que versão, quando e por quem. Explicam uma ausência sem depender
//! do diário, completam uma recusa e deixam a busca achar um número apagado.
//! Uma marca nunca impede uma criação nem prova sozinha uma perda: uma linha
//! presente, ativa ou na Lixeira, sempre prevalece, e a marca sai.

use crate::intranet::{CabinetSnapshot, PurgeMark};
use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};

/// Retenção, aplicada quando se grava (a cada exclusão; o limite de contagem
/// também na adoção): cortar uma marca só enfraquece mensagens (a marca
/// d'água dos números é à parte).
const KEPT: usize = 10_000;
const KEPT_DAYS: i64 = 400;

/// Os tipos endereçados por identidade e por uid.
const BY_IDENT: &[&str] = &["document", "capture", "task", "attachment", "saiop"];
const BY_UID: &[&str] = &["project", "category", "resource_use"];

/// O que se aceita de um uid e do nome de quem apagou.
const MAX_UID: usize = 64;
const MAX_NAME: usize = 120;

/// A linha da marca está presente aqui (ativa ou na Lixeira).
const PRESENT: &str = "(kind IN ('document','capture','task','attachment','saiop')
        AND EXISTS(SELECT 1 FROM item_ident i WHERE i.kind=purge_marks.kind AND i.ident=purge_marks.key))
    OR (kind='project' AND key IN (SELECT uid FROM projects))
    OR (kind='category' AND key IN (SELECT uid FROM categories))
    OR (kind='resource_use' AND key IN (SELECT uid FROM resource_uses))";

/// Um acervo que ficou num esquema anterior não tem a tabela, ou não tem
/// identidades: não guarda marcas.
fn ready(conn: &Connection) -> Result<bool> {
    Ok(crate::idents::has_idents(conn)?
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('purge_marks'))",
            [],
            |r| r.get(0),
        )?)
}

fn moment(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn insert(conn: &Connection, mark: &PurgeMark) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO purge_marks(kind,key,number,purged_version,purged_at,purged_by)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            mark.kind,
            mark.key,
            mark.number,
            mark.purged_version,
            mark.purged_at,
            mark.purged_by
        ],
    )?;
    Ok(())
}

/// As marcas com mais de [`KEPT_DAYS`] saem quando outra é gravada, e não
/// na adoção: a mesma cópia adotada em dias diferentes dá o mesmo conteúdo.
fn expire(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM purge_marks WHERE coalesce(purged_at,'') < ?1",
        [moment(Utc::now() - chrono::Duration::days(KEPT_DAYS))],
    )?;
    Ok(())
}

/// Nunca mais que [`KEPT`], cortando as mais antigas.
fn trim(conn: &Connection) -> Result<()> {
    conn.execute(
        &format!(
            "DELETE FROM purge_marks WHERE rowid IN
             (SELECT rowid FROM purge_marks ORDER BY purged_at DESC,kind,key LIMIT -1 OFFSET {KEPT})"
        ),
        [],
    )?;
    Ok(())
}

/// Marca o item `id` de `kind` (um tipo por identidade), na transação que o
/// apaga de vez e ANTES de apagar: a identidade, a versão e o número saem
/// com ele. Um documento leva as marcas das tarefas que vão junto.
pub(crate) fn record(tx: &Connection, actor: &str, kind: &str, id: i64) -> Result<()> {
    if !ready(tx)? {
        return Ok(());
    }
    let mut gone = vec![(kind, id)];
    if kind == "document" {
        let tasks: Vec<i64> = tx
            .prepare("SELECT id FROM tasks WHERE document_id=?1")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        gone.extend(tasks.into_iter().map(|task| ("task", task)));
    }
    let at = moment(Utc::now());
    for (kind, id) in gone {
        let Some(key) = crate::idents::ident_of(tx, kind, id)? else {
            continue;
        };
        let version: Option<i64> = tx
            .query_row(
                "SELECT version FROM item_versions WHERE kind=?1 AND item_id=?2",
                params![kind, id],
                |r| r.get(0),
            )
            .optional()?;
        // Só o registro manual guarda o número (decisão 7).
        let number = match kind {
            "document" => crate::storage::manual_number_of(tx, id)?
                .and_then(|number| crate::storage::number_series(&number).map(|_| number)),
            _ => None,
        };
        if let Some(number) = &number {
            crate::storage::raise_manual_number(tx, number)?;
        }
        insert(
            tx,
            &PurgeMark {
                kind: kind.into(),
                key,
                number: number.map(|n| n.trim().to_uppercase()),
                purged_version: version.unwrap_or(0),
                purged_at: at.clone(),
                purged_by: name(actor),
            },
        )?;
    }
    expire(tx)?;
    trim(tx)
}

fn name(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Uma marca lida de outra cópia, conferida: o que o Ponte não escreve não
/// entra, e uma data além de um dia adiante (mais que um relógio adiantado)
/// vale agora, para não ficar para sempre.
fn checked(mark: &PurgeMark, now: DateTime<Utc>) -> Option<PurgeMark> {
    let kind = mark.kind.as_str();
    let key_fits = if BY_IDENT.contains(&kind) {
        mark.key.len() == 32
            && mark
                .key
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    } else {
        BY_UID.contains(&kind)
            && !mark.key.is_empty()
            && mark.key.len() <= MAX_UID
            && mark.key.chars().all(|c| c.is_ascii_graphic())
    };
    if !key_fits || mark.purged_version < 0 {
        return None;
    }
    let at = DateTime::parse_from_rfc3339(&mark.purged_at).ok()?;
    let number = mark
        .number
        .as_deref()
        .filter(|n| kind == "document" && crate::storage::number_series(n).is_some())
        .map(|n| n.trim().to_uppercase());
    Some(PurgeMark {
        kind: mark.kind.clone(),
        key: mark.key.clone(),
        number,
        purged_version: mark.purged_version,
        purged_at: moment(match at.with_timezone(&Utc) {
            at if at > now + chrono::Duration::days(1) => now,
            at => at,
        }),
        purged_by: name(&mark.purged_by),
    })
}

/// As marcas que este acervo publica: nenhuma de item presente.
pub(crate) fn export(conn: &Connection) -> Result<Vec<PurgeMark>> {
    if !ready(conn)? {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(&format!(
        "SELECT kind,key,number,purged_version,coalesce(purged_at,''),coalesce(purged_by,'')
         FROM purge_marks WHERE NOT ({PRESENT}) ORDER BY kind,key"
    ))?;
    let rows = statement.query_map([], |r| {
        Ok(PurgeMark {
            kind: r.get(0)?,
            key: r.get(1)?,
            number: r.get(2)?,
            purged_version: r.get(3)?,
            purged_at: r.get(4)?,
            purged_by: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Se a adoção de `snapshot` fica no mesmo quadro (época) deste acervo; lido
/// antes de substituir qualquer coisa. Uma cópia sem identidades não troca.
pub(crate) fn same_epoch(conn: &Connection, snapshot: &CabinetSnapshot) -> Result<bool> {
    if snapshot.ident_epoch.is_empty() || !crate::idents::has_idents(conn)? {
        return Ok(true);
    }
    Ok(crate::idents::origin(conn)?.2.as_deref() == Some(snapshot.ident_epoch.as_str()))
}

/// No fim da adoção, já com as linhas e as identidades da cópia: as marcas
/// dela entram (noutra época, no lugar das daqui; na mesma, unidas, valendo a
/// da cópia), e toda marca de item presente sai.
pub(crate) fn adopt(tx: &Connection, snapshot: &CabinetSnapshot, same_epoch: bool) -> Result<()> {
    if !ready(tx)? {
        return Ok(());
    }
    if !same_epoch {
        tx.execute("DELETE FROM purge_marks", [])?;
    }
    let now = Utc::now();
    let mut marks: Vec<PurgeMark> = snapshot
        .purged
        .iter()
        .filter_map(|mark| checked(mark, now))
        .collect();
    marks.sort_by(|a, b| b.purged_at.cmp(&a.purged_at));
    marks.truncate(KEPT);
    for mark in &marks {
        insert(tx, mark)?;
    }
    tx.execute(&format!("DELETE FROM purge_marks WHERE {PRESENT}"), [])?;
    trim(tx)
}

/// "apagado de vez em 12/11/2026 por CARLO".
fn words(at: &str, by: &str) -> String {
    let day = DateTime::parse_from_rfc3339(at).map_or_else(
        |_| String::new(),
        |at| {
            format!(
                " em {}",
                at.with_timezone(&chrono::Local).format("%d/%m/%Y")
            )
        },
    );
    let who = match by.trim() {
        "" => String::new(),
        by => format!(" por {by}"),
    };
    format!("apagado de vez{day}{who}")
}

/// O que a marca de (`kind`, `key`) diz, quando há uma.
pub(crate) fn told(conn: &Connection, kind: &str, key: &str) -> Result<Option<String>> {
    if !ready(conn)? {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT coalesce(purged_at,''),coalesce(purged_by,'') FROM purge_marks WHERE kind=?1 AND key=?2",
            [kind, key],
            |r| Ok(words(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?)),
        )
        .optional()?)
}

/// A recusa de uma edição cujo registro, de identidade `key`, não se acha:
/// com a marca, diz que foi apagado de vez. `replayed`: a recusa vira um
/// aviso, que guarda o texto.
pub(crate) fn refusal(conn: &Connection, key: Option<&str>, replayed: bool) -> Result<String> {
    let told = match key {
        Some(key) => told(conn, "document", key)?,
        None => None,
    };
    Ok(match told {
        Some(told) => format!(
            "O registro desta edição foi {told}. A edição não foi gravada{}.",
            if replayed {
                "; o texto está guardado neste aviso"
            } else {
                ""
            }
        ),
        None => crate::idrefs::TARGET_GONE.to_owned(),
    })
}

/// "MANUAL-2026/0005 — apagado de vez em 12/11/2026", das marcas cujo número
/// contém a busca (com algum algarismo), as mais recentes primeiro. Um número
/// que um registro daqui tem não aparece: a linha presente prevalece.
pub(crate) fn numbers(conn: &Connection, query: &str) -> Result<Vec<String>> {
    let query = query.trim().to_uppercase();
    if !query.bytes().any(|b| b.is_ascii_digit()) || !ready(conn)? {
        return Ok(Vec::new());
    }
    let found: Vec<(String, String)> = conn
        .prepare(&format!(
            "SELECT number,coalesce(purged_at,'') FROM purge_marks
             WHERE number IS NOT NULL AND instr(number,?1)>0 AND NOT ({PRESENT})
             ORDER BY purged_at DESC,number"
        ))?
        .query_map([&query], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (number, at) in found {
        if crate::storage::doc_by_number(conn, &number)?.is_none() {
            out.push(format!("{number} — {}", words(&at, "")));
        }
    }
    Ok(out)
}
