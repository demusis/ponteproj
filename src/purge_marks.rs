//! As marcas de exclusão definitiva (F4c, contrato C5): o que foi apagado de
//! vez, em que versão, quando e por quem. Explicam uma ausência sem depender
//! do diário, completam uma recusa e deixam a busca achar um número apagado.
//! Uma marca nunca impede uma criação nem prova sozinha uma perda: uma linha
//! presente, ativa ou na Lixeira, sempre prevalece, e a marca sai.

use crate::intranet::{read_version_tx, CabinetSnapshot, PurgeMark, PurgeSeen, VersionMeta};
use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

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

/// Nenhum item chega a esta versão (uma por alteração): uma marca acima
/// disso não é do Ponte.
const MAX_VERSION: i64 = 1_000_000_000;

/// O que uma marca guarda do que viu: as partes de um registro (acima disso
/// ela não cobre nenhuma) e, somadas todas as marcas, os bytes (as mais
/// antigas ficam sem o que viram).
const MAX_PARTS: usize = 1024;
const MAX_AUTHOR_BYTES: usize = 256;
const SEEN_BYTES: i64 = 4 * 1024 * 1024;

/// Quantas marcas a busca olha.
const SEARCHED: usize = 50;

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

// -------------------------------------------------- the state of a record --

/// O estado de um item num acervo ou numa cópia: a versão dele e um resumo
/// de cada parte do registro.
#[derive(Default)]
pub(crate) struct Held {
    meta: VersionMeta,
    parts: BTreeSet<String>,
}

/// Uma linha filha: o tipo, a linha, a identidade (ou o uid).
type Part = (String, i64, String);

/// As versões que cada tipo de linha filha tem, pelo número da linha.
fn versions_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "capture" => &["capture"],
        "draft" => &["draft"],
        "analysis" => &["analysis"],
        "file" => &["page_text"],
        "link" => &["document_link"],
        "attachment" => &["attachment", "attachment_text"],
        _ => &[],
    }
}

fn digest(parts: &[&str]) -> String {
    let hash = Sha256::digest(parts.join("\0").as_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// O mesmo resumo, seja de onde se leia: só identidades, versões, datas e
/// autores, nunca os números das linhas.
fn gather(
    kind: &str,
    row: i64,
    uid: &str,
    rows: &[Part],
    mut meta: impl FnMut(&str, i64) -> Result<Option<VersionMeta>>,
) -> Result<Held> {
    let own = if BY_UID.contains(&kind) {
        crate::work_templates::version_key(uid)
    } else {
        row
    };
    let mut held = Held {
        meta: meta(kind, own)?.unwrap_or_default(),
        parts: BTreeSet::new(),
    };
    let mut versions: Vec<(&str, i64, &str)> = Vec::new();
    if kind == "document" {
        versions.extend([("note", row, ""), ("work_context", row, "")]);
    }
    for (part, id, ident) in rows {
        held.parts.insert(digest(&[part, ident]));
        versions.extend(versions_of(part).iter().map(|v| (*v, *id, ident.as_str())));
    }
    for (version, id, ident) in versions {
        if let Some(m) = meta(version, id)? {
            held.parts.insert(digest(&[
                version,
                ident,
                &m.version.to_string(),
                &m.updated_at,
                &m.updated_by,
            ]));
        }
    }
    Ok(held)
}

/// O estado do item `row` (ou `uid`) neste acervo.
pub(crate) fn held_here(conn: &Connection, kind: &str, row: i64, uid: &str) -> Result<Held> {
    let rows = match kind {
        "document" => {
            "SELECT 'capture' AS kind,id FROM captures WHERE document_id=?1
             UNION ALL SELECT 'note',id FROM notes WHERE document_id=?1
             UNION ALL SELECT 'draft',id FROM drafts WHERE document_id=?1
             UNION ALL SELECT 'analysis',id FROM analyses WHERE document_id=?1
             UNION ALL SELECT 'file',f.id FROM files f JOIN captures c ON c.id=f.capture_id WHERE c.document_id=?1
             UNION ALL SELECT 'link',id FROM document_links WHERE source_id=?1 OR target_id=?1
             UNION ALL SELECT 'attachment',id FROM attachments WHERE owner_kind='document' AND owner_id=?1"
        }
        "task" => "SELECT 'attachment' AS kind,id FROM attachments WHERE owner_kind='task' AND owner_id=?1",
        "saiop" => "SELECT 'attachment' AS kind,id FROM attachments WHERE owner_kind='saiop' AND owner_id=?1",
        _ => "SELECT '' AS kind,0 AS id WHERE ?1 IS NULL",
    };
    let mut parts: Vec<Part> = conn
        .prepare(&format!(
            "SELECT k.kind,k.id,coalesce(i.ident,'') FROM ({rows}) k
             LEFT JOIN item_ident i ON i.kind=k.kind AND i.row_id=k.id"
        ))?
        .query_map([row], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if kind == "document" {
        let generations: Vec<Part> = conn
            .prepare("SELECT uid FROM draft_generations WHERE document_id=?1")?
            .query_map([row], |r| Ok(("generation".to_owned(), 0, r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?;
        parts.extend(generations);
    }
    gather(kind, row, uid, &parts, |kind, id| {
        let meta = read_version_tx(conn, kind, id)?;
        Ok((meta.version != 0).then_some(meta))
    })
}

/// O estado de cada item (tipo, linha, uid) numa cópia.
pub(crate) fn held_in_snapshot(
    s: &CabinetSnapshot,
    items: &[(&str, i64, &str)],
) -> Result<Vec<Held>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let idents: BTreeMap<(&str, i64), &str> = s
        .idents
        .iter()
        .map(|crate::idents::IdentRow(k, row, i)| ((k.as_str(), *row), i.as_str()))
        .collect();
    let mut rows: BTreeMap<(&str, i64), Vec<Part>> = BTreeMap::new();
    let mut add = |owner: &'static str, of: i64, kind: &str, id: i64| {
        let ident = idents.get(&(kind, id)).copied().unwrap_or_default();
        rows.entry((owner, of))
            .or_default()
            .push((kind.to_owned(), id, ident.to_owned()));
    };
    let mut document_of = BTreeMap::new();
    for c in &s.captures {
        document_of.insert(c.id, c.document_id);
        add("document", c.document_id, "capture", c.id);
    }
    for n in &s.notes {
        add("document", n.document_id, "note", n.id);
    }
    for d in &s.drafts {
        add("document", d.document_id, "draft", d.id);
    }
    for a in &s.analyses {
        add("document", a.document_id, "analysis", a.id);
    }
    for f in &s.files_meta {
        if let Some(document) = document_of.get(&f.capture_id) {
            add("document", *document, "file", f.id);
        }
    }
    for l in &s.document_links {
        add("document", l.source_id, "link", l.id);
        add("document", l.target_id, "link", l.id);
    }
    for a in &s.attachments {
        for owner in ["document", "task", "saiop"] {
            if a.owner_kind == owner {
                add(owner, a.owner_id, "attachment", a.id);
            }
        }
    }
    for g in &s.templates.generations {
        rows.entry(("document", g.document_id)).or_default().push((
            "generation".to_owned(),
            0,
            g.uid.clone(),
        ));
    }
    let versions: BTreeMap<(&str, i64), &VersionMeta> = s
        .item_versions
        .iter()
        .map(|(kind, id, meta)| ((kind.as_str(), *id), meta))
        .collect();
    let none = Vec::new();
    items
        .iter()
        .map(|(kind, row, uid)| {
            let parts = rows.get(&(*kind, *row)).unwrap_or(&none);
            gather(kind, *row, uid, parts, |kind, id| {
                Ok(versions.get(&(kind, id)).map(|m| (*m).clone()))
            })
        })
        .collect()
}

/// Se `a` é uma data posterior a `b` (na dúvida, é).
fn newer(a: &str, b: &str) -> bool {
    if a.is_empty() {
        return false;
    }
    match (
        DateTime::parse_from_rfc3339(a),
        DateTime::parse_from_rfc3339(b),
    ) {
        (Ok(a), Ok(b)) => a > b,
        _ => true,
    }
}

/// Se a marca explica a ausência do item neste estado: uma versão anterior à
/// apagada, ou a mesma, feita no mesmo momento pela mesma pessoa; e nada no
/// registro mais novo que o que a exclusão viu, nem desconhecido dela. Uma
/// marca sem o que viu só explica uma versão anterior de um item sem partes.
pub(crate) fn covers(mark: &PurgeMark, held: &Held) -> bool {
    let version = held.meta.version;
    let Some(seen) = &mark.seen else {
        return version < mark.purged_version && held.parts.is_empty();
    };
    (version < mark.purged_version
        || (version == mark.purged_version
            && held.meta.updated_at == seen.updated_at
            && held.meta.updated_by == seen.updated_by))
        && !newer(&held.meta.updated_at, &seen.updated_at)
        && held
            .parts
            .iter()
            .all(|part| seen.children.binary_search(part).is_ok())
}

/// Reduz `mark` ao que `other`, do mesmo item, também cobre.
fn narrow(mark: &mut PurgeMark, other: &PurgeMark) {
    let (Some(mine), Some(theirs)) = (&mut mark.seen, &other.seen) else {
        mark.seen = None;
        mark.purged_version = mark.purged_version.min(other.purged_version);
        return;
    };
    let same = mine.updated_at == theirs.updated_at && mine.updated_by == theirs.updated_by;
    if other.purged_version < mark.purged_version {
        mine.updated_by = theirs.updated_by.clone();
    } else if other.purged_version == mark.purged_version && !same {
        // Duas versões de mesmo número: nenhuma é "a mesma".
        mine.updated_by.clear();
    }
    if newer(&mine.updated_at, &theirs.updated_at) || theirs.updated_at.is_empty() {
        mine.updated_at = theirs.updated_at.clone();
    }
    mine.children
        .retain(|part| theirs.children.binary_search(part).is_ok());
    mark.purged_version = mark.purged_version.min(other.purged_version);
}

/// Cada marca do resultado fica no que as outras do mesmo item (as daqui e
/// as das cópias lidas) também cobrem: uma exclusão reaplicada sobre o que
/// quem apagou nunca viu não passa a cobri-lo.
pub(crate) fn restrain<'a>(result: &mut [PurgeMark], others: impl Iterator<Item = &'a PurgeMark>) {
    let at: BTreeMap<(String, String), usize> = result
        .iter()
        .enumerate()
        .map(|(i, m)| ((m.kind.clone(), m.key.clone()), i))
        .collect();
    let now = Utc::now();
    for other in others.filter_map(|m| checked(m, now)) {
        if let Some(i) = at.get(&(other.kind.clone(), other.key.clone())) {
            narrow(&mut result[*i], &other);
        }
    }
}

/// O que se aceita do que uma marca diz ter visto; as partes em ordem.
fn checked_seen(seen: &PurgeSeen) -> Option<PurgeSeen> {
    let at = &seen.updated_at;
    let fits = at.len() <= 64
        && (at.is_empty() || DateTime::parse_from_rfc3339(at).is_ok())
        && seen.updated_by.len() <= MAX_AUTHOR_BYTES
        && seen.children.len() <= MAX_PARTS
        && seen.children.iter().all(|part| {
            part.len() == 16 && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
    fits.then(|| {
        let mut seen = seen.clone();
        seen.children.sort();
        seen.children.dedup();
        seen
    })
}

// ------------------------------------------------------------- the marks --

fn insert(conn: &Connection, mark: &PurgeMark) -> Result<()> {
    let seen = mark.seen.as_ref().map(serde_json::to_string).transpose()?;
    conn.execute(
        "INSERT OR REPLACE INTO purge_marks(kind,key,number,purged_version,purged_at,purged_by,seen)
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            mark.kind,
            mark.key,
            mark.number,
            mark.purged_version,
            mark.purged_at,
            mark.purged_by,
            seen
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

/// Nunca mais que [`KEPT`], cortando as mais antigas, nem mais que
/// [`SEEN_BYTES`] do que viram.
fn trim(conn: &Connection) -> Result<()> {
    conn.execute(
        &format!(
            "DELETE FROM purge_marks WHERE rowid IN
             (SELECT rowid FROM purge_marks ORDER BY purged_at DESC,kind,key LIMIT -1 OFFSET {KEPT})"
        ),
        [],
    )?;
    conn.execute(
        "UPDATE purge_marks SET seen=NULL WHERE rowid IN
         (SELECT rowid FROM
            (SELECT rowid,sum(length(seen)) OVER (ORDER BY purged_at DESC,kind,key) AS total FROM purge_marks)
          WHERE total>?1)",
        [SEEN_BYTES],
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
    let mut keyed = Vec::new();
    for (kind, id) in gone {
        if let Some(key) = crate::idents::ident_of(tx, kind, id)? {
            keyed.push((kind, id, key));
        }
    }
    mark_all(tx, actor, keyed)
}

/// Marca o item `uid` de um tipo endereçado por uid (F6a), com o uid
/// verdadeiro como chave, na transação que o apaga de vez.
pub(crate) fn record_uid(tx: &Connection, actor: &str, kind: &str, uid: &str) -> Result<()> {
    if !ready(tx)? || !BY_UID.contains(&kind) {
        return Ok(());
    }
    mark_all(tx, actor, vec![(kind, 0, uid.to_owned())])
}

/// As marcas de `gone` (tipo, linha, chave), antes de as linhas saírem.
fn mark_all(tx: &Connection, actor: &str, gone: Vec<(&str, i64, String)>) -> Result<()> {
    let at = moment(Utc::now());
    for (kind, id, key) in gone {
        let uid = if BY_UID.contains(&kind) {
            key.as_str()
        } else {
            ""
        };
        // O que há do registro agora, antes de sair.
        let held = held_here(tx, kind, id, uid)?;
        let mut seen = PurgeSeen {
            updated_at: held.meta.updated_at,
            updated_by: held.meta.updated_by,
            children: held.parts.into_iter().collect(),
        };
        if seen.children.len() > MAX_PARTS {
            seen.children.clear();
        }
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
                purged_version: held.meta.version,
                purged_at: at.clone(),
                purged_by: name(actor),
                seen: checked_seen(&seen),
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
    if !key_fits || !(0..=MAX_VERSION).contains(&mark.purged_version) {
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
        seen: mark.seen.as_ref().and_then(checked_seen),
    })
}

/// As marcas que este acervo publica: nenhuma de item presente.
pub(crate) fn export(conn: &Connection) -> Result<Vec<PurgeMark>> {
    if !ready(conn)? {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(&format!(
        "SELECT kind,key,number,purged_version,coalesce(purged_at,''),coalesce(purged_by,''),seen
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
            seen: r
                .get::<_, Option<String>>(6)?
                .and_then(|text| serde_json::from_str(&text).ok()),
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
             ORDER BY purged_at DESC,number LIMIT {SEARCHED}"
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
