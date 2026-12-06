//! The trash: reversible deletion of documents, versions, tasks and
//! attachments (payloads and links stay in place), restoration, and the
//! permanent purge, on request or after the retention chosen by the person.
use crate::{model::Capture, protection, storage::Store, tasks::Task};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Document,
    Capture,
    Task,
    Attachment,
    /// Atendimento, endereçado por identidade como os de cima.
    Saiop,
    /// Endereçados por uid (F6a): `item_id` é a linha local.
    Project,
    Category,
    ResourceUse,
}
impl Kind {
    pub const ALL: [Kind; 8] = [
        Self::Document,
        Self::Capture,
        Self::Task,
        Self::Attachment,
        Self::Saiop,
        Self::Project,
        Self::Category,
        Self::ResourceUse,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Capture => "capture",
            Self::Task => "task",
            Self::Attachment => "attachment",
            Self::Saiop => "saiop",
            Self::Project => "project",
            Self::Category => "category",
            Self::ResourceUse => "resource_use",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Document => "Documento",
            Self::Capture => "Captura",
            Self::Task => "Tarefa",
            Self::Attachment => "Anexo",
            Self::Saiop => "Atendimento",
            Self::Project => "Projeto",
            Self::Category => "Categoria",
            Self::ResourceUse => "Reserva/uso",
        }
    }
    pub fn parse(value: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|k| k.key() == value)
            .context("Tipo de item inválido na lixeira.")
    }
    /// A kind a change names by number (`TrashItem`, `RestoreItem`,
    /// `PurgeTrash`): never one addressed by uid.
    pub(crate) fn parse_by_number(value: &str) -> Result<Self> {
        let kind = Self::parse(value)?;
        ensure!(!kind.by_uid(), "Tipo de item inválido na lixeira.");
        Ok(kind)
    }
    /// A kind a change names by uid, and the local row of `uid` (if any).
    pub(crate) fn row_by_uid(
        conn: &Connection,
        value: &str,
        uid: &str,
    ) -> Result<(Self, Option<i64>)> {
        let kind = Self::parse(value)?;
        ensure!(kind.by_uid(), "Tipo de item inválido na lixeira.");
        Ok((kind, row_of_uid(conn, kind, uid)?))
    }
    /// The table of the item's own row.
    pub fn table(self) -> &'static str {
        match self {
            Self::Document => "documents",
            Self::Capture => "captures",
            Self::Task => "tasks",
            Self::Attachment => "attachments",
            Self::Saiop => "saiop_attendances",
            Self::Project => "projects",
            Self::Category => "categories",
            Self::ResourceUse => "resource_uses",
        }
    }
    /// Addressed by uid (in the mutations and the snapshot), not by number.
    pub fn by_uid(self) -> bool {
        matches!(self, Self::Project | Self::Category | Self::ResourceUse)
    }
}

/// The local row of the item `uid` of a kind addressed by uid.
pub fn row_of_uid(conn: &Connection, kind: Kind, uid: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            &format!("SELECT id FROM {} WHERE uid=?1", kind.table()),
            [uid],
            |r| r.get(0),
        )
        .optional()?)
}

/// Runs `write` in the caller's transaction with the Lixeira rows of `items`
/// lifted and put back unchanged, so that the guards let the final effect
/// clear a link in an item in the Lixeira (RF7).
pub(crate) fn with_lifted<T>(
    tx: &Connection,
    items: &[(&str, i64)],
    write: impl FnOnce() -> Result<T>,
) -> Result<T> {
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS lifted_trash AS SELECT * FROM main.trash WHERE 0",
    )?;
    for (kind, id) in items {
        for sql in [
            "INSERT INTO temp.lifted_trash SELECT * FROM main.trash WHERE kind=?1 AND item_id=?2",
            "DELETE FROM main.trash WHERE kind=?1 AND item_id=?2",
        ] {
            tx.execute(sql, params![kind, id])?;
        }
    }
    let out = write()?;
    tx.execute_batch(
        "INSERT INTO main.trash SELECT * FROM temp.lifted_trash; DELETE FROM temp.lifted_trash;",
    )?;
    Ok(out)
}
/// The final effect on every task (RF7), in the Lixeira or not: one `change`
/// edits gets a new version. Returns how many.
pub(crate) fn rewrite_tasks(
    tx: &Connection,
    actor: &str,
    action: &str,
    change: impl Fn(&mut Task) -> bool,
) -> Result<usize> {
    let rows = tx
        .prepare("SELECT id,document_id,payload FROM tasks")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<(i64, Option<i64>, Vec<u8>)>>>()?;
    let mut count = 0;
    for (id, document, blob) in rows {
        // An unreadable task stays as it is: it never holds the effect back.
        let Some(mut task) = protection::unseal(&blob)
            .ok()
            .and_then(|b| serde_json::from_slice::<Task>(&b).ok())
        else {
            continue;
        };
        if !change(&mut task) {
            continue;
        }
        let blob = protection::seal(&serde_json::to_vec(&task)?)?;
        with_lifted(
            tx,
            &[("task", id), ("document", document.unwrap_or(0))],
            || {
                tx.execute("UPDATE tasks SET payload=?1 WHERE id=?2", params![blob, id])?;
                Ok(())
            },
        )?;
        let details = format!(
            "Tirou um vínculo apagado de vez da tarefa \"{}\"",
            task.title
        );
        crate::intranet::record_mutation(tx, actor, "task", id, None, action, document, &details)?;
        count += 1;
    }
    Ok(count)
}
/// The uids in the Lixeira of a kind by uid (lists leave them out, RF7).
pub fn trashed_uids(conn: &Connection, kind: Kind) -> Result<BTreeSet<String>> {
    let mut statement = conn.prepare("SELECT uid FROM trash WHERE kind=?1 AND uid IS NOT NULL")?;
    let rows = statement.query_map([kind.key()], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
/// An edit of a project or a category in the Lixeira (§6.4): refused here,
/// a card where it is replayed; it never restores the item.
pub const PROJECT_IN_TRASH: &str =
    "O projeto está na Lixeira. Restaure-o em Ajustes ▸ Lixeira antes de alterá-lo.";
pub const CATEGORY_IN_TRASH: &str =
    "A categoria está na Lixeira. Restaure-a em Ajustes ▸ Lixeira antes de alterá-la.";
/// Refuses with `message` when the item `uid` of `kind` is in the Lixeira.
pub(crate) fn require_out_of_trash(
    conn: &Connection,
    kind: Kind,
    uid: &str,
    message: &str,
) -> Result<()> {
    let inside: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM trash WHERE kind=?1 AND uid=?2)",
        params![kind.key(), uid],
        |r| r.get(0),
    )?;
    ensure!(!inside, "{message}");
    Ok(())
}
/// The passage of an old deletion turned into a move (RF10): derived from
/// the uid of the change, so every replay of it gives the same one.
pub(crate) fn converted_passage(change: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(format!("ponte-passagem-conv\n{change}").as_bytes())
    )
}
/// The label a queued change of the Lixeira by uid keeps, with the name
/// of its item as this library has it (the card of a restoration of an
/// item purged elsewhere says it, §6.4).
pub(crate) fn queue_label(
    conn: &Connection,
    mutation: &crate::intranet::IntranetMutation,
) -> Option<String> {
    use crate::intranet::IntranetMutation as M;
    let (verb, kind, uid) = match mutation {
        M::TrashByUid { kind, uid, .. } => ("Mover para a lixeira", kind, uid),
        M::RestoreByUid { kind, uid, .. } => ("Restaurar da lixeira", kind, uid),
        M::PurgeByUid { kind, uid, .. } => ("Apagar de vez da lixeira", kind, uid),
        _ => return None,
    };
    let kind = Kind::parse(kind).ok()?;
    let id = row_of_uid(conn, kind, uid).ok()??;
    Some(format!("{verb}: {}", other_label(conn, kind, id).ok()?))
}
/// The uid of the local row `id` of a kind addressed by uid.
pub fn uid_of_row(conn: &Connection, kind: Kind, id: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            &format!("SELECT uid FROM {} WHERE id=?1", kind.table()),
            [id],
            |r| r.get(0),
        )
        .optional()?)
}

/// A purge met the item in the Lixeira in a later stay than the one it was
/// asked for (RF9): nothing is purged.
pub const PURGE_OTHER_PASSAGE: &str = "O item voltou para a Lixeira depois desta exclusão definitiva ter sido pedida; esta exclusão era da vez anterior e nada foi apagado.";
/// A restoration met the item in the Lixeira in another stay (RF9).
pub const RESTORE_OTHER_PASSAGE: &str =
    "O item foi mandado de novo para a Lixeira depois; esta restauração era da vez anterior.";
/// A restoration met nothing: the item was purged.
pub const RESTORE_GONE: &str = "O item já foi apagado de vez em outro aparelho";
#[derive(Clone)]
pub struct Target {
    pub kind: Kind,
    pub id: i64,
}
pub struct Plan {
    pub target: Target,
    pub document: Option<i64>,
    pub label: String,
    pub explanation: String,
    pub blocker: Option<String>,
    pub replacement: Option<i64>,
}
#[derive(Clone)]
pub struct Entry {
    pub target: Target,
    pub document: Option<i64>,
    pub label: String,
    pub deleted_at: String,
    pub parent_trashed: bool,
    /// What to look for: the number and title of a document, the title of
    /// a task, the file name of an attachment.
    pub name: String,
    /// What it hangs from, in words ("Documento: ORG-… — título",
    /// "Tarefa sem documento", "Anexo da tarefa …"); may be empty.
    pub belongs: String,
}

/// Where an item stands in the library, for telling the person before a
/// choice that cannot work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemState {
    Active,
    /// In the Lixeira since `deleted_at` (RFC 3339).
    Trashed {
        deleted_at: String,
    },
    /// Not in the library at all (nor in the Lixeira).
    Missing,
}
/// What the final effect of a purge took the link from (RF7, §6.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unlinked {
    pub tasks: usize,
    pub documents: usize,
    pub uses: usize,
}
/// A purge done: the document of the item and, when it was done here (not
/// by the main computer), what lost the link.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Purged {
    pub document: Option<i64>,
    pub unlinked: Option<Unlinked>,
}
/// The name in the Lixeira of an attendance without reference.
const NO_REFERENCE: &str = "Atendimento sem referência";
/// "Projeto “X” apagado de vez. 3 tarefas ficaram sem projeto." (§6.1),
/// for an item in the Lixeira called `name`; without the count (`None`, the
/// main computer purged it) only the first sentence.
pub fn purged_sentence(kind: Kind, name: &str, unlinked: Option<Unlinked>) -> String {
    let count = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    let u = unlinked.unwrap_or_default();
    match kind {
        Kind::Project => match u.tasks {
            0 => format!("Projeto “{name}” apagado de vez."),
            1 => format!("Projeto “{name}” apagado de vez. 1 tarefa ficou sem projeto."),
            n => format!("Projeto “{name}” apagado de vez. {n} tarefas ficaram sem projeto."),
        },
        Kind::Category => {
            let users = match (u.tasks, u.documents) {
                (0, 0) => return format!("Categoria “{name}” apagada de vez."),
                (t, 0) => count(t, "tarefa", "tarefas"),
                (0, d) => count(d, "documento", "documentos"),
                (t, d) => format!(
                    "{} e {}",
                    count(t, "tarefa", "tarefas"),
                    count(d, "documento", "documentos")
                ),
            };
            format!("Categoria “{name}” apagada de vez. Ela saiu de {users}.")
        }
        Kind::Saiop => {
            // "Atendimento sem referência" already says what it is.
            let named = match name {
                NO_REFERENCE => name.to_owned(),
                reference => format!("Atendimento {reference}"),
            };
            match crate::saiop::unlinked_sentence(u.uses) {
                lost if lost.is_empty() => format!("{named} apagado de vez."),
                lost => format!("{named} apagado de vez. {lost}."),
            }
        }
        Kind::ResourceUse => "Uso apagado de vez.".to_owned(),
        _ => "1 item apagado de vez.".to_owned(),
    }
}
/// One stay of an item addressed by uid in the Lixeira: what the
/// "Desfazer" of its move names (RF9), never a later stay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashStay {
    pub kind: Kind,
    pub uid: String,
    pub passage: String,
}
/// What the computer says of a "Desfazer" by stay ([`UndoFinds`]).
pub fn undo_sentence(finds: UndoFinds) -> &'static str {
    match finds {
        UndoFinds::Restored => "Item restaurado da Lixeira.",
        UndoFinds::Gone => "Não foi possível desfazer: o item já foi apagado de vez.",
        UndoFinds::NotInTrash => "Não há o que desfazer: o item já saiu da Lixeira, restaurado aqui ou em outro aparelho.",
        UndoFinds::LaterStay => "Não foi possível desfazer: o item saiu da Lixeira e voltou para ela depois. Se ainda for o caso, restaure-o em Ajustes ▸ Lixeira.",
    }
}
/// What the "Desfazer" of a move by uid found ([`Store::undo_trash_by_uid`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoFinds {
    Restored,
    /// Purged (or never here).
    Gone,
    /// Out of the Lixeira already: restored here or elsewhere.
    NotInTrash,
    /// In the Lixeira for a later stay than the one the "Desfazer" names.
    LaterStay,
}
/// A purge met an item that is live again: another device restored it.
pub const PURGE_RESTORED: &str = "O item foi restaurado da Lixeira ou alterado em outro aparelho e está em uso; por isso não foi apagado de vez.";
/// A purge met an item that left the Lixeira with the document or task it
/// belongs to (which went to the Lixeira on another device).
pub const PURGE_UNDER_TRASHED: &str = "O item não está mais na Lixeira por conta própria: o documento ou a tarefa a que ele pertence foi para a Lixeira em outro aparelho. Ele não foi apagado de vez.";
/// A purge whose record cannot be proven here (an older change, without
/// proofs, in a library addressed by identity): nothing is purged.
pub const PURGE_UNPROVEN: &str = "Não foi possível confirmar, neste acervo, qual item da Lixeira esta alteração apagaria de vez; nada foi apagado.";

/// What a purge of item `id` of `kind` finds in the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PurgeFinds {
    /// In the Lixeira: the purge applies.
    InTrash,
    /// Not in the library at all: already purged (here, or with its
    /// document); the purge's effect holds and nothing is deleted.
    Gone,
    /// Live again, outside the Lixeira: restored on another device.
    Live,
    /// Still here, out of the Lixeira but hidden with the document or task
    /// it belongs to, which is in the Lixeira.
    UnderTrashed,
}

/// What a purge of item `id` of `kind` finds on `conn` (see [`PurgeFinds`]).
/// A sentinel (0, negative) names no item: [`PurgeFinds::Gone`].
pub fn purge_finds(conn: &Connection, kind: Kind, id: i64) -> Result<PurgeFinds> {
    if id <= 0 {
        return Ok(PurgeFinds::Gone);
    }
    if contains(conn, kind, id)? {
        return Ok(PurgeFinds::InTrash);
    }
    let table = kind.table();
    let exists: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
        [id],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(PurgeFinds::Gone);
    }
    let live = match kind {
        Kind::Document => true,
        Kind::Capture => require_active_capture(conn, id).is_ok(),
        Kind::Task => require_active_task(conn, id).is_ok(),
        Kind::Attachment => {
            let owner: Option<(String, i64)> = conn
                .query_row(
                    "SELECT owner_kind,owner_id FROM attachments WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match owner {
                Some((kind, owner)) if kind == "document" => {
                    require_active_document(conn, owner).is_ok()
                }
                Some((kind, owner)) if kind == "task" => require_active_task(conn, owner).is_ok(),
                _ => true,
            }
        }
        _ => true,
    };
    Ok(if live {
        PurgeFinds::Live
    } else {
        PurgeFinds::UnderTrashed
    })
}

pub fn contains(conn: &Connection, kind: Kind, id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM trash WHERE kind=?1 AND item_id=?2)",
        params![kind.key(), id],
        |r| r.get(0),
    )?)
}
/// The order of the expiry and of "Esvaziar" (§6.2).
const PURGE_ORDER: &str = "CASE kind WHEN 'document' THEN 0 WHEN 'task' THEN 1 WHEN 'saiop' THEN 3 WHEN 'resource_use' THEN 4 WHEN 'project' THEN 5 WHEN 'category' THEN 6 ELSE 2 END";
/// A new passage through the Lixeira (RF9), made by whoever moves the item.
pub fn new_passage() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
/// The passage and the aliases of the stay of an item in the Lixeira.
pub fn stay(conn: &Connection, kind: Kind, id: i64) -> Result<Option<(String, Vec<String>)>> {
    Ok(stay_of(conn, kind, id)?.map(|(_, stay)| stay))
}
/// [`stay`], with the document the item hangs from in the Lixeira.
type Stay = (Option<i64>, (String, Vec<String>));
fn stay_of(conn: &Connection, kind: Kind, id: i64) -> Result<Option<Stay>> {
    Ok(conn
        .query_row(
            "SELECT document_id,passage,aliases FROM trash WHERE kind=?1 AND item_id=?2",
            params![kind.key(), id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?
        .map(|(document, passage, aliases)| {
            let aliases = aliases.split_whitespace().map(str::to_owned).collect();
            (document, (passage, aliases))
        }))
}
/// Whether `expected` names this stay: its passage or one of its aliases.
fn same_stay(stay: &(String, Vec<String>), expected: &str) -> bool {
    !expected.is_empty() && (stay.0 == expected || stay.1.iter().any(|a| a == expected))
}
/// The version of the item `id` of `kind` here now: what a move saw.
pub(crate) fn seen_version(conn: &Connection, kind: &str, id: i64) -> Result<i64> {
    let versions = version_id(conn, Kind::parse(kind)?, id)?;
    crate::intranet::version_of(conn, kind, versions)
}
/// The versions of every item here, by kind and the key of its versions:
/// the frame [`own_move_in_frame`] compares with.
pub(crate) type FrameVersions = std::collections::BTreeMap<(String, i64), i64>;
/// [`FrameVersions`] of the library on `conn`, as it is now.
pub(crate) fn frame_versions(conn: &Connection) -> Result<FrameVersions> {
    let mut statement = conn.prepare("SELECT kind,item_id,version FROM item_versions")?;
    let rows = statement.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
/// A move of this computer replayed on the very copy this computer last
/// matched (`frame`: the versions of that copy, before the replay; F6a,
/// §6.4). The move carries the version it saw here, which counts this
/// computer's own earlier changes of the item; when one of them became a
/// card, that version exists nowhere else. An item still at the version it
/// had in that copy was changed by nobody since (nor by a change replayed
/// before), so the move holds against what it is now. Anything else, or no
/// frame, goes as it came.
pub(crate) fn own_move_in_frame(
    conn: &Connection,
    mutation: crate::intranet::IntranetMutation,
    frame: Option<&FrameVersions>,
) -> Result<crate::intranet::IntranetMutation> {
    use crate::intranet::IntranetMutation as M;
    let Some(frame) = frame else {
        return Ok(mutation);
    };
    let unchanged = |kind: Kind, id: i64| -> Result<Option<i64>> {
        let key = version_id(conn, kind, id)?;
        let now = crate::intranet::version_of(conn, kind.key(), key)?;
        let then = frame
            .get(&(kind.key().to_owned(), key))
            .copied()
            .unwrap_or(0);
        Ok((then == now).then_some(now))
    };
    Ok(match mutation {
        M::TrashItem {
            kind,
            id,
            passage,
            expected_version: Some(seen),
        } => M::TrashItem {
            expected_version: Some(unchanged(Kind::parse_by_number(&kind)?, id)?.unwrap_or(seen)),
            kind,
            id,
            passage,
        },
        M::TrashByUid {
            kind,
            uid,
            passage,
            expected_version: Some(seen),
        } => {
            let now = match Kind::row_by_uid(conn, &kind, &uid)? {
                (found, Some(id)) => unchanged(found, id)?,
                (_, None) => None,
            };
            M::TrashByUid {
                expected_version: Some(now.unwrap_or(seen)),
                kind,
                uid,
                passage,
            }
        }
        other => other,
    })
}
/// The key of the versions of an item: its number, or the key of its uid.
fn version_id(conn: &Connection, kind: Kind, id: i64) -> Result<i64> {
    if !kind.by_uid() {
        return Ok(id);
    }
    Ok(uid_of_row(conn, kind, id)?.map_or(id, |uid| crate::work_templates::version_key(&uid)))
}
/// "O item já foi apagado de vez em outro aparelho em <data>.", with the
/// moment of its purge mark when there is one.
pub(crate) fn restore_gone(conn: &Connection, kind: &str, key: &str) -> anyhow::Error {
    let at: Option<String> = conn
        .query_row(
            "SELECT purged_at FROM purge_marks WHERE kind=?1 AND key=?2",
            [kind, key],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    match at {
        Some(at) => anyhow::anyhow!("{RESTORE_GONE} em {}.", crate::labels::datetime(&at)),
        None => anyhow::anyhow!("{RESTORE_GONE}."),
    }
}
/// Which change of the Lixeira a [`mutation_of`] builds.
#[derive(Clone, Copy)]
enum Step {
    Trash,
    Restore,
    Purge,
}
/// The change of `step` on `target` with `passage`, by uid where it applies.
fn mutation_of(
    conn: &Connection,
    target: &Target,
    step: Step,
    passage: String,
) -> Result<crate::intranet::IntranetMutation> {
    use crate::intranet::IntranetMutation as M;
    let kind = target.kind.key().to_owned();
    let id = target.id;
    // The move carries the version it saw (§6.4).
    let seen = match step {
        Step::Trash => Some(seen_version(conn, &kind, id)?),
        _ => None,
    };
    if target.kind.by_uid() {
        let uid = uid_of_row(conn, target.kind, id)?.context("Item não encontrado.")?;
        return Ok(match step {
            Step::Trash => M::TrashByUid {
                kind,
                uid,
                expected_version: seen,
                passage,
            },
            Step::Restore => M::RestoreByUid {
                kind,
                uid,
                expected_passage: passage,
            },
            Step::Purge => M::PurgeByUid {
                kind,
                uid,
                expected_passage: passage,
            },
        });
    }
    Ok(match step {
        Step::Trash => M::TrashItem {
            kind,
            id,
            passage,
            expected_version: seen,
        },
        Step::Restore => M::RestoreItem {
            kind,
            id,
            expected_passage: passage,
        },
        Step::Purge => M::PurgeTrash {
            kind,
            id,
            expected_passage: passage,
        },
    })
}
/// The document in the main computer's answer (none for the kinds by uid).
fn replied(reply: crate::intranet::MutationReply, what: &str) -> Result<Option<i64>> {
    match reply {
        crate::intranet::MutationReply::Id(doc) => Ok((doc != 0).then_some(doc)),
        crate::intranet::MutationReply::Unit => Ok(None),
        _ => anyhow::bail!("Resposta inesperada do computador principal ao {what}."),
    }
}
pub fn require_active_document(conn: &Connection, id: i64) -> Result<()> {
    ensure!(
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM documents WHERE id=?1)",
            [id],
            |r| r.get::<_, bool>(0)
        )?,
        "Documento não encontrado."
    );
    ensure!(
        !contains(conn, Kind::Document, id)?,
        "Documento na lixeira. Restaure-o antes de usar ou importar novamente."
    );
    Ok(())
}
pub fn require_active_capture(conn: &Connection, id: i64) -> Result<i64> {
    let doc: i64 = conn
        .query_row("SELECT document_id FROM captures WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .context("Versão importada não encontrada.")?;
    require_active_document(conn, doc)?;
    ensure!(
        !contains(conn, Kind::Capture, id)?,
        "Versão importada na lixeira. Restaure-a antes de usar."
    );
    Ok(doc)
}
/// The task must exist and be active; returns its document (`None` for a task
/// without document).
pub fn require_active_task(conn: &Connection, id: i64) -> Result<Option<i64>> {
    let doc: Option<i64> = conn
        .query_row("SELECT document_id FROM tasks WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .context("Tarefa não encontrada.")?;
    if let Some(doc) = doc {
        require_active_document(conn, doc)?;
    }
    ensure!(
        !contains(conn, Kind::Task, id)?,
        "Tarefa na lixeira. Restaure-a antes de editar."
    );
    Ok(doc)
}
pub(crate) fn register_refs(
    conn: &Connection,
    kind: &str,
    owner: i64,
    document: i64,
    base: i64,
    materials: &[crate::evidence::Source],
) -> Result<()> {
    let mut ids = BTreeSet::from([base]);
    ids.extend(materials.iter().map(|s| s.capture_id));
    for id in ids {
        conn.execute("INSERT OR IGNORE INTO capture_refs(capture_id,owner_kind,owner_id,owner_document) SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM captures WHERE id=?1)",params![id,kind,owner,document])?;
    }
    Ok(())
}
#[derive(Clone)]
struct TaskNode {
    id: i64,
    document_id: Option<i64>,
    dependencies: Vec<i64>,
    parent_task_id: Option<i64>,
}
fn all_tasks(conn: &Connection) -> Result<Vec<TaskNode>> {
    let count: i64 = conn.query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))?;
    ensure!(count <= 10000, "Há tarefas demais para esta operação.");
    let mut statement = conn.prepare("SELECT id,document_id,payload FROM tasks")?;
    let rows = statement.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, Option<i64>>(1)?,
            r.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    let mut tasks = Vec::new();
    for row in rows {
        let (id, doc, bytes) = row?;
        let Some(task) = crate::tasks::decode_task_or_skip_trashed(conn, id, &bytes)? else {
            continue;
        };
        tasks.push(TaskNode {
            id,
            document_id: doc,
            dependencies: task.dependencies,
            parent_task_id: task.parent_task_id,
        });
    }
    Ok(tasks)
}
/// Restoring a document makes its tasks active again: one that cannot be read
/// would break the list of tasks, so the document stays in the Lixeira and the
/// person is told why.
fn ensure_tasks_readable(conn: &Connection, document: i64) -> Result<()> {
    let mut statement = conn.prepare("SELECT id,payload FROM tasks WHERE document_id=?1")?;
    let rows = statement.query_map([document], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
    })?;
    for row in rows {
        let (id, bytes) = row?;
        let readable = protection::unseal(&bytes)
            .is_ok_and(|plain| serde_json::from_slice::<Task>(&plain).is_ok());
        ensure!(
            readable,
            "Este documento tem a tarefa nº {id}, que o Ponte não consegue ler; por isso ele continua na Lixeira e nada foi restaurado."
        );
    }
    Ok(())
}
fn active_tasks(conn: &Connection) -> Result<Vec<TaskNode>> {
    all_tasks(conn)?
        .into_iter()
        .filter_map(|task| {
            match (
                match task.document_id {
                    Some(document) => contains(conn, Kind::Document, document),
                    None => Ok(false),
                },
                contains(conn, Kind::Task, task.id),
            ) {
                (Ok(false), Ok(false)) => Some(Ok(task)),
                (Ok(_), Ok(_)) => None,
                (Err(e), _) | (_, Err(e)) => Some(Err(e)),
            }
        })
        .collect()
}
/// The document an item hangs from (`None` for a task without document and its
/// attachments, and for attachments of atendimentos and examples) and its label.
fn label(conn: &Connection, kind: Kind, id: i64) -> Result<(Option<i64>, String)> {
    match kind {
        Kind::Document => {
            let bytes:Vec<u8>=conn.query_row("SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",[id],|r|r.get(0))?;
            let capture: Capture = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            Ok((
                Some(id),
                format!("{} — {}", capture.document_number, capture.title),
            ))
        }
        Kind::Capture => {
            let (doc, bytes): (i64, Vec<u8>) = conn.query_row(
                "SELECT document_id,payload FROM captures WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let capture: Capture = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            Ok((
                Some(doc),
                format!(
                    "Versão importada #{id} — {} — {}",
                    capture.document_number,
                    crate::labels::datetime(&capture.captured_at)
                ),
            ))
        }
        Kind::Task => {
            let (doc, bytes): (Option<i64>, Vec<u8>) = conn.query_row(
                "SELECT document_id,payload FROM tasks WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let task: Task = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            Ok((doc, format!("Tarefa #{id} — {}", task.title)))
        }
        Kind::Attachment => {
            let (owner_kind, owner_id, doc, bytes): (String, i64, Option<i64>, Vec<u8>) = conn
                .query_row(
                    "SELECT owner_kind,owner_id,document_id,metadata FROM attachments WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .context("Anexo não encontrado.")?;
            let meta: crate::attachments::AttachmentMeta =
                serde_json::from_slice(&protection::unseal(&bytes)?)?;
            // No document: an atendimento or example (no trash) or a task
            // without document.
            let owner = match owner_kind.as_str() {
                "task" => format!("da tarefa #{owner_id}"),
                "saiop" => format!("do atendimento #{owner_id}"),
                "example" => format!("do exemplo #{owner_id}"),
                _ => {
                    let doc = doc.unwrap_or(0);
                    label(conn, Kind::Document, doc)
                        .map(|(_, text)| format!("do documento {text}"))
                        .unwrap_or_else(|_| format!("do documento #{doc}"))
                }
            };
            Ok((doc, format!("Anexo “{}” {owner}", meta.name)))
        }
        // Hung from no document: a document purged never takes them along.
        _ => Ok((None, other_label(conn, kind, id)?)),
    }
}
/// The label of an atendimento and of the kinds addressed by uid.
fn other_label(conn: &Connection, kind: Kind, id: i64) -> Result<String> {
    if kind == Kind::Saiop {
        ensure!(
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM saiop_attendances WHERE id=?1)",
                [id],
                |r| r.get::<_, bool>(0)
            )?,
            "Atendimento não encontrado (já excluído?)."
        );
        return Ok(format!("Atendimento #{id}"));
    }
    let uid = uid_of_row(conn, kind, id)?.context("Item não encontrado.")?;
    Ok(match kind {
        Kind::Project => format!("Projeto “{}”", crate::projects::name_of(conn, &uid)?),
        Kind::Category => format!("Categoria “{}”", crate::categories::name_of(conn, &uid)?),
        _ => format!("Reserva/uso {}", &uid[..uid.len().min(8)]),
    })
}
/// "ORG-… — title" of a document, whether or not it is in the Lixeira.
fn document_text(conn: &Connection, id: i64) -> Option<String> {
    label(conn, Kind::Document, id).ok().map(|(_, text)| text)
}
/// The title of a task, whether or not it is in the Lixeira.
fn task_title(conn: &Connection, id: i64) -> Option<String> {
    let bytes: Vec<u8> = conn
        .query_row("SELECT payload FROM tasks WHERE id=?1", [id], |r| r.get(0))
        .optional()
        .ok()??;
    let task: Task = serde_json::from_slice(&protection::unseal(&bytes).ok()?).ok()?;
    Some(task.title)
}
/// What the person looks for in the Lixeira: the main text of an item and
/// what it hangs from. Display only; `label` (stored in the history) stays.
fn describe(conn: &Connection, kind: Kind, id: i64) -> Result<(String, String)> {
    let of_document = |doc: Option<i64>| match doc.and_then(|d| document_text(conn, d)) {
        Some(text) => format!("Documento: {text}"),
        None => "Tarefa sem documento".to_owned(),
    };
    Ok(match kind {
        Kind::Document => (
            document_text(conn, id).context("Documento não encontrado.")?,
            String::new(),
        ),
        Kind::Capture => {
            let (doc, bytes): (i64, Vec<u8>) = conn.query_row(
                "SELECT document_id,payload FROM captures WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let capture: Capture = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            let owner = document_text(conn, doc)
                .map(|text| format!("Documento: {text}"))
                .unwrap_or_default();
            (
                format!(
                    "Versão importada de {} em {}",
                    capture.document_number,
                    crate::labels::datetime(&capture.captured_at)
                ),
                owner,
            )
        }
        Kind::Task => {
            let (doc, bytes): (Option<i64>, Vec<u8>) = conn.query_row(
                "SELECT document_id,payload FROM tasks WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let task: Task = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            (task.title, of_document(doc))
        }
        Kind::Attachment => {
            let (owner_kind, owner_id, doc, bytes): (String, i64, Option<i64>, Vec<u8>) = conn
                .query_row(
                    "SELECT owner_kind,owner_id,document_id,metadata FROM attachments WHERE id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .context("Anexo não encontrado.")?;
            let meta: crate::attachments::AttachmentMeta =
                serde_json::from_slice(&protection::unseal(&bytes)?)?;
            let owner = match owner_kind.as_str() {
                "task" => match task_title(conn, owner_id) {
                    Some(title) => format!("Anexo da tarefa “{title}”"),
                    None => "Anexo de uma tarefa".to_owned(),
                },
                "saiop" => "Anexo de um atendimento".to_owned(),
                "example" => "Anexo de um exemplo".to_owned(),
                _ => match doc.and_then(|d| document_text(conn, d)) {
                    Some(text) => format!("Anexo do documento {text}"),
                    None => "Anexo de um documento".to_owned(),
                },
            };
            (meta.name, owner)
        }
        _ => (other_label(conn, kind, id)?, String::new()),
    })
}
/// Lowercase without accents, for searching.
pub fn fold(value: &str) -> String {
    crate::labels::fold(value)
}
/// True when every word of `query` is in the number, title, file name or
/// owner of the entry (case and accents ignored). An empty query matches.
pub fn entry_matches(entry: &Entry, query: &str) -> bool {
    let haystack = fold(&format!("{} {}", entry.name, entry.belongs));
    fold(query)
        .split_whitespace()
        .all(|word| haystack.contains(word))
}
/// The entries to list for `query`, in order, each with whether it is shown
/// under a document that is also in the Lixeira. A document comes first and
/// its items right after it. With a query, a document stays when it or any
/// item under it matches (a matching document shows all its items, otherwise
/// only the matching ones).
pub fn arrange(entries: Vec<Entry>, query: &str) -> Vec<(Entry, bool)> {
    let (children, tops): (Vec<Entry>, Vec<Entry>) =
        entries.into_iter().partition(|e| e.parent_trashed);
    let mut children: Vec<Option<Entry>> = children.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for top in tops {
        let own = entry_matches(&top, query);
        let mut mine = Vec::new();
        if top.target.kind == Kind::Document {
            for slot in children.iter_mut() {
                if slot
                    .as_ref()
                    .is_some_and(|c| c.document == Some(top.target.id))
                {
                    if let Some(child) = slot.take() {
                        if own || entry_matches(&child, query) {
                            mine.push(child);
                        }
                    }
                }
            }
        }
        if own || !mine.is_empty() {
            out.push((top, false));
            out.extend(mine.into_iter().map(|c| (c, true)));
        }
    }
    // Items whose document is not in the list: shown alone.
    for child in children.into_iter().flatten() {
        if entry_matches(&child, query) {
            out.push((child, false));
        }
    }
    out
}
fn deletion_plan(conn: &Connection, target: Target) -> Result<Plan> {
    let (doc, label) = label(conn, target.kind, target.id)?;
    if doc.is_none() && target.kind == Kind::Attachment {
        let owner: String = conn.query_row(
            "SELECT owner_kind FROM attachments WHERE id=?1",
            [target.id],
            |r| r.get(0),
        )?;
        ensure!(
            owner == "task",
            "Anexos de atendimentos e de exemplos não vão para a Lixeira: use “Excluir de vez” onde o anexo aparece."
        );
    }
    if let Some(doc) = doc {
        require_active_document(conn, doc)?;
    }
    let doc_id = doc.unwrap_or(0);
    ensure!(
        !contains(conn, target.kind, target.id)?,
        "O item já está na lixeira."
    );
    let mut plan = Plan {
        target: target.clone(),
        document: doc,
        label,
        explanation: String::new(),
        blocker: None,
        replacement: None,
    };
    match target.kind {
        Kind::Capture => {
            let refs: i64 = conn.query_row(
                "SELECT count(*) FROM capture_refs WHERE capture_id=?1",
                [target.id],
                |r| r.get(0),
            )?;
            // The version that takes over is the one captured last by the
            // document's own time, not the one that arrived last.
            let active: Vec<i64> = conn
                .prepare("SELECT c.id FROM captures c WHERE c.document_id=?1 AND c.id<>?2 AND NOT EXISTS(SELECT 1 FROM trash t WHERE t.kind='capture' AND t.item_id=c.id)")?
                .query_map(params![doc_id, target.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let remaining = crate::storage::newest_capture(conn, &active)?;
            let current: i64 = conn.query_row(
                "SELECT latest_capture_id FROM documents WHERE id=?1",
                [doc_id],
                |r| r.get(0),
            )?;
            if refs > 0 {
                plan.blocker=Some(format!("Esta versão importada é usada em {}. Ela é mantida para preservar esses registros.",if refs==1{"1 registro salvo (minuta, análise ou fonte)".to_owned()}else{format!("{refs} registros salvos (minutas, análises ou fontes)")}));
            } else if remaining.is_none() {
                plan.blocker=Some("Esta é a única versão importada ativa. Para retirar todo o conteúdo do acervo, exclua o documento.".into());
            }
            if current == target.id {
                plan.replacement = remaining;
                plan.explanation=format!("Esta é a versão em uso. Após a exclusão, a ficha usará a importação #{}. Os PDFs e os dados da versão excluída ficam guardados na lixeira.",remaining.unwrap_or(current));
            } else {
                plan.explanation="A versão sairá do histórico ativo; os PDFs e o conteúdo ficam guardados na lixeira para restauração.".into();
            }
        }
        Kind::Task | Kind::Document => {
            let tasks = active_tasks(conn)?;
            let removing: BTreeSet<i64> = tasks
                .iter()
                .filter(|t| {
                    if target.kind == Kind::Task {
                        t.id == target.id
                    } else {
                        t.document_id == doc
                    }
                })
                .map(|t| t.id)
                .collect();
            let dependents = tasks
                .iter()
                .filter(|t| {
                    !removing.contains(&t.id)
                        && (t.dependencies.iter().any(|id| removing.contains(id))
                            || t.parent_task_id.is_some_and(|id| removing.contains(&id)))
                })
                .count();
            if dependents > 0 {
                plan.blocker = Some(if dependents == 1 {
                    "Há 1 tarefa ativa que depende deste item. Revise as dependências antes de excluir.".to_owned()
                } else {
                    format!("Há {dependents} tarefas ativas que dependem deste item. Revise as dependências antes de excluir.")
                });
            }
            plan.explanation=if target.kind==Kind::Document{"O documento sairá do acervo e suas tarefas e anexos ficarão ocultos. Versões importadas, PDFs, anexos, minutas, notas, textos lidos dos PDFs e vínculos ficam guardados para restauração. Itens já excluídos separadamente continuam na lixeira."}else{"A tarefa sairá da lista. Seus campos, checklist, resultado e anexos ficam guardados na lixeira."}.into();
        }
        Kind::Attachment => {
            plan.explanation = "O anexo sairá da lista. O arquivo fica guardado na lixeira e pode ser restaurado a qualquer momento.".into();
        }
        _ => {}
    }
    Ok(plan)
}
impl Store {
    pub(crate) fn ensure_trash(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS trash(kind TEXT NOT NULL CHECK(kind IN ('document','capture','task','attachment')),item_id INTEGER NOT NULL,document_id INTEGER REFERENCES documents(id) ON DELETE CASCADE,deleted_at TEXT NOT NULL,PRIMARY KEY(kind,item_id)); CREATE INDEX IF NOT EXISTS trash_document ON trash(document_id); CREATE TABLE IF NOT EXISTS capture_refs(capture_id INTEGER NOT NULL REFERENCES captures(id) ON DELETE CASCADE,owner_kind TEXT NOT NULL CHECK(owner_kind IN ('draft','analysis')),owner_id INTEGER NOT NULL,owner_document INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,PRIMARY KEY(capture_id,owner_kind,owner_id)); CREATE TABLE IF NOT EXISTS trash_settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);")?;
        // Libraries created before 0.11.0 have a trash table whose CHECK does
        // not know 'attachment'. SQLite cannot alter a CHECK, so the table is
        // rebuilt once, keeping every row.
        let definition: String = tx.query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='trash'",
            [],
            |r| r.get(0),
        )?;
        // Schema 14: a task without document (and its attachments) is trashed
        // with no document, so `document_id` may be NULL.
        if !definition.contains("'attachment'")
            || definition.contains("document_id INTEGER NOT NULL")
        {
            // Triggers of other tables mention `trash`; SQLite refuses to
            // rename a table while any trigger points at a missing one, so
            // they go first. `ensure_write_guards` recreates all of them.
            let triggers = tx
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE 'ponte_%'",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for name in triggers {
                tx.execute_batch(&format!("DROP TRIGGER IF EXISTS {name};"))?;
            }
            tx.execute_batch(
                "CREATE TABLE trash_v10(kind TEXT NOT NULL CHECK(kind IN ('document','capture','task','attachment')),item_id INTEGER NOT NULL,document_id INTEGER REFERENCES documents(id) ON DELETE CASCADE,deleted_at TEXT NOT NULL,PRIMARY KEY(kind,item_id));
                 INSERT INTO trash_v10(kind,item_id,document_id,deleted_at) SELECT kind,item_id,document_id,deleted_at FROM trash;
                 DROP TABLE trash;
                 ALTER TABLE trash_v10 RENAME TO trash;
                 CREATE INDEX IF NOT EXISTS trash_document ON trash(document_id);",
            )?;
        }
        if previous < 8 {
            for (table, kind) in [("drafts", "draft"), ("analyses", "analysis")] {
                let mut statement = tx.prepare(&format!(
                    "SELECT id,document_id,capture_id,payload FROM {table}"
                ))?;
                let rows = statement
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Vec<u8>>(3)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                drop(statement);
                for (id, doc, base, bytes) in rows {
                    let value: serde_json::Value =
                        serde_json::from_slice(&protection::unseal(&bytes)?)?;
                    let materials: Vec<crate::evidence::Source> = value
                        .get("materials")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()?
                        .unwrap_or_default();
                    register_refs(&tx, kind, id, doc, base, &materials)?;
                }
            }
        }
        // Never lowers the number a later step has already written.
        if previous < 8 {
            tx.pragma_update(None, "user_version", 8)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn trash_plan(&self, target: Target) -> Result<Plan> {
        deletion_plan(&self.conn, target)
    }
    /// Days an item stays in the trash before being removed for good;
    /// 0 means never (the default).
    pub fn trash_retention_days(&self) -> Result<u32> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM trash_settings WHERE key='retention_days'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(value.and_then(|v| v.trim().parse().ok()).unwrap_or(0))
    }
    /// Sets the retention of this computer. Not synchronized: in a team, only
    /// the main computer purges, with its own value.
    pub fn set_trash_retention_days(&mut self, days: u32) -> Result<()> {
        ensure!(
            days <= 3660,
            "Prazo da lixeira grande demais (máximo de 10 anos)."
        );
        self.conn.execute(
            "INSERT INTO trash_settings(key,value) VALUES('retention_days',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [days.to_string()],
        )?;
        Ok(())
    }
    /// Items whose stay in the trash exceeded `days`, documents first so
    /// that their children go with them in one step.
    pub fn expired_trash(&self, days: u32) -> Result<Vec<Target>> {
        ensure!(days > 0, "Sem prazo, nada vence.");
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(i64::from(days))).to_rfc3339();
        let mut statement = self.conn.prepare(&format!(
            "SELECT kind,item_id FROM trash WHERE deleted_at < ?1
             ORDER BY {PURGE_ORDER}, deleted_at, item_id"
        ))?;
        let rows = statement.query_map([cutoff], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.map(|row| {
            let (kind, id) = row?;
            Ok(Target {
                kind: Kind::parse(&kind)?,
                id,
            })
        })
        .collect()
    }
    /// Removes for good every item that outlived the retention. A client
    /// computer leaves this to the main computer. Returns how many went.
    pub fn purge_expired_trash(&mut self, days: u32) -> Result<usize> {
        if self
            .load_intranet_config()
            .is_ok_and(|cfg| cfg.mode == crate::intranet::IntranetMode::Client)
        {
            return Ok(0);
        }
        let mut purged = 0;
        for target in self.expired_trash(days)? {
            // A child may already be gone with its document.
            if !contains(&self.conn, target.kind, target.id)? {
                continue;
            }
            self.purge_trash_item(target)?;
            purged += 1;
        }
        Ok(purged)
    }
    /// Empties the trash: every item goes for good, documents first so that
    /// their children go with them. An item that cannot be removed stays and
    /// its reason is returned; the others still go.
    pub fn purge_all_trash(&mut self) -> Result<(usize, Vec<String>)> {
        let targets: Vec<Target> = {
            let mut statement = self.conn.prepare(&format!(
                "SELECT kind,item_id FROM trash
                 ORDER BY {PURGE_ORDER}, deleted_at, item_id"
            ))?;
            let rows =
                statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            rows.map(|row| {
                let (kind, id) = row?;
                Ok(Target {
                    kind: Kind::parse(&kind)?,
                    id,
                })
            })
            .collect::<Result<_>>()?
        };
        let mut purged = 0;
        let mut failures = Vec::new();
        for target in targets {
            // A child may already be gone with its document or its task.
            if !contains(&self.conn, target.kind, target.id)? {
                continue;
            }
            match self.purge_trash_item(target) {
                Ok(_) => purged += 1,
                Err(error) => failures.push(error.to_string()),
            }
        }
        Ok((purged, failures))
    }
    /// Deletes one trashed item for good: a document with everything it
    /// holds, a capture with its files, a task with its attachments, or one
    /// attachment. On a client computer the request goes to the main one.
    pub fn purge_trash_item(&mut self, target: Target) -> Result<Option<i64>> {
        self.purge_trash_item_counted(target)
            .map(|done| done.document)
    }
    /// [`Self::purge_trash_item`], with what lost the link (§6.1); on a
    /// client the main computer purges and the count is not known here.
    pub fn purge_trash_item_counted(&mut self, target: Target) -> Result<Purged> {
        // An item no longer in this Lixeira is refused here, never queued
        // nor sent; it names the passage shown (RF9).
        let (passage, _) =
            stay(&self.conn, target.kind, target.id)?.context("O item não está na lixeira.")?;
        if let Some(cfg) = self.client_config()? {
            let mutation = mutation_of(&self.conn, &target, Step::Purge, passage)?;
            return Ok(Purged {
                document: replied(self.remote_mutate(&cfg, mutation)?, "apagar o item")?,
                unlinked: None,
            });
        }
        self.purge_trash_as(target, &passage)
    }
    /// A purge met here, as another device or the queue sent it: done when
    /// the item is gone, never applied to an item out of the Lixeira.
    pub(crate) fn purge_found(&mut self, target: Target, expected: &str) -> Result<Option<i64>> {
        match purge_finds(&self.conn, target.kind, target.id)? {
            PurgeFinds::InTrash => self
                .purge_trash_as(target, expected)
                .map(|done| done.document),
            PurgeFinds::Gone => Ok(None),
            PurgeFinds::Live => anyhow::bail!("{PURGE_RESTORED}"),
            PurgeFinds::UnderTrashed => anyhow::bail!("{PURGE_UNDER_TRASHED}"),
        }
    }
    /// The purge of the stay `expected` names, checked in the transaction of
    /// its effect: without a passage, or of another stay, nothing goes.
    pub(crate) fn purge_trash_as(&mut self, target: Target, expected: &str) -> Result<Purged> {
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        let (document, seen) =
            stay_of(&tx, target.kind, target.id)?.context("O item não está na lixeira.")?;
        // From a copy of format 8 the passages are not known: the old rule.
        if !crate::intranet::passages_unknown() {
            ensure!(!expected.is_empty(), "{PURGE_UNPROVEN}");
            ensure!(same_stay(&seen, expected), "{PURGE_OTHER_PASSAGE}");
        }
        let (_, text) = label(&tx, target.kind, target.id)?;
        let versions = version_id(&tx, target.kind, target.id)?;
        let uid = if target.kind.by_uid() {
            uid_of_row(&tx, target.kind, target.id)?.context("Item não encontrado.")?
        } else {
            String::new()
        };
        let mut unlinked = Unlinked::default();
        // A marca sai com o item, nesta transação (F4c); o que for recusado
        // adiante desfaz as duas. Os tipos por uid, com o uid verdadeiro.
        if target.kind.by_uid() {
            crate::purge_marks::record_uid(&tx, &actor, target.kind.key(), &uid)?;
        } else {
            crate::purge_marks::record(&tx, &actor, target.kind.key(), target.id)?;
        }
        match target.kind {
            Kind::Document => {
                tx.execute(
                    "DELETE FROM draft_conferences WHERE document_identity IN (SELECT hex(identity_hash) FROM documents WHERE id=?1)",
                    [target.id],
                )?;
                let tasks: i64 = tx.query_row(
                    "SELECT count(*) FROM tasks WHERE document_id=?1",
                    [target.id],
                    |r| r.get(0),
                )?;
                tx.execute("DELETE FROM documents WHERE id=?1", [target.id])?;
                // Its tasks went with it (no scan when it had none).
                if tasks > 0 {
                    crate::saiop::prune_dead_task_ids(&tx)?;
                }
            }
            Kind::Capture => {
                let current: Option<i64> = tx
                    .query_row(
                        "SELECT latest_capture_id FROM documents WHERE id=?1",
                        [document],
                        |r| r.get(0),
                    )
                    .optional()?;
                ensure!(
                    current != Some(target.id),
                    "Esta versão é a que está em uso; ela não pode ser apagada."
                );
                tx.execute("DELETE FROM captures WHERE id=?1", [target.id])?;
            }
            Kind::Task => {
                tx.execute(
                    "DELETE FROM trash WHERE kind='attachment' AND item_id IN (SELECT id FROM attachments WHERE owner_kind='task' AND owner_id=?1)",
                    [target.id],
                )?;
                tx.execute(
                    "DELETE FROM attachments WHERE owner_kind='task' AND owner_id=?1",
                    [target.id],
                )?;
                if tx.execute("DELETE FROM tasks WHERE id=?1", [target.id])? > 0 {
                    crate::saiop::prune_dead_task_ids(&tx)?;
                }
            }
            Kind::Attachment => {
                tx.execute("DELETE FROM attachments WHERE id=?1", [target.id])?;
            }
            // The final effect (RF7), on every dependent, counted (§6.2).
            Kind::Saiop => unlinked.uses = Store::purge_attendance_tx(&tx, &actor, target.id)?,
            Kind::Project => unlinked.tasks = crate::projects::purge_project_tx(&tx, &actor, &uid)?,
            Kind::Category => {
                (unlinked.tasks, unlinked.documents) =
                    crate::categories::purge_category_tx(&tx, &actor, &uid)?
            }
            Kind::ResourceUse => {
                _ = tx.execute("DELETE FROM resource_uses WHERE uid=?1", [&uid])?
            }
        }
        tx.execute(
            "DELETE FROM trash WHERE kind=?1 AND item_id=?2",
            params![target.kind.key(), target.id],
        )?;
        tx.execute(
            "DELETE FROM item_versions WHERE kind=?1 AND item_id=?2",
            params![target.kind.key(), versions],
        )?;
        crate::intranet::record_mutation(
            &tx,
            &actor,
            target.kind.key(),
            versions,
            None,
            "purge_trash",
            if target.kind != Kind::Document {
                document
            } else {
                None
            },
            &format!("Apagou de vez da lixeira: {text}"),
        )?;
        crate::intranet::forget_orphan_versions(&tx)?;
        tx.commit()?;
        Ok(Purged {
            document,
            unlinked: Some(unlinked),
        })
    }
    /// Moves an item to the trash (reversible), unless `deletion_plan` finds a
    /// blocker. Trashing the version in use promotes another one. Returns the
    /// document the item belongs to; on a client computer it is sent to the
    /// main one.
    pub fn trash_item(&mut self, target: Target) -> Result<Option<i64>> {
        let passage = new_passage();
        if let Some(cfg) = self.client_config()? {
            // A second click is refused here, never queued.
            ensure!(
                !contains(&self.conn, target.kind, target.id)?,
                "O item já está na lixeira."
            );
            let mutation = mutation_of(&self.conn, &target, Step::Trash, passage)?;
            return replied(self.remote_mutate(&cfg, mutation)?, "excluir o item");
        }
        self.trash_item_as(target, &passage, None, false)
    }
    /// "Excluir" a project or a category (F6b): to the Lixeira by uid, with
    /// the version the screen saw. `gone`: what to say when it is not here.
    pub(crate) fn trash_by_uid(
        &mut self,
        kind: Kind,
        uid: &str,
        expected_version: Option<i64>,
        gone: &str,
    ) -> Result<()> {
        let id = row_of_uid(&self.conn, kind, uid)?.context(gone.to_owned())?;
        // A second click is refused here, never queued.
        ensure!(
            !contains(&self.conn, kind, id)?,
            "O item já está na lixeira."
        );
        let passage = new_passage();
        if let Some(cfg) = self.client_config()? {
            let seen = match expected_version {
                Some(v) => v,
                None => seen_version(&self.conn, kind.key(), id)?,
            };
            let mutation = crate::intranet::IntranetMutation::TrashByUid {
                kind: kind.key().to_owned(),
                uid: uid.to_owned(),
                expected_version: Some(seen),
                passage,
            };
            self.remote_mutate(&cfg, mutation)?;
            return Ok(());
        }
        self.trash_item_as(Target { kind, id }, &passage, expected_version, false)
            .map(|_| ())
    }
    /// An old deletion of a project or a category (`DeleteProject`,
    /// `DeleteCategory`) still queued from before 0.54 (RF10), met by the
    /// executor after its receipt, its proofs and its resolution: it becomes
    /// a move with the same change uid and a passage derived from it. Its
    /// expected version is checked by the move (a card when it differs); an
    /// item already in the Lixeira takes the passage as an alias; an item
    /// purged already is done, nothing recreated.
    pub(crate) fn old_delete_as_trash(
        &mut self,
        kind: Kind,
        uid: &str,
        expected_version: Option<i64>,
    ) -> Result<()> {
        let Some(id) = row_of_uid(&self.conn, kind, uid)? else {
            return Ok(());
        };
        // Where these kinds have no Lixeira (a copy of format 8 replayed, a
        // folder still below level 3, §6.3): the effect it had there before.
        if !self.old_delete_moves()? {
            return match kind {
                Kind::Project => self.delete_project_as_before(uid, expected_version),
                _ => self.delete_category_as_before(uid, expected_version),
            };
        }
        self.old_delete_move(kind, id, uid, expected_version, false)
    }
    /// The passage of the stay of the item `uid` of `kind` in the Lixeira
    /// (the "Desfazer" of the phone names it).
    pub fn trash_passage_of(&self, kind: Kind, uid: &str) -> Result<Option<String>> {
        Ok(match row_of_uid(&self.conn, kind, uid)? {
            Some(id) => stay(&self.conn, kind, id)?.map(|(passage, _)| passage),
            None => None,
        })
    }
    /// The "Desfazer" of a move by uid (the phone's, F6d): restores the
    /// stay `passage` names (its passage or an alias), never a later one.
    pub fn undo_trash_by_uid(&mut self, kind: Kind, uid: &str, passage: &str) -> Result<UndoFinds> {
        let Some(id) = row_of_uid(&self.conn, kind, uid)? else {
            return Ok(UndoFinds::Gone);
        };
        let Some(seen) = stay(&self.conn, kind, id)? else {
            return Ok(UndoFinds::NotInTrash);
        };
        if !same_stay(&seen, passage) {
            return Ok(UndoFinds::LaterStay);
        }
        // The passage received, checked again in the transaction of the
        // effect (here or on the main computer): never the stay of now.
        let target = Target { kind, id };
        if let Some(cfg) = self.client_config()? {
            let mutation = mutation_of(&self.conn, &target, Step::Restore, passage.to_owned())?;
            replied(self.remote_mutate(&cfg, mutation)?, "restaurar item")?;
        } else {
            self.restore_item_as(target, passage)?;
        }
        Ok(UndoFinds::Restored)
    }
    /// The move with `passage` (none before 0.54: the passage of legacy). A
    /// change from elsewhere that finds the item in the Lixeira is done
    /// without effect; its passage becomes an alias only when it saw the
    /// version this stay started from (§6.2, m1): never a later stay's.
    pub(crate) fn trash_item_as(
        &mut self,
        target: Target,
        passage: &str,
        expected_version: Option<i64>,
        replayed: bool,
    ) -> Result<Option<i64>> {
        ensure!(
            passage.len() <= 64
                && passage
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "A passagem pela Lixeira desta alteração é inválida."
        );
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        if let (true, Some((document, (kept, mut aliases)))) =
            (replayed, stay_of(&tx, target.kind, target.id)?)
        {
            let from: Option<i64> = tx.query_row(
                "SELECT from_version FROM trash WHERE kind=?1 AND item_id=?2",
                params![target.kind.key(), target.id],
                |r| r.get(0),
            )?;
            let same = expected_version.is_some() && from == expected_version;
            if same
                && !passage.is_empty()
                && kept != passage
                && !aliases.iter().any(|a| a == passage)
            {
                aliases.push(passage.to_owned());
                tx.execute(
                    "UPDATE trash SET aliases=?1 WHERE kind=?2 AND item_id=?3",
                    params![aliases.join(" "), target.kind.key(), target.id],
                )?;
            }
            tx.commit()?;
            return Ok(document);
        }
        let plan = deletion_plan(&tx, target.clone())?;
        ensure!(
            plan.blocker.is_none(),
            "{}",
            plan.blocker.as_deref().unwrap_or("Exclusão bloqueada.")
        );
        let moved_at = chrono::Utc::now().to_rfc3339();
        let versions = version_id(&tx, target.kind, target.id)?;
        let from = crate::intranet::version_of(&tx, target.kind.key(), versions)?;
        let uid = if target.kind.by_uid() {
            uid_of_row(&tx, target.kind, target.id)?
        } else {
            None
        };
        let passage = if passage.is_empty() {
            let key = match &uid {
                Some(uid) => uid.clone(),
                None => crate::idents::ident_of(&tx, target.kind.key(), target.id)?
                    .unwrap_or_else(|| format!("sem-ident:{}", target.id)),
            };
            crate::storage::legacy_passage(target.kind.key(), &key, &moved_at)
        } else {
            passage.to_owned()
        };
        tx.execute(
            "INSERT INTO trash(kind,item_id,document_id,deleted_at,uid,passage,from_version) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                target.kind.key(),
                target.id,
                plan.document,
                moved_at,
                uid,
                passage,
                from
            ],
        )?;
        if let Some(replacement) = plan.replacement {
            tx.execute(
                "UPDATE documents SET latest_capture_id=?1 WHERE id=?2",
                params![replacement, plan.document],
            )?;
        }
        crate::intranet::record_mutation(
            &tx,
            &actor,
            target.kind.key(),
            versions,
            expected_version,
            "trash_item",
            plan.document,
            &format!("Moveu para a lixeira: {}", plan.label),
        )?;
        tx.commit()?;
        Ok(plan.document)
    }
    /// Whether a document is usable, in the Lixeira (and since when) or not
    /// in the library. Read only.
    /// A failure to read is an error, never "Missing".
    pub fn document_state(&self, id: i64) -> Result<ItemState> {
        self.item_state("documents", Kind::Document, id)
    }
    /// The same for a task by itself (its document is not looked at).
    pub fn task_state(&self, id: i64) -> Result<ItemState> {
        self.item_state("tasks", Kind::Task, id)
    }
    fn item_state(&self, table: &str, kind: Kind, id: i64) -> Result<ItemState> {
        let exists = self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
            [id],
            |r| r.get::<_, bool>(0),
        )?;
        let deleted_at: Option<String> = self
            .conn
            .query_row(
                "SELECT deleted_at FROM trash WHERE kind=?1 AND item_id=?2",
                params![kind.key(), id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match (exists, deleted_at) {
            (_, Some(deleted_at)) => ItemState::Trashed { deleted_at },
            (true, None) => ItemState::Active,
            (false, None) => ItemState::Missing,
        })
    }
    /// "ORG-… — title" of a document, even one in the Lixeira.
    pub fn document_text(&self, id: i64) -> Option<String> {
        document_text(&self.conn, id)
    }
    /// The title of a task, even one in the Lixeira.
    pub fn task_title(&self, id: i64) -> Option<String> {
        task_title(&self.conn, id)
    }
    /// The document a task hangs from (`None`: no document, or no task).
    pub fn task_document(&self, id: i64) -> Option<i64> {
        self.conn
            .query_row("SELECT document_id FROM tasks WHERE id=?1", [id], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .optional()
            .ok()
            .flatten()
            .flatten()
    }
    /// What is in the Lixeira, memoized until the library changes (reading
    /// each item decrypts it; the list is drawn on every frame).
    pub fn trash_entries(&self) -> Result<Vec<Entry>> {
        self.cached("trash_entries", || self.trash_entries_uncached())
    }
    fn trash_entries_uncached(&self) -> Result<Vec<Entry>> {
        let mut statement=self.conn.prepare("SELECT kind,item_id,document_id,deleted_at FROM trash ORDER BY deleted_at DESC,kind,item_id")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (kind, id, document, deleted_at) = row?;
            let kind = Kind::parse(&kind)?;
            let (_, label) = label(&self.conn, kind, id)?;
            let (name, belongs) = match self.describe_by_uid(kind, id) {
                Some(found) => found,
                None => describe(&self.conn, kind, id)
                    .unwrap_or_else(|_| (label.clone(), String::new())),
            };
            let parent_trashed = match document {
                Some(document) if kind != Kind::Document => {
                    contains(&self.conn, Kind::Document, document)?
                }
                _ => false,
            };
            Ok(Entry {
                target: Target { kind, id },
                document,
                label,
                deleted_at,
                parent_trashed,
                name,
                belongs,
            })
        })
        .collect()
    }
    /// The name and the line under it of a project, a category, a use or an
    /// atendimento in the Lixeira, in the words of their screens (F6d).
    fn describe_by_uid(&self, kind: Kind, id: i64) -> Option<(String, String)> {
        if kind == Kind::Saiop {
            let att = self
                .list_saiop_attendances()
                .ok()?
                .into_iter()
                .find(|a| a.id == id)?;
            let name = match att.reference_raw.trim() {
                "" => NO_REFERENCE.to_owned(),
                reference => reference.to_owned(),
            };
            return Some((name, att.subject.trim().to_owned()));
        }
        // The other kinds have no uid column: described by `describe`.
        if !kind.by_uid() {
            return None;
        }
        let uid = uid_of_row(&self.conn, kind, id).ok()??;
        Some(match kind {
            Kind::Project => {
                let name = crate::projects::name_of(&self.conn, &uid).ok()?;
                let tasks = self.list_tasks().ok()?;
                let belongs = match tasks.iter().filter(|t| t.project_uid == uid).count() {
                    0 => String::new(),
                    1 => "1 tarefa continua com ele.".to_owned(),
                    n => format!("{n} tarefas continuam com ele."),
                };
                (name, belongs)
            }
            Kind::Category => (
                crate::categories::name_of(&self.conn, &uid).ok()?,
                String::new(),
            ),
            Kind::ResourceUse => {
                let item = self
                    .list_resource_uses_all()
                    .ok()?
                    .into_iter()
                    .find(|u| u.uid == uid)?;
                let resource = self
                    .list_resources()
                    .ok()?
                    .into_iter()
                    .find(|r| r.uid == item.resource_uid)
                    .map_or_else(|| "Recurso".to_owned(), |r| r.name);
                let period = crate::resources::period_text(&item.start, &item.end);
                let belongs = [item.who.trim(), item.purpose.trim()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                (format!("{resource} — {period}"), belongs)
            }
            _ => return None,
        })
    }
    pub fn restore_item(&mut self, target: Target) -> Result<Option<i64>> {
        let (passage, _) =
            stay(&self.conn, target.kind, target.id)?.context("O item não está na lixeira.")?;
        if let Some(cfg) = self.client_config()? {
            let mutation = mutation_of(&self.conn, &target, Step::Restore, passage)?;
            return replied(self.remote_mutate(&cfg, mutation)?, "restaurar item");
        }
        self.restore_item_as(target, &passage)
    }
    /// The restoration of the stay `expected` names, checked in the
    /// transaction of its effect; without a passage, only a stay of legacy.
    pub(crate) fn restore_item_as(
        &mut self,
        target: Target,
        expected: &str,
    ) -> Result<Option<i64>> {
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        let Some((document, seen)) = stay_of(&tx, target.kind, target.id)? else {
            if purge_finds(&tx, target.kind, target.id)? == PurgeFinds::Gone {
                anyhow::bail!("{RESTORE_GONE}.");
            }
            anyhow::bail!("O item não está na lixeira.");
        };
        ensure!(
            crate::intranet::passages_unknown()
                || if expected.is_empty() {
                    seen.0.starts_with("l-")
                } else {
                    same_stay(&seen, expected)
                },
            "{RESTORE_OTHER_PASSAGE}"
        );
        if let (true, Some(document)) = (target.kind != Kind::Document, document) {
            require_active_document(&tx, document)?;
        }
        if target.kind == Kind::Document {
            ensure_tasks_readable(&tx, target.id)?;
        }
        if target.kind == Kind::ResourceUse {
            crate::resources::ensure_slot_free(&tx, target.id)?;
        }
        let mut repaired_tasks = Vec::new();
        if matches!(target.kind, Kind::Task | Kind::Document) {
            let all = all_tasks(&tx)?;
            // Include unreadable archived rows: they still exist and must not
            // be mistaken for purged dependencies.
            let existing: BTreeSet<i64> = tx
                .prepare("SELECT id FROM tasks")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut restoring = BTreeSet::new();
            for task in &all {
                if (target.kind == Kind::Task && task.id == target.id)
                    || (target.kind == Kind::Document
                        && task.document_id == document
                        && !contains(&tx, Kind::Task, task.id)?)
                {
                    restoring.insert(task.id);
                }
            }
            let active = active_tasks(&tx)?
                .into_iter()
                .map(|t| t.id)
                .collect::<BTreeSet<_>>();
            for task in all.iter().filter(|t| restoring.contains(&t.id)) {
                let mut task = task.clone();
                task.dependencies.retain(|id| existing.contains(id));
                if task
                    .parent_task_id
                    .is_some_and(|id| !existing.contains(&id))
                {
                    task.parent_task_id = None;
                }
                ensure!(
                    task.dependencies
                        .iter()
                        .all(|id| active.contains(id) || restoring.contains(id))
                        && task
                            .parent_task_id
                            .is_none_or(|id| active.contains(&id) || restoring.contains(&id)),
                    "Restaure primeiro as tarefas ou documentos usados como dependências."
                );
                repaired_tasks.push(task);
            }
        }
        tx.execute(
            "DELETE FROM trash WHERE kind=?1 AND item_id=?2",
            params![target.kind.key(), target.id],
        )?;
        for task in repaired_tasks {
            let bytes: Vec<u8> =
                tx.query_row("SELECT payload FROM tasks WHERE id=?1", [task.id], |r| {
                    r.get(0)
                })?;
            let mut value: Task = serde_json::from_slice(&protection::unseal(&bytes)?)?;
            if value.dependencies == task.dependencies
                && value.parent_task_id == task.parent_task_id
            {
                continue;
            }
            value.dependencies = task.dependencies;
            value.parent_task_id = task.parent_task_id;
            let payload = protection::seal(&serde_json::to_vec(&value)?)?;
            tx.execute(
                "UPDATE tasks SET payload=?1 WHERE id=?2",
                params![payload, task.id],
            )?;
            crate::intranet::record_mutation(
                &tx,
                &actor,
                "task",
                task.id,
                None,
                "repair_task",
                value.document_id,
                "Corrigiu refer?ncias de tarefa restaurada",
            )?;
        }
        crate::intranet::record_mutation(
            &tx,
            &actor,
            target.kind.key(),
            version_id(&tx, target.kind, target.id)?,
            None,
            "restore_item",
            document,
            &format!(
                "Restaurou da lixeira: {} #{}",
                target.kind.label(),
                target.id
            ),
        )?;
        tx.commit()?;
        // A document that becomes active again may be the parent (or the
        // child) of a juntada that arrived while it was in the Lixeira. Done
        // here, so local restores and those a client asks of the host
        // reconcile alike, whichever way the library was opened.
        if matches!(target.kind, Kind::Document | Kind::Capture) {
            let _ = self.link_juntadas();
        }
        Ok(document)
    }
}
impl Store {
    /// Whether an old delete (`DeleteSaiopAttendance`, `DeleteResourceUse`)
    /// becomes a move to the Lixeira here: only where the Lixeira of level
    /// 3 exists. A copy of format 8 being replayed, or a folder still below
    /// level 3, keeps the delete of 0.53 (§6.3).
    pub(crate) fn old_delete_moves(&self) -> Result<bool> {
        if crate::intranet::passages_unknown() {
            return Ok(false);
        }
        let cfg = self.load_intranet_config()?;
        if cfg.mode != crate::intranet::IntranetMode::SharedFolder {
            return Ok(true);
        }
        let floor = self.floor(&cfg.folder_lineage)?;
        Ok(floor.format >= crate::sharedfolder::FORMAT_9
            && floor.level >= crate::sharedfolder::LEVEL)
    }

    /// An old delete of an atendimento or a use turned into a move (RF10),
    /// after its proofs were checked: none left (`row` absent) is done; the
    /// rest as [`Store::old_delete_move`]. With no version of its own (the
    /// atendimento, or a use deleted without one), it is of the stay it
    /// meets: its passage becomes an alias there.
    pub(crate) fn move_old_delete(
        &mut self,
        kind: Kind,
        row: Option<i64>,
        expected_version: Option<i64>,
    ) -> Result<()> {
        let Some(id) = row.filter(|id| *id > 0) else {
            return Ok(());
        };
        let key = if kind.by_uid() {
            uid_of_row(&self.conn, kind, id)?
        } else {
            crate::idents::ident_of(&self.conn, kind.key(), id)?
        }
        .unwrap_or_else(|| id.to_string());
        self.old_delete_move(kind, id, &key, expected_version, true)
    }

    /// The move an old delete becomes (RF10), shared by every kind: an item
    /// already in the Lixeira, moved from another version than the one the
    /// delete saw, is a card (step 3), never an alias; the passage derives
    /// from the uid of the change replayed (`kind:key` without one).
    /// `of_the_stay`: a delete without a version takes the stay's.
    pub(crate) fn old_delete_move(
        &mut self,
        kind: Kind,
        id: i64,
        key: &str,
        expected_version: Option<i64>,
        of_the_stay: bool,
    ) -> Result<()> {
        let from: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT from_version FROM trash WHERE kind=?1 AND item_id=?2",
                params![kind.key(), id],
                |r| r.get(0),
            )
            .optional()?;
        if let (Some(from), Some(expected)) = (from, expected_version) {
            ensure!(
                from == Some(expected),
                "{}: este item foi movido para a Lixeira em outro lugar a partir de outra versão (#{}) que a vista por esta exclusão (#{expected}). Nada foi alterado; confira o item na Lixeira.",
                crate::intranet::EDIT_CONFLICT,
                from.unwrap_or_default()
            );
        }
        let expected = match of_the_stay {
            true => expected_version.or(from.flatten()),
            false => expected_version,
        };
        let change = crate::intranet::replayed_change_uid()
            .unwrap_or_else(|| format!("{}:{key}", kind.key()));
        let passage = converted_passage(&change);
        self.trash_item_as(Target { kind, id }, &passage, expected, true)
            .map(|_| ())
    }
}

#[cfg(feature = "desktop")]
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub pending: Option<Target>,
    message: String,
    /// Items were removed for good; the app refreshes its lists.
    purged: bool,
    /// What the person typed in the search box of the list.
    query: String,
    /// A permanent deletion waiting for the person's confirmation.
    ask: Option<Ask>,
}

/// What "apagar de vez" was asked for.
#[cfg(feature = "desktop")]
#[derive(Clone)]
enum Ask {
    One { target: Target, name: String },
    Expired { days: u32, count: usize },
    All { count: usize },
}

/// Choices for "apagar de vez após": days, 0 = never.
pub const RETENTION_CHOICES: [u32; 6] = [0, 7, 30, 90, 180, 365];

pub fn retention_label(days: u32) -> String {
    match days {
        0 => "Nunca".to_owned(),
        7 => "7 dias".to_owned(),
        30 => "30 dias".to_owned(),
        90 => "90 dias".to_owned(),
        180 => "180 dias".to_owned(),
        365 => "1 ano".to_owned(),
        other => format!("{other} dias"),
    }
}
pub struct Change {
    pub target: Target,
    /// The document of the item; `None` for a task without document.
    pub document: Option<i64>,
    pub restored: bool,
}
#[cfg(feature = "desktop")]
impl Panel {
    pub fn request(&mut self, target: Target) {
        self.pending = Some(target);
        self.message.clear();
    }
    /// Development only: the Lixeira as the tour pictures it. "aviso" shows
    /// the notice of the retention setting, "busca" a search, anything else
    /// the plain list.
    #[cfg(feature = "shots")]
    pub fn shots_open(&mut self, view: &str) {
        self.pending = None;
        self.message.clear();
        self.query.clear();
        self.ask = None;
        match view {
            "aviso" => {
                self.message = "Itens excluídos há mais de 7 dias serão apagados de vez ao abrir o Ponte e uma vez por dia.".into();
            }
            "busca" => self.query = "escala".into(),
            "apagar" => self.ask = Some(Ask::All { count: 4 }),
            _ => {}
        }
    }
    /// A question of the Lixeira is open (move to the trash or delete for good).
    pub fn asking(&self) -> bool {
        self.pending.is_some() || self.ask.is_some()
    }
    pub fn take_purged(&mut self) -> bool {
        std::mem::take(&mut self.purged)
    }

    /// The retention setting and the manual purge, at the top of the list.
    fn retention_row(&mut self, ui: &mut eframe::egui::Ui, store: &mut Store, busy: bool) {
        use crate::{theme, widgets};
        use eframe::egui;
        let on_client = store
            .load_intranet_config()
            .is_ok_and(|cfg| cfg.mode == crate::intranet::IntranetMode::Client);
        let mut days = store.trash_retention_days().unwrap_or(0);
        widgets::card(ui, |ui| {
            widgets::field_label(ui, "Apagar de vez os itens excluídos há mais de");
            ui.horizontal_wrapped(|ui| {
                let before = days;
                ui.add_enabled_ui(!on_client, |ui| {
                    egui::ComboBox::from_id_salt("trash-retention")
                        .selected_text(retention_label(days))
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for choice in RETENTION_CHOICES {
                                ui.selectable_value(&mut days, choice, retention_label(choice));
                            }
                        });
                });
                if days != before {
                    match store.set_trash_retention_days(days) {
                        Ok(()) => {
                            self.message = if days == 0 {
                                "A lixeira não será esvaziada sozinha.".into()
                            } else {
                                format!(
                                    "Itens excluídos há mais de {} serão apagados de vez ao abrir o Ponte e uma vez por dia.",
                                    retention_label(days)
                                )
                            }
                        }
                        Err(error) => self.message = error.to_string(),
                    }
                }
                if on_client {
                    widgets::small_muted(ui, "Definido no computador principal.");
                } else if days > 0 {
                    // The Ponte does this by itself when it opens and once a day;
                    // the button only spares the wait, so it shows when there is
                    // something past the time.
                    let expired = store.expired_trash(days).map(|v| v.len()).unwrap_or(0);
                    if expired > 0 {
                        let text = if expired == 1 {
                            "Apagar já o item que passou do prazo…".to_owned()
                        } else {
                            format!("Apagar já os {expired} itens que passaram do prazo…")
                        };
                        if ui
                            .add_enabled(!busy, widgets::secondary(text))
                            .on_hover_text("O Ponte faz essa limpeza sozinho ao abrir e uma vez por dia. Use este botão para não esperar.")
                            .clicked()
                        {
                            self.ask = Some(Ask::Expired {
                                days,
                                count: expired,
                            });
                        }
                    } else {
                        widgets::small_muted(ui, "Nenhum item passou desse prazo até agora.");
                    }
                }
            });
            ui.add_space(theme::S1);
            widgets::small_muted(
                ui,
                if days == 0 {
                    "Itens excluídos podem ser restaurados a qualquer momento; a lixeira não é esvaziada sozinha e os arquivos continuam ocupando espaço no acervo."
                } else {
                    "Um documento apagado de vez leva junto versões, PDFs, notas, minutas, tarefas e anexos. Cópias de segurança anteriores não são afetadas."
                },
            );
        });
    }

    /// A note in a soft-coloured frame with a close button. True when closed.
    fn message_line(&mut self, ui: &mut eframe::egui::Ui) -> bool {
        use crate::{theme, widgets};
        use eframe::egui;
        let (fg, bg) = widgets::Tone::Info.colors();
        let mut close = false;
        egui::Frame::new()
            .fill(bg)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // `horizontal` fixes the row to the height of its content;
                // a bare `with_layout` here would take all the height left.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(theme::icon::INFO).size(18.0).color(fg));
                    let text_width = (ui.available_width() - 36.0).max(80.0);
                    ui.scope(|ui| {
                        ui.set_max_width(text_width);
                        ui.add(
                            egui::Label::new(egui::RichText::new(&self.message).color(fg)).wrap(),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::icon_button(ui, theme::icon::CLOSE, "Fechar o aviso").clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        close
    }

    /// The content of the trash window, drawn in place (the Ajustes area
    /// embeds it): retention, the notice and the list of deleted items.
    pub fn ui(
        &mut self,
        ui: &mut eframe::egui::Ui,
        store: &mut Store,
        busy: bool,
    ) -> Option<Change> {
        use crate::{theme, widgets};
        use eframe::egui;
        let confirming = self.asking();
        let mut change = None;
        self.retention_row(ui, store, busy || confirming);
        if !self.message.is_empty() {
            ui.add_space(theme::S2);
            if self.message_line(ui) {
                self.message.clear();
            }
        }
        ui.add_space(theme::S3);
        let retention = store.trash_retention_days().unwrap_or(0);
        let local = |text: &str| {
            chrono::DateTime::parse_from_rfc3339(text)
                .map(|date| date.with_timezone(&chrono::Local))
                .ok()
        };
        let when = |text: &str| match local(text) {
            Some(date) => date.format("%d/%m/%Y %H:%M").to_string(),
            None => text.to_owned(),
        };
        let entries = match store.trash_entries() {
            Ok(entries) => entries,
            Err(error) => {
                widgets::card(ui, |ui| {
                    widgets::muted(ui, format!("Não foi possível ler a lixeira: {error}"));
                });
                return change;
            }
        };
        let total = entries.len();
        if total > 0 {
            ui.horizontal(|ui| {
                widgets::search(
                    ui,
                    &mut self.query,
                    "Buscar por número, título ou nome do arquivo",
                    380.0,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !busy && !confirming,
                            widgets::danger(format!("{} Esvaziar a lixeira…", theme::icon::TRASH)),
                        )
                        .on_hover_text(
                            "Apaga de vez tudo o que está na lixeira. O Ponte pergunta antes.",
                        )
                        .clicked()
                    {
                        self.ask = Some(Ask::All { count: total });
                    }
                });
            });
        }
        let shown = arrange(entries, &self.query);
        if total > 0 {
            ui.add_space(theme::S1);
            widgets::small_muted(
                ui,
                if self.query.trim().is_empty() {
                    if total == 1 {
                        "1 item na lixeira.".to_owned()
                    } else {
                        format!("{total} itens na lixeira.")
                    }
                } else if shown.len() == 1 {
                    format!("Mostrando 1 de {total} itens.")
                } else {
                    format!("Mostrando {} de {total} itens.", shown.len())
                },
            );
            ui.add_space(theme::S2);
        }
        widgets::card(ui, |ui| {
            if total > 0 && shown.is_empty() {
                ui.add_space(theme::S3);
                ui.vertical_centered(|ui| {
                    widgets::muted(
                        ui,
                        format!("Nada na lixeira corresponde a “{}”.", self.query.trim()),
                    );
                });
                ui.add_space(theme::S3);
                return;
            }
            if total == 0 {
                ui.add_space(theme::S4);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(theme::icon::TRASH)
                            .size(32.0)
                            .color(theme::c().muted),
                    );
                    widgets::muted(ui, "A lixeira está vazia.");
                });
                ui.add_space(theme::S4);
                return;
            }
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (index, (entry, nested)) in shown.into_iter().enumerate() {
                        if index > 0 {
                            ui.separator();
                        }
                        let expires = match (retention, local(&entry.deleted_at)) {
                            (0, _) => "Não é apagado sozinho.".to_owned(),
                            (days, Some(date)) => format!(
                                "Será apagado de vez em {}.",
                                (date + chrono::Duration::days(i64::from(days)))
                                    .format("%d/%m/%Y")
                            ),
                            (_, None) => String::new(),
                        };
                        ui.horizontal(|ui| {
                            if nested {
                                ui.add_space(theme::S4);
                            }
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 290.0).max(200.0));
                                ui.horizontal_wrapped(|ui| {
                                    widgets::pill(
                                        ui,
                                        kind_name(entry.target.kind),
                                        widgets::Tone::Neutral,
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&entry.name)
                                                .font(theme::font_strong(theme::SIZE_BODY)),
                                        )
                                        .wrap(),
                                    );
                                });
                                if !entry.belongs.is_empty() {
                                    widgets::small_muted(ui, entry.belongs.clone());
                                }
                                widgets::small_muted(
                                    ui,
                                    format!("Excluído em {}. {expires}", when(&entry.deleted_at)),
                                );
                                if entry.parent_trashed {
                                    widgets::small_muted(ui, "Restaure o documento primeiro para recuperar este item individualmente.");
                                }
                                if let Some(hint) = restore_hint(entry.target.kind) {
                                    widgets::small_muted(ui, hint);
                                }
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            !busy && !entry.parent_trashed && !confirming,
                                            widgets::secondary(format!(
                                                "{} Restaurar",
                                                theme::icon::UNDO
                                            )),
                                        )
                                        .clicked()
                                    {
                                        match store.restore_item(entry.target.clone()) {
                                            Ok(document) => {
                                                self.message = "Item restaurado. O acervo foi atualizado.".into();
                                                change = Some(Change {
                                                    target: entry.target.clone(),
                                                    document,
                                                    restored: true,
                                                });
                                            }
                                            Err(error) => self.message = error.to_string(),
                                        }
                                    }
                                    if ui
                                        .add_enabled(
                                            !busy && !confirming,
                                            widgets::danger("Apagar de vez…"),
                                        )
                                        .on_hover_text("Apaga este item para sempre. O Ponte pergunta antes.")
                                        .clicked()
                                    {
                                        self.ask = Some(Ask::One {
                                            target: entry.target.clone(),
                                            name: entry.name.clone(),
                                        });
                                    }
                                },
                            );
                        });
                    }
                });
        });
        change
    }

    pub fn show(
        &mut self,
        ctx: &eframe::egui::Context,
        store: &mut Store,
        busy: bool,
    ) -> Option<Change> {
        use crate::{theme, widgets};
        use eframe::egui;
        let mut change = None;
        if let Some(target) = self.pending.clone() {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Excluir para a lixeira?")
                .collapsible(false)
                .resizable(false)
                .default_width(590.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    match store.trash_plan(target.clone()) {
                        Ok(plan) => {
                            widgets::section(ui, &plan.label);
                            ui.add_space(theme::S1);
                            ui.label(&plan.explanation);
                            widgets::small_muted(ui, "A exclusão é local e reversível. Nada será excluído ou tramitado no SIGADOC; arquivos exportados e cópias de segurança permanecem.");
                            if let Some(blocker) = &plan.blocker {
                                ui.add_space(theme::S2);
                                let (fg, bg) = widgets::Tone::Danger.colors();
                                egui::Frame::new()
                                    .fill(bg)
                                    .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                                    .inner_margin(egui::Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new(theme::icon::ERROR)
                                                    .size(18.0)
                                                    .color(fg),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(blocker).color(fg),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    });
                            }
                            ui.add_space(theme::S3);
                            ui.horizontal(|ui| {
                                cancel = ui.add(widgets::secondary("Cancelar")).clicked();
                                let p = theme::c();
                                let delete = egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} Mover para a lixeira",
                                        theme::icon::TRASH
                                    ))
                                    .font(theme::font_strong(theme::SIZE_BODY))
                                    .color(p.on_primary),
                                )
                                .fill(p.danger)
                                .stroke(egui::Stroke::NONE);
                                confirm = ui
                                    .add_enabled(!busy && plan.blocker.is_none(), delete)
                                    .clicked();
                            });
                        }
                        Err(error) => {
                            ui.label(error.to_string());
                            ui.add_space(theme::S2);
                            cancel = ui.add(widgets::secondary("Fechar")).clicked();
                        }
                    }
                    if !self.message.is_empty() {
                        ui.add_space(theme::S2);
                        widgets::muted(ui, &self.message);
                    }
                });
            if cancel {
                self.pending = None;
            }
            if confirm {
                match store.trash_item(target.clone()) {
                    Ok(document) => {
                        self.pending = None;
                        self.message =
                            "Item movido para a lixeira. Use Restaurar para recuperá-lo.".into();
                        change = Some(Change {
                            target,
                            document,
                            restored: false,
                        });
                    }
                    Err(error) => self.message = error.to_string(),
                }
            }
        }
        if let Some(ask) = self.ask.clone() {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("Apagar de vez?")
                .collapsible(false)
                .resizable(false)
                .default_width(590.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    let (title, body) = purge_question(&ask);
                    widgets::section(ui, &title);
                    ui.add_space(theme::S1);
                    ui.label(body);
                    ui.add_space(theme::S1);
                    widgets::small_muted(ui, "Não há como desfazer nem restaurar depois. Com a equipe ou o celular, o que for apagado some também dos outros aparelhos na sincronização seguinte. Cópias de segurança já feitas não são afetadas e nada muda no SIGADOC.");
                    ui.add_space(theme::S3);
                    ui.horizontal(|ui| {
                        cancel = ui.add(widgets::secondary("Cancelar")).clicked();
                        let p = theme::c();
                        let delete = egui::Button::new(
                            egui::RichText::new(format!("{} Apagar de vez", theme::icon::TRASH))
                                .font(theme::font_strong(theme::SIZE_BODY))
                                .color(p.on_primary),
                        )
                        .fill(p.danger)
                        .stroke(egui::Stroke::NONE);
                        confirm = ui.add_enabled(!busy, delete).clicked();
                    });
                });
            if cancel {
                self.ask = None;
            }
            if confirm {
                self.ask = None;
                // One item says what lost the link with it (§6.1).
                let mut told = None;
                let done = match ask {
                    Ask::One { target, name } => {
                        store.purge_trash_item_counted(target.clone()).map(|done| {
                            told = Some(purged_sentence(target.kind, &name, done.unlinked));
                            (1, Vec::new())
                        })
                    }
                    Ask::Expired { days, .. } => store
                        .purge_expired_trash(days)
                        .map(|count| (count, Vec::new())),
                    Ask::All { .. } => store.purge_all_trash(),
                };
                match done {
                    Ok((count, failures)) => {
                        self.purged = count > 0;
                        self.message = told.unwrap_or_else(|| purge_result(count, &failures));
                    }
                    Err(error) => {
                        // Part of the work may have been done before the failure.
                        self.purged = true;
                        self.message = format!("Não foi possível apagar: {error}");
                    }
                }
            }
        }
        if self.open {
            let mut open = self.open;
            egui::Window::new("Lixeira local")
                .open(&mut open)
                .default_size([830.0, 560.0])
                .show(ctx, |ui| {
                    if let Some(done) = self.ui(ui, store, busy) {
                        change = Some(done);
                    }
                });
            self.open = open;
        }
        change
    }
}

/// The title and the explanation of the question before deleting for good.
#[cfg(feature = "desktop")]
fn purge_question(ask: &Ask) -> (String, String) {
    match ask {
        Ask::One { target, name } => (
            name.clone(),
            match target.kind {
                Kind::Document => "Este documento será apagado de vez, com as versões importadas, PDFs, notas, minutas, tarefas e anexos dele.",
                Kind::Task => "Esta tarefa será apagada de vez, com os anexos dela.",
                Kind::Capture => "Esta versão importada será apagada de vez, com os arquivos dela.",
                Kind::Attachment => "Este anexo será apagado de vez.",
                Kind::Project => "Este projeto será apagado de vez. As tarefas continuam, sem projeto.",
                Kind::Category => "Esta categoria será apagada de vez e sai das tarefas e dos documentos que a usam.",
                Kind::ResourceUse => "Este uso será apagado de vez.",
                Kind::Saiop => "Este atendimento será apagado de vez, com os anexos dele. Os usos ligados a ele perdem o vínculo.",
            }
            .to_owned(),
        ),
        Ask::Expired { days, count } => (
            if *count == 1 {
                "1 item que passou do prazo".to_owned()
            } else {
                format!("{count} itens que passaram do prazo")
            },
            format!(
                "Será apagado de vez o que foi excluído há mais de {}. Um documento leva junto versões, PDFs, notas, minutas, tarefas e anexos.",
                retention_label(*days)
            ),
        ),
        Ask::All { count } => (
            "Esvaziar a lixeira".to_owned(),
            if *count == 1 {
                "O único item da lixeira será apagado de vez. Um documento leva junto versões, PDFs, notas, minutas, tarefas e anexos.".to_owned()
            } else {
                format!("Os {count} itens da lixeira serão apagados de vez. Um documento leva junto versões, PDFs, notas, minutas, tarefas e anexos.")
            },
        ),
    }
}

/// What to tell the person after deleting for good.
#[cfg(feature = "desktop")]
fn purge_result(count: usize, failures: &[String]) -> String {
    let done = match count {
        0 => "Nada foi apagado.".to_owned(),
        1 => "1 item apagado de vez.".to_owned(),
        many => format!("{many} itens apagados de vez."),
    };
    match failures {
        [] => done,
        [only] => format!("{done} 1 item continua na lixeira: {only}"),
        [first, ..] => format!(
            "{done} {} itens continuam na lixeira. O primeiro motivo: {first}",
            failures.len()
        ),
    }
}

/// What restoring an item of this kind brings back, when it needs saying.
#[cfg(feature = "desktop")]
fn restore_hint(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Capture => "Restaurar devolve a versão ao histórico; não troca a versão em uso.",
        Kind::Attachment => {
            "Restaurar devolve o arquivo à lista de anexos do documento ou da tarefa."
        }
        Kind::Project => {
            "Restaurar devolve o projeto às listas, com as tarefas que continuam nele."
        }
        Kind::Category => {
            "Restaurar volta a mostrar a categoria nas tarefas e nos documentos que a têm."
        }
        Kind::ResourceUse => "Restaurar só dá certo se o horário ainda estiver livre.",
        Kind::Saiop => "Restaurar devolve o atendimento com os anexos e os usos ligados.",
        Kind::Document | Kind::Task => return None,
    })
}

/// What an item of the trash is called to the person.
#[cfg(feature = "desktop")]
fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Capture => "Versão importada",
        other => other.label(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(kind: Kind, id: i64) -> Target {
        Target { kind, id }
    }
    fn next(store: &mut Store, original: &Capture, text: &str) -> crate::model::ImportReceipt {
        let mut capture = original.clone();
        capture.request_id = uuid::Uuid::new_v4().to_string();
        capture.text = text.into();
        store.import_capture(&capture).unwrap()
    }
    #[test]
    fn restore_child_with_purged_or_trashed_parent_has_explicit_outcome() {
        fn replica(path: &std::path::Path) -> (Store, i64, i64) {
            let mut store = Store::open(path).unwrap();
            let mut parent = crate::tasks::Task::standalone();
            parent.title = "Pai".into();
            let parent_id = store.save_task(&parent).unwrap();
            let mut child = crate::tasks::Task::standalone();
            child.title = "Filha".into();
            child.parent_task_id = Some(parent_id);
            let child_id = store.save_task(&child).unwrap();
            store.trash_item(target(Kind::Task, child_id)).unwrap();
            store.trash_item(target(Kind::Task, parent_id)).unwrap();
            (store, parent_id, child_id)
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut a, parent, child) = replica(&dir.path().join("a.sqlite3"));
        let (mut b, parent_b, child_b) = replica(&dir.path().join("b.sqlite3"));
        a.purge_trash_item(target(Kind::Task, parent)).unwrap();
        a.restore_item(target(Kind::Task, child)).unwrap();
        assert_eq!(a.list_tasks().unwrap()[0].parent_task_id, None);
        let error = b
            .restore_item(target(Kind::Task, child_b))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Restaure primeiro"), "{error}");
        b.purge_trash_item(target(Kind::Task, parent_b)).unwrap();
        b.restore_item(target(Kind::Task, child_b)).unwrap();
        assert_eq!(b.list_tasks().unwrap()[0].parent_task_id, None);
    }

    #[test]
    fn document_trash_preserves_content_blocks_replay_and_restores() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.sqlite3");
        let mut store = Store::open(&path).unwrap();
        let capture = crate::model::sample_capture();
        let receipt = store.import_capture(&capture).unwrap();
        store
            .save_note(receipt.document_id, "NOTA_PRESERVADA")
            .unwrap();
        let context = crate::work_context::WorkContext {
            purpose: "ciencia e download".into(),
            ..Default::default()
        };
        store
            .save_work_context(receipt.document_id, &context)
            .unwrap();
        let count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM captures", [], |r| r.get(0))
            .unwrap();
        store
            .trash_item(target(Kind::Document, receipt.document_id))
            .unwrap();
        assert!(store.list_documents("").unwrap().is_empty());
        assert!(store.list_tasks().unwrap().is_empty());
        assert!(store.load_document(receipt.document_id).is_err());
        assert!(store.save_note(receipt.document_id, "Não gravar").is_err());
        assert!(store
            .save_work_context(receipt.document_id, &context)
            .is_err());
        assert!(store.import_capture(&capture).is_err());
        let mut fresh = capture.clone();
        fresh.request_id = uuid::Uuid::new_v4().to_string();
        assert!(store.import_capture(&fresh).is_err());
        assert_eq!(
            store
                .conn
                .query_row("SELECT count(*) FROM captures", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            count
        );
        store
            .restore_item(target(Kind::Document, receipt.document_id))
            .unwrap();
        assert_eq!(
            store.load_document(receipt.document_id).unwrap().note,
            "NOTA_PRESERVADA"
        );
        assert_eq!(store.list_tasks().unwrap().len(), 1);
        assert!(store.import_capture(&capture).unwrap().duplicate);
    }
    #[test]
    fn expired_items_are_purged_by_retention_and_recent_ones_stay() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("purge.sqlite3")).unwrap();
        assert_eq!(
            store.trash_retention_days().unwrap(),
            0,
            "never, by default"
        );
        store.set_trash_retention_days(30).unwrap();
        assert_eq!(store.trash_retention_days().unwrap(), 30);

        // Document A: trashed 40 days ago, with a task and an attachment.
        let a = store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        store
            .add_attachment(
                crate::attachments::Owner::Document(a.document_id),
                "a.txt",
                "",
                b"conteudo",
            )
            .unwrap();
        store
            .trash_item(target(Kind::Document, a.document_id))
            .unwrap();
        // Document B stays; one of its tasks was trashed 40 days ago, the
        // other 10 days ago.
        let mut other = crate::model::sample_capture();
        other.document_number = "SEFAZ-PRO-2026/00077".into();
        other.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00077"
                .into();
        other.request_id = uuid::Uuid::new_v4().to_string();
        let b = store.import_capture(&other).unwrap();
        let mut old_task = Task::new(b.document_id);
        old_task.title = "Antiga".into();
        let old_task = store.save_task(&old_task).unwrap();
        let mut new_task = Task::new(b.document_id);
        new_task.title = "Recente".into();
        let new_task = store.save_task(&new_task).unwrap();
        store.trash_item(target(Kind::Task, old_task)).unwrap();
        store.trash_item(target(Kind::Task, new_task)).unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::days(40)).to_rfc3339();
        store
            .conn
            .execute(
                "UPDATE trash SET deleted_at=?1 WHERE (kind='document' AND item_id=?2) OR (kind='task' AND item_id=?3)",
                params![old, a.document_id, old_task],
            )
            .unwrap();

        let expired = store.expired_trash(30).unwrap();
        assert_eq!(expired.len(), 2);
        assert_eq!(expired[0].kind, Kind::Document, "documents go first");
        assert_eq!(store.purge_expired_trash(30).unwrap(), 2);
        let captures: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM captures WHERE document_id=?1",
                [a.document_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(captures, 0, "document A and its content are gone");
        assert!(store.attachment_counts("document").unwrap().is_empty());
        assert!(store.load_document(a.document_id).is_err());
        let tasks: i64 = store
            .conn
            .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            tasks, 2,
            "B's sample task and the recent trashed task remain"
        );
        assert_eq!(
            store.trash_entries().unwrap().len(),
            1,
            "only the recent task is still in the trash"
        );
        assert!(store.restore_item(target(Kind::Task, new_task)).is_ok());
        assert_eq!(store.purge_expired_trash(30).unwrap(), 0);
    }
    #[test]
    fn restoring_task_forgets_purged_parent_and_dependency() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("purged.sqlite3")).unwrap();
        let mut parent = Task::standalone();
        parent.title = "Parent".into();
        let parent_id = store.save_task(&parent).unwrap();
        let mut child = Task::standalone();
        child.title = "Child".into();
        child.parent_task_id = Some(parent_id);
        child.dependencies = vec![parent_id];
        let child_id = store.save_task(&child).unwrap();
        store.trash_item(target(Kind::Task, child_id)).unwrap();
        store.trash_item(target(Kind::Task, parent_id)).unwrap();
        store
            .purge_trash_item(target(Kind::Task, parent_id))
            .unwrap();
        store.restore_item(target(Kind::Task, child_id)).unwrap();
        let restored = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == child_id)
            .unwrap();
        assert_eq!(restored.parent_task_id, None);
        assert!(restored.dependencies.is_empty());
    }

    #[test]
    fn emptying_the_trash_removes_everything_and_leaves_the_rest_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("esvaziar.sqlite3")).unwrap();
        // Document A goes to the trash with an attachment; one of its tasks was
        // trashed before it.
        let a = store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        store
            .add_attachment(
                crate::attachments::Owner::Document(a.document_id),
                "a.txt",
                "",
                b"conteudo",
            )
            .unwrap();
        let mut child = Task::new(a.document_id);
        child.title = "Filha".into();
        let child = store.save_task(&child).unwrap();
        store.trash_item(target(Kind::Task, child)).unwrap();
        store
            .trash_item(target(Kind::Document, a.document_id))
            .unwrap();
        // Document B stays, with one task in the trash and one in use.
        let mut other = crate::model::sample_capture();
        other.document_number = "ORG-PRO-2026/00077".into();
        other.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=ORG-PRO-2026%2F00077"
                .into();
        other.request_id = uuid::Uuid::new_v4().to_string();
        let b = store.import_capture(&other).unwrap();
        let mut gone = Task::new(b.document_id);
        gone.title = "Vai embora".into();
        let gone = store.save_task(&gone).unwrap();
        let mut kept = Task::new(b.document_id);
        kept.title = "Fica".into();
        let kept = store.save_task(&kept).unwrap();
        store.trash_item(target(Kind::Task, gone)).unwrap();
        assert_eq!(store.trash_entries().unwrap().len(), 3);

        // One item alone first: only it goes.
        store.purge_trash_item(target(Kind::Task, gone)).unwrap();
        assert_eq!(store.trash_entries().unwrap().len(), 2);
        assert!(store.purge_trash_item(target(Kind::Task, gone)).is_err());

        let (purged, failures) = store.purge_all_trash().unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        assert_eq!(purged, 1, "the task went with its document");
        assert!(store.trash_entries().unwrap().is_empty());
        assert!(store.load_document(a.document_id).is_err());
        assert!(store.load_document(b.document_id).is_ok());
        let titles: Vec<String> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .map(|task| task.title)
            .collect();
        assert!(titles.contains(&"Fica".to_owned()));
        assert!(!titles.contains(&"Vai embora".to_owned()));
        let _ = kept;
        assert_eq!(store.purge_all_trash().unwrap().0, 0);
    }
    #[test]
    fn capture_trash_selects_fallback_and_protects_saved_derivatives() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("captures.sqlite3")).unwrap();
        let first = crate::model::sample_capture();
        let a = store.import_capture(&first).unwrap();
        assert!(store
            .trash_item(target(Kind::Capture, a.capture_id))
            .is_err());
        let b = next(&mut store, &first, "Segunda versão fictícia");
        store
            .trash_item(target(Kind::Capture, b.capture_id))
            .unwrap();
        assert_eq!(
            store
                .load_document(a.document_id)
                .unwrap()
                .summary
                .latest_capture_id,
            a.capture_id
        );
        assert_eq!(store.capture_versions(a.document_id).unwrap().len(), 1);
        let mut replay = first.clone();
        replay.text = "Segunda versão fictícia".into();
        replay.request_id = uuid::Uuid::new_v4().to_string();
        assert!(store.import_capture(&replay).is_err());
        store
            .restore_item(target(Kind::Capture, b.capture_id))
            .unwrap();
        assert_eq!(
            store
                .load_document(a.document_id)
                .unwrap()
                .summary
                .latest_capture_id,
            a.capture_id
        );
        assert_eq!(store.capture_versions(a.document_id).unwrap().len(), 2);
        store
            .save_draft(a.document_id, b.capture_id, "resposta", "Minuta fictícia")
            .unwrap();
        assert!(store
            .trash_plan(target(Kind::Capture, b.capture_id))
            .unwrap()
            .blocker
            .is_some());
        assert!(store
            .trash_item(target(Kind::Capture, b.capture_id))
            .is_err());
        let c = next(&mut store, &first, "Terceira versão fictícia");
        let analysis = crate::model::Analysis {
            capture_id: c.capture_id,
            priority: "normal".into(),
            reason: "Teste".into(),
            summary: "Teste".into(),
            model: "test".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            ..Default::default()
        };
        store.save_analysis(a.document_id, &analysis).unwrap();
        assert!(store
            .trash_item(target(Kind::Capture, c.capture_id))
            .is_err());
    }
    #[test]
    fn task_trash_checks_dependencies_and_does_not_recreate_initial_task() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tasks.sqlite3")).unwrap();
        let capture = crate::model::sample_capture();
        let receipt = store.import_capture(&capture).unwrap();
        let a = store.list_tasks().unwrap().remove(0);
        let mut b = Task::new(receipt.document_id);
        b.dependencies = vec![a.id];
        b.id = store.save_task(&b).unwrap();
        assert!(store.trash_item(target(Kind::Task, a.id)).is_err());
        store.trash_item(target(Kind::Task, b.id)).unwrap();
        store.trash_item(target(Kind::Task, a.id)).unwrap();
        assert!(store.list_tasks().unwrap().is_empty());
        assert!(store.restore_item(target(Kind::Task, b.id)).is_err());
        store.import_capture(&capture).unwrap();
        assert!(store.list_tasks().unwrap().is_empty());
        store.restore_item(target(Kind::Task, a.id)).unwrap();
        store.restore_item(target(Kind::Task, b.id)).unwrap();
        assert_eq!(store.list_tasks().unwrap().len(), 2);
        store.trash_item(target(Kind::Task, b.id)).unwrap();
        assert!(store.save_task(&b).is_err());
        store
            .trash_item(target(Kind::Document, receipt.document_id))
            .unwrap();
        assert!(store.restore_item(target(Kind::Task, b.id)).is_err());
        store
            .restore_item(target(Kind::Document, receipt.document_id))
            .unwrap();
        assert_eq!(store.list_tasks().unwrap().len(), 1);
    }
    #[test]
    fn migration_backfills_references_and_preserves_encrypted_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("migration.sqlite3");
        let mut store = Store::open(&path).unwrap();
        let capture = crate::model::sample_capture();
        let a = store.import_capture(&capture).unwrap();
        let b = next(&mut store, &capture, "Nova captura");
        store
            .save_draft(
                a.document_id,
                a.capture_id,
                "resposta",
                "MINUTA_PRIVADA_TRASH_TESTE",
            )
            .unwrap();
        drop(store);
        crate::idents::test_support::downgrade_to_21(&path).unwrap();
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.create_scalar_function(
                "ponte_client_schema",
                0,
                rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                |_| Ok(99i64),
            )
            .unwrap();
            conn.execute_batch("DELETE FROM capture_refs; PRAGMA user_version=7;")
                .unwrap();
        }
        let mut store = Store::open(&path).unwrap();
        assert!(store
            .trash_plan(target(Kind::Capture, a.capture_id))
            .unwrap()
            .blocker
            .is_some());
        store
            .trash_item(target(Kind::Capture, b.capture_id))
            .unwrap();
        store
            .conn
            .execute_batch("PRAGMA wal_checkpoint(FULL)")
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes
            .windows(b"MINUTA_PRIVADA_TRASH_TESTE".len())
            .any(|b| b == b"MINUTA_PRIVADA_TRASH_TESTE"));
        assert!(store
            .conn
            .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
            .optional()
            .unwrap()
            .is_none());
    }
}

#[cfg(test)]
mod related_tests {
    use super::*;
    fn target(kind: Kind, id: i64) -> Target {
        Target { kind, id }
    }
    #[test]
    fn sources_and_cross_document_dependencies_survive_delete_restore() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("related.sqlite3")).unwrap();
        let first = crate::model::sample_capture();
        let a = store.import_capture(&first).unwrap();
        let mut second = first.clone();
        second.request_id = uuid::Uuid::new_v4().to_string();
        second.document_number = "TESTE-OFI-2026/00099".into();
        second.source_url="https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc/exibir?sigla=TESTE-OFI-2026%2F00099".into();
        second.text = "Documento fictício relacionado, apenas para ciência.".into();
        let b = store.import_capture(&second).unwrap();
        store
            .add_document_link(
                a.document_id,
                b.document_id,
                "relacionado",
                "Vínculo local fictício",
            )
            .unwrap();
        let tasks = store.list_tasks().unwrap();
        let first_task = tasks
            .iter()
            .find(|t| t.document_id == Some(a.document_id))
            .unwrap();
        let mut other = tasks
            .iter()
            .find(|t| t.document_id == Some(b.document_id))
            .unwrap()
            .clone();
        other.dependencies = vec![first_task.id];
        store.save_task(&other).unwrap();
        assert!(store
            .trash_item(target(Kind::Document, a.document_id))
            .is_err());
        store
            .trash_item(target(Kind::Document, b.document_id))
            .unwrap();
        assert!(store.document_links(a.document_id).unwrap().is_empty());
        store
            .trash_item(target(Kind::Document, a.document_id))
            .unwrap();
        assert!(store
            .restore_item(target(Kind::Document, b.document_id))
            .is_err());
        store
            .restore_item(target(Kind::Document, a.document_id))
            .unwrap();
        store
            .restore_item(target(Kind::Document, b.document_id))
            .unwrap();
        assert_eq!(store.document_links(a.document_id).unwrap().len(), 1);
        let source = store
            .prepare_sources(&[b.document_id])
            .unwrap()
            .sources
            .remove(0);
        let newer = {
            let mut v = second.clone();
            v.request_id = uuid::Uuid::new_v4().to_string();
            v.text.push_str(" Nova versão.");
            store.import_capture(&v).unwrap()
        };
        store
            .save_draft_with_sources(
                a.document_id,
                a.capture_id,
                "resposta",
                "Minuta baseada no antecedente",
                &[source],
            )
            .unwrap();
        assert!(store
            .trash_item(target(Kind::Capture, b.capture_id))
            .is_err());
        assert!(store
            .trash_item(target(Kind::Capture, newer.capture_id))
            .is_ok());
    }
    #[test]
    fn confirmation_is_revalidated_atomically_and_inactive_dependencies_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("race.sqlite3");
        let mut first = Store::open(&path).unwrap();
        let capture = crate::model::sample_capture();
        let a = first.import_capture(&capture).unwrap();
        let mut updated = capture.clone();
        updated.request_id = uuid::Uuid::new_v4().to_string();
        updated.text.push_str(" Outra captura.");
        let b = first.import_capture(&updated).unwrap();
        assert!(first
            .trash_plan(target(Kind::Capture, b.capture_id))
            .unwrap()
            .blocker
            .is_none());
        let mut other = Store::open(&path).unwrap();
        other
            .save_draft(
                a.document_id,
                b.capture_id,
                "resposta",
                "Outra janela salvou uma minuta",
            )
            .unwrap();
        assert!(first
            .trash_item(target(Kind::Capture, b.capture_id))
            .is_err());
        let task = first.list_tasks().unwrap().remove(0);
        first.trash_item(target(Kind::Task, task.id)).unwrap();
        let mut dependent = Task::new(a.document_id);
        dependent.dependencies = vec![task.id];
        assert!(first.save_task(&dependent).is_err());
        assert!(first.list_tasks().unwrap().is_empty());
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    fn entry(
        kind: Kind,
        id: i64,
        document: Option<i64>,
        parent: bool,
        name: &str,
        belongs: &str,
    ) -> Entry {
        Entry {
            target: Target { kind, id },
            document,
            label: String::new(),
            deleted_at: String::new(),
            parent_trashed: parent,
            name: name.into(),
            belongs: belongs.into(),
        }
    }

    #[test]
    fn search_ignores_case_and_accents_and_needs_every_word() {
        let task = entry(
            Kind::Task,
            3,
            Some(1),
            false,
            "Responder ao Setor Jurídico",
            "Documento: ORG-OFI-2026/00377 — Pedido de informações sobre escala",
        );
        assert!(entry_matches(&task, ""));
        assert!(entry_matches(&task, "juridico"));
        assert!(entry_matches(&task, "JURÍDICO escala"));
        assert!(entry_matches(&task, "00377"));
        assert!(entry_matches(&task, "informacoes"));
        assert!(!entry_matches(&task, "juridico veiculos"));
        let file = entry(
            Kind::Attachment,
            4,
            None,
            false,
            "Planilha-de-Veículos.pdf",
            "Anexo da tarefa “Revisar”",
        );
        assert!(entry_matches(&file, "veiculos"));
        assert!(entry_matches(&file, "revisar"));
    }

    #[test]
    fn items_of_a_trashed_document_are_listed_under_it() {
        let entries = vec![
            entry(
                Kind::Task,
                9,
                Some(1),
                true,
                "Preparar a minuta",
                "Documento: A",
            ),
            entry(Kind::Document, 1, Some(1), false, "ORG-1 — Pedido", ""),
            entry(
                Kind::Task,
                8,
                None,
                false,
                "Outra tarefa",
                "Tarefa sem documento",
            ),
        ];
        let all = arrange(entries, "");
        let order: Vec<(i64, bool)> = all.iter().map(|(e, n)| (e.target.id, *n)).collect();
        assert_eq!(order, vec![(1, false), (9, true), (8, false)]);
    }

    #[test]
    fn a_match_inside_a_document_keeps_it_in_sight() {
        let make = || {
            vec![
                entry(
                    Kind::Task,
                    9,
                    Some(1),
                    true,
                    "Preparar a minuta",
                    "Documento: A",
                ),
                entry(Kind::Document, 1, Some(1), false, "ORG-1 — Pedido", ""),
            ]
        };
        let found = arrange(make(), "minuta");
        let order: Vec<(i64, bool)> = found.iter().map(|(e, n)| (e.target.id, *n)).collect();
        assert_eq!(order, vec![(1, false), (9, true)]);
        assert_eq!(arrange(make(), "pedido").len(), 2);
        assert!(arrange(make(), "nada disso").is_empty());
    }
}

#[cfg(all(test, feature = "desktop"))]
mod notice_tests {
    use super::*;

    #[test]
    fn the_notice_is_one_line_high_even_in_a_tall_page() {
        let ctx = eframe::egui::Context::default();
        let mut panel = Panel {
            message: "Itens excluídos há mais de 7 dias serão apagados de vez ao abrir o Ponte e uma vez por dia.".into(),
            ..Panel::default()
        };
        let mut height = f32::MAX;
        let input = eframe::egui::RawInput {
            screen_rect: Some(eframe::egui::Rect::from_min_size(
                eframe::egui::Pos2::ZERO,
                eframe::egui::vec2(1400.0, 1900.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            eframe::egui::CentralPanel::default().show(ui, |ui| {
                let top = ui.cursor().min.y;
                panel.message_line(ui);
                height = ui.cursor().min.y - top;
            });
        });
        output.textures_delta.clear();
        assert!(height > 20.0 && height < 60.0, "height {height}");
    }
}

/// F6d (§6.6): the Lixeira of the computer names the new kinds in the words
/// of the screens, and says what "Apagar de vez" takes with each.
#[cfg(all(test, feature = "desktop"))]
mod f6d {
    use super::*;
    use crate::resources::{Resource, ResourceUse};

    /// One item of each new kind in the Lixeira, and a task in the project.
    fn library() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("l.sqlite3")).unwrap();
        let project = store
            .save_project(&crate::projects::Project {
                name: "Projeto Alfa".into(),
                ..Default::default()
            })
            .unwrap();
        store
            .save_category(&crate::categories::Category {
                name: "Categoria Beta".into(),
                ..Default::default()
            })
            .unwrap();
        let category = store.list_categories().unwrap()[0].uid.clone();
        let mut task = Task::standalone();
        task.title = "Pedir orçamento".into();
        task.project_uid = project.uid.clone();
        task.categories = vec![category.clone()];
        store.save_task(&task).unwrap();
        let mut att = crate::saiop::SaiopAttendance::new_manual();
        att.reference_raw = "ORG-ATD-0001".into();
        att.reference_norm = crate::saiop::normalize_reference("ORG-ATD-0001");
        att.subject = "Pedido de vista".into();
        let att = store.save_saiop_attendance(&att, None).unwrap();
        let room = store
            .save_resource(
                &Resource {
                    name: "Sala de reunião A".into(),
                    kind: "sala".into(),
                    quantity: 1,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let used = store
            .save_resource_use(
                &ResourceUse {
                    resource_uid: room,
                    who: "Servidor A".into(),
                    purpose: "Reunião de equipe".into(),
                    start: "2026-12-10T09:00".into(),
                    end: "2026-12-10T10:00".into(),
                    saiop_id: Some(att),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        store.delete_project(&project.uid).unwrap();
        store.delete_category(&category).unwrap();
        store.delete_resource_use(&used, None).unwrap();
        store.delete_saiop_attendance(att).unwrap();
        (dir, store)
    }

    fn entry(store: &Store, kind: Kind) -> Entry {
        store
            .trash_entries()
            .unwrap()
            .into_iter()
            .find(|e| e.target.kind == kind)
            .unwrap()
    }

    #[test]
    fn f6d_the_lixeira_names_projects_categories_uses_and_attendances() {
        let (_dir, mut store) = library();
        let project = entry(&store, Kind::Project);
        assert_eq!(project.name, "Projeto Alfa");
        assert_eq!(project.belongs, "1 tarefa continua com ele.");
        assert_eq!(entry(&store, Kind::Category).name, "Categoria Beta");
        let used = entry(&store, Kind::ResourceUse);
        assert_eq!(used.name, "Sala de reunião A — 10/12 09:00–10:00");
        assert_eq!(used.belongs, "Servidor A · Reunião de equipe");
        let att = entry(&store, Kind::Saiop);
        assert_eq!(att.name, "ORG-ATD-0001");
        assert_eq!(att.belongs, "Pedido de vista");

        let mut panel = Panel::default();
        let text = crate::widgets::painted(|ui| {
            panel.ui(ui, &mut store, false);
        });
        for label in ["Projeto\n", "Categoria\n", "Reserva/uso\n", "Atendimento\n"] {
            assert!(text.contains(label), "{label:?} em {text}");
        }
        assert!(text.contains("Sala de reunião A"), "{text}");
        assert!(text.contains("ORG-ATD-0001"), "{text}");
        assert!(!text.contains("Atendimento #"), "{text}");
        assert!(
            text.contains("Restaurar só dá certo se o horário ainda estiver livre."),
            "{text}"
        );
        assert!(
            text.contains("Restaurar devolve o atendimento com os anexos e os usos ligados."),
            "{text}"
        );
    }

    /// Review M2 (§6.1, §6.2): "Apagar de vez" tells what lost the link, as
    /// the final effect counted it.
    #[test]
    fn f6d_apagar_de_vez_tells_what_lost_the_link() {
        let (_dir, mut store) = library();
        let mut purged = |kind| {
            let e = entry(&store, kind);
            let done = store.purge_trash_item_counted(e.target.clone()).unwrap();
            purged_sentence(kind, &e.name, done.unlinked)
        };
        assert_eq!(
            purged(Kind::Project),
            "Projeto “Projeto Alfa” apagado de vez. 1 tarefa ficou sem projeto."
        );
        assert_eq!(
            purged(Kind::Category),
            "Categoria “Categoria Beta” apagada de vez. Ela saiu de 1 tarefa."
        );
        assert_eq!(
            purged(Kind::Saiop),
            "Atendimento ORG-ATD-0001 apagado de vez. 1 reserva perdeu o vínculo com o atendimento."
        );
        assert_eq!(purged(Kind::ResourceUse), "Uso apagado de vez.");
        let unlinked = |tasks, documents, uses| {
            Some(Unlinked {
                tasks,
                documents,
                uses,
            })
        };
        assert_eq!(
            purged_sentence(Kind::Project, "P", unlinked(3, 0, 0)),
            "Projeto “P” apagado de vez. 3 tarefas ficaram sem projeto."
        );
        assert_eq!(
            purged_sentence(Kind::Project, "P", unlinked(0, 0, 0)),
            "Projeto “P” apagado de vez."
        );
        assert_eq!(
            purged_sentence(Kind::Category, "C", unlinked(2, 1, 0)),
            "Categoria “C” apagada de vez. Ela saiu de 2 tarefas e 1 documento."
        );
        assert_eq!(
            purged_sentence(Kind::Saiop, "ORG-ATD-0002", unlinked(0, 0, 0)),
            "Atendimento ORG-ATD-0002 apagado de vez."
        );
        // An attendance without reference is named so already: no doubling.
        assert_eq!(
            purged_sentence(Kind::Saiop, NO_REFERENCE, unlinked(0, 0, 1)),
            "Atendimento sem referência apagado de vez. 1 reserva perdeu o vínculo com o atendimento."
        );
        // On a client the main computer does the counting: no number.
        assert_eq!(
            purged_sentence(Kind::Project, "P", None),
            "Projeto “P” apagado de vez."
        );
    }

    #[test]
    fn f6d_apagar_de_vez_says_what_goes_with_each_new_kind() {
        let body = |kind| {
            purge_question(&Ask::One {
                target: Target { kind, id: 1 },
                name: "X".into(),
            })
            .1
        };
        assert_eq!(
            body(Kind::Project),
            "Este projeto será apagado de vez. As tarefas continuam, sem projeto."
        );
        assert_eq!(
            body(Kind::Category),
            "Esta categoria será apagada de vez e sai das tarefas e dos documentos que a usam."
        );
        assert_eq!(body(Kind::ResourceUse), "Este uso será apagado de vez.");
        assert_eq!(
            body(Kind::Saiop),
            "Este atendimento será apagado de vez, com os anexos dele. Os usos ligados a ele perdem o vínculo."
        );
    }
}
