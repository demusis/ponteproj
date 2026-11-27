//! Attachments in plans (item 3 of `PROPOSTA_LINHA_DE_COMANDO_PLANOS.md`,
//! §4.4, with the decisions of `decisoes-linha-de-comando.md`): a plan of
//! `--import-plan` brings files for its new record (`document.attachments`,
//! all or nothing with the record) and for its new tasks
//! (`tasks[i].attachments`); a revision of `--revise-plan` attaches files to
//! the record and the tasks that exist, one by one, with a report of
//! `applied`, `existing` and `refused`. A path is relative to the folder of
//! the plan file, or absolute. The same name and the same SHA-256 on the
//! same item is `existing`, never a second copy; the same name with another
//! content is refused. Tests only.
//!
//! Written before the code: on `b7f368d` every plan and revision here is
//! refused with "campo desconhecido \"attachments\"".
#![allow(clippy::all)]

use crate::attachments::Owner;
use crate::f3a2_tests::{fsync, two};
use crate::plan_import::{load_plan, uid};
use crate::plan_revision::load_revision;
use crate::state_export::{export, CliOptions as ExportOptions, Filter};
use crate::storage::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The plan that posts the record and its tasks.
const PLAN: &str = "3c9e2a14-7b5d-4e8f-9a01-2b3c4d5e6f70";
/// The revisions (each one its own request id).
const REVISION: &str = "4d0f3b25-8c6e-4f90-8b12-3c4d5e6f7a81";
const REVISION_2: &str = "5e1a4c36-9d7f-4a01-9c23-4d5e6f7a8b92";
const REVISION_3: &str = "6f2b5d47-0e8a-4b12-8d34-5e6f7a8b9ca3";

const DESCRIPTION: &str = "Manifestação técnica de 29/10/2026";

fn library() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
    (dir, store)
}
fn shared_folder(store: &mut Store) {
    use crate::intranet::{IntranetConfig, IntranetMode};
    let config = IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: "Membro de teste".into(),
        folder_files: vec!["ponte-sync-teste.ponte".into()],
        folder_writer: uuid::Uuid::new_v4().simple().to_string(),
        ..store.load_intranet_config().unwrap()
    };
    store.save_intranet_config(&config).unwrap();
}

/// The folder where the plan files and the files they name are written.
fn folder(dir: &Path) -> PathBuf {
    let folder = dir.join("planos");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}
/// Writes `bytes` at `name`, relative to `folder`.
fn put(folder: &Path, name: &str, bytes: &[u8]) {
    let path = folder.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}
fn pdf(seed: &str) -> Vec<u8> {
    format!("%PDF-1.4\n% {seed}\n%%EOF\n").into_bytes()
}
/// A PDF of exactly `size` bytes.
fn pdf_of_size(seed: u8, size: usize) -> Vec<u8> {
    let mut bytes = pdf(&seed.to_string());
    bytes.resize(size, seed);
    bytes
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// A plan with a record and two tasks; the attachments of the record and of
/// the first task as given.
fn plan_with(document: Value, first_task: Value) -> Value {
    json!({
        "request_id": PLAN,
        "document": {
            "title": "Reunião com o fornecedor",
            "text": "Texto da reunião com o fornecedor.",
            "type": "reuniao",
            "origin": "Fornecedor X",
            "attachments": document
        },
        "tasks": [
            {"title": "Examinar a manifestação", "action": "examinar", "attachments": first_task},
            {"title": "Responder ao fornecedor", "action": "responder"}
        ]
    })
}

/// Writes the plan as `plano.json` in `folder` and reads it as the command
/// reads it (the files it names, from that folder).
fn plan_file(folder: &Path, value: &Value) -> PathBuf {
    let file = folder.join("plano.json");
    std::fs::write(&file, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    file
}
fn import(store: &mut Store, folder: &Path, value: &Value, dry_run: bool) -> Value {
    let plan = load_plan(&plan_file(folder, value)).unwrap();
    serde_json::to_value(store.import_plan(&plan, dry_run).unwrap()).unwrap()
}
/// The refusal of a plan, at reading or at running.
fn import_refusal(store: &mut Store, folder: &Path, value: &Value, dry_run: bool) -> String {
    match load_plan(&plan_file(folder, value)) {
        Err(error) => format!("{error:#}"),
        Ok(plan) => format!(
            "{:#}",
            store
                .import_plan(&plan, dry_run)
                .err()
                .expect("the plan must be refused")
        ),
    }
}
fn revision_file(folder: &Path, value: &Value) -> PathBuf {
    let file = folder.join("revisao.json");
    std::fs::write(&file, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    file
}
fn revise(store: &mut Store, folder: &Path, value: &Value, dry_run: bool) -> Value {
    let revision = load_revision(&revision_file(folder, value)).unwrap();
    serde_json::to_value(store.revise_plan(&revision, dry_run).unwrap()).unwrap()
}
fn revise_refusal(store: &mut Store, folder: &Path, value: &Value) -> String {
    match load_revision(&revision_file(folder, value)) {
        Err(error) => format!("{error:#}"),
        Ok(revision) => format!(
            "{:#}",
            store
                .revise_plan(&revision, false)
                .err()
                .expect("the revision must be refused")
        ),
    }
}

fn record_id(store: &Store) -> i64 {
    store
        .document_of_request(PLAN)
        .unwrap()
        .expect("the record of the plan")
}
fn task_id(store: &Store, index: usize) -> i64 {
    crate::tasks::task_by_uid(&store.conn, &uid(PLAN, index))
        .unwrap()
        .expect("the task of the plan")
        .0
}
/// The attachments in use of an item: name, bytes and description.
fn on(store: &Store, owner: Owner) -> Vec<(String, Vec<u8>, String)> {
    store
        .list_attachments(owner)
        .unwrap()
        .into_iter()
        .map(|meta| {
            let (_, data) = store.attachment_bytes(meta.id).unwrap();
            (meta.name, data, meta.description)
        })
        .collect()
}
fn names(store: &Store, owner: Owner) -> Vec<String> {
    on(store, owner)
        .into_iter()
        .map(|(name, _, _)| name)
        .collect()
}
/// What a dry run must leave as it was.
fn traces(store: &Store) -> (i64, usize, usize, usize, bool, bool) {
    let table = |name: &str| -> bool {
        store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
                [name],
                |r| r.get(0),
            )
            .unwrap()
    };
    let attachments: i64 = store
        .conn
        .query_row("SELECT count(*) FROM attachments", [], |r| r.get(0))
        .unwrap();
    (
        store.cabinet_revision().unwrap(),
        store.list_team_events(500).unwrap().len(),
        store.list_offline_outbox().unwrap().len(),
        attachments as usize,
        table("plan_import_log"),
        table("plan_revision_log"),
    )
}

/// What `--export-state --pedido` answers now.
fn state(store: &Store) -> Value {
    export(
        store,
        &ExportOptions {
            filter: Filter::Request(PLAN.into()),
            with_text: false,
            output: String::new(),
        },
    )
    .unwrap()
}
fn doc_reading(state: &Value) -> Value {
    let record = &state["documents"][0];
    json!({
        "reference": record["reference"],
        "version": record["version"],
        "content_sha256": record["content_sha256"],
    })
}
fn task_reading(state: &Value, index: usize) -> Value {
    let wanted = uid(PLAN, index);
    let task = state["documents"][0]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["uid"] == json!(wanted))
        .expect("the task of the plan")
        .clone();
    json!({
        "uid": task["uid"],
        "version": task["version"],
        "content_sha256": task["content_sha256"],
    })
}
fn with(mut reading: Value, extra: Value) -> Value {
    for (key, value) in extra.as_object().unwrap() {
        reading[key] = value.clone();
    }
    reading
}
fn entries<'a>(result: &'a Value, list: &str) -> &'a Vec<Value> {
    result[list].as_array().expect(list)
}
fn paths(result: &Value, list: &str) -> Vec<String> {
    entries(result, list)
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_owned())
        .collect()
}
/// A revision that attaches `attachments` to the record read in `read`.
fn attach_to_record(request: &str, read: &Value, attachments: Value) -> Value {
    json!({
        "request_id": request,
        "changes": {"document": with(doc_reading(read), json!({"attachments": attachments}))}
    })
}

// ------------------------------------------------------------ the case --

/// §6, step 4: a plan with `attachments` brings the PDF to the record (and a
/// sheet to its task), and repeating the command does not attach it again.
/// A revision attaches another PDF to the record that exists and a file to a
/// task; the same revision again returns its recorded result, and a new
/// revision with the same file says `existing`: one copy only.
#[test]
fn the_pdf_reaches_the_record_and_repeating_the_command_does_not_duplicate_it() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação técnica");
    let sheet = b"item;valor\n1;2\n".to_vec();
    put(&folder, "anexos/manifestacao.pdf", &manifest);
    put(&folder, "planilha.csv", &sheet);
    let plan = plan_with(
        json!([{"path": "anexos/manifestacao.pdf", "description": DESCRIPTION}]),
        json!([{"path": "planilha.csv"}]),
    );

    let first = import(&mut store, &folder, &plan, false);
    assert_eq!(first["created"], true, "{first}");
    let attached = &first["document"]["attachments"][0];
    assert_eq!(attached["name"], "manifestacao.pdf", "{first}");
    assert_eq!(attached["sha256"], json!(sha(&manifest)));
    assert_eq!(attached["size"], json!(manifest.len()));
    assert_eq!(attached["state"], "present");
    assert_eq!(attached["created_now"], true);
    let on_task = &first["tasks"][0]["attachments"][0];
    assert_eq!(on_task["name"], "planilha.csv", "{first}");
    assert_eq!(on_task["state"], "present");
    assert_eq!(on_task["created_now"], true);
    assert!(first["tasks"][1]["attachments"]
        .as_array()
        .map_or(true, |a| a.is_empty()));

    // The bytes stored are the bytes of the file, with the description.
    let record = record_id(&store);
    assert_eq!(
        on(&store, Owner::Document(record)),
        [(
            "manifestacao.pdf".to_owned(),
            manifest.clone(),
            DESCRIPTION.to_owned()
        )]
    );
    assert_eq!(
        on(&store, Owner::Task(task_id(&store, 0))),
        [("planilha.csv".to_owned(), sheet.clone(), String::new())]
    );

    // The same command again: nothing new.
    let again = import(&mut store, &folder, &plan, false);
    assert_eq!(again["created"], false, "{again}");
    assert_eq!(again["document"]["attachments"][0]["state"], "present");
    assert_eq!(again["document"]["attachments"][0]["created_now"], false);
    assert_eq!(again["tasks"][0]["attachments"][0]["created_now"], false);
    assert_eq!(names(&store, Owner::Document(record)), ["manifestacao.pdf"]);
    assert_eq!(
        names(&store, Owner::Task(task_id(&store, 0))),
        ["planilha.csv"]
    );

    // A revision attaches another PDF to the record that exists.
    let opinion = pdf("parecer");
    put(&folder, "parecer.pdf", &opinion);
    let read = state(&store);
    let revision = attach_to_record(
        REVISION,
        &read,
        json!([{"path": "parecer.pdf", "description": "Parecer"}]),
    );
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    let applied = &entries(&result, "applied")[0];
    assert_eq!(applied["operation"], "attach");
    assert_eq!(applied["attachment"]["name"], "parecer.pdf");
    assert_eq!(applied["attachment"]["sha256"], json!(sha(&opinion)));
    assert!(entries(&result, "refused").is_empty(), "{result}");
    assert_eq!(
        names(&store, Owner::Document(record)),
        ["manifestacao.pdf", "parecer.pdf"]
    );
    // The same revision: its recorded result, nothing applied now.
    let repeated = revise(&mut store, &folder, &revision, false);
    assert_eq!(repeated["repeated"], true, "{repeated}");
    assert_eq!(names(&store, Owner::Document(record)).len(), 2);
    // A new revision with the same file: `existing`, no second copy.
    let read = state(&store);
    let result = revise(
        &mut store,
        &folder,
        &attach_to_record(REVISION_2, &read, json!([{"path": "parecer.pdf"}])),
        false,
    );
    assert!(entries(&result, "applied").is_empty(), "{result}");
    assert_eq!(
        paths(&result, "existing"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert_eq!(entries(&result, "existing")[0]["motivo"], "ja_anexado");
    assert_eq!(names(&store, Owner::Document(record)).len(), 2);

    // A file attached to a task that exists.
    let read = state(&store);
    let revision = json!({
        "request_id": REVISION_3,
        "changes": {"tasks": [with(task_reading(&read, 1), json!({"attachments": [{"path": "parecer.pdf"}]}))]}
    });
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.tasks[1].attachments[1]"],
        "{result}"
    );
    assert_eq!(
        on(&store, Owner::Task(task_id(&store, 1))),
        [("parecer.pdf".to_owned(), opinion, String::new())]
    );
}

// ------------------------------------------------------------ dry run --

/// The dry run reads the files (existence, type, limits), says what would be
/// attached and writes nothing, in `--import-plan` and in `--revise-plan`.
#[test]
fn a_dry_run_reads_the_files_says_what_would_be_attached_and_writes_nothing() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação");
    put(&folder, "manifestacao.pdf", &manifest);
    put(&folder, "nota.txt", b"nota da tarefa");
    let plan = plan_with(
        json!([{"path": "manifestacao.pdf"}]),
        json!([{"path": "nota.txt", "description": "Nota"}]),
    );
    let before = traces(&store);
    let result = import(&mut store, &folder, &plan, true);
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["created"], false);
    let attached = &result["document"]["attachments"][0];
    assert_eq!(attached["state"], "to_create", "{result}");
    assert_eq!(attached["name"], "manifestacao.pdf");
    assert_eq!(attached["sha256"], json!(sha(&manifest)));
    assert_eq!(result["tasks"][0]["attachments"][0]["state"], "to_create");
    assert_eq!(traces(&store), before, "the dry run wrote nothing");
    assert!(store.list_documents("").unwrap().len() <= 1);
    assert!(store.document_of_request(PLAN).unwrap().is_none());
    // A missing file is refused by the dry run too.
    let missing = plan_with(json!([{"path": "nao-existe.pdf"}]), json!([]));
    let said = import_refusal(&mut store, &folder, &missing, true);
    assert!(said.contains("document.attachments[1].path"), "{said}");
    assert_eq!(traces(&store), before);

    // The revision.
    import(&mut store, &folder, &plan, false);
    let record = record_id(&store);
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&store);
    let before = traces(&store);
    let result = revise(
        &mut store,
        &folder,
        &attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}])),
        true,
    );
    assert_eq!(result["dry_run"], true);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert_eq!(traces(&store), before, "the dry run wrote nothing");
    assert_eq!(names(&store, Owner::Document(record)), ["manifestacao.pdf"]);
}

// ------------------------------------------------------------- limits --

/// The limits that already hold for the screens (8 MiB per file, 20 per
/// item, 16 MiB together for a record and its files) are checked before
/// anything is written, naming the field; empty and disguised files too.
#[test]
fn the_limits_are_checked_before_anything_is_written() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let before = traces(&store);
    let refused = |store: &mut Store, document: Value, task: Value| -> String {
        let plan = plan_with(document, task);
        let real = import_refusal(store, &folder, &plan, false);
        let simulated = import_refusal(store, &folder, &plan, true);
        assert_eq!(real, simulated, "the dry run refuses the same");
        real
    };

    put(&folder, "grande.pdf", &pdf_of_size(1, 8 * 1024 * 1024 + 1));
    let said = refused(&mut store, json!([{"path": "grande.pdf"}]), json!([]));
    assert!(said.contains("document.attachments[1].path"), "{said}");
    assert!(said.contains("limite"), "{said}");
    // Exactly 8 MiB is accepted.
    put(&folder, "limite.pdf", &pdf_of_size(2, 8 * 1024 * 1024));
    let at_limit = plan_with(json!([{"path": "limite.pdf"}]), json!([]));
    let result = import(&mut store, &folder, &at_limit, true);
    assert_eq!(result["document"]["attachments"][0]["state"], "to_create");

    let many: Vec<Value> = (0..21)
        .map(|i| {
            put(&folder, &format!("varios/f{i}.pdf"), &pdf(&format!("f{i}")));
            json!({"path": format!("varios/f{i}.pdf")})
        })
        .collect();
    let said = refused(&mut store, json!([]), Value::Array(many.clone()));
    assert!(said.contains("tasks[1].attachments"), "{said}");
    assert!(said.contains("20"), "{said}");
    // Twenty are accepted (checked by the dry run).
    let twenty = plan_with(json!([]), Value::Array(many[..20].to_vec()));
    let result = import(&mut store, &folder, &twenty, true);
    assert_eq!(
        result["tasks"][0]["attachments"].as_array().unwrap().len(),
        20
    );

    for (i, seed) in [3u8, 4, 5].iter().enumerate() {
        put(
            &folder,
            &format!("seis-{i}.pdf"),
            &pdf_of_size(*seed, 6 * 1024 * 1024),
        );
    }
    let said = refused(
        &mut store,
        json!([{"path": "seis-0.pdf"}, {"path": "seis-1.pdf"}, {"path": "seis-2.pdf"}]),
        json!([]),
    );
    assert!(said.contains("16 MB"), "{said}");

    put(&folder, "vazio.pdf", b"");
    let said = refused(&mut store, json!([{"path": "vazio.pdf"}]), json!([]));
    assert!(said.contains("vazio"), "{said}");
    let mut program = b"MZ\x90\x00".to_vec();
    program.extend_from_slice(&[0; 64]);
    put(&folder, "programa.pdf", &program);
    let said = refused(&mut store, json!([{"path": "programa.pdf"}]), json!([]));
    assert!(said.contains("programa"), "{said}");
    put(&folder, "pacote.zip", b"PK\x03\x04zzzz");
    let said = refused(&mut store, json!([]), json!([{"path": "pacote.zip"}]));
    assert!(said.contains("tasks[1].attachments[1].path"), "{said}");
    let long = "d".repeat(501);
    put(&folder, "ok.pdf", &pdf("ok"));
    let said = refused(
        &mut store,
        json!([{"path": "ok.pdf", "description": long}]),
        json!([]),
    );
    assert!(
        said.contains("document.attachments[1].description"),
        "{said}"
    );
    assert_eq!(traces(&store), before, "nothing was written");

    // An item that already has 20 files takes no other one.
    import(&mut store, &folder, &plan_with(json!([]), json!([])), false);
    let record = record_id(&store);
    for i in 0..20 {
        store
            .add_attachment(
                Owner::Document(record),
                &format!("ja-{i}.pdf"),
                "",
                &pdf(&format!("ja-{i}")),
            )
            .unwrap();
    }
    let read = state(&store);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "ok.pdf"}]));
    for dry_run in [true, false] {
        let result = revise(&mut store, &folder, &revision, dry_run);
        assert_eq!(
            paths(&result, "refused"),
            ["changes.document.attachments[1]"],
            "{result}"
        );
        assert_eq!(entries(&result, "refused")[0]["motivo"], "limite_de_anexos");
    }
    assert_eq!(names(&store, Owner::Document(record)).len(), 20);
}

// ------------------------------------------------------- missing file --

/// A path that leads nowhere, or to a folder, is refused naming the field
/// and the path; nothing is written. A relative path is read from the
/// folder of the plan file; an absolute one is taken as it is.
#[test]
fn a_missing_file_or_a_folder_is_refused_naming_the_path() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let before = traces(&store);
    let plan = plan_with(json!([{"path": "anexos/nao-existe.pdf"}]), json!([]));
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("document.attachments[1].path"), "{said}");
    assert!(said.contains("não existe"), "{said}");
    assert!(said.contains("nao-existe.pdf"), "{said}");
    put(&folder, "anexos/x.pdf", &pdf("x"));
    let plan = plan_with(json!([]), json!([{"path": "anexos"}]));
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("tasks[1].attachments[1].path"), "{said}");
    assert!(said.contains("não é um arquivo"), "{said}");
    let plan = plan_with(json!([{"path": "  "}]), json!([]));
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("document.attachments[1].path"), "{said}");
    assert_eq!(traces(&store), before, "nothing was written");

    // A revision with a missing file is refused whole, before its receipt.
    import(&mut store, &folder, &plan_with(json!([]), json!([])), false);
    let read = state(&store);
    let before = traces(&store);
    let said = revise_refusal(
        &mut store,
        &folder,
        &attach_to_record(REVISION, &read, json!([{"path": "sumiu.pdf"}])),
    );
    assert!(
        said.contains("changes.document.attachments[1].path"),
        "{said}"
    );
    assert!(said.contains("não existe"), "{said}");
    assert_eq!(traces(&store), before);

    // An absolute path is taken as it is.
    let outside = dir.path().join("fora").join("absoluto.pdf");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, pdf("absoluto")).unwrap();
    let result = revise(
        &mut store,
        &folder,
        &attach_to_record(
            REVISION,
            &read,
            json!([{"path": outside.display().to_string()}]),
        ),
        false,
    );
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"]
    );
    assert_eq!(
        names(&store, Owner::Document(record_id(&store))),
        ["absoluto.pdf"]
    );
}

// ------------------------------------------- same name, other content --

/// The same name with another content on the same item is refused (never
/// attached under another name); the same content already there under
/// another name is `existing`, saying under which name. Two files with the
/// same name (or the same content) in one list are refused at reading.
#[test]
fn the_same_name_with_other_content_is_refused_and_the_same_content_is_existing() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let first = pdf("versão 1");
    put(&folder, "manifestacao.pdf", &first);
    import(
        &mut store,
        &folder,
        &plan_with(json!([{"path": "manifestacao.pdf"}]), json!([])),
        false,
    );
    let record = record_id(&store);
    let read = state(&store);

    put(&folder, "outra/manifestacao.pdf", &pdf("versão 2"));
    let revision = attach_to_record(REVISION, &read, json!([{"path": "outra/manifestacao.pdf"}]));
    for dry_run in [true, false] {
        let result = revise(&mut store, &folder, &revision, dry_run);
        assert_eq!(
            paths(&result, "refused"),
            ["changes.document.attachments[1]"],
            "{result}"
        );
        let refused = &entries(&result, "refused")[0];
        assert_eq!(refused["motivo"], "mesmo_nome_outro_conteudo");
        assert!(
            refused["reason"]
                .as_str()
                .unwrap()
                .contains("manifestacao.pdf"),
            "{refused}"
        );
    }
    assert_eq!(
        on(&store, Owner::Document(record)),
        [("manifestacao.pdf".to_owned(), first.clone(), String::new())]
    );

    put(&folder, "copia.pdf", &first);
    let result = revise(
        &mut store,
        &folder,
        &attach_to_record(REVISION_2, &read, json!([{"path": "copia.pdf"}])),
        false,
    );
    assert_eq!(
        paths(&result, "existing"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert!(entries(&result, "existing")[0]["reason"]
        .as_str()
        .unwrap()
        .contains("manifestacao.pdf"));
    assert_eq!(names(&store, Owner::Document(record)), ["manifestacao.pdf"]);

    // In one list: the same name twice, or the same content twice.
    put(&folder, "a/x.pdf", &pdf("a"));
    put(&folder, "b/x.pdf", &pdf("b"));
    let said = revise_refusal(
        &mut store,
        &folder,
        &attach_to_record(
            REVISION_3,
            &read,
            json!([{"path": "a/x.pdf"}, {"path": "b/x.pdf"}]),
        ),
    );
    assert!(said.contains("changes.document.attachments[2]"), "{said}");
    assert!(said.contains("x.pdf"), "{said}");
    put(&folder, "y.pdf", &pdf("a"));
    let said = revise_refusal(
        &mut store,
        &folder,
        &attach_to_record(
            REVISION_3,
            &read,
            json!([{"path": "a/x.pdf"}, {"path": "y.pdf"}]),
        ),
    );
    assert!(said.contains("changes.document.attachments[2]"), "{said}");
    assert!(said.contains("conteúdo"), "{said}");
}

// ------------------------------------------------------------- digest --

/// The content of each file is part of the digest of the plan: the same
/// request id with a changed file is another plan, refused; the same files
/// moved with the plan to another folder are the same plan. A plan and a
/// revision without attachments keep the digest they had.
#[test]
fn a_changed_file_is_another_plan_and_plans_without_attachments_keep_their_digest() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    put(&folder, "manifestacao.pdf", &pdf("versão 1"));
    let plan = plan_with(json!([{"path": "manifestacao.pdf"}]), json!([]));
    import(&mut store, &folder, &plan, false);
    let digest = |folder: &Path| {
        crate::plan_import::check_plan(&load_plan(&plan_file(folder, &plan)).unwrap())
            .unwrap()
            .digest
    };
    let first = digest(&folder);

    put(&folder, "manifestacao.pdf", &pdf("versão 2"));
    assert_ne!(digest(&folder), first);
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("plano diferente"), "{said}");
    assert_eq!(names(&store, Owner::Document(record_id(&store))).len(), 1);

    // The original file again: the same plan, only reported.
    put(&folder, "manifestacao.pdf", &pdf("versão 1"));
    let again = import(&mut store, &folder, &plan, false);
    assert_eq!(again["created"], false, "{again}");
    // The plan and its files moved together: the same digest.
    let moved = dir.path().join("outra-pasta");
    put(&moved, "manifestacao.pdf", &pdf("versão 1"));
    assert_eq!(digest(&moved), first);

    // A revision without attachments: the digest of before this change.
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [{
            "uid": "868aa6ad-9a07-87e4-8481-d083ff183efd",
            "version": 1,
            "content_sha256": "a".repeat(64),
            "set": {"notes": "x"}
        }]}
    });
    let parsed =
        crate::plan_revision::parse_revision(&serde_json::to_vec(&revision).unwrap()).unwrap();
    let digest = crate::plan_revision::check_revision(&parsed)
        .unwrap()
        .digest;
    let mut hasher = Sha256::new();
    hasher.update(b"ponte-revisao-digest-v1\n");
    hasher.update(
        format!(
            r#"{{"request_id":"{REVISION}","changes":{{"tasks":[{{"uid":"868aa6ad-9a07-87e4-8481-d083ff183efd","version":1,"content_sha256":"{}","set":{{"notes":"x"}}}}]}}}}"#,
            "a".repeat(64)
        )
        .as_bytes(),
    );
    assert_eq!(digest, format!("{:x}", hasher.finalize()));
}

// ------------------------------------------------------- crash, resume --

/// A run of `--import-plan` interrupted between two files of a task (the
/// first one written, its mark not) is finished by the same command with no
/// second copy, alone and in a shared folder; a finished plan whose mark was
/// lost adds nothing either.
#[test]
fn an_interrupted_import_resumes_without_attaching_a_file_twice() {
    for queued in [false, true] {
        let (dir, mut store) = library();
        if queued {
            shared_folder(&mut store);
        }
        let folder = folder(dir.path());
        put(&folder, "a.pdf", &pdf("a"));
        put(&folder, "b.pdf", &pdf("b"));
        let plan = plan_with(json!([]), json!([{"path": "a.pdf"}, {"path": "b.pdf"}]));
        // The second file cannot be stored (as a full disk or a death would).
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER fail_second BEFORE INSERT ON attachments WHEN (SELECT count(*) FROM attachments) >= 1 BEGIN SELECT RAISE(ABORT,'falha simulada'); END;",
            )
            .unwrap();
        let said = import_refusal(&mut store, &folder, &plan, false);
        assert!(said.contains("tasks[1].attachments[2]"), "{said}");
        assert_eq!(names(&store, Owner::Task(task_id(&store, 0))), ["a.pdf"]);
        store
            .conn
            .execute_batch("DROP TRIGGER fail_second")
            .unwrap();

        let result = import(&mut store, &folder, &plan, false);
        assert_eq!(result["created"], true, "{result}");
        let files = result["tasks"][0]["attachments"].as_array().unwrap();
        assert_eq!(files[0]["created_now"], false, "queued: {queued}");
        assert_eq!(files[1]["created_now"], true, "queued: {queued}");
        assert_eq!(
            names(&store, Owner::Task(task_id(&store, 0))),
            ["a.pdf", "b.pdf"],
            "queued: {queued}"
        );
        // Finished, and the mark lost: the rerun finds both by name and
        // content and adds nothing.
        store
            .conn
            .execute("UPDATE plan_import_log SET attachments_step=0", [])
            .unwrap();
        let outbox = store.list_offline_outbox().unwrap().len();
        let result = import(&mut store, &folder, &plan, false);
        assert_eq!(result["created"], false, "{result}");
        assert_eq!(names(&store, Owner::Task(task_id(&store, 0))).len(), 2);
        assert_eq!(store.list_offline_outbox().unwrap().len(), outbox);
    }
}

/// A revision interrupted right after it attached a file (the step marked
/// started, the attachment written, the mark of the end not) attaches
/// nothing again: the rerun says it was applied by the run before. Even
/// when the person sent it to the Lixeira meanwhile. Unstarted, the same
/// file on the record is `existing`; in the Lixeira, refused.
#[test]
fn an_interrupted_revision_does_not_attach_a_file_twice() {
    use crate::plan_revision::hooks::reopen;
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    import(&mut store, &folder, &plan_with(json!([]), json!([])), false);
    let record = record_id(&store);
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&store);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}]));
    revise(&mut store, &folder, &revision, false);
    assert_eq!(names(&store, Owner::Document(record)), ["parecer.pdf"]);

    reopen(&store, REVISION, 0, true);
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert!(entries(&result, "applied")[0]["reason"]
        .as_str()
        .unwrap()
        .contains("execução anterior"));
    assert_eq!(names(&store, Owner::Document(record)), ["parecer.pdf"]);

    reopen(&store, REVISION, 0, false);
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "existing"),
        ["changes.document.attachments[1]"]
    );
    assert_eq!(names(&store, Owner::Document(record)), ["parecer.pdf"]);

    // In the Lixeira: started, it was the run before's; unstarted, refused.
    let id = store.list_attachments(Owner::Document(record)).unwrap()[0].id;
    store
        .trash_item(crate::trash::Target {
            kind: crate::trash::Kind::Attachment,
            id,
        })
        .unwrap();
    reopen(&store, REVISION, 0, true);
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"]
    );
    assert!(names(&store, Owner::Document(record)).is_empty());
    reopen(&store, REVISION, 0, false);
    let result = revise(&mut store, &folder, &revision, false);
    assert_eq!(
        paths(&result, "refused"),
        ["changes.document.attachments[1]"]
    );
    assert_eq!(entries(&result, "refused")[0]["motivo"], "anexo_na_lixeira");
    assert!(names(&store, Owner::Document(record)).is_empty());
    let all: i64 = store
        .conn
        .query_row("SELECT count(*) FROM attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(all, 1, "one copy, in the Lixeira");
}

// ------------------------------------------------------- shared folder --

/// In a shared folder each file is an ordinary queued change, made by the
/// function of the screens: the record, the task and their files reach the
/// second library with the very same bytes, with no card; the files a
/// revision attaches too. The plan run on the other computer writes nothing.
#[test]
fn in_a_shared_folder_the_files_reach_the_other_library_with_the_same_bytes() {
    let (dir, _path, mut a, mut b) = two();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação");
    let sheet = b"item;valor\n1;2\n".to_vec();
    put(&folder, "manifestacao.pdf", &manifest);
    put(&folder, "planilha.csv", &sheet);
    let plan = plan_with(
        json!([{"path": "manifestacao.pdf", "description": DESCRIPTION}]),
        json!([{"path": "planilha.csv"}]),
    );
    import(&mut a, &folder, &plan, false);
    fsync(&mut a);
    fsync(&mut b);
    assert_eq!(
        on(&b, Owner::Document(record_id(&b))),
        [(
            "manifestacao.pdf".to_owned(),
            manifest.clone(),
            DESCRIPTION.to_owned()
        )]
    );
    assert_eq!(
        on(&b, Owner::Task(task_id(&b, 0))),
        [("planilha.csv".to_owned(), sheet.clone(), String::new())]
    );

    let opinion = pdf("parecer");
    put(&folder, "parecer.pdf", &opinion);
    // A file of the largest size a screen takes goes through the queue too.
    let large = pdf_of_size(7, 8 * 1024 * 1024);
    put(&folder, "grande.pdf", &large);
    let read = state(&a);
    let revision = json!({
        "request_id": REVISION,
        "changes": {
            "document": with(doc_reading(&read), json!({"attachments": [{"path": "parecer.pdf"}, {"path": "grande.pdf"}]})),
            "tasks": [with(task_reading(&read, 1), json!({"attachments": [{"path": "planilha.csv"}]}))]
        }
    });
    let result = revise(&mut a, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        [
            "changes.document.attachments[1]",
            "changes.document.attachments[2]",
            "changes.tasks[1].attachments[1]"
        ],
        "{result}"
    );
    assert!(!a.list_offline_outbox().unwrap().is_empty(), "queued");
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("a", &a), ("b", &b)] {
        let record = on(store, Owner::Document(record_id(store)));
        assert_eq!(record.len(), 3, "{who}");
        assert_eq!(record[1].0, "parecer.pdf", "{who}");
        assert_eq!(record[1].1, opinion, "{who}: the same bytes");
        assert_eq!(record[2].0, "grande.pdf", "{who}");
        assert!(record[2].1 == large, "{who}: the same 8 MiB");
        assert_eq!(
            on(store, Owner::Task(task_id(store, 1))),
            [("planilha.csv".to_owned(), sheet.clone(), String::new())],
            "{who}"
        );
        assert!(
            store.list_sync_conflicts().unwrap().is_empty(),
            "{who}: {:?}",
            store.list_sync_conflicts().unwrap()
        );
    }
    assert!(a.list_offline_outbox().unwrap().is_empty());

    // The same plan on the other computer: applied there, nothing written.
    let result = import(&mut b, &folder, &plan, false);
    assert_eq!(result["applied_elsewhere"], true, "{result}");
    assert_eq!(result["created"], false);
    assert_eq!(on(&b, Owner::Document(record_id(&b))).len(), 3);
    assert!(b.list_offline_outbox().unwrap().is_empty());
}

// ------------------------------------------------------- connected mode --

fn team() -> (tempfile::TempDir, Store, crate::intranet::HostServer, Store) {
    use crate::intranet::{HostServer, IntranetConfig, IntranetMode};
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
fn reach(client: &mut Store, url: &str) {
    let mut cfg = client.load_intranet_config().unwrap();
    cfg.host_url = url.to_owned();
    client.save_intranet_config(&cfg).unwrap();
}
const NOWHERE: &str = "http://127.0.0.1:1";

/// On a computer connected to a main one the files go to the main computer
/// with the very same bytes. A revision attaches to what exists there; a new
/// revision with the same file is `existing`. Without the main computer the
/// file is not queued: it is held back (`sem_sincronia`, as the record edit
/// and the Lixeira), and the change of the same task with it, so both are
/// checked again together; the same command applies them when it answers.
#[test]
fn on_a_connected_computer_the_files_go_to_the_main_one() {
    let (dir, host, server, mut client) = team();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação");
    let sheet = b"item;valor\n1;2\n".to_vec();
    put(&folder, "manifestacao.pdf", &manifest);
    put(&folder, "planilha.csv", &sheet);
    let plan = plan_with(
        json!([{"path": "manifestacao.pdf", "description": DESCRIPTION}]),
        json!([{"path": "planilha.csv"}]),
    );
    let result = import(&mut client, &folder, &plan, false);
    assert_eq!(
        result["document"]["attachments"][0]["state"], "present",
        "{result}"
    );
    assert_eq!(
        on(&host, Owner::Document(record_id(&host))),
        [(
            "manifestacao.pdf".to_owned(),
            manifest.clone(),
            DESCRIPTION.to_owned()
        )]
    );
    assert_eq!(
        on(&host, Owner::Task(task_id(&host, 0))),
        [("planilha.csv".to_owned(), sheet.clone(), String::new())]
    );

    client.sync_from_host(false).unwrap();
    let opinion = pdf("parecer");
    put(&folder, "parecer.pdf", &opinion);
    let read = state(&client);
    let result = revise(
        &mut client,
        &folder,
        &attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}])),
        false,
    );
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    let there = on(&host, Owner::Document(record_id(&host)));
    assert_eq!(there.len(), 2);
    assert_eq!(there[1].1, opinion, "the same bytes on the main computer");
    let read = state(&client);
    let result = revise(
        &mut client,
        &folder,
        &attach_to_record(REVISION_2, &read, json!([{"path": "parecer.pdf"}])),
        false,
    );
    assert_eq!(
        paths(&result, "existing"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert_eq!(on(&host, Owner::Document(record_id(&host))).len(), 2);

    // The main computer out of reach: held back, nothing queued.
    let read = state(&client);
    put(&folder, "x.pdf", &pdf("x"));
    let revision = json!({
        "request_id": REVISION_3,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({
            "set": {"notes": "conferir o anexo"},
            "attachments": [{"path": "x.pdf"}]
        }))]}
    });
    reach(&mut client, NOWHERE);
    let outbox = client.list_offline_outbox().unwrap().len();
    for dry_run in [true, false] {
        let result = revise(&mut client, &folder, &revision, dry_run);
        assert_eq!(
            paths(&result, "refused"),
            ["changes.tasks[1].attachments[1]", "changes.tasks[1]"],
            "{result}"
        );
        assert!(entries(&result, "refused")
            .iter()
            .all(|r| r["motivo"] == "sem_sincronia"));
    }
    assert_eq!(
        client.list_offline_outbox().unwrap().len(),
        outbox,
        "nothing queued"
    );
    reach(&mut client, &format!("http://{}", server.local_addr()));
    let result = revise(&mut client, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.tasks[1].attachments[1]", "changes.tasks[1]"],
        "{result}"
    );
    let task = task_id(&host, 0);
    assert_eq!(names(&host, Owner::Task(task)), ["planilha.csv", "x.pdf"]);
    let notes = host
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == task)
        .unwrap()
        .notes;
    assert_eq!(notes, "conferir o anexo");
}

/// The record and its files on a connected computer are requests, one by
/// one: a run that died after the first file is completed by the same
/// command, which sends only the file still missing.
#[test]
fn a_connected_import_that_died_between_two_files_of_the_record_completes_them() {
    let (dir, host, _server, mut client) = team();
    let folder = folder(dir.path());
    put(&folder, "a.pdf", &pdf("a"));
    put(&folder, "b.pdf", &pdf("b"));
    let plan = plan_with(json!([{"path": "a.pdf"}, {"path": "b.pdf"}]), json!([]));
    crate::record_import::die_after_files(1);
    let said = import_refusal(&mut client, &folder, &plan, false);
    assert!(said.contains("document"), "{said}");
    assert_eq!(names(&host, Owner::Document(record_id(&host))), ["a.pdf"]);

    let result = import(&mut client, &folder, &plan, false);
    let files = result["document"]["attachments"].as_array().unwrap();
    assert!(files.iter().all(|f| f["state"] == "present"), "{result}");
    assert_eq!(files[1]["created_now"], true, "{result}");
    assert_eq!(
        names(&host, Owner::Document(record_id(&host))),
        ["a.pdf", "b.pdf"]
    );
    assert_eq!(host.list_documents("").unwrap().len(), 1);
    let again = import(&mut client, &folder, &plan, false);
    assert_eq!(again["created"], false, "{again}");
    assert_eq!(names(&host, Owner::Document(record_id(&host))).len(), 2);
}

// ------------------------------------------------------------ examples --

/// The example files of the documentation are valid: the plan (its PDF next
/// to it) imports, and the revision reads.
#[test]
fn the_example_files_with_attachments_are_valid() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let plan = load_plan(&fixtures.join("import-plan-anexos-exemplo.json")).unwrap();
    let (_dir, mut store) = library();
    let result = serde_json::to_value(store.import_plan(&plan, false).unwrap()).unwrap();
    assert_eq!(
        result["document"]["attachments"][0]["state"], "present",
        "{result}"
    );
    let revision = load_revision(&fixtures.join("revise-plan-anexos-exemplo.json")).unwrap();
    crate::plan_revision::check_revision(&revision).unwrap();
}

// ------------------------------------------- review of 2ad113b (LOW 1-7) --

/// LOW 1. A run on a connected computer that died after the main computer
/// stored the files of a task, and before this computer applied the
/// answers: the files are there, not here, and the mark is not set. The
/// resume never queues a file that may already be there: with the main
/// computer out of reach it is refused, saying what to do, and nothing is
/// queued; when it answers, the resume synchronises first and finishes
/// with no second copy and no card.
///
/// Red on `2ad113b`: out of reach, both files are applied here and queued
/// (two cards later); in reach, the run fails on "conteúdo idêntico" and
/// tells the person to repeat.
#[test]
fn a_connected_resume_synchronises_first_and_never_queues_a_file_the_main_one_may_have() {
    let (dir, host, server, mut client) = team();
    let folder = folder(dir.path());
    put(&folder, "p.csv", b"p;1\n");
    put(&folder, "q.csv", b"q;2\n");
    let plan = plan_with(json!([]), json!([{"path": "p.csv"}, {"path": "q.csv"}]));
    import(&mut client, &folder, &plan, false);
    let task = task_id(&host, 0);
    assert_eq!(names(&host, Owner::Task(task)), ["p.csv", "q.csv"]);
    client
        .conn
        .execute_batch(
            "DELETE FROM attachments WHERE owner_kind='task'; UPDATE plan_import_log SET attachments_step=0;",
        )
        .unwrap();

    reach(&mut client, NOWHERE);
    for dry_run in [true, false] {
        let said = import_refusal(&mut client, &folder, &plan, dry_run);
        assert!(
            said.contains("incroniz") && said.contains("repita"),
            "{said}"
        );
    }
    assert!(
        client.list_offline_outbox().unwrap().is_empty(),
        "nothing queued"
    );

    reach(&mut client, &format!("http://{}", server.local_addr()));
    let result = import(&mut client, &folder, &plan, false);
    let files = result["tasks"][0]["attachments"].as_array().unwrap();
    assert!(files.iter().all(|f| f["state"] == "present"), "{result}");
    assert_eq!(names(&host, Owner::Task(task)), ["p.csv", "q.csv"]);
    assert!(client.list_offline_outbox().unwrap().is_empty());
    assert!(client.list_sync_conflicts().unwrap().is_empty());
    let again = import(&mut client, &folder, &plan, false);
    assert_eq!(again["created"], false, "{again}");
}

/// LOW 2 (Limit 2 of `CONTRIBUINDO.md`). The same plan run on two
/// computers before they synchronise: each file stays once on each item;
/// the copy of the other computer, whose item is not proven here, is kept
/// in a card (the record's file too), and each card keeps the whole file.
#[test]
fn the_same_plan_on_two_computers_keeps_one_copy_and_cards_hold_the_whole_file() {
    let (dir, _path, mut a, mut b) = two();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação");
    let sheet = b"item;valor\n1;2\n".to_vec();
    put(&folder, "manifestacao.pdf", &manifest);
    put(&folder, "planilha.csv", &sheet);
    let plan = plan_with(
        json!([{"path": "manifestacao.pdf"}]),
        json!([{"path": "planilha.csv"}]),
    );
    import(&mut a, &folder, &plan, false);
    import(&mut b, &folder, &plan, false);
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    fsync(&mut b);
    let mut carded = 0;
    for (who, store) in [("a", &a), ("b", &b)] {
        assert_eq!(
            names(store, Owner::Document(record_id(store))),
            ["manifestacao.pdf"],
            "{who}"
        );
        assert_eq!(
            names(store, Owner::Task(task_id(store, 0))),
            ["planilha.csv"],
            "{who}"
        );
        for card in store.list_sync_conflicts().unwrap() {
            if let crate::intranet::IntranetMutation::AddAttachment { data_base64, .. } =
                &card.mutation
            {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD
                    .decode(data_base64)
                    .unwrap();
                assert!(data == manifest || data == sheet, "{who}: the whole file");
                carded += 1;
            }
        }
    }
    assert!(carded >= 1, "the other copy is kept in a card");
}

/// LOW 3. A plan or a revision whose receipt says everything is done
/// answers its result without its files (moved or deleted since); a file
/// that is there and changed is still another plan; with something left to
/// attach, the missing file is said.
///
/// Red on `2ad113b`: every repetition fails with "o arquivo … não existe".
#[test]
fn a_finished_plan_or_revision_answers_without_its_files() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    let manifest = pdf("manifestação");
    put(&folder, "manifestacao.pdf", &manifest);
    put(&folder, "planilha.csv", b"item;valor\n1;2\n");
    let plan = plan_with(
        json!([{"path": "manifestacao.pdf"}]),
        json!([{"path": "planilha.csv"}]),
    );
    import(&mut store, &folder, &plan, false);
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&store);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}]));
    revise(&mut store, &folder, &revision, false);
    for name in ["manifestacao.pdf", "planilha.csv", "parecer.pdf"] {
        std::fs::remove_file(folder.join(name)).unwrap();
    }
    for dry_run in [true, false] {
        let again = import(&mut store, &folder, &plan, dry_run);
        assert_eq!(again["created"], false, "{again}");
        let file = &again["document"]["attachments"][0];
        assert_eq!(file["state"], "present", "{again}");
        assert_eq!(file["sha256"], json!(sha(&manifest)));
        assert_eq!(file["name"], "manifestacao.pdf");
        assert_eq!(again["tasks"][0]["attachments"][0]["state"], "present");
    }
    let repeated = revise(&mut store, &folder, &revision, false);
    assert_eq!(repeated["repeated"], true, "{repeated}");
    // There and changed: another plan.
    put(&folder, "manifestacao.pdf", &pdf("outra versão"));
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("plano diferente"), "{said}");
    std::fs::remove_file(folder.join("manifestacao.pdf")).unwrap();
    // Something left to attach: the file is needed, and said.
    store
        .conn
        .execute_batch(
            "DELETE FROM attachments WHERE owner_kind='task'; UPDATE plan_import_log SET attachments_step=0;",
        )
        .unwrap();
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("tasks[1].attachments[1]"), "{said}");
    assert!(said.contains("não existe"), "{said}");
}

/// LOW 4. The answer says where each file was read from: its absolute
/// path, in the dry run too, in the plan and in the revision.
///
/// Red on `2ad113b`: no path in the answer.
#[test]
fn the_answer_says_the_absolute_path_each_file_was_read_from() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    put(&folder, "anexos/manifestacao.pdf", &pdf("manifestação"));
    let plan = plan_with(json!([{"path": "anexos/manifestacao.pdf"}]), json!([]));
    let expected = std::path::absolute(folder.join("anexos").join("manifestacao.pdf"))
        .unwrap()
        .display()
        .to_string();
    for dry_run in [true, false] {
        let result = import(&mut store, &folder, &plan, dry_run);
        assert_eq!(
            result["document"]["attachments"][0]["path"],
            json!(expected),
            "{result}"
        );
    }
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&store);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}]));
    let expected = std::path::absolute(folder.join("parecer.pdf"))
        .unwrap()
        .display()
        .to_string();
    for dry_run in [true, false] {
        let result = revise(&mut store, &folder, &revision, dry_run);
        assert_eq!(
            entries(&result, "applied")[0]["attachment"]["path"],
            json!(expected),
            "{result}"
        );
    }
}

/// LOW 5. Several large plans published before the other computer
/// synchronises: the oldest entries leave the journal of the shared file
/// (its byte cap lowered here, as 64 MiB would be reached by about three
/// plans of 16 MiB), and the other computer takes the whole copy, with
/// every file whole and its own waiting change kept, with no card.
#[test]
fn several_large_plans_before_the_other_computer_synchronises_reach_it_whole() {
    let (dir, _path, mut a, mut b) = two();
    let folder = folder(dir.path());
    let number = crate::model::sample_capture().document_number;
    let sample = b.document_by_number_any(&number).unwrap().unwrap().0;
    b.save_note(sample, "Nota de B, ainda não sincronizada")
        .unwrap();
    crate::sharedfolder::set_journal_bytes_for_test(1024 * 1024);
    let requests = [
        "8a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c40",
        "8a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c41",
        "8a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c42",
        "8a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c43",
    ];
    let mut files = Vec::new();
    for (i, request) in requests.iter().enumerate() {
        let bytes = pdf_of_size(i as u8 + 10, 400 * 1024);
        put(&folder, &format!("lote-{i}.pdf"), &bytes);
        let mut plan = plan_with(json!([{"path": format!("lote-{i}.pdf")}]), json!([]));
        plan["request_id"] = json!(request);
        plan["document"]["title"] = json!(format!("Registro do lote {i}"));
        import(&mut a, &folder, &plan, false);
        fsync(&mut a);
        files.push(bytes);
    }
    let trimmed = crate::sharedfolder::journal_trimmed_for_test();
    fsync(&mut b);
    fsync(&mut a);
    crate::sharedfolder::set_journal_bytes_for_test(crate::sharedfolder::MAX_JOURNAL_BYTES);
    assert!(trimmed > 0, "the oldest entries left the journal");
    for (who, store) in [("a", &a), ("b", &b)] {
        for (i, (request, bytes)) in requests.iter().zip(&files).enumerate() {
            let id = store.document_of_request(request).unwrap().expect(who);
            assert_eq!(
                on(store, Owner::Document(id)),
                [(format!("lote-{i}.pdf"), bytes.clone(), String::new())],
                "{who}"
            );
        }
        let doc = store.document_by_number_any(&number).unwrap().unwrap().0;
        assert_eq!(
            store.load_document(doc).unwrap().note,
            "Nota de B, ainda não sincronizada",
            "{who}"
        );
        assert!(store.list_sync_conflicts().unwrap().is_empty(), "{who}");
    }
}

/// LOW 6. A file of a new record that the main computer refuses is named,
/// in words of a record (not of a conversation), and the record is not kept.
///
/// Red on `2ad113b`: "Um dos arquivos não pôde ser guardado, então a
/// conversa não foi guardada".
#[test]
fn a_record_file_the_main_computer_refuses_is_named() {
    let (dir, host, _server, mut client) = team();
    let folder = folder(dir.path());
    put(&folder, "a.pdf", &pdf("a"));
    put(&folder, "b.pdf", &pdf("b"));
    host.conn
        .execute_batch(
            "CREATE TRIGGER fail_second BEFORE INSERT ON attachments WHEN (SELECT count(*) FROM attachments) >= 1 BEGIN SELECT RAISE(ABORT,'segundo arquivo recusado'); END;",
        )
        .unwrap();
    let plan = plan_with(json!([{"path": "a.pdf"}, {"path": "b.pdf"}]), json!([]));
    let said = import_refusal(&mut client, &folder, &plan, false);
    assert!(said.contains("b.pdf"), "{said}");
    assert!(!said.contains("conversa"), "{said}");
    assert!(host.document_of_request(PLAN).unwrap().is_none());
}

/// LOW 6. In a revision on a connected computer, a file the main computer
/// may have stored (its answer could not be applied here) is not reported
/// as refused for good: the change stays pending, with its own motive, and
/// the same command, after synchronising, says it was applied by the run
/// before, with one copy only.
///
/// Red on `2ad113b`: `recusado_pelo_acervo`, settled, while the file is
/// on the main computer.
#[test]
fn a_revision_file_the_main_computer_may_have_stored_stays_pending() {
    let (dir, host, _server, mut client) = team();
    let folder = folder(dir.path());
    import(
        &mut client,
        &folder,
        &plan_with(json!([]), json!([])),
        false,
    );
    client.sync_from_host(false).unwrap();
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&client);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}]));
    client
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_here BEFORE INSERT ON attachments BEGIN SELECT RAISE(ABORT,'falha simulada ao aplicar a resposta'); END;",
        )
        .unwrap();
    let result = revise(&mut client, &folder, &revision, false);
    assert_eq!(
        paths(&result, "refused"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["motivo"], "gravada_sem_confirmacao", "{result}");
    assert!(refused["reason"].as_str().unwrap().contains("incroniz"));
    assert_eq!(
        names(&host, Owner::Document(record_id(&host))),
        ["parecer.pdf"]
    );
    client.conn.execute_batch("DROP TRIGGER fail_here").unwrap();
    let result = revise(&mut client, &folder, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document.attachments[1]"],
        "{result}"
    );
    assert!(entries(&result, "applied")[0]["reason"]
        .as_str()
        .unwrap()
        .contains("execução anterior"));
    assert_eq!(
        names(&host, Owner::Document(record_id(&host))),
        ["parecer.pdf"]
    );
    assert_eq!(
        names(&client, Owner::Document(record_id(&client))),
        ["parecer.pdf"]
    );
}

/// LOW 7. `--export-state` lists the files of each record and task: name,
/// SHA-256, size, description and whether it is in the Lixeira. The
/// digests of the items do not change when a file is attached.
///
/// Red on `2ad113b`: no `attachments` in the export.
#[test]
fn the_export_lists_the_files_of_each_item_and_keeps_the_digests() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    import(&mut store, &folder, &plan_with(json!([]), json!([])), false);
    let before = state(&store);
    let manifest = pdf("manifestação");
    let sheet = b"item;valor\n1;2\n".to_vec();
    let record = record_id(&store);
    store
        .add_attachment(
            Owner::Document(record),
            "manifestacao.pdf",
            DESCRIPTION,
            &manifest,
        )
        .unwrap();
    let on_task = store
        .add_attachment(Owner::Task(task_id(&store, 0)), "planilha.csv", "", &sheet)
        .unwrap();
    let after = state(&store);
    let doc = &after["documents"][0];
    assert_eq!(
        doc["content_sha256"],
        before["documents"][0]["content_sha256"]
    );
    assert_eq!(
        doc["attachments"],
        json!([{"name": "manifestacao.pdf", "sha256": sha(&manifest), "size": manifest.len(),
                "description": DESCRIPTION, "state": "present"}]),
        "{doc}"
    );
    let task = |answer: &Value| {
        answer["documents"][0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["uid"] == json!(uid(PLAN, 0)))
            .unwrap()
            .clone()
    };
    assert_eq!(
        task(&after)["content_sha256"],
        task(&before)["content_sha256"]
    );
    store
        .trash_item(crate::trash::Target {
            kind: crate::trash::Kind::Attachment,
            id: on_task,
        })
        .unwrap();
    let trashed = state(&store);
    assert_eq!(
        task(&trashed)["attachments"],
        json!([{"name": "planilha.csv", "sha256": sha(&sheet), "size": sheet.len(),
                "description": "", "state": "trashed"}])
    );
}

// ------------------------------------------ re-check of e687313 (R1, R3) --

/// R1. A change that stays pending run after run (here the main computer
/// out of reach each time) says, from its second pending run on, that
/// repeating may not solve it: check the item in the Ponte, or try again
/// with a new revision (a new `request_id`). Nothing is sent or queued
/// meanwhile, and when the main computer answers the same command applies it.
///
/// Red on `e687313`: every run says only "sincronize e repita".
#[test]
fn a_change_pending_again_says_to_check_the_item_or_use_a_new_request_id() {
    let (dir, host, server, mut client) = team();
    let folder = folder(dir.path());
    import(
        &mut client,
        &folder,
        &plan_with(json!([]), json!([])),
        false,
    );
    client.sync_from_host(false).unwrap();
    put(&folder, "parecer.pdf", &pdf("parecer"));
    let read = state(&client);
    let revision = attach_to_record(REVISION, &read, json!([{"path": "parecer.pdf"}]));
    let reason = |result: &Value| {
        entries(result, "refused")[0]["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    reach(&mut client, NOWHERE);
    let first = revise(&mut client, &folder, &revision, false);
    assert_eq!(
        paths(&first, "refused"),
        ["changes.document.attachments[1]"],
        "{first}"
    );
    assert!(!reason(&first).contains("request_id novo"), "{first}");
    for dry_run in [true, false] {
        let again = revise(&mut client, &folder, &revision, dry_run);
        assert_eq!(
            paths(&again, "refused"),
            ["changes.document.attachments[1]"],
            "{again}"
        );
        let said = reason(&again);
        assert!(
            said.contains("request_id novo") && said.contains("confira"),
            "{said}"
        );
    }
    assert!(names(&host, Owner::Document(record_id(&host))).is_empty());
    assert!(
        client.list_offline_outbox().unwrap().is_empty(),
        "nothing queued"
    );
    reach(&mut client, &format!("http://{}", server.local_addr()));
    let done = revise(&mut client, &folder, &revision, false);
    assert_eq!(
        paths(&done, "applied"),
        ["changes.document.attachments[1]"],
        "{done}"
    );
    assert_eq!(
        names(&host, Owner::Document(record_id(&host))),
        ["parecer.pdf"]
    );
}

/// R3. A file the library here refuses is never said to be maybe stored on
/// the main computer, whatever an earlier call left in
/// `may_be_stored_there`.
///
/// Red on `e687313`: the flag left by an earlier call is read as this one's.
#[test]
fn a_file_refused_here_is_never_said_maybe_stored_on_the_main_computer() {
    let (dir, mut store) = library();
    let folder = folder(dir.path());
    put(&folder, "a.pdf", &pdf("a"));
    let plan = plan_with(json!([]), json!([{"path": "a.pdf"}]));
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_files BEFORE INSERT ON attachments BEGIN SELECT RAISE(ABORT,'falha simulada'); END;",
        )
        .unwrap();
    store.may_be_stored_there = true;
    let said = import_refusal(&mut store, &folder, &plan, false);
    assert!(said.contains("não foi possível anexar"), "{said}");
    assert!(!said.contains("pode ter gravado"), "{said}");
}
