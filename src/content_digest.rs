//! The comparable content of a record and of a task, and its SHA-256
//! (`content_sha256` of `--export-state`).
//!
//! This is the notion of [`crate::edit_check`] carried across processes and
//! devices: a version number alone never proves that nobody changed an
//! item, and the version may move while the content stays (a replay on
//! another device, a cascade). A caller that read an item keeps this digest
//! with its version; whoever writes later on that reading (the coming
//! `--revise-plan`) computes the digest of the item saved now with these
//! same functions and compares: the same digest means only the version
//! moved, another digest means a real change after the reading.
//!
//! Each digest covers an explicit list of fields, under a version label
//! (`-v1`): a field added to the item later changes no digest until the list
//! and the label move together (a test pins the fields of [`Task`]). Left
//! out is what the screens leave out (the stamps; the moment of a conclusion
//! while the task stays concluded, as `tasks_ui::same_task_read`) and what
//! is local to one copy of the library: row numbers, which a synchronisation
//! renumbers, and the F3 identity of the record, which is drawn again while
//! a shared folder is still in format 8 and when it moves to format 9. A
//! task names its record by a reference that is the same on every device and
//! in every format ([`record_reference`]), and its parent and dependencies
//! by their uids.
use crate::model::Capture;
use crate::tasks::Task;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The version of the field lists below; it moves with them.
pub const VERSION: u32 = 1;

/// The fields of a task that are its content (version 1).
pub const TASK_FIELDS: &[&str] = &[
    "uid",
    "title",
    "action",
    "status",
    "priority",
    "due_date",
    "scheduled_start",
    "scheduled_end",
    "estimate_minutes",
    "reminder_offsets_minutes",
    "notes",
    "completed_at",
    "due_source",
    "reminder_date",
    "checklist",
    "outcome",
    "assignee",
    "proposal_id",
    "categories",
    "project_uid",
];
/// The fields of a task that are row numbers: in the digest as references
/// (`document`, `parent_task`, `dependencies`).
pub const TASK_ROW_FIELDS: &[&str] = &["id", "document_id", "parent_task_id", "dependencies"];

/// SHA-256 of a text as stored, in lowercase hex.
pub fn text_sha256(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The reference of a record that is the same on every device and in every
/// format of the shared file: an official document by its number (which
/// never changes); a manual record by the request id of its creation, the
/// request of its earliest version (`creation`), which travels with the
/// library. `None` for a manual record without any request (one that
/// predates them): nothing stable names it.
pub fn record_reference(capture: &Capture, creation: Option<&str>) -> Option<String> {
    if capture.is_manual() {
        creation.map(|request| format!("pedido:{request}"))
    } else {
        Some(format!(
            "numero:{}",
            capture
                .document_number
                .split_whitespace()
                .collect::<String>()
                .to_uppercase()
        ))
    }
}

/// What a person edits in a record (the fields of the manual record form):
/// its kind, title, origin, date and text. The number (it changes on sync),
/// the moment of the capture and who registered it are not content.
pub fn record_comparable(capture: &Capture) -> Value {
    let meta = |key: &str| capture.metadata.get(key).cloned().unwrap_or_default();
    json!({
        "kind": meta("manual_kind"),
        "title": capture.title,
        "origin": meta("origin"),
        "document_date": meta("document_date"),
        "text": capture.text,
    })
}

/// A task as it can be compared from another process or device: the fields
/// of [`TASK_FIELDS`]; its record as `document` (its [`record_reference`],
/// or `None` for a task without document), the parent and the dependencies
/// by uid (`uid_of` turns a row number of a task into its uid). The moment of
/// the conclusion counts only while the task is not concluded. `None` when a
/// reference cannot be named (`uid_of` gave nothing).
pub fn task_comparable(
    task: &Task,
    document: Option<&str>,
    uid_of: &dyn Fn(i64) -> Option<String>,
) -> Option<Value> {
    let parent = match task.parent_task_id {
        Some(id) => Some(uid_of(id)?),
        None => None,
    };
    let dependencies = task
        .dependencies
        .iter()
        .map(|id| uid_of(*id))
        .collect::<Option<Vec<_>>>()?;
    let completed_at = if task.status == "concluida" {
        None
    } else {
        task.completed_at.clone()
    };
    Some(json!({
        "uid": task.uid,
        "title": task.title,
        "action": task.action,
        "status": task.status,
        "priority": task.priority,
        "due_date": task.due_date,
        "scheduled_start": task.scheduled_start,
        "scheduled_end": task.scheduled_end,
        "estimate_minutes": task.estimate_minutes,
        "reminder_offsets_minutes": task.reminder_offsets_minutes,
        "notes": task.notes,
        "completed_at": completed_at,
        "due_source": task.due_source,
        "reminder_date": task.reminder_date,
        "checklist": task.checklist,
        "outcome": task.outcome,
        "assignee": task.assignee,
        "proposal_id": task.proposal_id,
        "categories": task.categories,
        "project_uid": task.project_uid,
        "document": document,
        "parent_task": parent,
        "dependencies": dependencies,
    }))
}

/// SHA-256 of a comparable content, over its canonical JSON (keys sorted at
/// every level), with the kind of item and [`VERSION`] in front.
pub fn content_sha256(kind: &str, comparable: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("ponte-conteudo-{kind}-v{VERSION}\n").as_bytes());
    hasher.update(canonical(comparable).to_string().as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Digest of a record's comparable content.
pub fn record_sha256(capture: &Capture) -> String {
    content_sha256("registro", &record_comparable(capture))
}

/// Digest of a task's comparable content (see [`task_comparable`]).
pub fn task_sha256(
    task: &Task,
    document: Option<&str>,
    uid_of: &dyn Fn(i64) -> Option<String>,
) -> Option<String> {
    task_comparable(task, document, uid_of).map(|value| content_sha256("tarefa", &value))
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::new();
            for key in keys {
                out.insert(key.clone(), canonical(&map[key]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid_of(id: i64) -> Option<String> {
        Some(format!("uid-{id}"))
    }
    fn task() -> Task {
        let mut task = Task::new(7);
        task.id = 31;
        task.uid = "e297".into();
        task.title = "Examinar".into();
        task.dependencies = vec![30];
        task
    }

    #[test]
    fn every_field_of_a_task_is_either_content_or_a_row_number() {
        // A field added to `Task` must be placed here on purpose (and the
        // VERSION moved when it becomes content): until then it changes no
        // digest of an export already made.
        let mut full = task();
        full.proposal_id = "p".into();
        full.categories = vec!["c".into()];
        full.project_uid = "x".into();
        full.parent_task_id = Some(1);
        let fields: std::collections::BTreeSet<String> = match serde_json::to_value(&full).unwrap()
        {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => unreachable!(),
        };
        let known: std::collections::BTreeSet<String> = TASK_FIELDS
            .iter()
            .chain(TASK_ROW_FIELDS)
            .map(|f| f.to_string())
            .collect();
        assert_eq!(fields, known);
        assert_eq!(VERSION, 1);
    }

    #[test]
    fn row_numbers_and_the_moment_of_a_kept_conclusion_are_not_content() {
        let read = task();
        let digest = task_sha256(&read, Some("pedido:r"), &uid_of).unwrap();
        // Renumbered by a synchronisation: the same task.
        let mut moved = read.clone();
        moved.id = 99;
        moved.document_id = Some(70);
        moved.dependencies = vec![300];
        let renumbered = |id: i64| uid_of(if id == 300 { 30 } else { id });
        assert_eq!(
            task_sha256(&moved, Some("pedido:r"), &renumbered).unwrap(),
            digest
        );
        // Another record, another title: a change.
        assert_ne!(
            task_sha256(&read, Some("pedido:s"), &uid_of).unwrap(),
            digest
        );
        let mut retitled = read.clone();
        retitled.title = "Outro".into();
        assert_ne!(
            task_sha256(&retitled, Some("pedido:r"), &uid_of).unwrap(),
            digest
        );
        // Concluded on both sides: the moment is the store's stamp.
        let mut done = read.clone();
        done.status = "concluida".into();
        done.completed_at = Some("2026-11-25T10:00:00Z".into());
        let mut replayed = done.clone();
        replayed.completed_at = Some("2026-11-25T11:00:00Z".into());
        assert_eq!(
            task_sha256(&done, Some("pedido:r"), &uid_of),
            task_sha256(&replayed, Some("pedido:r"), &uid_of)
        );
        assert_ne!(
            task_sha256(&done, Some("pedido:r"), &uid_of).unwrap(),
            digest
        );
        // A dependency that cannot be named: no digest rather than a local one.
        assert_eq!(task_sha256(&read, Some("pedido:r"), &|_| None), None);
    }

    #[test]
    fn a_record_digest_follows_what_the_form_edits() {
        let mut capture = crate::model::sample_capture();
        capture
            .metadata
            .insert("manual_kind".into(), "reuniao".into());
        let digest = record_sha256(&capture);
        let mut renumbered = capture.clone();
        renumbered.document_number = "MANUAL-2026/0099".into();
        renumbered.captured_at = "2030-01-01T00:00:00Z".into();
        renumbered.request_id = "outro".into();
        assert_eq!(record_sha256(&renumbered), digest);
        let mut edited = capture.clone();
        edited.text.push('.');
        assert_ne!(record_sha256(&edited), digest);
        assert_eq!(
            text_sha256("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // An official document by its number; a manual one by its creation.
        assert_eq!(
            record_reference(&capture, Some("r")).unwrap(),
            "numero:SEFAZ-PRO-2026/00001"
        );
        let mut manual = capture.clone();
        manual.source_url = format!("{}MANUAL-2026/0001", crate::model::MANUAL_ORIGIN);
        assert_eq!(record_reference(&manual, Some("r")).unwrap(), "pedido:r");
        assert_eq!(record_reference(&manual, None), None);
    }
}
