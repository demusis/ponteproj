//! `--export-state`: what the library holds now of the records and tasks a
//! script posted, read without ever writing.
//!
//! The library is opened with [`Store::open_read_only`]: a read-only SQLite
//! connection, with no migration and no step that writes, refused when the
//! library is not in the schema of this build. Every read happens inside
//! one read transaction, so the answer is one consistent moment of the
//! library even while the window writes.
//!
//! For each document the answer gives its stable identity (the `ident` of
//! F3, which survives the synchronisation; the number does not) and its
//! version, and for each task its `uid` and version, each with the SHA-256
//! of its comparable content ([`crate::content_digest`]): what a later
//! revision hands back so that a change made after the reading is told
//! from a version that only moved.
use crate::content_digest;
use crate::model::Capture;
use crate::storage::Store;
use crate::tasks::Task;
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;

pub const USAGE: &str = "--export-state [--pedido UUID | --documento NUMERO | --projeto NOME | --busca TERMO] [--com-texto] --saida ARQUIVO.json";

/// Version of the shape of the answer.
pub const FORMAT: u32 = 1;

/// What the answer says when it holds a record not exchanged yet.
pub const PROVISIONAL_NOTICE: &str = "Há registro ainda não sincronizado (provisional): o número dele e o uid da triagem automática (uid_provisional) mudam na próxima sincronização. Rode --sync e exporte de novo antes de usar esses valores.";

/// What the output file says about itself.
pub const CLEAR_TEXT_NOTICE: &str = "Este arquivo traz conteúdo do acervo em claro (sem a proteção do acervo): quem o tiver pode lê-lo. Apague-o quando não precisar mais dele.";

/// Which documents the answer covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    /// Every document out of the Lixeira, and the tasks without document.
    All,
    /// What a plan with this `request_id` created (lowercase, hyphenated).
    Request(String),
    /// The document with this number (or a number it had here before).
    Number(String),
    /// The tasks of the project with this name or uid, and their documents.
    Project(String),
    /// The documents the search of the window finds with this term.
    Search(String),
}

/// What follows `--export-state` on the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliOptions {
    pub filter: Filter,
    pub with_text: bool,
    pub output: String,
}

const FILTERS: [&str; 4] = ["--pedido", "--documento", "--projeto", "--busca"];

pub fn parse_cli(args: &[String]) -> Result<CliOptions> {
    let mut filter: Option<(&str, String)> = None;
    let mut with_text = false;
    let mut output: Option<String> = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let flag = arg.as_str();
        match flag {
            "--com-texto" => {
                ensure!(
                    !with_text,
                    "--com-texto foi informado duas vezes. Uso: {USAGE}"
                );
                with_text = true;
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
            _ if FILTERS.contains(&flag) => {
                if let Some((first, _)) = &filter {
                    if *first == flag {
                        bail!("{flag} foi informado duas vezes. Uso: {USAGE}");
                    }
                    bail!(
                        "Informe um só filtro: --pedido, --documento, --projeto ou --busca (recebi {first} e {flag}). Uso: {USAGE}"
                    );
                }
                let value = match rest.next() {
                    Some(value) if !value.starts_with("--") && !value.trim().is_empty() => {
                        value.trim().to_owned()
                    }
                    _ => bail!("Informe o valor depois de {flag}. Uso: {USAGE}"),
                };
                filter = Some((flag, value));
            }
            other if other.starts_with("--") => {
                bail!("Opção desconhecida: {other}. Uso: {USAGE}")
            }
            other => bail!(
                "Argumento inesperado: {other} (o --export-state não lê arquivo; os filtros vêm depois de --pedido, --documento, --projeto ou --busca). Uso: {USAGE}"
            ),
        }
    }
    let output = output.ok_or_else(|| {
        anyhow!("Informe --saida ARQUIVO.json: o estado é gravado nesse arquivo novo. Uso: {USAGE}")
    })?;
    let filter = match filter {
        None => Filter::All,
        Some(("--pedido", value)) => Filter::Request(
            uuid::Uuid::parse_str(&value)
                .map_err(|_| {
                    anyhow!(
                        "--pedido: informe o request_id do plano, um UUID como 47f3f62f-404c-4931-ae04-bc7eb1108c07 (recebi {value})."
                    )
                })?
                .hyphenated()
                .to_string(),
        ),
        Some(("--documento", value)) => Filter::Number(value),
        Some(("--projeto", value)) => Filter::Project(value),
        Some((_, value)) => Filter::Search(value),
    };
    Ok(CliOptions {
        filter,
        with_text,
        output,
    })
}

/// What `--export-state` says when nothing could be read.
const NOTHING_READ: &str = "Nada foi alterado no acervo.";

pub use crate::cli_output::Place;

/// The command: creates the `--saida` file (before the library is opened,
/// never in a folder of the Ponte), reads the library without writing and
/// writes the answer to the file; the standard output gets one line that
/// says where it went and how much it holds (never the content). On failure
/// the file gets `{"ok":false,"motivo":"...","erro":"..."}` and the error is
/// returned.
pub fn execute(options: &CliOptions, place: &Place, stdout: &mut dyn Write) -> Result<()> {
    let mut output = crate::cli_output::create(&options.output, &place.refused(), NOTHING_READ)?;
    let db = crate::paths::db_path_in(place.data_dir);
    let outcome = (|| -> Result<Value> {
        if !db.is_file() {
            return Err(crate::cli_output::refusal(
                "sem_acervo",
                "Ainda não há acervo neste computador (abra o Ponte uma vez); não há o que exportar.",
            ));
        }
        check_schema(&db)?;
        let store =
            Store::open_read_only(&db).map_err(|e| crate::cli_output::friendly(e, NOTHING_READ))?;
        let mut answer =
            export(&store, options).map_err(|e| crate::cli_output::friendly(e, NOTHING_READ))?;
        answer["library"] = json!(crate::paths::readable(&db).display().to_string());
        answer["library_notice"] = json!(place.notice);
        answer["output_private"] = json!(output.private);
        Ok(answer)
    })();
    match outcome {
        Ok(answer) => {
            let text = serde_json::to_string(&answer)?;
            if let Err(error) = output.write_all(text.as_bytes()) {
                bail!(
                    "O estado não pôde ser gravado em {}: {error}. {NOTHING_READ} Pode ter ficado um arquivo incompleto nesse caminho; apague-o antes de reutilizar o nome.",
                    output.path
                );
            }
            let tasks = answer["documents"]
                .as_array()
                .map(|d| {
                    d.iter()
                        .map(|d| d["tasks"].as_array().map_or(0, Vec::len))
                        .sum::<usize>()
                })
                .unwrap_or(0)
                + answer["tasks_without_document"]
                    .as_array()
                    .map_or(0, Vec::len);
            // A console that is not there (the release build) is no failure.
            let _ = writeln!(
                stdout,
                "{}",
                json!({
                    "ok": true,
                    "saida": output.path,
                    "documents": answer["documents"].as_array().map_or(0, Vec::len),
                    "tasks": tasks,
                    "problems": answer["problems"].as_array().map_or(0, Vec::len),
                })
            );
            Ok(())
        }
        Err(error) => {
            output.write_error(&error);
            Err(error)
        }
    }
}

/// A library this build reads as it is: schema 21 (left there by an
/// update that could not be done yet) or 22. Older: the window updates it;
/// newer: this Ponte must be updated.
fn check_schema(db: &Path) -> Result<()> {
    let version: i64 =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .and_then(|conn| {
                conn.busy_timeout(std::time::Duration::from_secs(5))?;
                conn.pragma_query_value(None, "user_version", |r| r.get(0))
            })
            .map_err(|e| crate::cli_output::friendly(e.into(), NOTHING_READ))?;
    if version > crate::storage::LIBRARY_SCHEMA {
        return Err(crate::cli_output::refusal(
            "versao_do_acervo",
            format!("Este acervo foi gravado por uma versão mais nova do Ponte; atualize o Ponte deste computador antes de exportar. {NOTHING_READ}"),
        ));
    }
    if version < crate::storage::PRE_LIBRARY_SCHEMA {
        return Err(crate::cli_output::refusal(
            "versao_do_acervo",
            format!("O acervo é de uma versão anterior do Ponte; abra o Ponte uma vez para atualizá-lo antes de exportar. {NOTHING_READ}"),
        ));
    }
    Ok(())
}

/// `ponteproj.exe --export-state ...` (the arguments after the command).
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

// ---------------------------------------------------------------------------
// The reading
// ---------------------------------------------------------------------------

/// The whole answer, read in one read transaction.
pub fn export(store: &Store, options: &CliOptions) -> Result<Value> {
    // The SQL functions the reads of the window use (the order of the
    // notes and analyses); registering them writes nothing.
    crate::idents::register_functions(&store.conn)?;
    store
        .conn
        .execute_batch("BEGIN DEFERRED")
        .context("Não foi possível começar a leitura do acervo.")?;
    let answer = Reader::new(store, options).and_then(|r| r.answer(&options.filter));
    // A read transaction: ending it writes nothing.
    let _ = store.conn.execute_batch("COMMIT");
    answer
}

/// Whether the `ident` of the records stays what it is now across the next
/// exchanges: the library has identities (schema 22) and they are the ones
/// the team shares. A shared folder shares them once it holds the file of
/// format 9 at the level of this build (in format 8, and in the exchange
/// that moves the folder to 9, they are drawn again); a computer connected
/// to a main computer, once it has exchanged with it. The digests never
/// depend on it.
fn idents_stable(store: &Store) -> Result<bool> {
    let version: i64 = store
        .conn
        .pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < crate::storage::IDENTITIES_SCHEMA || !crate::idents::has_idents(&store.conn)? {
        return Ok(false);
    }
    let config = store.load_intranet_config()?;
    Ok(match config.mode {
        crate::intranet::IntranetMode::Local | crate::intranet::IntranetMode::Host => true,
        crate::intranet::IntranetMode::Client => config.synced_revision > 0,
        crate::intranet::IntranetMode::SharedFolder => {
            config.synced_level >= crate::sharedfolder::PROOF_LEVEL
        }
    })
}

/// A task row as stored, before it is shaped.
struct TaskRow {
    task: Task,
    trashed: bool,
}

/// What the record of a task is, for the digest and the answer.
struct RecordKey {
    /// The record's reference on every device ([`content_digest::record_reference`]).
    reference: Option<String>,
    /// Its creation's request id.
    creation: Option<String>,
}

struct Reader<'a> {
    store: &'a Store,
    with_text: bool,
    /// A document is answered with its tasks (not for [`document_now`]).
    with_tasks: bool,
    /// Each item is answered with its files (not for [`task_now`] and
    /// [`document_now`], which only compare digests).
    with_files: bool,
    /// Every task row number with its uid (for parents and dependencies).
    uids: HashMap<i64, String>,
    /// How many rows hold each uid.
    uid_rows: HashMap<String, usize>,
    trashed_tasks: BTreeSet<i64>,
    trashed_documents: BTreeSet<i64>,
    /// Records whose creation still waits in this computer's queue.
    provisional: BTreeSet<i64>,
    category_names: BTreeMap<String, String>,
    project_names: BTreeMap<String, String>,
    records: std::cell::RefCell<HashMap<i64, std::rc::Rc<RecordKey>>>,
    /// Rows that could not be read, said in words (they are left out).
    problems: std::cell::RefCell<Vec<String>>,
}

impl<'a> Reader<'a> {
    fn new(store: &'a Store, options: &CliOptions) -> Result<Self> {
        let rows: Vec<(i64, String)> = store
            .conn
            .prepare("SELECT id,uid FROM tasks")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut uid_rows: HashMap<String, usize> = HashMap::new();
        for (_, uid) in &rows {
            if !uid.is_empty() {
                *uid_rows.entry(uid.clone()).or_default() += 1;
            }
        }
        let mut trashed_tasks = BTreeSet::new();
        let mut trashed_documents = BTreeSet::new();
        let trash: Vec<(String, i64)> = store
            .conn
            .prepare("SELECT kind,item_id FROM trash WHERE kind IN ('task','document')")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (kind, id) in trash {
            if kind == "task" {
                trashed_tasks.insert(id);
            } else {
                trashed_documents.insert(id);
            }
        }
        Ok(Self {
            store,
            with_text: options.with_text,
            with_tasks: true,
            with_files: true,
            uids: rows.into_iter().collect(),
            uid_rows,
            trashed_tasks,
            trashed_documents,
            provisional: store.provisional_documents()?,
            category_names: store
                .list_categories()?
                .into_iter()
                .map(|c| (c.uid, c.name))
                .collect(),
            project_names: store
                .list_projects()?
                .into_iter()
                .map(|p| (p.uid, p.name))
                .collect(),
            records: Default::default(),
            problems: Default::default(),
        })
    }

    fn answer(&self, filter: &Filter) -> Result<Value> {
        let mut project = Value::Null;
        // Under --projeto, only the project's tasks are answered.
        let mut only_project: Option<String> = None;
        let (documents, loose): (Vec<i64>, Vec<TaskRow>) = match filter {
            Filter::All => (
                self.store.document_ids()?,
                self.task_rows("document_id IS NULL", &[])?,
            ),
            Filter::Search(term) => (
                self.store
                    .list_documents(term)?
                    .into_iter()
                    .map(|d| d.id)
                    .collect(),
                Vec::new(),
            ),
            Filter::Number(number) => (self.documents_by_number(number)?, Vec::new()),
            Filter::Request(request) => self.request(request)?,
            Filter::Project(name) => {
                let found = self.project(name)?;
                let rows: Vec<TaskRow> = self
                    .task_rows("1", &[])?
                    .into_iter()
                    .filter(|row| row.task.project_uid == found.uid)
                    .collect();
                let mut documents: Vec<i64> = Vec::new();
                let mut loose = Vec::new();
                for row in rows {
                    match row.task.document_id {
                        Some(id) => {
                            if !documents.contains(&id) {
                                documents.push(id);
                            }
                        }
                        None => loose.push(row),
                    }
                }
                project = json!({
                    "uid": found.uid,
                    "name": found.name,
                    "status": found.status,
                    "version": self.store.project_version(&found.uid)?,
                });
                only_project = Some(found.uid);
                (documents, loose)
            }
        };
        let mut shaped = Vec::with_capacity(documents.len());
        for id in documents {
            if let Some(document) = self.document(id, only_project.as_deref())? {
                shaped.push(document);
            }
        }
        let loose: Vec<Value> = loose
            .iter()
            .map(|row| self.task(row))
            .collect::<Result<_>>()?;
        let any_provisional = shaped.iter().any(|d| d["provisional"] == json!(true));
        let mode = self.store.load_intranet_config()?.mode;
        Ok(json!({
            "ok": true,
            "format": FORMAT,
            "digest_version": content_digest::VERSION,
            "content_in_clear": true,
            "aviso": CLEAR_TEXT_NOTICE,
            "aviso_provisorio": any_provisional.then_some(PROVISIONAL_NOTICE),
            "ponte_version": env!("CARGO_PKG_VERSION"),
            "generated_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "filter": filter_json(filter),
            "with_text": self.with_text,
            "ids_provisional": mode != crate::intranet::IntranetMode::Local,
            "idents_stable": idents_stable(self.store)?,
            "project": project,
            "documents": shaped,
            "tasks_without_document": loose,
            "problems": *self.problems.borrow(),
        }))
    }

    /// The tasks of the rows `condition` selects (an SQL condition over
    /// `tasks`, with `params`), in the order they were created, as the
    /// screens read them: categories and project that no longer exist are
    /// not shown. A row that cannot be read is left out and named in
    /// `problems`.
    fn task_rows(&self, condition: &str, params: &[&dyn rusqlite::ToSql]) -> Result<Vec<TaskRow>> {
        let rows: Vec<(i64, Option<i64>, String, Vec<u8>)> = self
            .store
            .conn
            .prepare(&format!(
                "SELECT id,document_id,uid,payload FROM tasks WHERE {condition} ORDER BY id"
            ))?
            .query_map(params, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, document_id, uid, blob) in rows {
            let decoded = crate::protection::unseal(&blob)
                .and_then(|plain| Ok(serde_json::from_slice::<Task>(&plain)?));
            let mut task = match decoded {
                Ok(task) => task,
                Err(error) => {
                    self.problems.borrow_mut().push(format!(
                        "A tarefa de uid {uid} não pôde ser lida e ficou de fora ({error})."
                    ));
                    continue;
                }
            };
            task.id = id;
            task.document_id = document_id;
            task.categories = self.store.known_categories_of(&task.categories)?;
            task.project_uid = self.store.known_project_of(&task.project_uid)?;
            let trashed = self.trashed_tasks.contains(&id)
                || document_id.is_some_and(|d| self.trashed_documents.contains(&d));
            out.push(TaskRow { task, trashed });
        }
        Ok(out)
    }

    /// The creation of the record `id` ([`Store::record_creation`]) and its
    /// reference on every device.
    fn record_key(&self, id: i64) -> Result<std::rc::Rc<RecordKey>> {
        if let Some(found) = self.records.borrow().get(&id) {
            return Ok(found.clone());
        }
        let creation = self.store.record_creation(id)?;
        let latest: Option<Vec<u8>> = self
            .store
            .conn
            .query_row(
                "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id AND c.document_id=d.id WHERE d.id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let reference = latest
            .and_then(|blob| crate::protection::unseal(&blob).ok())
            .and_then(|plain| serde_json::from_slice::<Capture>(&plain).ok())
            .and_then(|capture| content_digest::record_reference(&capture, creation.as_deref()));
        let key = std::rc::Rc::new(RecordKey {
            reference,
            creation,
        });
        self.records.borrow_mut().insert(id, key.clone());
        Ok(key)
    }

    fn uid_of(&self, id: i64) -> Option<String> {
        self.uids.get(&id).filter(|uid| !uid.is_empty()).cloned()
    }

    fn task(&self, row: &TaskRow) -> Result<Value> {
        let task = &row.task;
        let document = task.document_id.map(|id| self.record_key(id)).transpose()?;
        let uid_of = |id: i64| self.uid_of(id);
        let name_of = |names: &BTreeMap<String, String>, uid: &str| {
            names.get(uid).cloned().unwrap_or_default()
        };
        // A record that nothing stable names gives no digest (never one
        // built on a row number).
        let digest = match &document {
            Some(key) => key
                .reference
                .as_deref()
                .and_then(|r| content_digest::task_sha256(task, Some(r), &uid_of)),
            None => content_digest::task_sha256(task, None, &uid_of),
        };
        // The automatic triage of a record whose creation still waits in the
        // queue is made again where the creation is replayed: its uid here
        // does not survive the next exchange.
        let uid_provisional = task.action == "triar"
            && task
                .document_id
                .is_some_and(|d| self.provisional.contains(&d));
        let mut out = json!({
            "uid": task.uid,
            "uid_provisional": uid_provisional,
            "title": task.title,
            "action": task.action,
            "status": task.status,
            "priority": task.priority,
            "due_date": task.due_date,
            "scheduled_start": task.scheduled_start,
            "scheduled_end": task.scheduled_end,
            "estimate_minutes": task.estimate_minutes,
            "reminder_offsets_minutes": task.reminder_offsets_minutes,
            "reminder_date": task.reminder_date,
            "due_source": task.due_source,
            "assignee": task.assignee,
            "project": name_of(&self.project_names, &task.project_uid),
            "project_uid": task.project_uid,
            "categories": task.categories.iter().map(|c| name_of(&self.category_names, c)).collect::<Vec<_>>(),
            "category_uids": task.categories,
            "checklist": task.checklist,
            "notes": task.notes,
            "outcome": task.outcome,
            "proposal_id": task.proposal_id,
            "document_reference": document.as_ref().and_then(|k| k.reference.clone()),
            "parent_uid": task.parent_task_id.map(uid_of),
            "dependencies": task.dependencies.iter().map(|id| uid_of(*id)).collect::<Vec<_>>(),
            "version": self.store.item_version("task", task.id)?.version,
            "completed_at": task.completed_at,
            "state": state(row.trashed),
            "uid_repeated": self.uid_rows.get(&task.uid).copied().unwrap_or(0) > 1,
            "content_sha256": digest,
        });
        if self.with_files {
            out["attachments"] = self.attachments(crate::attachments::Owner::Task(task.id))?;
        }
        Ok(out)
    }

    /// The files attached to `owner`, oldest first, those in the Lixeira
    /// too (`state`): name, SHA-256, size and description. Never part of a
    /// digest (attaching a file changes neither the version nor the
    /// `content_sha256` of the item).
    fn attachments(&self, owner: crate::attachments::Owner) -> Result<Value> {
        Ok(Value::Array(
            crate::attachments::metas_including_trash(&self.store.conn, owner)?
                .into_iter()
                .map(|(meta, trashed)| {
                    json!({
                        "name": meta.name,
                        "sha256": meta.sha256,
                        "size": meta.size,
                        "description": meta.description,
                        "state": state(trashed),
                    })
                })
                .collect(),
        ))
    }

    /// The document `id` with its tasks (only those of `project`, when
    /// given); `None` when it has no version (a row left without content) or
    /// cannot be read (named in `problems`).
    fn document(&self, id: i64, project: Option<&str>) -> Result<Option<Value>> {
        let blob: Option<Vec<u8>> = self
            .store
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
        let capture: Capture = match crate::protection::unseal(&blob)
            .and_then(|plain| Ok(serde_json::from_slice::<Capture>(&plain)?))
        {
            Ok(capture) => capture,
            Err(error) => {
                self.problems.borrow_mut().push(format!(
                    "Um documento (número local {id}) não pôde ser lido e ficou de fora, com as tarefas dele ({error})."
                ));
                return Ok(None);
            }
        };
        let key = self.record_key(id)?;
        let tasks: Vec<Value> = if self.with_tasks {
            self.task_rows("document_id=?1", &[&id])?
                .iter()
                .filter(|row| project.is_none_or(|p| row.task.project_uid == p))
                .map(|row| self.task(row))
                .collect::<Result<_>>()?
        } else {
            Vec::new()
        };
        let meta = |key: &str| capture.metadata.get(key).cloned().unwrap_or_default();
        let manual = capture.is_manual();
        let mut out = json!({
            "number": capture.document_number,
            "provisional": self.provisional.contains(&id),
            "request_id": key.creation,
            "reference": key.reference,
            "ident": crate::idents::ident_of(&self.store.conn, "document", id)?,
            "title": capture.title,
            "type": if manual { meta("manual_kind") } else { String::new() },
            "type_label": meta("document_type"),
            "manual": manual,
            "version": self.store.item_version("document", id)?.version,
            "state": state(self.trashed_documents.contains(&id)),
            "text_sha256": content_digest::text_sha256(&capture.text),
            "content_sha256": content_digest::record_sha256(&capture),
        });
        if self.with_text {
            out["text"] = json!(capture.text);
        }
        if self.with_files {
            out["attachments"] = self.attachments(crate::attachments::Owner::Document(id))?;
        }
        out["tasks"] = json!(tasks);
        Ok(Some(out))
    }

    /// The document with this number now, or that had it here before a
    /// synchronisation renumbered it (spaces and case aside).
    fn documents_by_number(&self, number: &str) -> Result<Vec<i64>> {
        let wanted: String = number.split_whitespace().collect::<String>().to_uppercase();
        let mut out = Vec::new();
        if let Some((id, _)) = self.store.document_by_number_any(&wanted)? {
            out.push(id);
        }
        for (id, numbers) in self.store.old_numbers_by_document()? {
            let same = numbers
                .iter()
                .any(|n| n.split_whitespace().collect::<String>().to_uppercase() == wanted);
            if same && !out.contains(&id) {
                out.push(id);
            }
        }
        Ok(out)
    }

    /// What a plan created: its record (through `requests`, which travels
    /// with the library) and the documents of its tasks (their uids derive
    /// from the request id, so a plan on an existing document is found
    /// too). A task of the plan without document is answered on its own.
    fn request(&self, request: &str) -> Result<(Vec<i64>, Vec<TaskRow>)> {
        let mut documents: Vec<i64> = self
            .store
            .conn
            .prepare("SELECT document_id FROM requests WHERE request_id=?1 ORDER BY capture_id")?
            .query_map([request], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        documents.dedup();
        let uids: Vec<String> = (0..crate::plan_import::MAX_TASKS)
            .map(|index| crate::plan_import::uid(request, index))
            .collect();
        let marks = vec!["?"; uids.len()].join(",");
        let params: Vec<&dyn rusqlite::ToSql> =
            uids.iter().map(|u| u as &dyn rusqlite::ToSql).collect();
        let mut loose = Vec::new();
        for row in self.task_rows(&format!("uid IN ({marks})"), &params)? {
            match row.task.document_id {
                Some(id) => {
                    if !documents.contains(&id) {
                        documents.push(id);
                    }
                }
                None => loose.push(row),
            }
        }
        Ok((documents, loose))
    }

    /// The project by uid or by name (accents and case ignored, archived
    /// ones too: reading changes nothing).
    fn project(&self, wanted: &str) -> Result<crate::projects::Project> {
        let projects = self.store.list_projects()?;
        let uid = wanted.to_lowercase();
        if let Some(found) = projects.iter().find(|p| p.uid == uid) {
            return Ok(found.clone());
        }
        let key = crate::labels::fold(wanted);
        let same: Vec<&crate::projects::Project> = projects
            .iter()
            .filter(|p| crate::labels::fold(&p.name) == key)
            .collect();
        match same.as_slice() {
            [one] => Ok((*one).clone()),
            [] => bail!(
                "--projeto: projeto desconhecido \"{wanted}\" (a busca ignora acentos e maiúsculas); confira o nome na lista do Ponte ou informe o uid."
            ),
            many => bail!(
                "--projeto: {} projetos se chamam \"{wanted}\"; informe o uid do escolhido ({}).",
                many.len(),
                many.iter().map(|p| p.uid.as_str()).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// What `--export-state` answers now for the task of row `id` (its
/// `version`, `content_sha256`, `state`, `uid_repeated`...), by the same
/// code; `None` when the row is not there or cannot be read. For
/// `--revise-plan`, which compares what it read with what is saved now.
pub(crate) fn task_now(store: &Store, id: i64) -> Result<Option<Value>> {
    let mut reader = Reader::new(store, &everything())?;
    reader.with_files = false;
    let rows = reader.task_rows("id=?1", &[&id])?;
    rows.first().map(|row| reader.task(row)).transpose()
}

/// The same for the record of row `id`, without its tasks.
pub(crate) fn document_now(store: &Store, id: i64) -> Result<Option<Value>> {
    let mut reader = Reader::new(store, &everything())?;
    reader.with_tasks = false;
    reader.with_files = false;
    reader.document(id, None)
}

fn everything() -> CliOptions {
    CliOptions {
        filter: Filter::All,
        with_text: false,
        output: String::new(),
    }
}

fn state(trashed: bool) -> &'static str {
    if trashed {
        "trashed"
    } else {
        "present"
    }
}

fn filter_json(filter: &Filter) -> Value {
    let (kind, value) = match filter {
        Filter::All => ("all", None),
        Filter::Request(v) => ("request", Some(v)),
        Filter::Number(v) => ("number", Some(v)),
        Filter::Project(v) => ("project", Some(v)),
        Filter::Search(v) => ("search", Some(v)),
    };
    json!({"kind": kind, "value": value})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trash::{Kind, Target};

    const FIXTURE: &str = include_str!("../tests/fixtures/import-plan-exemplo.json");
    const REQUEST: &str = "47f3f62f-404c-4931-ae04-bc7eb1108c07";

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }
    fn parse_error(list: &[&str]) -> String {
        parse_cli(&args(list)).unwrap_err().to_string()
    }
    /// A library with the example plan applied: its record and two tasks.
    fn library() -> (tempfile::TempDir, std::path::PathBuf, Store) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("dados").join("acervo.sqlite3");
        let mut store = Store::open(&db).unwrap();
        let plan: crate::plan_import::Plan = serde_json::from_str(FIXTURE).unwrap();
        store.import_plan(&plan, false).unwrap();
        (dir, db, store)
    }
    fn options(filter: Filter) -> CliOptions {
        CliOptions {
            filter,
            with_text: false,
            output: String::new(),
        }
    }
    fn read(db: &Path, filter: Filter) -> Value {
        export(&Store::open_read_only(db).unwrap(), &options(filter)).unwrap()
    }
    fn plan_task(answer: &Value, index: usize) -> Value {
        let uid = crate::plan_import::uid(REQUEST, index);
        answer["documents"][0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["uid"] == json!(uid))
            .expect("the task of the plan")
            .clone()
    }
    fn file_hash(path: &Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    #[test]
    fn the_options_are_checked_and_named() {
        let upper = REQUEST.to_uppercase();
        let full = parse_cli(&args(&[
            "--com-texto",
            "--pedido",
            &upper,
            "--saida",
            "e.json",
        ]))
        .unwrap();
        assert_eq!(full.filter, Filter::Request(REQUEST.into()));
        assert!(full.with_text);
        assert_eq!(full.output, "e.json");
        assert_eq!(
            parse_cli(&args(&["--saida", "e.json"])).unwrap().filter,
            Filter::All
        );
        assert_eq!(
            parse_cli(&args(&[
                "--documento",
                "manual-2026/0008",
                "--saida",
                "e.json"
            ]))
            .unwrap()
            .filter,
            Filter::Number("manual-2026/0008".into())
        );
        let cases: [(&[&str], &str); 11] = [
            (
                &["--saida", "e.json", "--todos"],
                "Opção desconhecida: --todos",
            ),
            (
                &["--pedido", REQUEST, "--busca", "x", "--saida", "e.json"],
                "Informe um só filtro",
            ),
            (
                &["--busca", "x", "--busca", "y", "--saida", "e.json"],
                "--busca foi informado duas vezes",
            ),
            (
                &["--projeto", "--saida", "e.json"],
                "Informe o valor depois de --projeto",
            ),
            (
                &["--documento", " ", "--saida", "e.json"],
                "Informe o valor depois de --documento",
            ),
            (
                &["--pedido", "123", "--saida", "e.json"],
                "--pedido: informe o request_id",
            ),
            (&["--busca", "x"], "Informe --saida"),
            (&["--saida"], "Informe o arquivo depois de --saida"),
            (
                &["--saida", "a.json", "--saida", "b.json"],
                "--saida foi informado duas vezes",
            ),
            (
                &["estado.json", "--saida", "e.json"],
                "Argumento inesperado: estado.json",
            ),
            (
                &["--com-texto", "--com-texto", "--saida", "e.json"],
                "--com-texto foi informado duas vezes",
            ),
        ];
        for (list, expected) in cases {
            let error = parse_error(list);
            assert!(error.contains(expected), "{list:?}: {error}");
            assert!(
                error.contains("Uso: --export-state") || expected.starts_with("--pedido"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_request_gives_its_record_and_tasks_with_identities_versions_and_digests() {
        let (_dir, db, store) = library();
        drop(store);
        let answer = read(&db, Filter::Request(REQUEST.into()));
        assert_eq!(answer["ok"], json!(true));
        assert_eq!(answer["content_in_clear"], json!(true));
        assert_eq!(answer["aviso"], json!(CLEAR_TEXT_NOTICE));
        assert_eq!(answer["format"], json!(FORMAT));
        let documents = answer["documents"].as_array().unwrap();
        assert_eq!(documents.len(), 1);
        let record = &documents[0];
        assert!(record["number"].as_str().unwrap().starts_with("EMAIL-"));
        assert_eq!(record["request_id"], json!(REQUEST));
        assert_eq!(record["ident"].as_str().unwrap().len(), 32, "{record}");
        assert_eq!(record["title"], json!("Solicitação de informações"));
        assert_eq!(record["type"], json!("email"));
        assert_eq!(record["manual"], json!(true));
        assert_eq!(record["state"], json!("present"));
        assert!(record["version"].as_i64().unwrap() >= 1);
        assert_eq!(
            record["text_sha256"],
            json!(content_digest::text_sha256(
                "Verificar os dados recebidos e preparar a resposta."
            ))
        );
        assert_eq!(record["content_sha256"].as_str().unwrap().len(), 64);
        assert!(
            record.get("text").is_none(),
            "the text only with --com-texto"
        );
        let first = plan_task(&answer, 0);
        assert_eq!(first["title"], json!("Examinar a solicitação"));
        assert_eq!(first["action"], json!("examinar"));
        assert_eq!(first["priority"], json!("alta"));
        assert_eq!(first["due_date"], json!("2026-12-01"));
        assert_eq!(first["assignee"], json!("Equipe"));
        assert_eq!(
            first["checklist"],
            json!([[false, "Conferir os documentos"]])
        );
        assert_eq!(first["state"], json!("present"));
        assert_eq!(first["completed_at"], Value::Null);
        assert_eq!(first["uid_repeated"], json!(false));
        assert!(first["version"].as_i64().unwrap() >= 1);
        assert_eq!(first["content_sha256"].as_str().unwrap().len(), 64);
        // The automatic triage, concluded by the plan, is there too.
        let triage = documents[0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["action"] == json!("triar"))
            .expect("the triage of the record");
        assert_eq!(triage["status"], json!("concluida"));
        assert!(triage["completed_at"].is_string());
        // Nothing else of the library is answered.
        assert_eq!(answer["tasks_without_document"], json!([]));
        assert_eq!(
            answer["filter"],
            json!({"kind": "request", "value": REQUEST})
        );
        // An unknown request finds nothing, and says so by an empty answer.
        let none = read(&db, Filter::Request(uuid::Uuid::new_v4().to_string()));
        assert_eq!(none["documents"], json!([]));
    }

    #[test]
    fn the_digest_stays_when_only_the_version_moved_and_changes_with_the_content() {
        let (_dir, db, mut store) = library();
        let id = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.uid == crate::plan_import::uid(REQUEST, 1))
            .unwrap()
            .id;
        let before = plan_task(&read(&db, Filter::Request(REQUEST.into())), 1);
        // A rewrite that changes nothing (a replay): a new version, the same content.
        let tx = store.conn.transaction().unwrap();
        crate::intranet::record_mutation(&tx, "Teste", "task", id, None, "teste", None, "")
            .unwrap();
        tx.commit().unwrap();
        let bumped = plan_task(&read(&db, Filter::Request(REQUEST.into())), 1);
        assert!(bumped["version"].as_i64() > before["version"].as_i64());
        assert_eq!(bumped["content_sha256"], before["content_sha256"]);
        // Concluded on the phone: another content, its moment, its state.
        store.complete_task(id).unwrap();
        let done = plan_task(&read(&db, Filter::Request(REQUEST.into())), 1);
        assert_ne!(done["content_sha256"], before["content_sha256"]);
        assert_eq!(done["status"], json!("concluida"));
        assert!(done["completed_at"].is_string());
        // In the Lixeira: still answered, as such.
        store
            .trash_item(Target {
                kind: Kind::Task,
                id,
            })
            .unwrap();
        let trashed = plan_task(&read(&db, Filter::Request(REQUEST.into())), 1);
        assert_eq!(trashed["state"], json!("trashed"));
    }

    #[test]
    fn the_export_never_writes_to_the_library_and_the_text_comes_only_when_asked() {
        let (dir, db, store) = library();
        drop(store);
        let wal = db.with_file_name("acervo.sqlite3-wal");
        let before = (file_hash(&db), file_hash(&wal));
        let out = dir.path().join("estado.json");
        let options = CliOptions {
            filter: Filter::All,
            with_text: true,
            output: out.display().to_string(),
        };
        let mut stdout = Vec::new();
        execute(&options, &Place::folder(db.parent().unwrap()), &mut stdout).unwrap();
        // The file of the library is byte for byte the same; SQLite may
        // leave its (empty) log beside a library that had none, which
        // carries nothing.
        let after = (file_hash(&db), file_hash(&wal));
        assert!(before.0 == after.0, "the library is only read");
        assert!(
            before.1 == after.1 || (before.1.is_none() && after.1 == Some(Vec::new())),
            "the log of the library is not written"
        );
        let answer: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        // The standard output says where the answer went, never what it holds.
        let line: Value = serde_json::from_slice(stdout.trim_ascii()).unwrap();
        assert_eq!(
            line,
            json!({"ok": true, "saida": out.display().to_string(), "documents": 1, "tasks": 3, "problems": 0})
        );
        assert!(!String::from_utf8_lossy(&stdout).contains("Verificar os dados"));
        assert_eq!(answer["output_private"], json!(true));
        assert_eq!(answer["documents"].as_array().unwrap().len(), 1);
        assert_eq!(
            answer["documents"][0]["text"],
            json!("Verificar os dados recebidos e preparar a resposta.")
        );
        assert_eq!(answer["library_notice"], Value::Null);
        // The same file is never overwritten.
        let error = execute(
            &options,
            &Place::folder(db.parent().unwrap()),
            &mut Vec::new(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("já existe"), "{error}");
        // Never in the folder of the library.
        let inside = CliOptions {
            output: db.with_file_name("estado.json").display().to_string(),
            ..options.clone()
        };
        let error = execute(
            &inside,
            &Place::folder(db.parent().unwrap()),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(crate::cli_output::motivo_of(&error), "saida_invalida");
        assert!(!db.with_file_name("estado.json").exists());
        assert_eq!(
            serde_json::from_slice::<Value>(&std::fs::read(&out).unwrap()).unwrap(),
            answer
        );
    }

    #[test]
    fn with_the_window_open_the_export_reads_its_last_save_and_writes_nothing() {
        // The writer stays open, as the window does: what it saved is in the log.
        let (_dir, db, mut store) = library();
        let id = store.list_documents("").unwrap()[0].id;
        store.save_note(id, "Nota salva pela janela").unwrap();
        let wal = db.with_file_name("acervo.sqlite3-wal");
        let before = (file_hash(&db), file_hash(&wal));
        assert!(before.1.as_ref().is_some_and(|w| !w.is_empty()));
        let answer = read(&db, Filter::All);
        assert_eq!(answer["documents"].as_array().unwrap().len(), 1);
        assert!(
            before == (file_hash(&db), file_hash(&wal)),
            "nothing written"
        );
        // A write through the reading connection is refused by SQLite itself.
        let reader = Store::open_read_only(&db).unwrap();
        assert!(reader.conn.execute("CREATE TABLE escrita(a)", []).is_err());
        drop(store);
    }

    #[test]
    fn the_output_is_created_before_the_library_is_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("estado.json");
        let options = CliOptions {
            filter: Filter::All,
            with_text: false,
            output: out.display().to_string(),
        };
        let data = dir.path().join("dados");
        let db = data.join("acervo.sqlite3");
        let error = execute(&options, &Place::folder(&data), &mut Vec::new())
            .unwrap_err()
            .to_string();
        assert!(error.contains("Ainda não há acervo"), "{error}");
        assert!(
            !db.exists(),
            "nothing is created where the library would be"
        );
        let answer: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(answer["ok"], json!(false));
        assert!(answer["erro"]
            .as_str()
            .unwrap()
            .contains("Ainda não há acervo"));
    }

    #[test]
    fn number_project_search_and_everything_find_what_the_screens_find() {
        let (_dir, db, mut store) = library();
        let project = store
            .save_project(&crate::projects::Project::new("Fornecedor Ábaco"))
            .unwrap();
        let mut loose = Task::standalone();
        loose.title = "Ligar para o fornecedor".into();
        loose.action = "acompanhar".into();
        loose.project_uid = project.uid.clone();
        store.save_task(&loose).unwrap();
        let mut in_record = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.uid == crate::plan_import::uid(REQUEST, 0))
            .unwrap();
        in_record.project_uid = project.uid.clone();
        store.save_task(&in_record).unwrap();
        let number = read(&db, Filter::Request(REQUEST.into()))["documents"][0]["number"]
            .as_str()
            .unwrap()
            .to_owned();
        drop(store);

        let by_number = read(&db, Filter::Number(format!(" {} ", number.to_lowercase())));
        assert_eq!(by_number["documents"][0]["number"], json!(number));
        assert_eq!(
            read(&db, Filter::Number("MANUAL-1999/0001".into()))["documents"],
            json!([])
        );

        let by_project = read(&db, Filter::Project("fornecedor abaco".into()));
        assert_eq!(by_project["project"]["uid"], json!(project.uid));
        assert_eq!(by_project["project"]["name"], json!("Fornecedor Ábaco"));
        assert_eq!(by_project["documents"].as_array().unwrap().len(), 1);
        // Only the project's tasks, not the other tasks of its record.
        assert_eq!(
            by_project["documents"][0]["tasks"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "{by_project}"
        );
        assert_eq!(
            plan_task(&by_project, 0)["project"],
            json!("Fornecedor Ábaco")
        );
        assert_eq!(plan_task(&by_project, 0)["project_uid"], json!(project.uid));
        assert_eq!(
            by_project["tasks_without_document"][0]["title"],
            json!("Ligar para o fornecedor")
        );
        assert_eq!(
            by_project["tasks_without_document"][0]["project"],
            json!("Fornecedor Ábaco")
        );
        let unknown = export(
            &Store::open_read_only(&db).unwrap(),
            &options(Filter::Project("Outro".into())),
        )
        .unwrap_err()
        .to_string();
        assert!(
            unknown.contains("projeto desconhecido \"Outro\""),
            "{unknown}"
        );

        let found = read(&db, Filter::Search("solicitação".into()));
        assert_eq!(found["documents"].as_array().unwrap().len(), 1);
        assert_eq!(
            read(&db, Filter::Search("inexistente-xyz".into()))["documents"],
            json!([])
        );

        let all = read(&db, Filter::All);
        assert_eq!(all["documents"].as_array().unwrap().len(), 1);
        assert_eq!(all["tasks_without_document"].as_array().unwrap().len(), 1);
        assert_eq!(all["ids_provisional"], json!(false));
    }

    #[test]
    fn a_record_in_the_lixeira_is_found_by_its_request_as_such() {
        let (_dir, db, mut store) = library();
        let id = store.list_documents("").unwrap()[0].id;
        store
            .trash_item(Target {
                kind: Kind::Document,
                id,
            })
            .unwrap();
        drop(store);
        let answer = read(&db, Filter::Request(REQUEST.into()));
        let record = &answer["documents"][0];
        assert_eq!(record["state"], json!("trashed"));
        assert!(record["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["state"] == json!("trashed")));
        // Out of the Lixeira only: the whole library leaves it out.
        assert_eq!(read(&db, Filter::All)["documents"], json!([]));
    }

    // ---- across devices -------------------------------------------------------

    const KEY: &str = "senha-de-teste-123";

    fn folder_library(dir: &Path, name: &str, file: &Path) -> (std::path::PathBuf, Store) {
        let db = dir.join(name).join("acervo.sqlite3");
        let mut store = Store::open(&db).unwrap();
        store
            .save_intranet_config(&crate::intranet::IntranetConfig {
                mode: crate::intranet::IntranetMode::SharedFolder,
                member_name: name.into(),
                folder_files: vec![file.display().to_string()],
                folder_key: KEY.into(),
                ..crate::intranet::IntranetConfig::default()
            })
            .unwrap();
        (db, store)
    }
    fn sync(store: &mut Store) {
        let cfg = store.load_intranet_config().unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap();
    }
    /// The plan's tasks by uid: (uid_provisional, content_sha256).
    fn plan_digests(answer: &Value) -> Vec<(String, Value)> {
        (0..2)
            .map(|i| {
                let task = plan_task(answer, i);
                (
                    task["uid"].as_str().unwrap().to_owned(),
                    task["content_sha256"].clone(),
                )
            })
            .collect()
    }

    /// The digests and the record's reference are the same on both
    /// computers and before and after every exchange, in format 8, across
    /// the promotion to format 9 and in format 9; `idents_stable` says when
    /// the `ident` may still change.
    fn across_devices(promote: bool) {
        crate::idents::hooks::PROMOTION.with(|c| c.set(promote));
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().join("Drive");
        std::fs::create_dir_all(&drive).unwrap();
        let file = drive.join("ponte-sync.ponte");
        let (db_a, mut a) = folder_library(dir.path(), "a", &file);
        let plan: crate::plan_import::Plan = serde_json::from_str(FIXTURE).unwrap();
        a.import_plan(&plan, false).unwrap();
        let before = read(&db_a, Filter::Request(REQUEST.into()));
        let record = before["documents"][0].clone();
        assert_eq!(record["provisional"], json!(true), "{record}");
        assert_eq!(before["idents_stable"], json!(false));
        assert!(before["aviso_provisorio"].is_string());
        let triage = record["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["action"] == json!("triar"))
            .unwrap()
            .clone();
        assert_eq!(triage["uid_provisional"], json!(true));
        assert_eq!(plan_task(&before, 0)["uid_provisional"], json!(false));
        let digests = plan_digests(&before);
        assert!(digests.iter().all(|(_, d)| d.is_string()));
        let reference = record["reference"].clone();
        assert_eq!(reference, json!(format!("pedido:{REQUEST}")));

        sync(&mut a);
        let (db_b, mut b) = folder_library(dir.path(), "b", &file);
        sync(&mut b);
        sync(&mut a);
        sync(&mut b);
        for (who, db) in [("a", &db_a), ("b", &db_b)] {
            let now = read(db, Filter::Request(REQUEST.into()));
            let record_now = &now["documents"][0];
            assert_eq!(plan_digests(&now), digests, "{who}, promote {promote}");
            assert_eq!(record_now["reference"], reference, "{who}");
            assert_eq!(record_now["request_id"], json!(REQUEST), "{who}");
            assert_eq!(
                record_now["content_sha256"], record["content_sha256"],
                "{who}"
            );
            assert_eq!(record_now["provisional"], json!(false), "{who}");
            assert!(record_now["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["uid_provisional"] == json!(false)));
            assert_eq!(now["aviso_provisorio"], Value::Null);
            assert_eq!(
                now["idents_stable"],
                json!(promote),
                "{who}, promote {promote}"
            );
        }
        // The record edited on the second computer (in the same second as
        // another edit there), then exchanged: the reference and the plan's
        // digests stay, on both computers.
        let id_b = b
            .list_documents("")
            .unwrap()
            .into_iter()
            .find(|d| d.title == "Solicitação de informações")
            .unwrap()
            .id;
        for title in ["Solicitação revista em B", "Solicitação de informações"] {
            b.update_manual_document(id_b, &revised(title)).unwrap();
        }
        sync(&mut b);
        sync(&mut a);
        for (who, db) in [("a", &db_a), ("b", &db_b)] {
            let now = read(db, Filter::Request(REQUEST.into()));
            assert_eq!(
                now["documents"][0]["reference"], reference,
                "{who} after an edit"
            );
            assert_eq!(plan_digests(&now), digests, "{who} after an edit");
        }
        if promote {
            // In format 9 the identity is the same on both computers.
            let ident = |db: &Path| {
                read(db, Filter::Request(REQUEST.into()))["documents"][0]["ident"].clone()
            };
            assert_eq!(ident(&db_a), ident(&db_b));
        }
        crate::idents::hooks::PROMOTION.with(|c| c.set(false));
    }

    #[test]
    fn digests_and_references_hold_across_devices_in_format_8() {
        across_devices(false);
    }

    #[test]
    fn digests_and_references_hold_across_the_promotion_and_in_format_9() {
        across_devices(true);
    }

    #[test]
    fn an_unreadable_row_is_left_out_and_named() {
        let (_dir, db, mut store) = library();
        let id = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.uid == crate::plan_import::uid(REQUEST, 1))
            .unwrap()
            .id;
        store
            .trash_item(Target {
                kind: Kind::Task,
                id,
            })
            .unwrap();
        // Damaged in the Lixeira (the guard of the Lixeira set aside for it).
        store
            .conn
            .execute_batch(&format!(
                "DROP TRIGGER ponte_item_active_tasks; UPDATE tasks SET payload=x'00' WHERE id={id};"
            ))
            .unwrap();
        crate::storage::restore_task_write_guards(&store.conn).unwrap();
        drop(store);
        let answer = read(&db, Filter::All);
        let tasks = answer["documents"][0]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 2, "the damaged task is left out");
        let problems = answer["problems"].as_array().unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0]
            .as_str()
            .unwrap()
            .contains(&crate::plan_import::uid(REQUEST, 1)));
    }

    #[test]
    fn a_library_left_at_schema_21_says_its_identities_are_not_stable() {
        let (_dir, db, store) = library();
        assert_eq!(read(&db, Filter::All)["idents_stable"], json!(true));
        drop(store);
        rusqlite::Connection::open(&db)
            .unwrap()
            .pragma_update(None, "user_version", 21)
            .unwrap();
        let answer = read(&db, Filter::All);
        assert_eq!(answer["idents_stable"], json!(false));
        // The digests do not depend on it.
        assert!(answer["documents"][0]["tasks"][0]["content_sha256"].is_string());
    }

    // ---- the reference of a record never moves --------------------------------

    /// The fields of the example plan's record with another title.
    fn revised(title: &str) -> crate::manual::ManualFields {
        crate::manual::ManualFields {
            kind: "email".into(),
            title: title.into(),
            origin: "Secretaria".into(),
            document_date: "2026-11-22".into(),
            text: "Verificar os dados recebidos e preparar a resposta.".into(),
        }
    }
    fn record_id(store: &Store) -> i64 {
        store.list_documents("").unwrap()[0].id
    }
    fn reference(db: &Path) -> Value {
        read(db, Filter::All)["documents"][0]["reference"].clone()
    }
    fn first_reference() -> Value {
        json!(format!("pedido:{REQUEST}"))
    }

    #[test]
    fn edits_in_the_same_second_never_move_the_reference() {
        for _ in 0..12 {
            let (_dir, db, mut store) = library();
            let id = record_id(&store);
            assert_eq!(reference(&db), first_reference());
            store
                .update_manual_document(id, &revised("Outro título"))
                .unwrap();
            assert_eq!(reference(&db), first_reference());
        }
    }

    #[test]
    fn returning_to_the_first_content_never_moves_the_reference() {
        let (_dir, db, mut store) = library();
        let id = record_id(&store);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        for _ in 0..20 {
            store.update_manual_document(id, &revised("Outro")).unwrap();
            store
                .update_manual_document(id, &revised("Solicitação de informações"))
                .unwrap();
            assert_eq!(reference(&db), first_reference());
        }
    }

    #[test]
    fn an_edit_from_a_clock_behind_never_moves_the_reference() {
        let (_dir, db, mut store) = library();
        let id = record_id(&store);
        let number = store.load_document(id).unwrap().capture.document_number;
        let mut edit = revised("Editado com o relógio atrasado").capture(&number, "");
        edit.captured_at = (chrono::Utc::now() - chrono::Duration::minutes(10))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let target = crate::idrefs::ManualTarget::here(&store.conn, id).unwrap();
        store.import_capture_to(&edit, Some(&target)).unwrap();
        assert_eq!(reference(&db), first_reference());
    }

    #[test]
    fn purging_the_first_version_never_moves_the_reference() {
        let (_dir, db, mut store) = library();
        let id = record_id(&store);
        let first: i64 = store
            .conn
            .query_row(
                "SELECT min(id) FROM captures WHERE document_id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        store
            .update_manual_document(id, &revised("Segunda versão"))
            .unwrap();
        let target = Target {
            kind: Kind::Capture,
            id: first,
        };
        store
            .trash_item(Target {
                kind: Kind::Capture,
                id: first,
            })
            .unwrap();
        store.purge_trash_item(target).unwrap();
        assert_eq!(reference(&db), first_reference());
        // And a later edit keeps it too.
        store
            .update_manual_document(id, &revised("Terceira versão"))
            .unwrap();
        assert_eq!(reference(&db), first_reference());
    }
}
