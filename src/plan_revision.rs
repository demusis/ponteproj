//! `--revise-plan`: changes to what already exists in the library, from a
//! JSON file: the title, text, origin and date of a manual record, the
//! fields of its tasks, a conclusion or a reopening, the Lixeira; and new
//! tasks on the record, created as `--import-plan` creates them.
//!
//! What the module keeps, and why:
//!
//! - Items are addressed by their stable identity, never by a number that
//!   a synchronisation changes: the record by the `reference` that
//!   `--export-state` gives (`pedido:<request id of its creation>` for a
//!   manual record), each task by its `uid`. Each change carries the
//!   `version` and the `content_sha256` it read there.
//! - Each change is accepted or refused alone, by the rule of the screens
//!   (`edit_check`): the content saved now ([`crate::content_digest`],
//!   computed by the code of `--export-state`) equal to what was read is
//!   accepted, even when the version moved (only stamps changed); another
//!   content is refused with "alterado depois da leitura; leia de novo". A
//!   change that asks for what the item already is writes nothing
//!   (`unchanged`). A task uid held by two rows, a record that is not a
//!   manual record (SIGADOC, imported e-mail or conversation), an item in
//!   the Lixeira or not found: that change is refused, the others go.
//! - Every write is the store function of a screen, one per change (its own
//!   transaction, or its own queued or sent change): the record form's
//!   `update_manual_document_expecting`, the task form's
//!   `save_task_checked` on the version just verified (for `set`, `status`
//!   or both: the store refuses it when the version moved, here and on the
//!   main computer), `trash_item` (never a purge). So the shared-folder
//!   queue, the connected mode and the F3 identity proofs behave as for a
//!   save on a screen, and a record edit keeps the previous text in
//!   Versões. The record and the Lixeira, which carry no version to check,
//!   are checked again and written in one transaction of the library
//!   ([`Store::in_one_transaction`]), from what is read inside it.
//! - A computer connected to a main one synchronises before it checks (a
//!   real run, after the file and the names were checked), in the place of
//!   the windows as `--sync` does. The main computer checks again the
//!   version of a task, not the record nor the Lixeira (their changes carry
//!   no version, and their format does not change): without that
//!   synchronisation (the main computer out of reach, a window open), or
//!   when at the time of the write they would only be queued, they are
//!   held back (`sem_sincronia`, pending in the receipt), and with it
//!   the guarantee is the record form's on such a computer; the answer
//!   says so (`avisos`).
//! - Files are attached to the record (`changes.document.attachments`) and
//!   to a task (`changes.tasks[i].attachments`) one by one, each a change
//!   of its own, checked as the others (the item by its identity, its
//!   content as read) and written by the function of the screens
//!   (`add_attachment`). The same name and the same SHA-256 on the item is
//!   `existing`, decided before the reading is checked (as `unchanged`);
//!   the same name with another content is refused (see
//!   [`crate::plan_files`]). The files of an item come before the change of
//!   the item; one held back (`sem_sincronia`) holds back the later changes
//!   of the same item, so they are checked again together, on the same
//!   reading. The main computer checks no reading of an attachment, so on a
//!   connected computer it needs the synchronisation and is sent at once or
//!   not made, as the record edit and the Lixeira.
//! - Nothing is written for a file with a problem the author can fix (its
//!   shape, its values, a category or project it names wrongly, new tasks
//!   the import would refuse) nor for a dry run, which gives the same
//!   report, with the diff of each change, and writes nothing at all.
//! - The receipt (`plan_revision_log`, a LOCAL table, sealed like the rest
//!   of the library) is reserved before the first write. It keeps a digest
//!   of the revision and, step by step, what each change gave: the same
//!   revision again answers the recorded result and applies nothing; an
//!   interrupted one goes on from where it stopped; the same request id
//!   with another content is refused. A request id of an `--import-plan`
//!   is never taken by a revision, nor the other way round. The new tasks
//!   are the import's own (`plan_import_log`, under the revision's request
//!   id, their uids derived from it as an import derives them).
use crate::attachments::{Owner, MAX_PER_OWNER};
use crate::cli_output::{self, Place, Refusal};
use crate::manual::ManualFields;
use crate::model::{Capture, MAX_CAPTURE_TEXT_BYTES};
use crate::plan_files::{self, AttachedFile, PlanAttachment, Standing};
use crate::plan_import::{self, Plan, PlanResult, PlanTask};
use crate::storage::Store;
use crate::tasks::{Task, ACTIONS};
use crate::trash::{Kind, Target};
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;

pub const USAGE: &str = "--revise-plan ARQUIVO.json [--dry-run] [--saida RESULTADO.json]";

/// Exit code of a revision whose report has refused changes (the others
/// were applied, or would be in a dry run); the whole report is written.
pub const EXIT_SOME_REFUSED: i32 = 8;

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    /// A new UUID, this revision's own.
    pub request_id: String,
    pub changes: Changes,
    /// New tasks on the record of `changes.document`, as `--import-plan`
    /// takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<PlanTask>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<DocumentChange>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub trash_document: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<TaskChange>,
}
fn is_false(value: &bool) -> bool {
    !*value
}
/// The record, as `--export-state` read it, and what changes in it (a field
/// left out is not touched).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentChange {
    pub reference: String,
    pub version: i64,
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Files to attach to the record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PlanAttachment>,
}
/// A task, as `--export-state` read it, and what changes in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskChange {
    pub uid: String,
    pub version: i64,
    /// `null` when `--export-state` gave none (the change is then refused
    /// as `sem_resumo`, never applied).
    pub content_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<TaskSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash: Option<bool>,
    /// Files to attach to the task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PlanAttachment>,
}
/// The fields `set` changes: only the ones given. The checklist is
/// replaced whole.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist: Option<Vec<(bool, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

const REVISION_FIELDS: [&str; 3] = ["request_id", "changes", "tasks"];
const CHANGES_FIELDS: [&str; 3] = ["document", "trash_document", "tasks"];
const DOCUMENT_FIELDS: [&str; 8] = [
    "reference",
    "version",
    "content_sha256",
    "title",
    "text",
    "origin",
    "date",
    "attachments",
];
const CHANGE_FIELDS: [&str; 7] = [
    "uid",
    "version",
    "content_sha256",
    "set",
    "status",
    "trash",
    "attachments",
];
const SET_FIELDS: [&str; 12] = [
    "title",
    "action",
    "notes",
    "due_date",
    "priority",
    "assignee",
    "checklist",
    "scheduled_start",
    "scheduled_end",
    "estimate_minutes",
    "categories",
    "project",
];
const SET_TEXTS: [&str; 9] = [
    "title",
    "action",
    "notes",
    "due_date",
    "priority",
    "assignee",
    "scheduled_start",
    "scheduled_end",
    "project",
];

/// Said once in a message that names an item of a list: the count starts at 1.
const COUNT_NOTE: &str = " (nas mensagens, changes.tasks[1] e tasks[1] são o primeiro item de cada lista: a contagem começa em 1)";
fn invalid(message: String) -> anyhow::Error {
    if message.contains("tasks[") && !message.contains("a contagem começa em 1") {
        anyhow!("{message}{COUNT_NOTE}")
    } else {
        anyhow!(message)
    }
}

/// Reads a revision from the bytes of a file: UTF-8 (or UTF-16 with BOM),
/// strict JSON, unknown fields refused; every complaint is a Portuguese
/// sentence naming the field (and the position in a list, from 1).
pub fn parse_revision(bytes: &[u8]) -> Result<Revision> {
    let text = plan_import::decode_text(bytes)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("JSON inválido: {}", plan_import::syntax_message(&e)))?;
    let typed = serde_json::from_str::<Revision>(&text);
    if let Some(detail) = shape_problem(&value) {
        let place = typed
            .err()
            .map(|e| format!(" (linha {}, coluna {})", e.line(), e.column()))
            .unwrap_or_default();
        return Err(invalid(format!("Revisão inválida: {detail}{place}")));
    }
    typed.map_err(|error| {
        invalid(format!(
            "Revisão inválida: {} (linha {}, coluna {})",
            plan_import::serde_message(&error.to_string()),
            error.line(),
            error.column()
        ))
    })
}

/// The first thing wrong with the SHAPE of the revision (unknown or missing
/// fields, wrong types), with the JSON path.
fn shape_problem(root: &Value) -> Option<String> {
    use plan_import::{unknown_field, wrong_type};
    let Some(top) = root.as_object() else {
        return Some(
            "o arquivo deve conter um objeto JSON ({ ... }) com request_id e changes".into(),
        );
    };
    if let Some(message) = unknown_field(top, &REVISION_FIELDS, "revisão") {
        return Some(message);
    }
    match top.get("request_id") {
        None | Some(Value::Null) => return Some(
            "request_id: campo obrigatório (um UUID novo, próprio desta revisão, como a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d)"
                .into(),
        ),
        Some(value) if !value.is_string() => {
            return Some(wrong_type("request_id", "um texto entre aspas (um UUID)", value))
        }
        _ => {}
    }
    let changes = match top.get("changes") {
        None | Some(Value::Null) => {
            return Some(
                "changes: campo obrigatório (um objeto com document, trash_document e tasks, o que a revisão muda)".into(),
            )
        }
        Some(Value::Object(changes)) => changes,
        Some(value) => return Some(wrong_type("changes", "um objeto { ... }", value)),
    };
    if let Some(message) = unknown_field(changes, &CHANGES_FIELDS, "changes") {
        return Some(message);
    }
    match changes.get("trash_document") {
        None | Some(Value::Bool(_)) => {}
        Some(value) => {
            return Some(wrong_type(
                "changes.trash_document",
                "true ou false (sem aspas)",
                value,
            ))
        }
    }
    match changes.get("document") {
        None | Some(Value::Null) => {}
        Some(Value::Object(document)) => {
            if let Some(message) = document_shape(document) {
                return Some(message);
            }
        }
        Some(value) => return Some(wrong_type("changes.document", "um objeto { ... }", value)),
    }
    match changes.get("tasks") {
        None => {}
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                let path = format!("changes.tasks[{}]", index + 1);
                let Some(change) = item.as_object() else {
                    return Some(wrong_type(&path, "um objeto { \"uid\": ... }", item));
                };
                if let Some(message) = change_shape(change, &path) {
                    return Some(message);
                }
            }
        }
        Some(value) => {
            return Some(wrong_type(
                "changes.tasks",
                "uma lista [ ... ] de mudanças de tarefa",
                value,
            ))
        }
    }
    match top.get("tasks") {
        None => None,
        // The new tasks are the ones of `--import-plan`: its own walk.
        Some(tasks @ Value::Array(_)) => plan_import::shape_problem(
            &json!({"request_id": "", "document_number": "", "tasks": tasks}),
        ),
        Some(value) => Some(wrong_type(
            "tasks",
            "uma lista [ ... ] de tarefas novas",
            value,
        )),
    }
}

/// `version` and `content_sha256`, as `--export-state` gave them.
fn reading_shape(object: &serde_json::Map<String, Value>, path: &str) -> Option<String> {
    for required in ["version", "content_sha256"] {
        if !object.contains_key(required) {
            return Some(format!(
                "{path}.{required}: campo obrigatório (o valor que o --export-state deu para este item)"
            ));
        }
    }
    let version = &object["version"];
    if !version.as_i64().is_some_and(|n| n >= 0) {
        return Some(if version.is_number() {
            format!("{path}.version: esperava um número inteiro de 0 em diante (a versão que o --export-state deu)")
        } else {
            plan_import::wrong_type(
                &format!("{path}.version"),
                "um número inteiro sem aspas (a versão que o --export-state deu)",
                version,
            )
        });
    }
    None
}

fn document_shape(document: &serde_json::Map<String, Value>) -> Option<String> {
    let path = "changes.document";
    if let Some(message) = plan_import::unknown_field(document, &DOCUMENT_FIELDS, path) {
        return Some(message);
    }
    if !document.contains_key("reference") {
        return Some(format!(
            "{path}.reference: campo obrigatório (a referência do registro que o --export-state deu, como pedido:6f1d2c3b-…)"
        ));
    }
    reading_shape(document, path).or_else(|| {
        plan_import::texts(
            document,
            &[
                "reference",
                "content_sha256",
                "title",
                "text",
                "origin",
                "date",
            ],
            path,
        )
        .or_else(|| plan_import::attachments_shape(document, path))
    })
}

fn change_shape(change: &serde_json::Map<String, Value>, path: &str) -> Option<String> {
    use plan_import::wrong_type;
    if let Some(message) = plan_import::unknown_field(change, &CHANGE_FIELDS, path) {
        return Some(message);
    }
    if !change.contains_key("uid") {
        return Some(format!(
            "{path}.uid: campo obrigatório (o uid da tarefa que o --export-state deu)"
        ));
    }
    if let Some(message) =
        reading_shape(change, path).or_else(|| plan_import::texts(change, &["uid", "status"], path))
    {
        return Some(message);
    }
    // The digest of a task may be `null`, as `--export-state` gives it.
    match &change["content_sha256"] {
        Value::Null | Value::String(_) => {}
        value => {
            return Some(wrong_type(
                &format!("{path}.content_sha256"),
                "um texto entre aspas (o content_sha256 que o --export-state deu) ou null",
                value,
            ))
        }
    }
    match change.get("trash") {
        None | Some(Value::Bool(_)) => {}
        Some(value) => {
            return Some(wrong_type(
                &format!("{path}.trash"),
                "true (sem aspas)",
                value,
            ))
        }
    }
    if let Some(message) = plan_import::attachments_shape(change, path) {
        return Some(message);
    }
    let set = change.get("set")?;
    let path = format!("{path}.set");
    let Some(set) = set.as_object() else {
        return Some(wrong_type(
            &path,
            "um objeto { ... } com os campos a trocar",
            set,
        ));
    };
    if let Some(message) = plan_import::unknown_field(set, &SET_FIELDS, &path)
        .or_else(|| plan_import::texts(set, &SET_TEXTS, &path))
        .or_else(|| plan_import::text_list(set, "categories", &path))
    {
        return Some(message);
    }
    if let Some(value) = set.get("estimate_minutes") {
        if !value.as_u64().is_some_and(|n| n <= u64::from(u32::MAX)) {
            return Some(format!(
                "{path}.estimate_minutes: deve ser um número inteiro de 0 a 525600, sem aspas e sem casas decimais"
            ));
        }
    }
    if let Some(value) = set.get("checklist") {
        let Some(items) = value.as_array() else {
            return Some(wrong_type(
                &format!("{path}.checklist"),
                "uma lista de pares [concluído, \"texto\"]",
                value,
            ));
        };
        for (n, item) in items.iter().enumerate() {
            let good = item
                .as_array()
                .is_some_and(|pair| pair.len() == 2 && pair[0].is_boolean() && pair[1].is_string());
            if !good {
                return Some(format!(
                    "{path}.checklist[{}]: use um par [true ou false, \"texto do item\"]",
                    n + 1
                ));
            }
        }
    }
    None
}

impl Revision {
    /// The lists of files of the revision, by their place in the file.
    pub(crate) fn file_lists(&self) -> Vec<(String, &[PlanAttachment])> {
        let mut lists = Vec::new();
        if let Some(document) = &self.changes.document {
            lists.push((
                "changes.document.attachments".to_owned(),
                &document.attachments[..],
            ));
        }
        for (index, change) in self.changes.tasks.iter().enumerate() {
            lists.push((
                format!("changes.tasks[{}].attachments", index + 1),
                &change.attachments[..],
            ));
        }
        for (index, task) in self.tasks.iter().enumerate() {
            lists.push((
                format!("tasks[{}].attachments", index + 1),
                &task.attachments[..],
            ));
        }
        lists
    }
    fn file_lists_mut(&mut self) -> Vec<(String, &mut [PlanAttachment])> {
        let mut lists = Vec::new();
        if let Some(document) = &mut self.changes.document {
            lists.push((
                "changes.document.attachments".to_owned(),
                &mut document.attachments[..],
            ));
        }
        for (index, change) in self.changes.tasks.iter_mut().enumerate() {
            lists.push((
                format!("changes.tasks[{}].attachments", index + 1),
                &mut change.attachments[..],
            ));
        }
        for (index, task) in self.tasks.iter_mut().enumerate() {
            lists.push((
                format!("tasks[{}].attachments", index + 1),
                &mut task.attachments[..],
            ));
        }
        lists
    }
    /// Whether a file of the revision was not there when it was read.
    pub fn files_gone(&self) -> bool {
        self.file_lists()
            .iter()
            .any(|(_, list)| list.iter().any(PlanAttachment::is_gone))
    }
    /// Whether every file of the revision is known (read, or from the
    /// receipt).
    pub fn files_known(&self) -> bool {
        self.file_lists()
            .iter()
            .all(|(_, list)| list.iter().all(PlanAttachment::is_known))
    }
    /// Reads, once, the files the revision attaches (to the record, to the
    /// tasks and to the new tasks), with relative paths from `folder` (the
    /// folder of the revision file): see [`crate::plan_files`].
    pub fn load_attachments(&mut self, folder: &Path) -> Result<()> {
        let mut total = 0;
        if let Some(document) = &mut self.changes.document {
            plan_files::load(
                &mut document.attachments,
                folder,
                "changes.document.attachments",
                &mut total,
            )
            .map_err(invalid)?;
        }
        for (index, change) in self.changes.tasks.iter_mut().enumerate() {
            plan_files::load(
                &mut change.attachments,
                folder,
                &format!("changes.tasks[{}].attachments", index + 1),
                &mut total,
            )
            .map_err(invalid)?;
        }
        for (index, task) in self.tasks.iter_mut().enumerate() {
            plan_files::load(
                &mut task.attachments,
                folder,
                &format!("tasks[{}].attachments", index + 1),
                &mut total,
            )
            .map_err(invalid)?;
        }
        Ok(())
    }
}

/// The files of a list must have been read (they are part of the digest).
fn check_files(list: &[PlanAttachment], field: &str) -> Result<()> {
    ensure!(
        list.len() <= MAX_PER_OWNER,
        invalid(format!(
            "{field}: {} anexos; o máximo é {MAX_PER_OWNER} por item.",
            list.len()
        ))
    );
    for (index, entry) in list.iter().enumerate() {
        entry.known(&format!("{field}[{}]", index + 1))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// What can be checked without the library
// ---------------------------------------------------------------------------

/// How a record is addressed: by the request id of its creation (a manual
/// record) or by its number (an official document, whose number never
/// changes).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Reference {
    Request(String),
    Number(String),
}
impl Reference {
    fn text(&self) -> String {
        match self {
            Self::Request(request) => format!("pedido:{request}"),
            Self::Number(number) => format!("numero:{number}"),
        }
    }
}

/// What changes in the fields of the record.
#[derive(Clone, Debug, Default)]
struct DocumentEdit {
    title: Option<String>,
    text: Option<String>,
    origin: Option<String>,
    date: Option<String>,
}
impl DocumentEdit {
    fn any(&self) -> bool {
        self.title.is_some() || self.text.is_some() || self.origin.is_some() || self.date.is_some()
    }
}
#[derive(Clone, Debug)]
struct CheckedDocument {
    reference: Reference,
    version: i64,
    sha: String,
    edit: DocumentEdit,
    trash: bool,
    attachments: Vec<PlanAttachment>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Concluded,
    Pending,
}
#[derive(Clone, Debug)]
enum TaskOp {
    Trash,
    Change {
        set: Option<Box<TaskSet>>,
        status: Option<Status>,
    },
}
#[derive(Clone, Debug)]
struct CheckedTask {
    path: String,
    uid: String,
    version: i64,
    /// `None`: the reading had no digest.
    sha: Option<String>,
    /// `None`: the change only attaches files.
    op: Option<TaskOp>,
    attachments: Vec<PlanAttachment>,
}

/// A revision that passed every check that does not need the library.
pub struct Checked {
    /// The request id as the library keeps it: lowercase, hyphenated.
    pub request: String,
    /// Digest of the canonical revision.
    pub digest: String,
    document: Option<CheckedDocument>,
    tasks: Vec<CheckedTask>,
    new_tasks: bool,
}

fn sha_of(value: &str, path: &str) -> Result<String> {
    let sha = value.trim().to_lowercase();
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(format!(
            "{path}.content_sha256: informe o content_sha256 que o --export-state deu para este item (64 dígitos hexadecimais)."
        )));
    }
    Ok(sha)
}

fn check_document(document: &DocumentChange, trash: bool) -> Result<CheckedDocument> {
    let path = "changes.document";
    let raw = document.reference.trim();
    let reference = if let Some(request) = raw.strip_prefix("pedido:") {
        Reference::Request(
            uuid::Uuid::parse_str(request.trim())
                .map_err(|_| {
                    invalid(format!(
                        "{path}.reference: \"{raw}\" não é uma referência válida; depois de pedido: vem o request_id da criação do registro, um UUID."
                    ))
                })?
                .hyphenated()
                .to_string(),
        )
    } else if let Some(number) = raw.strip_prefix("numero:") {
        let number: String = number.split_whitespace().collect::<String>().to_uppercase();
        ensure!(
            !number.is_empty() && number.len() <= 160 && plan_import::is_clean(&number),
            invalid(format!(
                "{path}.reference: depois de numero: vem o número do documento (até 160 caracteres, sem quebras de linha)."
            ))
        );
        Reference::Number(number)
    } else {
        return Err(invalid(format!(
            "{path}.reference: use a referência do registro que o --export-state deu (o campo reference, como pedido:6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b). O número de um registro manual muda na sincronização e não o endereça."
        )));
    };
    let edit = DocumentEdit {
        title: document.title.clone(),
        text: document.text.clone(),
        origin: document.origin.clone(),
        date: document.date.clone(),
    };
    if let Some(title) = &edit.title {
        let title = title.trim();
        ensure!(
            title.chars().count() >= 3 && title.len() <= 1000 && plan_import::is_clean(title),
            invalid(format!("{path}.title: informe um título com pelo menos 3 caracteres, até 1000 bytes e sem quebras de linha."))
        );
    }
    if let Some(origin) = &edit.origin {
        ensure!(
            origin.len() <= 1000 && plan_import::is_clean(origin),
            invalid(format!(
                "{path}.origin: até 1000 bytes e sem quebras de linha."
            ))
        );
    }
    if let Some(date) = &edit.date {
        ensure!(
            date.is_empty() || plan_import::iso_date(date),
            invalid(format!("{path}.date: data inválida \"{date}\"; use o formato AAAA-MM-DD (por exemplo 2026-11-22), com zeros à esquerda, ou \"\" para tirar a data."))
        );
    }
    if let Some(text) = &edit.text {
        ensure!(
            text.len() <= MAX_CAPTURE_TEXT_BYTES,
            invalid(format!(
                "{path}.text: o texto passa de 500 KB; resuma-o ou anexe o arquivo original."
            ))
        );
    }
    check_files(&document.attachments, &format!("{path}.attachments"))?;
    ensure!(
        !(trash && !document.attachments.is_empty()),
        "changes.trash_document: o registro vai para a Lixeira; não anexe arquivos a ele (changes.document.attachments) na mesma revisão."
    );
    Ok(CheckedDocument {
        reference,
        version: document.version,
        sha: sha_of(&document.content_sha256, path)?,
        edit,
        trash,
        attachments: document.attachments.clone(),
    })
}

fn check_set(set: &TaskSet, path: &str) -> Result<()> {
    let path = format!("{path}.set");
    let bad = |field: &str, message: String| invalid(format!("{path}.{field}: {message}"));
    if *set == TaskSet::default() {
        return Err(invalid(format!(
            "{path}: informe ao menos um campo a trocar; os aceitos são: {}",
            SET_FIELDS.join(", ")
        )));
    }
    if let Some(title) = &set.title {
        if title.trim().is_empty() {
            return Err(bad("title", "informe o título da tarefa.".into()));
        }
        if title.len() > 1000 {
            return Err(bad("title", "o título passa de 1000 bytes.".into()));
        }
    }
    if set.notes.as_ref().is_some_and(|n| n.len() > 32000) {
        return Err(bad("notes", "as observações passam de 32000 bytes.".into()));
    }
    if let Some(action) = &set.action {
        if !ACTIONS.contains(&action.as_str()) {
            return Err(bad(
                "action",
                format!(
                    "valor inválido \"{action}\"; use uma de: {}",
                    ACTIONS.join(", ")
                ),
            ));
        }
    }
    if let Some(priority) = &set.priority {
        if !plan_import::PRIORITIES.contains(&priority.as_str()) {
            return Err(bad(
                "priority",
                format!(
                    "valor inválido \"{priority}\"; use um de: {}",
                    plan_import::PRIORITIES.join(", ")
                ),
            ));
        }
    }
    if let Some(due) = &set.due_date {
        if !due.is_empty() && !plan_import::iso_date(due) {
            return Err(bad(
                "due_date",
                format!("data inválida \"{due}\"; use o formato AAAA-MM-DD (por exemplo 2026-12-01), com zeros à esquerda, ou \"\" para tirar o prazo."),
            ));
        }
    }
    if let Some(assignee) = &set.assignee {
        if assignee.len() > 256 || !plan_import::is_clean(assignee) {
            return Err(bad(
                "assignee",
                "até 256 bytes e sem quebras de linha.".into(),
            ));
        }
    }
    match (&set.scheduled_start, &set.scheduled_end) {
        (None, None) => {}
        (Some(start), Some(end)) => {
            if start.is_empty() != end.is_empty() {
                return Err(bad(
                    "scheduled_start",
                    "informe scheduled_start e scheduled_end juntos, os dois preenchidos ou os dois \"\" (sem planejamento).".into(),
                ));
            }
            if !start.is_empty() {
                let start_at = plan_import::iso_datetime(start).ok_or_else(|| {
                    bad(
                        "scheduled_start",
                        format!("data e hora inválidas \"{start}\"; use AAAA-MM-DDTHH:MM (por exemplo 2026-12-01T09:30)."),
                    )
                })?;
                let end_at = plan_import::iso_datetime(end).ok_or_else(|| {
                    bad(
                        "scheduled_end",
                        format!("data e hora inválidas \"{end}\"; use AAAA-MM-DDTHH:MM (por exemplo 2026-12-01T10:30)."),
                    )
                })?;
                if end_at <= start_at {
                    return Err(bad(
                        "scheduled_end",
                        "deve ser posterior a scheduled_start.".into(),
                    ));
                }
            }
        }
        _ => return Err(bad(
            "scheduled_start",
            "informe scheduled_start e scheduled_end juntos (o planejamento é trocado inteiro)."
                .into(),
        )),
    }
    if set.estimate_minutes.is_some_and(|m| m > 525_600) {
        return Err(bad("estimate_minutes", "no máximo 525600 minutos.".into()));
    }
    if let Some(checklist) = &set.checklist {
        if checklist.len() > 100 {
            return Err(bad("checklist", "no máximo 100 itens.".into()));
        }
        if let Some(n) = checklist.iter().position(|(_, text)| text.len() > 1000) {
            return Err(bad(
                &format!("checklist[{}]", n + 1),
                "o item passa de 1000 bytes.".into(),
            ));
        }
    }
    if set
        .categories
        .as_ref()
        .is_some_and(|c| c.len() > crate::categories::MAX_PER_ITEM)
    {
        return Err(bad(
            "categories",
            format!(
                "no máximo {} categorias por tarefa.",
                crate::categories::MAX_PER_ITEM
            ),
        ));
    }
    if let Some(project) = &set.project {
        if project.len() > 1000 || !plan_import::is_clean(project) {
            return Err(bad(
                "project",
                "informe o nome ou o uid do projeto (sem quebras de linha), ou \"\" para tirar a tarefa do projeto.".into(),
            ));
        }
    }
    Ok(())
}

fn check_task_change(change: &TaskChange, index: usize) -> Result<CheckedTask> {
    let path = format!("changes.tasks[{}]", index + 1);
    let uid = uuid::Uuid::parse_str(change.uid.trim())
        .map_err(|_| {
            invalid(format!(
                "{path}.uid: informe o uid da tarefa que o --export-state deu (um UUID)."
            ))
        })?
        .hyphenated()
        .to_string();
    let sha = change
        .content_sha256
        .as_deref()
        .map(|sha| sha_of(sha, &path))
        .transpose()?;
    let files = !change.attachments.is_empty();
    check_files(&change.attachments, &format!("{path}.attachments"))?;
    let op = match (change.trash, &change.set, &change.status) {
        (Some(false), _, _) => {
            return Err(invalid(format!(
                "{path}.trash: use true para mandar a tarefa para a Lixeira, ou não informe o campo."
            )))
        }
        (Some(true), None, None) if files => {
            return Err(invalid(format!(
                "{path}: trash manda a tarefa para a Lixeira; não informe também attachments na mesma mudança."
            )))
        }
        (Some(true), None, None) => Some(TaskOp::Trash),
        (Some(true), _, _) => {
            return Err(invalid(format!(
                "{path}: trash manda a tarefa para a Lixeira; não informe também set ou status na mesma mudança."
            )))
        }
        (None, None, None) if files => None,
        (None, None, None) => {
            return Err(invalid(format!(
                "{path}: informe o que muda na tarefa: set (os campos a trocar), status (concluida ou pendente), trash: true ou attachments (arquivos a anexar)."
            )))
        }
        (None, set, status) => {
            let status = match status.as_deref() {
                None => None,
                Some("concluida") => Some(Status::Concluded),
                Some("pendente") => Some(Status::Pending),
                Some(other) => {
                    return Err(invalid(format!(
                        "{path}.status: valor inválido \"{other}\"; use concluida (conclui a tarefa) ou pendente (reabre uma tarefa concluída)."
                    )))
                }
            };
            if let Some(set) = set {
                check_set(set, &path)?;
            }
            Some(TaskOp::Change {
                set: set.clone().map(Box::new),
                status,
            })
        }
    };
    Ok(CheckedTask {
        path,
        uid,
        version: change.version,
        sha,
        op,
        attachments: change.attachments.clone(),
    })
}

/// The new tasks of a revision as a plan of `--import-plan` on the record
/// with `number`.
fn new_tasks_plan(request: &str, number: &str, tasks: &[PlanTask]) -> Plan {
    Plan {
        request_id: request.to_owned(),
        document: None,
        document_number: Some(number.to_owned()),
        tasks: tasks.to_vec(),
        complete_triage: false,
        without_document: false,
        projects: Vec::new(),
        categories: Vec::new(),
    }
}

/// Every rule of the revision that does not need the library. The first
/// problem is reported, naming the JSON field and its position (from 1).
pub fn check_revision(revision: &Revision) -> Result<Checked> {
    let request = uuid::Uuid::parse_str(revision.request_id.trim())
        .map_err(|_| {
            anyhow!("request_id: informe um UUID válido, novo e próprio desta revisão, como a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d")
        })?
        .hyphenated()
        .to_string();
    let changes = &revision.changes;
    let document = changes
        .document
        .as_ref()
        .map(|d| check_document(d, changes.trash_document))
        .transpose()?;
    let edits = document.as_ref().is_some_and(|d| d.edit.any());
    if changes.trash_document {
        ensure!(
            document.is_some(),
            "changes.trash_document: informe changes.document (reference, version e content_sha256 que o --export-state deu) do registro que vai para a Lixeira."
        );
        ensure!(
            !edits,
            "changes.trash_document: o registro vai para a Lixeira; não informe também title, text, origin ou date em changes.document."
        );
        ensure!(
            revision.tasks.is_empty(),
            "changes.trash_document: o registro vai para a Lixeira; não crie tarefas novas (tasks) nele na mesma revisão."
        );
    }
    ensure!(
        revision.tasks.is_empty() || document.is_some(),
        "tasks: as tarefas novas ficam no registro da revisão; informe changes.document (reference, version e content_sha256 que o --export-state deu)."
    );
    ensure!(
        changes.tasks.len() <= plan_import::MAX_TASKS,
        "changes.tasks: a revisão tem {} mudanças de tarefa; o máximo é {} por revisão. Divida em revisões menores, cada uma com o seu request_id.",
        changes.tasks.len(),
        plan_import::MAX_TASKS
    );
    let mut tasks: Vec<CheckedTask> = Vec::with_capacity(changes.tasks.len());
    for (index, change) in changes.tasks.iter().enumerate() {
        let checked = check_task_change(change, index)?;
        if let Some(first) = tasks.iter().find(|t| t.uid == checked.uid) {
            return Err(invalid(format!(
                "{}.uid: a tarefa {} já aparece em {}; junte numa só mudança o que muda nela.",
                checked.path, checked.uid, first.path
            )));
        }
        tasks.push(checked);
    }
    let files = document.as_ref().is_some_and(|d| !d.attachments.is_empty());
    ensure!(
        edits
            || files
            || changes.trash_document
            || !tasks.is_empty()
            || !revision.tasks.is_empty(),
        "changes: a revisão não pede nenhuma mudança; informe o que trocar no registro (changes.document), arquivos a anexar (attachments), changes.trash_document, mudanças de tarefa (changes.tasks) ou tarefas novas (tasks)."
    );
    if !revision.tasks.is_empty() {
        // The rules of `--import-plan` for the new tasks (the number of
        // the record comes from the library).
        plan_import::check_plan(&new_tasks_plan(&request, "REVISAO", &revision.tasks))?;
    }
    let mut canonical = revision.clone();
    canonical.request_id = request.clone();
    if let (Some(doc), Some(checked)) = (canonical.changes.document.as_mut(), &document) {
        doc.reference = checked.reference.text();
        doc.content_sha256 = checked.sha.clone();
    }
    for (change, checked) in canonical.changes.tasks.iter_mut().zip(&tasks) {
        change.uid = checked.uid.clone();
        change.content_sha256 = checked.sha.clone();
    }
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-revisao-digest-v1\n");
    hasher.update(serde_json::to_vec(&canonical)?);
    Ok(Checked {
        request,
        digest: format!("{:x}", hasher.finalize()),
        document,
        tasks,
        new_tasks: !revision.tasks.is_empty(),
    })
}

// ---------------------------------------------------------------------------
// The answer
// ---------------------------------------------------------------------------

/// What became of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    /// Written (in a dry run: would be written).
    Applied,
    /// The item already is what the change asks: nothing written.
    Unchanged,
    /// The file is attached to the item already (the same name and the
    /// same content): nothing written.
    Existing,
    /// Not written, for the reason given.
    Refused,
}

/// One change of the revision and what became of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangeOutcome {
    /// Where the change is in the file: `changes.document`,
    /// `changes.tasks[2]` (from 1) or `tasks` (the new tasks).
    pub path: String,
    /// `document`, `task` or `new_tasks`.
    pub target: String,
    /// The record's reference (a change of the record).
    pub reference: Option<String>,
    /// The task's uid (a change of a task).
    pub uid: Option<String>,
    /// The file of a change that attaches one (`operation: attach`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachedFile>,
    /// The title of the item now.
    pub title: Option<String>,
    /// `edit`, `status`, `trash`, `attach` or `create`.
    pub operation: String,
    /// The version the change read (`--export-state`).
    pub version_read: Option<i64>,
    /// The version of the item when the change was looked at.
    pub version_now: Option<i64>,
    /// The version after the write (an applied change of a real run).
    pub version_after: Option<i64>,
    /// What changes, from what to what, one line per field.
    pub diff: Vec<String>,
    /// Why it was refused, or why nothing was written, for a script:
    /// `alterado_depois_da_leitura`, `uid_repetido`, `nao_encontrado`,
    /// `na_lixeira`, `nao_manual`, `referencia_ambigua`,
    /// `referencia_por_numero`, `situacao`, `recusado_pelo_acervo`,
    /// `sem_resumo`, `sem_sincronia` (pending: the same command checks it
    /// again), `ja_estava_assim`, `ja_anexado`, `mesmo_nome_outro_conteudo`,
    /// `anexo_na_lixeira`, `limite_de_anexos`, `gravada_sem_confirmacao`
    /// (pending: the main computer may have stored it).
    pub motivo: Option<String>,
    /// The same in words.
    pub reason: Option<String>,
}
impl ChangeOutcome {
    fn new(path: &str, target: &str, operation: &str) -> Self {
        Self {
            path: path.to_owned(),
            target: target.to_owned(),
            reference: None,
            uid: None,
            attachment: None,
            title: None,
            operation: operation.to_owned(),
            version_read: None,
            version_now: None,
            version_after: None,
            diff: Vec::new(),
            motivo: None,
            reason: None,
        }
    }
    fn because(mut self, motivo: &str, reason: impl Into<String>) -> Self {
        self.motivo = Some(motivo.to_owned());
        self.reason = Some(reason.into());
        self
    }
}

/// The record of the revision, as it is after it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevisedDocument {
    pub reference: String,
    pub number: Option<String>,
    pub title: Option<String>,
    /// `present`, `trashed`, `missing` (not in this library) or `ambiguous`
    /// (two records hold the reference).
    pub state: String,
    pub manual: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevisionResult {
    pub ok: bool,
    pub request_id: String,
    pub dry_run: bool,
    /// The recorded result of an earlier run of this same revision: nothing
    /// was applied now.
    pub repeated: bool,
    /// The library follows a team: numbers and local ids may change at the
    /// next synchronisation (the references and uids do not).
    pub ids_provisional: bool,
    /// The answer carries content of the library (titles, excerpts of what
    /// changed) in clear.
    pub content_in_clear: bool,
    pub aviso: String,
    pub document: Option<RevisedDocument>,
    pub applied: Vec<ChangeOutcome>,
    pub unchanged: Vec<ChangeOutcome>,
    /// Files already attached to their item: nothing written.
    #[serde(default)]
    pub existing: Vec<ChangeOutcome>,
    pub refused: Vec<ChangeOutcome>,
    /// The answer of `--import-plan` for the new tasks.
    pub new_tasks: Option<PlanResult>,
    /// What the person must know of how the team gets the changes (shared
    /// folder, connected computer); empty for a library used alone.
    #[serde(default)]
    pub avisos: Vec<String>,
}

// ---------------------------------------------------------------------------
// The receipt
// ---------------------------------------------------------------------------

pub(crate) const REVISION_TABLE: &str = "CREATE TABLE IF NOT EXISTS plan_revision_log(
                request_id TEXT PRIMARY KEY,
                digest TEXT NOT NULL,
                finished INTEGER NOT NULL DEFAULT 0,
                progress BLOB,
                result BLOB,
                created_at TEXT NOT NULL
            )";
const CHANGED_REVISION: &str = "request_id: este identificador já foi usado por uma revisão diferente (o conteúdo do arquivo mudou desde a primeira execução). Para repetir a revisão use o arquivo original; para uma revisão nova use um request_id novo. Nada foi gravado.";
const USED_BY_IMPORT: &str = "request_id: este identificador já foi usado por um --import-plan neste computador. Cada revisão tem o seu próprio request_id, novo; o do plano que criou o registro não serve. Nada foi gravado.";
/// What the answer says in a shared folder.
const FOLDER_NOTICE: &str = "Pasta compartilhada: o que foi aplicado está gravado neste computador e na fila; os outros aparelhos (e o celular) o recebem na próxima sincronização. A revisão confere o que este computador tem: rode --sync (ou Sincronizar na janela) antes do --export-state e antes do --revise-plan. Uma mudança feita em outro aparelho que ainda não chegou aqui não é vista, e na troca seguinte pode aparecer como conflito no Ponte.";
/// What the answer says on a computer connected to a main one, when what
/// was applied went to it.
const CLIENT_SENT: &str = "Computador conectado ao principal: as mudanças aplicadas foram enviadas a ele, depois de uma sincronização. As de tarefa (set, status) são conferidas de novo pelo computador principal, pela versão; a edição do registro, os anexos e a Lixeira (do registro ou de uma tarefa) não são: uma gravação feita no computador principal entre a sincronização desta revisão e a gravação dela fica por baixo (a versão anterior continua em Mais ▸ Versões, e o item na Lixeira pode ser restaurado), como no formulário da tela.";
/// ... when nothing was applied (all pending, refused or already so).
const CLIENT_NOTHING: &str = "Computador conectado ao principal. Nenhuma mudança desta revisão foi confirmada como aplicada no computador principal.";
/// ... when it waits in the queue here.
const CLIENT_QUEUED: &str = "As outras mudanças aplicadas foram enviadas a ele. As de tarefa (set, status) que estão na fila são conferidas pelo computador principal quando chegarem lá, pela versão: uma que encontrar a tarefa mudada vira um cartão de conflito no Ponte. A edição do registro, os anexos e a Lixeira não vão para a fila, porque lá não seriam conferidas: sem o principal na hora de gravar, ficam pendentes (sem_sincronia). Uma delas só aparece na fila quando o pedido chegou ao principal e a resposta se perdeu: ele pode já tê-la gravado, e a fila a reenvia com a mesma identidade.";
/// What a change held back at the time of its write says.
const NOT_SENT: &str = "na hora de gravar, o computador principal não respondeu (ou há alterações mais antigas esperando na fila deste computador), e esta mudança iria para a fila, onde chegaria a ele sem conferência";
/// How long the synchronisation of a revision may take: what a window
/// opened meanwhile is told, and kept (past it the revision ends).
pub const SYNC_DEADLINE: std::time::Duration = std::time::Duration::from_secs(3 * 60);
/// ... and in a dry run there.
const CLIENT_DRY_RUN: &str = "Simulação: conferida com a cópia deste computador, sem sincronizar com o computador principal (a simulação não grava nada; ela só pergunta se ele responde); a execução real sincroniza antes de conferir.";
/// Who synchronises with the main computer before writing: a revision, or
/// the resume of a plan with files still to attach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Subject {
    Revision,
    Import,
}
impl Subject {
    fn who(self) -> &'static str {
        match self {
            Self::Revision => "a revisão",
            Self::Import => "a importação do plano",
        }
    }
    fn before(self) -> &'static str {
        match self {
            Self::Revision => "antes de conferir",
            Self::Import => "antes de anexar o que falta",
        }
    }
}
/// A change the main computer may have stored (the request reached it, the
/// answer could not be used here): pending, never "refused".
const STORED_UNCONFIRMED: &str = "o computador principal pode ter gravado esta mudança, mas a resposta dele não pôde ser conferida aqui. Ela não foi dada como recusada: fica pendente no recibo. Sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando, que a confere de novo; se ela já estiver lá, sai como aplicada pela execução anterior, sem ser gravada duas vezes";
/// What a change held back for the synchronisation says after why.
const NOT_SYNCED: &str = "Sem sincronizar antes, a revisão não sabe se o item mudou no computador principal, e a edição do registro, os anexos e a Lixeira não levam versão que ele confira: esta mudança não foi aplicada. Ela fica pendente no recibo: sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando, que a confere de novo; as mudanças de tarefa (set, status) seguiram, porque o computador principal as confere pela versão.";
/// The same, said once in the notices.
const HELD_BACK: &str = "nada foi aplicado nelas. Sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando: elas são conferidas de novo; o resto do recibo fica como está.";
/// What a change says that waits with an earlier change of the same item.
const SAME_ITEM_HELD: &str = "uma mudança anterior deste mesmo item (um anexo) ficou pendente (sem_sincronia), e esta fica com ela, para as duas serem conferidas juntas, com a mesma leitura: esta mudança não foi aplicada. Ela fica pendente no recibo: sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando.";
/// The refusal of an item whose content has no stable digest.
const NO_DIGEST: &str = "este item não tem resumo estável de conteúdo: o --export-state dá content_sha256 nulo para ele (o registro dele não tem identidade estável, ou uma dependência ou a tarefa-mãe não tem uid), e a revisão não tem como conferir que ele não mudou depois da leitura. Nada foi gravado nesta mudança; edite-o no Ponte.";
/// The same when the reading had no digest and the item has one now.
const NO_DIGEST_READ: &str = "a leitura deste item não tinha resumo de conteúdo (content_sha256 nulo), e por isso não há como conferir que ele não mudou depois dela; agora ele tem um. Nada foi gravado nesta mudança; leia de novo com o --export-state.";
/// The Lixeira asked for a task whose record is there.
const TASK_OF_RECORD_IN_LIXEIRA: &str = "a tarefa não está na Lixeira, mas o registro dela está: se o registro for restaurado, ela volta com ele. A Lixeira não recebe uma tarefa sozinha enquanto o registro dela está lá (nem na tela). Nada foi gravado; para que ela não volte, restaure o registro e mande a tarefa para a Lixeira com uma leitura nova.";
/// What `--import-plan` says of a request id that a revision took.
pub(crate) const USED_BY_REVISION: &str = "request_id: este identificador já foi usado por uma revisão (--revise-plan) neste computador. Um plano novo usa um request_id novo. Nada foi gravado.";

/// What a run did, step by step (sealed in the receipt).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Progress {
    steps: Vec<StepMark>,
    /// The number of the record the new tasks were sent to, kept before
    /// their import starts (a resume after a renumbering uses the same).
    #[serde(default)]
    new_tasks_number: Option<String>,
    #[serde(default)]
    new_tasks_result: Option<PlanResult>,
    /// The changes applied that went to the queue of this computer (on a
    /// connected computer whose main one did not answer them), by path.
    #[serde(default)]
    queued: Vec<String>,
    /// What the run that reserved the revision read of its files (never
    /// their bytes): a repetition answers without them.
    #[serde(default)]
    files: plan_files::Manifest,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StepMark {
    /// Its write was started (the store was called).
    started: bool,
    /// What it gave, once settled.
    done: Option<(Verdict, ChangeOutcome)>,
    /// How many runs left it pending (`sem_sincronia`,
    /// `gravada_sem_confirmacao`): from the second one on the answer says
    /// that repeating may not solve it.
    #[serde(default)]
    pending: u32,
}

/// The reason of a change left pending, for the `attempt`-th run that left
/// it so: from the second one on, what to do if repeating does not solve it.
fn pending_reason(reason: &str, attempt: u32) -> String {
    if attempt < 2 {
        return reason.to_owned();
    }
    format!(
        "{reason} Esta mudança já ficou pendente em {attempt} execuções: se a causa não passar (por exemplo, o principal fora de alcance por muito tempo, ou uma falha deste computador que a sincronização também encontra), repetir não resolve. Abra o Ponte e confira o item; para tentar de novo, faça uma revisão nova, com um request_id novo e uma leitura nova do --export-state."
    )
}
/// A row of the receipt: digest, finished, progress and result (sealed).
type ReceiptRow = (String, i64, Option<Vec<u8>>, Option<Vec<u8>>);
struct RevisionRun {
    digest: String,
    finished: bool,
    progress: Progress,
    result: Option<RevisionResult>,
}

fn sealed<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    crate::protection::seal(&serde_json::to_vec(value)?)
}
fn unsealed<T: serde::de::DeserializeOwned>(blob: &[u8]) -> Result<T> {
    serde_json::from_slice(&crate::protection::unseal(blob)?)
        .context("O recibo da revisão está danificado.")
}

impl Store {
    fn revision_table(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plan_revision_log')",
            [],
            |r| r.get(0),
        )?)
    }
    /// Whether a revision holds this request id here.
    pub(crate) fn revision_uses(&self, request: &str) -> Result<bool> {
        Ok(self.revision_table()?
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM plan_revision_log WHERE request_id=?1)",
                [request],
                |r| r.get(0),
            )?)
    }
    fn revision_run(&self, request: &str) -> Result<Option<RevisionRun>> {
        if !self.revision_table()? {
            return Ok(None);
        }
        let row: Option<ReceiptRow> = self
            .conn
            .query_row(
                "SELECT digest,finished,progress,result FROM plan_revision_log WHERE request_id=?1",
                [request],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((digest, finished, progress, result)) = row else {
            return Ok(None);
        };
        Ok(Some(RevisionRun {
            digest,
            finished: finished != 0,
            progress: progress
                .map(|blob| unsealed(&blob))
                .transpose()?
                .unwrap_or_default(),
            result: result.map(|blob| unsealed(&blob)).transpose()?,
        }))
    }
    /// Reserves the request id, durably, before anything is written (a
    /// transaction of its own; the id is UNIQUE).
    fn reserve_revision(&mut self, request: &str, digest: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(REVISION_TABLE)?;
        let stored: Option<String> = tx
            .query_row(
                "SELECT digest FROM plan_revision_log WHERE request_id=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        match stored {
            None => {
                tx.execute(
                    "INSERT INTO plan_revision_log(request_id,digest,created_at) VALUES(?1,?2,?3)",
                    rusqlite::params![request, digest, chrono::Utc::now().to_rfc3339()],
                )?;
            }
            Some(stored) => ensure!(stored == digest, CHANGED_REVISION),
        }
        tx.commit()?;
        Ok(())
    }
    fn save_progress(&self, request: &str, progress: &Progress) -> Result<()> {
        self.conn.execute(
            "UPDATE plan_revision_log SET progress=?2 WHERE request_id=?1",
            rusqlite::params![request, sealed(progress)?],
        )?;
        Ok(())
    }
    fn finish_revision(&self, request: &str, result: &RevisionResult) -> Result<()> {
        self.conn.execute(
            "UPDATE plan_revision_log SET finished=1,result=?2 WHERE request_id=?1",
            rusqlite::params![request, sealed(result)?],
        )?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The library
// ---------------------------------------------------------------------------

/// Where the reference of the file leads in this library.
enum Located {
    /// One record.
    One(plan_import::DocRow),
    /// None (deleted for good, or not here yet).
    Nowhere,
    /// Several records hold the reference.
    Many(usize),
    /// A manual record named by its number (which a synchronisation changes).
    ByNumber(plan_import::DocRow),
}

/// The record is a manual record the person typed (or a plan posted), not
/// a document of the SIGADOC nor a message imported from the e-mail or a
/// conversation: `None`; otherwise what it is, in words.
fn not_editable(capture: &Capture) -> Option<&'static str> {
    if !capture.is_manual() {
        return Some("é um documento do SIGADOC (ou de outra origem que não o registro manual)");
    }
    // Every import of a message (an e-mail, a conversation pasted or sent by
    // the extension) says where it came from; the `wa_*` keys alone are the
    // ones the record form derives for a conversation typed by hand.
    let imported = capture
        .metadata
        .keys()
        .any(|key| key == "imported_from" || key.starts_with("mail_"));
    imported.then_some("é uma mensagem importada (e-mail ou conversa), guardada como chegou")
}

/// The categories and the project of a `set`, as uids.
#[derive(Clone, Debug, Default)]
struct Names {
    categories: Option<Vec<String>>,
    project: Option<String>,
}

/// What a change writes, through the store function of its screen. The
/// ones without a version the store checks (the record and the Lixeira)
/// carry the digest and the version that were read, checked again in the
/// transaction of the write.
enum Action {
    EditDocument {
        id: i64,
        edit: DocumentEdit,
        read: Reading,
        opened: crate::renumber::ManualRecordRef,
    },
    TrashDocument {
        id: i64,
        read: Reading,
    },
    /// A task saved by its form on the version checked (`set`, `status` or
    /// both): the store refuses it when the version moved.
    SaveTask {
        task: Box<Task>,
        expected: i64,
        clearing_project: bool,
    },
    TrashTask {
        id: i64,
        read: Reading,
    },
    /// A file attached to the record or to a task by `add_attachment`, the
    /// function of the screens; the item checked again against the reading
    /// in the same transaction.
    Attach {
        owner: Owner,
        /// `document` or `task`, for the versions.
        kind: &'static str,
        file: Box<PlanAttachment>,
        read: Reading,
    },
}
/// What `--export-state` gave of an item: its digest and its version.
struct Reading {
    sha: String,
    version: i64,
}
enum Evaluation {
    Apply(Box<Action>, ChangeOutcome),
    Settled(Verdict, ChangeOutcome),
    /// Refused for now, not settled: the revision could not synchronise
    /// with the main computer first (`sem_sincronia`); the same command
    /// checks it again later.
    Held(ChangeOutcome),
}
impl Action {
    /// A write the main computer does not check again (no version goes
    /// with it): the record and the Lixeira.
    fn unchecked_there(&self) -> bool {
        !matches!(self, Action::SaveTask { .. })
    }
}
/// The synchronisation with the main computer before the checks.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SyncState {
    /// Not a computer connected to a main one.
    NotConnected,
    /// Synchronised (a real run).
    Synced,
    /// The main computer answers (a dry run, which does not synchronise).
    Answered,
    /// No synchronisation: why, in words.
    Unavailable(String),
}
/// What a write left.
#[derive(Default)]
struct Performed {
    version_after: Option<i64>,
    /// The store saved nothing new (an identical record version).
    unchanged: bool,
    note: Option<String>,
    /// Checked again in the transaction of the write, the item had changed
    /// after the reading: nothing was written (motive, reason).
    refused: Option<(String, String)>,
    /// The file was on the item already, under this name: nothing written.
    existing: Option<String>,
}

/// The steps of a revision, in the order they run: the edit of the
/// record, each task change in the order of the file, the record to the
/// Lixeira (after its tasks were changed) and the new tasks.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A file of the record (its position in the list).
    DocumentAttachment(usize),
    EditDocument,
    /// A file of a task change (the change, the file).
    TaskAttachment(usize, usize),
    Task(usize),
    TrashDocument,
    NewTasks,
}
/// The files of an item come before its change; a revision without files
/// has the steps it had before them (so a receipt of before them resumes).
fn steps_of(checked: &Checked) -> Vec<Step> {
    let mut steps = Vec::new();
    if let Some(document) = &checked.document {
        steps.extend((0..document.attachments.len()).map(Step::DocumentAttachment));
        if document.edit.any() {
            steps.push(Step::EditDocument);
        }
    }
    for (n, task) in checked.tasks.iter().enumerate() {
        steps.extend((0..task.attachments.len()).map(|k| Step::TaskAttachment(n, k)));
        if task.op.is_some() {
            steps.push(Step::Task(n));
        }
    }
    if checked.document.as_ref().is_some_and(|d| d.trash) {
        steps.push(Step::TrashDocument);
    }
    if checked.new_tasks {
        steps.push(Step::NewTasks);
    }
    steps
}
/// The item a step changes: the steps of one item are checked on one
/// reading, so one held back holds back the later ones of the same item.
fn item_of(checked: &Checked, step: Step) -> Option<String> {
    match step {
        Step::DocumentAttachment(_) | Step::EditDocument | Step::TrashDocument => {
            Some("document".into())
        }
        Step::TaskAttachment(n, _) | Step::Task(n) => {
            Some(format!("task:{}", checked.tasks[n].uid))
        }
        Step::NewTasks => None,
    }
}

/// A value of a diff, in quotes and short: a long one shows where it starts
/// to differ, with its length.
const SHOWN: usize = 80;
fn diff_line(field: &str, before: &str, after: &str) -> String {
    let flat = |text: &str| text.replace("\r\n", "\n").replace('\n', " ↵ ");
    let (before, after) = (flat(before), flat(after));
    let b: Vec<char> = before.chars().collect();
    let a: Vec<char> = after.chars().collect();
    if b.len() <= SHOWN && a.len() <= SHOWN {
        return format!("{field}: \"{before}\" → \"{after}\"");
    }
    let common = b.iter().zip(&a).take_while(|(x, y)| x == y).count();
    let start = common.saturating_sub(20);
    let piece = |chars: &[char]| {
        let start = start.min(chars.len());
        let end = (start + SHOWN).min(chars.len());
        format!(
            "{}{}{}",
            if start > 0 { "…" } else { "" },
            chars[start..end].iter().collect::<String>(),
            if end < chars.len() { "…" } else { "" }
        )
    };
    format!(
        "{field}: \"{}\" → \"{}\" ({} → {} caracteres)",
        piece(&b),
        piece(&a),
        b.len(),
        a.len()
    )
}
/// The fields of the record form, as `capture` has them, with what the
/// revision changes.
fn merged_fields(capture: &Capture, edit: &DocumentEdit) -> ManualFields {
    let mut fields = ManualFields::from_capture(capture);
    if let Some(title) = &edit.title {
        fields.title = title.clone();
    }
    if let Some(text) = &edit.text {
        fields.text = text.clone();
    }
    if let Some(origin) = &edit.origin {
        fields.origin = origin.clone();
    }
    if let Some(date) = &edit.date {
        fields.document_date = date.clone();
    }
    fields
}
/// What the revision changes in the record, field by field, compared as a
/// version stores them (`fields_as_saved`).
fn record_diff(capture: &Capture, edit: &DocumentEdit) -> Vec<String> {
    let current = ManualFields::from_capture(capture);
    let fields = merged_fields(capture, edit);
    let mut lines = Vec::new();
    for (field, before, after) in [
        ("title", current.title.trim(), fields.title.trim()),
        ("text", current.text.trim_end(), fields.text.trim_end()),
        ("origin", current.origin.trim(), fields.origin.trim()),
        (
            "date",
            current.document_date.trim(),
            fields.document_date.trim(),
        ),
    ] {
        if before != after {
            lines.push(diff_line(field, before, after));
        }
    }
    lines
}
fn checklist_text(items: &[(bool, String)]) -> String {
    items
        .iter()
        .map(|(done, text)| format!("[{}] {text}", if *done { "x" } else { " " }))
        .collect::<Vec<_>>()
        .join("; ")
}

impl Store {
    /// The record a reference of `--export-state` names here (the Lixeira
    /// included).
    fn locate(&self, reference: &Reference) -> Result<Located> {
        match reference {
            Reference::Number(number) => {
                let Some((id, _)) = self.document_by_number_any(number)? else {
                    return Ok(Located::Nowhere);
                };
                let Some(row) = self.doc_row(id)? else {
                    return Ok(Located::Nowhere);
                };
                Ok(if row.capture.is_manual() {
                    Located::ByNumber(row)
                } else {
                    Located::One(row)
                })
            }
            Reference::Request(request) => {
                let wanted = Some(request.clone());
                let mut found: Vec<i64> = Vec::new();
                // Where the request of the creation leads: the record whose
                // creation it is (as `--export-state` says).
                if let Some(id) = self.document_of_request(request)? {
                    if self.record_creation(id)? == wanted
                        && self.doc_row(id)?.is_some_and(|row| row.capture.is_manual())
                    {
                        found.push(id);
                    }
                }
                if found.is_empty() {
                    // The version of the creation was deleted for good: the
                    // later versions carry the creation. Every manual record
                    // is looked at.
                    let ids: Vec<i64> = self
                        .conn
                        .prepare("SELECT id FROM documents WHERE latest_capture_id IS NOT NULL ORDER BY id")?
                        .query_map([], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    for id in ids {
                        let manual = self
                            .doc_row(id)
                            .ok()
                            .flatten()
                            .is_some_and(|row| row.capture.is_manual());
                        if manual && self.record_creation(id)? == wanted {
                            found.push(id);
                        }
                    }
                }
                Ok(match found.as_slice() {
                    [] => Located::Nowhere,
                    [id] => match self.doc_row(*id)? {
                        Some(row) => Located::One(row),
                        None => Located::Nowhere,
                    },
                    many => Located::Many(many.len()),
                })
            }
        }
    }

    /// The categories and projects the `set`s name, resolved as the import
    /// resolves them (accents and case ignored; a uid always accepted). A
    /// name that does not resolve refuses the whole revision before
    /// anything is written.
    fn resolve_names(&self, checked: &Checked) -> Result<Vec<Names>> {
        let mut out = Vec::with_capacity(checked.tasks.len());
        let mut library: Option<(Vec<plan_import::Entry>, Vec<plan_import::Entry>)> = None;
        for task in &checked.tasks {
            let Some(TaskOp::Change { set: Some(set), .. }) = &task.op else {
                out.push(Names::default());
                continue;
            };
            if set.categories.is_none() && set.project.is_none() {
                out.push(Names::default());
                continue;
            }
            if library.is_none() {
                library = Some((self.library_categories()?, self.library_projects()?));
            }
            let (categories, projects) = library.as_ref().expect("just read");
            let path = format!("{}.set", task.path);
            let mut names = Names::default();
            if let Some(values) = &set.categories {
                let uids = Store::resolve_all(
                    values,
                    &[],
                    categories,
                    &format!("{path}.categories"),
                    "categoria",
                )?;
                crate::categories::check_item_categories(&uids)
                    .map_err(|e| invalid(format!("{path}.categories: {e}")))?;
                names.categories = Some(uids);
            }
            if let Some(value) = &set.project {
                names.project = Some(if value.trim().is_empty() {
                    String::new()
                } else {
                    Store::resolve_entry(
                        value,
                        &[],
                        projects,
                        &format!("{path}.project"),
                        "projeto",
                    )?
                });
            }
            out.push(names);
        }
        Ok(out)
    }

    /// Runs a revision: checks it, settles what it names in the library,
    /// reserves its request id and applies each change alone, recording
    /// what each one gave. A dry run does all of it but the reservation and
    /// the writes.
    pub fn revise_plan(&mut self, revision: &Revision, dry_run: bool) -> Result<RevisionResult> {
        let filled = self.revision_with_recorded_files(revision)?;
        let revision = filled.as_ref().unwrap_or(revision);
        let checked = check_revision(revision)?;
        let run = self.revision_run(&checked.request)?;
        let reserved = run.is_some();
        if let Some(run) = &run {
            ensure!(run.digest == checked.digest, CHANGED_REVISION);
            if run.finished {
                let mut result = run
                    .result
                    .clone()
                    .context("O recibo da revisão não guardou o resultado.")?;
                result.repeated = true;
                result.dry_run = dry_run;
                return Ok(result);
            }
        } else if self.plan_receipt_exists(&checked.request)? {
            bail!(USED_BY_IMPORT);
        }
        // What the file names in the library, settled before anything is
        // reserved (or brought from a main computer): a revision with a name
        // to correct leaves no trace.
        let names = self.resolve_names(&checked)?;
        let mut located = match &checked.document {
            Some(document) => Some(self.locate(&document.reference)?),
            None => None,
        };
        let mut progress = run.map(|r| r.progress).unwrap_or_default();
        // A file still to attach must be there (a finished revision answered
        // above without its files).
        for (index, step) in steps_of(&checked).into_iter().enumerate() {
            if progress.steps.get(index).is_some_and(|m| m.done.is_some()) {
                continue;
            }
            match step {
                Step::DocumentAttachment(k) => {
                    if let Some(document) = &checked.document {
                        document.attachments[k]
                            .loaded(&format!("changes.document.attachments[{}]", k + 1))?;
                    }
                }
                Step::TaskAttachment(n, k) => {
                    let change = &checked.tasks[n];
                    change.attachments[k].loaded(&format!(
                        "{}.attachments[{}]",
                        change.path,
                        k + 1
                    ))?;
                }
                _ => {}
            }
        }
        let mut new_tasks = if checked.new_tasks {
            Some(self.new_tasks_target(&checked, located.as_ref(), &progress)?)
        } else {
            None
        };
        if let Some(Ok(number)) = &new_tasks {
            // The import's own checks (names of categories and projects
            // of the new tasks), before anything is written.
            self.import_plan_of_revision(
                &new_tasks_plan(&checked.request, number, &revision.tasks),
                true,
            )?;
        }
        // A computer connected to a main one first brings what the main
        // computer has: the record and the Lixeira, which it cannot check
        // again, are checked against it, never against an old copy. Without
        // it they are held back (`sem_sincronia`).
        let sync = self.sync_before(dry_run, Subject::Revision, reserved)?;
        if sync == SyncState::Synced {
            located = match &checked.document {
                Some(document) => Some(self.locate(&document.reference)?),
                None => None,
            };
            if checked.new_tasks {
                new_tasks = Some(self.new_tasks_target(&checked, located.as_ref(), &progress)?);
            }
        }
        // Changes held back for the synchronisation stay pending in the
        // receipt: the same command checks them again later.
        let mut held_back = false;
        if !dry_run {
            self.reserve_revision(&checked.request, &checked.digest)?;
            if progress.files.is_empty() {
                let files = plan_files::manifest(revision.file_lists());
                if !files.is_empty() {
                    progress.files = files;
                    self.save_progress(&checked.request, &progress)?;
                }
            }
        }
        let steps = steps_of(&checked);
        progress.steps.resize(steps.len(), StepMark::default());
        let mut settled: Vec<(Verdict, ChangeOutcome)> = Vec::with_capacity(steps.len());
        let mut new_tasks_result = progress.new_tasks_result.clone();
        // The items with a change held back in this run.
        let mut held_items: std::collections::BTreeSet<String> = Default::default();
        // The files a dry run would already have attached, by item.
        let mut planned: std::collections::BTreeMap<String, usize> = Default::default();
        for (index, step) in steps.iter().enumerate() {
            if let Some(done) = progress.steps[index].done.clone() {
                settled.push(done);
                continue;
            }
            let interrupted = progress.steps[index].started;
            let item = item_of(&checked, *step);
            let attaching = matches!(step, Step::DocumentAttachment(_) | Step::TaskAttachment(..));
            let evaluation = match step {
                Step::DocumentAttachment(_) | Step::TaskAttachment(..) => self
                    .evaluate_attachment(
                        &checked,
                        located.as_ref(),
                        *step,
                        interrupted,
                        item.as_ref()
                            .and_then(|key| planned.get(key))
                            .copied()
                            .unwrap_or(0),
                    )?,
                Step::EditDocument => self.evaluate_document_edit(&checked, located.as_ref())?,
                Step::TrashDocument => self.evaluate_document_trash(&checked, located.as_ref())?,
                Step::Task(n) => self.evaluate_task(&checked.tasks[*n], &names[*n])?,
                Step::NewTasks => {
                    let (verdict, outcome, result) = self.new_tasks_step(
                        revision,
                        &checked,
                        new_tasks.as_ref().expect("a revision with new tasks"),
                        dry_run,
                        &mut progress,
                    )?;
                    new_tasks_result = result;
                    progress.new_tasks_result = new_tasks_result.clone();
                    Evaluation::Settled(verdict, outcome)
                }
            };
            let evaluation = match (evaluation, &sync) {
                (Evaluation::Apply(action, outcome), SyncState::Unavailable(why))
                    if action.unchecked_there() =>
                {
                    held_back = true;
                    let reason = format!("{why}. {NOT_SYNCED}");
                    Evaluation::Held(outcome.because("sem_sincronia", reason))
                }
                (evaluation, _) => evaluation,
            };
            // An earlier change of the same item was held back: this one
            // waits with it, to be checked on the same reading.
            let evaluation = match evaluation {
                Evaluation::Apply(_, outcome)
                    if item.as_ref().is_some_and(|key| held_items.contains(key)) =>
                {
                    held_back = true;
                    Evaluation::Held(outcome.because("sem_sincronia", SAME_ITEM_HELD))
                }
                evaluation => evaluation,
            };
            let (mut verdict, mut outcome) = match evaluation {
                Evaluation::Held(mut outcome) => {
                    // Not settled: pending for the next run (which counts).
                    held_items.extend(item.clone());
                    let attempt = progress.steps[index].pending + 1;
                    if !dry_run {
                        progress.steps[index].pending = attempt;
                        self.save_progress(&checked.request, &progress)?;
                    }
                    outcome.reason = outcome.reason.map(|r| pending_reason(&r, attempt));
                    settled.push((Verdict::Refused, outcome));
                    continue;
                }
                Evaluation::Settled(verdict, outcome) => (verdict, outcome),
                Evaluation::Apply(_, outcome) if dry_run => (Verdict::Applied, outcome),
                Evaluation::Apply(action, mut outcome) => {
                    progress.steps[index].started = true;
                    self.save_progress(&checked.request, &progress)?;
                    #[cfg(test)]
                    if let Some(edit) = hooks::BEFORE_WRITE.with(|h| h.borrow_mut().take()) {
                        edit(self);
                    }
                    let queue_before = self.queue_length()?;
                    self.may_be_stored_there = false;
                    match self.perform(*action) {
                        // Would only have been queued (connected): held back,
                        // nothing written, pending for the next run.
                        Err(error)
                            if error.chain().any(|cause| {
                                cause.downcast_ref::<crate::intranet::WouldQueue>().is_some()
                            }) =>
                        {
                            held_back = true;
                            held_items.extend(item.clone());
                            // Nothing was written now: the mark is what it
                            // was (started by a run that stopped, or not).
                            progress.steps[index].started = interrupted;
                            let attempt = progress.steps[index].pending + 1;
                            progress.steps[index].pending = attempt;
                            self.save_progress(&checked.request, &progress)?;
                            let reason =
                                pending_reason(&format!("{NOT_SENT}. {NOT_SYNCED}"), attempt);
                            settled.push((
                                Verdict::Refused,
                                outcome.because("sem_sincronia", reason),
                            ));
                            continue;
                        }
                        Ok(Performed {
                            refused: Some((motivo, reason)),
                            ..
                        }) => (Verdict::Refused, outcome.because(&motivo, reason)),
                        Ok(done) => {
                            outcome.version_after = done.version_after;
                            if let Some(note) = done.note {
                                outcome.reason = Some(note);
                            }
                            if let Some(name) = done.existing {
                                outcome = outcome.because(
                                    "ja_anexado",
                                    format!("o arquivo já estava anexado a este item quando a revisão foi gravá-lo (como “{name}”); nada foi anexado de novo."),
                                );
                                (Verdict::Existing, outcome)
                            } else if done.unchanged {
                                outcome = outcome.because(
                                    "ja_estava_assim",
                                    "o registro já estava como a revisão pede; nenhuma versão nova foi gravada.",
                                );
                                (Verdict::Unchanged, outcome)
                            } else {
                                if self.connected()? && self.queue_length()? > queue_before {
                                    progress.queued.push(outcome.path.clone());
                                }
                                (Verdict::Applied, outcome)
                            }
                        }
                        // A busy library: the run stops here, unfinished, and
                        // the same command goes on from this change.
                        Err(error) if busy(&error) => return Err(error),
                        // The request reached the main computer and no
                        // refusal came back: it may be stored there. Pending,
                        // marked started: the next run, after synchronising,
                        // finds it there and says it was applied by this one.
                        Err(error) if self.connected()? && self.may_be_stored_there => {
                            held_back = true;
                            held_items.extend(item.clone());
                            let attempt = progress.steps[index].pending + 1;
                            progress.steps[index].pending = attempt;
                            self.save_progress(&checked.request, &progress)?;
                            settled.push((
                                Verdict::Refused,
                                outcome.because(
                                    "gravada_sem_confirmacao",
                                    pending_reason(
                                        &format!("{STORED_UNCONFIRMED} ({error:#})."),
                                        attempt,
                                    ),
                                ),
                            ));
                            continue;
                        }
                        // The store (here or on the main computer) refused
                        // the save because the version moved after the check.
                        Err(error) if version_conflict(&error) => (
                            Verdict::Refused,
                            outcome.because(
                                "alterado_depois_da_leitura",
                                format!("alterado depois da leitura; leia de novo. O item mudou entre a conferência e a gravação, e a gravação foi recusada ({error:#}). Nada foi gravado nesta mudança."),
                            ),
                        ),
                        Err(error) => (
                            Verdict::Refused,
                            outcome.because("recusado_pelo_acervo", format!("{error:#}")),
                        ),
                    }
                }
            };
            if dry_run && attaching && verdict == Verdict::Applied {
                if let Some(key) = &item {
                    *planned.entry(key.clone()).or_default() += 1;
                }
            }
            if interrupted {
                // The run before stopped during this change.
                if verdict == Verdict::Unchanged || verdict == Verdict::Existing {
                    verdict = Verdict::Applied;
                    outcome.motivo = None;
                    outcome.reason = Some(
                        "aplicada pela execução anterior, que foi interrompida logo depois.".into(),
                    );
                } else if verdict == Verdict::Refused {
                    let said = outcome.reason.clone().unwrap_or_default();
                    outcome.reason = Some(format!("{said} (a execução anterior foi interrompida durante esta mudança: confira o item no Ponte.)"));
                }
            }
            if !dry_run {
                progress.steps[index].done = Some((verdict, outcome.clone()));
                self.save_progress(&checked.request, &progress)?;
            }
            settled.push((verdict, outcome));
        }
        let mut result = RevisionResult {
            ok: true,
            request_id: checked.request.clone(),
            dry_run,
            repeated: false,
            ids_provisional: self.client_config()?.is_some(),
            content_in_clear: true,
            aviso: crate::state_export::CLEAR_TEXT_NOTICE.to_owned(),
            document: match &checked.document {
                Some(document) => Some(self.revised_document(&document.reference)?),
                None => None,
            },
            applied: Vec::new(),
            unchanged: Vec::new(),
            existing: Vec::new(),
            refused: Vec::new(),
            new_tasks: new_tasks_result,
            // What this run or an earlier one queued, while the queue still
            // holds changes (an empty one sent them all).
            avisos: self.team_notices(
                &sync,
                dry_run,
                if self.queue_length()? == 0 {
                    &[]
                } else {
                    &progress.queued
                },
                settled
                    .iter()
                    .any(|(verdict, _)| *verdict == Verdict::Applied),
            )?,
        };
        for (verdict, outcome) in settled {
            match verdict {
                Verdict::Applied => result.applied.push(outcome),
                Verdict::Unchanged => result.unchanged.push(outcome),
                Verdict::Existing => result.existing.push(outcome),
                Verdict::Refused => result.refused.push(outcome),
            }
        }
        if !dry_run && !held_back {
            self.finish_revision(&checked.request, &result)?;
        }
        Ok(result)
    }

    /// The revision with what its receipt kept of the files that are not
    /// there any more (`None`: none is missing, or no receipt says what
    /// they were).
    fn revision_with_recorded_files(&self, revision: &Revision) -> Result<Option<Revision>> {
        if !revision.files_gone() {
            return Ok(None);
        }
        let Ok(request) = uuid::Uuid::parse_str(revision.request_id.trim()) else {
            return Ok(None);
        };
        let Some(run) = self.revision_run(&request.hyphenated().to_string())? else {
            return Ok(None);
        };
        if run.progress.files.is_empty() {
            return Ok(None);
        }
        let mut filled = revision.clone();
        plan_files::fill(filled.file_lists_mut(), &run.progress.files);
        Ok(Some(filled))
    }

    /// On a computer connected to a main one, the synchronisation before
    /// anything is checked. It takes the place of the windows, as `--sync`
    /// does, while it lasts: with a window of the library open (which
    /// exchanges with the main computer by itself) or another command, it
    /// does not synchronise. It runs within [`SYNC_DEADLINE`], the time a
    /// window opened meanwhile is told: past it the revision ends (exit code
    /// 7), with nothing of it written, and the process with it. A dry run
    /// writes nothing: it only asks whether it could take that place and
    /// whether the main computer answers.
    pub(crate) fn sync_before(
        &mut self,
        dry_run: bool,
        subject: Subject,
        reserved: bool,
    ) -> Result<SyncState> {
        use crate::single_instance::{self, CommandInfo, CommandStart};
        let who = subject.who();
        if !self.connected()? {
            return Ok(SyncState::NotConnected);
        }
        let db = self.conn.path().map(std::path::PathBuf::from);
        let data_dir = db
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| Path::new(".").to_path_buf());
        #[cfg(test)]
        let deadline = hooks::SYNC_DEADLINE
            .with(|h| h.borrow_mut().take())
            .unwrap_or(SYNC_DEADLINE);
        #[cfg(not(test))]
        let deadline = SYNC_DEADLINE;
        let guard =
            match single_instance::acquire_for_command(&data_dir, &CommandInfo::now(deadline)) {
                CommandStart::Ready(guard) => guard,
                CommandStart::WindowOpen => {
                    return Ok(SyncState::Unavailable(format!(
                        "o Ponte está aberto neste computador, e {who} não sincroniza com o computador principal ao lado de uma janela aberta (a janela troca com ele sozinha, e duas trocas não correm juntas, como no --sync)"
                    )))
                }
                CommandStart::CommandRunning => {
                    return Ok(SyncState::Unavailable(format!(
                        "outra sincronização por linha de comando está em andamento neste computador, e {who} não sincronizou com o computador principal"
                    )))
                }
                CommandStart::Unknown(error) => {
                    return Ok(SyncState::Unavailable(format!(
                        "não foi possível confirmar que o Ponte está fechado neste computador ({error}), e {who} não sincronizou com o computador principal"
                    )))
                }
            };
        #[cfg(test)]
        if let Some(hook) = hooks::DURING_SYNC.with(|h| h.borrow_mut().take()) {
            hook(&data_dir);
        }
        let failed = |error: anyhow::Error| {
            SyncState::Unavailable(match subject {
                Subject::Revision => format!(
                    "a sincronização com o computador principal não deu certo ({error:#}), e a revisão conferiu sem ela"
                ),
                Subject::Import => format!(
                    "a sincronização com o computador principal não deu certo ({error:#})"
                ),
            })
        };
        if dry_run {
            drop(guard);
            let cfg = self.load_intranet_config()?;
            return Ok(crate::intranet::ping_host_from(self, &cfg)
                .map(|_| SyncState::Answered)
                .unwrap_or_else(failed));
        }
        let Some(db) = db else {
            drop(guard);
            return Ok(SyncState::Unavailable(format!(
                "o acervo não tem arquivo, e {who} não sincronizou com o computador principal"
            )));
        };
        #[cfg(test)]
        let slow = hooks::SLOW_SYNC.with(|h| h.borrow_mut().take());
        // The exchange runs on a connection and a thread of its own, so that
        // the deadline ends the revision whatever the exchange waits for.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("ponte-revisao-sincronia".into())
            .spawn(move || {
                #[cfg(test)]
                if let Some(pause) = slow {
                    std::thread::sleep(pause);
                }
                let outcome =
                    Store::open_service(&db).and_then(|mut store| store.sync_from_host(false));
                let _ = sender.send(outcome.map(|_| ()));
            })
            .map_err(|e| {
                anyhow!("Não foi possível começar a sincronização: {e}. Nada foi revisado.")
            })?;
        match receiver.recv_timeout(deadline) {
            Ok(Ok(())) => {
                drop(guard);
                Ok(SyncState::Synced)
            }
            Ok(Err(error)) => {
                drop(guard);
                Ok(failed(error))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                drop(guard);
                Ok(failed(anyhow!("ela parou por um erro interno do Ponte")))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // The exchange may still be writing: the place of the windows
                // stays taken until this process ends, which it does now.
                std::mem::forget(guard);
                Err(Refusal {
                    motivo: "prazo_esgotado",
                    exit_code: crate::cli_sync::EXIT_DEADLINE,
                    message: format!(
                        "A sincronização com o computador principal, que {who} faz {}, passou de {} e foi encerrada. {} Sincronize pela janela, que não tem esse prazo, feche o Ponte e repita o mesmo comando.",
                        subject.before(),
                        match deadline.as_secs().div_ceil(60) {
                            0 | 1 => "1 minuto".to_owned(),
                            n => format!("{n} minutos"),
                        },
                        if subject == Subject::Revision && !reserved {
                            "Nada foi revisado (o recibo nem foi reservado)."
                        } else {
                            "Nada desta execução foi gravado."
                        }
                    ),
                }
                .into())
            }
        }
    }

    /// What the answer tells of the team: in a shared folder, that what was
    /// applied is queued; on a connected computer, whether the changes were
    /// sent or wait in the queue here, and what the main computer checks.
    fn team_notices(
        &self,
        sync: &SyncState,
        dry_run: bool,
        queued: &[String],
        applied: bool,
    ) -> Result<Vec<String>> {
        use crate::intranet::IntranetMode;
        let mut notices = Vec::new();
        match self.load_intranet_config()?.mode {
            IntranetMode::SharedFolder => notices.push(FOLDER_NOTICE.to_owned()),
            IntranetMode::Client => {
                if let SyncState::Unavailable(why) = sync {
                    notices.push(format!(
                        "{why}. A edição do registro, os anexos e a Lixeira que a revisão pedia ficaram pendentes (sem_sincronia), e com eles as outras mudanças do mesmo item: {HELD_BACK}"
                    ));
                }
                if dry_run {
                    notices.push(CLIENT_DRY_RUN.to_owned());
                } else if !applied {
                    notices.push(CLIENT_NOTHING.to_owned());
                } else if queued.is_empty() {
                    notices.push(CLIENT_SENT.to_owned());
                } else {
                    notices.push(format!(
                        "Computador conectado ao principal: ficaram na fila deste computador, e serão enviadas quando o principal responder (na próxima sincronização), estas mudanças aplicadas: {}. {CLIENT_QUEUED}",
                        queued.join(", ")
                    ));
                }
            }
            IntranetMode::Local | IntranetMode::Host => {}
        }
        Ok(notices)
    }

    /// The record as it is now, for the answer.
    fn revised_document(&self, reference: &Reference) -> Result<RevisedDocument> {
        let mut out = RevisedDocument {
            reference: reference.text(),
            number: None,
            title: None,
            state: "missing".into(),
            manual: None,
        };
        match self.locate(reference)? {
            Located::One(row) | Located::ByNumber(row) => {
                out.number = Some(row.capture.document_number.clone());
                out.title = Some(row.capture.title.clone());
                out.state = if row.trashed { "trashed" } else { "present" }.into();
                out.manual = Some(row.capture.is_manual());
            }
            Located::Many(_) => out.state = "ambiguous".into(),
            Located::Nowhere => {}
        }
        Ok(out)
    }

    /// The one record the reference leads to, or the refusal of the change
    /// (no record, several, or a manual record named by its number).
    fn record_of<'a>(
        located: Option<&'a Located>,
        outcome: &ChangeOutcome,
    ) -> std::result::Result<&'a plan_import::DocRow, Box<ChangeOutcome>> {
        let reference = outcome.reference.clone().unwrap_or_default();
        match located {
            Some(Located::One(row)) => Ok(row),
            Some(Located::ByNumber(_)) => Err(Box::new(outcome.clone().because(
                "referencia_por_numero",
                format!("um registro manual é endereçado pela referência pedido:… que o --export-state dá, não pelo número ({reference}), que muda na sincronização. Leia de novo e use o campo reference."),
            ))),
            Some(Located::Many(n)) => Err(Box::new(outcome.clone().because(
                "referencia_ambigua",
                format!("{n} registros têm a referência {reference} neste acervo (dois registros chegaram com a mesma identidade); nada foi gravado neles. Confira-os no Ponte."),
            ))),
            _ => Err(Box::new(outcome.clone().because(
                "nao_encontrado",
                format!("nenhum registro com a referência {reference} neste acervo (foi excluído de vez, ou ainda não chegou por sincronização). Leia de novo com o --export-state."),
            ))),
        }
    }

    /// The refusal of a change made after the reading.
    fn changed_after_reading(&self, kind: &str, id: i64, read: i64) -> String {
        let meta = self.item_version(kind, id).unwrap_or_default();
        format!(
            "alterado depois da leitura; leia de novo. O item foi alterado {} depois que o --export-state o leu (versão lida #{read}, versão agora #{}). Nada foi gravado nesta mudança; rode o --export-state de novo e, se ainda for o caso, faça uma revisão nova com o que ele der.",
            crate::edit_check::saved_by(&meta, &self.active_actor()),
            meta.version
        )
    }

    fn document_outcome(change: &CheckedDocument, operation: &str) -> ChangeOutcome {
        let mut outcome = ChangeOutcome::new("changes.document", "document", operation);
        outcome.reference = Some(change.reference.text());
        outcome.version_read = Some(change.version);
        outcome
    }

    /// What `--export-state` says of the record now: (version, digest).
    fn record_reading(&self, id: i64) -> Result<(i64, Option<String>)> {
        let now = crate::state_export::document_now(self, id)?.unwrap_or(Value::Null);
        Ok((
            now["version"]
                .as_i64()
                .unwrap_or_else(|| self.item_version("document", id).map_or(0, |m| m.version)),
            now["content_sha256"].as_str().map(str::to_owned),
        ))
    }

    fn evaluate_document_edit(
        &self,
        checked: &Checked,
        located: Option<&Located>,
    ) -> Result<Evaluation> {
        let change = checked.document.as_ref().expect("an edit of the record");
        let outcome = Self::document_outcome(change, "edit");
        let row = match Self::record_of(located, &outcome) {
            Ok(row) => row,
            Err(refused) => return Ok(Evaluation::Settled(Verdict::Refused, *refused)),
        };
        let mut outcome = outcome;
        outcome.title = Some(row.capture.title.clone());
        let (version, sha) = self.record_reading(row.id)?;
        outcome.version_now = Some(version);
        if row.trashed {
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because(
                    "na_lixeira",
                    "o registro está na Lixeira; restaure-o no Ponte e leia de novo.",
                ),
            ));
        }
        if let Some(what) = not_editable(&row.capture) {
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because(
                    "nao_manual",
                    format!("o documento {what}; só um registro manual é editado por revisão."),
                ),
            ));
        }
        outcome.diff = record_diff(&row.capture, &change.edit);
        if outcome.diff.is_empty() {
            return Ok(Evaluation::Settled(
                Verdict::Unchanged,
                outcome.because(
                    "ja_estava_assim",
                    "o registro já está como a revisão pede; nada foi gravado.",
                ),
            ));
        }
        if sha.as_deref() != Some(change.sha.as_str()) {
            let said = self.changed_after_reading("document", row.id, change.version);
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because("alterado_depois_da_leitura", said),
            ));
        }
        let opened = self.manual_record_ref(row.id)?;
        Ok(Evaluation::Apply(
            Box::new(Action::EditDocument {
                id: row.id,
                edit: change.edit.clone(),
                read: Reading {
                    sha: change.sha.clone(),
                    version: change.version,
                },
                opened,
            }),
            outcome,
        ))
    }

    fn evaluate_document_trash(
        &self,
        checked: &Checked,
        located: Option<&Located>,
    ) -> Result<Evaluation> {
        let change = checked.document.as_ref().expect("the record to trash");
        let outcome = Self::document_outcome(change, "trash");
        let row = match Self::record_of(located, &outcome) {
            Ok(row) => row,
            Err(refused) => return Ok(Evaluation::Settled(Verdict::Refused, *refused)),
        };
        let mut outcome = outcome;
        outcome.title = Some(row.capture.title.clone());
        let (version, sha) = self.record_reading(row.id)?;
        outcome.version_now = Some(version);
        // Read again: the task changes before this step may have sent it.
        if crate::trash::contains(&self.conn, Kind::Document, row.id)? {
            return Ok(Evaluation::Settled(
                Verdict::Unchanged,
                outcome.because(
                    "ja_estava_assim",
                    "o registro já está na Lixeira; nada foi gravado.",
                ),
            ));
        }
        if let Some(what) = not_editable(&row.capture) {
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because(
                    "nao_manual",
                    format!(
                        "o documento {what}; só um registro manual vai para a Lixeira por revisão."
                    ),
                ),
            ));
        }
        outcome
            .diff
            .push("situação: presente → na Lixeira (restaurável pela Lixeira do Ponte; nada é apagado de vez)".into());
        if sha.as_deref() != Some(change.sha.as_str()) {
            let said = self.changed_after_reading("document", row.id, change.version);
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because("alterado_depois_da_leitura", said),
            ));
        }
        Ok(Evaluation::Apply(
            Box::new(Action::TrashDocument {
                id: row.id,
                read: Reading {
                    sha: change.sha.clone(),
                    version: change.version,
                },
            }),
            outcome,
        ))
    }

    fn evaluate_task(&self, change: &CheckedTask, names: &Names) -> Result<Evaluation> {
        let op = change
            .op
            .as_ref()
            .context("A mudança da tarefa não pede nada além de anexos.")?;
        let operation = match op {
            TaskOp::Trash => "trash",
            TaskOp::Change { set: None, .. } => "status",
            TaskOp::Change { .. } => "edit",
        };
        let mut outcome = ChangeOutcome::new(&change.path, "task", operation);
        outcome.uid = Some(change.uid.clone());
        outcome.version_read = Some(change.version);
        // Two rows with the uid: neither is written (F3.2).
        let id = match crate::tasks::task_by_uid(&self.conn, &change.uid) {
            Ok(Some((id, _))) => id,
            Ok(None) => {
                return Ok(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because(
                        "nao_encontrado",
                        "nenhuma tarefa com esse uid neste acervo (foi excluída de vez, ou ainda não chegou por sincronização). Leia de novo com o --export-state.",
                    ),
                ))
            }
            Err(error) => {
                return Ok(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because("uid_repetido", format!("{error:#}")),
                ))
            }
        };
        let Some(now) = crate::state_export::task_now(self, id)? else {
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because(
                    "nao_encontrado",
                    "a tarefa não pôde ser lida neste acervo; nada foi gravado nela.",
                ),
            ));
        };
        outcome.title = now["title"].as_str().map(str::to_owned);
        outcome.version_now = now["version"].as_i64();
        // In the Lixeira by itself, or with its record.
        let trashed = now["state"] == json!("trashed");
        let now_sha = now["content_sha256"].as_str().map(str::to_owned);
        // The content checked against the reading: refused when it moved,
        // or when either side has no digest to compare.
        let check = |outcome: ChangeOutcome| -> std::result::Result<Reading, Box<Evaluation>> {
            match (&change.sha, &now_sha) {
                (Some(read), Some(now)) if read == now => Ok(Reading {
                    sha: read.clone(),
                    version: change.version,
                }),
                (Some(_), Some(_)) => {
                    let said = self.changed_after_reading("task", id, change.version);
                    Err(Box::new(Evaluation::Settled(
                        Verdict::Refused,
                        outcome.because("alterado_depois_da_leitura", said),
                    )))
                }
                (_, None) => Err(Box::new(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because("sem_resumo", NO_DIGEST),
                ))),
                (None, Some(_)) => Err(Box::new(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because("sem_resumo", NO_DIGEST_READ),
                ))),
            }
        };
        let (set, status) = match op {
            TaskOp::Trash => {
                if crate::trash::contains(&self.conn, Kind::Task, id)? {
                    return Ok(Evaluation::Settled(
                        Verdict::Unchanged,
                        outcome.because(
                            "ja_estava_assim",
                            "a tarefa já está na Lixeira; nada foi gravado.",
                        ),
                    ));
                }
                if trashed {
                    // Only its record is there: restored, it comes back with
                    // the task. The Lixeira takes no task alone while its
                    // record is there (nor on the screens).
                    return Ok(Evaluation::Settled(
                        Verdict::Refused,
                        outcome.because("na_lixeira", TASK_OF_RECORD_IN_LIXEIRA),
                    ));
                }
                outcome.diff.push("situação: presente → na Lixeira (restaurável pela Lixeira do Ponte; nada é apagado de vez)".into());
                return Ok(match check(outcome.clone()) {
                    Ok(read) => {
                        Evaluation::Apply(Box::new(Action::TrashTask { id, read }), outcome)
                    }
                    Err(refused) => *refused,
                });
            }
            TaskOp::Change { set, status } => (set, status),
        };
        if trashed {
            return Ok(Evaluation::Settled(
                Verdict::Refused,
                outcome.because(
                    "na_lixeira",
                    "a tarefa está na Lixeira (ela ou o documento dela); restaure-a no Ponte e leia de novo.",
                ),
            ));
        }
        // The task as the screens read it (categories and project that
        // still exist).
        let current = self
            .list_tasks()?
            .into_iter()
            .find(|t| t.id == id)
            .context("A tarefa não foi encontrada entre as tarefas em uso.")?;
        let mut task = current.clone();
        if let Some(set) = set {
            if let Some(v) = &set.title {
                task.title = v.clone();
            }
            if let Some(v) = &set.action {
                task.action = v.clone();
            }
            if let Some(v) = &set.notes {
                task.notes = v.clone();
            }
            if let Some(v) = &set.due_date {
                task.due_date = v.clone();
            }
            if let Some(v) = &set.priority {
                task.priority = v.clone();
            }
            if let Some(v) = &set.assignee {
                task.assignee = v.clone();
            }
            if let Some(v) = &set.checklist {
                task.checklist = v.clone();
            }
            if let (Some(start), Some(end)) = (&set.scheduled_start, &set.scheduled_end) {
                task.scheduled_start = start.clone();
                task.scheduled_end = end.clone();
            }
            if let Some(v) = set.estimate_minutes {
                task.estimate_minutes = v;
            }
            if let Some(v) = &names.categories {
                task.categories = v.clone();
            }
            if let Some(v) = &names.project {
                task.project_uid = v.clone();
            }
        }
        // The status as the list concludes and reopens it.
        match status {
            Some(Status::Concluded) if task.status != "concluida" => {
                task.status = "concluida".into();
                task.completed_at = None;
            }
            Some(Status::Pending) if task.status == "concluida" => {
                task.status = "pendente".into();
                task.completed_at = None;
            }
            Some(Status::Pending) if task.status != "pendente" => {
                return Ok(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because(
                        "situacao",
                        format!(
                            "status pendente reabre uma tarefa concluída; esta não está concluída (situação \"{}\"). Troque a situação dela no Ponte.",
                            current.status
                        ),
                    ),
                ))
            }
            _ => {}
        }
        outcome.diff = self.task_diff(&current, &task)?;
        if outcome.diff.is_empty() {
            return Ok(Evaluation::Settled(
                Verdict::Unchanged,
                outcome.because(
                    "ja_estava_assim",
                    "a tarefa já está como a revisão pede; nada foi gravado.",
                ),
            ));
        }
        if let Err(refused) = check(outcome.clone()) {
            return Ok(*refused);
        }
        // `set`, `status` or both: one save of the task form on the version
        // checked (the content is the one read, so the save goes on the
        // version it has now, as `edit_check` says). The store refuses it
        // when the version moved meanwhile, here and on the main computer;
        // the status is changed as the list changes it, and a conclusion
        // still concludes the joined documents (`save_task_inner`).
        let action = Action::SaveTask {
            clearing_project: task.project_uid.is_empty() && !current.project_uid.is_empty(),
            task: Box::new(task),
            expected: outcome.version_now.unwrap_or_default(),
        };
        Ok(Evaluation::Apply(Box::new(action), outcome))
    }

    /// A file to attach to the record or to a task (`step`), checked as the
    /// other changes: the item found by its identity and not in the
    /// Lixeira, its content as read (`content_sha256`). The file there
    /// already (the same content, in use) is `existing` whatever the
    /// reading, decided first, as `unchanged` is; the same name with
    /// another content, the same file in the Lixeira of the item and an
    /// item with 20 files are refused. `interrupted`: the run before started
    /// this step, so the file there, even in the Lixeira, is the one it
    /// attached. `planned`: the files a dry run would already have attached
    /// to the same item.
    fn evaluate_attachment(
        &self,
        checked: &Checked,
        located: Option<&Located>,
        step: Step,
        interrupted: bool,
        planned: usize,
    ) -> Result<Evaluation> {
        let refused =
            |outcome: ChangeOutcome, motivo: &str, reason: String| -> Result<Evaluation> {
                Ok(Evaluation::Settled(
                    Verdict::Refused,
                    outcome.because(motivo, reason),
                ))
            };
        let (entry, mut outcome, owner, kind, now_sha, read) = match step {
            Step::DocumentAttachment(k) => {
                let change = checked
                    .document
                    .as_ref()
                    .context("O registro da revisão.")?;
                let entry = &change.attachments[k];
                let mut outcome = Self::document_outcome(change, "attach");
                outcome.path = format!("changes.document.attachments[{}]", k + 1);
                outcome.attachment = entry.attached();
                let row = match Self::record_of(located, &outcome) {
                    Ok(row) => row,
                    Err(refused) => return Ok(Evaluation::Settled(Verdict::Refused, *refused)),
                };
                outcome.title = Some(row.capture.title.clone());
                let (version, sha) = self.record_reading(row.id)?;
                outcome.version_now = Some(version);
                if row.trashed {
                    return refused(
                        outcome,
                        "na_lixeira",
                        "o registro está na Lixeira; nada é anexado a ele. Restaure-o no Ponte e leia de novo.".into(),
                    );
                }
                (
                    entry,
                    outcome,
                    Owner::Document(row.id),
                    "document",
                    sha,
                    (Some(change.sha.clone()), change.version),
                )
            }
            Step::TaskAttachment(n, k) => {
                let change = &checked.tasks[n];
                let entry = &change.attachments[k];
                let mut outcome = ChangeOutcome::new(
                    &format!("{}.attachments[{}]", change.path, k + 1),
                    "task",
                    "attach",
                );
                outcome.uid = Some(change.uid.clone());
                outcome.version_read = Some(change.version);
                outcome.attachment = entry.attached();
                let id = match crate::tasks::task_by_uid(&self.conn, &change.uid) {
                    Ok(Some((id, _))) => id,
                    Ok(None) => return refused(
                        outcome,
                        "nao_encontrado",
                        "nenhuma tarefa com esse uid neste acervo (foi excluída de vez, ou ainda não chegou por sincronização). Leia de novo com o --export-state.".into(),
                    ),
                    Err(error) => return refused(outcome, "uid_repetido", format!("{error:#}")),
                };
                let Some(now) = crate::state_export::task_now(self, id)? else {
                    return refused(
                        outcome,
                        "nao_encontrado",
                        "a tarefa não pôde ser lida neste acervo; nada foi anexado a ela.".into(),
                    );
                };
                outcome.title = now["title"].as_str().map(str::to_owned);
                outcome.version_now = now["version"].as_i64();
                if now["state"] == json!("trashed") {
                    return refused(
                        outcome,
                        "na_lixeira",
                        "a tarefa está na Lixeira (ela ou o documento dela); nada é anexado a ela. Restaure-a no Ponte e leia de novo.".into(),
                    );
                }
                (
                    entry,
                    outcome,
                    Owner::Task(id),
                    "task",
                    now["content_sha256"].as_str().map(str::to_owned),
                    (change.sha.clone(), change.version),
                )
            }
            _ => bail!("Etapa de anexo inválida."),
        };
        let file = entry.known(&outcome.path)?;
        let description = entry.description();
        outcome.diff.push(format!(
            "anexo novo: \"{}\" ({}, {}){}",
            file.name,
            file.kind,
            crate::labels::file_size(file.size as u64),
            if description.is_empty() {
                String::new()
            } else {
                format!(", descrição \"{description}\"")
            }
        ));
        match plan_files::standing(&self.conn, owner, file)? {
            Standing::Present { name } => {
                let said = if plan_files::same_name(&name, &file.name) {
                    "o arquivo já está anexado a este item (mesmo nome e mesmo conteúdo); nada foi anexado de novo.".to_owned()
                } else {
                    format!("o mesmo conteúdo já está anexado a este item, com o nome “{name}”; nada foi anexado de novo.")
                };
                return Ok(Evaluation::Settled(
                    Verdict::Existing,
                    outcome.because("ja_anexado", said),
                ));
            }
            Standing::Trashed if interrupted => {
                return Ok(Evaluation::Settled(
                    Verdict::Existing,
                    outcome.because(
                        "ja_anexado",
                        "o arquivo foi anexado pela execução anterior e está agora na Lixeira deste item; nada foi anexado de novo.",
                    ),
                ))
            }
            Standing::Trashed => return refused(
                outcome,
                "anexo_na_lixeira",
                "o mesmo arquivo está na Lixeira deste item; restaure-o pela Lixeira do Ponte, em vez de anexá-lo de novo. Nada foi anexado.".into(),
            ),
            Standing::NameTaken { name } => return refused(
                outcome,
                "mesmo_nome_outro_conteudo",
                format!("este item já tem um anexo “{name}” com outro conteúdo. A revisão não põe dois arquivos com o mesmo nome num item nem renomeia um deles. Nada foi anexado; renomeie o arquivo (por exemplo, com a data ou a versão no nome) e faça uma revisão nova."),
            ),
            Standing::Absent => {}
        }
        let count = plan_files::in_use(&self.conn, owner)? + planned;
        if count >= MAX_PER_OWNER {
            return refused(
                outcome,
                "limite_de_anexos",
                format!("este item já tem {count} anexos, o máximo é {MAX_PER_OWNER}; nada foi anexado. Exclua um anexo que não seja mais necessário (ele vai para a Lixeira) e faça uma revisão nova."),
            );
        }
        let (read_sha, read_version) = read;
        let sha = match (read_sha, now_sha) {
            (Some(read), Some(now)) if read == now => read,
            (Some(_), Some(_)) => {
                let said = self.changed_after_reading(kind, owner.id(), read_version);
                return refused(outcome, "alterado_depois_da_leitura", said);
            }
            (_, None) => return refused(outcome, "sem_resumo", NO_DIGEST.into()),
            (None, Some(_)) => return refused(outcome, "sem_resumo", NO_DIGEST_READ.into()),
        };
        Ok(Evaluation::Apply(
            Box::new(Action::Attach {
                owner,
                kind,
                file: Box::new(entry.clone()),
                read: Reading {
                    sha,
                    version: read_version,
                },
            }),
            outcome,
        ))
    }

    /// What changes in a task, from what to what, by the names of `set`.
    fn task_diff(&self, before: &Task, after: &Task) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        let mut text = |field: &str, a: &str, b: &str| {
            if a != b {
                lines.push(diff_line(field, a, b));
            }
        };
        text("title", &before.title, &after.title);
        text("action", &before.action, &after.action);
        text("status", &before.status, &after.status);
        text("priority", &before.priority, &after.priority);
        text("due_date", &before.due_date, &after.due_date);
        text(
            "scheduled_start",
            &before.scheduled_start,
            &after.scheduled_start,
        );
        text("scheduled_end", &before.scheduled_end, &after.scheduled_end);
        text(
            "estimate_minutes",
            &before.estimate_minutes.to_string(),
            &after.estimate_minutes.to_string(),
        );
        text("assignee", &before.assignee, &after.assignee);
        text("notes", &before.notes, &after.notes);
        text(
            "checklist",
            &checklist_text(&before.checklist),
            &checklist_text(&after.checklist),
        );
        if before.categories != after.categories {
            let names: std::collections::BTreeMap<String, String> = self
                .list_categories()?
                .into_iter()
                .map(|c| (c.uid, c.name))
                .collect();
            let shown = |uids: &[String]| {
                uids.iter()
                    .map(|u| names.get(u).cloned().unwrap_or_else(|| u.clone()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(diff_line(
                "categories",
                &shown(&before.categories),
                &shown(&after.categories),
            ));
        }
        if before.project_uid != after.project_uid {
            let projects = self.list_projects()?;
            let shown = |uid: &str| {
                if uid.is_empty() {
                    "(sem projeto)".to_owned()
                } else {
                    projects
                        .iter()
                        .find(|p| p.uid == uid)
                        .map_or_else(|| uid.to_owned(), |p| p.name.clone())
                }
            };
            lines.push(diff_line(
                "project",
                &shown(&before.project_uid),
                &shown(&after.project_uid),
            ));
        }
        Ok(lines)
    }

    /// Writes one change through the store function of its screen. The
    /// record and the Lixeira, which the store writes with no version to
    /// check, are checked again and written in ONE transaction of the
    /// library (`BEGIN IMMEDIATE`): no save of the window lands between the
    /// check and the write, and the record is written from the content read
    /// inside it. A task saved by its form is checked by the store itself,
    /// on the version checked.
    fn perform(&mut self, action: Action) -> Result<Performed> {
        let version = |store: &Store, kind: &str, id: i64| {
            store.item_version(kind, id).ok().map(|m| m.version)
        };
        match action {
            Action::EditDocument {
                id,
                edit,
                read,
                opened,
            } => self.checked_write(|store| {
                let (_, sha) = store.record_reading(id)?;
                if sha.as_deref() != Some(read.sha.as_str()) {
                    return Ok(store.refused_now("document", id, read.version));
                }
                #[cfg(test)]
                hooks::inside_checked_write();
                let row = store
                    .doc_row(id)?
                    .context("O registro não foi encontrado.")?;
                let fields = merged_fields(&row.capture, &edit);
                let receipt = store.update_manual_document_expecting(id, Some(&opened), &fields)?;
                Ok(Performed {
                    version_after: version(store, "document", receipt.document_id),
                    unchanged: crate::manual::unchanged(&receipt),
                    note: (receipt.document_id != id).then(|| {
                        "o registro mudou de lugar ao sincronizar: a versão nova foi gravada no registro onde ele está agora.".to_owned()
                    }),
                    ..Performed::default()
                })
            }),
            Action::TrashDocument { id, read } => self.checked_write(|store| {
                let (_, sha) = store.record_reading(id)?;
                if sha.as_deref() != Some(read.sha.as_str()) {
                    return Ok(store.refused_now("document", id, read.version));
                }
                #[cfg(test)]
                hooks::inside_checked_write();
                store.trash_item(Target {
                    kind: Kind::Document,
                    id,
                })?;
                Ok(Performed {
                    version_after: version(store, "document", id),
                    ..Performed::default()
                })
            }),
            Action::TrashTask { id, read } => self.checked_write(|store| {
                let now = crate::state_export::task_now(store, id)?.unwrap_or(Value::Null);
                if now["content_sha256"].as_str() != Some(read.sha.as_str()) {
                    return Ok(store.refused_now("task", id, read.version));
                }
                #[cfg(test)]
                hooks::inside_checked_write();
                store.trash_item(Target {
                    kind: Kind::Task,
                    id,
                })?;
                Ok(Performed {
                    version_after: version(store, "task", id),
                    ..Performed::default()
                })
            }),
            Action::Attach {
                owner,
                kind,
                file,
                read,
            } => self.checked_write(|store| {
                let now = match owner {
                    Owner::Task(id) => crate::state_export::task_now(store, id)?
                        .and_then(|v| v["content_sha256"].as_str().map(str::to_owned)),
                    _ => store.record_reading(owner.id())?.1,
                };
                if now.as_deref() != Some(read.sha.as_str()) {
                    return Ok(store.refused_now(kind, owner.id(), read.version));
                }
                let known = file.known("attachments")?;
                // Read again inside the write: the file there already, or a
                // name taken since the check.
                match plan_files::standing(&store.conn, owner, known)? {
                    Standing::Present { name } => {
                        return Ok(Performed {
                            existing: Some(name),
                            ..Performed::default()
                        })
                    }
                    Standing::Trashed => {
                        return Ok(Performed {
                            refused: Some((
                                "anexo_na_lixeira".into(),
                                "o mesmo arquivo foi para a Lixeira deste item depois da conferência; restaure-o pela Lixeira do Ponte. Nada foi anexado.".into(),
                            )),
                            ..Performed::default()
                        })
                    }
                    Standing::NameTaken { name } => {
                        return Ok(Performed {
                            refused: Some((
                                "mesmo_nome_outro_conteudo".into(),
                                format!("este item recebeu, depois da conferência, um anexo “{name}” com outro conteúdo; nada foi anexado."),
                            )),
                            ..Performed::default()
                        })
                    }
                    Standing::Absent => {}
                }
                #[cfg(test)]
                hooks::inside_checked_write();
                let loaded = file.loaded("attachments")?;
                store.add_attachment(owner, &loaded.name, file.description(), &loaded.data)?;
                Ok(Performed::default())
            }),
            Action::SaveTask {
                task,
                expected,
                clearing_project,
            } => {
                let id = if clearing_project {
                    self.save_task_clearing_project(&task, Some(expected))?
                } else {
                    self.save_task_checked(&task, Some(expected))?
                };
                Ok(Performed {
                    version_after: version(self, "task", id),
                    note: self.take_cascade_notes().first().cloned(),
                    ..Performed::default()
                })
            }
        }
    }

    /// `work` in one transaction of the library, except on a computer
    /// connected to a main one. There the write is a request to the main
    /// computer, which no local transaction holds: it is checked right
    /// before it is sent, against this computer's copy, and it is sent or
    /// not made at all ([`Store::send_only`], decided where the write is
    /// made): one that would only be queued is refused with
    /// [`crate::intranet::WouldQueue`], nothing written.
    fn checked_write(
        &mut self,
        work: impl FnOnce(&mut Store) -> Result<Performed>,
    ) -> Result<Performed> {
        if !self.connected()? {
            return self.in_one_transaction(work);
        }
        // Put back by the guard however the write ends (a panic too).
        let mut guard = crate::storage::SendOnly::on(self);
        work(&mut guard)
    }

    /// How many changes wait in the queue of this computer.
    fn queue_length(&self) -> Result<usize> {
        Ok(self.list_offline_outbox()?.len())
    }

    /// This computer sends its changes to a main computer.
    fn connected(&self) -> Result<bool> {
        Ok(self
            .client_config()?
            .is_some_and(|cfg| cfg.mode == crate::intranet::IntranetMode::Client))
    }

    /// A write that, checked again in its transaction, met the item changed
    /// after the reading.
    fn refused_now(&self, kind: &str, id: i64, read: i64) -> Performed {
        Performed {
            refused: Some((
                "alterado_depois_da_leitura".into(),
                self.changed_after_reading(kind, id, read),
            )),
            ..Performed::default()
        }
    }

    /// The number of the record the new tasks go to, or why they cannot go.
    fn new_tasks_target(
        &self,
        checked: &Checked,
        located: Option<&Located>,
        progress: &Progress,
    ) -> Result<std::result::Result<String, (String, String)>> {
        let refuse = |motivo: &str, reason: String| Ok(Err((motivo.to_owned(), reason)));
        let reference = checked
            .document
            .as_ref()
            .map(|d| d.reference.text())
            .unwrap_or_default();
        let row = match located {
            Some(Located::One(row)) => row,
            Some(Located::ByNumber(_)) => return refuse(
                "referencia_por_numero",
                format!("um registro manual é endereçado pela referência pedido:… que o --export-state dá, não pelo número ({reference}); as tarefas novas não foram criadas."),
            ),
            Some(Located::Many(n)) => return refuse(
                "referencia_ambigua",
                format!("{n} registros têm a referência {reference} neste acervo; as tarefas novas não foram criadas. Confira-os no Ponte."),
            ),
            _ => return refuse(
                "nao_encontrado",
                format!("nenhum registro com a referência {reference} neste acervo; as tarefas novas não foram criadas."),
            ),
        };
        // An import of them that started keeps the number it was given.
        if self.plan_receipt_exists(&checked.request)? {
            if let Some(number) = &progress.new_tasks_number {
                return Ok(Ok(number.clone()));
            }
        }
        if row.trashed {
            return refuse(
                "na_lixeira",
                "o registro está na Lixeira; as tarefas novas não foram criadas. Restaure-o no Ponte e repita.".into(),
            );
        }
        let number = row.capture.document_number.clone();
        // The number must lead to this very record here.
        if self.document_by_number_any(&number)?.map(|(id, _)| id) != Some(row.id) {
            return refuse(
                "referencia_ambigua",
                format!("o número {number} do registro leva a outro documento neste acervo; as tarefas novas não foram criadas. Sincronize e leia de novo."),
            );
        }
        Ok(Ok(number))
    }

    /// The new tasks: created by the import, under the revision's request
    /// id (their uids derive from it), on the record.
    fn new_tasks_step(
        &mut self,
        revision: &Revision,
        checked: &Checked,
        target: &std::result::Result<String, (String, String)>,
        dry_run: bool,
        progress: &mut Progress,
    ) -> Result<(Verdict, ChangeOutcome, Option<PlanResult>)> {
        let mut outcome = ChangeOutcome::new("tasks", "new_tasks", "create");
        outcome.reference = checked.document.as_ref().map(|d| d.reference.text());
        let number = match target {
            Ok(number) => number,
            Err((motivo, reason)) => {
                return Ok((
                    Verdict::Refused,
                    outcome.because(motivo, reason.clone()),
                    None,
                ))
            }
        };
        let plan = new_tasks_plan(&checked.request, number, &revision.tasks);
        if !dry_run {
            progress.new_tasks_number = Some(number.clone());
            self.save_progress(&checked.request, progress)?;
        }
        let result = match self.import_plan_of_revision(&plan, dry_run) {
            Ok(result) => result,
            Err(error) if busy(&error) => return Err(error),
            Err(error) => {
                return Ok((
                    Verdict::Refused,
                    outcome.because("recusado_pelo_acervo", format!("{error:#}")),
                    None,
                ))
            }
        };
        for task in &result.tasks {
            let new = if dry_run {
                task.state == plan_import::ItemState::ToCreate
            } else {
                task.created_now
            };
            if new {
                outcome
                    .diff
                    .push(format!("nova tarefa: \"{}\" ({})", task.title, task.uid));
            }
        }
        let verdict = if outcome.diff.is_empty() {
            outcome = outcome.because(
                "ja_estava_assim",
                "as tarefas novas já tinham sido criadas; nada foi gravado.",
            );
            Verdict::Unchanged
        } else {
            Verdict::Applied
        };
        Ok((verdict, outcome, Some(result)))
    }
}

/// The refusal of a save whose version moved (`record_mutation`, here or on
/// the main computer).
fn version_conflict(error: &anyhow::Error) -> bool {
    crate::intranet::is_edit_conflict(error)
}

/// A busy library (the window is writing), not a refusal of the change.
fn busy(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(failure, _))
                if matches!(
                    failure.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
        )
    })
}

/// Test hooks: a save between the check of a change and its write, and the
/// receipt of a run that stopped.
#[cfg(test)]
pub(crate) mod hooks {
    use super::*;
    use std::cell::RefCell;

    type Edit = Box<dyn FnOnce(&mut Store)>;
    type WithFolder = Box<dyn FnOnce(&Path)>;
    thread_local! {
        /// Runs once, on the library, right before the next change is
        /// written (after its check): what a save of the window does when
        /// it lands there.
        pub(crate) static BEFORE_WRITE: RefCell<Option<Edit>> = RefCell::new(None);
        /// Runs once inside the write of the record or of the Lixeira, right
        /// after the item was checked again and before it is written.
        pub(crate) static INSIDE_CHECKED_WRITE: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
        /// Runs once, with the folder of the library, while the revision
        /// holds the place of the windows to synchronise.
        pub(crate) static DURING_SYNC: RefCell<Option<WithFolder>> = RefCell::new(None);
        /// The deadline of the synchronisation of the revision, for a test.
        pub(crate) static SYNC_DEADLINE: RefCell<Option<std::time::Duration>> = const { RefCell::new(None) };
        /// How long the synchronisation of the revision waits before it
        /// starts, for a test.
        pub(crate) static SLOW_SYNC: RefCell<Option<std::time::Duration>> = const { RefCell::new(None) };
    }

    /// Runs [`INSIDE_CHECKED_WRITE`] when one is set.
    pub(crate) fn inside_checked_write() {
        if let Some(hook) = INSIDE_CHECKED_WRITE.with(|h| h.borrow_mut().take()) {
            hook();
        }
    }

    /// The receipt of `revision` as a run that stopped at once leaves it:
    /// reserved, step `started` marked as started, nothing settled, nothing
    /// written.
    pub(crate) fn plant(store: &mut Store, revision: &Revision, started: usize) {
        let checked = check_revision(revision).unwrap();
        store
            .reserve_revision(&checked.request, &checked.digest)
            .unwrap();
        let mut progress = Progress::default();
        progress
            .steps
            .resize(steps_of(&checked).len(), StepMark::default());
        progress.steps[started].started = true;
        store.save_progress(&checked.request, &progress).unwrap();
    }

    /// The finished receipt of `request` turned into the one of a run that
    /// stopped at step `from`: the steps before it stay settled, the ones
    /// from it on are not (`from` is marked as started when `started`).
    pub(crate) fn reopen(store: &Store, request: &str, from: usize, started: bool) {
        let mut progress = store.revision_run(request).unwrap().unwrap().progress;
        for (index, mark) in progress.steps.iter_mut().enumerate().skip(from) {
            mark.done = None;
            mark.started = started && index == from;
        }
        store.save_progress(request, &progress).unwrap();
        store
            .conn
            .execute(
                "UPDATE plan_revision_log SET finished=0,result=NULL WHERE request_id=?1",
                [request],
            )
            .unwrap();
    }
}

// ---------------------------------------------------------------------------
// The command line
// ---------------------------------------------------------------------------

/// What follows `--revise-plan` on the command line.
#[derive(Debug, PartialEq, Eq)]
pub struct CliOptions {
    pub file: String,
    pub dry_run: bool,
    /// Where to write the result (a NEW file, only for this account).
    pub output: Option<String>,
}

/// The options may come in any order; the file is the one argument that is
/// not an option.
pub fn parse_cli(args: &[String]) -> Result<CliOptions> {
    let mut file = None;
    let mut dry_run = false;
    let mut output = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--dry-run" => {
                ensure!(!dry_run, "--dry-run foi informado duas vezes. Uso: {USAGE}");
                dry_run = true;
            }
            "--saida" => {
                ensure!(
                    output.is_none(),
                    "--saida foi informado duas vezes. Uso: {USAGE}"
                );
                match rest.next() {
                    Some(value) if !value.starts_with("--") && !value.trim().is_empty() => {
                        output = Some(value.clone())
                    }
                    _ => bail!("Informe o arquivo depois de --saida. Uso: {USAGE}"),
                }
            }
            other if other.starts_with("--") => {
                bail!("Opção desconhecida: {other}. Uso: {USAGE}")
            }
            other => {
                ensure!(
                    file.is_none(),
                    "Informe um só arquivo de revisão (recebi também {other}). Uso: {USAGE}"
                );
                file = Some(other.to_owned());
            }
        }
    }
    let file = file.ok_or_else(|| anyhow!("Informe o nome do arquivo da revisão. Uso: {USAGE}"))?;
    Ok(CliOptions {
        file,
        dry_run,
        output,
    })
}

/// Reads the revision file at `file`, as the command reads it, and the
/// files it attaches, once (relative paths from the folder of `file`).
pub fn load_revision(file: &Path) -> Result<Revision> {
    let mut revision = parse_revision(&plan_import::read_limited(&file.display().to_string())?)?;
    revision.load_attachments(plan_files::folder_of(file))?;
    Ok(revision)
}

/// What the command says when it did nothing.
const NOTHING_DONE: &str = "Nada foi revisado.";
/// What a busy library leaves (a run may have applied some changes).
const BUSY_DONE: &str = "Repetir o mesmo comando é seguro: continua de onde parou e não aplica de novo o que já foi aplicado.";

/// The lock of `--import-plan`, shared: an import and a revision never run
/// together on this computer.
fn lock(db: &Path) -> Result<std::fs::File> {
    plan_import::lock_import(db).map_err(|error| {
        if error.to_string().starts_with("Já há") {
            anyhow!("Já há uma importação ou revisão de plano em andamento neste computador; tente de novo quando ela terminar. {NOTHING_DONE}")
        } else {
            error
        }
    })
}

/// The command: creates the `--saida` file (before the library is looked
/// at, never in a folder of the Ponte, only for this account), reads and
/// checks the file, takes the lock of the plans (not for `--dry-run`, which
/// writes nothing), runs the revision and prints the result as JSON to
/// `stdout` (and writes it to `--saida`). A revision with refused changes
/// ends with exit code [`EXIT_SOME_REFUSED`] after the whole report was
/// written; one applied whose result could not be written to `--saida`,
/// with exit code 3 (the JSON is on `stdout`). On failure the error is
/// returned and `--saida` gets `{"ok":false,"motivo":"...","erro":"..."}`.
pub fn execute(options: &CliOptions, place: &Place, stdout: &mut dyn Write) -> Result<()> {
    let mut output = match &options.output {
        Some(path) => Some(cli_output::create(path, &place.refused(), NOTHING_DONE)?),
        None => None,
    };
    let db = crate::paths::db_path_in(place.data_dir);
    let outcome = (|| -> Result<RevisionResult> {
        let revision = load_revision(Path::new(&options.file))?;
        // Everything that needs no library is settled before it is opened
        // (with a file that is not there, the receipt says the rest).
        if revision.files_known() {
            check_revision(&revision)?;
        }
        if !db.is_file() {
            return Err(cli_output::refusal(
                "sem_acervo",
                format!("Ainda não há acervo neste computador (abra o Ponte uma vez); não há o que revisar. {NOTHING_DONE}"),
            ));
        }
        let _lock = if options.dry_run {
            plan_import::check_readable_as_is(&db)?;
            None
        } else {
            Some(lock(&db)?)
        };
        // A simulation reads the library as it is (never migrates it).
        let mut store = if options.dry_run {
            Store::open_as_is(&db)
        } else {
            Store::open(&db)
        }
        .map_err(|e| cli_output::friendly(e, NOTHING_DONE))?;
        store
            .revise_plan(&revision, options.dry_run)
            .map_err(|e| cli_output::friendly(e, BUSY_DONE))
    })();
    match outcome {
        Ok(result) => {
            let json = serde_json::to_string(&result)?;
            // A console that is not there (the release build) is no failure.
            let _ = writeln!(stdout, "{json}");
            if let Some(out) = &mut output {
                if let Err(error) = out.write_all(json.as_bytes()) {
                    if options.dry_run {
                        bail!(
                            "Simulação (--dry-run): nada foi revisado. O resultado não pôde ser gravado em {}: {error}. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome.",
                            out.path
                        );
                    }
                    return Err(Refusal {
                        motivo: "aplicada_sem_saida",
                        exit_code: plan_import::EXIT_APPLIED_UNREPORTED,
                        message: format!(
                            "A revisão FOI aplicada, mas o resultado não pôde ser gravado em {}: {error}. O resultado completo está na saída padrão. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome. Repetir o comando só devolve o resultado gravado.",
                            out.path
                        ),
                    }
                    .into());
                }
            }
            if !result.refused.is_empty() {
                return Err(Refusal {
                    motivo: "mudancas_recusadas",
                    exit_code: EXIT_SOME_REFUSED,
                    message: format!(
                        "{} de {} mudanças {} recusadas (a lista refused do resultado diz por quê); {}",
                        result.refused.len(),
                        result.refused.len()
                            + result.applied.len()
                            + result.unchanged.len()
                            + result.existing.len(),
                        if result.dry_run { "seriam" } else { "foram" },
                        if result.dry_run {
                            "a simulação não gravou nada."
                        } else {
                            "as outras foram aplicadas, cada uma sozinha."
                        }
                    ),
                }
                .into());
            }
            Ok(())
        }
        Err(error) => {
            if let Some(out) = &mut output {
                out.write_error(&error);
            }
            Err(error)
        }
    }
}

/// `ponteproj.exe --revise-plan ...` (the arguments after the command).
pub fn run_cli(args: &[String]) -> Result<()> {
    let options = parse_cli(args)?;
    let resolution = crate::paths::resolution()?;
    crate::paths::ensure_openable(&resolution.data_dir)?;
    execute(
        &options,
        &Place {
            data_dir: &resolution.data_dir,
            home: resolution.home.as_deref(),
            notice: resolution.notice.as_deref(),
        },
        &mut std::io::stdout(),
    )
}
