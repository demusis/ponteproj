//! `--import-plan`: a manual record (or an existing document, or none:
//! `without_document`) plus 1 to 100 linked tasks, and the projects and
//! categories the plan lists that are not in the library yet, created from
//! a JSON file, resumable and idempotent by `request_id`.
//!
//! What the module keeps, and why:
//!
//! - Nothing is written until the file has been read, parsed and checked
//!   without the library (`parse_plan`, `check_plan`), and a dry run writes
//!   nothing at all, not even the receipt table.
//! - The receipt (`plan_import_log`, a LOCAL table: it is not part of the
//!   synchronised snapshot) is RESERVED before the first write, in a
//!   transaction of its own, with the request id UNIQUE. It holds only what
//!   survives a synchronisation: the request id, a digest of the canonical
//!   plan, who holds the reservation and how far the run got (step markers
//!   written before and after each step). The record is found through
//!   `requests` (request id -> document, which travels in snapshots) and the
//!   tasks through their uids (derived from the request id and the position
//!   in the plan). Local ids, the manual number and the titles are read again
//!   on every run.
//! - A rerun creates what was not created yet and, normally, leaves alone
//!   what the person deleted or edited. It is NOT a guarantee in every
//!   window (see "Limites" in `CONTRIBUINDO.md`): the plan is never one
//!   transaction, and a task purged for good between its write and its
//!   progress mark is created again.
pub use crate::plan_files::PlanAttachment;
use crate::{
    attachments::Owner,
    manual::{ManualFields, KINDS},
    model::{Capture, MAX_CAPTURE_TEXT_BYTES},
    plan_files::{self, Standing},
    record_import::{validate_record, Created, NewAttachment, NewRecord},
    storage::Store,
    tasks::{Task, ACTIONS},
    trash::Kind,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

/// Most tasks one plan may create.
pub const MAX_TASKS: usize = 100;
pub(crate) const PRIORITIES: [&str; 4] = ["baixa", "normal", "alta", "urgente"];

/// An old key of an e-mail record (F5a) is not a request that created it: it
/// names no record elsewhere.
fn is_alias_row(request: &str, version: &[u8]) -> Result<bool> {
    let made: Capture = serde_json::from_slice(&crate::protection::unseal(version)?)
        .context("O conteúdo do documento está danificado ou em formato incompatível.")?;
    Ok(crate::mail::is_request_alias(request, &made))
}

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub request_id: String,
    pub document: Option<PlanDocument>,
    pub document_number: Option<String>,
    pub tasks: Vec<PlanTask>,
    #[serde(default)]
    pub complete_triage: bool,
    /// The tasks hang from no record (instead of `document` or
    /// `document_number`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub without_document: bool,
    /// Projects to create when missing (left alone when they exist).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<PlanProject>,
    /// Categories to create when missing (left alone when they exist).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<PlanCategory>,
}
/// The new fields are left out of the canonical plan when they say
/// nothing, so the digest of a plan of before them does not change.
fn is_false(value: &bool) -> bool {
    !*value
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanProject {
    pub name: String,
    #[serde(default)]
    pub objective: String,
    #[serde(default)]
    pub assignee: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub start_date: String,
    #[serde(default)]
    pub target_date: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanCategory {
    pub name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDocument {
    pub title: String,
    pub text: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub categories: Vec<String>,
    /// Files attached to the new record, with it (all or nothing).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PlanAttachment>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanTask {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub due_date: String,
    #[serde(default = "normal")]
    pub priority: String,
    #[serde(default)]
    pub assignee: String,
    #[serde(default)]
    pub checklist: Vec<(bool, String)>,
    #[serde(default)]
    pub scheduled_start: String,
    #[serde(default)]
    pub scheduled_end: String,
    #[serde(default)]
    pub estimate_minutes: u32,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub project: String,
    /// Files attached to the new task, once it exists (one by one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<PlanAttachment>,
}
fn normal() -> String {
    "normal".into()
}

const PLAN_FIELDS: [&str; 8] = [
    "request_id",
    "document",
    "document_number",
    "without_document",
    "projects",
    "categories",
    "tasks",
    "complete_triage",
];
const PROJECT_FIELDS: [&str; 6] = [
    "name",
    "objective",
    "assignee",
    "status",
    "start_date",
    "target_date",
];
const CATEGORY_FIELDS: [&str; 1] = ["name"];
/// Most projects, and most categories, one plan may name in its sections.
pub const MAX_ENTRIES: usize = 20;
const DOCUMENT_FIELDS: [&str; 8] = [
    "title",
    "text",
    "type",
    "date",
    "origin",
    "note",
    "categories",
    "attachments",
];
const TASK_FIELDS: [&str; 13] = [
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
    "attachments",
];

/// Said once in any message that names a task: the list starts at 1.
const COUNT_NOTE: &str =
    " (nas mensagens, tasks[1] é a primeira tarefa da lista: a contagem começa em 1)";
/// The same for the sections `projects` and `categories` of the plan.
const SECTION_NOTE: &str = " (nas mensagens, projects[1] e categories[1] são o primeiro item de cada lista: a contagem começa em 1)";
fn with_count_note(message: String) -> String {
    if message.contains("a contagem começa em 1") {
        message
    } else if message.contains("tasks[") {
        format!("{message}{COUNT_NOTE}")
    } else if names_section(&message) {
        format!("{message}{SECTION_NOTE}")
    } else {
        message
    }
}
/// Whether a message names an item of `projects` or of the top-level
/// `categories` (not `document.categories[…]`).
fn names_section(message: &str) -> bool {
    message.contains("projects[")
        || message
            .match_indices("categories[")
            .any(|(at, _)| !message[..at].ends_with('.'))
}
/// The uids of `kind` in the Lixeira; none in a library read as it is
/// (a dry run), whose Lixeira does not know them yet.
fn trashed_in(
    conn: &rusqlite::Connection,
    kind: crate::trash::Kind,
) -> Result<std::collections::BTreeSet<String>> {
    let known: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('trash') WHERE name='uid')",
        [],
        |r| r.get(0),
    )?;
    if !known {
        return Ok(Default::default());
    }
    crate::trash::trashed_uids(conn, kind)
}

fn invalid(message: String) -> anyhow::Error {
    anyhow!(with_count_note(message))
}

/// The text of the file: UTF-8 (with or without BOM) or UTF-16 with BOM (what
/// the redirection of Windows PowerShell 5 writes). Anything else is refused
/// with the way to save it right.
pub fn decode_text(bytes: &[u8]) -> Result<String> {
    const HOW: &str = "Salve o arquivo como UTF-8 (no Bloco de Notas: Salvar como > Codificação UTF-8; no PowerShell: Set-Content -Encoding utf8 ou [System.IO.File]::WriteAllText(caminho, texto)).";
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(rest.to_vec()).map_err(|_| {
            anyhow!("O arquivo tem a marca UTF-8 mas traz bytes que não são UTF-8. {HOW}")
        });
    }
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let little = bytes[0] == 0xFF;
        let body = &bytes[2..];
        ensure!(
            body.len().is_multiple_of(2),
            "O arquivo UTF-16 está truncado (número ímpar de bytes). {HOW}"
        );
        let units: Vec<u16> = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if little {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        return String::from_utf16(&units)
            .map_err(|_| anyhow!("O arquivo UTF-16 tem caracteres inválidos. {HOW}"));
    }
    ensure!(
        !bytes.contains(&0),
        "O arquivo parece estar em UTF-16 sem marca de ordem de bytes. {HOW}"
    );
    String::from_utf8(bytes.to_vec())
        .map_err(|_| anyhow!("O arquivo não está em UTF-8 (talvez ANSI/Windows-1252). {HOW}"))
}

/// Reads a plan from the bytes of a file; every complaint is a Portuguese
/// sentence with the line and column of the problem and, for the shape of
/// the plan, the JSON field it is about.
pub fn parse_plan(bytes: &[u8]) -> Result<Plan> {
    let text = decode_text(bytes)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("JSON inválido: {}", syntax_message(&e)))?;
    match serde_json::from_str::<Plan>(&text) {
        Ok(plan) => Ok(plan),
        Err(error) => {
            let place = format!("linha {}, coluna {}", error.line(), error.column());
            let detail = shape_problem(&value).unwrap_or_else(|| serde_message(&error.to_string()));
            Err(invalid(format!("Plano inválido: {detail} ({place})")))
        }
    }
}

fn without_position(message: &str) -> &str {
    message
        .rsplit_once(" at line ")
        .map_or(message, |(head, _)| head)
}
pub(crate) fn syntax_message(error: &serde_json::Error) -> String {
    let raw = error.to_string();
    let head = without_position(&raw);
    let said = if head.contains("EOF while parsing") {
        "o texto termina antes do fim do JSON (falta fechar { [ ou aspas)".to_owned()
    } else if head.contains("expected value") {
        "esperava um valor (texto entre aspas, número, true, false, null, [ ou {)".to_owned()
    } else if head.contains("expected `,` or `}`") {
        "esperava vírgula ou } (falta uma vírgula entre campos ou sobrou texto)".to_owned()
    } else if head.contains("expected `,` or `]`") {
        "esperava vírgula ou ] (falta uma vírgula entre itens ou sobrou texto)".to_owned()
    } else if head.contains("expected `:`") {
        "esperava dois-pontos (:) depois do nome do campo".to_owned()
    } else if head.contains("key must be a string") {
        "o nome do campo precisa estar entre aspas duplas".to_owned()
    } else if head.contains("trailing comma") {
        "vírgula sobrando antes de } ou ]".to_owned()
    } else if head.contains("trailing characters") {
        "há texto depois do fim do JSON".to_owned()
    } else if head.contains("control character") {
        "quebra de linha ou tabulação dentro de um texto: escreva \\n ou \\t".to_owned()
    } else if head.contains("invalid escape") {
        "sequência de escape inválida dentro de um texto (para uma barra invertida escreva \\\\)"
            .to_owned()
    } else if head.contains("expected ident") {
        "palavra inválida (use true, false ou null, sem aspas)".to_owned()
    } else if head.contains("number") {
        "número inválido".to_owned()
    } else if head.contains("unicode") || head.contains("surrogate") || head.contains("hex escape")
    {
        "escape \\u inválido dentro de um texto".to_owned()
    } else {
        format!("erro de sintaxe ({head})")
    };
    format!(
        "{said}, na linha {}, coluna {}",
        error.line(),
        error.column()
    )
}
/// The typed deserializer's own complaint, in Portuguese, when the walk over
/// the plan found nothing more specific.
pub(crate) fn serde_message(raw: &str) -> String {
    let head = without_position(raw);
    let quoted = |prefix: &str| {
        head.strip_prefix(prefix)
            .and_then(|rest| rest.split('`').next())
            .map(str::to_owned)
    };
    if let Some(name) = quoted("unknown field `") {
        format!("campo desconhecido \"{name}\"")
    } else if let Some(name) = quoted("missing field `") {
        format!("falta o campo obrigatório \"{name}\"")
    } else if let Some(name) = quoted("duplicate field `") {
        format!("campo repetido \"{name}\"")
    } else {
        format!("valor de tipo ou formato inválido ({head})")
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "nulo",
        Value::Bool(_) => "verdadeiro/falso",
        Value::Number(_) => "número",
        Value::String(_) => "texto",
        Value::Array(_) => "lista",
        Value::Object(_) => "objeto",
    }
}
pub(crate) fn unknown_field(
    object: &serde_json::Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Option<String> {
    object
        .keys()
        .find(|key| !allowed.contains(&key.as_str()))
        .map(|key| {
            format!(
            "{path}: campo desconhecido \"{key}\" (confira a grafia); os campos aceitos são: {}",
            allowed.join(", ")
        )
        })
}
pub(crate) fn wrong_type(path: &str, expected: &str, found: &Value) -> String {
    format!(
        "{path}: esperava {expected}, mas encontrei {}",
        json_kind(found)
    )
}
pub(crate) fn texts(
    object: &serde_json::Map<String, Value>,
    keys: &[&str],
    path: &str,
) -> Option<String> {
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .filter(|value| !value.is_string())
            .map(|value| wrong_type(&format!("{path}.{key}"), "um texto entre aspas", value))
    })
}
pub(crate) fn text_list(
    object: &serde_json::Map<String, Value>,
    key: &str,
    path: &str,
) -> Option<String> {
    let value = object.get(key)?;
    let Some(items) = value.as_array() else {
        return Some(wrong_type(
            &format!("{path}.{key}"),
            "uma lista de textos",
            value,
        ));
    };
    items.iter().enumerate().find_map(|(index, item)| {
        (!item.is_string()).then(|| {
            wrong_type(
                &format!("{path}.{key}[{}]", index + 1),
                "um texto entre aspas",
                item,
            )
        })
    })
}

/// The first thing wrong with the SHAPE of the plan (unknown or missing
/// fields, wrong types), with the JSON path.
pub(crate) fn shape_problem(root: &Value) -> Option<String> {
    let Some(plan) = root.as_object() else {
        return Some("o arquivo deve conter um objeto JSON ({ ... }) com request_id, document (ou document_number, ou without_document) e tasks".into());
    };
    if let Some(message) = unknown_field(plan, &PLAN_FIELDS, "plano") {
        return Some(message);
    }
    match plan.get("request_id") {
        None | Some(Value::Null) => return Some(
            "request_id: campo obrigatório (um UUID, como 47f3f62f-404c-4931-ae04-bc7eb1108c07)"
                .into(),
        ),
        Some(value) if !value.is_string() => {
            return Some(wrong_type(
                "request_id",
                "um texto entre aspas (um UUID)",
                value,
            ))
        }
        _ => {}
    }
    match plan.get("document_number") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(value) => return Some(wrong_type("document_number", "um texto entre aspas", value)),
    }
    for flag in ["complete_triage", "without_document"] {
        match plan.get(flag) {
            None | Some(Value::Bool(_)) => {}
            Some(value) => return Some(wrong_type(flag, "true ou false (sem aspas)", value)),
        }
    }
    for (section, fields, texts_of) in [
        ("projects", &PROJECT_FIELDS[..], &PROJECT_FIELDS[..]),
        ("categories", &CATEGORY_FIELDS[..], &CATEGORY_FIELDS[..]),
    ] {
        let Some(value) = plan.get(section) else {
            continue;
        };
        let Some(items) = value.as_array() else {
            return Some(wrong_type(section, "uma lista [ ... ] de objetos", value));
        };
        for (index, item) in items.iter().enumerate() {
            let path = format!("{section}[{}]", index + 1);
            let Some(object) = item.as_object() else {
                return Some(wrong_type(&path, "um objeto { \"name\": ... }", item));
            };
            if let Some(message) = unknown_field(object, fields, &path) {
                return Some(message);
            }
            if !object.contains_key("name") {
                return Some(format!("{path}.name: campo obrigatório"));
            }
            if let Some(message) = texts(object, texts_of, &path) {
                return Some(message);
            }
        }
    }
    match plan.get("document") {
        None | Some(Value::Null) => {}
        Some(Value::Object(document)) => {
            if let Some(message) = unknown_field(document, &DOCUMENT_FIELDS, "document") {
                return Some(message);
            }
            for required in ["title", "text", "type"] {
                if !document.contains_key(required) {
                    return Some(format!("document.{required}: campo obrigatório"));
                }
            }
            if let Some(message) = texts(
                document,
                &["title", "text", "type", "date", "origin", "note"],
                "document",
            )
            .or_else(|| text_list(document, "categories", "document"))
            .or_else(|| attachments_shape(document, "document"))
            {
                return Some(message);
            }
        }
        Some(value) => return Some(wrong_type("document", "um objeto { ... }", value)),
    }
    let tasks = match plan.get("tasks") {
        None | Some(Value::Null) => {
            return Some("tasks: campo obrigatório (uma lista com 1 a 100 tarefas)".into())
        }
        Some(Value::Array(tasks)) => tasks,
        Some(value) => return Some(wrong_type("tasks", "uma lista [ ... ] de tarefas", value)),
    };
    for (index, task) in tasks.iter().enumerate() {
        let path = format!("tasks[{}]", index + 1);
        let Some(task) = task.as_object() else {
            return Some(wrong_type(&path, "um objeto { ... }", &tasks[index]));
        };
        if let Some(message) = unknown_field(task, &TASK_FIELDS, &path) {
            return Some(message);
        }
        if let Some(message) = texts(
            task,
            &[
                "title",
                "action",
                "notes",
                "due_date",
                "priority",
                "assignee",
                "scheduled_start",
                "scheduled_end",
                "project",
            ],
            &path,
        ) {
            return Some(message);
        }
        if let Some(value) = task.get("estimate_minutes") {
            if !value.as_u64().is_some_and(|n| n <= u64::from(u32::MAX)) {
                return Some(format!(
                    "{path}.estimate_minutes: deve ser um número inteiro de 0 a 525600, sem aspas e sem casas decimais"
                ));
            }
        }
        if let Some(message) =
            text_list(task, "categories", &path).or_else(|| attachments_shape(task, &path))
        {
            return Some(message);
        }
        if let Some(value) = task.get("checklist") {
            let Some(items) = value.as_array() else {
                return Some(wrong_type(
                    &format!("{path}.checklist"),
                    "uma lista de pares [concluído, \"texto\"]",
                    value,
                ));
            };
            for (n, item) in items.iter().enumerate() {
                let good = item.as_array().is_some_and(|pair| {
                    pair.len() == 2 && pair[0].is_boolean() && pair[1].is_string()
                });
                if !good {
                    return Some(format!(
                        "{path}.checklist[{}]: use um par [true ou false, \"texto do item\"]",
                        n + 1
                    ));
                }
            }
        }
    }
    None
}

/// The shape of `attachments` of an object at `path`: a list of objects
/// with `path` (required) and `description`, both texts.
pub(crate) fn attachments_shape(
    object: &serde_json::Map<String, Value>,
    path: &str,
) -> Option<String> {
    let value = object.get("attachments")?;
    let Some(items) = value.as_array() else {
        return Some(wrong_type(
            &format!("{path}.attachments"),
            "uma lista [ ... ] de anexos { \"path\": \"arquivo.pdf\" }",
            value,
        ));
    };
    for (index, item) in items.iter().enumerate() {
        let at = format!("{path}.attachments[{}]", index + 1);
        let Some(attachment) = item.as_object() else {
            return Some(wrong_type(
                &at,
                "um objeto { \"path\": \"arquivo.pdf\", \"description\": \"...\" }",
                item,
            ));
        };
        if let Some(message) = unknown_field(attachment, &plan_files::FIELDS, &at) {
            return Some(message);
        }
        if !attachment.contains_key("path") {
            return Some(format!(
                "{at}.path: campo obrigatório (o caminho do arquivo, relativo à pasta do arquivo do plano ou absoluto)"
            ));
        }
        if let Some(message) = texts(attachment, &plan_files::FIELDS, &at) {
            return Some(message);
        }
    }
    None
}

impl Plan {
    /// Reads, once, the files the plan attaches, with relative paths from
    /// `folder` (the folder of the plan file): see [`crate::plan_files`].
    pub fn load_attachments(&mut self, folder: &Path) -> Result<()> {
        let mut total = 0;
        if let Some(document) = &mut self.document {
            plan_files::load(
                &mut document.attachments,
                folder,
                "document.attachments",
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
    /// The lists of files of the plan, by their place in the file.
    pub(crate) fn file_lists(&self) -> Vec<(String, &[PlanAttachment])> {
        let mut lists = Vec::new();
        if let Some(document) = &self.document {
            lists.push(("document.attachments".to_owned(), &document.attachments[..]));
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
        if let Some(document) = &mut self.document {
            lists.push((
                "document.attachments".to_owned(),
                &mut document.attachments[..],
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
    /// Whether a file of the plan was not there when the plan was read.
    pub fn files_gone(&self) -> bool {
        self.file_lists()
            .iter()
            .any(|(_, list)| list.iter().any(PlanAttachment::is_gone))
    }
    /// Whether every file of the plan is known (read, or from the receipt).
    pub fn files_known(&self) -> bool {
        self.file_lists()
            .iter()
            .all(|(_, list)| list.iter().all(PlanAttachment::is_known))
    }
    /// Whether a task of the plan attaches a file.
    fn task_files(&self) -> bool {
        self.tasks.iter().any(|t| !t.attachments.is_empty())
    }
    /// The files of the record, as the record and its files are created.
    fn record_files(&self) -> Result<Vec<NewAttachment>> {
        let Some(document) = &self.document else {
            return Ok(Vec::new());
        };
        document
            .attachments
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let file = entry.loaded(&format!("document.attachments[{}]", index + 1))?;
                Ok(NewAttachment {
                    name: file.name.clone(),
                    bytes: file.data.clone(),
                    description: entry.description().to_owned(),
                })
            })
            .collect()
    }
}

// ---------------------------------------------------------------------------
// What can be checked without the library
// ---------------------------------------------------------------------------

/// A plan that passed every check that does not need the library.
pub struct Checked {
    /// The request id as the library keeps it: lowercase, hyphenated.
    pub request: String,
    /// Digest of the canonical plan (see `canonical_digest`).
    pub digest: String,
    /// The record to create (a plan with `document`).
    pub record: Option<NewRecord>,
    /// The tasks, with their deterministic uids; the categories and the
    /// project are filled in later, from the library.
    pub tasks: Vec<Task>,
    /// The projects of the section, as they are created when missing (the
    /// uid is drawn when one is created).
    pub projects: Vec<crate::projects::Project>,
    /// The categories of the section, likewise (the colour is chosen when
    /// one is created, as the screens choose it).
    pub categories: Vec<crate::categories::Category>,
}

pub(crate) fn uid(request: &str, index: usize) -> String {
    let hash = Sha256::digest(format!("ponte-plan\n{request}\n{index}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 15) | 0x80;
    bytes[8] = (bytes[8] & 63) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}
/// The uid of a project or a category the plan creates: drawn, as the
/// screens draw it, so two runs of a plan (on two computers, or with a
/// request id used again) never write the same item. It is kept in the
/// receipt before the item is written.
fn new_entry_uid() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
pub(crate) fn iso_date(value: &str) -> bool {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .is_ok_and(|d| d.format("%Y-%m-%d").to_string() == value)
}
pub(crate) fn iso_datetime(value: &str) -> Option<chrono::NaiveDateTime> {
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
        .ok()
        .filter(|d| d.format("%Y-%m-%dT%H:%M").to_string() == value)
}
/// The number as the library compares it: no spaces, upper case.
fn normalised_number(number: &str) -> String {
    number.split_whitespace().collect::<String>().to_uppercase()
}
pub(crate) fn is_clean(value: &str) -> bool {
    !value.chars().any(char::is_control)
}

/// The plan reduced to what it means: the request id lowercase and
/// hyphenated, the number normalised. The structs serialise in a fixed field
/// order and fill the defaults in, so key order, whitespace and omitted
/// defaults of the file do not change the digest.
fn canonical_digest(plan: &Plan, request: &str) -> Result<String> {
    let mut canonical = plan.clone();
    canonical.request_id = request.to_owned();
    canonical.document_number = canonical.document_number.as_deref().map(normalised_number);
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-plan-digest-v2\n");
    hasher.update(serde_json::to_vec(&canonical)?);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Every rule of the plan that does not need the library. The first problem
/// is reported, naming the JSON field and, for a task, its position (counted
/// from 1).
pub fn check_plan(plan: &Plan) -> Result<Checked> {
    let request = uuid::Uuid::parse_str(plan.request_id.trim())
        .map_err(|_| {
            anyhow!("request_id: informe um UUID válido, como 47f3f62f-404c-4931-ae04-bc7eb1108c07")
        })?
        .hyphenated()
        .to_string();
    match (&plan.document, &plan.document_number) {
        (Some(_), Some(_)) => bail!("Informe só um dos campos: document (cria um registro novo), document_number (usa um registro existente) ou without_document: true (tarefas sem documento), não dois."),
        (None, None) if !plan.without_document => bail!("Informe document (cria um registro novo), document_number (usa um registro existente) ou without_document: true (tarefas sem documento)."),
        (Some(_), None) | (None, Some(_)) if plan.without_document => bail!(
            "without_document: true diz que as tarefas não têm documento; não informe também {}. Use só um dos três.",
            if plan.document.is_some() { "document" } else { "document_number" }
        ),
        _ => {}
    }
    ensure!(
        !(plan.without_document && plan.complete_triage),
        "complete_triage: só vale com um registro novo (document); com without_document: true não há registro nem triagem. Remova complete_triage."
    );
    if let Some(number) = &plan.document_number {
        ensure!(
            !number.trim().is_empty() && number.len() <= 160 && is_clean(number),
            "document_number: informe o número do documento, como MANUAL-2026/0004 (até 160 caracteres, sem quebras de linha)."
        );
        ensure!(
            !plan.complete_triage,
            "complete_triage: só vale com um registro novo (document). Com document_number o registro já existe e a triagem dele não é alterada; remova complete_triage."
        );
    }
    ensure!(
        !plan.tasks.is_empty(),
        "tasks: o plano não tem nenhuma tarefa; informe de 1 a {MAX_TASKS}."
    );
    ensure!(
        plan.tasks.len() <= MAX_TASKS,
        "tasks: o plano tem {} tarefas; o máximo é {MAX_TASKS} por plano. Divida em planos menores, cada um com o seu request_id.",
        plan.tasks.len()
    );
    let mut record = None;
    if let Some(doc) = &plan.document {
        record = Some(check_document(doc, &request)?);
    }
    let mut tasks = Vec::with_capacity(plan.tasks.len());
    for (index, input) in plan.tasks.iter().enumerate() {
        tasks.push(check_task(input, index, &request)?);
    }
    let projects = check_projects(&plan.projects)?;
    let categories = check_categories(&plan.categories)?;
    // The files are part of the digest: they must have been read.
    let lists = plan
        .document
        .iter()
        .map(|d| ("document.attachments".to_owned(), &d.attachments))
        .chain(
            plan.tasks
                .iter()
                .enumerate()
                .map(|(i, t)| (format!("tasks[{}].attachments", i + 1), &t.attachments)),
        );
    for (field, list) in lists {
        ensure!(
            list.len() <= crate::attachments::MAX_PER_OWNER,
            invalid(format!(
                "{field}: {} anexos; o máximo é {} por item.",
                list.len(),
                crate::attachments::MAX_PER_OWNER
            ))
        );
        if let Some(index) = list.iter().position(|a| !a.is_known()) {
            list[index].known(&format!("{field}[{}]", index + 1))?;
        }
    }
    let digest = canonical_digest(plan, &request)?;
    // The record carries the plan it came from: the same plan run on
    // another computer is the same record, another plan is not.
    if let Some(record) = record.as_mut() {
        record
            .metadata
            .insert(crate::manual::PLAN_KEY.to_owned(), digest.clone());
    }
    Ok(Checked {
        digest,
        request,
        record,
        tasks,
        projects,
        categories,
    })
}

/// A name of the sections: the same twice (accents and case ignored, the
/// key of the screens) is refused.
fn check_section_names<'a>(
    names: impl Iterator<Item = &'a str>,
    section: &str,
    what: &str,
) -> Result<()> {
    let mut seen: Vec<String> = Vec::new();
    for (index, name) in names.enumerate() {
        let key = crate::labels::fold(name);
        if seen.contains(&key) {
            return Err(invalid(format!(
                "{section}[{}].name: {what} \"{}\" aparece mais de uma vez no plano (a comparação ignora acentos e maiúsculas).",
                index + 1,
                name.trim()
            )));
        }
        seen.push(key);
    }
    Ok(())
}

/// The year of a date of a project must have four digits, as on the screens.
fn project_day(value: &str) -> bool {
    iso_date(value)
        && value
            .get(..4)
            .and_then(|year| year.parse::<u32>().ok())
            .is_some_and(|year| (1900..=9999).contains(&year))
}

fn check_projects(inputs: &[PlanProject]) -> Result<Vec<crate::projects::Project>> {
    use crate::projects::{Project, ProjectStatus, MAX_NAME, MAX_OBJECTIVE};
    ensure!(
        inputs.len() <= MAX_ENTRIES,
        "projects: o plano tem {} projetos; o máximo é {MAX_ENTRIES} por plano.",
        inputs.len()
    );
    let mut out = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let bare = format!("projects[{}]", index + 1);
        let bad = |field: &str, message: String| invalid(format!("{bare}.{field}: {message}"));
        let name = input.name.trim();
        if name.is_empty() {
            return Err(bad(
                "name",
                "obrigatório; informe o nome do projeto.".into(),
            ));
        }
        if name.chars().count() > MAX_NAME || !is_clean(name) {
            return Err(bad(
                "name",
                format!("até {MAX_NAME} caracteres e sem quebras de linha."),
            ));
        }
        let objective_ok = input.objective.len() <= MAX_OBJECTIVE
            && !input
                .objective
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
        if !objective_ok {
            return Err(bad(
                "objective",
                format!(
                    "até {MAX_OBJECTIVE} bytes, sem caracteres de controle (quebras de linha valem)."
                ),
            ));
        }
        if input.assignee.len() > 256 || !is_clean(&input.assignee) {
            return Err(bad(
                "assignee",
                "até 256 bytes e sem quebras de linha.".into(),
            ));
        }
        let offered = "ativo, pausado ou concluido (omitido vale ativo)";
        let status = match input.status.as_str() {
            "" | "ativo" => ProjectStatus::Ativo,
            "pausado" => ProjectStatus::Pausado,
            "concluido" => ProjectStatus::Concluido,
            "arquivado" => {
                return Err(bad(
                    "status",
                    format!("um projeto não é criado arquivado; use {offered}."),
                ))
            }
            other => {
                return Err(bad(
                    "status",
                    format!(
                        "valor inválido \"{other}\"; use {offered}, em minúsculas e sem acento."
                    ),
                ))
            }
        };
        for (field, value) in [
            ("start_date", &input.start_date),
            ("target_date", &input.target_date),
        ] {
            if !value.is_empty() && !project_day(value) {
                return Err(bad(
                    field,
                    format!("data inválida \"{value}\"; use o formato AAAA-MM-DD (por exemplo 2026-12-01), com zeros à esquerda e ano de 1900 a 9999."),
                ));
            }
        }
        if !input.start_date.is_empty()
            && !input.target_date.is_empty()
            && input.target_date < input.start_date
        {
            return Err(bad(
                "target_date",
                "não pode ser anterior a start_date.".into(),
            ));
        }
        let project = Project {
            name: input.name.clone(),
            objective: input.objective.clone(),
            assignee: input.assignee.clone(),
            status,
            start_date: input.start_date.clone(),
            target_date: input.target_date.clone(),
            ..Project::default()
        }
        .normalized();
        // The library's own rules, as a second net.
        project
            .validate()
            .map_err(|e| invalid(format!("{bare}: {e}")))?;
        out.push(project);
    }
    check_section_names(
        inputs.iter().map(|p| p.name.as_str()),
        "projects",
        "o projeto",
    )?;
    Ok(out)
}

fn check_categories(inputs: &[PlanCategory]) -> Result<Vec<crate::categories::Category>> {
    use crate::categories::{Category, MAX_NAME};
    ensure!(
        inputs.len() <= MAX_ENTRIES,
        "categories: o plano tem {} categorias; o máximo é {MAX_ENTRIES} por plano.",
        inputs.len()
    );
    let mut out = Vec::with_capacity(inputs.len());
    for (index, input) in inputs.iter().enumerate() {
        let bare = format!("categories[{}]", index + 1);
        let name = input.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || !is_clean(name) {
            return Err(invalid(format!(
                "{bare}.name: informe o nome da categoria, com até {MAX_NAME} caracteres e sem quebras de linha."
            )));
        }
        let category = Category::new(&input.name, 0).normalized();
        // The library's own rules, as a second net.
        category
            .validate()
            .map_err(|e| invalid(format!("{bare}: {e}")))?;
        out.push(category);
    }
    check_section_names(
        inputs.iter().map(|c| c.name.as_str()),
        "categories",
        "a categoria",
    )?;
    Ok(out)
}

fn check_document(doc: &PlanDocument, request: &str) -> Result<NewRecord> {
    ensure!(
        KINDS.iter().any(|(key, _)| *key == doc.kind),
        "document.type: valor inválido \"{}\"; use um de: {}",
        doc.kind,
        KINDS
            .iter()
            .map(|(key, _)| *key)
            .collect::<Vec<_>>()
            .join(", ")
    );
    let title = doc.title.trim();
    ensure!(
        title.chars().count() >= 3 && title.len() <= 1000 && is_clean(title),
        "document.title: informe um título com pelo menos 3 caracteres, até 1000 bytes e sem quebras de linha."
    );
    ensure!(
        doc.origin.len() <= 1000 && is_clean(&doc.origin),
        "document.origin: até 1000 bytes e sem quebras de linha."
    );
    ensure!(
        doc.date.is_empty() || iso_date(&doc.date),
        "document.date: data inválida \"{}\"; use o formato AAAA-MM-DD (por exemplo 2026-11-22), com zeros à esquerda.",
        doc.date
    );
    ensure!(
        doc.text.len() <= MAX_CAPTURE_TEXT_BYTES,
        "document.text: o texto passa de 500 KB; resuma-o ou anexe o arquivo original depois."
    );
    ensure!(
        doc.note.len() <= 500 * 1024,
        "document.note: a nota passa de 500 KB."
    );
    ensure!(
        doc.categories.len() <= crate::categories::MAX_PER_ITEM,
        "document.categories: no máximo {} categorias por documento.",
        crate::categories::MAX_PER_ITEM
    );
    let record = NewRecord {
        fields: ManualFields {
            kind: doc.kind.clone(),
            title: doc.title.clone(),
            origin: doc.origin.clone(),
            document_date: doc.date.clone(),
            text: doc.text.clone(),
        },
        request_id: request.to_owned(),
        ..Default::default()
    };
    // The library's own rules, as a second net.
    validate_record(&record).map_err(|e| anyhow!("document: {e}"))?;
    Ok(record)
}

fn check_task(input: &PlanTask, index: usize, request: &str) -> Result<Task> {
    let bare = format!("tasks[{}]", index + 1);
    let bad = |field: &str, message: String| invalid(format!("{bare}.{field}: {message}"));
    if input.title.trim().is_empty() {
        return Err(bad(
            "title",
            "obrigatório; informe o título da tarefa.".into(),
        ));
    }
    if input.title.len() > 1000 {
        return Err(bad("title", "o título passa de 1000 bytes.".into()));
    }
    if input.notes.len() > 32000 {
        return Err(bad("notes", "as observações passam de 32000 bytes.".into()));
    }
    if input.action.is_empty() || !ACTIONS.contains(&input.action.as_str()) {
        return Err(bad(
            "action",
            format!(
                "{}; use uma de: {}",
                if input.action.is_empty() {
                    "obrigatória".to_owned()
                } else {
                    format!("valor inválido \"{}\"", input.action)
                },
                ACTIONS.join(", ")
            ),
        ));
    }
    if !PRIORITIES.contains(&input.priority.as_str()) {
        return Err(bad(
            "priority",
            format!(
                "valor inválido \"{}\"; use um de: {} (omitida vale normal)",
                input.priority,
                PRIORITIES.join(", ")
            ),
        ));
    }
    if !input.due_date.is_empty() && !iso_date(&input.due_date) {
        return Err(bad(
            "due_date",
            format!(
                "data inválida \"{}\"; use o formato AAAA-MM-DD (por exemplo 2026-12-01), com zeros à esquerda.",
                input.due_date
            ),
        ));
    }
    if input.assignee.len() > 256 || !is_clean(&input.assignee) {
        return Err(bad(
            "assignee",
            "até 256 bytes e sem quebras de linha.".into(),
        ));
    }
    if input.scheduled_start.is_empty() != input.scheduled_end.is_empty() {
        return Err(bad(
            "scheduled_start",
            "informe scheduled_start e scheduled_end juntos, ou nenhum dos dois.".into(),
        ));
    }
    if !input.scheduled_start.is_empty() {
        let start = iso_datetime(&input.scheduled_start).ok_or_else(|| {
            bad(
                "scheduled_start",
                format!("data e hora inválidas \"{}\"; use AAAA-MM-DDTHH:MM (por exemplo 2026-12-01T09:30).", input.scheduled_start),
            )
        })?;
        let end = iso_datetime(&input.scheduled_end).ok_or_else(|| {
            bad(
                "scheduled_end",
                format!("data e hora inválidas \"{}\"; use AAAA-MM-DDTHH:MM (por exemplo 2026-12-01T10:30).", input.scheduled_end),
            )
        })?;
        if end <= start {
            return Err(bad(
                "scheduled_end",
                "deve ser posterior a scheduled_start.".into(),
            ));
        }
    }
    if input.estimate_minutes > 525_600 {
        return Err(bad("estimate_minutes", "no máximo 525600 minutos.".into()));
    }
    if input.checklist.len() > 100 {
        return Err(bad("checklist", "no máximo 100 itens.".into()));
    }
    if let Some(n) = input
        .checklist
        .iter()
        .position(|(_, text)| text.len() > 1000)
    {
        return Err(bad(
            &format!("checklist[{}]", n + 1),
            "o item passa de 1000 bytes.".into(),
        ));
    }
    if input.categories.len() > crate::categories::MAX_PER_ITEM {
        return Err(bad(
            "categories",
            format!(
                "no máximo {} categorias por tarefa.",
                crate::categories::MAX_PER_ITEM
            ),
        ));
    }
    let mut task = Task::new(0);
    task.document_id = None;
    task.uid = uid(request, index);
    task.title = input.title.clone();
    task.action = input.action.clone();
    task.notes = input.notes.clone();
    task.due_date = input.due_date.clone();
    task.priority = input.priority.clone();
    task.assignee = input.assignee.clone();
    task.checklist = input.checklist.clone();
    task.scheduled_start = input.scheduled_start.clone();
    task.scheduled_end = input.scheduled_end.clone();
    task.estimate_minutes = input.estimate_minutes;
    // The library's own rules, as a second net.
    task.validate()
        .map_err(|e| invalid(format!("{bare}: {e}")))?;
    Ok(task)
}

// ---------------------------------------------------------------------------
// The answer
// ---------------------------------------------------------------------------

/// Where an item of the plan stands now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    /// It exists and is in use.
    Present,
    /// It is in the Lixeira; it is not recreated or restored.
    Trashed,
    /// It was created before and no longer exists (deleted for good); it is
    /// not recreated.
    Missing,
    /// It has never been created (a dry run, or what a run is about to do).
    ToCreate,
}
impl ItemState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Present => "presente",
            Self::Trashed => "na Lixeira",
            Self::Missing => "não existe mais",
            Self::ToCreate => "ainda não criado",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentOutcome {
    pub state: ItemState,
    pub state_label: String,
    /// The record already existed (`document_number`), not made by the plan.
    pub existing: bool,
    pub id: Option<i64>,
    pub number: Option<String>,
    pub title: Option<String>,
    pub created_now: bool,
    /// The files of `document.attachments`, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentOutcome>,
}
/// A file of the plan, and where it stands on its item.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AttachmentOutcome {
    /// Position in its list, counted from 1.
    pub index: usize,
    /// The name it is stored under.
    pub name: String,
    pub description: String,
    pub size: usize,
    /// The SHA-256 of the bytes read from the file.
    pub sha256: String,
    /// The absolute path the file was read from (or looked for at, when it
    /// is not there any more and the receipt says what it was).
    #[serde(default)]
    pub path: String,
    /// `present` (on the item: the same content), `trashed` (in the Lixeira
    /// of the item), `missing` (attached before and deleted for good since,
    /// or its item is gone: not attached again) or `to_create`.
    pub state: ItemState,
    pub state_label: String,
    pub created_now: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskOutcome {
    /// Position in the plan, counted from 1.
    pub index: usize,
    /// The identity that survives synchronisation.
    pub uid: String,
    pub state: ItemState,
    pub state_label: String,
    pub id: Option<i64>,
    pub title: String,
    pub created_now: bool,
    /// The files of `tasks[i].attachments`, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentOutcome>,
}
/// Whether a project or a category of the plan is the plan's own (created
/// by it, with a uid drawn and kept in its receipt) or was already in the
/// library (found by name, accents and case ignored, and left alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryOrigin {
    Created,
    Existing,
}
/// A project or a category of the sections of the plan.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryOutcome {
    /// Position in its section, counted from 1.
    pub index: usize,
    /// The identity that survives synchronisation; `None` (null) for one
    /// still to be created in a dry run (its uid is drawn when it is made).
    pub uid: Option<String>,
    /// The name as the library has it now (the plan's when it is not there).
    pub name: String,
    pub outcome: EntryOrigin,
    /// `present`, `to_create` (a dry run) or `missing` (deleted since, or
    /// not here yet: it is not created again).
    pub state: ItemState,
    pub state_label: String,
    pub created_now: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanResult {
    pub ok: bool,
    pub request_id: String,
    pub dry_run: bool,
    /// Something was written by THIS run (never true for a dry run or for a
    /// plan that was only reported).
    pub created: bool,
    /// This computer holds no receipt of the plan, but the library already
    /// shows its effects: it was applied on another computer of the same
    /// shared library. Nothing was written here.
    pub applied_elsewhere: bool,
    /// The library follows a team (shared folder or main computer): ids and
    /// the number are the ones of this copy and may change after the next
    /// synchronisation. `request_id` (for the record) and each task's `uid`
    /// are the stable identities.
    pub ids_provisional: bool,
    /// `None` (null) for a plan with `without_document`.
    pub document: Option<DocumentOutcome>,
    pub tasks: Vec<TaskOutcome>,
    /// The projects of the section `projects`, in its order.
    pub project_results: Vec<EntryOutcome>,
    /// The categories of the section `categories`, in its order.
    pub category_results: Vec<EntryOutcome>,
    /// The note of the record: `nao_solicitada`, `sera_feita`, `feita`,
    /// `interrompida_nao_repetida` (started by a run that was interrupted: it
    /// is not written again) or `nao_verificavel` (applied elsewhere).
    pub note: String,
    /// The categories of the record; same values as `note`.
    pub categories: String,
    /// `nao_solicitada`, `sera_concluida` (dry run or pending),
    /// `concluida_agora`, `ja_concluida_antes`, `nao_encontrada` (the
    /// automatic triage of the record was not found open: nothing was
    /// concluded), `interrompida_nao_repetida` or `nao_verificavel`.
    pub triage: String,
    /// One sentence for each step (note, categories, triage) that was started
    /// by a run that was interrupted: it is not performed again, and the
    /// person must check it and finish it by hand.
    pub pendencias_manuais: Vec<String>,
}

// ---------------------------------------------------------------------------
// The library
// ---------------------------------------------------------------------------

/// What the person has to check by hand: a step whose "started" mark is
/// there may or may not have had its effect, and it is never repeated.
fn manual_steps(plan: &Plan, run: Option<&PlanRun>, elsewhere: bool) -> Vec<String> {
    let Some(run) = run.filter(|_| !elsewhere) else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    let doc = plan.document.as_ref();
    if run.note_step == STEP_STARTED && doc.is_some_and(|d| !d.note.is_empty()) {
        steps.push("A nota do registro pode não ter sido gravada: confira na ficha do documento e, se faltar, cole o texto de document.note do plano.".to_owned());
    }
    if run.categories_step == STEP_STARTED && doc.is_some_and(|d| !d.categories.is_empty()) {
        steps.push("As categorias do registro podem não ter sido aplicadas: confira na ficha do documento e, se faltarem, marque as de document.categories do plano.".to_owned());
    }
    if run.triage_step == STEP_STARTED && plan.complete_triage {
        steps.push("A conclusão da triagem automática pode não ter sido feita: confira a tarefa \"Triar documento\" do registro e, se ainda estiver aberta, conclua-a.".to_owned());
    }
    steps
}

const CHANGED_PLAN: &str = "request_id: este identificador já foi usado por um plano diferente (o conteúdo do arquivo mudou desde a primeira execução). Para repetir o plano use o arquivo original; para um plano novo use um request_id novo.";
pub(crate) const PLAN_TABLE: &str = crate::storage::PLAN_IMPORT_LOG_SQL;
/// The column a receipt of before the sections lacks (added when a plan is
/// reserved; a dry run reads it as empty).
const ENTRIES_COLUMN: &str =
    "ALTER TABLE plan_import_log ADD COLUMN entries TEXT NOT NULL DEFAULT ''";
/// ... and the one a receipt of before the attachments lacks: whether every
/// file of the tasks was attached (`STEP_DONE`; then a rerun attaches none
/// again, even one deleted for good since).
const ATTACHMENTS_COLUMN: &str =
    "ALTER TABLE plan_import_log ADD COLUMN attachments_step INTEGER NOT NULL DEFAULT 0";
/// ... and what it keeps of the files (sealed [`plan_files::Manifest`]), so a
/// repetition answers without them.
const FILES_COLUMN: &str = "ALTER TABLE plan_import_log ADD COLUMN files BLOB";

/// The steps of the record that are written once: 0 not started, 1 started,
/// 2 done. A step that was started is never performed again, whatever the
/// person did since (the note or the categories may have been removed on
/// purpose).
const STEP_STARTED: i64 = 1;
const STEP_DONE: i64 = 2;
/// The triage ended without concluding anything (the automatic task was not
/// found open).
const STEP_NOT_FOUND: i64 = 3;

/// The local receipt of a plan.
#[derive(Clone)]
struct PlanRun {
    digest: String,
    doc_created: bool,
    tasks_created: usize,
    note_step: i64,
    categories_step: i64,
    triage_step: i64,
    triage_uid: String,
    /// Stable identity of the document a `document_number` plan targets.
    target: String,
    /// The sections as they were settled (JSON of [`RecordedEntries`]);
    /// empty before.
    entries: String,
    /// The files of the tasks: `STEP_DONE` once all were attached.
    attachments_step: i64,
    /// What the run that reserved the plan read of its files.
    files: Option<plan_files::Manifest>,
}
/// What the receipt keeps of the sections, in the order of the plan,
/// written (and committed) BEFORE any of them is created: the uid of each
/// project and category, found or drawn, whether the plan creates it, and
/// whether its creation is done. So a rerun or a resume always finds the
/// plan's own item, and never draws a second one. Right before each
/// creation the attempt is marked too (committed on its own), with whether
/// it went to the main computer (`remote`): there the item may exist on the
/// main computer before its row reaches this one. Alone, on the main
/// computer and in a shared folder the creation is applied here, row and
/// version in one transaction, so a row that is not here was not written
/// (in a shared folder the change is queued right after, as for every
/// screen).
#[derive(Clone, Default, Serialize, Deserialize)]
struct RecordedEntries {
    projects: Vec<RecordedEntry>,
    categories: Vec<RecordedEntry>,
}
#[derive(Clone, Serialize, Deserialize)]
struct RecordedEntry {
    uid: String,
    created: bool,
    done: bool,
    /// The creation was started (the store was called).
    #[serde(default)]
    attempted: bool,
    /// ... on a computer connected to the main one (sent there).
    #[serde(default)]
    remote: bool,
}
/// Where a project or a category of the plan stands.
#[derive(Clone)]
pub(crate) struct EntryState {
    /// `None` while the item is still to be created and its uid not drawn
    /// yet (a dry run, or a first run before the receipt holds it).
    uid: Option<String>,
    /// It is in the library and archived.
    archived: bool,
    /// Its creation was sent to the main computer by an earlier run, and its
    /// row has not reached this library: it may be there already. It is
    /// never sent again (that could write over an edit made there) nor
    /// drawn again; the run is refused until a synchronization brings it.
    unconfirmed: bool,
    /// The name in the plan (what tasks and the record name it by).
    plan_name: String,
    /// The name in the library now, when it is there.
    name: Option<String>,
    created: bool,
    state: ItemState,
}
pub(crate) struct DocRow {
    pub(crate) id: i64,
    pub(crate) trashed: bool,
    pub(crate) capture: Capture,
}
struct TaskRow {
    id: i64,
    trashed: bool,
    title: String,
    /// The document the task hangs from.
    document_id: Option<i64>,
}
/// A name or uid of a category or project resolved against the library.
pub(crate) struct Entry {
    uid: String,
    name: String,
    archived: bool,
    /// In the Lixeira: never used nor recreated by a plan (F6b).
    trashed: bool,
}
/// Where the receipt of a plan on an existing record finds it.
#[derive(Debug, PartialEq, Eq)]
enum Resolved {
    Row(i64),
    /// Not here: deleted for good, in the epoch of identities the receipt
    /// was written in (or a receipt of before F3 that names nothing).
    Gone,
    /// The identities were drawn again since, and the identity of the
    /// receipt names nothing: the record cannot be recognised.
    Renewed,
}

/// The refusal of a resumed plan whose record cannot be recognised after
/// the identities were drawn again (decision Q2, as
/// [`crate::renumber::RENEWED`] for an edit).
const RENEWED_PLAN: &str = "document_number: o plano ainda tinha o que criar, mas os códigos dos registros foram renovados depois da execução interrompida (a cópia compartilhada ou o computador principal foi promovido ou restaurado em separado), e o documento dele não pôde ser reconhecido com certeza. Ele nunca é procurado pelo identificador do pedido nem pelo número, que dois registros de aparelhos diferentes podem ter iguais. Nada foi gravado, para não colocar as tarefas no documento errado. Confira o documento e crie o que falta à mão.";

/// What is left to do for a plan, and where each item stands.
struct State {
    tasks: Vec<(Option<TaskRow>, ItemState)>,
    projects: Vec<EntryState>,
    categories: Vec<EntryState>,
    /// The sections are not done: they are not settled in the receipt yet,
    /// or one of them is still to be created.
    entries_pending: bool,
    /// What the receipt holds of the sections.
    recorded: Option<RecordedEntries>,
    doc_state: ItemState,
    doc: Option<DocRow>,
    /// The record of the receipt cannot be recognised ([`Resolved::Renewed`]).
    renewed: bool,
    /// The document the NUMBER of the file names now (`document_number`).
    number_doc: Option<(i64, bool)>,
    pending_tasks: Vec<usize>,
    doc_pending: bool,
    note_pending: bool,
    categories_pending: bool,
    triage_pending: bool,
    /// The record is there but not all its files (a computer connected to a
    /// main one sends them one by one, and a run died in the middle: the
    /// receipt of the import of the record is still in progress).
    doc_files_pending: bool,
    /// The files of the tasks are not all attached yet.
    task_files_pending: bool,
}
impl State {
    fn nothing_pending(&self) -> bool {
        !self.doc_pending
            && !self.doc_files_pending
            && !self.task_files_pending
            && !self.entries_pending
            && !self.note_pending
            && !self.categories_pending
            && !self.triage_pending
            && self.pending_tasks.is_empty()
    }
}
#[derive(Default)]
struct Written {
    document: bool,
    content: bool,
    tasks: Vec<usize>,
    projects: Vec<usize>,
    categories: Vec<usize>,
    triage_concluded: bool,
    /// The files of the record attached now (positions).
    doc_files: Vec<usize>,
    /// The files of the tasks attached now (task, file).
    task_files: Vec<(usize, usize)>,
    /// Files the main computer refused as already there (task or `None`
    /// for the record, file): it has them.
    confirmed: Vec<(Option<usize>, usize)>,
}
impl Written {
    fn any(&self) -> bool {
        self.document
            || self.content
            || !self.doc_files.is_empty()
            || !self.task_files.is_empty()
            || !self.tasks.is_empty()
            || !self.projects.is_empty()
            || !self.categories.is_empty()
            || self.triage_concluded
    }
}

/// Whether a version of a record is the one a plan creates: same title,
/// text and type.
fn is_record_of_plan(capture: &Capture, doc: &PlanDocument) -> bool {
    let kind = capture.metadata.get("manual_kind").map(String::as_str);
    capture.title == doc.title.trim()
        && capture.text == doc.text.trim_end()
        && kind == Some(doc.kind.as_str())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(text: &str) -> Option<Vec<u8>> {
    text.len().is_multiple_of(2).then_some(())?;
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()
}
impl Store {
    // ---- the receipt ---------------------------------------------------------

    fn plan_run(&self, request: &str) -> Result<Option<PlanRun>> {
        let table: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='plan_import_log')",
            [],
            |r| r.get(0),
        )?;
        if !table {
            return Ok(None);
        }
        let entries = if self.plan_log_has_entries()? {
            "entries"
        } else {
            "''"
        };
        let attachments = if self.plan_log_has("attachments_step")? {
            "attachments_step"
        } else {
            "0"
        };
        let files = if self.plan_log_has("files")? {
            "files"
        } else {
            "NULL"
        };
        let run = self
            .conn
            .query_row(
                &format!("SELECT digest,doc_created,tasks_created,note_step,categories_step,triage_step,triage_uid,target,{entries},{attachments},{files} FROM plan_import_log WHERE request_id=?1"),
                [request],
                |r| {
                    Ok(PlanRun {
                        digest: r.get(0)?,
                        doc_created: r.get::<_, i64>(1)? != 0,
                        tasks_created: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                        note_step: r.get(3)?,
                        categories_step: r.get(4)?,
                        triage_step: r.get(5)?,
                        triage_uid: r.get(6)?,
                        target: r.get(7)?,
                        entries: r.get(8)?,
                        attachments_step: r.get(9)?,
                        files: None,
                    })
                    .map(|run| (run, r.get::<_, Option<Vec<u8>>>(10)))
                },
            )
            .optional()?;
        let Some((mut run, files)) = run else {
            return Ok(None);
        };
        if let Some(blob) = files? {
            run.files = Some(plan_files::unseal(&blob)?);
        }
        Ok(Some(run))
    }
    /// Whether this computer holds a receipt of a plan with this request id.
    pub(crate) fn plan_receipt_exists(&self, request: &str) -> Result<bool> {
        Ok(self.plan_run(request)?.is_some())
    }
    fn plan_log_has_entries(&self) -> Result<bool> {
        self.plan_log_has("entries")
    }
    /// Whether the receipt table has `column` (one of ours).
    fn plan_log_has(&self, column: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('plan_import_log') WHERE name=?1)",
            [column],
            |r| r.get(0),
        )?)
    }
    /// Reserves the request id, durably, BEFORE anything is written: the row
    /// (request id, digest of the normalised plan) is committed in a
    /// transaction of its own, and the id is UNIQUE. Answers whether the row is
    /// new. A row that exists with the same digest is a previous run that was
    /// interrupted (the caller holds the lock of the import, so nobody else is
    /// running it) and is resumed; a different digest is refused.
    fn reserve_plan_run(
        &mut self,
        request: &str,
        digest: &str,
        target: &str,
        files: &plan_files::Manifest,
    ) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(PLAN_TABLE)?;
        let has_entries: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('plan_import_log') WHERE name='entries')",
            [],
            |r| r.get(0),
        )?;
        if !has_entries {
            tx.execute_batch(ENTRIES_COLUMN)?;
        }
        let has_attachments: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('plan_import_log') WHERE name='attachments_step')",
            [],
            |r| r.get(0),
        )?;
        if !has_attachments {
            tx.execute_batch(ATTACHMENTS_COLUMN)?;
        }
        let has_files: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('plan_import_log') WHERE name='files')",
            [],
            |r| r.get(0),
        )?;
        if !has_files {
            tx.execute_batch(FILES_COLUMN)?;
        }
        let stored: Option<String> = tx
            .query_row(
                "SELECT digest FROM plan_import_log WHERE request_id=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        let fresh = match stored {
            None => {
                let files = (!files.is_empty())
                    .then(|| plan_files::seal(files))
                    .transpose()?;
                tx.execute(
                    "INSERT INTO plan_import_log(request_id,digest,target,created_at,files) VALUES(?1,?2,?3,?4,?5)",
                    rusqlite::params![request, digest, target, chrono::Utc::now().to_rfc3339(), files],
                )?;
                true
            }
            Some(stored) => {
                ensure!(stored == digest, CHANGED_PLAN);
                false
            }
        };
        tx.commit()?;
        Ok(fresh)
    }
    /// Deletes the reservation of a run that wrote nothing at all, so a
    /// corrected file can use the same request id.
    fn abandon_plan_run(&self, request: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM plan_import_log WHERE request_id=?1 AND doc_created=0 AND tasks_created=0 AND note_step=0 AND categories_step=0 AND triage_step=0 AND triage_uid='' AND attachments_step=0",
            [request],
        )?;
        Ok(())
    }
    /// `column` is one of ours, never from the file.
    fn mark_plan(&self, request: &str, column: &str, value: i64) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE plan_import_log SET {column}=MAX({column},?2) WHERE request_id=?1"),
            rusqlite::params![request, value],
        )?;
        Ok(())
    }
    fn set_plan_entries(&self, request: &str, entries: &RecordedEntries) -> Result<()> {
        self.conn.execute(
            "UPDATE plan_import_log SET entries=?2 WHERE request_id=?1",
            rusqlite::params![request, serde_json::to_string(entries)?],
        )?;
        Ok(())
    }
    fn set_triage_uid(&self, request: &str, uid: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE plan_import_log SET triage_uid=?2 WHERE request_id=?1",
            rusqlite::params![request, uid],
        )?;
        Ok(())
    }

    // ---- reading the library -------------------------------------------------

    pub(crate) fn doc_row(&self, id: i64) -> Result<Option<DocRow>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id AND c.document_id=d.id WHERE d.id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(blob) = blob else {
            return Ok(None);
        };
        let capture: Capture = serde_json::from_slice(&crate::protection::unseal(&blob)?)
            .context("O conteúdo do documento está danificado ou em formato incompatível.")?;
        Ok(Some(DocRow {
            id,
            trashed: crate::trash::contains(&self.conn, Kind::Document, id)?,
            capture,
        }))
    }
    fn task_row(&self, uid: &str) -> Result<Option<TaskRow>> {
        // Two rows with the uid: neither is the plan's task (v2 §2.9).
        let Some((id, blob)) = crate::tasks::task_by_uid(&self.conn, uid)? else {
            return Ok(None);
        };
        let document_id: Option<i64> =
            self.conn
                .query_row("SELECT document_id FROM tasks WHERE id=?1", [id], |r| {
                    r.get(0)
                })?;
        let task: Task = serde_json::from_slice(&crate::protection::unseal(&blob)?)
            .context("O conteúdo da tarefa está danificado ou em formato incompatível.")?;
        let trashed = crate::trash::contains(&self.conn, Kind::Task, id)?
            || match document_id {
                Some(document) => crate::trash::contains(&self.conn, Kind::Document, document)?,
                None => false,
            };
        Ok(Some(TaskRow {
            id,
            trashed,
            title: task.title,
            document_id,
        }))
    }
    /// The document a request created, through `requests` (which travels in
    /// the snapshots, unlike the local id).
    pub(crate) fn document_of_request(&self, request: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT document_id FROM requests WHERE request_id=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?)
    }
    /// The version a request made, when the request belongs to `document`.
    fn capture_of_request(&self, request: &str, document: i64) -> Result<Option<Capture>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT c.payload FROM requests r JOIN captures c ON c.id=r.capture_id WHERE r.request_id=?1 AND r.document_id=?2",
                rusqlite::params![request, document],
                |r| r.get(0),
            )
            .optional()?;
        blob.map(|b| {
            serde_json::from_slice(&crate::protection::unseal(&b)?)
                .context("O conteúdo do documento está danificado ou em formato incompatível.")
        })
        .transpose()
    }

    /// A stable identity of a document, for a plan that targets it by number:
    /// the id of a request that created it (it travels in the snapshots) or,
    /// when it has none, its identity hash (for an official document the
    /// number itself, which does not change).
    fn identity_of_document(&self, id: i64) -> Result<String> {
        let requests = self
            .conn
            .prepare("SELECT r.request_id,c.payload FROM requests r JOIN captures c ON c.id=r.capture_id WHERE r.document_id=?1 ORDER BY r.request_id")?
            .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (request, blob) in requests {
            if !is_alias_row(&request, &blob)? {
                return Ok(format!("request:{request}"));
            }
        }
        let hash: Vec<u8> = self.conn.query_row(
            "SELECT identity_hash FROM documents WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(format!("identity:{}", hex(&hash)))
    }
    /// What the receipt of a plan on an existing record keeps of it (F3.1b1):
    /// its identity with the epoch of identities it holds in, then the
    /// stable identity above (`ident:<epoch>:<ident>|request:…`).
    fn plan_target(&self, id: i64) -> Result<String> {
        let stable = self.identity_of_document(id)?;
        let epoch = crate::idents::origin(&self.conn)?.2.unwrap_or_default();
        Ok(match crate::idents::ident_of(&self.conn, "document", id)? {
            Some(ident) => format!("ident:{epoch}:{ident}|{stable}"),
            None => stable,
        })
    }
    /// The record of a receipt. One that keeps an identity is found only by
    /// it: when no record holds it, in the same epoch the record is gone,
    /// and in another epoch (the identities were drawn again) it cannot be
    /// recognised (decision Q2, [`crate::renumber::RENEWED`]). Neither is
    /// ever looked for by its request id or its number: two records of two
    /// devices can share both. A receipt without an identity (written
    /// before F3) keeps the stable identity, as before.
    fn resolve_target(&self, target: &str) -> Result<Resolved> {
        if let Some((named, _)) = target
            .strip_prefix("ident:")
            .and_then(|rest| rest.split_once('|'))
        {
            use crate::idrefs::IdentFrame;
            let (epoch, ident) = named.split_once(':').unwrap_or_default();
            if let Some(row) = self.conn.row_of(crate::idmap::IdKind::Document, ident)? {
                return Ok(Resolved::Row(row));
            }
            return Ok(
                if crate::idents::origin(&self.conn)?.2.unwrap_or_default() == epoch {
                    Resolved::Gone
                } else {
                    Resolved::Renewed
                },
            );
        }
        Ok(match self.resolve_stable(target)? {
            Some(row) => Resolved::Row(row),
            None => Resolved::Gone,
        })
    }
    /// The record of a receipt written before F3 (`request:`/`identity:`).
    fn resolve_stable(&self, target: &str) -> Result<Option<i64>> {
        if let Some(request) = target.strip_prefix("request:") {
            return self.document_of_request(request);
        }
        let Some(hash) = target.strip_prefix("identity:").and_then(unhex) else {
            return Ok(None);
        };
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM documents WHERE identity_hash=?1",
                [hash],
                |r| r.get(0),
            )
            .optional()?)
    }
    /// The only task of a document that was just created: the automatic
    /// triage the record is born with (see `ensure_document_task`). It is the
    /// only thing that tells it from a task the person adds later with the
    /// same title and action.
    fn sole_automatic_task(&self, document_id: i64) -> Result<Option<String>> {
        let rows: Vec<(String, Vec<u8>)> = self
            .conn
            .prepare("SELECT uid,payload FROM tasks WHERE document_id=?1")?
            .query_map([document_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let [(uid, blob)] = rows.as_slice() else {
            return Ok(None);
        };
        let task: Task = serde_json::from_slice(&crate::protection::unseal(blob)?)?;
        Ok((task.action == "triar").then(|| uid.clone()))
    }
    /// Whether the library already shows an effect of the plan: its record's
    /// `requests` row, or a task with one of its uids (in use or in the
    /// Lixeira).
    fn plan_effects(&self, plan: &Plan, checked: &Checked) -> Result<bool> {
        if plan.document.is_some() && self.document_of_request(&checked.request)?.is_some() {
            return Ok(true);
        }
        for task in &checked.tasks {
            if self.task_row(&task.uid)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Whether the receipt says a project or a category of the plan was
    /// created (or its creation was asked for): the reservation is kept.
    fn entries_written(&self, request: &str) -> bool {
        let Some(record) = self
            .plan_run(request)
            .ok()
            .flatten()
            .and_then(|run| serde_json::from_str::<RecordedEntries>(&run.entries).ok())
        else {
            return false;
        };
        // Sent to the main computer counts as written: it may be there.
        let made = |e: &RecordedEntry, exists: &dyn Fn(&str) -> bool| {
            e.created && (e.done || (e.attempted && e.remote) || exists(&e.uid))
        };
        record
            .projects
            .iter()
            .any(|e| made(e, &|uid| self.project_exists(uid)))
            || record
                .categories
                .iter()
                .any(|e| made(e, &|uid| self.category_exists(uid)))
    }

    /// Where each project (or category) of a section stands. A receipt
    /// that settled the section answers by the uids it kept, whatever the
    /// names are now: one in the library is present; one that is not is
    /// missing when its creation was done or when the library keeps a
    /// version of it (`saved_before`: deleted since), and is still to be
    /// created otherwise. Without a receipt: the name with the key of the
    /// screens (accents and case ignored) among the ones not archived; one
    /// archived with that name is an error, as two with it are, and none is
    /// one to create (with no uid yet). `strict` (the section is still to
    /// be settled) also refuses a section that would pass the limit of the
    /// library.
    #[allow(clippy::too_many_arguments)]
    fn entry_states(
        wanted: &[String],
        library: &[Entry],
        recorded: Option<&[RecordedEntry]>,
        saved_before: &dyn Fn(&str) -> Result<bool>,
        elsewhere: bool,
        strict: bool,
        section: &str,
        what: (&str, &str),
        limit: usize,
    ) -> Result<Vec<EntryState>> {
        let (noun, archived_word) = what;
        let named = |uid: &str| library.iter().find(|e| e.uid == uid);
        let mut out = Vec::with_capacity(wanted.len());
        for (index, plan_name) in wanted.iter().enumerate() {
            let path = format!("{section}[{}].name", index + 1);
            if let Some(kept) = recorded.and_then(|r| r.get(index)) {
                let here = named(&kept.uid);
                let state = match here {
                    Some(e) if e.trashed => ItemState::Trashed,
                    Some(_) => ItemState::Present,
                    None if kept.done || !kept.created || saved_before(&kept.uid)? => {
                        ItemState::Missing
                    }
                    None => ItemState::ToCreate,
                };
                out.push(EntryState {
                    uid: Some(kept.uid.clone()),
                    archived: here.is_some_and(|e| e.archived),
                    unconfirmed: here.is_none()
                        && state == ItemState::ToCreate
                        && kept.attempted
                        && kept.remote,
                    plan_name: plan_name.clone(),
                    name: here.map(|e| e.name.clone()),
                    created: kept.created,
                    state,
                });
                continue;
            }
            let key = crate::labels::fold(plan_name);
            let (in_trash, same): (Vec<&Entry>, Vec<&Entry>) = library
                .iter()
                .filter(|e| crate::labels::fold(&e.name) == key)
                .partition(|e| e.trashed);
            if let ([], Some(gone)) = (same.as_slice(), in_trash.first()) {
                if strict {
                    return Err(invalid(format!(
                        "{path}: {noun} com o nome \"{}\" está na Lixeira; o plano não usa um item da Lixeira nem cria outro com o mesmo nome. Restaure o item em Ajustes ▸ Lixeira ou dê outro nome no plano. Nada foi gravado.",
                        gone.name
                    )));
                }
                out.push(EntryState {
                    uid: Some(gone.uid.clone()),
                    archived: gone.archived,
                    unconfirmed: false,
                    plan_name: plan_name.clone(),
                    name: Some(gone.name.clone()),
                    created: false,
                    state: ItemState::Trashed,
                });
                continue;
            }
            let active: Vec<&Entry> = same.iter().copied().filter(|e| !e.archived).collect();
            let found = match (active.as_slice(), same.first()) {
                ([one], _) => Some(*one),
                ([], None) => None,
                ([], Some(archived)) => {
                    if strict {
                        return Err(invalid(format!(
                            "{path}: já existe {noun} {archived_word} com o nome \"{}\" (uid {}). O plano não usa um item arquivado nem cria outro com o mesmo nome: reative-o no Ponte ou dê outro nome no plano.",
                            archived.name, archived.uid
                        )));
                    }
                    Some(*archived)
                }
                (many, _) => {
                    if strict {
                        return Err(invalid(format!(
                            "{path}: {} itens do acervo se chamam \"{}\" ({}); o plano não escolhe entre eles. Renomeie um deles no Ponte.",
                            many.len(),
                            plan_name.trim(),
                            many.iter().map(|e| e.uid.as_str()).collect::<Vec<_>>().join(", ")
                        )));
                    }
                    Some(many[0])
                }
            };
            out.push(match found {
                Some(entry) => EntryState {
                    uid: Some(entry.uid.clone()),
                    archived: entry.archived,
                    unconfirmed: false,
                    plan_name: plan_name.clone(),
                    name: Some(entry.name.clone()),
                    created: false,
                    state: ItemState::Present,
                },
                None => EntryState {
                    uid: None,
                    archived: false,
                    unconfirmed: false,
                    plan_name: plan_name.clone(),
                    name: None,
                    created: true,
                    state: if elsewhere {
                        ItemState::Missing
                    } else {
                        ItemState::ToCreate
                    },
                },
            });
        }
        if strict {
            let new = out
                .iter()
                .filter(|e| e.state == ItemState::ToCreate)
                .count();
            ensure!(
                new == 0 || library.len() + new <= limit,
                "{section}: o plano criaria {new}, e o acervo já tem {}; o máximo é {limit}. Nada foi gravado.",
                library.len()
            );
        }
        Ok(out)
    }

    pub(crate) fn library_projects(&self) -> Result<Vec<Entry>> {
        let trashed = trashed_in(&self.conn, crate::trash::Kind::Project)?;
        Ok(self
            .list_projects()?
            .into_iter()
            .map(|p| Entry {
                archived: p.status == crate::projects::ProjectStatus::Arquivado,
                trashed: trashed.contains(&p.uid),
                uid: p.uid,
                name: p.name,
            })
            .collect())
    }
    pub(crate) fn library_categories(&self) -> Result<Vec<Entry>> {
        let trashed = trashed_in(&self.conn, crate::trash::Kind::Category)?;
        Ok(self
            .list_categories()?
            .into_iter()
            .map(|c| Entry {
                trashed: trashed.contains(&c.uid),
                uid: c.uid,
                name: c.name,
                archived: c.archived,
            })
            .collect())
    }

    /// Categories (or projects) by name, accents and case ignored; a uid is
    /// always accepted (archived or not), a name only for the ones not
    /// archived.
    pub(crate) fn resolve_entry(
        value: &str,
        section: &[EntryState],
        entries: &[Entry],
        field: &str,
        what: &str,
    ) -> Result<String> {
        let wanted = value.trim();
        if wanted.is_empty() {
            return Err(invalid(format!(
                "{field}: informe o nome ou o identificador (uid) da {what}."
            )));
        }
        // A name of the plan's own section is that item, created or found
        // (by the uid the receipt kept, even if it was renamed since). One
        // that is gone, or archived since, is refused, as the record is: the
        // item is not created loose nor put in an archived one in silence.
        let key = crate::labels::fold(wanted);
        if let Some(own) = section
            .iter()
            .find(|e| crate::labels::fold(&e.plan_name) == key)
        {
            let name = own.name.as_deref().unwrap_or(&own.plan_name);
            let o = if what == "projeto" { "o" } else { "a" };
            match own.state {
                ItemState::Trashed => {
                    return Err(invalid(format!(
                        "{field}: {o} {what} \"{name}\" deste plano está na Lixeira; restaure-{o} em Ajustes ▸ Lixeira e repita o comando. Nada foi gravado."
                    )))
                }
                ItemState::Missing => {
                    return Err(invalid(format!(
                        "{field}: {o} {what} \"{}\" deste plano não existe mais neste acervo (foi apagad{o} depois da execução anterior) e não é criad{o} de novo. Nada foi gravado. Crie o que falta à mão, ou use um request_id novo para um plano novo.",
                        own.plan_name.trim()
                    )))
                }
                _ if own.archived => {
                    return Err(invalid(format!(
                        "{field}: {o} {what} \"{name}\" deste plano foi arquivad{o} depois da execução anterior. Nada foi gravado. Reative-{o} no Ponte e repita o comando, ou crie o que falta à mão."
                    )))
                }
                // Still to be created: in a dry run (or before the receipt
                // holds it) it has no uid yet; nothing is written with this.
                _ => return Ok(own.uid.clone().unwrap_or_else(|| "0".repeat(32))),
            }
        }
        let uid = wanted.to_lowercase();
        let o = if what == "projeto" { "o" } else { "a" };
        let in_trash = |e: &Entry| {
            invalid(format!(
                "{field}: {o} {what} \"{}\" está na Lixeira; restaure-{o} em Ajustes ▸ Lixeira ou escolha outr{o}. Nada foi gravado.",
                e.name
            ))
        };
        if let Some(found) = entries.iter().find(|e| e.uid == uid) {
            if found.trashed {
                return Err(in_trash(found));
            }
            return Ok(found.uid.clone());
        }
        let key = crate::labels::fold(wanted);
        let (gone, same): (Vec<&Entry>, Vec<&Entry>) = entries
            .iter()
            .filter(|e| crate::labels::fold(&e.name) == key)
            .partition(|e| e.trashed);
        if let ([], Some(gone)) = (same.as_slice(), gone.first()) {
            return Err(in_trash(gone));
        }
        let active: Vec<&Entry> = same.iter().copied().filter(|e| !e.archived).collect();
        match active.len() {
            1 => Ok(active[0].uid.clone()),
            0 if same.is_empty() => Err(invalid(format!(
                "{field}: {what} desconhecida \"{wanted}\" (a busca ignora acentos e maiúsculas); confira o nome na lista do Ponte ou informe o uid."
            ))),
            0 => Err(invalid(format!(
                "{field}: a {what} \"{wanted}\" está arquivada e não é oferecida para itens novos; para usá-la mesmo assim, informe o uid dela ({}).",
                same[0].uid
            ))),
            n => Err(invalid(format!(
                "{field}: {n} {what}s se chamam \"{wanted}\"; informe o uid da escolhida ({}).",
                active
                    .iter()
                    .map(|e| e.uid.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
    pub(crate) fn resolve_all(
        values: &[String],
        section: &[EntryState],
        entries: &[Entry],
        field: &str,
        what: &str,
    ) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for (index, value) in values.iter().enumerate() {
            let uid = Self::resolve_entry(
                value,
                section,
                entries,
                &format!("{field}[{}]", index + 1),
                what,
            )?;
            if out.contains(&uid) {
                return Err(invalid(format!(
                    "{field}[{}]: a {what} \"{}\" aparece mais de uma vez.",
                    index + 1,
                    value.trim()
                )));
            }
            out.push(uid);
        }
        Ok(out)
    }
    /// The categories and the project the pending parts of the plan name.
    /// Only what is still to be created is resolved: a finished plan never
    /// fails because the person renamed a category since.
    fn resolve_references(
        &self,
        plan: &Plan,
        tasks: &mut [Task],
        state: &State,
    ) -> Result<Vec<String>> {
        let categories = self.library_categories()?;
        let mut document_categories = Vec::new();
        if let (true, Some(doc)) = (state.categories_pending, &plan.document) {
            document_categories = Self::resolve_all(
                &doc.categories,
                &state.categories,
                &categories,
                "document.categories",
                "categoria",
            )?;
        }
        let projects = self.library_projects()?;
        for &index in &state.pending_tasks {
            let input = &plan.tasks[index];
            let path = format!("tasks[{}]", index + 1);
            tasks[index].categories = Self::resolve_all(
                &input.categories,
                &state.categories,
                &categories,
                &format!("{path}.categories"),
                "categoria",
            )?;
            if !input.project.is_empty() {
                tasks[index].project_uid = Self::resolve_entry(
                    &input.project,
                    &state.projects,
                    &projects,
                    &format!("{path}.project"),
                    "projeto",
                )?;
            }
            crate::categories::check_item_categories(&tasks[index].categories)
                .map_err(|e| invalid(format!("{path}.categories: {e}")))?;
        }
        Ok(document_categories)
    }

    // ---- where everything stands ---------------------------------------------

    /// Where the plan stands, from stable identities only. `elsewhere`: the
    /// effects are in the library but this computer holds no receipt, so what
    /// is not there was not made here (and is not made now).
    fn plan_state(
        &self,
        plan: &Plan,
        checked: &Checked,
        run: Option<&PlanRun>,
        elsewhere: bool,
    ) -> Result<State> {
        let new_document = plan.document.is_some();
        let number_doc = match &plan.document_number {
            Some(number) => self.document_by_number_any(number)?,
            None => None,
        };
        // A plan that creates its record finds it by its own request id:
        // that request made it (a duplicate creation under the same id is
        // told apart by `guard_resumed_target`).
        let mut renewed = false;
        let found = if new_document {
            self.document_of_request(&checked.request)?
        } else if let Some(run) = run.filter(|r| !r.target.is_empty()) {
            match self.resolve_target(&run.target)? {
                Resolved::Row(row) => Some(row),
                Resolved::Gone => None,
                Resolved::Renewed => {
                    renewed = true;
                    None
                }
            }
        } else {
            number_doc.map(|(id, _)| id)
        };
        let doc = found.map(|id| self.doc_row(id)).transpose()?.flatten();
        let created_before = run.is_some_and(|r| !new_document || r.doc_created);
        let doc_state = match &doc {
            Some(row) if row.trashed => ItemState::Trashed,
            Some(_) => ItemState::Present,
            None if elsewhere || created_before => ItemState::Missing,
            None => ItemState::ToCreate,
        };
        let done = run.map_or(0, |r| r.tasks_created);
        let tasks: Vec<_> = checked
            .tasks
            .iter()
            .enumerate()
            .map(|(index, task)| {
                let row = self.task_row(&task.uid)?;
                let state = match &row {
                    Some(r) if r.trashed => ItemState::Trashed,
                    Some(_) => ItemState::Present,
                    None if elsewhere || index < done => ItemState::Missing,
                    None => ItemState::ToCreate,
                };
                Ok((row, state))
            })
            .collect::<Result<_>>()?;
        let pending_tasks = if elsewhere {
            Vec::new()
        } else {
            tasks
                .iter()
                .enumerate()
                .filter(|(_, (_, state))| *state == ItemState::ToCreate)
                .map(|(index, _)| index)
                .collect()
        };
        let step = |select: fn(&PlanRun) -> i64| run.map_or(0, select);
        let doc_plan = plan.document.as_ref();
        let recorded: Option<RecordedEntries> = match run.map(|r| r.entries.as_str()) {
            Some(text) if !text.is_empty() => Some(
                serde_json::from_str(text)
                    .context("O recibo do plano está danificado (projetos e categorias).")?,
            ),
            _ => None,
        };
        let sections = !checked.projects.is_empty() || !checked.categories.is_empty();
        // Names are resolved (and their rules enforced) only while the
        // section is not settled in the receipt.
        let strict = !elsewhere && sections && recorded.is_none();
        let projects = if checked.projects.is_empty() {
            Vec::new()
        } else {
            Self::entry_states(
                &checked
                    .projects
                    .iter()
                    .map(|p| p.name.clone())
                    .collect::<Vec<_>>(),
                &self.library_projects()?,
                recorded.as_ref().map(|r| r.projects.as_slice()),
                &|uid| Ok(self.project_version(uid)? > 0),
                elsewhere,
                strict,
                "projects",
                ("um projeto", "arquivado"),
                crate::projects::MAX_PROJECTS,
            )?
        };
        let categories = if checked.categories.is_empty() {
            Vec::new()
        } else {
            Self::entry_states(
                &checked
                    .categories
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>(),
                &self.library_categories()?,
                recorded.as_ref().map(|r| r.categories.as_slice()),
                &|uid| Ok(self.category_version(uid)? > 0),
                elsewhere,
                strict,
                "categories",
                ("uma categoria", "arquivada"),
                crate::categories::MAX_CATEGORIES,
            )?
        };
        let doc_files_pending = !elsewhere
            && new_document
            && doc.is_some()
            && doc_plan.is_some_and(|d| !d.attachments.is_empty())
            && matches!(
                crate::storage::import_receipt_state(&self.conn, &checked.request)?,
                Some(crate::storage::ReceiptState::InProgress(_))
            );
        let task_files_pending =
            !elsewhere && plan.task_files() && step(|r| r.attachments_step) != STEP_DONE;
        let entries_pending = !elsewhere
            && sections
            && (recorded.is_none()
                || projects
                    .iter()
                    .chain(&categories)
                    .any(|e| e.state == ItemState::ToCreate));
        Ok(State {
            projects,
            categories,
            entries_pending,
            recorded,
            doc_pending: !elsewhere && new_document && doc_state == ItemState::ToCreate,
            note_pending: !elsewhere
                && doc_plan.is_some_and(|d| !d.note.is_empty())
                && step(|r| r.note_step) == 0,
            categories_pending: !elsewhere
                && doc_plan.is_some_and(|d| !d.categories.is_empty())
                && step(|r| r.categories_step) == 0,
            triage_pending: !elsewhere
                && new_document
                && plan.complete_triage
                && step(|r| r.triage_step) == 0,
            pending_tasks,
            tasks,
            doc_state,
            doc,
            renewed,
            number_doc,
            doc_files_pending,
            task_files_pending,
        })
    }

    /// Where each file of `list` stands on its item (`owner`, when it is
    /// in the library). `pending`: the files of the item are still to be
    /// attached, so one not there is to be created (otherwise it was
    /// attached and deleted for good since, and is not attached again).
    /// `confirmed`: the main computer said, refusing it as already there,
    /// that it has the file (its copy has not reached this one yet).
    #[allow(clippy::too_many_arguments)]
    fn file_outcomes(
        &self,
        list: &[PlanAttachment],
        field: &str,
        owner: Option<Owner>,
        pending: bool,
        written: &dyn Fn(usize) -> bool,
        confirmed: &dyn Fn(usize) -> bool,
    ) -> Result<Vec<AttachmentOutcome>> {
        list.iter()
            .enumerate()
            .map(|(index, entry)| {
                let file = entry.known(&format!("{field}[{}]", index + 1))?;
                let state = match owner {
                    Some(owner) => match plan_files::standing(&self.conn, owner, file)? {
                        Standing::Present { .. } => ItemState::Present,
                        Standing::Trashed => ItemState::Trashed,
                        _ if confirmed(index) => ItemState::Present,
                        _ if pending => ItemState::ToCreate,
                        _ => ItemState::Missing,
                    },
                    None if pending => ItemState::ToCreate,
                    None => ItemState::Missing,
                };
                Ok(AttachmentOutcome {
                    index: index + 1,
                    name: file.name.clone(),
                    description: entry.description().to_owned(),
                    size: file.size,
                    sha256: file.sha256.clone(),
                    path: file.path.clone(),
                    state,
                    state_label: state.label().to_owned(),
                    created_now: written(index),
                })
            })
            .collect()
    }

    /// The answer: the current state of everything the plan names, plus what
    /// this run did.
    fn plan_outcome(
        &self,
        plan: &Plan,
        checked: &Checked,
        dry_run: bool,
        written: &Written,
        elsewhere: bool,
    ) -> Result<PlanResult> {
        let run = self.plan_run(&checked.request)?;
        let state = self.plan_state(plan, checked, run.as_ref(), elsewhere)?;
        let new_document = plan.document.is_some();
        let entry_outcomes = |entries: &[EntryState], written: &[usize]| -> Vec<EntryOutcome> {
            entries
                .iter()
                .enumerate()
                .map(|(index, entry)| EntryOutcome {
                    index: index + 1,
                    uid: entry.uid.clone(),
                    name: entry
                        .name
                        .clone()
                        .unwrap_or_else(|| entry.plan_name.clone()),
                    outcome: if entry.created {
                        EntryOrigin::Created
                    } else {
                        EntryOrigin::Existing
                    },
                    state: entry.state,
                    state_label: entry.state.label().to_owned(),
                    created_now: written.contains(&index),
                })
                .collect()
        };
        let project_results = entry_outcomes(&state.projects, &written.projects);
        let category_results = entry_outcomes(&state.categories, &written.categories);
        let doc_files = match &plan.document {
            Some(doc) => self.file_outcomes(
                &doc.attachments,
                "document.attachments",
                state.doc.as_ref().map(|d| Owner::Document(d.id)),
                state.doc_state == ItemState::ToCreate || state.doc_files_pending,
                &|index| written.document || written.doc_files.contains(&index),
                &|index| written.confirmed.contains(&(None, index)),
            )?,
            None => Vec::new(),
        };
        let mut task_files = Vec::with_capacity(plan.tasks.len());
        for (index, input) in plan.tasks.iter().enumerate() {
            let (row, item) = &state.tasks[index];
            task_files.push(self.file_outcomes(
                &input.attachments,
                &format!("tasks[{}].attachments", index + 1),
                row.as_ref().map(|r| Owner::Task(r.id)),
                *item == ItemState::ToCreate
                    || (state.task_files_pending && *item == ItemState::Present),
                &|file| written.task_files.contains(&(index, file)),
                &|file| written.confirmed.contains(&(Some(index), file)),
            )?);
        }
        let document = (!plan.without_document).then(|| DocumentOutcome {
            state: state.doc_state,
            state_label: state.doc_state.label().to_owned(),
            existing: plan.document_number.is_some(),
            id: state.doc.as_ref().map(|d| d.id),
            number: state
                .doc
                .as_ref()
                .map(|d| d.capture.document_number.clone()),
            title: state
                .doc
                .as_ref()
                .map(|d| d.capture.title.clone())
                .or_else(|| plan.document.as_ref().map(|d| d.title.trim().to_owned())),
            created_now: written.document,
            attachments: doc_files,
        });
        let tasks = state
            .tasks
            .into_iter()
            .zip(task_files)
            .enumerate()
            .map(|(index, ((row, item), attachments))| TaskOutcome {
                index: index + 1,
                uid: checked.tasks[index].uid.clone(),
                state: item,
                state_label: item.label().to_owned(),
                id: row.as_ref().map(|r| r.id),
                title: row
                    .map(|r| r.title)
                    .unwrap_or_else(|| checked.tasks[index].title.clone()),
                created_now: written.tasks.contains(&index),
                attachments,
            })
            .collect();
        let doc_plan = plan.document.as_ref();
        let write_step = |wanted: bool, select: fn(&PlanRun) -> i64| -> &'static str {
            if !wanted {
                "nao_solicitada"
            } else if elsewhere {
                "nao_verificavel"
            } else {
                match run.as_ref().map_or(0, select) {
                    0 => "sera_feita",
                    STEP_STARTED => "interrompida_nao_repetida",
                    _ => "feita",
                }
            }
        };
        let triage = if !(new_document && plan.complete_triage) {
            "nao_solicitada"
        } else if elsewhere {
            "nao_verificavel"
        } else {
            match run.as_ref().map_or(0, |r| r.triage_step) {
                0 => "sera_concluida",
                STEP_STARTED => "interrompida_nao_repetida",
                STEP_DONE if written.triage_concluded => "concluida_agora",
                STEP_DONE => "ja_concluida_antes",
                _ => "nao_encontrada",
            }
        };
        Ok(PlanResult {
            ok: true,
            request_id: checked.request.clone(),
            dry_run,
            created: written.any(),
            applied_elsewhere: elsewhere,
            ids_provisional: self.client_config()?.is_some(),
            document,
            tasks,
            project_results,
            category_results,
            note: write_step(doc_plan.is_some_and(|d| !d.note.is_empty()), |r| {
                r.note_step
            })
            .to_owned(),
            categories: write_step(doc_plan.is_some_and(|d| !d.categories.is_empty()), |r| {
                r.categories_step
            })
            .to_owned(),
            triage: triage.to_owned(),
            pendencias_manuais: manual_steps(plan, run.as_ref(), elsewhere),
        })
    }

    /// Refuses, before writing, a plan that still has something to create
    /// but whose record is not where the receipt says.
    fn guard_pending(
        &self,
        plan: &Plan,
        request: &str,
        state: &State,
        run: Option<&PlanRun>,
    ) -> Result<()> {
        let Some(run) = run else {
            return Ok(());
        };
        for (section, what, entries) in [
            ("projects", "o projeto", &state.projects),
            ("categories", "a categoria", &state.categories),
        ] {
            if let Some((index, entry)) = entries.iter().enumerate().find(|(_, e)| e.unconfirmed) {
                bail!(
                    "{section}[{}]: {what} \"{}\" foi enviado ao computador principal por uma execução anterior, e a resposta não chegou aqui: ele pode já estar lá. Nada foi gravado, para não criá-lo duas vezes nem gravar por cima de uma edição feita lá. Sincronize (ou espere a conexão com o principal voltar), deixe o item chegar a este computador e repita o mesmo comando. Se depois da sincronização ele continuar faltando, crie o que falta à mão ou use um request_id novo.",
                    index + 1,
                    entry.plan_name.trim()
                );
            }
        }
        if state.task_files_pending {
            self.guard_task_files(plan, state)?;
        }
        if plan.without_document {
            // No record to find again: the tasks hang from none.
            return Ok(());
        }
        self.guard_resumed_target(plan, request, state, run)?;
        match state.doc_state {
            ItemState::Trashed => bail!(
                "O plano ainda tem o que criar, mas o documento dele está na Lixeira. Restaure-o (ou conclua o que falta à mão) e repita o comando; nada é criado numa Lixeira."
            ),
            ItemState::Missing => {
                // Before the number is read at all: it may name the record
                // of another device now.
                ensure!(!state.renewed, RENEWED_PLAN);
                if let (Some(number), Some((other, _))) =
                    (&plan.document_number, state.number_doc)
                {
                    let held = self
                        .doc_row(other)?
                        .map(|d| format!("{} — {}", d.capture.document_number, d.capture.title))
                        .unwrap_or_default();
                    bail!(
                        "document_number: o documento original deste plano não existe mais, mas o número {} agora pertence a outro documento ({held}). Nada foi gravado, para não colocar as tarefas no documento errado. Crie o que falta à mão.",
                        number.trim()
                    );
                }
                bail!(
                    "O plano ainda tinha o que criar, mas o documento dele não existe mais neste acervo (foi excluído definitivamente, ou recusado numa sincronização) e não é recriado. Nada foi gravado. Use um request_id novo para um plano novo."
                );
            }
            _ => {}
        }
        if let (Some(number), Some((other, _)), Some(doc)) =
            (&plan.document_number, state.number_doc, &state.doc)
        {
            if !run.target.is_empty() && other != doc.id {
                bail!(
                    "document_number: o documento deste plano agora é {} — {}, mas o número {} que o arquivo usa passou a pertencer a outro documento. Nada foi gravado, para não colocar as tarefas no documento errado. Crie o que falta à mão.",
                    doc.capture.document_number,
                    doc.capture.title,
                    number.trim()
                );
            }
        }
        Ok(())
    }

    /// A resumed run writes only on the record the plan created or targeted.
    /// What the receipt holds (`request:`/`identity:`, or the plan's own
    /// request id for a record it creates) is not proof enough: after an
    /// exchange between copies the same request id can name another record
    /// (two records that came with the same request id, one of them refused).
    /// So the record found must also be the plan's: the one it created has
    /// the plan's title, text and type; the one it targeted by number has
    /// that number, now or before on this computer. A task of the plan that
    /// was already written must hang from that same record. Otherwise nothing
    /// is written.
    fn guard_resumed_target(
        &self,
        plan: &Plan,
        request: &str,
        state: &State,
        run: &PlanRun,
    ) -> Result<()> {
        let Some(doc) = &state.doc else {
            return Ok(());
        };
        let found = format!("{} — {}", doc.capture.document_number, doc.capture.title);
        if let Some(record) = &plan.document {
            // The version the plan's own request made, not the latest one:
            // a record the person corrected since is still the plan's.
            let made = self.capture_of_request(request, doc.id)?;
            ensure!(
                made.as_ref().is_some_and(|c| is_record_of_plan(c, record)),
                "request_id: a retomada deste plano encontrou, pelo identificador do pedido, outro registro ({found}), não o que o plano criou (\"{}\"). Isso acontece quando dois registros chegam à sincronização com o mesmo identificador e um deles é recusado. Nada foi gravado, para não colocar as tarefas no registro errado. Confira os cartões de conflito e crie o que falta à mão.",
                record.title.trim()
            );
        } else if let (Some(number), false) = (&plan.document_number, run.target.is_empty()) {
            let wanted = crate::storage::identity_hash_for_number(number);
            let has_number = crate::storage::identity_hash_for_number(&doc.capture.document_number)
                == wanted
                || self
                    .previous_numbers(doc.id)
                    .iter()
                    .any(|old| crate::storage::identity_hash_for_number(old) == wanted);
            ensure!(
                has_number,
                "document_number: a retomada deste plano encontrou, pelo recibo guardado, o documento {found}, que não tem nem teve neste computador o número {} do arquivo. O documento original pode ter sido recusado numa sincronização (dois registros com o mesmo identificador de pedido). Nada foi gravado, para não colocar as tarefas no documento errado. Confira os cartões de conflito e crie o que falta à mão.",
                number.trim()
            );
        }
        for (index, (row, _)) in state.tasks.iter().enumerate() {
            if let Some(row) = row {
                ensure!(
                    row.document_id == Some(doc.id),
                    "tasks[{}]: a tarefa \"{}\" deste plano já foi gravada em outro documento, não em {found}. Nada foi gravado, para não dividir o plano entre dois documentos. Confira o documento da tarefa e crie o que falta à mão.",
                    index + 1,
                    row.title
                );
            }
        }
        Ok(())
    }

    /// A file of a task still to be attached whose name another file holds
    /// on the task now (put there by the person after an interrupted run):
    /// refused before anything is written. The plan never puts two files
    /// under one name on an item, nor renames one.
    fn guard_task_files(&self, plan: &Plan, state: &State) -> Result<()> {
        for (index, input) in plan.tasks.iter().enumerate() {
            let Some(row) = state.tasks[index].0.as_ref().filter(|r| !r.trashed) else {
                continue;
            };
            for (n, entry) in input.attachments.iter().enumerate() {
                let field = format!("tasks[{}].attachments[{}]", index + 1, n + 1);
                let file = entry.known(&field)?;
                if let Standing::NameTaken { name } =
                    plan_files::standing(&self.conn, Owner::Task(row.id), file)?
                {
                    return Err(invalid(format!(
                        "{field}.path: a tarefa \"{}\" deste plano já tem um anexo \"{name}\" com outro conteúdo (posto depois da execução anterior). Nada foi gravado: o plano não põe dois arquivos com o mesmo nome num item nem renomeia um deles. Confira os anexos da tarefa no Ponte e anexe o que falta à mão.",
                        row.title
                    )));
                }
            }
        }
        Ok(())
    }

    /// The document of a first run on an existing record, as the app finds it
    /// by number; the two ways it can be missing are told apart.
    fn existing_document_to_use(&self, plan: &Plan) -> Result<i64> {
        let number = plan.document_number.as_deref().unwrap_or_default().trim();
        match self.document_by_number_any(number)? {
            Some((id, false)) => Ok(id),
            Some((_, true)) => bail!(
                "document_number: o documento {number} está na Lixeira; restaure-o antes de criar tarefas nele."
            ),
            None => bail!(
                "document_number: nenhum documento com o número {number} neste acervo (a busca ignora maiúsculas, minúsculas e espaços). Confira o número na ficha do documento."
            ),
        }
    }

    /// The answer for a plan that this computer holds no receipt for but
    /// whose effects are in the library: it was applied on another computer
    /// of the same shared library. Nothing is written.
    fn applied_elsewhere(
        &self,
        plan: &Plan,
        checked: &Checked,
        dry_run: bool,
    ) -> Result<PlanResult> {
        if let (Some(doc), Some(id)) = (&plan.document, self.document_of_request(&checked.request)?)
        {
            if let Some(made) = self.capture_of_request(&checked.request, id)? {
                ensure!(
                    is_record_of_plan(&made, doc),
                    "request_id: este identificador já foi usado, neste acervo, para outro registro ({}). Use um request_id novo para este plano.",
                    made.document_number
                );
            }
        }
        self.plan_outcome(plan, checked, dry_run, &Written::default(), true)
    }

    // ---- running a plan --------------------------------------------------------

    /// Runs a plan: validates it, reserves its request id, and creates what
    /// has never been created.
    ///
    /// The order is: the checks that need no library; the receipt of an
    /// earlier run (a plan with nothing left is only reported, with the
    /// current state of each item); the projects and categories of the
    /// sections (found by name or to be created: an archived one with the
    /// name, or one past the limit of the library, is refused here) and the
    /// references by name (only for what is still to be created); the
    /// reservation of the request id (committed,
    /// exclusive, before any effect); then the writes. Nothing is written for
    /// an invalid plan or a dry run. A run that fails before writing anything
    /// gives the reservation back.
    ///
    /// Atomicity, by mode (see `CONTRIBUINDO.md`): on a library used alone or
    /// on the main computer the tasks are one transaction (all or none); in
    /// shared-folder mode and on a computer connected to a main computer each
    /// task is its own change (queued or sent, like the screens do), so an
    /// interruption can leave some of them, and the same command finishes
    /// the job. Each new project and category is its own change, made by the
    /// function of its screen, before the record and the tasks. The plan as
    /// a whole is never one transaction.
    pub fn import_plan(&mut self, plan: &Plan, dry_run: bool) -> Result<PlanResult> {
        // A real run in a library open only for consulting writes nothing and
        // synchronises nothing, before it reads or reserves anything.
        if !dry_run {
            self.refuse_in_consult()?;
        }
        let filled = self.with_recorded_files(plan)?;
        let plan = filled.as_ref().unwrap_or(plan);
        let checked = check_plan(plan)?;
        // The request id of a revision (`--revise-plan`) is never a plan's.
        ensure!(
            !self.revision_uses(&checked.request)?,
            crate::plan_revision::USED_BY_REVISION
        );
        self.import_checked(plan, checked, dry_run)
    }

    /// The plan with what its receipt kept of the files that are not there
    /// any more (`None`: none is missing, or there is no receipt): a plan
    /// with nothing left to do answers without them, and the digest is
    /// checked with what they were.
    fn with_recorded_files(&self, plan: &Plan) -> Result<Option<Plan>> {
        if !plan.files_gone() {
            return Ok(None);
        }
        let Ok(request) = uuid::Uuid::parse_str(plan.request_id.trim()) else {
            return Ok(None);
        };
        let request = request.hyphenated().to_string();
        let Some(recorded) = self.plan_run(&request)?.and_then(|run| run.files) else {
            return Ok(None);
        };
        let mut filled = plan.clone();
        plan_files::fill(filled.file_lists_mut(), &recorded);
        Ok(Some(filled))
    }

    /// The new tasks of a revision (`--revise-plan`): a plan on the record
    /// of the revision, under its request id, run as any other.
    pub(crate) fn import_plan_of_revision(
        &mut self,
        plan: &Plan,
        dry_run: bool,
    ) -> Result<PlanResult> {
        let filled = self.with_recorded_files(plan)?;
        let plan = filled.as_ref().unwrap_or(plan);
        let checked = check_plan(plan)?;
        self.import_checked(plan, checked, dry_run)
    }

    fn import_checked(
        &mut self,
        plan: &Plan,
        checked: Checked,
        dry_run: bool,
    ) -> Result<PlanResult> {
        let run = self.plan_run(&checked.request)?;
        if let Some(run) = &run {
            ensure!(run.digest == checked.digest, CHANGED_PLAN);
        }
        if run.is_none() && self.plan_effects(plan, &checked)? {
            return self.applied_elsewhere(plan, &checked, dry_run);
        }
        let mut target = String::new();
        if run.is_none() && plan.document_number.is_some() {
            target = self.plan_target(self.existing_document_to_use(plan)?)?;
        }
        let state = self.plan_state(plan, &checked, run.as_ref(), false)?;
        if state.nothing_pending() {
            return self.plan_outcome(plan, &checked, dry_run, &Written::default(), false);
        }
        self.guard_pending(plan, &checked.request, &state, run.as_ref())?;
        // A file still to attach must be there (a finished plan answers
        // without its files; this one has work left).
        let mut needed: Vec<(String, &PlanAttachment)> = Vec::new();
        if state.doc_pending || state.doc_files_pending {
            if let Some(doc) = &plan.document {
                needed.extend(
                    doc.attachments
                        .iter()
                        .enumerate()
                        .map(|(n, a)| (format!("document.attachments[{}]", n + 1), a)),
                );
            }
        }
        if state.task_files_pending {
            for (index, task) in plan.tasks.iter().enumerate() {
                needed.extend(
                    task.attachments
                        .iter()
                        .enumerate()
                        .map(|(n, a)| (format!("tasks[{}].attachments[{}]", index + 1, n + 1), a)),
                );
            }
        }
        for (field, entry) in needed {
            entry.loaded(&field)?;
        }
        // The references are settled before anything is reserved, so a plan
        // that names a category wrongly leaves no trace at all.
        self.resolve_references(plan, &mut checked.tasks.clone(), &state)?;
        // A resume with files still to attach, on a computer connected to a
        // main one: the run before may have sent files whose answer never
        // came back. The main computer's copy comes first, and the files go
        // there at once or not at all (never to the queue, from where one
        // could arrive twice).
        let resume_files = run.is_some()
            && (state.doc_files_pending || state.task_files_pending)
            && self
                .client_config()?
                .is_some_and(|cfg| cfg.mode == crate::intranet::IntranetMode::Client);
        if resume_files {
            use crate::plan_revision::{Subject, SyncState};
            if let SyncState::Unavailable(why) = self.sync_before(dry_run, Subject::Import, true)? {
                bail!(
                    "{why}. A execução anterior deste plano pode ter mandado arquivos ao computador principal sem que a resposta chegasse aqui; os arquivos que faltam só são anexados depois de sincronizar, para nunca irem duas vezes. Nada foi gravado agora. Sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando."
                );
            }
        }
        if dry_run {
            return self.plan_outcome(plan, &checked, true, &Written::default(), false);
        }

        let files = plan_files::manifest(plan.file_lists());
        let reserved_now =
            self.reserve_plan_run(&checked.request, &checked.digest, &target, &files)?;
        let result = self.apply_plan(plan, &checked, resume_files);
        if result.is_err()
            && reserved_now
            && !self.plan_effects(plan, &checked).unwrap_or(true)
            && !self.entries_written(&checked.request)
        {
            let _ = self.abandon_plan_run(&checked.request);
        }
        result
    }

    /// `send_only_files`: the files go to the main computer at once or are
    /// not attached (a connected resume, see [`Store::import_checked`]).
    fn apply_plan(
        &mut self,
        plan: &Plan,
        checked: &Checked,
        send_only_files: bool,
    ) -> Result<PlanResult> {
        let request = checked.request.as_str();
        // What the reservation found may differ from what was read before it.
        let run = self
            .plan_run(request)?
            .context("A reserva do plano não foi encontrada.")?;
        let state = self.plan_state(plan, checked, Some(&run), false)?;
        let mut written = Written::default();
        if state.nothing_pending() {
            return self.plan_outcome(plan, checked, false, &written, false);
        }
        self.guard_pending(plan, request, &state, Some(&run))?;
        // The sections are settled in the receipt, committed, BEFORE any of
        // them is written: the uid of each one found, and a uid drawn for
        // each one to create. The state is read again with them.
        let state = if state.entries_pending && state.recorded.is_none() {
            let settle = |entries: &[EntryState]| -> Vec<RecordedEntry> {
                entries
                    .iter()
                    .map(|e| RecordedEntry {
                        uid: e.uid.clone().unwrap_or_else(new_entry_uid),
                        created: e.created,
                        done: !e.created,
                        attempted: false,
                        remote: false,
                    })
                    .collect()
            };
            self.set_plan_entries(
                request,
                &RecordedEntries {
                    projects: settle(&state.projects),
                    categories: settle(&state.categories),
                },
            )?;
            let run = self
                .plan_run(request)?
                .context("A reserva do plano não foi encontrada.")?;
            self.plan_state(plan, checked, Some(&run), false)?
        } else {
            state
        };
        let mut tasks = checked.tasks.clone();
        let document_categories = self.resolve_references(plan, &mut tasks, &state)?;
        let new_document = plan.document.is_some();

        // The projects and categories first: the record and the tasks name
        // them. Each is created as the screens create it (and so queued or
        // sent in the team modes), with the uid the receipt holds, and is
        // marked done in the receipt right after.
        if state.entries_pending {
            let mut record = state
                .recorded
                .clone()
                .context("O recibo do plano não guardou os projetos e categorias.")?;
            // On a computer connected to the main one, the checks the store
            // runs here before it sends anything (`save_project_inner`,
            // `save_category_inner`, `remote_mutate`) run first, so a refusal
            // of this computer never leaves the item marked as sent.
            let remote = self
                .client_config()?
                .filter(|cfg| cfg.mode == crate::intranet::IntranetMode::Client);
            for (index, entry) in state.projects.iter().enumerate() {
                if entry.state == ItemState::ToCreate {
                    let mut project = checked.projects[index].clone();
                    project.uid = record.projects[index].uid.clone();
                    if let Some(cfg) = &remote {
                        cfg.validate()
                            .and_then(|()| self.ensure_host_stores_projects(cfg))
                            .and_then(|()| {
                                crate::projects::check_unique(
                                    &self.list_projects()?,
                                    &crate::trash::trashed_uids(
                                        &self.conn,
                                        crate::trash::Kind::Project,
                                    )?,
                                    &project.normalized(),
                                    true,
                                )
                            })
                            .map_err(|e| {
                                anyhow!(
                                    "projects[{}]: não foi possível criar o projeto: {e}",
                                    index + 1
                                )
                            })?;
                    }
                    record.projects[index].attempted = true;
                    record.projects[index].remote = remote.is_some();
                    self.set_plan_entries(request, &record)?;
                    self.save_project(&project).map_err(|e| {
                        anyhow!(
                            "projects[{}]: não foi possível criar o projeto: {e}",
                            index + 1
                        )
                    })?;
                    record.projects[index].done = true;
                    self.set_plan_entries(request, &record)?;
                    written.projects.push(index);
                }
            }
            for (index, entry) in state.categories.iter().enumerate() {
                if entry.state == ItemState::ToCreate {
                    let mut category = checked.categories[index].clone();
                    category.uid = record.categories[index].uid.clone();
                    if let Some(cfg) = &remote {
                        cfg.validate()
                            .and_then(|()| self.ensure_host_stores_categories(cfg))
                            .and_then(|()| {
                                crate::categories::check_unique(
                                    &self.list_categories()?,
                                    &crate::trash::trashed_uids(
                                        &self.conn,
                                        crate::trash::Kind::Category,
                                    )?,
                                    &category.normalized(),
                                    true,
                                )
                            })
                            .map_err(|e| {
                                anyhow!(
                                    "categories[{}]: não foi possível criar a categoria: {e}",
                                    index + 1
                                )
                            })?;
                    }
                    record.categories[index].attempted = true;
                    record.categories[index].remote = remote.is_some();
                    self.set_plan_entries(request, &record)?;
                    category.color = crate::category_ui::next_color(&self.list_categories()?);
                    self.save_category(&category).map_err(|e| {
                        anyhow!(
                            "categories[{}]: não foi possível criar a categoria: {e}",
                            index + 1
                        )
                    })?;
                    record.categories[index].done = true;
                    self.set_plan_entries(request, &record)?;
                    written.categories.push(index);
                }
            }
        }

        let document_id = if plan.without_document {
            None
        } else if new_document {
            let record = checked
                .record
                .as_ref()
                .expect("a plan with document has its record");
            // The record and its files: one transaction, all or nothing
            // (on a computer connected to a main one, one request each, and
            // the receipt of the import lets a rerun send only the missing).
            let id = if state.doc_pending {
                let files = plan.record_files()?;
                match self
                    .create_record_of_plan(record, &files)
                    .map_err(|e| anyhow!("document: não foi possível criar o registro: {e}"))?
                {
                    Created::New { document_id, .. } => {
                        written.document = true;
                        document_id
                    }
                    // The reservation is ours (and so is the lock of the
                    // import), so this is the record an earlier, interrupted
                    // run of this very plan made.
                    Created::Already { document_id } => document_id,
                }
            } else {
                let id = state
                    .doc
                    .as_ref()
                    .expect("a present document has its row")
                    .id;
                if state.doc_files_pending {
                    let files = plan.record_files()?;
                    let doc = plan.document.as_ref().expect("new document");
                    let missing: Vec<usize> = doc
                        .attachments
                        .iter()
                        .enumerate()
                        .filter_map(|(index, entry)| {
                            let file = entry.known("document.attachments").ok()?;
                            match plan_files::standing(&self.conn, Owner::Document(id), file) {
                                Ok(Standing::Present { .. } | Standing::Trashed) => None,
                                _ => Some(index),
                            }
                        })
                        .collect();
                    let completed = if send_only_files {
                        crate::storage::SendOnly::on(self).create_record_of_plan(record, &files)
                    } else {
                        self.create_record_of_plan(record, &files)
                    };
                    completed.map_err(|e| {
                        if would_queue(&e) {
                            anyhow!("document.attachments: {NOT_SENT_FILES}")
                        } else {
                            anyhow!("document.attachments: não foi possível completar os anexos do registro: {e}")
                        }
                    })?;
                    for index in missing {
                        let file = doc.attachments[index].known("document.attachments")?;
                        if matches!(
                            plan_files::standing(&self.conn, Owner::Document(id), file)?,
                            Standing::Present { .. }
                        ) {
                            written.doc_files.push(index);
                        } else {
                            // Not here, and the completion went through: the
                            // main computer refused it as already there.
                            written.confirmed.push((None, index));
                        }
                    }
                }
                id
            };
            // The automatic triage is identified only here, in the run that
            // created the record, right after creating it: it is then the
            // only task of the document. It is never inferred on a resume.
            if written.document && plan.complete_triage {
                if let Some(uid) = self.sole_automatic_task(id)? {
                    self.set_triage_uid(request, &uid)?;
                }
            }
            if !run.doc_created {
                self.mark_plan(request, "doc_created", 1)?;
            }
            let doc = plan.document.as_ref().expect("new document");
            if state.note_pending {
                self.mark_plan(request, "note_step", STEP_STARTED)?;
                self.save_note(id, &doc.note)?;
                self.mark_plan(request, "note_step", STEP_DONE)?;
                written.content = true;
            }
            if state.categories_pending {
                self.mark_plan(request, "categories_step", STEP_STARTED)?;
                self.set_document_categories(id, &document_categories)?;
                self.mark_plan(request, "categories_step", STEP_DONE)?;
                written.content = true;
            }
            Some(id)
        } else {
            Some(
                state
                    .doc
                    .as_ref()
                    .expect("an existing document was checked")
                    .id,
            )
        };

        if !state.pending_tasks.is_empty() {
            let to_write: Vec<(usize, Task)> = state
                .pending_tasks
                .iter()
                .map(|&index| {
                    let mut task = tasks[index].clone();
                    task.document_id = document_id;
                    (index, task)
                })
                .collect();
            if self.client_config()?.is_none() {
                // One transaction for all of them: every task or none.
                let batch: Vec<Task> = to_write.iter().map(|(_, task)| task.clone()).collect();
                self.save_repeated_tasks_counted(&batch).map_err(|e| {
                    anyhow!(
                        "Nenhuma tarefa foi gravada (a gravação é tudo ou nada neste modo): {e}"
                    )
                })?;
                written
                    .tasks
                    .extend(to_write.iter().map(|(index, _)| *index));
            } else {
                for (index, task) in &to_write {
                    self.save_task(task).map_err(|e| {
                        invalid(format!(
                            "tasks[{}]: não foi possível gravar a tarefa: {e}. As tarefas anteriores já foram gravadas; repita o mesmo comando para continuar de onde parou.",
                            index + 1
                        ))
                    })?;
                    written.tasks.push(*index);
                    self.mark_plan(request, "tasks_created", *index as i64 + 1)?;
                }
            }
            self.mark_plan(request, "tasks_created", checked.tasks.len() as i64)?;
        } else if run.tasks_created < checked.tasks.len() {
            self.mark_plan(request, "tasks_created", checked.tasks.len() as i64)?;
        }

        // The files of the tasks, one by one, each by the function of the
        // screens (its own transaction, or its own queued or sent change).
        // One already on its task (the same content, in use or in the
        // Lixeira) is not attached again: a run that died between a file
        // and the mark below is finished without a second copy.
        if state.task_files_pending {
            self.attach_task_files(plan, checked, &mut written, send_only_files)?;
            self.mark_plan(request, "attachments_step", STEP_DONE)?;
        }

        // The triage is concluded last, when the tasks exist: a record whose
        // only task is concluded would look finished to the team meanwhile.
        if state.triage_pending {
            self.mark_plan(request, "triage_step", STEP_STARTED)?;
            let (step, concluded) = self.conclude_automatic_triage(request)?;
            self.mark_plan(request, "triage_step", step)?;
            written.triage_concluded = concluded;
        }
        self.plan_outcome(plan, checked, false, &written, false)
    }

    /// Attaches to each task of the plan the files it still lacks. A task
    /// that is in the Lixeira, or no longer exists, gets none (nothing is
    /// created in the Lixeira).
    fn attach_task_files(
        &mut self,
        plan: &Plan,
        checked: &Checked,
        written: &mut Written,
        send_only: bool,
    ) -> Result<()> {
        for (index, input) in plan.tasks.iter().enumerate() {
            if input.attachments.is_empty() {
                continue;
            }
            let Some(row) = self.task_row(&checked.tasks[index].uid)? else {
                continue;
            };
            if row.trashed {
                continue;
            }
            for (n, entry) in input.attachments.iter().enumerate() {
                let field = format!("tasks[{}].attachments[{}]", index + 1, n + 1);
                let known = entry.known(&field)?;
                match plan_files::standing(&self.conn, Owner::Task(row.id), known)? {
                    Standing::Present { .. } | Standing::Trashed => continue,
                    Standing::NameTaken { name } => {
                        return Err(invalid(format!(
                            "{field}.path: a tarefa já tem um anexo \"{name}\" com outro conteúdo; este arquivo não foi anexado (os anteriores da lista, se havia, já foram). Confira os anexos da tarefa no Ponte e repita o mesmo comando."
                        )))
                    }
                    Standing::Absent => {}
                }
                let file = entry.loaded(&field)?;
                let owner = Owner::Task(row.id);
                // What an earlier call left is not this one's.
                self.may_be_stored_there = false;
                let added = if send_only {
                    crate::storage::SendOnly::on(self).add_attachment(
                        owner,
                        &file.name,
                        entry.description(),
                        &file.data,
                    )
                } else {
                    self.add_attachment(owner, &file.name, entry.description(), &file.data)
                };
                match added {
                    Ok(_) => written.task_files.push((index, n)),
                    // The main computer has this content on the task already
                    // (sent by the run before, whose answer never came back).
                    Err(error) if crate::attachments::is_same_content(&error) => {
                        written.confirmed.push((Some(index), n));
                    }
                    Err(error) if would_queue(&error) => {
                        return Err(invalid(format!("{field}: {NOT_SENT_FILES}")))
                    }
                    Err(error) if self.may_be_stored_there => {
                        return Err(invalid(format!(
                            "{field}: o computador principal pode ter gravado o arquivo \"{}\", mas a resposta dele não pôde ser conferida aqui ({error:#}). O que veio antes já foi gravado. Sincronize e repita o mesmo comando: a repetição sincroniza antes e não manda de novo o que já estiver lá.",
                            file.name
                        )))
                    }
                    Err(error) => {
                        return Err(invalid(format!(
                            "{field}: não foi possível anexar o arquivo \"{}\": {error:#}. O que veio antes já foi gravado; repita o mesmo comando para continuar de onde parou, sem anexar nada duas vezes.",
                            file.name
                        )))
                    }
                }
            }
        }
        Ok(())
    }

    /// Concludes the automatic triage of the record this plan created, and
    /// only that task: the one whose uid was kept when the record was made.
    /// If it is not found open, nothing is concluded.
    fn conclude_automatic_triage(&mut self, request: &str) -> Result<(i64, bool)> {
        let uid = self
            .plan_run(request)?
            .map(|r| r.triage_uid)
            .unwrap_or_default();
        if uid.is_empty() {
            return Ok((STEP_NOT_FOUND, false));
        }
        let Some(row) = self.task_row(&uid)?.filter(|r| !r.trashed) else {
            return Ok((STEP_NOT_FOUND, false));
        };
        let open = self
            .list_tasks()?
            .into_iter()
            .any(|t| t.id == row.id && !t.is_done());
        if !open {
            return Ok((STEP_NOT_FOUND, false));
        }
        self.complete_task(row.id)?;
        Ok((STEP_DONE, true))
    }
}

/// What a file of a connected resume that would only be queued says.
const NOT_SENT_FILES: &str = "na hora de anexar, o computador principal não respondeu (ou há alterações mais antigas esperando na fila deste computador), e o arquivo iria para a fila, de onde poderia chegar duas vezes (a execução anterior pode já tê-lo mandado). Ele não foi anexado. Sincronize (com o Ponte fechado, ou pela janela e depois feche-o) e repita o mesmo comando.";

/// A write refused because it would only be queued ([`Store::send_only`]).
fn would_queue(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::intranet::WouldQueue>()
            .is_some()
    })
}

// ---------------------------------------------------------------------------
// The command line
// ---------------------------------------------------------------------------

/// What follows `--import-plan` on the command line.
#[derive(Debug, PartialEq, Eq)]
pub struct CliOptions {
    pub file: String,
    pub dry_run: bool,
    /// Where to write the result (a NEW file): the release build has no
    /// console, so a script reads it from here.
    pub output: Option<String>,
}
pub const USAGE: &str = "--import-plan ARQUIVO.json [--dry-run] [--saida RESULTADO.json]";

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
                    Some(value) if !value.starts_with("--") => output = Some(value.clone()),
                    _ => bail!("Informe o arquivo depois de --saida. Uso: {USAGE}"),
                }
            }
            other if other.starts_with("--") => {
                bail!("Opção desconhecida: {other}. Uso: {USAGE}")
            }
            other => {
                ensure!(
                    file.is_none(),
                    "Informe um só arquivo de plano (recebi também {other}). Uso: {USAGE}"
                );
                file = Some(other.to_owned());
            }
        }
    }
    let file = file.ok_or_else(|| anyhow!("Informe o nome do arquivo do plano. Uso: {USAGE}"))?;
    Ok(CliOptions {
        file,
        dry_run,
        output,
    })
}

/// A busy library (the window is writing) in words, not as `database is locked`.
fn friendly(error: anyhow::Error) -> anyhow::Error {
    let busy = error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(failure, _))
                if matches!(
                    failure.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                )
        )
    });
    if busy {
        anyhow!("O acervo está ocupado (o Ponte provavelmente está gravando). Tente de novo em alguns segundos; repetir o mesmo comando é seguro e continua de onde parou, sem duplicar nada.")
    } else {
        error
    }
}

pub(crate) fn read_limited(file: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .with_context(|| format!("Não foi possível abrir o arquivo do plano: {file}"))?
        .take(crate::native::MAX_FRAME as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("Não foi possível ler o arquivo do plano: {file}"))?;
    ensure!(
        bytes.len() <= crate::native::MAX_FRAME,
        "O arquivo do plano passa de {} MB.",
        crate::native::MAX_FRAME / (1024 * 1024)
    );
    Ok(bytes)
}

/// Reads the plan file at `file`, as the command reads it, and the files
/// it attaches, once (relative paths from the folder of `file`).
pub fn load_plan(file: &Path) -> Result<Plan> {
    let mut plan = parse_plan(&read_limited(&file.display().to_string())?)?;
    plan.load_attachments(plan_files::folder_of(file))?;
    Ok(plan)
}

/// Exit code of a plan that WAS applied but whose result could not be
/// written to the `--saida` file (the JSON is on the standard output).
pub const EXIT_APPLIED_UNREPORTED: i32 = 3;
/// Exit code of a plan that was applied but left steps (the note, the
/// categories or the triage of the record) that the person must check and
/// finish by hand; they are listed in `pendencias_manuais`.
pub const EXIT_APPLIED_MANUAL_STEPS: i32 = 4;

/// The import was applied, but the result could not be written where
/// `--saida` said. It must never be reported as a plain failure.
#[derive(Debug)]
pub struct AppliedButUnreported {
    pub path: String,
    pub reason: String,
}
impl std::fmt::Display for AppliedButUnreported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "A importação FOI aplicada, mas o resultado não pôde ser gravado em {}: {}. O resultado completo está na saída padrão. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome. Não repita o comando por engano: repetir só informa o estado atual.",
            self.path, self.reason
        )
    }
}
impl std::error::Error for AppliedButUnreported {}

/// The plan was applied (the record and the tasks), but some steps are left
/// for the person.
#[derive(Debug)]
pub struct AppliedWithManualSteps {
    pub steps: Vec<String>,
}
impl std::fmt::Display for AppliedWithManualSteps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "O plano foi aplicado (o registro e as tarefas), mas há etapas a conferir e concluir à mão: {}",
            self.steps.join(" ")
        )
    }
}
impl std::error::Error for AppliedWithManualSteps {}

/// `--saida` names a file that must not exist yet (so it can never be the
/// library or anything else of the person). It is created exclusively
/// BEFORE the library is touched: a plan that cannot report its result is not
/// applied.
fn create_output(path: &str) -> Result<std::fs::File> {
    let target = Path::new(path);
    let folder = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure!(
        folder.is_dir(),
        "A pasta do arquivo de saída ({}) não existe.",
        folder.display()
    );
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow!(
                    "O arquivo de saída {} já existe; informe um arquivo novo (ele nunca é sobrescrito). Nada foi importado.",
                    target.display()
                )
            } else {
                anyhow!(
                    "Não foi possível criar o arquivo de saída {}: {error}. Nada foi importado.",
                    target.display()
                )
            }
        })
}

/// The lock of the import: held, with no sharing, for the whole of an
/// `--import-plan` that writes, on a file of the data folder (as the window
/// holds `janela.lock`). The system releases it when the process ends,
/// however it ends. A second import cannot take it and stops at once, so two
/// runs never interleave and a receipt left "started" is always a run that
/// ended.
pub(crate) fn lock_import(db: &Path) -> Result<std::fs::File> {
    let folder = db
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(folder).context("Não foi possível criar a pasta do acervo.")?;
    crate::single_instance::open_exclusive(&folder.join("importacao-plano.lock")).map_err(
        |error| {
            if cfg!(windows) && error.raw_os_error() == Some(32) {
                anyhow!("Já há uma importação de plano em andamento neste computador; tente de novo quando ela terminar. Nada foi gravado.")
            } else {
                anyhow!("Não foi possível reservar a importação de plano neste computador: {error}")
            }
        },
    )
}

/// A dry run must not change the library: it refuses a library that the
/// opening would have to migrate (the window does that), and one that does
/// not exist yet.
pub(crate) fn check_readable_as_is(db: &Path) -> Result<()> {
    ensure!(
        db.exists(),
        "Ainda não há acervo neste computador (abra o Ponte uma vez); sem ele, --dry-run não tem o que consultar."
    );
    let conn =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| friendly(e.into()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| friendly(e.into()))?;
    ensure!(
        version >= crate::storage::PRE_LIBRARY_SCHEMA,
        "O acervo é de uma versão mais antiga do Ponte; abra o Ponte uma vez para atualizá-lo antes de usar --dry-run (a simulação não altera nada)."
    );
    Ok(())
}

/// The command: creates the `--saida` file, reads the file, validates it,
/// takes the lock of the import (not for `--dry-run`, which writes nothing),
/// runs the plan on the library at `db` and prints the result as JSON to
/// `stdout` (and writes it to `--saida`). On failure the error is returned
/// (the caller prints it to the error output and exits 1) and, when `--saida`
/// was given, written there too as `{"ok":false,"erro":"..."}`. A plan that
/// was applied but whose result could not be written to `--saida` returns
/// [`AppliedButUnreported`] (exit code [`EXIT_APPLIED_UNREPORTED`]); a plan
/// applied with steps left for the person returns [`AppliedWithManualSteps`]
/// (exit code [`EXIT_APPLIED_MANUAL_STEPS`]); both after the JSON went to
/// `stdout`. In a dry run nothing was imported, so a result that cannot be
/// written is a plain failure that says so.
pub fn execute(options: &CliOptions, db: &Path, stdout: &mut dyn Write) -> Result<()> {
    execute_with(options, db, stdout, &|file, bytes| {
        file.write_all(bytes)?;
        file.sync_all()
    })
}

/// [`execute`] with the way the result reaches the `--saida` file as a
/// parameter (the tests make it fail).
fn execute_with(
    options: &CliOptions,
    db: &Path,
    stdout: &mut dyn Write,
    write_result: &dyn Fn(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
) -> Result<()> {
    let mut output = match &options.output {
        Some(path) => Some((path, create_output(path)?)),
        None => None,
    };
    let outcome = (|| -> Result<PlanResult> {
        let plan = load_plan(Path::new(&options.file))?;
        // Everything that needs no library is settled before it is opened
        // (with a file that is not there, the receipt says the rest).
        if plan.files_known() {
            check_plan(&plan)?;
        }
        let _lock = if options.dry_run {
            check_readable_as_is(db)?;
            None
        } else {
            Some(lock_import(db)?)
        };
        // A simulation reads the library as it is: a library of schema 21 is
        // not moved to 22 by it (the window does that).
        let mut store = if options.dry_run {
            Store::open_as_is(db)
        } else {
            Store::open(db)
        }
        .map_err(friendly)?;
        store.import_plan(&plan, options.dry_run).map_err(friendly)
    })();
    match outcome {
        Ok(result) => {
            let json = serde_json::to_string(&result)?;
            // A console that is not there (the release build) is not a
            // failure of a plan that was already written.
            let _ = writeln!(stdout, "{json}");
            if let Some((path, file)) = &mut output {
                if let Err(error) = write_result(file, json.as_bytes()) {
                    if options.dry_run {
                        bail!(
                            "Simulação (--dry-run): nada foi importado. O resultado não pôde ser gravado em {path}: {error}. Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome."
                        );
                    }
                    return Err(AppliedButUnreported {
                        path: (*path).clone(),
                        reason: error.to_string(),
                    }
                    .into());
                }
            }
            if !options.dry_run && !result.pendencias_manuais.is_empty() {
                return Err(AppliedWithManualSteps {
                    steps: result.pendencias_manuais,
                }
                .into());
            }
            Ok(())
        }
        Err(error) => {
            if let Some((_, file)) = &mut output {
                let report = serde_json::json!({"ok": false, "erro": format!("{error:#}")});
                // Best effort: the error itself is what the caller gets.
                let _ = write_result(file, report.to_string().as_bytes());
            }
            Err(error)
        }
    }
}

/// `ponteproj.exe --import-plan ...` (the arguments after the command).
pub fn run_cli(args: &[String]) -> Result<()> {
    let options = parse_cli(args)?;
    let db = crate::paths::db_path_in(&crate::paths::data_dir_path()?);
    execute(&options, &db, &mut std::io::stdout())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intranet::{HostServer, IntranetConfig, IntranetMode};
    use crate::trash::Target;
    use std::collections::BTreeSet;

    const FIXTURE: &str = include_str!("../tests/fixtures/import-plan-exemplo.json");
    const REQUEST: &str = "47f3f62f-404c-4931-ae04-bc7eb1108c07";
    const REQUEST_UPPER: &str = "47F3F62F-404C-4931-AE04-BC7EB1108C07";

    fn plan() -> Plan {
        serde_json::from_str(FIXTURE).unwrap()
    }
    /// A plan of `n` tasks, no triage, no categories.
    fn big_plan(n: usize) -> Plan {
        let mut plan = plan();
        plan.complete_triage = false;
        plan.tasks = (1..=n)
            .map(|i| PlanTask {
                title: format!("Tarefa {i}"),
                action: "examinar".into(),
                notes: String::new(),
                due_date: String::new(),
                priority: "normal".into(),
                assignee: String::new(),
                checklist: vec![],
                scheduled_start: String::new(),
                scheduled_end: String::new(),
                estimate_minutes: 0,
                categories: vec![],
                project: String::new(),
                attachments: vec![],
            })
            .collect();
        plan
    }
    fn library() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        (dir, store)
    }
    fn shared_folder(store: &mut Store) {
        let config = IntranetConfig {
            mode: IntranetMode::SharedFolder,
            member_name: "Membro de teste".into(),
            folder_files: vec!["ponte-sync-teste.ponte".into()],
            folder_writer: uuid::Uuid::new_v4().simple().to_string(),
            ..store.load_intranet_config().unwrap()
        };
        store.save_intranet_config(&config).unwrap();
    }
    fn message(plan: &Plan) -> String {
        check_plan(plan)
            .err()
            .expect("the plan must be refused")
            .to_string()
    }
    fn run_error(store: &mut Store, plan: &Plan) -> String {
        store.import_plan(plan, false).unwrap_err().to_string()
    }
    /// Whether any receipt was written (the table itself exists since the
    /// update to 23, empty).
    fn receipt_table(store: &Store) -> bool {
        let exists: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='plan_import_log')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        exists
            && store
                .conn
                .query_row("SELECT count(*) FROM plan_import_log", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
                > 0
    }
    /// Everything an invalid plan or a dry run must not touch (the last
    /// element is the number of rows of the receipt table).
    fn traces(store: &Store) -> (i64, usize, usize, usize, usize, i64) {
        (
            store.cabinet_revision().unwrap(),
            store.list_team_events(500).unwrap().len(),
            store.list_offline_outbox().unwrap().len(),
            store.list_documents("").unwrap().len(),
            store.list_tasks().unwrap().len(),
            if receipt_table(store) {
                store
                    .conn
                    .query_row("SELECT count(*) FROM plan_import_log", [], |r| r.get(0))
                    .unwrap()
            } else {
                0
            },
        )
    }
    fn ids(result: &PlanResult) -> Vec<Option<i64>> {
        result.tasks.iter().map(|t| t.id).collect()
    }
    fn edit_fixture(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut value: Value = serde_json::from_str(FIXTURE).unwrap();
        edit(&mut value);
        serde_json::to_vec(&value).unwrap()
    }
    fn fail_on(store: &Store, table: &str, when: &str) {
        store
            .conn
            .execute_batch(&format!(
                "CREATE TRIGGER falha_simulada BEFORE INSERT ON {table} WHEN {when} BEGIN SELECT RAISE(ABORT,'falha simulada'); END;"
            ))
            .unwrap();
    }
    fn stop_failing(store: &Store) {
        store
            .conn
            .execute_batch("DROP TRIGGER falha_simulada")
            .unwrap();
    }
    fn trash(store: &mut Store, kind: Kind, id: i64) {
        store.trash_item(Target { kind, id }).unwrap();
    }
    fn purge(store: &mut Store, kind: Kind, id: i64) {
        trash(store, kind, id);
        store.purge_trash_item(Target { kind, id }).unwrap();
    }

    // ---- the happy path and the rerun ---------------------------------------

    #[test]
    fn creates_the_record_its_tasks_and_a_rerun_reports_the_current_state() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        assert!(first.ok && first.created && !first.dry_run && !first.ids_provisional);
        assert_eq!(first.document.as_ref().unwrap().state, ItemState::Present);
        assert!(
            first.document.as_ref().unwrap().created_now
                && !first.document.as_ref().unwrap().existing
        );
        let number = first.document.as_ref().unwrap().number.clone().unwrap();
        assert!(number.starts_with("EMAIL-"), "{number}");
        assert_eq!(first.triage, "concluida_agora");
        assert!(first
            .tasks
            .iter()
            .all(|t| t.state == ItemState::Present && t.created_now && t.id.is_some()));
        assert_eq!(first.tasks[1].index, 2);
        let document_id = first.document.as_ref().unwrap().id.unwrap();
        // The record, its note, the plan's tasks and the automatic triage.
        let detail = store.load_document(document_id).unwrap();
        assert_eq!(detail.note, "Acompanhar o prazo.");
        let tasks = store.list_tasks().unwrap();
        assert_eq!(tasks.len(), 3);
        assert!(tasks.iter().all(|t| t.document_id == Some(document_id)));
        assert!(tasks
            .iter()
            .find(|t| t.title == "Triar documento")
            .unwrap()
            .is_done());
        assert_eq!(tasks.iter().filter(|t| t.is_done()).count(), 1);

        let again = store.import_plan(&plan(), false).unwrap();
        assert!(!again.created && !again.document.as_ref().unwrap().created_now);
        assert_eq!(
            again.document.as_ref().unwrap().id,
            first.document.as_ref().unwrap().id
        );
        assert_eq!(
            again.document.as_ref().unwrap().number,
            first.document.as_ref().unwrap().number
        );
        assert_eq!(ids(&again), ids(&first));
        assert_eq!(again.triage, "ja_concluida_antes");
        assert!(again.tasks.iter().all(|t| !t.created_now));
        assert_eq!(store.list_tasks().unwrap().len(), 3);
        assert_eq!(store.list_documents("").unwrap().len(), 1);
    }

    #[test]
    fn a_rerun_answers_from_the_receipt_even_if_references_changed_and_overwrites_nothing() {
        let (_dir, mut store) = library();
        let category = store
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        let mut input = plan();
        input.document.as_mut().unwrap().categories = vec!["ATENÇÃO".into()];
        input.tasks[0].categories = vec!["atencao".into()];
        let first = store.import_plan(&input, false).unwrap();
        assert!(first.created);
        let document_id = first.document.as_ref().unwrap().id.unwrap();
        assert_eq!(
            store.document_categories(document_id).unwrap(),
            vec![category.uid.clone()]
        );

        // The person renames the category, rewrites the note and edits a task.
        let mut renamed = category.clone();
        renamed.name = "Outro nome".into();
        store.save_category(&renamed).unwrap();
        store
            .save_note(document_id, "Minha nota, escrita depois.")
            .unwrap();
        let mut edited = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == first.tasks[0].id.unwrap())
            .unwrap();
        edited.title = "Título que a pessoa mudou".into();
        edited.notes = "Observação da pessoa".into();
        edited.categories.clear();
        store.save_task(&edited).unwrap();

        // The same file: no error about the category, and nothing is updated.
        let again = store.import_plan(&input, false).unwrap();
        assert!(!again.created);
        assert_eq!(again.tasks[0].title, "Título que a pessoa mudou");
        let tasks = store.list_tasks().unwrap();
        let task = tasks
            .iter()
            .find(|t| t.id == again.tasks[0].id.unwrap())
            .unwrap();
        assert_eq!(task.notes, "Observação da pessoa");
        assert!(task.categories.is_empty(), "the categories are not reset");
        assert_eq!(
            store.load_document(document_id).unwrap().note,
            "Minha nota, escrita depois."
        );
        assert_eq!(tasks.len(), 3);
    }

    #[test]
    fn a_rerun_reports_the_trash_and_purges_and_recreates_nothing() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        // One task in the Lixeira, the other deleted for good.
        trash(&mut store, Kind::Task, first.tasks[0].id.unwrap());
        purge(&mut store, Kind::Task, first.tasks[1].id.unwrap());
        let again = store.import_plan(&plan(), false).unwrap();
        assert!(!again.created);
        assert_eq!(again.tasks[0].state, ItemState::Trashed);
        assert_eq!(again.tasks[0].state_label, "na Lixeira");
        assert_eq!(again.tasks[0].id, first.tasks[0].id);
        assert_eq!(again.tasks[0].title, "Examinar a solicitação");
        assert_eq!(again.tasks[1].state, ItemState::Missing);
        assert_eq!(again.tasks[1].state_label, "não existe mais");
        assert_eq!(again.tasks[1].id, None);
        assert_eq!(again.document.as_ref().unwrap().state, ItemState::Present);
        // Nothing came back, and the Lixeira still has the task.
        let live: Vec<_> = store
            .list_tasks()
            .unwrap()
            .iter()
            .map(|t| t.title.clone())
            .collect();
        assert_eq!(live, vec!["Triar documento".to_owned()]);
        assert_eq!(store.trash_entries().unwrap().len(), 1);

        // The record itself in the Lixeira: every item says so.
        trash(
            &mut store,
            Kind::Document,
            first.document.as_ref().unwrap().id.unwrap(),
        );
        let again = store.import_plan(&plan(), false).unwrap();
        assert_eq!(again.document.as_ref().unwrap().state, ItemState::Trashed);
        assert_eq!(
            again.document.as_ref().unwrap().number,
            first.document.as_ref().unwrap().number
        );
        assert_eq!(again.tasks[0].state, ItemState::Trashed);
        // And for good.
        store
            .purge_trash_item(Target {
                kind: Kind::Document,
                id: first.document.as_ref().unwrap().id.unwrap(),
            })
            .unwrap();
        let again = store.import_plan(&plan(), false).unwrap();
        assert!(!again.created);
        assert_eq!(again.document.as_ref().unwrap().state, ItemState::Missing);
        assert_eq!(again.document.as_ref().unwrap().id, None);
        assert!(again.tasks.iter().all(|t| t.state == ItemState::Missing));
        assert!(store.list_documents("").unwrap().is_empty());
        assert!(store.list_tasks().unwrap().is_empty());
    }

    #[test]
    fn ids_and_the_number_are_read_again_after_the_local_ids_are_rewritten_by_sql() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        // What a synchronisation does: the same items under other local ids.
        store
            .conn
            .execute_batch(
                "PRAGMA foreign_keys=OFF;
                 UPDATE tasks SET id=id+1000, document_id=document_id+1000;
                 UPDATE requests SET document_id=document_id+1000;
                 UPDATE captures SET document_id=document_id+1000;
                 UPDATE notes SET document_id=document_id+1000;
                 UPDATE work_context SET document_id=document_id+1000;
                 UPDATE documents SET id=id+1000;
                 PRAGMA foreign_keys=ON;",
            )
            .unwrap();
        let again = store.import_plan(&plan(), false).unwrap();
        assert!(!again.created);
        assert_eq!(
            again.document.as_ref().unwrap().id,
            Some(first.document.as_ref().unwrap().id.unwrap() + 1000)
        );
        assert_eq!(
            ids(&again),
            ids(&first)
                .iter()
                .map(|id| id.map(|i| i + 1000))
                .collect::<Vec<_>>()
        );
        assert!(again.tasks.iter().all(|t| t.state == ItemState::Present));
        assert_eq!(store.list_tasks().unwrap().len(), 3);
        assert_eq!(store.list_documents("").unwrap().len(), 1);
    }

    #[test]
    fn once_the_receipt_exists_another_plan_with_the_same_request_is_refused_and_an_equal_file_is_the_same_plan(
    ) {
        let (_dir, mut store) = library();
        store.import_plan(&plan(), false).unwrap();
        let mut other = plan();
        other.tasks[1].title = "Preparar outra resposta".into();
        let said = run_error(&mut store, &other);
        assert!(
            said.contains("request_id")
                && said.contains("plano diferente")
                && said.contains("request_id novo"),
            "{said}"
        );
        assert_eq!(store.list_tasks().unwrap().len(), 3);

        // The same plan written another way: upper-case uuid, other key order,
        // no whitespace, a default spelled out.
        let reordered = format!(
            r#"{{"tasks":[{{"action":"examinar","title":"Examinar a solicitação","priority":"alta","assignee":"Equipe","due_date":"2026-12-01","checklist":[[false,"Conferir os documentos"]]}},{{"priority":"normal","action":"responder","title":"Preparar resposta"}}],"complete_triage":true,"document":{{"type":"email","title":"Solicitação de informações","text":"Verificar os dados recebidos e preparar a resposta.","note":"Acompanhar o prazo.","origin":"Secretaria","date":"2026-11-22","categories":[]}},"request_id":"{REQUEST_UPPER}"}}"#
        );
        let same = parse_plan(reordered.as_bytes()).unwrap();
        let again = store.import_plan(&same, false).unwrap();
        assert!(!again.created, "{again:?}");
    }

    // ---- nothing is left behind ---------------------------------------------

    #[test]
    fn an_invalid_plan_leaves_nothing_and_the_request_id_stays_usable() {
        for queued in [false, true] {
            let (_dir, mut store) = library();
            if queued {
                shared_folder(&mut store);
            }
            let before = traces(&store);
            let mut bad = plan();
            bad.tasks[1].categories = vec!["Não existe".into()];
            let said = run_error(&mut store, &bad);
            assert!(said.contains("tasks[2].categories[1]"), "{said}");
            let mut bad = plan();
            bad.tasks[0].due_date = "22/11/2026".into();
            assert!(run_error(&mut store, &bad).contains("tasks[1].due_date"));
            assert_eq!(traces(&store), before, "queued: {queued}");
            assert!(
                !receipt_table(&store),
                "not even a receipt, queued: {queued}"
            );

            // A failure of the very first write leaves nothing either.
            fail_on(&store, "documents", "1");
            assert!(store.import_plan(&plan(), false).is_err());
            assert_eq!(traces(&store), before, "first write, queued: {queued}");
            stop_failing(&store);

            // The corrected plan runs with the same request id.
            let done = store.import_plan(&plan(), false).unwrap();
            assert!(done.created, "queued: {queued}");
        }
    }

    #[test]
    fn a_dry_run_writes_nothing_and_reports_what_it_would_do() {
        for queued in [false, true] {
            let (_dir, mut store) = library();
            if queued {
                shared_folder(&mut store);
            }
            let before = traces(&store);
            let dry = store.import_plan(&plan(), true).unwrap();
            assert!(dry.dry_run && !dry.created && !dry.document.as_ref().unwrap().created_now);
            assert_eq!(dry.document.as_ref().unwrap().state, ItemState::ToCreate);
            assert_eq!(dry.document.as_ref().unwrap().id, None);
            assert_eq!(
                dry.document.as_ref().unwrap().title.as_deref(),
                Some("Solicitação de informações")
            );
            assert!(dry
                .tasks
                .iter()
                .all(|t| t.state == ItemState::ToCreate && t.id.is_none()));
            assert_eq!(dry.triage, "sera_concluida");
            assert_eq!(traces(&store), before, "queued: {queued}");
            assert!(
                !receipt_table(&store),
                "not even the table, queued: {queued}"
            );

            // After the real run, a dry run only reports.
            let real = store.import_plan(&plan(), false).unwrap();
            let after = traces(&store);
            let dry = store.import_plan(&plan(), true).unwrap();
            assert!(dry.dry_run && !dry.created);
            assert_eq!(ids(&dry), ids(&real));
            assert_eq!(traces(&store), after);
        }
    }

    // ---- interruptions --------------------------------------------------------

    /// Makes a write of the receipt fail (a process that died right there).
    fn fail_receipt_update(store: &Store, when: &str) {
        store.conn.execute_batch(PLAN_TABLE).unwrap();
        store
            .conn
            .execute_batch(&format!(
                "CREATE TRIGGER falha_simulada BEFORE UPDATE ON plan_import_log WHEN {when} BEGIN SELECT RAISE(ABORT,'falha simulada'); END;"
            ))
            .unwrap();
    }

    #[test]
    fn a_failure_exactly_between_the_record_and_the_next_receipt_update_cannot_mix_two_plans() {
        for queued in [false, true] {
            let (_dir, mut store) = library();
            if queued {
                shared_folder(&mut store);
            }
            // The record is created, then the receipt update that follows it dies.
            fail_receipt_update(&store, "NEW.doc_created=1");
            assert!(store.import_plan(&plan(), false).is_err());
            stop_failing(&store);
            assert_eq!(store.list_documents("").unwrap().len(), 1);
            assert_eq!(store.list_tasks().unwrap().len(), 1, "only the triage");

            // Another plan with the same request id (same title, text and
            // type, other tasks) is refused: the reservation holds the digest.
            let mut other = plan();
            other.tasks[0].title = "Outra tarefa".into();
            other.document.as_mut().unwrap().origin = "Outra origem".into();
            let said = run_error(&mut store, &other);
            assert!(said.contains("plano diferente"), "{said}");
            assert_eq!(store.list_tasks().unwrap().len(), 1);

            // The same plan finds its record by the request and finishes.
            let done = store.import_plan(&plan(), false).unwrap();
            assert!(
                done.created && !done.document.as_ref().unwrap().created_now,
                "queued: {queued}"
            );
            assert_eq!(store.list_documents("").unwrap().len(), 1);
            assert_eq!(store.list_tasks().unwrap().len(), 3);
            assert_eq!(done.triage, "concluida_agora");
        }
    }

    #[test]
    fn a_request_reserved_by_a_run_that_died_right_after_the_reservation_refuses_another_plan() {
        let (_dir, mut store) = library();
        // The record cannot be created, and the run dies before it can give
        // the reservation back (the delete fails too).
        fail_on(&store, "documents", "1");
        store.conn.execute_batch(PLAN_TABLE).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER sem_apagar BEFORE DELETE ON plan_import_log BEGIN SELECT RAISE(ABORT,'morreu'); END;",
            )
            .unwrap();
        assert!(store.import_plan(&plan(), false).is_err());
        store.conn.execute_batch("DROP TRIGGER sem_apagar").unwrap();
        stop_failing(&store);
        assert_eq!(traces(&store).5, 1, "the reservation is there");
        assert!(store.list_documents("").unwrap().is_empty());

        let mut other = plan();
        other.tasks[1].title = "Outro plano, mesmo request_id".into();
        let said = run_error(&mut store, &other);
        assert!(said.contains("plano diferente"), "{said}");
        assert!(store.list_documents("").unwrap().is_empty());

        // The original plan goes on from the reservation.
        let done = store.import_plan(&plan(), false).unwrap();
        assert!(done.created && done.document.as_ref().unwrap().created_now);
        assert_eq!(store.list_tasks().unwrap().len(), 3);
    }

    #[test]
    fn a_run_that_fails_before_any_effect_gives_the_request_back() {
        for queued in [false, true] {
            let (_dir, mut store) = library();
            if queued {
                shared_folder(&mut store);
            }
            fail_on(&store, "documents", "1");
            assert!(store.import_plan(&plan(), false).is_err());
            assert_eq!(traces(&store).5, 0, "the reservation was deleted");
            stop_failing(&store);
            // The id can be used for another (corrected) plan.
            let mut corrected = plan();
            corrected.tasks[1].title = "Resposta corrigida".into();
            assert!(store.import_plan(&corrected, false).unwrap().created);
        }
    }

    /// The mutual exclusion comes from the system, for the whole import. (The
    /// lock is a share-mode-0 open, as the window's, so it exists on Windows.)
    #[cfg(windows)]
    #[test]
    fn a_second_import_cannot_take_the_lock_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        drop(Store::open(&db).unwrap());
        let file = dir.path().join("plano.json");
        std::fs::write(&file, FIXTURE).unwrap();
        let options = |dry_run: bool| CliOptions {
            file: file.to_str().unwrap().to_owned(),
            dry_run,
            output: None,
        };
        // Another import is running: it holds the lock.
        let held = lock_import(&db).unwrap();
        let said = execute(&options(false), &db, &mut Vec::new())
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("Já há uma importação de plano em andamento neste computador")
                && said.contains("tente de novo quando ela terminar"),
            "{said}"
        );
        assert!(Store::open(&db)
            .unwrap()
            .list_documents("")
            .unwrap()
            .is_empty());
        // A dry run writes nothing, so it does not need the lock.
        let mut out = Vec::new();
        execute(&options(true), &db, &mut out).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap()["dry_run"],
            true
        );
        // When the holder ends (the system releases the lock), the import runs.
        drop(held);
        execute(&options(false), &db, &mut Vec::new()).unwrap();
        assert_eq!(
            Store::open(&db).unwrap().list_documents("").unwrap().len(),
            1
        );
        assert!(lock_import(&db).is_ok(), "released again at the end");
    }

    #[test]
    fn a_row_left_started_by_an_interrupted_run_is_resumed_and_has_no_owner_or_expiry() {
        let (_dir, mut store) = library();
        let checked = check_plan(&plan()).unwrap();
        // The run that reserved the request ended without writing more.
        assert!(store
            .reserve_plan_run(&checked.request, &checked.digest, "", &Default::default())
            .unwrap());
        let done = store.import_plan(&plan(), false).unwrap();
        assert!(done.created && done.document.as_ref().unwrap().created_now);
        assert_eq!(store.list_tasks().unwrap().len(), 3);
        // The same digest reserves again without a new row; another one never.
        assert!(!store
            .reserve_plan_run(&checked.request, &checked.digest, "", &Default::default())
            .unwrap());
        assert!(store
            .reserve_plan_run(&checked.request, "outro-resumo", "", &Default::default())
            .is_err());
        let columns: Vec<String> = store
            .conn
            .prepare("SELECT name FROM pragma_table_info('plan_import_log')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(columns
            .iter()
            .all(|c| !c.contains("lease") && !c.contains("owner")));
    }

    #[test]
    fn the_triage_is_never_inferred_on_a_resume() {
        let (_dir, mut store) = library();
        // The record is created; the run dies before its triage uid is kept.
        fail_receipt_update(&store, "NEW.triage_uid<>''");
        assert!(store.import_plan(&plan(), false).is_err());
        stop_failing(&store);
        let id = store.list_documents("").unwrap()[0].id;
        let checked = check_plan(&plan()).unwrap();
        assert_eq!(
            store
                .plan_run(&checked.request)
                .unwrap()
                .unwrap()
                .triage_uid,
            ""
        );
        // The automatic triage is purged, and the person adds ONE task of
        // their own with the action "triar": now the only such task.
        let automatic: i64 = store
            .conn
            .query_row("SELECT id FROM tasks WHERE document_id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        purge(&mut store, Kind::Task, automatic);
        let theirs = store.save_task(&Task::new(id)).unwrap();
        let done = store.import_plan(&plan(), false).unwrap();
        assert_eq!(done.triage, "nao_encontrada");
        assert!(store
            .list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.id == theirs && !t.is_done()));
    }

    #[test]
    fn a_started_step_is_reported_for_manual_completion_with_its_own_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        let file = dir.path().join("plano.json");
        std::fs::write(&file, FIXTURE).unwrap();
        let out = dir.path().join("resultado.json");
        // The note step is marked as started, and the note is never written.
        {
            let mut store = Store::open(&db).unwrap();
            fail_on(&store, "notes", "1");
            assert!(store.import_plan(&plan(), false).is_err());
            stop_failing(&store);
        }
        let options = |dry_run: bool, output: Option<&std::path::Path>| CliOptions {
            file: file.to_str().unwrap().to_owned(),
            dry_run,
            output: output.map(|p| p.to_str().unwrap().to_owned()),
        };
        let mut stdout = Vec::new();
        let error = execute(&options(false, Some(&out)), &db, &mut stdout).unwrap_err();
        let said = error.to_string();
        assert!(
            error.downcast_ref::<AppliedWithManualSteps>().is_some()
                && said.contains("foi aplicado")
                && said.contains("A nota do registro pode não ter sido gravada"),
            "{said}"
        );
        assert_ne!(EXIT_APPLIED_MANUAL_STEPS, EXIT_APPLIED_UNREPORTED);
        assert!(![0, 1].contains(&EXIT_APPLIED_MANUAL_STEPS));
        let printed: Value = serde_json::from_slice(&stdout).unwrap();
        let written: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(printed, written);
        assert_eq!(printed["ok"], true);
        assert_eq!(printed["note"], "interrompida_nao_repetida");
        assert_eq!(printed["pendencias_manuais"].as_array().unwrap().len(), 1);
        // A simulation applies nothing, so it exits 0 and only lists them.
        let mut stdout = Vec::new();
        execute(&options(true, None), &db, &mut stdout).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&stdout).unwrap()["pendencias_manuais"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // A plan applied without leftovers exits 0 (see the other command tests).
    }

    #[test]
    fn a_dry_run_whose_result_cannot_be_written_says_nothing_was_imported() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        drop(Store::open(&db).unwrap());
        let file = dir.path().join("plano.json");
        std::fs::write(&file, FIXTURE).unwrap();
        let options = CliOptions {
            file: file.to_str().unwrap().to_owned(),
            dry_run: true,
            output: Some(
                dir.path()
                    .join("simulacao.json")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
        };
        let error = execute_with(&options, &db, &mut Vec::new(), &|_, _| {
            Err(std::io::Error::other("disco cheio"))
        })
        .unwrap_err();
        let said = error.to_string();
        assert!(
            error.downcast_ref::<AppliedButUnreported>().is_none()
                && error.downcast_ref::<AppliedWithManualSteps>().is_none()
                && said.contains("nada foi importado")
                && said.contains("disco cheio")
                && said.contains("arquivo incompleto")
                && !said.contains("FOI aplicada"),
            "{said}"
        );
        assert!(Store::open(&db)
            .unwrap()
            .list_documents("")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_note_whose_step_was_started_is_never_written_again() {
        for queued in [false, true] {
            let (_dir, mut store) = library();
            if queued {
                shared_folder(&mut store);
            }
            let mut input = plan();
            input.document.as_mut().unwrap().note = "Nota do plano".into();
            fail_on(&store, "notes", "1");
            assert!(store.import_plan(&input, false).is_err());
            stop_failing(&store);
            assert_eq!(store.list_documents("").unwrap().len(), 1);
            assert_eq!(store.list_tasks().unwrap().len(), 1);
            let done = store.import_plan(&input, false).unwrap();
            assert!(
                done.created && !done.document.as_ref().unwrap().created_now,
                "queued: {queued}"
            );
            assert_eq!(done.note, "interrompida_nao_repetida");
            assert_eq!(
                done.pendencias_manuais.len(),
                1,
                "{:?}",
                done.pendencias_manuais
            );
            assert_eq!(
                store
                    .load_document(done.document.as_ref().unwrap().id.unwrap())
                    .unwrap()
                    .note,
                "",
                "not written again"
            );
            assert_eq!(store.list_tasks().unwrap().len(), 3);
            assert_eq!(done.triage, "concluida_agora");
            // And a later run still says so.
            let again = store.import_plan(&input, false).unwrap();
            assert!(!again.created);
            assert_eq!(again.note, "interrompida_nao_repetida");
        }
    }

    #[test]
    fn a_note_the_person_removed_between_an_interrupted_run_and_the_rerun_stays_removed() {
        let (_dir, mut store) = library();
        let mut input = plan();
        input.document.as_mut().unwrap().note = "Nota do plano".into();
        // The note is written and marked done; the run dies before the next step.
        store
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        input.document.as_mut().unwrap().categories = vec!["Atenção".into()];
        fail_receipt_update(&store, "NEW.categories_step=1");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let id = store.list_documents("").unwrap()[0].id;
        assert_eq!(store.load_document(id).unwrap().note, "Nota do plano");
        // The person removes it on purpose.
        store.save_note(id, "").unwrap();
        let done = store.import_plan(&input, false).unwrap();
        assert_eq!(done.note, "feita");
        assert_eq!(
            store.load_document(id).unwrap().note,
            "",
            "not written again"
        );
        assert_eq!(done.categories, "feita");
        assert_eq!(store.document_categories(id).unwrap().len(), 1);
    }

    #[test]
    fn categories_the_person_removed_after_a_started_step_are_not_applied_again() {
        let (_dir, mut store) = library();
        let mut input = plan();
        store
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        input.document.as_mut().unwrap().categories = vec!["Atenção".into()];
        // The categories are written; marking the step done dies.
        fail_receipt_update(&store, "NEW.categories_step=2");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let id = store.list_documents("").unwrap()[0].id;
        assert_eq!(store.document_categories(id).unwrap().len(), 1);
        store.set_document_categories(id, &[]).unwrap();
        let done = store.import_plan(&input, false).unwrap();
        assert_eq!(done.categories, "interrompida_nao_repetida");
        assert!(store.document_categories(id).unwrap().is_empty());
        assert_eq!(store.list_tasks().unwrap().len(), 3);
    }

    #[test]
    fn only_the_automatic_triage_of_the_record_is_concluded() {
        let (_dir, mut store) = library();
        // The run dies before the triage step.
        fail_receipt_update(&store, "NEW.triage_step=1");
        assert!(store.import_plan(&plan(), false).is_err());
        stop_failing(&store);
        let id = store.list_documents("").unwrap()[0].id;
        // The automatic triage is purged, and the person adds another task
        // "Triar documento" with the action "triar" (what the form proposes).
        let checked = check_plan(&plan()).unwrap();
        let uid = store
            .plan_run(&checked.request)
            .unwrap()
            .unwrap()
            .triage_uid;
        assert!(!uid.is_empty());
        let automatic = store.task_row(&uid).unwrap().unwrap().id;
        purge(&mut store, Kind::Task, automatic);
        let theirs = store.save_task(&Task::new(id)).unwrap();
        let done = store.import_plan(&plan(), false).unwrap();
        assert_eq!(done.triage, "nao_encontrada");
        let open: Vec<_> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .filter(|t| !t.is_done())
            .map(|t| t.id)
            .collect();
        assert!(open.contains(&theirs), "the person's task is still open");
        assert_eq!(open.len(), 3, "theirs and the two of the plan");
        let again = store.import_plan(&plan(), false).unwrap();
        assert_eq!(again.triage, "nao_encontrada");
        assert!(!again.created);
    }

    #[test]
    fn a_task_written_before_its_progress_mark_is_not_recreated_while_it_is_in_the_trash() {
        let input = big_plan(4);
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        // Task 2 is written; the progress mark that follows it dies.
        fail_receipt_update(&store, "NEW.tasks_created=2");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let second = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa 2")
            .unwrap();
        trash(&mut store, Kind::Task, second.id);
        let done = store.import_plan(&input, false).unwrap();
        assert_eq!(done.tasks[1].state, ItemState::Trashed);
        let fresh: Vec<_> = done
            .tasks
            .iter()
            .filter(|t| t.created_now)
            .map(|t| t.index)
            .collect();
        assert_eq!(fresh, vec![3, 4]);
        assert_eq!(store.trash_entries().unwrap().len(), 1);
    }

    /// The accepted limit: only the PERMANENT purge of a task that was written
    /// before its progress mark is forgotten, and then the rerun creates it again.
    #[test]
    fn known_limit_a_task_purged_for_good_before_its_progress_mark_is_created_again() {
        let input = big_plan(4);
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        fail_receipt_update(&store, "NEW.tasks_created=2");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let second = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa 2")
            .unwrap();
        purge(&mut store, Kind::Task, second.id);
        let done = store.import_plan(&input, false).unwrap();
        assert_eq!(done.tasks[1].state, ItemState::Present);
        assert!(done.tasks[1].created_now, "created again: the known limit");
    }

    #[test]
    fn a_task_write_that_fails_before_the_next_task_is_finished_by_the_same_command_without_duplicates(
    ) {
        let input = big_plan(5);
        // One transaction: none of the tasks is there after a failure.
        let (_dir, mut store) = library();
        fail_on(
            &store,
            "tasks",
            "NEW.uid IS NOT NULL AND (SELECT count(*) FROM tasks)>=4",
        );
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        assert_eq!(store.list_tasks().unwrap().len(), 1, "only the triage");
        let done = store.import_plan(&input, false).unwrap();
        assert!(done.created && done.tasks.iter().all(|t| t.created_now));
        assert_eq!(store.list_tasks().unwrap().len(), 6);

        // One change per task (shared folder): the first three stay, the
        // rerun creates the other two.
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        fail_on(&store, "tasks", "(SELECT count(*) FROM tasks)>=4");
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("tasks[4]") && said.contains("repita o mesmo comando"),
            "{said}"
        );
        stop_failing(&store);
        assert_eq!(store.list_tasks().unwrap().len(), 4);
        let done = store.import_plan(&input, false).unwrap();
        let fresh: Vec<_> = done
            .tasks
            .iter()
            .filter(|t| t.created_now)
            .map(|t| t.index)
            .collect();
        assert_eq!(fresh, vec![4, 5]);
        assert!(done.tasks.iter().all(|t| t.state == ItemState::Present));
        assert_eq!(store.list_tasks().unwrap().len(), 6);
        // And a third run only reports.
        assert!(!store.import_plan(&input, false).unwrap().created);
    }

    #[test]
    fn a_task_purged_after_its_progress_was_marked_is_not_recreated_by_the_rerun() {
        let input = big_plan(5);
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        fail_on(&store, "tasks", "(SELECT count(*) FROM tasks)>=4");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let rows: Vec<_> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .filter(|t| t.title == "Tarefa 2")
            .collect();
        purge(&mut store, Kind::Task, rows[0].id);
        let done = store.import_plan(&input, false).unwrap();
        assert_eq!(done.tasks[1].state, ItemState::Missing);
        assert_eq!(done.tasks.iter().filter(|t| t.created_now).count(), 2);
        assert_eq!(
            store.list_tasks().unwrap().len(),
            5,
            "triage + 4 live plan tasks"
        );
    }

    #[test]
    fn an_unfinished_plan_whose_record_is_gone_says_so_instead_of_recreating_it() {
        let input = big_plan(3);
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        fail_on(&store, "tasks", "(SELECT count(*) FROM tasks)>=3");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let id = store.list_documents("").unwrap()[0].id;
        trash(&mut store, Kind::Document, id);
        let said = run_error(&mut store, &input);
        assert!(said.contains("Lixeira"), "{said}");
        store
            .purge_trash_item(Target {
                kind: Kind::Document,
                id,
            })
            .unwrap();
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("não existe mais") && said.contains("request_id novo"),
            "{said}"
        );
        assert!(store.list_documents("").unwrap().is_empty());
    }

    // ---- the modes ------------------------------------------------------------

    #[test]
    fn shared_folder_mode_queues_what_the_screens_queue() {
        let (_dir, mut by_plan) = library();
        shared_folder(&mut by_plan);
        let mut input = plan();
        by_plan
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        input.document.as_mut().unwrap().categories = vec!["atencao".into()];
        let result = by_plan.import_plan(&input, false).unwrap();
        assert!(result.ids_provisional);

        // The same thing, done the way the screens do it.
        let (_dir, mut by_hand) = library();
        shared_folder(&mut by_hand);
        let category = by_hand
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        let checked = check_plan(&input).unwrap();
        let created = by_hand
            .create_record_with_attachments(checked.record.as_ref().unwrap(), &[])
            .unwrap();
        let Created::New { document_id, .. } = created else {
            panic!("a new record")
        };
        by_hand
            .save_note(document_id, "Acompanhar o prazo.")
            .unwrap();
        by_hand
            .set_document_categories(document_id, &[category.uid])
            .unwrap();
        for task in &checked.tasks {
            let mut task = task.clone();
            task.document_id = Some(document_id);
            by_hand.save_task(&task).unwrap();
        }
        let triage = Store::triage_task_in(&by_hand.conn, document_id)
            .unwrap()
            .unwrap();
        by_hand.complete_task(triage).unwrap();

        let labels = |store: &Store| {
            store
                .list_offline_outbox()
                .unwrap()
                .into_iter()
                .map(|entry| entry.label)
                .collect::<Vec<_>>()
        };
        let queued = labels(&by_plan);
        assert_eq!(queued, labels(&by_hand));
        assert!(queued.iter().any(|l| l.starts_with("E-mail")));
        assert!(queued.len() >= 1 + 1 + 1 + 2, "{queued:?}");
        assert_eq!(
            by_plan.list_team_events(500).unwrap().len(),
            by_hand.list_team_events(500).unwrap().len()
        );
        // Each queued task carries the identity the plan derived.
        let uids: BTreeSet<String> = by_plan
            .list_offline_outbox()
            .unwrap()
            .into_iter()
            .filter_map(|entry| match entry.mutation {
                crate::intranet::IntranetMutation::SaveTask { task, .. } => Some(task.uid),
                _ => None,
            })
            .collect();
        for task in &check_plan(&input).unwrap().tasks {
            assert!(uids.contains(&task.uid));
        }
    }

    fn team() -> (tempfile::TempDir, Store, HostServer, Store) {
        let dir = tempfile::tempdir().unwrap();
        let host_path = dir.path().join("host.sqlite3");
        let token = crate::intranet::generate_token();
        let mut host = Store::open(&host_path).unwrap();
        let mut host_config = IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: "http://127.0.0.1:7878".into(),
            cabinet_token: token.clone(),
            auto_start_host: true,
            ..IntranetConfig::default()
        };
        host.save_intranet_config(&host_config).unwrap();
        let server = HostServer::start(host_path, "127.0.0.1:0").unwrap();
        host_config.bind_addr = server.local_addr().to_string();
        host.save_intranet_config(&host_config).unwrap();
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "CLIENTE".into(),
                bind_addr: "127.0.0.1:0".into(),
                host_url: format!("http://{}", server.local_addr()),
                cabinet_token: token,
                ..IntranetConfig::default()
            })
            .unwrap();
        (dir, host, server, client)
    }

    #[test]
    fn a_connected_computer_sends_the_record_and_each_task_to_the_main_one_and_a_rerun_only_reports(
    ) {
        let (_dir, host, _server, mut client) = team();
        let first = client.import_plan(&plan(), false).unwrap();
        assert!(first.created && first.ids_provisional);
        assert!(first.tasks.iter().all(|t| t.state == ItemState::Present));
        assert_eq!(first.triage, "concluida_agora");
        // The main computer has everything.
        assert_eq!(host.list_documents("").unwrap().len(), 1);
        assert_eq!(host.list_tasks().unwrap().len(), 3);
        // A rerun on the client only reports, and finds the same items.
        let before = host.list_tasks().unwrap().len();
        let again = client.import_plan(&plan(), false).unwrap();
        assert!(!again.created);
        assert_eq!(ids(&again), ids(&first));
        assert_eq!(host.list_tasks().unwrap().len(), before);
    }

    /// A plan with one project and one category of its own; the first task
    /// is in the project and has the category.
    fn plan_with_sections() -> Plan {
        let mut input = plan();
        input.projects = vec![PlanProject {
            name: "Projeto do plano".into(),
            objective: String::new(),
            assignee: String::new(),
            status: String::new(),
            start_date: String::new(),
            target_date: String::new(),
        }];
        input.categories = vec![PlanCategory {
            name: "Categoria do plano".into(),
        }];
        input.tasks[0].project = "Projeto do plano".into();
        input.tasks[0].categories = vec!["Categoria do plano".into()];
        input
    }

    /// What a client holds when it dies after the main computer accepted the
    /// creation of an item and before it applied the answer and marked the
    /// receipt: the send is marked attempted, not done, and neither the row
    /// nor its version is here.
    fn died_after_the_send(client: &Store, request: &str, section: &str, uid: &str) {
        let run = client.plan_run(request).unwrap().unwrap();
        let mut record: RecordedEntries = serde_json::from_str(&run.entries).unwrap();
        let (table, kind) = if section == "projects" {
            (&mut record.projects, "project")
        } else {
            (&mut record.categories, "category")
        };
        let entry = table.iter_mut().find(|e| e.uid == uid).unwrap();
        entry.done = false;
        entry.attempted = true;
        entry.remote = true;
        client.set_plan_entries(request, &record).unwrap();
        let rows = if kind == "project" {
            "projects"
        } else {
            "categories"
        };
        client
            .conn
            .execute(&format!("DELETE FROM {rows} WHERE uid=?1"), [uid])
            .unwrap();
        client
            .conn
            .execute(
                "DELETE FROM item_versions WHERE kind=?1 AND item_id=?2",
                rusqlite::params![kind, crate::work_templates::version_key(uid)],
            )
            .unwrap();
    }

    /// Defect A of the re-check, for a project and for a category: a resume
    /// on the connected computer never sends again an item whose send was
    /// attempted and whose row has not arrived; it refuses, naming the item
    /// (the simulation too), and the edit made on the main computer stays.
    /// After a synchronization the rerun finishes, with no duplicate.
    #[test]
    fn a_resume_never_sends_again_what_the_main_computer_may_have_accepted() {
        for section in ["projects", "categories"] {
            let (_dir, mut host, _server, mut client) = team();
            let input = plan_with_sections();
            let first = client.import_plan(&input, false).unwrap();
            let results = if section == "projects" {
                &first.project_results
            } else {
                &first.category_results
            };
            let uid = results[0].uid.clone().unwrap();
            died_after_the_send(&client, &first.request_id, section, &uid);
            // The person edits the item on the main computer meanwhile.
            if section == "projects" {
                let mut project = host.get_project(&uid).unwrap().unwrap();
                project.name = "Renomeado no principal".into();
                project.status = crate::projects::ProjectStatus::Pausado;
                project.objective = "Escrito no principal.".into();
                host.save_project(&project).unwrap();
            } else {
                let mut category = host
                    .list_categories()
                    .unwrap()
                    .into_iter()
                    .find(|c| c.uid == uid)
                    .unwrap();
                category.name = "Renomeada no principal".into();
                category.color = 9;
                host.save_category(&category).unwrap();
            }
            let edited = |host: &Store| {
                if section == "projects" {
                    let p = host.get_project(&uid).unwrap().unwrap();
                    p.name == "Renomeado no principal"
                        && p.status == crate::projects::ProjectStatus::Pausado
                        && p.objective == "Escrito no principal."
                } else {
                    host.list_categories()
                        .unwrap()
                        .iter()
                        .any(|c| c.uid == uid && c.name == "Renomeada no principal" && c.color == 9)
                }
            };

            let dry = client.import_plan(&input, true).unwrap_err().to_string();
            let real = client.import_plan(&input, false).unwrap_err().to_string();
            assert_eq!(dry, real, "{section}");
            assert!(real.contains(&format!("{section}[1]")), "{real}");
            assert!(real.contains("computador principal"), "{real}");
            assert!(real.contains("Sincronize"), "{real}");
            assert!(
                edited(&host),
                "{section}: the edit on the main computer stays"
            );

            client.sync_from_host(false).unwrap();
            let again = client.import_plan(&input, false).unwrap();
            assert!(!again.created, "{section}");
            assert!(edited(&host), "{section}");
            assert_eq!(host.list_projects().unwrap().len(), 1, "{section}");
            assert_eq!(host.list_categories().unwrap().len(), 1, "{section}");
        }
    }

    /// Defect B of the re-check: the main computer accepts the project, but
    /// the client cannot apply the answer, so the creation fails here. The
    /// reservation and its uids are kept; the rerun before a synchronization
    /// refuses (the simulation too) instead of creating "Nome (2)", and after
    /// one it finishes the plan with the one project.
    #[test]
    fn an_answer_that_cannot_be_applied_keeps_the_reservation_and_creates_no_second_project() {
        let (_dir, host, _server, mut client) = team();
        let input = plan_with_sections();
        client
            .conn
            .execute_batch(
                "CREATE TRIGGER falha_simulada BEFORE INSERT ON projects BEGIN SELECT RAISE(ABORT,'falha simulada'); END;",
            )
            .unwrap();
        assert!(client.import_plan(&input, false).is_err());
        client
            .conn
            .execute_batch("DROP TRIGGER falha_simulada")
            .unwrap();
        assert_eq!(
            host.list_projects().unwrap().len(),
            1,
            "the main one has it"
        );
        let checked = check_plan(&input).unwrap();
        assert!(
            client.plan_run(&checked.request).unwrap().is_some(),
            "the reservation is kept"
        );

        let dry = client.import_plan(&input, true).unwrap_err().to_string();
        let real = client.import_plan(&input, false).unwrap_err().to_string();
        assert_eq!(dry, real);
        assert!(real.contains("projects[1]"), "{real}");
        assert_eq!(host.list_projects().unwrap().len(), 1);

        client.sync_from_host(false).unwrap();
        let done = client.import_plan(&input, false).unwrap();
        assert!(done.created);
        let projects = host.list_projects().unwrap();
        assert_eq!(projects.len(), 1, "{projects:?}");
        assert_eq!(projects[0].name, "Projeto do plano");
        assert_eq!(
            done.project_results[0].uid.as_deref(),
            Some(projects[0].uid.as_str())
        );
        let in_project = host
            .list_tasks()
            .unwrap()
            .into_iter()
            .filter(|t| t.project_uid == projects[0].uid)
            .count();
        assert_eq!(in_project, 1);
    }

    /// Re-check 2: a creation that the connected computer refuses by its own
    /// checks, before anything is sent, is not marked as sent: the rerun
    /// does not ask for a synchronization, it creates the item, once.
    #[test]
    fn a_creation_refused_here_before_the_send_is_not_taken_for_a_send() {
        let (_dir, host, _server, mut client) = team();
        let good = client.load_intranet_config().unwrap();
        let mut broken = good.clone();
        broken.member_name = String::new();
        // Written as stored, past the check of the form, so the refusal comes
        // from the checks the connected computer runs before a send.
        let payload = crate::protection::seal(&serde_json::to_vec(&broken).unwrap()).unwrap();
        client
            .conn
            .execute(
                "UPDATE intranet_config SET payload=?1 WHERE id=1",
                [payload],
            )
            .unwrap();
        let input = plan_with_sections();
        let said = client.import_plan(&input, false).unwrap_err().to_string();
        assert!(said.contains("projects[1]"), "{said}");
        assert!(host.list_projects().unwrap().is_empty(), "nothing was sent");
        client.save_intranet_config(&good).unwrap();

        let dry = client.import_plan(&input, true);
        assert!(dry.is_ok(), "{:#}", dry.unwrap_err());
        let done = client.import_plan(&input, false);
        let done = match done {
            Ok(done) => done,
            Err(error) => panic!("{error:#}"),
        };
        assert!(done.project_results[0].created_now);
        assert_eq!(host.list_projects().unwrap().len(), 1);
        assert_eq!(host.list_categories().unwrap().len(), 1);
    }

    /// In a shared folder (and on the main computer) the creation is applied
    /// here in one transaction with its journal: a run that died after the
    /// mark and before the write left nothing, and the resume creates the
    /// item with the uid the receipt holds.
    #[test]
    fn in_a_shared_folder_an_attempt_that_wrote_nothing_is_made_on_the_resume() {
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        let input = plan_with_sections();
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER falha_simulada BEFORE INSERT ON projects BEGIN SELECT RAISE(ABORT,'falha simulada'); END;",
            )
            .unwrap();
        assert!(store.import_plan(&input, false).is_err());
        store
            .conn
            .execute_batch("DROP TRIGGER falha_simulada")
            .unwrap();
        assert!(store.list_projects().unwrap().is_empty());
        let result = store.import_plan(&input, false).unwrap();
        assert_eq!(store.list_projects().unwrap().len(), 1);
        assert!(result.project_results[0].created_now);
    }

    #[test]
    fn a_connected_computer_sends_new_projects_and_categories_to_the_main_one() {
        let (_dir, host, _server, mut client) = team();
        let mut input = plan();
        input.projects = vec![PlanProject {
            name: "Projeto do plano".into(),
            objective: String::new(),
            assignee: String::new(),
            status: String::new(),
            start_date: String::new(),
            target_date: String::new(),
        }];
        input.categories = vec![PlanCategory {
            name: "Categoria do plano".into(),
        }];
        input.document.as_mut().unwrap().categories = vec!["categoria do plano".into()];
        input.tasks[0].project = "PROJETO DO PLANO".into();
        let first = client.import_plan(&input, false).unwrap();
        assert_eq!(first.project_results[0].outcome, EntryOrigin::Created);
        assert_eq!(first.category_results[0].outcome, EntryOrigin::Created);
        let project = first.project_results[0].uid.clone().unwrap();
        let category = first.category_results[0].uid.clone().unwrap();
        // The main computer has them, and the task is in the project.
        assert!(host
            .list_projects()
            .unwrap()
            .iter()
            .any(|p| p.uid == project));
        assert!(host
            .list_categories()
            .unwrap()
            .iter()
            .any(|c| c.uid == category));
        let in_project = host
            .list_tasks()
            .unwrap()
            .into_iter()
            .filter(|t| t.project_uid == project)
            .count();
        assert_eq!(in_project, 1);
        // A rerun only reports.
        let again = client.import_plan(&input, false).unwrap();
        assert!(!again.created);
        assert_eq!(
            again.project_results[0].uid.as_deref(),
            Some(project.as_str())
        );
        assert_eq!(host.list_projects().unwrap().len(), 1);
        assert_eq!(host.list_categories().unwrap().len(), 1);
    }

    #[test]
    fn a_computer_that_cannot_reach_the_main_one_queues_the_changes_locally_without_replaying_them()
    {
        let (_dir, mut client) = library();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "CLIENTE".into(),
                host_url: "http://127.0.0.1:1".into(),
                cabinet_token: crate::intranet::generate_token(),
                ..IntranetConfig::default()
            })
            .unwrap();
        let first = client.import_plan(&plan(), false).unwrap();
        assert!(first.created && first.ids_provisional);
        assert_eq!(client.list_tasks().unwrap().len(), 3);
        let queued = client.list_offline_outbox().unwrap().len();
        assert!(queued > 2, "{queued}");
        let again = client.import_plan(&plan(), false).unwrap();
        assert!(!again.created);
        assert_eq!(ids(&again), ids(&first));
        assert_eq!(client.list_offline_outbox().unwrap().len(), queued);
    }

    // ---- an existing document ---------------------------------------------------

    fn existing_plan(number: &str) -> Plan {
        let mut input = big_plan(2);
        input.request_id = uuid::Uuid::new_v4().to_string();
        input.document = None;
        input.document_number = Some(number.into());
        input
    }

    #[test]
    fn tasks_go_to_an_existing_document_found_like_the_app_finds_it() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        let number = first.document.as_ref().unwrap().number.clone().unwrap();
        let document_id = first.document.as_ref().unwrap().id.unwrap();
        // Spaces and case do not matter.
        let spelled = format!("  {} ", number.to_lowercase().replace('/', " /"));
        let input = existing_plan(&spelled);
        let before = traces(&store);
        let dry = store.import_plan(&input, true).unwrap();
        assert!(
            dry.document.as_ref().unwrap().existing
                && dry.document.as_ref().unwrap().state == ItemState::Present
        );
        assert_eq!(dry.document.as_ref().unwrap().id, Some(document_id));
        assert_eq!(
            traces(&store),
            before,
            "a dry run on an existing record writes nothing"
        );
        let done = store.import_plan(&input, false).unwrap();
        assert!(done.created && !done.document.as_ref().unwrap().created_now);
        assert_eq!(
            done.document.as_ref().unwrap().number.as_deref(),
            Some(number.as_str())
        );
        assert_eq!(done.triage, "nao_solicitada");
        let tasks = store.list_tasks().unwrap();
        assert_eq!(tasks.len(), 5);
        assert!(tasks.iter().all(|t| t.document_id == Some(document_id)));
        // The triage of the record is as the first plan left it, and the
        // first plan's tasks are untouched.
        assert_eq!(tasks.iter().filter(|t| t.is_done()).count(), 1);
        // A rerun reports, whatever happened to the tasks since.
        trash(&mut store, Kind::Task, done.tasks[0].id.unwrap());
        let again = store.import_plan(&input, false).unwrap();
        assert!(!again.created);
        assert_eq!(again.tasks[0].state, ItemState::Trashed);
        assert_eq!(again.tasks[1].state, ItemState::Present);
    }

    #[test]
    fn an_existing_document_that_is_missing_or_in_the_trash_is_told_apart() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        let number = first.document.as_ref().unwrap().number.clone().unwrap();
        let said = run_error(&mut store, &existing_plan("MANUAL-2099/9999"));
        assert!(
            said.contains("document_number") && said.contains("nenhum documento"),
            "{said}"
        );
        trash(
            &mut store,
            Kind::Document,
            first.document.as_ref().unwrap().id.unwrap(),
        );
        let said = run_error(&mut store, &existing_plan(&number));
        assert!(
            said.contains("document_number") && said.contains("Lixeira"),
            "{said}"
        );
        let before = traces(&store);
        assert!(store.import_plan(&existing_plan(&number), true).is_err());
        assert_eq!(traces(&store), before);
    }

    #[test]
    fn an_existing_plan_finds_its_record_by_its_stable_identity_after_the_number_changed() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        let number = first.document.as_ref().unwrap().number.clone().unwrap();
        let input = existing_plan(&number);
        let done = store.import_plan(&input, false).unwrap();
        // The number the file names no longer exists (renumbered by a sync).
        store
            .conn
            .execute(
                "UPDATE documents SET identity_hash=randomblob(32) WHERE id=?1",
                [first.document.as_ref().unwrap().id.unwrap()],
            )
            .unwrap();
        let again = store.import_plan(&input, false).unwrap();
        assert!(!again.created);
        assert_eq!(
            again.document.as_ref().unwrap().id,
            first.document.as_ref().unwrap().id
        );
        assert_eq!(ids(&again), ids(&done));
    }

    #[test]
    fn complete_triage_with_document_number_is_refused_with_a_reason() {
        let mut input = existing_plan("MANUAL-2026/0001");
        input.complete_triage = true;
        let said = message(&input);
        assert!(
            said.contains("complete_triage") && said.contains("registro novo"),
            "{said}"
        );
    }

    // ---- the file --------------------------------------------------------------

    #[test]
    fn files_in_utf8_with_bom_and_utf16_are_read() {
        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice(FIXTURE.as_bytes());
        let mut little = vec![0xFF, 0xFE];
        little.extend(FIXTURE.encode_utf16().flat_map(u16::to_le_bytes));
        let mut big = vec![0xFE, 0xFF];
        big.extend(FIXTURE.encode_utf16().flat_map(u16::to_be_bytes));
        for bytes in [with_bom, little, big] {
            let plan = parse_plan(&bytes).unwrap();
            assert_eq!(
                plan.document.as_ref().unwrap().title,
                "Solicitação de informações"
            );
            assert_eq!(plan.tasks[0].title, "Examinar a solicitação");
            assert_eq!(plan.request_id, REQUEST);
        }
    }

    #[test]
    fn other_encodings_are_refused_saying_how_to_save_the_file() {
        let ansi: Vec<u8> = FIXTURE
            .chars()
            .map(|c| match c {
                'ç' => 0xE7,
                'ã' => 0xE3,
                c => c as u8,
            })
            .collect();
        let said = parse_plan(&ansi).unwrap_err().to_string();
        assert!(
            said.contains("UTF-8") && said.contains("Salve o arquivo"),
            "{said}"
        );
        let no_mark: Vec<u8> = FIXTURE.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let said = parse_plan(&no_mark).unwrap_err().to_string();
        assert!(said.contains("UTF-16") && said.contains("UTF-8"), "{said}");
        let said = parse_plan(&[0xFF, 0xFE, 0x41]).unwrap_err().to_string();
        assert!(said.contains("UTF-16"), "{said}");
    }

    #[test]
    fn syntax_errors_come_in_portuguese_with_line_and_column() {
        let said = parse_plan(b"{\n  \"request_id\": \"x\",\n}")
            .unwrap_err()
            .to_string();
        assert!(
            said.starts_with("JSON inválido")
                && said.contains("vírgula sobrando")
                && said.contains("linha 3, coluna 1"),
            "{said}"
        );
        let said = parse_plan(b"{\"tasks\": [").unwrap_err().to_string();
        assert!(
            said.contains("termina antes do fim") && said.contains("linha 1"),
            "{said}"
        );
        let said = parse_plan(b"{request_id: 1}").unwrap_err().to_string();
        assert!(said.contains("entre aspas duplas"), "{said}");
        let said = parse_plan(b"[]").unwrap_err().to_string();
        assert!(said.contains("objeto JSON"), "{said}");
        assert!(!said.to_lowercase().contains("expected"), "{said}");
    }

    #[test]
    fn unknown_fields_wrong_types_and_missing_fields_name_the_json_field() {
        let said = |edit: &dyn Fn(&mut Value)| {
            let bytes = edit_fixture(|v| edit(v));
            parse_plan(&bytes).unwrap_err().to_string()
        };
        let text = said(&|v| v["tasks"][1]["prioridade"] = "alta".into());
        assert!(
            text.contains("tasks[2]")
                && text.contains("campo desconhecido \"prioridade\"")
                && text.contains("priority")
                && text.contains("linha ")
                && text.contains("a contagem começa em 1"),
            "{text}"
        );
        let text = said(&|v| v["documento"] = "x".into());
        assert!(text.contains("campo desconhecido \"documento\""), "{text}");
        let text = said(&|v| v["document"]["titulo"] = "x".into());
        assert!(
            text.contains("document: campo desconhecido \"titulo\""),
            "{text}"
        );
        let text = said(&|v| v["tasks"][0]["estimate_minutes"] = "10".into());
        assert!(
            text.contains("tasks[1].estimate_minutes") && text.contains("inteiro"),
            "{text}"
        );
        let text = said(&|v| v["tasks"][0]["estimate_minutes"] = (-5).into());
        assert!(text.contains("tasks[1].estimate_minutes"), "{text}");
        let text = said(&|v| v["tasks"][1]["checklist"] = serde_json::json!([{"texto": "a"}]));
        assert!(
            text.contains("tasks[2].checklist[1]") && text.contains("par"),
            "{text}"
        );
        let text = said(&|v| v["tasks"][0]["title"] = 5.into());
        assert!(
            text.contains("tasks[1].title") && text.contains("texto"),
            "{text}"
        );
        let text = said(&|v| v["complete_triage"] = "sim".into());
        assert!(
            text.contains("complete_triage") && text.contains("true ou false"),
            "{text}"
        );
        let text = said(&|v| {
            v.as_object_mut().unwrap().remove("request_id");
        });
        assert!(text.contains("request_id: campo obrigatório"), "{text}");
        let text = said(&|v| {
            v["document"].as_object_mut().unwrap().remove("title");
        });
        assert!(text.contains("document.title: campo obrigatório"), "{text}");
        let text = said(&|v| {
            v.as_object_mut().unwrap().remove("tasks");
        });
        assert!(text.contains("tasks: campo obrigatório"), "{text}");
    }

    #[test]
    fn the_number_of_tasks_is_between_one_and_one_hundred() {
        let said = message(&big_plan(0));
        assert!(
            said.contains("tasks") && said.contains("nenhuma tarefa"),
            "{said}"
        );
        assert!(check_plan(&big_plan(1)).is_ok());
        assert!(check_plan(&big_plan(100)).is_ok());
        let said = message(&big_plan(101));
        assert!(
            said.contains("101") && said.contains("máximo é 100"),
            "{said}"
        );
    }

    #[test]
    fn errors_name_the_field_the_value_and_the_format() {
        let said = message(&Plan {
            request_id: "isto não é um uuid".into(),
            ..plan()
        });
        assert!(
            said.contains("request_id") && said.contains("UUID"),
            "{said}"
        );
        let mut bad = plan();
        bad.tasks[1].due_date = "22/11/2026".into();
        let said = message(&bad);
        assert!(
            said.starts_with("tasks[2].due_date")
                && said.contains("AAAA-MM-DD")
                && said.contains("\"22/11/2026\"")
                && said.contains("a contagem começa em 1"),
            "{said}"
        );
        assert!(!said.contains("dd/mm/aaaa"), "{said}");
        let mut bad = plan();
        bad.document.as_mut().unwrap().date = "22/11/2026".into();
        let said = message(&bad);
        assert!(
            said.starts_with("document.date") && said.contains("AAAA-MM-DD"),
            "{said}"
        );
        let mut bad = plan();
        bad.document.as_mut().unwrap().date = "2026-2-3".into();
        assert!(message(&bad).contains("com zeros à esquerda"));
        let mut bad = plan();
        bad.tasks[0].due_date = "2026-02-30".into();
        assert!(message(&bad).starts_with("tasks[1].due_date"));
        let mut bad = plan();
        bad.tasks[1].action = "inventar".into();
        let said = message(&bad);
        assert!(
            said.starts_with("tasks[2].action") && said.contains("examinar"),
            "{said}"
        );
        let mut bad = plan();
        bad.tasks[0].title = "   ".into();
        assert!(message(&bad).starts_with("tasks[1].title"));
        let mut bad = plan();
        bad.tasks[0].priority = "máxima".into();
        assert!(message(&bad).starts_with("tasks[1].priority"));
        let mut bad = plan();
        bad.tasks[0].scheduled_start = "2026-12-01T09:00".into();
        assert!(message(&bad).starts_with("tasks[1].scheduled_start"));
        bad.tasks[0].scheduled_end = "2026-12-01T08:00".into();
        assert!(message(&bad).starts_with("tasks[1].scheduled_end"));
        bad.tasks[0].scheduled_end = "01/12/2026 10:00".into();
        assert!(message(&bad).contains("AAAA-MM-DDTHH:MM"));
        let mut bad = plan();
        bad.tasks[0].estimate_minutes = 600_000;
        assert!(message(&bad).starts_with("tasks[1].estimate_minutes"));
        let mut bad = plan();
        bad.document.as_mut().unwrap().kind = "carta".into();
        let said = message(&bad);
        assert!(
            said.starts_with("document.type") && said.contains("memorando"),
            "{said}"
        );
        let mut bad = plan();
        bad.document.as_mut().unwrap().title = "ab".into();
        assert!(message(&bad).starts_with("document.title"));
        let mut both = plan();
        both.document_number = Some("MANUAL-2026/0001".into());
        assert!(message(&both).contains("só um"));
        let mut neither = plan();
        neither.document = None;
        assert!(message(&neither).contains("document_number"));
    }

    // ---- categories and projects --------------------------------------------------

    #[test]
    fn categories_and_projects_are_found_by_name_or_uid_and_never_skipped() {
        let (_dir, mut store) = library();
        let attention = store
            .save_category(&crate::categories::Category::new("Atenção", 1))
            .unwrap();
        let archived = store
            .save_category(&crate::categories::Category {
                archived: true,
                ..crate::categories::Category::new("Antiga", 2)
            })
            .unwrap();
        let project = store
            .save_project(&crate::projects::Project {
                name: "Obra Á".into(),
                ..Default::default()
            })
            .unwrap();
        let old_project = store
            .save_project(&crate::projects::Project {
                name: "Projeto velho".into(),
                status: crate::projects::ProjectStatus::Arquivado,
                ..Default::default()
            })
            .unwrap();
        let before = traces(&store);
        let mut refused = |edit: &dyn Fn(&mut Plan)| {
            let mut input = plan();
            edit(&mut input);
            store.import_plan(&input, true).unwrap_err().to_string()
        };
        let said = refused(&|p| p.tasks[1].categories = vec!["Inexistente".into()]);
        assert!(
            said.contains("tasks[2].categories[1]") && said.contains("categoria desconhecida"),
            "{said}"
        );
        let said = refused(&|p| p.tasks[0].categories = vec!["antiga".into()]);
        assert!(
            said.contains("arquivada") && said.contains(&archived.uid),
            "{said}"
        );
        let said = refused(&|p| p.document.as_mut().unwrap().categories = vec!["x".into()]);
        assert!(said.starts_with("document.categories[1]"), "{said}");
        let said = refused(&|p| p.tasks[0].project = "Outra".into());
        assert!(
            said.contains("tasks[1].project") && said.contains("projeto desconhecida"),
            "{said}"
        );
        let said = refused(&|p| p.tasks[0].project = "projeto velho".into());
        assert!(said.contains("arquivada"), "{said}");
        let said = refused(&|p| p.tasks[0].categories = vec!["Atenção".into(), "ATENCAO".into()]);
        assert!(
            said.contains("tasks[1].categories[2]") && said.contains("mais de uma vez"),
            "{said}"
        );
        assert_eq!(traces(&store), before);

        // Accents and case are ignored; a uid is always accepted, even archived.
        let mut input = plan();
        input.document.as_mut().unwrap().categories = vec!["ATENÇÃO".into()];
        input.tasks[0].categories = vec!["atencao".into(), archived.uid.to_uppercase()];
        input.tasks[0].project = "obra a".into();
        input.tasks[1].project = old_project.uid.clone();
        let done = store.import_plan(&input, false).unwrap();
        let tasks = store.list_tasks().unwrap();
        let first = tasks
            .iter()
            .find(|t| t.id == done.tasks[0].id.unwrap())
            .unwrap();
        assert_eq!(
            first.categories,
            vec![attention.uid.clone(), archived.uid.clone()]
        );
        assert_eq!(first.project_uid, project.uid);
        let second = tasks
            .iter()
            .find(|t| t.id == done.tasks[1].id.unwrap())
            .unwrap();
        assert_eq!(second.project_uid, old_project.uid);
        assert_eq!(
            store
                .document_categories(done.document.as_ref().unwrap().id.unwrap())
                .unwrap(),
            vec![attention.uid]
        );
    }

    #[test]
    fn two_entries_with_the_same_name_are_ambiguous_and_the_uid_settles_it() {
        // The library refuses two names alike on one computer, but two
        // members can create the same name offline and meet in a sync.
        let entry = |uid: &str, name: &str| Entry {
            uid: uid.into(),
            name: name.into(),
            archived: false,
            trashed: false,
        };
        let entries = [
            entry(&"a".repeat(32), "Dupla"),
            entry(&"b".repeat(32), "dupla"),
        ];
        let said = Store::resolve_entry(
            "DUPLA",
            &[],
            &entries,
            "tasks[3].categories[1]",
            "categoria",
        )
        .unwrap_err()
        .to_string();
        assert!(
            said.contains("tasks[3].categories[1]")
                && said.contains("2 categorias")
                && said.contains(&"b".repeat(32)),
            "{said}"
        );
        assert_eq!(
            Store::resolve_entry(&"B".repeat(32), &[], &entries, "x", "categoria").unwrap(),
            "b".repeat(32)
        );
    }

    // ---- the command line -----------------------------------------------------------

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_options_may_come_in_any_order() {
        let expected = CliOptions {
            file: "plano.json".into(),
            dry_run: true,
            output: Some("saida.json".into()),
        };
        for order in [
            vec!["plano.json", "--dry-run", "--saida", "saida.json"],
            vec!["--dry-run", "plano.json", "--saida", "saida.json"],
            vec!["--saida", "saida.json", "--dry-run", "plano.json"],
            vec!["--saida", "saida.json", "plano.json", "--dry-run"],
        ] {
            assert_eq!(parse_cli(&words(&order)).unwrap(), expected, "{order:?}");
        }
        assert_eq!(
            parse_cli(&words(&["plano.json"])).unwrap(),
            CliOptions {
                file: "plano.json".into(),
                dry_run: false,
                output: None
            }
        );
        for (bad, part) in [
            (vec![], "Informe o nome do arquivo"),
            (vec!["--dry-run"], "Informe o nome do arquivo"),
            (vec!["a.json", "b.json"], "um só arquivo"),
            (vec!["a.json", "--dry-run", "--dry-run"], "duas vezes"),
            (vec!["a.json", "--saida"], "depois de --saida"),
            (vec!["a.json", "--saida", "--dry-run"], "depois de --saida"),
            (vec!["a.json", "--rapido"], "Opção desconhecida: --rapido"),
        ] {
            let said = parse_cli(&words(&bad)).unwrap_err().to_string();
            assert!(
                said.contains(part) && said.contains("Uso:"),
                "{bad:?}: {said}"
            );
        }
    }

    #[test]
    fn the_command_prints_the_result_writes_the_output_file_and_fails_in_words() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        let file = dir.path().join("plano.json");
        std::fs::write(&file, FIXTURE).unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        let options = |dry: bool, output: Option<&str>| CliOptions {
            file: file.to_str().unwrap().to_owned(),
            dry_run: dry,
            output: output.map(path),
        };

        // A dry run needs a library that is already there and current.
        let mut out = Vec::new();
        let said = execute(&options(true, None), &db, &mut out)
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("Ainda não há acervo") && out.is_empty(),
            "{said}"
        );
        assert!(!db.exists(), "nothing was created");

        // A real run creates the library, prints JSON and writes the file.
        let mut out = Vec::new();
        execute(&options(false, Some("saida1.json")), &db, &mut out).unwrap();
        let printed: Value = serde_json::from_slice(&out).unwrap();
        let written: Value =
            serde_json::from_slice(&std::fs::read(path("saida1.json")).unwrap()).unwrap();
        assert_eq!(printed, written);
        assert_eq!(printed["ok"], true);
        assert_eq!(printed["created"], true);
        assert_eq!(printed["document"]["state"], "present");
        assert_eq!(printed["tasks"][1]["state_label"], "presente");

        // The dry run now reports and writes nothing.
        let mut out = Vec::new();
        execute(&options(true, None), &db, &mut out).unwrap();
        let printed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(printed["dry_run"], true);
        assert_eq!(printed["created"], false);

        // `--saida` never overwrites, and needs its folder.
        let said = execute(&options(false, Some("saida1.json")), &db, &mut Vec::new())
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("já existe") && said.contains("nunca é sobrescrito"),
            "{said}"
        );
        let said = execute(
            &CliOptions {
                output: Some(path("sem-pasta/x.json")),
                ..options(false, None)
            },
            &db,
            &mut Vec::new(),
        )
        .unwrap_err()
        .to_string();
        assert!(said.contains("não existe"), "{said}");

        // A failure is returned, prints nothing and is written to the file.
        let bad = dir.path().join("ruim.json");
        std::fs::write(
            &bad,
            edit_fixture(|v| v["tasks"][0]["due_date"] = "22/11/2026".into()),
        )
        .unwrap();
        let mut out = Vec::new();
        let failing = CliOptions {
            file: bad.to_str().unwrap().to_owned(),
            dry_run: false,
            output: Some(path("erro.json")),
        };
        let said = execute(&failing, &db, &mut out).unwrap_err().to_string();
        assert!(
            said.starts_with("tasks[1].due_date") && out.is_empty(),
            "{said}"
        );
        let report: Value =
            serde_json::from_slice(&std::fs::read(path("erro.json")).unwrap()).unwrap();
        assert_eq!(report["ok"], false);
        assert!(report["erro"]
            .as_str()
            .unwrap()
            .starts_with("tasks[1].due_date"));

        // A file that is not there says so, with its name.
        let missing = CliOptions {
            file: path("nao-existe.json"),
            ..options(false, None)
        };
        let said = execute(&missing, &db, &mut Vec::new())
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("Não foi possível abrir o arquivo do plano")
                && said.contains("nao-existe.json"),
            "{said}"
        );
        let store = Store::open(&db).unwrap();
        assert_eq!(store.list_documents("").unwrap().len(), 1);
    }

    #[test]
    fn a_dry_run_refuses_a_library_that_opening_would_migrate() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        drop(Store::open(&db).unwrap());
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        drop(conn);
        let said = check_readable_as_is(&db).unwrap_err().to_string();
        assert!(
            said.contains("versão mais antiga") && said.contains("--dry-run"),
            "{said}"
        );
        let version = rusqlite::Connection::open(&db)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, 3, "left as it was");
    }

    #[test]
    fn a_busy_library_is_reported_in_portuguese() {
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("database is locked".into()),
        );
        let wrapped =
            anyhow::Error::new(busy).context("Não foi possível abrir o acervo deste computador.");
        let said = friendly(wrapped).to_string();
        assert!(
            said.contains("ocupado") && said.contains("sem duplicar"),
            "{said}"
        );
        assert!(!said.contains("database is locked"));
        assert_eq!(friendly(anyhow!("outra coisa")).to_string(), "outra coisa");
    }

    #[test]
    fn the_example_file_is_a_valid_plan() {
        let plan = parse_plan(FIXTURE.as_bytes()).unwrap();
        let checked = check_plan(&plan).unwrap();
        assert_eq!(checked.tasks.len(), 2);
        assert_eq!(checked.request, REQUEST);
    }

    // ---- another computer, a renumbered target, the output file ---------------

    #[test]
    fn a_plan_applied_on_another_computer_is_reported_and_nothing_is_written() {
        // This library holds the effects of the plan but no receipt: what a
        // second computer of the same shared library sees after a sync.
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        store
            .conn
            .execute_batch("DROP TABLE plan_import_log")
            .unwrap();
        // One task is in the Lixeira, another was deleted for good there.
        trash(&mut store, Kind::Task, first.tasks[0].id.unwrap());
        let before = traces(&store);
        for dry in [false, true] {
            let answer = store.import_plan(&plan(), dry).unwrap();
            assert!(answer.applied_elsewhere && !answer.created);
            assert_eq!(answer.dry_run, dry);
            assert_eq!(answer.document.as_ref().unwrap().state, ItemState::Present);
            assert_eq!(
                answer.document.as_ref().unwrap().id,
                first.document.as_ref().unwrap().id
            );
            assert_eq!(answer.tasks[0].state, ItemState::Trashed);
            assert_eq!(answer.tasks[1].state, ItemState::Present);
            assert_eq!(answer.note, "nao_verificavel");
            assert_eq!(answer.triage, "nao_verificavel");
            assert_eq!(traces(&store), before);
            assert!(!receipt_table(&store), "no receipt is written for it");
        }
        purge(&mut store, Kind::Task, first.tasks[1].id.unwrap());
        let answer = store.import_plan(&plan(), false).unwrap();
        assert!(answer.applied_elsewhere);
        assert_eq!(answer.tasks[1].state, ItemState::Missing, "not recreated");
        assert_eq!(store.list_tasks().unwrap().len(), 1, "only the triage");
    }

    #[test]
    fn a_plan_on_an_existing_document_is_recognised_as_applied_elsewhere_by_its_task_uids() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        let input = existing_plan(&first.document.as_ref().unwrap().number.clone().unwrap());
        let done = store.import_plan(&input, false).unwrap();
        assert!(done.created);
        store
            .conn
            .execute_batch("DROP TABLE plan_import_log")
            .unwrap();
        let before = traces(&store);
        let answer = store.import_plan(&input, false).unwrap();
        assert!(answer.applied_elsewhere && !answer.created);
        assert!(answer.tasks.iter().all(|t| t.state == ItemState::Present));
        assert_eq!(ids(&answer), ids(&done));
        assert_eq!(traces(&store), before);
    }

    #[test]
    fn a_request_id_that_the_library_knows_for_another_record_is_refused_not_adopted() {
        let (_dir, mut store) = library();
        let mut foreign = check_plan(&plan()).unwrap().record.unwrap();
        foreign.fields.title = "Outro registro qualquer".into();
        store.create_record_with_attachments(&foreign, &[]).unwrap();
        let said = run_error(&mut store, &plan());
        assert!(said.contains("outro registro"), "{said}");
        assert_eq!(store.list_tasks().unwrap().len(), 1);
    }

    #[test]
    fn a_renumbered_target_whose_old_number_belongs_to_another_document_is_refused_before_writing()
    {
        let (_dir, mut store) = library();
        let a = store.import_plan(&plan(), false).unwrap();
        let mut other = plan();
        other.request_id = uuid::Uuid::new_v4().to_string();
        other.document.as_mut().unwrap().title = "Outro documento do acervo".into();
        let b = store.import_plan(&other, false).unwrap();
        let number = a.document.as_ref().unwrap().number.clone().unwrap();
        // A plan on document A, interrupted after its first task.
        shared_folder(&mut store);
        let input = existing_plan(&number);
        fail_on(&store, "tasks", "(SELECT count(*) FROM tasks)>=7");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let before = store.list_tasks().unwrap().len();
        // A synchronisation renumbers A, and the old number is now B's.
        let old_hash: Vec<u8> = store
            .conn
            .query_row(
                "SELECT identity_hash FROM documents WHERE id=?1",
                [a.document.as_ref().unwrap().id.unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE documents SET identity_hash=randomblob(32) WHERE id=?1",
                [a.document.as_ref().unwrap().id.unwrap()],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE documents SET identity_hash=?2 WHERE id=?1",
                rusqlite::params![b.document.as_ref().unwrap().id.unwrap(), old_hash],
            )
            .unwrap();
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("document_number")
                && said.contains("outro documento")
                && said.contains("Nada foi gravado"),
            "{said}"
        );
        assert_eq!(store.list_tasks().unwrap().len(), before);
        assert!(store
            .list_tasks()
            .unwrap()
            .iter()
            .filter(|t| t.document_id == b.document.as_ref().unwrap().id)
            .all(|t| !t.title.starts_with("Tarefa ")));
    }

    #[test]
    fn a_target_that_is_gone_while_its_number_belongs_to_another_document_is_refused() {
        let (_dir, mut store) = library();
        let a = store.import_plan(&plan(), false).unwrap();
        let mut other = plan();
        other.request_id = uuid::Uuid::new_v4().to_string();
        other.document.as_mut().unwrap().title = "Outro documento do acervo".into();
        let b = store.import_plan(&other, false).unwrap();
        let input = existing_plan(&a.document.as_ref().unwrap().number.clone().unwrap());
        shared_folder(&mut store);
        fail_on(&store, "tasks", "(SELECT count(*) FROM tasks)>=7");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let old_hash: Vec<u8> = store
            .conn
            .query_row(
                "SELECT identity_hash FROM documents WHERE id=?1",
                [a.document.as_ref().unwrap().id.unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        purge(
            &mut store,
            Kind::Document,
            a.document.as_ref().unwrap().id.unwrap(),
        );
        store
            .conn
            .execute(
                "UPDATE documents SET identity_hash=?2 WHERE id=?1",
                rusqlite::params![b.document.as_ref().unwrap().id.unwrap(), old_hash],
            )
            .unwrap();
        let before = store.list_tasks().unwrap().len();
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("original deste plano não existe mais")
                && said.contains("outro documento"),
            "{said}"
        );
        assert_eq!(store.list_tasks().unwrap().len(), before);
    }

    #[test]
    fn a_target_without_a_creation_request_is_identified_by_its_identity_hash() {
        let (_dir, mut store) = library();
        let a = store.import_plan(&plan(), false).unwrap();
        let id = a.document.as_ref().unwrap().id.unwrap();
        // A document with no request row (an older import).
        store
            .conn
            .execute("DELETE FROM requests WHERE document_id=?1", [id])
            .unwrap();
        let identity = store.identity_of_document(id).unwrap();
        assert!(identity.starts_with("identity:"), "{identity}");
        assert_eq!(store.resolve_target(&identity).unwrap(), Resolved::Row(id));
        let by_request = {
            store
                .conn
                .execute(
                    "INSERT INTO requests(request_id,document_id,capture_id) SELECT '11111111-1111-4111-8111-111111111111',?1,latest_capture_id FROM documents WHERE id=?1",
                    [id],
                )
                .unwrap();
            store.identity_of_document(id).unwrap()
        };
        assert_eq!(by_request, "request:11111111-1111-4111-8111-111111111111");
        assert_eq!(
            store.resolve_target(&by_request).unwrap(),
            Resolved::Row(id)
        );
    }

    #[test]
    fn the_output_file_is_created_before_the_import_and_an_unwritable_one_does_not_hide_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("acervo.sqlite3");
        let file = dir.path().join("plano.json");
        std::fs::write(&file, FIXTURE).unwrap();
        let out = dir.path().join("resultado.json");
        let options = CliOptions {
            file: file.to_str().unwrap().to_owned(),
            dry_run: false,
            output: Some(out.to_str().unwrap().to_owned()),
        };
        // The result cannot be written once the import is done.
        let mut stdout = Vec::new();
        let error = execute_with(&options, &db, &mut stdout, &|_, _| {
            Err(std::io::Error::other("disco cheio"))
        })
        .unwrap_err();
        let said = error.to_string();
        assert!(
            error.downcast_ref::<AppliedButUnreported>().is_some()
                && said.contains("FOI aplicada")
                && said.contains("disco cheio")
                && said.contains("resultado.json"),
            "{said}"
        );
        assert_ne!(EXIT_APPLIED_UNREPORTED, 1);
        assert_ne!(EXIT_APPLIED_UNREPORTED, 0);
        // The JSON went to the standard output, and the import is in the library.
        let printed: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(printed["created"], true);
        let store = Store::open(&db).unwrap();
        assert_eq!(store.list_documents("").unwrap().len(), 1);
        // The file had been created exclusively before the import.
        assert!(out.exists());

        // A file that already exists stops everything before the library is touched.
        let db2 = dir.path().join("outro.sqlite3");
        let again = CliOptions {
            output: options.output.clone(),
            ..CliOptions {
                file: options.file.clone(),
                dry_run: false,
                output: None,
            }
        };
        let said = execute(&again, &db2, &mut Vec::new())
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("já existe") && said.contains("Nada foi importado"),
            "{said}"
        );
        assert!(!db2.exists(), "the library was not even opened");

        // A path that cannot be created fails early too.
        let blocked = CliOptions {
            output: Some(
                dir.path()
                    .join("pasta-que-nao-existe/r.json")
                    .to_str()
                    .unwrap()
                    .to_owned(),
            ),
            ..CliOptions {
                file: options.file.clone(),
                dry_run: false,
                output: None,
            }
        };
        assert!(execute(&blocked, &db2, &mut Vec::new()).is_err());
        assert!(!db2.exists());
    }

    // ---- what a replayed SaveTask does (it bounds the two-computers case) -------

    /// The replay of a queued `SaveTask` whose uid already exists (what the
    /// main computer or a shared folder does when two computers ran the same
    /// plan) does not duplicate the task: equal content answers the existing
    /// id; different content goes through `build_merged_mutation` with no
    /// common ancestor, and the replayed values win the scalar fields where
    /// they differ.
    #[test]
    fn a_replayed_save_task_with_an_existing_uid_merges_into_it_and_the_plan_values_win() {
        let (_dir, mut store) = library();
        let first = store.import_plan(&plan(), false).unwrap();
        let id = first.tasks[0].id.unwrap();
        let checked = check_plan(&plan()).unwrap();
        let mut replayed = checked.tasks[0].clone();
        replayed.document_id = first.document.as_ref().unwrap().id;
        let replay = |store: &mut Store, task: &Task| {
            store
                .execute_mutation(
                    "OUTRO",
                    crate::intranet::IntranetMutation::SaveTask {
                        task: task.clone(),
                        expected_version: None,
                        no_project: false,
                    },
                )
                .unwrap()
        };
        // Same content: nothing changes, the existing id comes back.
        let before = store.list_tasks().unwrap();
        match replay(&mut store, &replayed) {
            crate::intranet::MutationReply::Id(found) => assert_eq!(found, id),
            other => panic!("{other:?}"),
        }
        assert_eq!(store.list_tasks().unwrap(), before);

        // Someone edited the task meanwhile.
        let mut edited = before.iter().find(|t| t.id == id).unwrap().clone();
        edited.title = "Título editado pela pessoa".into();
        edited.priority = "baixa".into();
        edited.notes = "Observação da pessoa".into();
        edited.status = "concluida".into();
        edited.checklist.push((false, "Item da pessoa".into()));
        store.save_task(&edited).unwrap();
        replay(&mut store, &replayed);
        let merged = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        assert_eq!(store.list_tasks().unwrap().len(), 3, "no duplicate");
        // The plan's value wins where both differ: title, priority and status.
        assert_eq!(merged.title, "Examinar a solicitação");
        assert_eq!(merged.priority, "alta");
        assert_eq!(merged.status, "pendente");
        // Text and lists are merged, so the person's additions stay.
        assert!(
            merged.notes.contains("Observação da pessoa"),
            "{}",
            merged.notes
        );
        assert!(merged
            .checklist
            .iter()
            .any(|(_, text)| text == "Item da pessoa"));
    }

    // ---- F3.1b1: the record of a resumed plan, by identity -------------------

    /// A plan on the existing record `number` of a shared-folder library,
    /// stopped right after its first task (the receipt update died).
    fn interrupted_on(store: &mut Store, number: &str) -> Plan {
        let input = existing_plan(number);
        fail_receipt_update(store, "NEW.tasks_created=1");
        assert!(store.import_plan(&input, false).is_err());
        store
            .conn
            .execute_batch("DROP TRIGGER falha_simulada")
            .unwrap();
        input
    }

    fn plan_tasks_of(store: &Store, document: i64) -> usize {
        store
            .list_tasks()
            .unwrap()
            .iter()
            .filter(|t| t.document_id == Some(document) && t.title.starts_with("Tarefa "))
            .count()
    }

    fn official(store: &mut Store, number: &str) -> i64 {
        let mut capture = crate::model::sample_capture();
        capture.request_id = uuid::Uuid::new_v4().to_string();
        capture.document_number = number.into();
        capture.title = format!("Documento {number}");
        capture.source_url = format!(
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla={}",
            number.replace('/', "%2F")
        );
        store.import_capture(&capture).unwrap().document_id
    }

    /// v2 `f3_1_plan_resume_by_ident_on_a_new_id` (adendo §12 rules 18 and
    /// 23). Two plans on record X stop after their first task. X's request
    /// id now leads to Y (two records that came with one request id). The
    /// first plan resumes on X, by X's identity. With X deleted for good,
    /// the second is refused with its text, and Y gets nothing.
    ///
    /// Red on `b1de851`: the receipt holds `request:`, which now leads to
    /// Y, and the resume is refused although X is there.
    #[test]
    fn f3_1b1_plan_resumes_on_its_record_by_identity() {
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        let x = official(&mut store, "SEFAZ-PRO-2026/07201");
        let y = official(&mut store, "SEFAZ-PRO-2026/07202");
        let first = interrupted_on(&mut store, "SEFAZ-PRO-2026/07201");
        let second = interrupted_on(&mut store, "SEFAZ-PRO-2026/07201");
        assert_eq!(plan_tasks_of(&store, x), 2);
        store
            .conn
            .execute(
                "UPDATE requests SET document_id=?1 WHERE document_id=?2",
                [y, x],
            )
            .unwrap();
        let done = store.import_plan(&first, false).expect("resumed on X");
        assert!(done.tasks.iter().all(|t| t.id.is_some()));
        assert_eq!(plan_tasks_of(&store, x), 3);
        assert_eq!(plan_tasks_of(&store, y), 0);
        purge(&mut store, Kind::Document, x);
        let said = run_error(&mut store, &second);
        assert!(said.contains("não existe mais"), "{said}");
        assert_eq!(plan_tasks_of(&store, y), 0);
    }

    /// An exchange gave every item a new identity (another epoch, as when
    /// the copy or the main computer was promoted or restored on its own).
    fn renew_identities(store: &Store) {
        store
            .conn
            .execute_batch(
                "UPDATE item_ident SET ident=lower(hex(randomblob(16)));
                 INSERT OR REPLACE INTO ident_state(id,origin,lineage,epoch)
                 VALUES(1,'adopted','pasta',lower(hex(randomblob(16))));",
            )
            .unwrap();
    }

    /// The other half: the identity of the receipt names nothing in another
    /// epoch. The record is never looked for by its request id or its
    /// number (decision Q2): the plan is refused, even though the request id
    /// still leads to X, and nothing is written.
    ///
    /// Red on `992f80f`: the plan was taken up by its request id.
    #[test]
    fn f3_1b1_plan_on_a_record_is_refused_after_an_epoch_change() {
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        let x = official(&mut store, "SEFAZ-PRO-2026/07211");
        let input = interrupted_on(&mut store, "SEFAZ-PRO-2026/07211");
        renew_identities(&store);
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("renovados") && said.contains("Nada foi gravado"),
            "{said}"
        );
        assert_eq!(plan_tasks_of(&store, x), 1, "nothing is written");
    }

    /// A manual record made by `record` here (with its request id).
    fn manual_record(store: &mut Store, record: &NewRecord) -> i64 {
        match store.create_record_with_attachments(record, &[]).unwrap() {
            Created::New { document_id, .. } => document_id,
            Created::Already { .. } => panic!("a new record was expected"),
        }
    }

    /// The collision the history of numbers cannot tell (F3.1b2
    /// integration, `plano-frente-f.md` §9): two devices made manual
    /// records with one request id (the same conversation imported on
    /// both) and the same number. A plan on X, this device's, stopped after
    /// its first task. An exchange of another epoch then left Y, the other
    /// device's, under X's request id and number, and X is not here any
    /// more. The receipt's identity names nothing; the request id and the
    /// number both lead to Y, which has that number now. The plan is
    /// refused and Y gets nothing (decision Q2, adendo §12 rules 6 and 23).
    ///
    /// Red on `992f80f`: the plan was taken up by its request id, and its
    /// second task was written on Y.
    #[test]
    fn f3_1b2_plan_never_resumes_on_another_record_with_its_request_and_number() {
        let (_dir, mut store) = library();
        let ours = check_plan(&plan()).unwrap().record.unwrap();
        let x = manual_record(&mut store, &ours);
        let number = store.doc_row(x).unwrap().unwrap().capture.document_number;
        shared_folder(&mut store);
        let input = interrupted_on(&mut store, &number);
        assert_eq!(plan_tasks_of(&store, x), 1);
        // The exchange: X goes, Y comes with X's request id and number.
        purge(&mut store, Kind::Document, x);
        let mut theirs = ours.clone();
        theirs.fields.title = "Conversa importada no outro aparelho".into();
        let y = manual_record(&mut store, &theirs);
        let request = check_plan(&plan()).unwrap().request;
        assert_eq!(store.document_of_request(&request).unwrap(), Some(y));
        // A number is not given again here (F4b); the other device, which
        // never saw X's, could have given it.
        crate::storage::test_numbers::give_number(&store.conn, y, &number);
        let held = store.doc_row(y).unwrap().unwrap().capture.document_number;
        assert_eq!(held, number, "Y holds X's number");
        renew_identities(&store);
        let said = run_error(&mut store, &input);
        assert!(
            said.contains("renovados") && said.contains("Nada foi gravado"),
            "{said}"
        );
        assert_eq!(plan_tasks_of(&store, y), 0, "nothing goes to Y");
    }

    /// What is kept: a plan that CREATED its record finds it again by its
    /// own request id after an epoch change (that request made the record),
    /// and only when the version that request made is the plan's: a
    /// duplicate creation of another device under the same request id lends
    /// nothing (adendo §12 rule 9).
    ///
    /// Guard on `992f80f`.
    #[test]
    fn f3_1b2_plan_that_created_its_record_resumes_by_its_own_request() {
        let (_dir, mut store) = library();
        shared_folder(&mut store);
        let mut input = big_plan(3);
        input.request_id = uuid::Uuid::new_v4().to_string();
        let request = check_plan(&input).unwrap().request;
        fail_receipt_update(&store, "NEW.tasks_created=1");
        assert!(store.import_plan(&input, false).is_err());
        stop_failing(&store);
        let x = store.document_of_request(&request).unwrap().unwrap();
        renew_identities(&store);
        let done = store.import_plan(&input, false).expect("resumed on X");
        assert_eq!(done.document.as_ref().unwrap().id, Some(x));
        assert_eq!(plan_tasks_of(&store, x), 3);

        // The same, but the request id now holds another device's record.
        let mut second = big_plan(3);
        second.request_id = uuid::Uuid::new_v4().to_string();
        let checked = check_plan(&second).unwrap();
        fail_receipt_update(&store, "NEW.tasks_created=1");
        assert!(store.import_plan(&second, false).is_err());
        stop_failing(&store);
        let z = store
            .document_of_request(&checked.request)
            .unwrap()
            .unwrap();
        purge(&mut store, Kind::Document, z);
        let mut theirs = checked.record.unwrap();
        theirs.fields.title = "Registro do outro aparelho".into();
        let w = manual_record(&mut store, &theirs);
        renew_identities(&store);
        let said = run_error(&mut store, &second);
        assert!(said.contains("outro registro"), "{said}");
        assert_eq!(plan_tasks_of(&store, w), 0, "nothing goes to W");
    }
}
