//! The comparable content of a record and of a task, and its SHA-256
//! (`content_sha256` of `--export-state`).
//!
//! This is the notion of [`crate::edit_check`] carried across processes: a
//! version number alone never proves that nobody changed an item, and the
//! version may move while the content stays (a replay on another device, a
//! cascade). A caller that read an item keeps this digest with its version;
//! whoever writes later on that reading (the coming `--revise-plan`)
//! computes the digest of the item saved now with these same functions and
//! compares: the same digest means only the version moved, another digest
//! means a real change after the reading.
//!
//! What is left out is what the screens leave out ([`crate::edit_check::STAMPS`],
//! and for a task the moment of a conclusion while it stays concluded, as
//! `tasks_ui::same_task_read`), plus what is local to this copy of the
//! library: row numbers, which a synchronisation may renumber. A task names
//! its document by the document's identity and its parent and dependencies
//! by their uids instead.
use crate::model::Capture;
use crate::tasks::Task;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The row numbers of a task: replaced by stable references.
const TASK_LOCAL: &[&str] = &["id", "document_id", "parent_task_id", "dependencies"];

/// SHA-256 of a text as stored, in lowercase hex.
pub fn text_sha256(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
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

/// A task as it can be compared from another process: every field but the
/// stamps; the document as `document` (its identity, or `None` for a task
/// without document), the parent and the dependencies by uid (`uid_of`
/// turns a row number of a task into its uid). The moment of the conclusion
/// counts only while the task is not concluded (a concluded task stamped
/// again by a replay says the same thing).
pub fn task_comparable(
    task: &Task,
    document: Option<&str>,
    uid_of: &dyn Fn(i64) -> String,
) -> Value {
    let mut skip: Vec<&str> = crate::edit_check::STAMPS.to_vec();
    skip.extend_from_slice(TASK_LOCAL);
    if task.status == "concluida" {
        skip.push("completed_at");
    }
    let mut fields = crate::edit_check::fields_of(task, &skip);
    fields.insert("document".into(), json!(document));
    fields.insert("parent_task".into(), json!(task.parent_task_id.map(uid_of)));
    fields.insert(
        "dependencies".into(),
        json!(task
            .dependencies
            .iter()
            .map(|id| uid_of(*id))
            .collect::<Vec<_>>()),
    );
    Value::Object(fields)
}

/// SHA-256 of a comparable content, over its canonical JSON (keys sorted at
/// every level), with the kind of item in front so that two kinds never
/// share a digest.
pub fn content_sha256(kind: &str, comparable: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("ponte-conteudo-{kind}-v1\n").as_bytes());
    hasher.update(canonical(comparable).to_string().as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Digest of a record's comparable content.
pub fn record_sha256(capture: &Capture) -> String {
    content_sha256("registro", &record_comparable(capture))
}

/// Digest of a task's comparable content (see [`task_comparable`]).
pub fn task_sha256(task: &Task, document: Option<&str>, uid_of: &dyn Fn(i64) -> String) -> String {
    content_sha256("tarefa", &task_comparable(task, document, uid_of))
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

    fn uid_of(id: i64) -> String {
        format!("uid-{id}")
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
    fn row_numbers_and_the_moment_of_a_kept_conclusion_are_not_content() {
        let read = task();
        let digest = task_sha256(&read, Some("doc-ident"), &uid_of);
        // Renumbered by a synchronisation: the same task.
        let mut moved = read.clone();
        moved.id = 99;
        moved.document_id = Some(70);
        moved.dependencies = vec![300];
        let renumbered = |id: i64| uid_of(if id == 300 { 30 } else { id });
        assert_eq!(task_sha256(&moved, Some("doc-ident"), &renumbered), digest);
        // Another document, another title, another dependency: a change.
        assert_ne!(task_sha256(&read, Some("outro"), &uid_of), digest);
        let mut retitled = read.clone();
        retitled.title = "Outro".into();
        assert_ne!(task_sha256(&retitled, Some("doc-ident"), &uid_of), digest);
        // Concluded on both sides: the moment is the store's stamp.
        let mut done = read.clone();
        done.status = "concluida".into();
        done.completed_at = Some("2026-11-25T10:00:00Z".into());
        let mut replayed = done.clone();
        replayed.completed_at = Some("2026-11-25T11:00:00Z".into());
        assert_eq!(
            task_sha256(&done, Some("doc-ident"), &uid_of),
            task_sha256(&replayed, Some("doc-ident"), &uid_of)
        );
        assert_ne!(task_sha256(&done, Some("doc-ident"), &uid_of), digest);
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
    }
}
