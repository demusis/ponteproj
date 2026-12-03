//! Identities of the items (library schema 22, F2a of Frente F).
//!
//! Every row of the twelve kinds that are addressed by row id gets a random
//! `ident` (`item_ident`), given by a trigger in the same statement that
//! inserts the row and removed with it, so no path that writes rows can
//! forget it. The current note and the current analysis of each document
//! are kept in `current_pointer` by triggers too, by the one order of the
//! versions ([`version_order`]: time, identity, number), as the reads
//! choose them. `ident_state` will say where
//! the identities came from; nothing writes it yet.
//!
//! Each connection also logs, in TEMP tables of its own, the rows it
//! inserts while a log is open ([`start_log`]): a change applied here
//! records the identities of the rows IT inserted, by slot
//! ([`created_idents`]), and a replay of that change elsewhere gives them to
//! the rows the replay inserted for the same slots ([`rekey`]). A row a
//! change only finds (an import of a known document) is never given an
//! identity from elsewhere.
//!
//! Nothing reads the identities yet: every query still addresses rows by
//! number, and the shared file and the team protocol do not carry them.
use crate::idmap::{ConnFrame, IdKind};
use crate::intranet::{IntranetMutation, MutationReply};
use crate::storage::Store;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// The ident kinds and their tables.
pub(crate) const KINDS: [(&str, &str); 12] = [
    ("document", "documents"),
    ("capture", "captures"),
    ("note", "notes"),
    ("draft", "drafts"),
    ("analysis", "analyses"),
    ("file", "files"),
    ("link", "document_links"),
    ("task", "tasks"),
    ("attachment", "attachments"),
    ("saiop", "saiop_attendances"),
    ("saiop_batch", "saiop_batches"),
    ("example", "template_examples"),
];

/// The identity of a row a change inserted, named by its slot.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SlotIdent {
    pub kind: String,
    pub slot: String,
    pub ident: String,
}

/// One item's identity as the shared file of format 9 carries it:
/// `["document",12,"<32 hex>"]` (kind, row id, identity).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct IdentRow(pub String, pub i64, pub String);

/// What a reader says when the identities of a copy do not check.
fn broken(detail: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(
        "A identidade dos itens desta cópia não confere ({detail}). Nada dela foi usado; sincronize de novo, ou a partir de outro computador."
    )
}

/// The rows a snapshot projects, as (ident kind, row id): the rows whose
/// identity it must carry (one triple each), sorted as the triples are.
pub fn projected_rows(
    snapshot: &crate::intranet::CabinetSnapshot,
) -> std::collections::BTreeSet<(String, i64)> {
    let mut rows = std::collections::BTreeSet::new();
    let mut add = |kind: &str, ids: &mut dyn Iterator<Item = i64>| {
        for id in ids {
            rows.insert((kind.to_owned(), id));
        }
    };
    add("document", &mut snapshot.documents.iter().map(|r| r.id));
    add("capture", &mut snapshot.captures.iter().map(|r| r.id));
    add("note", &mut snapshot.notes.iter().map(|r| r.id));
    add("draft", &mut snapshot.drafts.iter().map(|r| r.id));
    add("analysis", &mut snapshot.analyses.iter().map(|r| r.id));
    add("file", &mut snapshot.files_meta.iter().map(|r| r.id));
    add("link", &mut snapshot.document_links.iter().map(|r| r.id));
    add("task", &mut snapshot.tasks.iter().map(|r| r.id));
    add("attachment", &mut snapshot.attachments.iter().map(|r| r.id));
    add(
        "saiop",
        &mut snapshot.saiop_attendances.iter().map(|r| r.attendance.id),
    );
    add(
        "saiop_batch",
        &mut snapshot.saiop_batches.iter().map(|r| r.id),
    );
    add(
        "example",
        &mut snapshot.templates.examples.iter().map(|r| r.id),
    );
    rows
}

fn is_ident(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Checks the identities a snapshot carries (design §3.1), on the very
/// object a writer is about to publish and on every snapshot of format 9 or
/// of the team protocol V2 before it is used:
///
/// - format 9 ⇔ schema ≥ 22 ⇔ a non-empty epoch (`header` of a shared file;
///   `None` for a snapshot of the team protocol V2, which always carries an
///   epoch);
/// - triples in strict order (kind, then row), so no duplicates;
/// - known kinds, 32 lowercase hex digits, no identity twice;
/// - exactly one triple per row projected (zero rows, zero triples).
pub fn check(
    snapshot: &crate::intranet::CabinetSnapshot,
    header: Option<&crate::sharedfolder::Header>,
) -> Result<()> {
    let nine = match header {
        Some(h) => {
            let nine = h.format >= crate::sharedfolder::FORMAT_9;
            if nine != (h.schema_version >= crate::storage::FOLDER_HEADER_SCHEMA) {
                return Err(broken("formato e esquema não combinam"));
            }
            nine
        }
        // A snapshot of the team protocol V2.
        None => true,
    };
    if nine == snapshot.ident_epoch.is_empty() {
        return Err(broken("época ausente ou fora do lugar"));
    }
    if !nine {
        if !snapshot.idents.is_empty() {
            return Err(broken("identidades numa cópia do formato anterior"));
        }
        return Ok(());
    }
    check_triples(snapshot)
}

/// The triples of [`check`] alone (a portable copy may carry them without
/// an epoch).
pub fn check_triples(snapshot: &crate::intranet::CabinetSnapshot) -> Result<()> {
    let mut seen = std::collections::HashSet::with_capacity(snapshot.idents.len());
    for (index, IdentRow(kind, row, ident)) in snapshot.idents.iter().enumerate() {
        if !KINDS.iter().any(|(k, _)| k == kind) {
            return Err(broken(format!("tipo desconhecido «{kind}»")));
        }
        if !is_ident(ident) {
            return Err(broken(format!("identidade malformada em {kind} {row}")));
        }
        if !seen.insert(ident.as_str()) {
            return Err(broken(format!("identidade repetida em {kind} {row}")));
        }
        if index > 0 {
            let IdentRow(pk, pr, _) = &snapshot.idents[index - 1];
            if (pk.as_bytes(), *pr) >= (kind.as_bytes(), *row) {
                return Err(broken("triplas fora de ordem ou repetidas"));
            }
        }
    }
    let rows = projected_rows(snapshot);
    if rows.len() != snapshot.idents.len()
        || !snapshot
            .idents
            .iter()
            .all(|IdentRow(kind, row, _)| rows.contains(&(kind.clone(), *row)))
    {
        return Err(broken(format!(
            "{} itens e {} identidades",
            rows.len(),
            snapshot.idents.len()
        )));
    }
    Ok(())
}

/// Whether this library has the tables of schema 22 (a library left at 21
/// for an opening has none).
pub(crate) fn has_idents(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='item_ident')",
        [],
        |r| r.get(0),
    )?)
}

/// Fills `snapshot.idents` with the identity of every row it projects (and
/// only those: an unreadable trashed task that the exporter left out has
/// none), sorted, and `snapshot.ident_epoch` with `epoch`.
pub(crate) fn attach(
    conn: &Connection,
    snapshot: &mut crate::intranet::CabinetSnapshot,
    epoch: &str,
) -> Result<()> {
    let mut all: std::collections::HashMap<(String, i64), String> = Default::default();
    {
        let mut statement = conn.prepare("SELECT kind,row_id,ident FROM item_ident")?;
        let rows = statement.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        for row in rows {
            let (key, ident) = row?;
            all.insert(key, ident);
        }
    }
    let mut triples = Vec::new();
    for (kind, row) in projected_rows(snapshot) {
        let ident = all
            .remove(&(kind.clone(), row))
            .ok_or_else(|| broken(format!("{kind} {row} sem identidade")))?;
        triples.push(IdentRow(kind, row, ident));
    }
    #[cfg(any(test, feature = "test-support"))]
    if hooks::DROP_TRIPLE.with(|c| c.replace(false)) && !triples.is_empty() {
        triples.remove(0);
    }
    snapshot.idents = triples;
    snapshot.ident_epoch = epoch.to_owned();
    Ok(())
}

impl Store {
    /// [`Store::export_snapshot`] with the identity of every row it projects
    /// and `epoch`, read in one state of the library.
    pub fn export_with_idents(&self, epoch: &str) -> Result<crate::intranet::CabinetSnapshot> {
        let read = if self.conn.is_autocommit() {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        let mut snapshot = self.export_snapshot()?;
        attach(&self.conn, &mut snapshot, epoch)?;
        drop(read);
        Ok(snapshot)
    }
}

/// The identity a folder promotion gives row `row` of kind `kind`: the
/// same on every computer that cuts the same result (`lineage`, `epoch`).
pub fn stamped_ident(lineage: &str, epoch: &str, kind: &str, row: i64) -> String {
    let mut input = Vec::with_capacity(128);
    for part in [
        "ponte-ident-v1",
        "leg",
        lineage,
        epoch,
        kind,
        &row.to_string(),
    ] {
        input.extend_from_slice(part.as_bytes());
        input.push(0);
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, &input);
    digest.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Gives every row of the library (the temporary library of a promotion)
/// its [`stamped_ident`].
pub(crate) fn stamp(conn: &Connection, lineage: &str, epoch: &str) -> Result<()> {
    let rows: Vec<(String, i64)> = conn
        .prepare("SELECT kind,row_id FROM item_ident")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let tx = conn.unchecked_transaction()?;
    {
        let mut update =
            tx.prepare("UPDATE item_ident SET ident=?1 WHERE kind=?2 AND row_id=?3")?;
        for (kind, row) in rows {
            update.execute(params![
                stamped_ident(lineage, epoch, &kind, row),
                kind,
                row
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Inside the adoption of a snapshot: every row it put in place takes the
/// identity the snapshot carries for it.
pub(crate) fn adopt_triples(
    tx: &Connection,
    snapshot: &crate::intranet::CabinetSnapshot,
) -> Result<()> {
    if snapshot.idents.is_empty() || !has_idents(tx)? {
        return Ok(());
    }
    // The rows were all inserted by this adoption (with random identities):
    // they are set aside first, so no carried identity meets a random one.
    tx.execute_batch("UPDATE item_ident SET ident='-'||kind||'-'||row_id;")?;
    let mut update = tx.prepare("UPDATE item_ident SET ident=?1 WHERE kind=?2 AND row_id=?3")?;
    for IdentRow(kind, row, ident) in &snapshot.idents {
        update.execute(params![ident, kind, row])?;
    }
    drop(update);
    // A row the snapshot carries no identity for (none, when it checks)
    // gets a new random one again.
    tx.execute_batch(
        "UPDATE item_ident SET ident=lower(hex(randomblob(16))) WHERE ident LIKE '-%';",
    )?;
    Ok(())
}

/// Records where the identities of this library come from.
pub(crate) fn set_origin(
    conn: &Connection,
    origin: &str,
    lineage: Option<&str>,
    epoch: Option<&str>,
) -> Result<()> {
    if !has_idents(conn)? {
        return Ok(());
    }
    conn.execute(
        "INSERT OR REPLACE INTO ident_state(id,origin,lineage,epoch) VALUES(1,?1,?2,?3)",
        params![origin, lineage, epoch],
    )?;
    Ok(())
}

/// The epoch of the identities a main computer serves (team protocol V2):
/// the one its library already has, or, the first time it serves V2 with
/// provisional identities, a new random nonce kept in the library
/// (`host(nonce)`), the identities themselves unchanged. A library put back
/// from a backup of schema 21 has none and gets a new one.
pub(crate) fn host_epoch(conn: &Connection) -> Result<String> {
    if !has_idents(conn)? {
        return Ok(String::new());
    }
    let (origin, _, epoch) = origin(conn)?;
    if origin != "provisional" {
        if let Some(epoch) = epoch.filter(|e| !e.is_empty()) {
            return Ok(epoch);
        }
    }
    let nonce: String = crate::sharedfolder::random(16)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    set_origin(conn, "host", None, Some(&nonce))?;
    Ok(nonce)
}

/// Where the identities of this library come from (`ident_state`): the
/// origin (`provisional` when nothing says otherwise), the lineage and the
/// epoch.
pub fn origin(conn: &Connection) -> Result<(String, Option<String>, Option<String>)> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_state')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(("provisional".into(), None, None));
    }
    Ok(conn
        .query_row(
            "SELECT origin,lineage,epoch FROM ident_state WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .unwrap_or_else(|| ("provisional".into(), None, None)))
}

/// A value of the mapping state of this library (`ident_meta`, local only):
/// `mapped` (adendo §2) and `settle_tried_revision`.
pub(crate) fn meta(conn: &Connection, key: &str) -> Result<Option<i64>> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_meta')",
        [],
        |r| r.get(0),
    )?;
    if !kept {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT value FROM ident_meta WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

/// Kept only in a library of schema 22: one left at 21 for this opening
/// works as before F2a and gets no table of it.
pub(crate) fn set_meta(conn: &Connection, key: &str, value: i64) -> Result<()> {
    if !has_idents(conn)? {
        return Ok(());
    }
    conn.execute_batch(crate::storage::IDENT_META_SQL)?;
    conn.execute(
        "INSERT OR REPLACE INTO ident_meta(key,value) VALUES(?1,?2)",
        params![key, value],
    )?;
    Ok(())
}

/// Whether this library is mapped: set only by `settle_mapping`, never
/// unset (frozen rule 15).
pub(crate) fn is_mapped(conn: &Connection) -> Result<bool> {
    Ok(meta(conn, "mapped")? == Some(1))
}

/// The id floor of each table of the twelve kinds (adendo §4 rule 1):
/// `max(id_high, sqlite_sequence, max(id))`, read at the start of a
/// transaction, before anything of it removes a row.
pub(crate) fn id_floor(conn: &Connection) -> Result<std::collections::BTreeMap<String, i64>> {
    let kept = |name: &str| -> Result<bool> {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [name],
            |r| r.get(0),
        )?)
    };
    let (high, seq) = (kept("id_high")?, kept("sqlite_sequence")?);
    let mut out = std::collections::BTreeMap::new();
    for (_, table) in KINDS {
        let read = |sql: &str| -> Result<i64> {
            Ok(conn
                .query_row(sql, [table], |r| r.get::<_, Option<i64>>(0))?
                .unwrap_or(0))
        };
        let mut floor: i64 = conn.query_row(
            &format!("SELECT coalesce(max(id),0) FROM {table}"),
            [],
            |r| r.get(0),
        )?;
        if high {
            floor = floor.max(read("SELECT max(high) FROM id_high WHERE tbl=?1")?);
        }
        if seq {
            floor = floor.max(read("SELECT max(seq) FROM sqlite_sequence WHERE name=?1")?);
        }
        out.insert(table.to_owned(), floor);
    }
    Ok(out)
}

/// Ends a transaction that began with `floor`: the high-water mark of each
/// table (`id_high` and `sqlite_sequence`) becomes the largest of `floor`,
/// `carried` (a copy's own, `CabinetSnapshot::id_high`) and what the table
/// holds now. It never goes down: no number given before is given again.
pub(crate) fn keep_id_floor(
    tx: &Connection,
    floor: &std::collections::BTreeMap<String, i64>,
    carried: &std::collections::BTreeMap<String, i64>,
) -> Result<()> {
    tx.execute_batch(crate::storage::ID_HIGH_SQL)?;
    for (table, now) in id_floor(tx)? {
        let high = [floor.get(&table), carried.get(&table)]
            .into_iter()
            .flatten()
            .fold(now, |a, b| a.max(*b));
        tx.execute(
            "INSERT OR REPLACE INTO id_high(tbl,high) VALUES(?1,?2)",
            params![table, high],
        )?;
        tx.execute(
            "UPDATE sqlite_sequence SET seq=?2 WHERE name=?1 AND seq<?2",
            params![table, high],
        )?;
        tx.execute(
            "INSERT INTO sqlite_sequence(name,seq) SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name=?1)",
            params![table, high],
        )?;
    }
    Ok(())
}

/// The rows a logged execution inserted, (ident kind, row id), with the
/// identity each was given in the write that created it.
pub(crate) type Inserted = std::collections::BTreeMap<(String, i64), String>;

/// What a replay did with the identities its change carried.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rekeyed {
    /// Carried identities now held by the row this replay inserted for
    /// their slot, with that row.
    pub applied: Vec<(SlotIdent, i64)>,
    /// Carried identities already held by another row (left as they were).
    pub skipped: usize,
    /// Carried identities bound to the row the same creation already made
    /// there (see `bind_converged`).
    pub bound: usize,
}

/// The identity of row `row` of kind `kind` (none in a library left at
/// schema 21).
pub(crate) fn ident_of(conn: &Connection, kind: &str, row: i64) -> Result<Option<String>> {
    if !has_idents(conn)? {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT ident FROM item_ident WHERE kind=?1 AND row_id=?2",
            rusqlite::params![kind, row],
            |r| r.get(0),
        )
        .optional()?)
}

/// The tables of schema 22. Created inside the 21→22 transaction (a
/// leftover of an interrupted, foreign attempt is replaced: a library of
/// schema 21 has none of them).
pub(crate) const TABLES_SQL: &str = "
DROP TABLE IF EXISTS item_ident;
DROP TABLE IF EXISTS current_pointer;
DROP TABLE IF EXISTS ident_state;
DROP TABLE IF EXISTS ident_meta;
CREATE TABLE item_ident(kind TEXT NOT NULL, row_id INTEGER NOT NULL, ident TEXT NOT NULL,
  PRIMARY KEY(kind,row_id)) WITHOUT ROWID;
CREATE UNIQUE INDEX item_ident_ident ON item_ident(ident);
CREATE TABLE current_pointer(document_id INTEGER PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
  note_id INTEGER, analysis_id INTEGER);
CREATE TABLE ident_state(id INTEGER PRIMARY KEY CHECK(id=1), origin TEXT NOT NULL, lineage TEXT, epoch TEXT);
";

/// A new random identity: 32 lowercase hex digits.
const RANDOM_IDENT: &str = "lower(hex(randomblob(16)))";

/// The moment an analysis was made, in microseconds since 1970: what
/// `storage::current_analysis` orders by, and (as the SQL function
/// `ponte_analysis_micros`) what the triggers of `current_pointer` order by.
/// ONE converter for both: an RFC 3339 time as `chrono` reads it (any offset
/// it accepts, a leap second included), or `None` when it does not read as
/// one.
pub(crate) fn analysis_micros(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|t| t.timestamp_micros())
}

/// The SQL functions the triggers of schema 22 call, registered on every
/// connection of this build that writes (`Store::open`). A connection of
/// an older Ponte does not have them: its writes that would fire those
/// triggers are refused when they are prepared ("no such function"), as its
/// guard would refuse them.
pub(crate) fn register_functions(conn: &Connection) -> Result<()> {
    conn.create_scalar_function(
        "ponte_analysis_micros",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        |ctx| {
            Ok(match ctx.get_raw(0) {
                rusqlite::types::ValueRef::Text(text) => {
                    std::str::from_utf8(text).ok().and_then(analysis_micros)
                }
                _ => None,
            })
        },
    )?;
    Ok(())
}

/// [`analysis_micros`] of `column` (an SQL expression).
pub(crate) fn analysis_time(column: &str) -> String {
    format!("ponte_analysis_micros({column})")
}

/// The identity of row `row` (an SQL expression) of `kind`, for the tie of
/// [`version_order`]; `NULL` in a library left at schema 21 (no identity
/// there: the number alone breaks the tie, as before F3).
pub(crate) fn ident_sql(kind: &str, row: &str, idents: bool) -> String {
    if idents {
        format!("(SELECT i.ident FROM item_ident i WHERE i.kind='{kind}' AND i.row_id={row})")
    } else {
        "NULL".to_owned()
    }
}

/// The one order of the versions of an item (adendo §8, frozen rule 17),
/// newest first, as an SQL `ORDER BY` over the rows `alias` of `kind`
/// whose moment is the column `at`: by that moment (unreadable ones count
/// as the oldest), then by identity, then by number. The identity travels
/// with the row, so every device that holds the same rows chooses the
/// same one, whatever their numbers here.
///
/// The notes of a library left at schema 21 for this opening (its update
/// could not be done) are the exception: without identities, they go by
/// number, as Ponte 0.51 showed them, so the update done at a later
/// opening, which keeps that note current ([`keep_shown_in_library`]),
/// never shows another one in between (review F3.1a-i, finding 4).
pub(crate) fn version_order(kind: &str, alias: &str, at: &str, idents: bool) -> String {
    if kind == "note" && !idents {
        return format!("{alias}.id DESC");
    }
    let at = analysis_time(&format!("{alias}.{at}"));
    let ident = ident_sql(kind, &format!("{alias}.id"), idents);
    format!("{at} IS NULL, {at} DESC, {ident} DESC, {alias}.id DESC")
}

/// The current note of the document `document` (an SQL expression): the
/// newest by [`version_order`].
pub(crate) fn current_note_sql(document: &str, idents: bool) -> String {
    format!(
        "(SELECT n.id FROM notes n WHERE n.document_id={document} ORDER BY {} LIMIT 1)",
        version_order("note", "n", "created_at", idents)
    )
}

/// The current analysis of the document `document` (an SQL expression), as
/// `storage::current_analysis_row`: of the analyses of its current version
/// (`documents.latest_capture_id`), the newest by [`version_order`]; only
/// when the current version has none, the same choice among all of them.
fn current_analysis_sql(document: &str) -> String {
    format!(
        "(SELECT a.id FROM analyses a WHERE a.document_id={document} \
         ORDER BY coalesce(a.capture_id=(SELECT d.latest_capture_id FROM documents d WHERE d.id={document}),0) DESC, \
         {} LIMIT 1)",
        version_order("analysis", "a", "created_at", true)
    )
}

/// Every pointer of `current_pointer` read again by [`version_order`] (a
/// library whose pointers an older build's triggers kept).
pub(crate) fn refresh_pointers(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "UPDATE current_pointer SET note_id={}, analysis_id={};",
        current_note_sql("current_pointer.document_id", true),
        current_analysis_sql("current_pointer.document_id")
    ))?;
    Ok(())
}

/// Which version Ponte 0.51 showed as current among versions of one
/// document that compete (the order of versions of adendo §8 replaced
/// that rule; review F3.1a-i, finding 4).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Shown051 {
    /// A note: the highest number (the one saved last here).
    HighestNumber,
    /// An analysis: the latest moment it was made, then the highest
    /// number.
    LatestThenNumber,
}

/// What Ponte 0.51 showed stays shown under the one order of versions
/// (review F3.1a-i, finding 4, the owner's decision): of `group` (the
/// versions that compete, as number and moment stored), the one 0.51
/// chose by `shown`, when another is not strictly before it in time (a
/// clock that went back between two versions, or the same moment, which
/// identities drawn at random would decide), gets a new moment: one
/// millisecond after the latest of the group (the start of 1970 when none
/// is readable), the only change. A function of the rows alone, so every
/// computer that holds the same rows moves the same one to the same
/// moment. `None`: it already comes first by time (nothing moves), or no
/// later moment can be written that the order reads.
pub(crate) fn keep_shown(group: &[(i64, &str)], shown: Shown051) -> Option<(i64, String)> {
    let at = |text: &str| analysis_micros(text);
    let &(pick, moment) = match shown {
        Shown051::HighestNumber => group.iter().max_by_key(|(id, _)| *id),
        Shown051::LatestThenNumber => group.iter().max_by_key(|(id, t)| (at(t), *id)),
    }?;
    let mine = at(moment);
    if group.iter().all(|&(id, t)| id == pick || at(t) < mine) {
        return None;
    }
    let latest = group.iter().filter_map(|(_, t)| at(t)).max();
    let millis = latest.map_or(0, |micros| micros.div_euclid(1000) + 1);
    let moved = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis)?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    at(&moved)
        .is_some_and(|m| latest.is_none_or(|l| m > l))
        .then_some((pick, moved))
}

/// The moments to move so that what Ponte 0.51 showed stays shown
/// ([`keep_shown`]), for the rows `notes` (number, document, moment) and
/// `analyses` (number, document, version, moment) and the current version
/// of each document (`current`): every note of a document competes; of
/// its analyses, those of its current version, or all when that version
/// has none (the read of the current analysis). Answers the moves of the
/// notes and those of the analyses, each by number.
#[allow(clippy::type_complexity)]
pub(crate) fn shown_moves(
    notes: &[(i64, i64, String)],
    analyses: &[(i64, i64, i64, String)],
    current: &std::collections::HashMap<i64, i64>,
) -> (Vec<(i64, String)>, Vec<(i64, String)>) {
    use std::collections::BTreeMap;
    let mut by_document: BTreeMap<i64, Vec<(i64, &str)>> = BTreeMap::new();
    for (id, document, at) in notes {
        by_document.entry(*document).or_default().push((*id, at));
    }
    let note_moves = by_document
        .values()
        .filter_map(|group| keep_shown(group, Shown051::HighestNumber))
        .collect();
    let mut by_document: BTreeMap<i64, Vec<(i64, i64, &str)>> = BTreeMap::new();
    for (id, document, version, at) in analyses {
        by_document
            .entry(*document)
            .or_default()
            .push((*id, *version, at));
    }
    let analysis_moves = by_document
        .iter()
        .filter_map(|(document, rows)| {
            let version = current.get(document);
            let of_current = rows.iter().any(|(_, v, _)| Some(v) == version);
            let group: Vec<(i64, &str)> = rows
                .iter()
                .filter(|(_, v, _)| !of_current || Some(v) == version)
                .map(|&(id, _, at)| (id, at))
                .collect();
            keep_shown(&group, Shown051::LatestThenNumber)
        })
        .collect();
    (note_moves, analysis_moves)
}

/// [`shown_moves`] applied to the library at schema 21 being updated (in
/// the transaction of the update, before the identities are drawn and with
/// no trigger of the library in place): the moments of the notes and
/// analyses Ponte 0.51 showed, where the order of versions would choose
/// another, and nothing else.
pub(crate) fn keep_shown_in_library(conn: &Connection) -> Result<()> {
    // A moment that is not text is unreadable to the order (its SQL
    // converter reads text only): the same here.
    let text = "CASE WHEN typeof(created_at)='text' THEN created_at ELSE '' END";
    let notes: Vec<(i64, i64, String)> = conn
        .prepare(&format!("SELECT id,document_id,{text} FROM notes"))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let analyses: Vec<(i64, i64, i64, String)> = conn
        .prepare(&format!(
            "SELECT id,document_id,capture_id,{text} FROM analyses"
        ))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let current: std::collections::HashMap<i64, i64> = conn
        .prepare("SELECT id,latest_capture_id FROM documents WHERE latest_capture_id IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let (note_moves, analysis_moves) = shown_moves(&notes, &analyses, &current);
    for (table, moves) in [("notes", note_moves), ("analyses", analysis_moves)] {
        for (id, at) in moves {
            conn.execute(
                &format!("UPDATE {table} SET created_at=?1 WHERE id=?2"),
                params![at, id],
            )?;
        }
    }
    Ok(())
}

/// [`shown_moves`] applied to a copy without identities (a folder file of
/// format 8, a portable copy of Ponte 0.51): what 0.51 shows of it, the
/// library that adopts it shows too, the same on every library that adopts
/// it. A copy with identities (format 9, team V2, even an empty one, known
/// by its epoch) is taken as it is: there the order of versions decides.
/// `None`: nothing to move (the copy is adopted as it is).
pub(crate) fn keep_shown_in_copy(
    snapshot: &crate::intranet::CabinetSnapshot,
) -> Option<crate::intranet::CabinetSnapshot> {
    if !snapshot.idents.is_empty() || !snapshot.ident_epoch.is_empty() {
        return None;
    }
    let notes: Vec<(i64, i64, String)> = snapshot
        .notes
        .iter()
        .map(|n| (n.id, n.document_id, n.created_at.clone()))
        .collect();
    let analyses: Vec<(i64, i64, i64, String)> = snapshot
        .analyses
        .iter()
        .map(|a| (a.id, a.document_id, a.capture_id, a.created_at.clone()))
        .collect();
    let current: std::collections::HashMap<i64, i64> = snapshot
        .documents
        .iter()
        .filter_map(|d| Some((d.id, d.latest_capture_id?)))
        .collect();
    let (note_moves, analysis_moves) = shown_moves(&notes, &analyses, &current);
    if note_moves.is_empty() && analysis_moves.is_empty() {
        return None;
    }
    let note_moves: std::collections::HashMap<i64, String> = note_moves.into_iter().collect();
    let analysis_moves: std::collections::HashMap<i64, String> =
        analysis_moves.into_iter().collect();
    let mut copy = snapshot.clone();
    for row in &mut copy.notes {
        if let Some(at) = note_moves.get(&row.id) {
            row.created_at = at.clone();
        }
    }
    for row in &mut copy.analyses {
        if let Some(at) = analysis_moves.get(&row.id) {
            row.created_at = at.clone();
        }
    }
    Some(copy)
}

/// Every row of the twelve kinds gets an identity, and every document its
/// pointers (the documents in the Lixeira included: `documents` itself is
/// never written, so its trash guard is never in the way).
pub(crate) fn backfill_sql() -> String {
    let mut sql = String::new();
    for (kind, table) in KINDS {
        sql.push_str(&format!(
            "INSERT INTO item_ident(kind,row_id,ident) SELECT '{kind}',id,{RANDOM_IDENT} FROM {table};\n"
        ));
    }
    sql.push_str(&format!(
        "INSERT INTO current_pointer(document_id,note_id,analysis_id) SELECT d.id,{},{} FROM documents d;\n",
        current_note_sql("d.id", true),
        current_analysis_sql("d.id")
    ));
    sql
}

/// The triggers of schema 22 that keep `item_ident` and `current_pointer`,
/// as (name, `CREATE TRIGGER` text). They are part of the guard set of the
/// library (`Store::expected_guards`): written in the 21→22 transaction and
/// put back by the repair at every opening.
pub(crate) fn triggers() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (kind, table) in KINDS {
        // The delete before the insert makes a leftover impossible; an
        // identity that already exists elsewhere (never, in practice: 128
        // random bits) aborts the statement instead of being taken over.
        let name = format!("ponte_ident_{table}_insert");
        out.push((name.clone(), format!(
            "CREATE TRIGGER {name} AFTER INSERT ON {table} BEGIN DELETE FROM item_ident WHERE kind='{kind}' AND row_id=NEW.id; INSERT INTO item_ident(kind,row_id,ident) VALUES('{kind}',NEW.id,{RANDOM_IDENT}); END;"
        )));
        let name = format!("ponte_ident_{table}_delete");
        out.push((name.clone(), format!(
            "CREATE TRIGGER {name} AFTER DELETE ON {table} BEGIN DELETE FROM item_ident WHERE kind='{kind}' AND row_id=OLD.id; END;"
        )));
        let name = format!("ponte_ident_{table}_renumber");
        out.push((name.clone(), format!(
            "CREATE TRIGGER {name} AFTER UPDATE OF id ON {table} WHEN NEW.id<>OLD.id BEGIN UPDATE item_ident SET row_id=NEW.id WHERE kind='{kind}' AND row_id=OLD.id; END;"
        )));
    }
    let pointer_of =
        |doc: &str| format!("INSERT OR IGNORE INTO current_pointer(document_id) VALUES({doc});");
    let push = |out: &mut Vec<(String, String)>, name: &str, body: String| {
        out.push((name.to_owned(), format!("CREATE TRIGGER {name} {body}")));
    };
    push(
        &mut out,
        "ponte_pointer_documents_insert",
        format!(
            "AFTER INSERT ON documents BEGIN {} END;",
            pointer_of("NEW.id")
        ),
    );
    let newest_note = |doc: &str| current_note_sql(doc, true);
    // A document that changes number takes its pointer row along, read
    // again for the new number (its notes and analyses may have moved
    // first, with the foreign keys off).
    push(
        &mut out,
        "ponte_pointer_documents_renumber",
        format!(
            "AFTER UPDATE OF id ON documents WHEN NEW.id<>OLD.id BEGIN UPDATE OR REPLACE current_pointer SET document_id=NEW.id WHERE document_id=OLD.id; {} UPDATE current_pointer SET note_id={}, analysis_id={} WHERE document_id=NEW.id; END;",
            pointer_of("NEW.id"),
            newest_note("NEW.id"),
            current_analysis_sql("NEW.id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_notes_insert",
        format!(
            "AFTER INSERT ON notes BEGIN {} UPDATE current_pointer SET note_id={} WHERE document_id=NEW.document_id; END;",
            pointer_of("NEW.document_id"),
            newest_note("NEW.document_id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_notes_delete",
        format!(
            "AFTER DELETE ON notes BEGIN UPDATE current_pointer SET note_id={} WHERE document_id=OLD.document_id AND note_id=OLD.id; END;",
            newest_note("OLD.document_id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_notes_update",
        format!(
            "AFTER UPDATE OF id,document_id,created_at ON notes BEGIN UPDATE current_pointer SET note_id={} WHERE document_id IN (OLD.document_id,NEW.document_id); END;",
            newest_note("current_pointer.document_id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_analyses_insert",
        format!(
            "AFTER INSERT ON analyses BEGIN {} UPDATE current_pointer SET analysis_id={} WHERE document_id=NEW.document_id; END;",
            pointer_of("NEW.document_id"),
            current_analysis_sql("NEW.document_id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_analyses_delete",
        format!(
            "AFTER DELETE ON analyses BEGIN UPDATE current_pointer SET analysis_id={} WHERE document_id=OLD.document_id AND analysis_id=OLD.id; END;",
            current_analysis_sql("OLD.document_id")
        ),
    );
    push(
        &mut out,
        "ponte_pointer_analyses_update",
        format!(
            "AFTER UPDATE OF id,document_id,capture_id,created_at ON analyses BEGIN UPDATE current_pointer SET analysis_id={} WHERE document_id IN (OLD.document_id,NEW.document_id); END;",
            current_analysis_sql("current_pointer.document_id")
        ),
    );
    // A new current version (an import, or the current one sent to the
    // Lixeira) can change the current analysis. Only `current_pointer` is
    // written: `documents` keeps its own guards untouched.
    push(
        &mut out,
        "ponte_pointer_documents_version",
        format!(
            "AFTER UPDATE OF latest_capture_id ON documents WHEN NEW.latest_capture_id IS NOT OLD.latest_capture_id BEGIN UPDATE current_pointer SET analysis_id={} WHERE document_id=NEW.id; END;",
            current_analysis_sql("NEW.id")
        ),
    );
    // The identity breaks a tie of time (adendo §8): a row that gets its
    // identity after its insert (the trigger above, an adoption's triples,
    // a replay's rekey, the cut of a promotion) has the pointer of its
    // document read again, in the very statement that changed it.
    for (event, name) in [
        ("INSERT", "ponte_pointer_item_ident_insert"),
        ("UPDATE OF ident", "ponte_pointer_item_ident_update"),
    ] {
        push(
            &mut out,
            name,
            format!(
                "AFTER {event} ON item_ident WHEN NEW.kind IN ('note','analysis') BEGIN \
                 UPDATE current_pointer SET note_id={} WHERE NEW.kind='note' AND document_id=(SELECT n.document_id FROM notes n WHERE n.id=NEW.row_id); \
                 UPDATE current_pointer SET analysis_id={} WHERE NEW.kind='analysis' AND document_id=(SELECT a.document_id FROM analyses a WHERE a.id=NEW.row_id); END;",
                newest_note("current_pointer.document_id"),
                current_analysis_sql("current_pointer.document_id")
            ),
        );
    }
    out
}

/// The log of the rows this connection inserts: a TEMP table, seen by this
/// connection only (another process, or another connection of this one,
/// never writes to it). Created at every opening.
pub(crate) fn install_insert_log(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS ponte_inserted(kind TEXT NOT NULL, row_id INTEGER NOT NULL, ident TEXT NOT NULL);",
    )?;
    Ok(())
}

/// The TEMP trigger that fills the log. It sits on `item_ident`: every row
/// inserted into one of the twelve tables gets its identity there in the
/// same statement, so the log records the row AND the identity it was given
/// in the very write that created it (read back later, after the commit,
/// another connection may have replaced the row under the same number). It
/// exists only while a log is open: a TEMP trigger on a main table that
/// stayed for the life of the connection would keep it from renaming tables
/// whenever another connection had renamed that table away (SQLite checks
/// it and cannot even drop it then).
const LOG_TRIGGER: &str = "CREATE TEMP TRIGGER IF NOT EXISTS ponte_log_item_ident AFTER INSERT ON main.item_ident \
     BEGIN INSERT INTO temp.ponte_inserted(kind,row_id,ident) VALUES(NEW.kind,NEW.row_id,NEW.ident); END;";

/// Whether this connection keeps the log: only on a library of schema 22 or
/// more (`install_insert_log` ran). A library open only for consulting (its
/// update could not be done, see `Store::consulta`) has no log: nothing is
/// written there, so nothing is logged and nothing is carried.
fn log_kept(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE type='table' AND name='ponte_inserted')",
        [],
        |r| r.get(0),
    )?)
}

/// Opens the log of this connection, empty. Whoever opens it closes it
/// ([`stop_log`]) on every way out that does not roll back; inside a
/// transaction, a rollback closes it too.
pub(crate) fn start_log(conn: &Connection) -> Result<()> {
    if !log_kept(conn)? {
        return Ok(());
    }
    conn.execute_batch(&format!("DELETE FROM temp.ponte_inserted;\n{LOG_TRIGGER}"))?;
    Ok(())
}

/// The rows inserted since [`start_log`], with the identity each was given.
pub(crate) fn logged(conn: &Connection) -> Result<Inserted> {
    #[cfg(any(test, feature = "test-support"))]
    if hooks::FAIL_LOG.with(|h| h.replace(false)) {
        anyhow::bail!("falha injetada no registro das linhas inseridas (teste)");
    }
    if !log_kept(conn)? {
        return Ok(Inserted::new());
    }
    let mut statement = conn.prepare("SELECT kind,row_id,ident FROM temp.ponte_inserted")?;
    let rows = statement
        .query_map([], |r| {
            Ok((
                (r.get::<_, String>(0)?, r.get::<_, i64>(1)?),
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Inserted>>()?;
    Ok(rows)
}

/// Closes the log and empties it.
pub(crate) fn stop_log(conn: &Connection) -> Result<()> {
    if !log_kept(conn)? {
        return Ok(());
    }
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS temp.ponte_log_item_ident; DELETE FROM temp.ponte_inserted;",
    )
    .map_err(|error| {
        anyhow::anyhow!("Não foi possível fechar o registro das linhas inseridas ({error}).")
    })
}

/// The TEMP trigger that writes, inside the very transaction of a change
/// the main computer carries, every row it inserts into the durable log
/// `carry_log` (adendo §5), under the change's uid.
const CARRY_TRIGGER: &str = "ponte_carry_item_ident";

/// Opens the durable log of the change `uid` that carries `carried`: the
/// identities it carries are written first (row 0), then every row its
/// effect inserts is written by the effect's own transaction. A crash
/// after the effect and before the rekey leaves both, and the next arrival
/// of the uid completes the rekey from them ([`complete_carry`]).
pub(crate) fn open_carry(conn: &Connection, uid: &str, carried: &[SlotIdent]) -> Result<()> {
    // A validated uuid (hex digits and dashes): safe as a literal.
    anyhow::ensure!(
        !uid.is_empty() && uid.chars().all(|c| c.is_ascii_hexdigit() || c == '-'),
        "Identificação da alteração inválida."
    );
    ensure_carry_log(conn)?;
    for slot in carried {
        conn.execute(
            "INSERT OR IGNORE INTO carry_log(uid,kind,row_id,ident) VALUES(?1,?2,0,?3)",
            params![uid, slot.kind, slot.ident],
        )?;
    }
    conn.execute_batch(&format!(
        "CREATE TEMP TRIGGER IF NOT EXISTS {CARRY_TRIGGER} AFTER INSERT ON main.item_ident          BEGIN INSERT OR IGNORE INTO main.carry_log(uid,kind,row_id,ident) VALUES('{uid}',NEW.kind,NEW.row_id,NEW.ident); END;
         CREATE TEMP TABLE IF NOT EXISTS {CARRY_OPEN}(uid TEXT NOT NULL);
         DELETE FROM temp.{CARRY_OPEN};
         INSERT INTO temp.{CARRY_OPEN}(uid) VALUES('{uid}');"
    ))?;
    Ok(())
}

/// The change whose durable log is open on this connection (one row).
const CARRY_OPEN: &str = "ponte_carry_open";

/// The kind of the mark a duplicate import leaves in the durable log.
const DUPLICATE_MARK: &str = "duplicate";

/// Called by an import inside its own transaction when it lands on a version
/// already there (a duplicate): with a durable log open, the log keeps that
/// decision with the effect, so a completion after a fall gives no identity
/// to what the duplicate inserted (frozen rule 9; review F3.0a2, finding 4).
pub(crate) fn note_duplicate(conn: &Connection) -> Result<()> {
    let open: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_master WHERE name=?1)",
        [CARRY_OPEN],
        |r| r.get(0),
    )?;
    if open {
        conn.execute(
            &format!(
                "INSERT OR IGNORE INTO main.carry_log(uid,kind,row_id,ident) SELECT uid,?1,-1,'' FROM temp.{CARRY_OPEN}"
            ),
            [DUPLICATE_MARK],
        )?;
    }
    Ok(())
}

/// The durable log lives on the main computer only: made there when a
/// change first needs it.
fn ensure_carry_log(conn: &Connection) -> Result<()> {
    conn.execute_batch(crate::storage::CARRY_LOG_SQL)?;
    Ok(())
}

/// Closes the durable log of this connection (the rows stay).
pub(crate) fn close_carry(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS temp.{CARRY_TRIGGER}; DROP TABLE IF EXISTS temp.{CARRY_OPEN};"
    ))?;
    Ok(())
}

/// Whether the durable log was ever made in this library (never in one
/// left at schema 21: a change that carries identities is not served
/// there).
fn carry_log_kept(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='carry_log')",
        [],
        |r| r.get(0),
    )?)
}

/// Forgets the durable log of `uid` (its rekey is done, or it was refused).
pub(crate) fn end_carry(conn: &Connection, uid: &str) -> Result<()> {
    if carry_log_kept(conn)? {
        conn.execute("DELETE FROM carry_log WHERE uid=?1", [uid])?;
    }
    Ok(())
}

/// Whether the effect of the carried change `uid` committed and its rekey
/// did not (a row it inserted is still in the log).
pub(crate) fn carry_pending(conn: &Connection, uid: &str) -> Result<bool> {
    if !carry_log_kept(conn)? {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM carry_log WHERE uid=?1 AND row_id>0)",
        [uid],
        |r| r.get(0),
    )?)
}

/// Completes, from the durable log alone (the change and its answer are
/// gone with the crash), the rekey of `uid`, then forgets its log: a
/// carried identity is bound to the identity of the one row of its kind the
/// change inserted, never replacing it (a `Sync` served in between may have
/// published it), as a late receipt binds it ([`bind_inserted`]): when that
/// row still holds the identity it got then, no row holds the carried one
/// and the carried one is bound to nothing yet. A kind with more rows, or
/// more carried identities, is left as it is: what depends on it there
/// becomes a card, never another row.
pub(crate) fn complete_carry(conn: &Connection, uid: &str) -> Result<()> {
    let rows: Vec<(String, i64, String)> = conn
        .prepare("SELECT kind,row_id,ident FROM carry_log WHERE uid=?1")?
        .query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // A duplicate gives no identity, even to what it inserted.
    if rows
        .iter()
        .any(|(kind, row, _)| kind == DUPLICATE_MARK && *row < 0)
    {
        return end_carry(conn, uid);
    }
    let of = |kind: &str, carried: bool| {
        rows.iter()
            .filter(|(k, row, _)| k == kind && (*row == 0) == carried)
            .collect::<Vec<_>>()
    };
    for (kind, _, ident) in rows.iter().filter(|(_, row, _)| *row == 0) {
        let (wanted, made) = (of(kind, true), of(kind, false));
        if wanted.len() != 1 || made.len() != 1 {
            continue;
        }
        let held: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM item_ident WHERE ident=?1)",
            [ident],
            |r| r.get(0),
        )?;
        let (row, there) = (made[0].1, &made[0].2);
        if !held && ident_of(conn, kind, row)?.as_deref() == Some(there.as_str()) {
            ensure_aliases(conn)?;
            conn.execute(
                "INSERT OR IGNORE INTO ident_alias(kind,alias,ident) VALUES(?1,?2,?3)",
                params![kind, ident, there],
            )?;
        }
    }
    end_carry(conn, uid)
}

/// What a receipted change says of the rows it inserted on the main
/// computer: for each identity `carried` by the sender (given there to its
/// own copy of a row, after the answer was lost), the row of the same slot
/// in `created` and the identity that row got there, from the receipt's
/// `proof`, as (kind, row, carried identity, identity there).
pub(crate) fn receipt_bindings(
    carried: &[SlotIdent],
    created: &[crate::idmap::CreatedId],
    proof: &[crate::idrefs::Ref],
) -> Vec<(&'static str, i64, String, String)> {
    carried
        .iter()
        .filter_map(|slot| {
            let made = created
                .iter()
                .find(|c| kind_of(c.kind) == slot.kind && c.slot == slot.slot)?;
            match proof
                .iter()
                .find(|r| r.kind == made.kind && r.row == made.id)?
            {
                crate::idrefs::Ref {
                    row,
                    proof: crate::idrefs::Proof::Ident(there),
                    ..
                } if *there != slot.ident => {
                    Some((kind_of(made.kind), *row, slot.ident.clone(), there.clone()))
                }
                _ => None,
            }
        })
        .collect()
}

/// The durable aliases: a carried identity bound to the identity a row
/// already had (and may have published) when its change's receipt came.
fn ensure_aliases(conn: &Connection) -> Result<()> {
    conn.execute_batch(crate::storage::IDENT_ALIAS_SQL)?;
    Ok(())
}

/// Binds, on the main computer, each identity a late receipt carried to the
/// identity its row already holds there, never replacing it (another
/// device may have taken it since: review F3.0a2, finding 3). Only when
/// the row still holds that identity, no row holds the carried one, and the
/// carried one is not bound to anything else yet (the first binding stays):
/// otherwise nothing, and what depends on it becomes a card.
pub(crate) fn bind_inserted(
    conn: &Connection,
    carried: &[SlotIdent],
    created: &[crate::idmap::CreatedId],
    proof: &[crate::idrefs::Ref],
) -> Result<()> {
    let bindings = receipt_bindings(carried, created, proof);
    if bindings.is_empty() {
        return Ok(());
    }
    ensure_aliases(conn)?;
    for (kind, row, alias, there) in bindings {
        let holds = ident_of(conn, kind, row)?.as_deref() == Some(there.as_str());
        let taken: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM item_ident WHERE ident=?1)",
            [&alias],
            |r| r.get(0),
        )?;
        if holds && !taken {
            conn.execute(
                "INSERT OR IGNORE INTO ident_alias(kind,alias,ident) VALUES(?1,?2,?3)",
                params![kind, alias, there],
            )?;
        }
    }
    Ok(())
}

/// Keeps, on the sender, the bindings a late receipt names (the same the
/// main computer made): its queued changes that prove the carried identity
/// are resolved, in the main computer's frame, to the row holding the one
/// bound to it (the first binding stays).
pub(crate) fn learn_bindings(
    conn: &Connection,
    carried: &[SlotIdent],
    created: &[crate::idmap::CreatedId],
    proof: &[crate::idrefs::Ref],
) -> Result<()> {
    let bindings = receipt_bindings(carried, created, proof);
    if bindings.is_empty() {
        return Ok(());
    }
    let bound: Vec<Bound> = bindings
        .into_iter()
        .map(|(kind, _, alias, there)| Bound(kind.into(), alias, there))
        .collect();
    keep_bound(conn, &bound)
}

/// One binding of the main computer: (kind, carried identity, identity of
/// the row there).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound(pub String, pub String, pub String);

/// The bindings this main computer holds for the identities `carried`.
pub(crate) fn bound_to(conn: &Connection, carried: &[SlotIdent]) -> Result<Vec<Bound>> {
    let mut out = Vec::new();
    for slot in carried {
        if let Some(there) = alias_of(conn, &slot.kind, &slot.ident)? {
            out.push(Bound(slot.kind.clone(), slot.ident.clone(), there));
        }
    }
    Ok(out)
}

/// Keeps, on the sender, the bindings the main computer named (the first
/// binding stays).
pub(crate) fn keep_bound(conn: &Connection, bound: &[Bound]) -> Result<()> {
    if bound.is_empty() {
        return Ok(());
    }
    ensure_aliases(conn)?;
    for Bound(kind, alias, there) in bound {
        conn.execute(
            "INSERT OR IGNORE INTO ident_alias(kind,alias,ident) VALUES(?1,?2,?3)",
            params![kind, alias, there],
        )?;
    }
    Ok(())
}

/// The rows of `kind` here whose identity is bound to another one (a late
/// receipt), as (the identity bound to, the row).
pub(crate) fn bound_rows(conn: &Connection, kind: &str) -> Result<Vec<(String, i64)>> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_alias')",
        [],
        |r| r.get(0),
    )?;
    if !kept {
        return Ok(Vec::new());
    }
    let rows = conn
        .prepare(
            "SELECT a.ident,i.row_id FROM ident_alias a JOIN item_ident i ON i.kind=a.kind AND i.ident=a.alias WHERE a.kind=?1",
        )?
        .query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The identity `alias` is bound to for `kind`, if any.
pub(crate) fn alias_of(conn: &Connection, kind: &str, alias: &str) -> Result<Option<String>> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_alias')",
        [],
        |r| r.get(0),
    )?;
    if !kept {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT ident FROM ident_alias WHERE kind=?1 AND alias=?2",
            [kind, alias],
            |r| r.get(0),
        )
        .optional()?)
}

/// The ident kind of an id-map kind.
pub(crate) fn kind_of(kind: IdKind) -> &'static str {
    match kind {
        IdKind::Document => "document",
        IdKind::Capture => "capture",
        IdKind::File => "file",
        IdKind::Task => "task",
        IdKind::Saiop => "saiop",
        IdKind::Attachment => "attachment",
        IdKind::Draft => "draft",
        IdKind::SaiopBatch => "saiop_batch",
        IdKind::Link => "link",
        IdKind::Example => "example",
    }
}

/// The row ids the reply itself names: the rows of these slots are the ones
/// this execution wrote, whatever happened to the library since.
fn reply_rows(reply: &MutationReply) -> Vec<(&'static str, i64)> {
    match reply {
        MutationReply::Receipt(receipt) => vec![
            ("document", receipt.document_id),
            ("capture", receipt.capture_id),
        ],
        MutationReply::SaiopBatch(batch) => vec![("saiop_batch", batch.id)],
        _ => Vec::new(),
    }
}

/// The rows `mutation`, answered with `reply`, inserted for each of its
/// slots, as (kind, slot, row, identity given at the insert): the slots of
/// `idmap::created_ids` whose row is in the log, plus `note` for a saved
/// note and `analysis` for a saved analysis (the row of that document this
/// very execution inserted, never the newest of the table).
///
/// The identity is the one the log recorded in the write that created the
/// row, never the one the row holds now. A slot found by a lookup in the
/// library as it is now (the files of a version, the triage task, the
/// atendimento of an import, a link) counts only when its row still holds
/// that identity: the row is then the very row this execution created, not
/// another one that took its number since. A slot named by the reply itself
/// is the row this execution wrote.
fn slot_rows(
    conn: &Connection,
    mutation: &IntranetMutation,
    reply: &MutationReply,
    inserted: &Inserted,
) -> Result<Vec<(&'static str, String, i64, String)>> {
    let mut out = Vec::new();
    if inserted.is_empty() {
        return Ok(out);
    }
    let named = reply_rows(reply);
    let unchanged = |kind: &str, row: i64, ident: &str| -> Result<bool> {
        Ok(ident_of(conn, kind, row)?.as_deref() == Some(ident))
    };
    for created in crate::idmap::created_ids(&ConnFrame(conn), mutation, reply)? {
        let kind = kind_of(created.kind);
        let Some(ident) = inserted.get(&(kind.to_owned(), created.id)) else {
            continue;
        };
        let from_reply = named.contains(&(kind, created.id))
            || (created.slot.is_empty()
                && matches!(reply, MutationReply::Id(id) if *id == created.id));
        if from_reply || unchanged(kind, created.id, ident)? {
            out.push((kind, created.slot, created.id, ident.clone()));
        }
    }
    let own = |kind: &'static str, table: &str, document: i64| -> Result<Option<(i64, String)>> {
        let mut newest: Option<(i64, String)> = None;
        for ((_, row), ident) in inserted.iter().filter(|((k, _), _)| k == kind) {
            let of: Option<i64> = conn
                .query_row(
                    &format!("SELECT document_id FROM {table} WHERE id=?1"),
                    [row],
                    |r| r.get(0),
                )
                .optional()?;
            if of == Some(document)
                && unchanged(kind, *row, ident)?
                && newest.as_ref().is_none_or(|(n, _)| row > n)
            {
                newest = Some((*row, ident.clone()));
            }
        }
        Ok(newest)
    };
    match mutation {
        IntranetMutation::SaveNote { document_id, .. } => {
            if let Some((row, ident)) = own("note", "notes", *document_id)? {
                out.push(("note", "note".into(), row, ident));
            }
        }
        IntranetMutation::SaveAnalysis { document_id, .. } => {
            if let Some((row, ident)) = own("analysis", "analyses", *document_id)? {
                out.push(("analysis", "analysis".into(), row, ident));
            }
        }
        _ => {}
    }
    Ok(out)
}

/// The identities of the rows `mutation` inserted here, by slot: what a
/// queued change carries (`OutboxEntry::idents`). See [`slot_rows`].
pub(crate) fn created_idents(
    conn: &Connection,
    mutation: &IntranetMutation,
    reply: &MutationReply,
    inserted: &Inserted,
) -> Result<Vec<SlotIdent>> {
    #[cfg(any(test, feature = "test-support"))]
    if hooks::FAIL_CAPTURE.with(|h| h.replace(false)) {
        anyhow::bail!("falha injetada na captura das identidades (teste)");
    }
    Ok(slot_rows(conn, mutation, reply, inserted)?
        .into_iter()
        .map(|(kind, slot, _, ident)| SlotIdent {
            kind: kind.to_owned(),
            slot,
            ident,
        })
        .collect())
}

/// Gives the rows a replay of `mutation` inserted (`inserted`) the
/// identities the change carried, slot by slot. A slot whose row the replay
/// did not insert keeps its own identity; an identity another row already
/// holds is left there and counted.
pub(crate) fn rekey(
    conn: &Connection,
    carried: &[SlotIdent],
    mutation: &IntranetMutation,
    reply: &MutationReply,
    inserted: &Inserted,
) -> Result<Rekeyed> {
    let mut out = Rekeyed::default();
    if carried.is_empty() {
        return Ok(out);
    }
    #[cfg(any(test, feature = "test-support"))]
    if hooks::FAIL_REKEY.with(|h| h.replace(false)) {
        anyhow::bail!("falha injetada na troca de identidades (teste)");
    }
    #[cfg(any(test, feature = "test-support"))]
    hooks::crash_before_rekey(conn);
    #[cfg(any(test, feature = "test-support"))]
    hooks::fail_rekey_at(conn)?;
    // An import that landed on a version already there proves nothing: what
    // it inserted (a triage task) keeps its own identity (frozen rule 9). A
    // row never takes another identity: the one exception (rule 9a), a
    // creation of the folder exchange that found the very record the same
    // creation made, binds the carried identity by alias, apart
    // (`Store::execute_carrying`, `bind_converged`).
    if matches!(reply, MutationReply::Receipt(receipt) if receipt.duplicate) {
        return Ok(out);
    }
    let rows = slot_rows(conn, mutation, reply, inserted)?;
    for slot in carried {
        let Some((kind, _, row, _)) = rows
            .iter()
            .find(|(kind, name, _, _)| *kind == slot.kind && *name == slot.slot)
        else {
            continue;
        };
        let holder: Option<(String, i64)> = conn
            .query_row(
                "SELECT kind,row_id FROM item_ident WHERE ident=?1",
                [&slot.ident],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match holder {
            Some((k, r)) if k == *kind && r == *row => {}
            Some(_) => {
                out.skipped += 1;
                continue;
            }
            None => {
                conn.execute(
                    "UPDATE item_ident SET ident=?1 WHERE kind=?2 AND row_id=?3",
                    params![slot.ident, kind, row],
                )?;
            }
        }
        out.applied.push((slot.clone(), *row));
    }
    Ok(out)
}

/// What a logged execution gave: the result of the work, the rows it
/// inserted (or why they could not be read) and whether the log closed.
pub(crate) struct Logged<T> {
    pub result: Result<T>,
    pub inserted: Result<Inserted>,
    pub closed: Result<()>,
}

/// A replayed change: applied (with what became of the identities it
/// carried) or refused by the library (its own error, as before).
// What became of the identities is read by the tests only.
#[allow(dead_code)]
pub(crate) enum Carried {
    Applied(MutationReply, Rekeyed),
    Refused(anyhow::Error),
}

impl Store {
    /// Runs `work` with the log of inserted rows open, and closes it again.
    /// An error opening the log is returned before `work` runs (nothing
    /// done); after that, the outcome of the work and of the log are kept
    /// apart, so a change that was applied is never taken for one that was
    /// not.
    pub(crate) fn run_logged<T>(
        &mut self,
        work: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<Logged<T>> {
        start_log(&self.conn)?;
        let result = work(self);
        let inserted = logged(&self.conn);
        let closed = stop_log(&self.conn);
        Ok(Logged {
            result,
            inserted,
            closed,
        })
    }

    /// Applies a replayed change (as `execute_mutation`) and gives the rows
    /// it inserted the identities the change carried (see [`rekey`]).
    ///
    /// `Ok(Refused)` is a refusal of the change itself, as `execute_mutation`
    /// gives it. `Err` is a failure of the log or of the identities AFTER the
    /// change may have been applied: the caller must abandon what it was
    /// building (an exchange stops before publishing anything), never record
    /// the change as refused. A change that carries no identity is applied
    /// without the log, as before F2a.
    pub(crate) fn execute_carrying(
        &mut self,
        actor: &str,
        mutation: IntranetMutation,
        carried: &[SlotIdent],
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<Carried> {
        if carried.is_empty() {
            return Ok(match self.execute_replayed(actor, mutation, target) {
                Ok(reply) => Carried::Applied(reply, Rekeyed::default()),
                Err(error) => Carried::Refused(error),
            });
        }
        let applied = mutation.clone();
        // A file of an e-mail joined to the record already there, which the
        // record has (the Lixeira too): nothing is stored again.
        if let Some(id) = self.file_of_mail(&applied, true)? {
            let bound = bind_carried(&self.conn, carried, "attachment", "", id)?;
            return Ok(Carried::Applied(
                MutationReply::Id(id),
                Rekeyed {
                    bound: usize::from(bound),
                    ..Rekeyed::default()
                },
            ));
        }
        let logged = self.run_logged(|store| store.execute_replayed(actor, mutation, target))?;
        let reply = match logged.result {
            Ok(reply) => reply,
            Err(error) => {
                logged.closed?;
                if error
                    .downcast_ref::<crate::attachments::OwnerRefused>()
                    .is_some()
                {
                    if let Some(id) = self.matching_replayed_attachment(&applied)? {
                        let bound = bind_carried(&self.conn, carried, "attachment", "", id)?;
                        return Ok(Carried::Applied(
                            MutationReply::Id(id),
                            Rekeyed {
                                bound: usize::from(bound),
                                ..Rekeyed::default()
                            },
                        ));
                    }
                }
                return Ok(Carried::Refused(error));
            }
        };
        logged.closed?;
        let inserted = logged.inserted?;
        let rekeyed = rekey(&self.conn, carried, &applied, &reply, &inserted)?;
        let bound = bind_converged(&self.conn, carried, &applied, &reply)?;
        Ok(Carried::Applied(reply, Rekeyed { bound, ..rekeyed }))
    }
}

/// The rows a replayed creation found already made by the same creation,
/// under the address that creation has on every device, as (kind, slot,
/// row): a manual record by the request of its creation when the version
/// that request made here is the very record replayed (with a plan, the
/// same plan: the same `--import-plan` run on two computers before they
/// synchronised; see [`crate::storage::creation_here`]), and a task by its
/// uid (F3.2) when it is a task of such a record, joined in this very
/// exchange (the uid of a plan's task is only its request and position:
/// another plan under the same request is no proof). Nothing for any
/// other change, nor for anything else such a creation made (its triage
/// task: frozen rule 9).
fn converged_rows(
    conn: &Connection,
    mutation: &IntranetMutation,
    reply: &MutationReply,
) -> Result<Vec<(&'static str, &'static str, i64)>> {
    match (mutation, reply) {
        (IntranetMutation::SaveTask { task, .. }, MutationReply::Id(id))
            if task.id <= 0 && !task.uid.is_empty() =>
        {
            let Some(document) = task.document_id else {
                return Ok(Vec::new());
            };
            // The one row with the uid (two rows: neither is the task), on
            // the same record.
            let rows: Vec<(i64, Option<i64>)> = conn
                .prepare("SELECT id,document_id FROM tasks WHERE uid=?1 LIMIT 2")?
                .query_map([&task.uid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let found = match rows[..] {
                [(row, Some(of))] if row == *id && of == document => row,
                _ => return Ok(Vec::new()),
            };
            Ok(if joined_record(conn, document)? {
                vec![("task", "", found)]
            } else {
                Vec::new()
            })
        }
        (IntranetMutation::ImportCapture { capture }, MutationReply::Receipt(receipt))
            if receipt.duplicate
                && receipt.outcome == Some(crate::model::ImportOutcome::Confirmed) =>
        {
            let same = crate::storage::creation_here(conn, capture)?
                == crate::storage::CreationHere::Same {
                    document: receipt.document_id,
                    capture: receipt.capture_id,
                };
            Ok(if same {
                vec![
                    ("document", "", receipt.document_id),
                    ("capture", "", receipt.capture_id),
                ]
            } else {
                Vec::new()
            })
        }
        _ => Ok(Vec::new()),
    }
}

/// Whether record `document` is one a replayed creation was joined to in
/// this library: an identity is bound to its own. The bindings of a joined
/// creation live only in the temporary library of a folder exchange, where
/// they are the only ones.
pub(crate) fn joined_record(conn: &Connection, document: i64) -> Result<bool> {
    let Some(ident) = ident_of(conn, "document", document)? else {
        return Ok(false);
    };
    let kept: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_alias')",
        [],
        |r| r.get(0),
    )?;
    if !kept {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM ident_alias WHERE kind='document' AND ident=?1)",
        [ident],
        |r| r.get(0),
    )?)
}

/// Whether `mutation`, a change already in the copy being built (its
/// exchange published it and stopped before this library adopted it), is a
/// creation of a manual record whose version here is that very record
/// ([`converged_rows`]): what it made there is what it found, and counts as
/// such for this library (review of `723fcc6`, finding 3).
pub(crate) fn same_creation_here(conn: &Connection, mutation: &IntranetMutation) -> bool {
    match mutation {
        IntranetMutation::ImportCapture { capture } => matches!(
            crate::storage::creation_here(conn, capture),
            Ok(crate::storage::CreationHere::Same { .. })
        ),
        _ => false,
    }
}

/// Binds each identity a replayed creation carried for a row it found
/// already made by the same creation ([`converged_rows`]) to the identity
/// that row holds (see [`bind_carried`]). How many were bound.
fn bind_converged(
    conn: &Connection,
    carried: &[SlotIdent],
    mutation: &IntranetMutation,
    reply: &MutationReply,
) -> Result<usize> {
    let mut bound = 0;
    for (kind, slot, row) in converged_rows(conn, mutation, reply)? {
        if bind_carried(conn, carried, kind, slot, row)? {
            bound += 1;
        }
    }
    Ok(bound)
}

/// Binds the identity `carried` holds for the slot (`kind`, `slot`) to the
/// identity row `row` holds, as a late receipt binds it ([`bind_inserted`]):
/// the row keeps its own (it is published already), and what later changes
/// prove by the carried one resolves to it (frozen rule 9a: only in the
/// temporary library of a folder exchange, for a row the same creation
/// made). Only when no row holds the carried identity and it is bound to
/// nothing yet (the first binding stays). Whether it was bound.
pub(crate) fn bind_carried(
    conn: &Connection,
    carried: &[SlotIdent],
    kind: &str,
    slot: &str,
    row: i64,
) -> Result<bool> {
    let Some(ident) = carried
        .iter()
        .find(|c| c.kind == kind && c.slot == slot)
        .map(|c| &c.ident)
    else {
        return Ok(false);
    };
    let Some(there) = ident_of(conn, kind, row)? else {
        return Ok(false);
    };
    let held: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM item_ident WHERE ident=?1)",
        [ident],
        |r| r.get(0),
    )?;
    if held || there == *ident || alias_of(conn, kind, ident)?.is_some() {
        return Ok(false);
    }
    ensure_aliases(conn)?;
    conn.execute(
        "INSERT OR IGNORE INTO ident_alias(kind,alias,ident) VALUES(?1,?2,?3)",
        params![kind, ident, there],
    )?;
    Ok(true)
}

/// Failure and pause points for the tests of the migration.
#[cfg(any(test, feature = "test-support"))]
pub mod hooks {
    use std::cell::RefCell;
    type Pause = Box<dyn FnOnce()>;
    type Fault = Box<dyn FnOnce(&std::path::Path) -> anyhow::Result<()>>;
    type Peek = Box<dyn FnMut(&crate::storage::Store)>;
    type PathHook = Box<dyn FnOnce(&std::path::Path)>;
    thread_local! {
        /// Runs once, in `Store::open`, after the `ensure_*` steps and before
        /// the 21→22 step.
        pub static AFTER_ENSURE: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once in `Store::open`, after the version was read and right
        /// before the transaction of the opening begins.
        pub static BEFORE_OPEN_TX: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once in `Store::open`, when a library whose update failed is
        /// about to be stamped (before it reads the number it stamps over).
        pub static BEFORE_STAMP: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once in `Store::open`, right before the journal is switched to
        /// WAL (after the transaction of the opening).
        pub static BEFORE_JOURNAL: RefCell<Option<Pause>> = RefCell::new(None);
        /// The wait for the lock (milliseconds) of the next opening on this
        /// thread, instead of five seconds.
        pub static OPEN_BUSY_MS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
        /// Runs once inside the 21→22 transaction, after the guards were
        /// rewritten and before the commit; an error aborts the migration.
        pub static BEFORE_MIGRATION_COMMIT: RefCell<Option<Fault>> = RefCell::new(None);
        /// How far ahead the clock of the new tries of the update runs on
        /// this thread (N3a2: at most one a minute).
        pub static RETRY_CLOCK_AHEAD: std::cell::Cell<std::time::Duration> =
            const { std::cell::Cell::new(std::time::Duration::ZERO) };
        /// Runs once before the shadows of the consult mode are made; an
        /// error makes them fail.
        pub static BEFORE_SHADOWS: RefCell<Option<Fault>> = RefCell::new(None);
        /// Sees the temporary library of a folder exchange right before it
        /// is exported.
        pub static PEEK_TEMP: RefCell<Option<Peek>> = RefCell::new(None);
        /// Runs once in `queue_locally_as`, after the change applied here
        /// was committed with its queue entry (released into the enclosing
        /// transaction when there is one: a card resolved in the shared
        /// folder).
        pub static AFTER_LOCAL_COMMIT: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once in `queue_locally_as`, inside its transaction, after the
        /// change was applied here and its queue entry written, before both
        /// commit.
        pub static BEFORE_QUEUE_COMMIT: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once while the text of a file is extracted: the file of an
        /// example (`extract_attachment_text`) or a PDF of an import
        /// (`import_bundle_to`).
        pub static DURING_EXTRACTION: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once right after the current analysis of a document was
        /// read (`storage::current_analysis_row`).
        pub static AFTER_ANALYSIS_SELECT: RefCell<Option<Pause>> = RefCell::new(None);
        /// The next capture of identities fails once.
        pub static FAIL_CAPTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The next read of the log of inserted rows fails once.
        pub static FAIL_LOG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The next rekey fails once.
        pub static FAIL_REKEY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Counts down the files of the e-mail being imported: attaching
        /// the one that takes it from 1 fails.
        pub static FAIL_MAIL_FILE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// The date in the name of the copy made before the 21→22 step.
        pub static MIGRATION_STAMP: RefCell<Option<String>> = const { RefCell::new(None) };
        /// Runs once when the copy before the 21→22 step is written and
        /// checked, before it gets its final name.
        pub static MIGRATION_COPY_WRITTEN: RefCell<Option<Pause>> = RefCell::new(None);
        /// What the measure of free space answers (once).
        pub static FREE_SPACE: RefCell<Option<std::io::Result<u64>>> = const { RefCell::new(None) };
        /// Whether a folder exchange of this thread may promote the folder
        /// to format 9. The product always may; the tests of the old
        /// exchange (format 8) keep it off, the tests of F2b turn it on.
        pub static PROMOTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Runs once in a promotion, after the files of format 9 were
        /// written (and the floor raised) and before the stubs and the
        /// local adoption.
        pub static AFTER_NINE_WRITTEN: RefCell<Option<Pause>> = RefCell::new(None);
        /// The next promotion stops (as a crash would) right after the
        /// files of format 9 were written.
        pub static CRASH_AFTER_NINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Runs once right before a transport file is renamed into place,
        /// with its path.
        pub static BEFORE_RENAME: RefCell<Option<PathHook>> = RefCell::new(None);
        /// Runs once in a folder exchange, right before the folders are
        /// written.
        pub static BEFORE_FOLDER_WRITE: RefCell<Option<Pause>> = RefCell::new(None);
        /// Runs once in a folder exchange, right before the local adoption.
        pub static BEFORE_ADOPTION: RefCell<Option<Pause>> = RefCell::new(None);
        /// The next export of identities leaves one triple out.
        pub static DROP_TRIPLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The next adoption of a team client's exchange (after its queue was
        /// sent) fails before it begins.
        pub static FAIL_TEAM_ADOPTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Runs once in this thread right before the transaction of the
        /// next import (`import_capture_core`), on the library it writes:
        /// after whatever resolved the import's record, before it is
        /// written (the window of adendo §9, R2-09).
        pub static BEFORE_IMPORT_TX: RefCell<Option<ConnHook>> = RefCell::new(None);
    }

    type ConnHook = Box<dyn FnOnce(&rusqlite::Connection)>;

    /// Arms [`BEFORE_IMPORT_TX`] in this thread.
    pub fn before_import_tx(hook: impl FnOnce(&rusqlite::Connection) + 'static) {
        BEFORE_IMPORT_TX.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
    }

    /// Library files a fault is armed for, each once (tests run in
    /// parallel: one test never takes or clears another's).
    #[derive(Default)]
    pub struct Armed(std::sync::Mutex<Vec<std::path::PathBuf>>);

    impl Armed {
        pub const fn new() -> Self {
            Self(std::sync::Mutex::new(Vec::new()))
        }

        /// Arms the fault for the library at `path`.
        pub fn arm(&self, path: &std::path::Path) {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(path.to_path_buf());
        }

        /// Takes the fault armed for `path`, if any (it fires once).
        pub fn take(&self, path: Option<&std::path::Path>) -> bool {
            let Some(path) = path else { return false };
            let mut armed = self.0.lock().unwrap_or_else(|e| e.into_inner());
            match armed.iter().position(|p| p == path) {
                Some(at) => {
                    armed.remove(at);
                    true
                }
                None => false,
            }
        }

        /// Disarms the fault of `path`: whether it was still armed (it
        /// never fired).
        pub fn disarm(&self, path: &std::path::Path) -> bool {
            self.take(Some(path))
        }
    }

    /// The library file of a main computer whose next answer to a change
    /// carries a snapshot with a broken identity (its server runs on
    /// another thread).
    pub static CORRUPT_MUTATED: Armed = Armed::new();

    /// The library file of a main computer that falls (its connection
    /// thread panics, as a crash would: no answer) at its next rekey of a
    /// carried change, after the change's own effect was committed.
    pub static CRASH_BEFORE_REKEY: Armed = Armed::new();

    pub(crate) fn crash_before_rekey(conn: &rusqlite::Connection) {
        if CRASH_BEFORE_REKEY.take(conn.path().map(std::path::Path::new)) {
            panic!("queda injetada antes da troca de identidades (teste)");
        }
    }

    /// The library file of a main computer whose next rekey of a carried
    /// change fails with an error (it still answers), after the change's
    /// own effect was committed.
    pub static FAIL_REKEY_AT: Armed = Armed::new();

    pub(crate) fn fail_rekey_at(conn: &rusqlite::Connection) -> anyhow::Result<()> {
        if FAIL_REKEY_AT.take(conn.path().map(std::path::Path::new)) {
            anyhow::bail!("falha injetada na troca de identidades do principal (teste)");
        }
        Ok(())
    }

    /// The library file of a main computer whose next change fails after
    /// its effect and its receipt, before their commit.
    pub static FAIL_BEFORE_COMMIT: Armed = Armed::new();

    /// The library file of a main computer whose next change fails after
    /// the commit, before the answer is formed.
    pub static FAIL_AFTER_COMMIT: Armed = Armed::new();

    pub(crate) fn fail_host(armed: &Armed, conn: &rusqlite::Connection) -> anyhow::Result<()> {
        if armed.take(conn.path().map(std::path::Path::new)) {
            anyhow::bail!("queda injetada no principal (teste)");
        }
        Ok(())
    }

    /// See [`FAIL_MAIL_FILE`].
    pub(crate) fn fail_mail_file() -> anyhow::Result<()> {
        let left = FAIL_MAIL_FILE.with(|h| h.get());
        if left > 0 {
            FAIL_MAIL_FILE.with(|h| h.set(left - 1));
            anyhow::ensure!(left > 1, "falha injetada no anexo do e-mail (teste)");
        }
        Ok(())
    }

    /// The library file of a main computer that processes its next change
    /// (`Mutate`) and drops the answer (the connection closes without it).
    pub static DROP_REPLY: Armed = Armed::new();

    pub(crate) fn drop_reply(db: &std::path::Path) -> bool {
        DROP_REPLY.take(Some(db))
    }

    /// The library file of a main computer whose next answer to a change
    /// carries no proof (as a receipt of an older Ponte, or one whose
    /// recording failed).
    pub static DROP_PROOF: Armed = Armed::new();

    /// Every request a main computer answered, as (library file, name of
    /// the request inside the protocol V2).
    pub static RPC_SEEN: std::sync::Mutex<Vec<(std::path::PathBuf, String)>> =
        std::sync::Mutex::new(Vec::new());

    /// How many requests named `name` the main computer of `db` answered.
    pub fn rpc_count(db: &std::path::Path, name: &str) -> usize {
        RPC_SEEN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(p, n)| p == db && n == name)
            .count()
    }

    /// Main computers (by library file) that answer `Ping` as a Ponte that
    /// does not check the frame of an edit (0.53).
    pub static WITHOUT_FRAME_CHECK: std::sync::Mutex<Vec<std::path::PathBuf>> =
        std::sync::Mutex::new(Vec::new());

    /// The answer as the main computer of `db` serves it (see
    /// [`WITHOUT_FRAME_CHECK`]).
    pub(crate) fn as_served(
        db: &std::path::Path,
        mut answered: (u16, crate::intranet::RpcResponse),
    ) -> (u16, crate::intranet::RpcResponse) {
        let old = WITHOUT_FRAME_CHECK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|p| p == db);
        if let crate::intranet::RpcResponse::Pong { checks_frames, .. } = &mut answered.1 {
            *checks_frames &= !old;
        }
        answered
    }

    type MutateHook = Box<dyn FnOnce(&mut crate::storage::Store) + Send>;

    /// Runs once on the main computer of that library file, when a change
    /// arrives (`Mutate`) and before anything of it is checked or resolved.
    static BEFORE_MUTATE: std::sync::Mutex<Vec<(std::path::PathBuf, MutateHook)>> =
        std::sync::Mutex::new(Vec::new());

    /// Arms [`BEFORE_MUTATE`] for the main computer of `db`.
    pub fn arm_before_mutate(db: &std::path::Path, hook: MutateHook) {
        BEFORE_MUTATE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((db.to_path_buf(), hook));
    }

    /// Whether the hook of `db` is still armed (never ran); disarms it.
    pub fn before_mutate_armed(db: &std::path::Path) -> bool {
        let mut armed = BEFORE_MUTATE.lock().unwrap_or_else(|e| e.into_inner());
        match armed.iter().position(|(p, _)| p == db) {
            Some(at) => {
                drop(armed.remove(at));
                true
            }
            None => false,
        }
    }

    pub(crate) fn before_mutate(store: &mut crate::storage::Store) {
        let hook = {
            let mut armed = BEFORE_MUTATE.lock().unwrap_or_else(|e| e.into_inner());
            let at = store
                .conn
                .path()
                .and_then(|p| armed.iter().position(|(t, _)| t == std::path::Path::new(p)));
            at.map(|at| armed.remove(at).1)
        };
        if let Some(hook) = hook {
            hook(store);
        }
    }
}

/// Helpers for tests of this crate and of the phone core.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::KINDS;
    use anyhow::{Context, Result};
    use rusqlite::Connection;
    use std::path::Path;

    /// `sqlite_master` of a fresh library of schema 21 (Ponte 0.51), as
    /// (type, name, table, sql), dumped from that build.
    const SCHEMA_21: &str = include_str!("../tests/fixtures/esquema-acervo-21.json");

    /// Every identity of a library, by (kind, row).
    pub fn all_idents(
        store: &crate::storage::Store,
    ) -> std::collections::BTreeMap<(String, i64), String> {
        store
            .conn
            .prepare("SELECT kind,row_id,ident FROM item_ident")
            .and_then(|mut s| {
                s.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn schema_21() -> Vec<(String, String, String, Option<String>)> {
        serde_json::from_str(SCHEMA_21).expect("esquema-acervo-21.json")
    }

    fn raw(path: &Path) -> Result<Connection> {
        let conn = Connection::open(path).context("abrir o acervo")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.create_scalar_function(
            "ponte_client_schema",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
                | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
            |_| Ok(99i64),
        )?;
        // The one order of versions reads moments with this build's
        // converter (the invariants read the current note by it).
        super::register_functions(&conn)?;
        Ok(conn)
    }

    /// Turns a library of this build back into what Ponte 0.51 (schema 21)
    /// writes: the F2a tables go, every trigger is replaced by the triggers
    /// of [`schema_21`], and `user_version` is 21. The rows are kept.
    pub fn downgrade_to_21(path: &Path) -> Result<()> {
        let conn = raw(path)?;
        let tx = conn.unchecked_transaction()?;
        let triggers: Vec<String> = tx
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for name in triggers {
            tx.execute_batch(&format!("DROP TRIGGER \"{name}\";"))?;
        }
        tx.execute_batch(
            "DROP TABLE IF EXISTS item_ident; DROP TABLE IF EXISTS current_pointer; DROP TABLE IF EXISTS ident_state; DROP TABLE IF EXISTS ident_meta; DROP TABLE IF EXISTS manual_number_high; DROP TABLE IF EXISTS purge_marks;",
        )?;
        drop_lazy_tables(&tx)?;
        rebuild_trash_as_21(&tx)?;
        for (kind, _, _, sql) in schema_21() {
            if kind == "trigger" {
                tx.execute_batch(&sql.expect("trigger sql"))?;
            }
        }
        tx.execute_batch("PRAGMA user_version=21;")?;
        tx.commit()?;
        Ok(())
    }

    /// The tables the 0.54 makes when it migrates (the receipts of the plans,
    /// the durable logs of the identities) that a fresh library of 21 or 22
    /// does not have: they are made the first time a command needs them.
    const LAZY_TABLES: [&str; 7] = [
        "plan_import_log",
        "plan_revision_log",
        "ident_meta",
        "id_high",
        "carry_log",
        "ident_alias",
        "gone_documents",
    ];

    fn drop_lazy_tables(tx: &Connection) -> Result<()> {
        tx.execute_batch(
            "DROP TABLE IF EXISTS plan_import_log; DROP TABLE IF EXISTS plan_revision_log;
             DROP TABLE IF EXISTS ident_meta; DROP TABLE IF EXISTS id_high;
             DROP TABLE IF EXISTS carry_log; DROP TABLE IF EXISTS ident_alias;
             DROP TABLE IF EXISTS gone_documents;",
        )?;
        Ok(())
    }

    /// The Lixeira table as the library of schema 21 and 22 has it (four
    /// kinds, no uid, passage or aliases); the rows of the four kinds stay.
    /// Every trigger has been dropped by the caller.
    fn rebuild_trash_as_21(tx: &Connection) -> Result<()> {
        let table = schema_21()
            .into_iter()
            .find(|(kind, name, _, _)| kind == "table" && name == "trash")
            .and_then(|(_, _, _, sql)| sql)
            .expect("trash of schema 21");
        let index = schema_21()
            .into_iter()
            .find(|(kind, name, _, _)| kind == "index" && name == "trash_document")
            .and_then(|(_, _, _, sql)| sql)
            .expect("trash index of schema 21");
        tx.execute_batch(&format!(
            "CREATE TEMP TABLE trash_keep AS SELECT kind,item_id,document_id,deleted_at FROM trash WHERE kind IN ('document','capture','task','attachment');
             DROP TABLE trash;
             {table};
             INSERT INTO trash(kind,item_id,document_id,deleted_at) SELECT kind,item_id,document_id,deleted_at FROM temp.trash_keep;
             DROP TABLE temp.trash_keep;
             {index};"
        ))?;
        Ok(())
    }

    /// Turns a library of schema 23 back into what Ponte 0.52 and 0.53
    /// (schema 22) write: the tables of 23 go, the Lixeira table goes back
    /// to its four kinds, the guards carry 22 and `user_version` is 22. The
    /// rows are kept. A library already at 22 stays as it is.
    pub fn downgrade_to_22(path: &Path) -> Result<()> {
        let conn = raw(path)?;
        let tx = conn.unchecked_transaction()?;
        let triggers: Vec<(String, String)> = tx
            .prepare("SELECT name,sql FROM sqlite_master WHERE type='trigger' AND sql IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (name, _) in &triggers {
            tx.execute_batch(&format!("DROP TRIGGER \"{name}\";"))?;
        }
        tx.execute_batch(
            "DROP TABLE IF EXISTS manual_number_high; DROP TABLE IF EXISTS purge_marks;",
        )?;
        drop_lazy_tables(&tx)?;
        rebuild_trash_as_21(&tx)?;
        for (name, sql) in triggers {
            // (a trigger that names a table that went goes with it)
            if ["manual_number_high", "purge_marks"]
                .into_iter()
                .chain(LAZY_TABLES)
                .any(|table| name.contains(table) || sql.contains(table))
            {
                continue;
            }
            tx.execute_batch(&sql.replace("_v23_", "_v22_").replace("< 23 ", "< 22 "))?;
        }
        tx.execute_batch("PRAGMA user_version=22;")?;
        tx.commit()?;
        Ok(())
    }

    pub fn user_version(path: &Path) -> Result<i64> {
        Ok(raw(path)?.pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    /// The current analysis of a document as the product chooses it, by the
    /// product's own read (`storage::current_analysis_row`, with the
    /// document's current version).
    pub fn current_analysis(conn: &Connection, document: i64) -> Result<Option<i64>> {
        let current: Option<i64> = conn.query_row(
            "SELECT latest_capture_id FROM documents WHERE id=?1",
            [document],
            |r| r.get(0),
        )?;
        Ok(
            crate::storage::current_analysis_row(conn, document, current.unwrap_or(0))?
                .map(|(id, _)| id),
        )
    }

    /// The current note of a document as the product chooses it: the
    /// order of the product's read (`storage::current_note_query`, the one
    /// order of versions of this library).
    pub fn current_note(conn: &Connection, document: i64) -> Result<Option<i64>> {
        Ok(conn.query_row(
            &format!(
                "SELECT {}",
                super::current_note_sql("?1", super::has_idents(conn)?)
            ),
            [document],
            |r| r.get(0),
        )?)
    }

    /// Every way the library breaks the F2a invariants, in words: each row
    /// of the twelve kinds has exactly one well-formed identity and no
    /// identity names a missing row; each document has one pointer row,
    /// whose note is the current note and whose analysis is the current
    /// analysis, both as the product reads them; no pointer row names a
    /// missing document.
    pub fn invariant_problems(conn: &Connection) -> Result<Vec<String>> {
        let mut problems = Vec::new();
        let count = |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
        for (kind, table) in KINDS {
            let missing = count(&format!(
                "SELECT count(*) FROM {table} t WHERE NOT EXISTS(SELECT 1 FROM item_ident i WHERE i.kind='{kind}' AND i.row_id=t.id)"
            ))?;
            let extra = count(&format!(
                "SELECT count(*) FROM item_ident i WHERE i.kind='{kind}' AND NOT EXISTS(SELECT 1 FROM {table} t WHERE t.id=i.row_id)"
            ))?;
            if missing > 0 {
                problems.push(format!("{missing} linha(s) de {table} sem identidade"));
            }
            if extra > 0 {
                problems.push(format!("{extra} identidade(s) de {kind} sem linha"));
            }
        }
        let known: Vec<String> = KINDS.iter().map(|(k, _)| format!("'{k}'")).collect();
        let unknown = count(&format!(
            "SELECT count(*) FROM item_ident WHERE kind NOT IN ({})",
            known.join(",")
        ))?;
        if unknown > 0 {
            problems.push(format!("{unknown} identidade(s) de tipo desconhecido"));
        }
        let malformed = count(
            "SELECT count(*) FROM item_ident WHERE length(ident)<>32 OR ident GLOB '*[^0-9a-f]*'",
        )?;
        if malformed > 0 {
            problems.push(format!("{malformed} identidade(s) mal formada(s)"));
        }
        let orphans = count(
            "SELECT count(*) FROM current_pointer p WHERE NOT EXISTS(SELECT 1 FROM documents d WHERE d.id=p.document_id)",
        )?;
        if orphans > 0 {
            problems.push(format!("{orphans} ponteiro(s) de documento inexistente"));
        }
        let documents: Vec<i64> = conn
            .prepare("SELECT id FROM documents ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for doc in documents {
            let pointer: Option<(Option<i64>, Option<i64>)> =
                rusqlite::OptionalExtension::optional(conn.query_row(
                    "SELECT note_id,analysis_id FROM current_pointer WHERE document_id=?1",
                    [doc],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                ))?;
            let Some((note, analysis)) = pointer else {
                problems.push(format!("documento {doc} sem ponteiro"));
                continue;
            };
            let newest_note = current_note(conn, doc)?;
            if note != newest_note {
                problems.push(format!(
                    "documento {doc}: nota atual {note:?}, a regra dá {newest_note:?}"
                ));
            }
            let current = current_analysis(conn, doc)?;
            if analysis != current {
                problems.push(format!(
                    "documento {doc}: análise atual {analysis:?}, a regra dá {current:?}"
                ));
            }
        }
        Ok(problems)
    }

    /// The invariants after every step of the F1 characterization tests
    /// (`f1_inventory`), which run unchanged: called by the product, in
    /// this crate's tests only, after each change queued and each exchange;
    /// it acts on the threads of those tests alone (a test runs on a thread
    /// named after it) and on a library of schema 22.
    #[cfg(test)]
    pub(crate) fn check_f1_step(conn: &Connection, step: &str) {
        let thread = std::thread::current();
        let Some(name) = thread.name().filter(|n| n.starts_with("f1_inventory::")) else {
            return;
        };
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap_or(0);
        if version < crate::storage::LIBRARY_SCHEMA {
            return;
        }
        let problems = invariant_problems(conn).unwrap();
        assert!(
            problems.is_empty(),
            "{name}, depois de {step}: {problems:?}"
        );
        F1_STEPS_CHECKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// How many F1 steps `check_f1_step` checked in this run (a test makes
    /// sure the hook is not idle).
    #[cfg(test)]
    pub(crate) static F1_STEPS_CHECKED: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    /// For the phone core: `user_version`, the invariant problems and the
    /// number of identities of the library at `path`.
    pub fn check_library(path: &Path) -> Result<(i64, Vec<String>, i64)> {
        let conn = raw(path)?;
        let version = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let problems = invariant_problems(&conn)?;
        let idents = conn.query_row("SELECT count(*) FROM item_ident", [], |r| r.get(0))?;
        Ok((version, problems, idents))
    }
}
