//! `--revise-plan` (item 1 of `PROPOSTA_LINHA_DE_COMANDO_PLANOS.md`, §4.2,
//! with the decisions of `decisoes-linha-de-comando.md`): a revision edits a
//! manual record and tasks that already exist, addressed by their stable
//! identity (the `reference` of the record and the `uid` of each task, as
//! `--export-state` gives them), each change carrying the `version` and the
//! `content_sha256` it read. Each change is accepted or refused alone, as
//! the screens decide (`edit_check`): the same content as read is accepted
//! even when only the version moved; another content is refused with
//! "alterado depois da leitura; leia de novo". Tests only.
//!
//! The revisions and the answers are handled as JSON, as the command reads
//! and writes them. Written before the code: on `cbb69c8` the module has
//! only its shape and every revision is refused as not implemented.
#![allow(clippy::all)]

use crate::f3a2_tests::{fsync, two};
use crate::manual::ManualFields;
use crate::plan_import::{parse_plan, uid};
use crate::plan_revision::parse_revision;
use crate::state_export::{export, CliOptions as ExportOptions, Filter};
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
use serde_json::{json, Value};

/// The plan that posted the record and its four tasks.
const PLAN: &str = "6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
/// The revisions (each one its own request id).
const REVISION: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
const REVISION_2: &str = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";

const ORIGINAL_TEXT: &str = "Texto original da reunião com o fornecedor.";
const NEW_TEXT: &str = "Texto corrigido: a orientação mudou com o documento interno.";

fn library() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
    (dir, store)
}

/// The plan of the case of §2: a record and four tasks.
fn posted_plan() -> Value {
    json!({
        "request_id": PLAN,
        "document": {
            "title": "Reunião com o fornecedor",
            "text": ORIGINAL_TEXT,
            "type": "reuniao",
            "origin": "Fornecedor X",
            "date": "2026-11-25"
        },
        "tasks": [
            {"title": "Examinar a proposta", "action": "examinar", "notes": "nota 1",
             "checklist": [[false, "Ler"], [false, "Anotar"]], "priority": "alta"},
            {"title": "Responder ao fornecedor", "action": "responder", "notes": "nota 2"},
            {"title": "Encaminhar à chefia", "action": "encaminhar", "notes": "nota 3"},
            {"title": "Acompanhar a entrega", "action": "acompanhar"}
        ]
    })
}
fn post(store: &mut Store) {
    let plan = parse_plan(&serde_json::to_vec(&posted_plan()).unwrap()).unwrap();
    store.import_plan(&plan, false).unwrap();
}

/// What `--export-state --pedido` answers now.
fn state(store: &Store, request: &str) -> Value {
    export(
        store,
        &ExportOptions {
            filter: Filter::Request(request.into()),
            with_text: false,
            output: String::new(),
        },
    )
    .unwrap()
}
/// The reading of the record, as a revision hands it back.
fn doc_reading(state: &Value) -> Value {
    let record = &state["documents"][0];
    json!({
        "reference": record["reference"],
        "version": record["version"],
        "content_sha256": record["content_sha256"],
    })
}
/// The reading of the task `index` of the plan.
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

fn revise(store: &mut Store, revision: &Value, dry_run: bool) -> Value {
    let parsed = parse_revision(&serde_json::to_vec(revision).unwrap()).unwrap();
    let result = store.revise_plan(&parsed, dry_run).unwrap();
    serde_json::to_value(&result).unwrap()
}
/// The refusal of a whole revision, at parsing or at running.
fn refusal(store: &mut Store, revision: &Value) -> String {
    match parse_revision(&serde_json::to_vec(revision).unwrap()) {
        Err(error) => format!("{error:#}"),
        Ok(parsed) => format!(
            "{:#}",
            store
                .revise_plan(&parsed, false)
                .err()
                .expect("the revision must be refused")
        ),
    }
}

fn task_of(store: &Store, index: usize) -> Task {
    let wanted = uid(PLAN, index);
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.uid == wanted)
        .expect("the task is active")
}
fn record_id(store: &Store) -> i64 {
    store
        .conn
        .query_row(
            "SELECT document_id FROM requests WHERE request_id=?1",
            [PLAN],
            |r| r.get(0),
        )
        .unwrap()
}
fn record_text(store: &Store) -> String {
    store.load_document(record_id(store)).unwrap().capture.text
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
/// What a dry run must leave as it was.
fn traces(store: &Store) -> (i64, usize, usize, bool) {
    (
        store.cabinet_revision().unwrap(),
        store.list_team_events(500).unwrap().len(),
        store.list_offline_outbox().unwrap().len(),
        store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='plan_revision_log')",
                [],
                |r| r.get(0),
            )
            .unwrap(),
    )
}

/// The revision of §6 step 2: the text of the record and the notes of the
/// first three tasks.
fn case_revision(read: &Value) -> Value {
    json!({
        "request_id": REVISION,
        "changes": {
            "document": with(doc_reading(read), json!({"text": NEW_TEXT})),
            "tasks": [
                with(task_reading(read, 0), json!({"set": {"notes": "nota 1 revista"}})),
                with(task_reading(read, 1), json!({"set": {"notes": "nota 2 revista"}})),
                with(task_reading(read, 2), json!({"set": {"notes": "nota 3 revista"}})),
            ]
        }
    })
}

// ------------------------------------------------------------ the case --

/// §6, step 2: a revision changes the text of the record and the notes of
/// three tasks; one of them was concluded on the phone after the reading.
/// That one is refused alone, with the message, and the others are applied.
#[test]
fn the_task_concluded_on_the_phone_is_refused_alone_and_the_others_are_applied() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    // The phone concludes the second task: a new version, another content.
    let phone = task_of(&store, 1).id;
    store.complete_task(phone).unwrap();

    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["dry_run"], false);
    assert_eq!(result["repeated"], false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[3]"],
        "{result}"
    );
    assert_eq!(paths(&result, "refused"), ["changes.tasks[2]"], "{result}");
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["uid"], json!(uid(PLAN, 1)));
    assert_eq!(refused["motivo"], "alterado_depois_da_leitura");
    assert!(
        refused["reason"]
            .as_str()
            .unwrap()
            .contains("alterado depois da leitura; leia de novo"),
        "{refused}"
    );
    assert!(refused["version_now"].as_i64() > refused["version_read"].as_i64());

    // What was applied is in the library; the phone's task kept its notes.
    assert_eq!(record_text(&store), NEW_TEXT);
    assert_eq!(task_of(&store, 0).notes, "nota 1 revista");
    assert_eq!(task_of(&store, 2).notes, "nota 3 revista");
    let concluded = task_of(&store, 1);
    assert_eq!(concluded.notes, "nota 2");
    assert_eq!(concluded.status, "concluida");
    // Only the notes changed in the tasks that were revised.
    let first = task_of(&store, 0);
    assert_eq!(first.title, "Examinar a proposta");
    assert_eq!(first.priority, "alta");
    assert_eq!(first.checklist.len(), 2);
    // Each applied change says what changed, from what to what.
    let applied = entries(&result, "applied");
    let diff = applied[1]["diff"].as_array().unwrap();
    assert_eq!(diff.len(), 1, "{diff:?}");
    let line = diff[0].as_str().unwrap();
    assert!(
        line.contains("notes") && line.contains("nota 1") && line.contains("nota 1 revista"),
        "{line}"
    );
    assert!(applied[0]["diff"][0].as_str().unwrap().contains("text"));
    // The record of the revision is named by its reference.
    assert_eq!(
        result["document"]["reference"],
        json!(format!("pedido:{PLAN}"))
    );
}

/// The previous text of an edited record stays readable in Versões.
#[test]
fn the_previous_text_of_the_record_stays_in_versoes() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"document": with(doc_reading(&read), json!({"text": NEW_TEXT, "title": "Reunião com o fornecedor (revista)"}))}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "applied"), ["changes.document"], "{result}");
    let id = record_id(&store);
    let detail = store.load_document(id).unwrap();
    assert_eq!(detail.capture.text, NEW_TEXT);
    assert_eq!(detail.capture.title, "Reunião com o fornecedor (revista)");
    let versions = store.capture_versions(id).unwrap();
    assert!(
        versions.iter().any(|v| v.capture.text == ORIGINAL_TEXT),
        "the previous text is still a version of the record"
    );
    assert!(versions.iter().any(|v| v.capture.text == NEW_TEXT));
    // The fields the revision did not name are kept.
    assert_eq!(detail.capture.metadata["origin"], "Fornecedor X");
    assert_eq!(detail.capture.metadata["document_date"], "2026-11-25");
    assert_eq!(detail.capture.metadata["manual_kind"], "reuniao");
    // The reference of the record does not move with the edit.
    assert_eq!(
        state(&store, PLAN)["documents"][0]["reference"],
        json!(format!("pedido:{PLAN}"))
    );
}

// --------------------------------------------- the version and the content --

/// A version that moved while the content stayed (a replay, a stamp) is
/// accepted, for the record and for a task, as the screens accept it.
#[test]
fn a_version_that_moved_with_the_same_content_is_accepted() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let task = task_of(&store, 0).id;
    let record = record_id(&store);
    let tx = store.conn.transaction().unwrap();
    crate::intranet::record_mutation(&tx, "Teste", "task", task, None, "teste", None, "").unwrap();
    crate::intranet::record_mutation(&tx, "Teste", "document", record, None, "teste", None, "")
        .unwrap();
    tx.commit().unwrap();
    let now = state(&store, PLAN);
    assert!(task_reading(&now, 0)["version"].as_i64() > task_reading(&read, 0)["version"].as_i64());
    assert_eq!(
        task_reading(&now, 0)["content_sha256"],
        task_reading(&read, 0)["content_sha256"]
    );

    let revision = json!({
        "request_id": REVISION,
        "changes": {
            "document": with(doc_reading(&read), json!({"origin": "Fornecedor X (diretoria)"})),
            "tasks": [with(task_reading(&read, 0), json!({"set": {"priority": "urgente"}}))]
        }
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]"],
        "{result}"
    );
    assert!(entries(&result, "refused").is_empty());
    let applied = &entries(&result, "applied")[1];
    assert!(applied["version_now"].as_i64() > applied["version_read"].as_i64());
    assert_eq!(task_of(&store, 0).priority, "urgente");
    assert_eq!(
        store.load_document(record).unwrap().capture.metadata["origin"],
        "Fornecedor X (diretoria)"
    );
}

/// The content of the record changed after the reading (edited on another
/// screen): the edit of the record is refused, the task change still goes.
#[test]
fn a_record_edited_after_the_reading_is_refused_alone() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    store
        .update_manual_document(
            record_id(&store),
            &ManualFields {
                kind: "reuniao".into(),
                title: "Reunião com o fornecedor".into(),
                origin: "Fornecedor X".into(),
                document_date: "2026-11-25".into(),
                text: "Editado na tela depois da leitura.".into(),
            },
        )
        .unwrap();
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
    assert_eq!(
        entries(&result, "refused")[0]["motivo"],
        "alterado_depois_da_leitura"
    );
    assert_eq!(record_text(&store), "Editado na tela depois da leitura.");
    assert_eq!(paths(&result, "applied").len(), 3);
}

// ------------------------------------------------------ what is refused --

/// Only a manual record is edited: a SIGADOC document, an imported e-mail
/// and an imported conversation are refused (each change alone).
#[test]
fn a_record_that_is_not_a_manual_record_is_refused() {
    let (_dir, mut store) = library();
    store
        .import_capture(&crate::model::sample_capture())
        .unwrap();
    let imported = |store: &mut Store, kind: &str, from: &str, title: &str| {
        let fields = ManualFields {
            kind: kind.into(),
            title: title.into(),
            origin: "alguém".into(),
            document_date: String::new(),
            text: "Texto importado.".into(),
        };
        let mut extra = std::collections::BTreeMap::new();
        extra.insert("imported_from".to_owned(), from.to_owned());
        let capture = fields.capture_with(
            crate::model::MANUAL_PENDING,
            "",
            uuid::Uuid::new_v4().to_string(),
            extra,
        );
        store.import_capture(&capture).unwrap();
    };
    imported(
        &mut store,
        "email",
        "conta de e-mail (IMAP)",
        "E-mail importado",
    );
    imported(
        &mut store,
        "whatsapp",
        "whatsapp-colado",
        "Conversa importada",
    );
    let all = export(
        &store,
        &ExportOptions {
            filter: Filter::All,
            with_text: false,
            output: String::new(),
        },
    )
    .unwrap();
    let documents = all["documents"].as_array().unwrap();
    assert_eq!(documents.len(), 3);
    for (n, record) in documents.iter().enumerate() {
        let request = [REVISION, REVISION_2, "c3d4e5f6-a7b8-4c9d-8e0f-2a3b4c5d6e7f"][n];
        let revision = json!({
            "request_id": request,
            "changes": {"document": {
                "reference": record["reference"],
                "version": record["version"],
                "content_sha256": record["content_sha256"],
                "title": "Título trocado pela revisão"
            }}
        });
        let result = revise(&mut store, &revision, false);
        assert!(entries(&result, "applied").is_empty(), "{result}");
        assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
        assert_eq!(
            entries(&result, "refused")[0]["motivo"],
            "nao_manual",
            "{result}"
        );
    }
    assert!(store
        .list_documents("")
        .unwrap()
        .iter()
        .all(|d| d.title != "Título trocado pela revisão"));
}

/// A task uid held by two rows: that change is refused, as the screens
/// refuse it (F3.2), and the others go.
#[test]
fn a_task_uid_on_two_rows_is_refused_alone() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let id = task_of(&store, 2).id;
    store
        .conn
        .execute(
            "INSERT INTO tasks(document_id,payload,uid) SELECT document_id,payload,uid FROM tasks WHERE id=?1",
            [id],
        )
        .unwrap();
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[3]"], "{result}");
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["motivo"], "uid_repetido");
    assert!(
        refused["reason"]
            .as_str()
            .unwrap()
            .contains("tarefa duplicada"),
        "{refused}"
    );
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[2]"]
    );
    let notes: Vec<String> = store
        .conn
        .prepare("SELECT payload FROM tasks WHERE uid=?1")
        .unwrap()
        .query_map([uid(PLAN, 2)], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|b| {
            let task: Task =
                serde_json::from_slice(&crate::protection::unseal(&b.unwrap()).unwrap()).unwrap();
            task.notes
        })
        .collect();
    assert_eq!(notes, ["nota 3", "nota 3"], "neither row was written");
}

// --------------------------------------------------- status and set --

/// `status` concludes and reopens (as the list does), and `set` changes
/// only the fields it lists; the checklist is replaced whole.
#[test]
fn status_concludes_and_reopens_and_set_changes_only_what_it_lists() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let before = task_of(&store, 0);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [
            with(task_reading(&read, 0), json!({"set": {"checklist": [[true, "Lido"]], "due_date": "2026-12-05"}})),
            with(task_reading(&read, 3), json!({"status": "concluida"})),
        ]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.tasks[1]", "changes.tasks[2]"],
        "{result}"
    );
    let after = task_of(&store, 0);
    assert_eq!(after.checklist, vec![(true, "Lido".to_owned())]);
    assert_eq!(after.due_date, "2026-12-05");
    assert_eq!(
        Task {
            checklist: before.checklist.clone(),
            due_date: before.due_date.clone(),
            ..after.clone()
        },
        before,
        "nothing else of the task changed"
    );
    let done = task_of(&store, 3);
    assert_eq!(done.status, "concluida");
    assert!(done.completed_at.is_some());

    // Reopened by a second revision, on what it read now.
    let now = state(&store, PLAN);
    let reopen = json!({
        "request_id": REVISION_2,
        "changes": {"tasks": [with(task_reading(&now, 3), json!({"status": "pendente"}))]}
    });
    let result = revise(&mut store, &reopen, false);
    assert_eq!(paths(&result, "applied"), ["changes.tasks[1]"], "{result}");
    let reopened = task_of(&store, 3);
    assert_eq!(reopened.status, "pendente");
    assert_eq!(reopened.completed_at, None);
}

/// A change that asks for what the item already is writes nothing and is
/// said as such, whatever the reading.
#[test]
fn a_change_that_is_already_there_writes_nothing() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let version = store
        .item_version("task", task_of(&store, 1).id)
        .unwrap()
        .version;
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 1), json!({"set": {"notes": "nota 2"}}))]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(
        paths(&result, "unchanged"),
        ["changes.tasks[1]"],
        "{result}"
    );
    assert!(entries(&result, "applied").is_empty());
    assert_eq!(
        store
            .item_version("task", task_of(&store, 1).id)
            .unwrap()
            .version,
        version
    );
}

// ------------------------------------------------------------ Lixeira --

/// `trash` and `trash_document` send to the Lixeira, never delete: the
/// person restores them there.
#[test]
fn trash_sends_to_the_lixeira_and_the_person_restores() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let id = task_of(&store, 3).id;
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 3), json!({"trash": true}))]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "applied"), ["changes.tasks[1]"], "{result}");
    assert_eq!(entries(&result, "applied")[0]["operation"], "trash");
    assert!(crate::trash::contains(&store.conn, Kind::Task, id).unwrap());
    store
        .restore_item(Target {
            kind: Kind::Task,
            id,
        })
        .unwrap();
    assert_eq!(task_of(&store, 3).title, "Acompanhar a entrega");

    let now = state(&store, PLAN);
    let record = record_id(&store);
    let revision = json!({
        "request_id": REVISION_2,
        "changes": {"document": doc_reading(&now), "trash_document": true}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "applied"), ["changes.document"], "{result}");
    assert_eq!(entries(&result, "applied")[0]["operation"], "trash");
    assert!(crate::trash::contains(&store.conn, Kind::Document, record).unwrap());
    // In the Lixeira, never deleted: the row is there.
    assert_eq!(
        state(&store, PLAN)["documents"][0]["state"],
        json!("trashed")
    );
    store
        .restore_item(Target {
            kind: Kind::Document,
            id: record,
        })
        .unwrap();
    assert_eq!(record_text(&store), ORIGINAL_TEXT);
    assert_eq!(task_of(&store, 0).title, "Examinar a proposta");
}

// ------------------------------------------------------------ dry run --

/// The dry run gives the same report, with the diff, and writes nothing.
#[test]
fn the_dry_run_writes_nothing_and_shows_the_diff() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    store.complete_task(task_of(&store, 1).id).unwrap();
    let before = traces(&store);
    let simulated = revise(&mut store, &case_revision(&read), true);
    assert_eq!(
        traces(&store),
        before,
        "nothing written, not even the receipt"
    );
    assert_eq!(simulated["dry_run"], true);
    assert_eq!(
        paths(&simulated, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[3]"],
        "{simulated}"
    );
    assert_eq!(paths(&simulated, "refused"), ["changes.tasks[2]"]);
    let line = entries(&simulated, "applied")[2]["diff"][0]
        .as_str()
        .unwrap();
    assert!(
        line.contains("nota 3") && line.contains("nota 3 revista"),
        "{line}"
    );
    let text_line = entries(&simulated, "applied")[0]["diff"][0]
        .as_str()
        .unwrap();
    assert!(text_line.starts_with("text"), "{text_line}");
    assert_eq!(record_text(&store), ORIGINAL_TEXT);
    assert_eq!(task_of(&store, 0).notes, "nota 1");
    // The run after it does what the simulation said.
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(paths(&result, "applied"), paths(&simulated, "applied"));
    assert_eq!(paths(&result, "refused"), paths(&simulated, "refused"));
}

// ------------------------------------------------------------ receipt --

/// The same revision again answers what was recorded and applies nothing,
/// even when the items changed since.
#[test]
fn repeating_the_revision_returns_the_recorded_result_and_applies_nothing() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let first = revise(&mut store, &case_revision(&read), false);
    // The person edits a revised task after the revision.
    let mut task = task_of(&store, 0);
    task.notes = "nota editada depois".into();
    store.save_task(&task).unwrap();
    let before = traces(&store);
    let again = revise(&mut store, &case_revision(&read), false);
    assert_eq!(again["repeated"], true, "{again}");
    assert_eq!(paths(&again, "applied"), paths(&first, "applied"));
    assert_eq!(paths(&again, "refused"), paths(&first, "refused"));
    assert_eq!(traces(&store), before, "nothing applied again");
    assert_eq!(task_of(&store, 0).notes, "nota editada depois");
    // A dry run of it says the same.
    let simulated = revise(&mut store, &case_revision(&read), true);
    assert_eq!(simulated["repeated"], true);
    assert_eq!(simulated["dry_run"], true);
}

/// The same request id with another content is refused before anything is
/// written; and a revision never takes the request id of an `--import-plan`
/// (nor an import the one of a revision).
#[test]
fn a_request_id_used_with_other_content_or_by_an_import_is_refused() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    revise(&mut store, &case_revision(&read), false);
    let mut changed = case_revision(&read);
    changed["changes"]["tasks"][0]["set"]["notes"] = json!("outra nota");
    let before = traces(&store);
    let said = refusal(&mut store, &changed);
    assert!(said.contains("request_id"), "{said}");
    assert!(said.contains("revisão diferente"), "{said}");
    assert_eq!(traces(&store), before);

    // The request id of the plan that posted the record.
    let mut taken = case_revision(&read);
    taken["request_id"] = json!(PLAN);
    let said = refusal(&mut store, &taken);
    assert!(said.contains("--import-plan"), "{said}");
    assert_eq!(task_of(&store, 0).notes, "nota 1 revista");

    // An import with the request id of the revision.
    let mut plan = posted_plan();
    plan["request_id"] = json!(REVISION);
    let parsed = parse_plan(&serde_json::to_vec(&plan).unwrap()).unwrap();
    let said = format!("{:#}", store.import_plan(&parsed, false).unwrap_err());
    assert!(said.contains("--revise-plan"), "{said}");
}

// -------------------------------------------------------------- the file --

/// Strict JSON: unknown fields refused, each problem named by its field and
/// position (counted from 1), nothing written.
#[test]
fn the_file_is_strict_and_every_problem_names_its_field() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let base = || case_revision(&read);
    let cases: Vec<(Value, &str)> = vec![
        (
            {
                let mut v = base();
                v["changes"]["tasks"][1]["set"]["nota"] = json!("x");
                v
            },
            "changes.tasks[2].set: campo desconhecido \"nota\"",
        ),
        (
            {
                let mut v = base();
                v["changes"]["tasks"][2]
                    .as_object_mut()
                    .unwrap()
                    .remove("content_sha256");
                v
            },
            "changes.tasks[3].content_sha256: campo obrigatório",
        ),
        (
            {
                let mut v = base();
                v["changes"]["tasks"][0]["status"] = json!("feita");
                v
            },
            "changes.tasks[1].status",
        ),
        (
            {
                let mut v = base();
                v["changes"]["tasks"][0]["trash"] = json!(true);
                v
            },
            "changes.tasks[1]",
        ),
        (
            {
                let mut v = base();
                v["changes"]["tasks"][1]["set"]["due_date"] = json!("05/12/2026");
                v
            },
            "changes.tasks[2].set.due_date",
        ),
        (
            {
                let mut v = base();
                v["changes"]["document"]["version"] = json!("3");
                v
            },
            "changes.document.version",
        ),
        (
            {
                let mut v = base();
                v["changes"]["document"]["reference"] = json!("MANUAL-2026/0008");
                v
            },
            "changes.document.reference",
        ),
        (
            {
                let mut v = base();
                v["changes"]["tasks"][2]["uid"] = v["changes"]["tasks"][0]["uid"].clone();
                v
            },
            "changes.tasks[3].uid",
        ),
        (
            {
                let mut v = base();
                v["changes"]["trash_document"] = json!(true);
                v
            },
            "trash_document",
        ),
        (
            {
                let mut v = base();
                v["document_number"] = json!("MANUAL-2026/0008");
                v
            },
            "campo desconhecido \"document_number\"",
        ),
        (
            json!({"request_id": REVISION, "changes": {}}),
            "nenhuma mudança",
        ),
        (
            {
                let mut v = base();
                v["changes"].as_object_mut().unwrap().remove("document");
                v["tasks"] = json!([{"title": "Nova", "action": "examinar"}]);
                v
            },
            "changes.document",
        ),
        (
            {
                let mut v = base();
                v["tasks"] = json!([{"title": "Nova", "action": "inventada"}]);
                v
            },
            "tasks[1].action",
        ),
    ];
    let before = traces(&store);
    for (revision, expected) in cases {
        let said = refusal(&mut store, &revision);
        assert!(said.contains(expected), "expected {expected:?} in: {said}");
    }
    assert_eq!(traces(&store), before);
    // `--import-plan` does not take `changes`: it only creates.
    let mut plan = posted_plan();
    plan["changes"] = json!({});
    let said = format!(
        "{:#}",
        parse_plan(&serde_json::to_vec(&plan).unwrap()).unwrap_err()
    );
    assert!(said.contains("campo desconhecido \"changes\""), "{said}");
}

// ----------------------------------------------------------- new tasks --

/// New tasks of a revision are created as `--import-plan` creates them, on
/// the record of the revision, once.
#[test]
fn new_tasks_are_created_on_the_record_as_the_import_creates_them() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"document": doc_reading(&read)},
        "tasks": [{"title": "Conferir o documento interno", "action": "examinar", "priority": "alta"}]
    });
    let simulated = revise(&mut store, &revision, true);
    assert_eq!(
        simulated["new_tasks"]["tasks"][0]["state"], "to_create",
        "{simulated}"
    );
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "applied"), ["tasks"], "{result}");
    assert_eq!(result["new_tasks"]["tasks"][0]["created_now"], true);
    let created = store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.uid == uid(REVISION, 0))
        .expect("the new task, with the uid derived from the revision");
    assert_eq!(created.document_id, Some(record_id(&store)));
    assert_eq!(created.priority, "alta");
    // `--export-state --pedido` with the revision's request id finds it.
    let by_revision = state(&store, REVISION);
    assert_eq!(by_revision["documents"].as_array().unwrap().len(), 1);
    // Repeated: not created twice.
    let again = revise(&mut store, &revision, false);
    assert_eq!(again["repeated"], true);
    let count = store
        .list_tasks()
        .unwrap()
        .iter()
        .filter(|t| t.uid == uid(REVISION, 0))
        .count();
    assert_eq!(count, 1);
}

/// The example of `CONTRIBUINDO.md` (`tests/fixtures/revise-plan-exemplo.json`)
/// is a valid file, names the items of `import-plan-exemplo.json` by their
/// identities and, with the readings of `--export-state` in it, applies.
#[test]
fn the_example_revision_applies_to_the_example_plan_once_read() {
    const IMPORT: &str = include_str!("../tests/fixtures/import-plan-exemplo.json");
    const EXAMPLE: &str = include_str!("../tests/fixtures/revise-plan-exemplo.json");
    const REQUEST: &str = "47f3f62f-404c-4931-ae04-bc7eb1108c07";
    crate::plan_revision::check_revision(&parse_revision(EXAMPLE.as_bytes()).unwrap()).unwrap();
    let (_dir, mut store) = library();
    store
        .import_plan(&serde_json::from_str(IMPORT).unwrap(), false)
        .unwrap();
    let read = state(&store, REQUEST);
    let record = &read["documents"][0];
    let mut revision: Value = serde_json::from_str(EXAMPLE).unwrap();
    assert_eq!(
        revision["changes"]["document"]["reference"],
        record["reference"]
    );
    revision["changes"]["document"]["version"] = record["version"].clone();
    revision["changes"]["document"]["content_sha256"] = record["content_sha256"].clone();
    for (n, change) in revision["changes"]["tasks"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        assert_eq!(change["uid"], json!(uid(REQUEST, n)));
        let task = record["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["uid"] == change["uid"])
            .unwrap();
        change["version"] = task["version"].clone();
        change["content_sha256"] = task["content_sha256"].clone();
    }
    let result = revise(&mut store, &revision, false);
    assert_eq!(
        paths(&result, "applied"),
        [
            "changes.document",
            "changes.tasks[1]",
            "changes.tasks[2]",
            "tasks"
        ],
        "{result}"
    );
    assert!(entries(&result, "refused").is_empty());
}

/// A change the store itself refuses (here: concluding a task whose
/// dependency is open, as the list refuses it) is refused alone, with the
/// message of the screen.
#[test]
fn a_change_the_store_refuses_is_refused_alone_with_its_message() {
    let (_dir, mut store) = library();
    post(&mut store);
    let first = task_of(&store, 0).id;
    let mut fourth = task_of(&store, 3);
    fourth.dependencies = vec![first];
    store.save_task(&fourth).unwrap();
    let read = state(&store, PLAN);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [
            with(task_reading(&read, 3), json!({"status": "concluida"})),
            with(task_reading(&read, 2), json!({"set": {"notes": "nota 3 revista"}})),
        ]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[1]"], "{result}");
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["motivo"], "recusado_pelo_acervo");
    assert!(
        refused["reason"]
            .as_str()
            .unwrap()
            .contains("Conclua as tarefas anteriores"),
        "{refused}"
    );
    assert_eq!(paths(&result, "applied"), ["changes.tasks[2]"]);
    assert_eq!(task_of(&store, 3).status, "pendente");
    assert_eq!(task_of(&store, 2).notes, "nota 3 revista");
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

/// On a computer connected to a main one each change is sent to the main
/// computer, as the screens send it; the task concluded there (by the
/// phone, which talks to it) is refused alone.
#[test]
fn on_a_connected_computer_each_change_goes_to_the_main_one() {
    let (_dir, mut host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    let there = task_of(&host, 1).id;
    host.complete_task(there).unwrap();
    client.sync_from_host(false).unwrap();
    let result = revise(&mut client, &case_revision(&read), false);
    assert_eq!(result["ids_provisional"], true);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[3]"],
        "{result}"
    );
    assert_eq!(paths(&result, "refused"), ["changes.tasks[2]"]);
    assert_eq!(record_text(&host), NEW_TEXT);
    assert_eq!(task_of(&host, 0).notes, "nota 1 revista");
    assert_eq!(task_of(&host, 2).notes, "nota 3 revista");
    let concluded = task_of(&host, 1);
    assert_eq!(concluded.notes, "nota 2");
    assert_eq!(concluded.status, "concluida");
    let versions = host.capture_versions(record_id(&host)).unwrap();
    assert!(versions.iter().any(|v| v.capture.text == ORIGINAL_TEXT));
}

// ------------------------------------------------------- shared folder --

/// In shared-folder mode each change is an ordinary queued change, as the
/// screens make it: the revision reaches the second library and no card is
/// made on either; the task concluded on the other computer is refused.
#[test]
fn in_a_shared_folder_the_revision_reaches_the_other_library_without_cards() {
    let (_dir, _path, mut a, mut b) = two();
    post(&mut a);
    fsync(&mut a);
    fsync(&mut b);
    let read = state(&a, PLAN);
    // Concluded on the other side (the phone of B), then exchanged.
    let there = task_of(&b, 1).id;
    b.complete_task(there).unwrap();
    fsync(&mut b);
    fsync(&mut a);

    let result = revise(&mut a, &case_revision(&read), false);
    assert_eq!(result["ids_provisional"], true);
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]", "changes.tasks[3]"],
        "{result}"
    );
    assert_eq!(paths(&result, "refused"), ["changes.tasks[2]"]);
    assert!(!a.list_offline_outbox().unwrap().is_empty(), "queued");
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("a", &a), ("b", &b)] {
        assert_eq!(record_text(store), NEW_TEXT, "{who}");
        assert_eq!(task_of(store, 0).notes, "nota 1 revista", "{who}");
        assert_eq!(task_of(store, 2).notes, "nota 3 revista", "{who}");
        let concluded = task_of(store, 1);
        assert_eq!(concluded.notes, "nota 2", "{who}");
        assert_eq!(concluded.status, "concluida", "{who}");
        assert!(
            store.list_sync_conflicts().unwrap().is_empty(),
            "{who}: {:?}",
            store.list_sync_conflicts().unwrap()
        );
        let versions = store.capture_versions(record_id(store)).unwrap();
        assert!(
            versions.iter().any(|v| v.capture.text == ORIGINAL_TEXT),
            "{who}"
        );
    }
    assert!(a.list_offline_outbox().unwrap().is_empty());
}

// ------------------------------------------------------- the command --

/// The options, and the `--saida` file created before the library is
/// looked at.
#[test]
fn the_command_line_is_checked_and_the_output_comes_first() {
    use crate::plan_revision::{execute, parse_cli};
    let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let options = parse_cli(&args(&["--dry-run", "r.json", "--saida", "s.json"])).unwrap();
    assert_eq!(options.file, "r.json");
    assert!(options.dry_run);
    assert_eq!(options.output.as_deref(), Some("s.json"));
    for (list, expected) in [
        (&["r.json", "--sim"][..], "Opção desconhecida: --sim"),
        (&["--dry-run"][..], "Informe o nome do arquivo"),
        (&["a.json", "b.json"][..], "Informe um só arquivo"),
        (
            &["r.json", "--saida"][..],
            "Informe o arquivo depois de --saida",
        ),
    ] {
        let said = parse_cli(&args(list)).unwrap_err().to_string();
        assert!(said.contains(expected), "{list:?}: {said}");
        assert!(said.contains("Uso: --revise-plan"), "{said}");
    }

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("dados");
    let file = dir.path().join("revisao.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&json!({"request_id": REVISION, "changes": {"tasks": [
            {"uid": uid(PLAN, 0), "version": 1, "content_sha256": "0".repeat(64), "set": {"notes": "x"}}
        ]}}))
        .unwrap(),
    )
    .unwrap();
    let out = dir.path().join("saida.json");
    let options = crate::plan_revision::CliOptions {
        file: file.display().to_string(),
        dry_run: false,
        output: Some(out.display().to_string()),
    };
    let error = execute(
        &options,
        &crate::cli_output::Place::folder(&data),
        &mut Vec::new(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("Ainda não há acervo"), "{error}");
    assert!(!data.join("acervo.sqlite3").exists());
    let answer: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(answer["ok"], false);

    // A revision with a refused change: the whole report, then exit code 8.
    let mut store = Store::open(&data.join("acervo.sqlite3")).unwrap();
    post(&mut store);
    drop(store);
    let out = dir.path().join("saida-2.json");
    let options = crate::plan_revision::CliOptions {
        output: Some(out.display().to_string()),
        ..options
    };
    let mut stdout = Vec::new();
    let error = execute(
        &options,
        &crate::cli_output::Place::folder(&data),
        &mut stdout,
    )
    .unwrap_err();
    assert_eq!(crate::cli_output::motivo_of(&error), "mudancas_recusadas");
    let refusal = error
        .downcast_ref::<crate::cli_output::Refusal>()
        .expect("a refusal with its exit code");
    assert_eq!(refusal.exit_code, crate::plan_revision::EXIT_SOME_REFUSED);
    let answer: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    assert_eq!(answer["ok"], true);
    assert_eq!(paths(&answer, "refused"), ["changes.tasks[1]"]);
    assert_eq!(answer["content_in_clear"], true);
}

// ------------------------------------------------- the review of 263b8e7 --

/// Runs `edit` on the library between the check of the next change and
/// its write: what a save of the window does when it lands there.
fn between_check_and_write(edit: impl FnOnce(&mut Store) + 'static) {
    crate::plan_revision::hooks::BEFORE_WRITE.with(|h| *h.borrow_mut() = Some(Box::new(edit)));
}

/// A3. `status` alone is written on the version it checked: a save of the
/// window between the check and the write refuses it, as the screens do.
///
/// Red on `263b8e7`: `complete_task` reads the task again and concludes it.
#[test]
fn status_alone_is_refused_when_the_task_changed_between_check_and_write() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let id = task_of(&store, 3).id;
    between_check_and_write(move |store| {
        let mut task = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        task.notes = "anotada na janela".into();
        store.save_task(&task).unwrap();
    });
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 3), json!({"status": "concluida"}))]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[1]"], "{result}");
    assert_eq!(
        entries(&result, "refused")[0]["motivo"],
        "alterado_depois_da_leitura"
    );
    let task = task_of(&store, 3);
    assert_eq!(task.status, "pendente");
    assert_eq!(task.notes, "anotada na janela");
}

/// A4. The refusal of a versioned save (here, the task changed between the
/// check and the write) is said with the motive and the words of the rule.
///
/// Red on `263b8e7`: it comes as `recusado_pelo_acervo`, "Conflito de
/// edição simultânea".
#[test]
fn a_version_refusal_is_said_as_changed_after_the_reading() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let id = task_of(&store, 0).id;
    between_check_and_write(move |store| {
        let mut task = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        task.title = "Renomeada na janela".into();
        store.save_task(&task).unwrap();
    });
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    let result = revise(&mut store, &revision, false);
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["motivo"], "alterado_depois_da_leitura", "{result}");
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .starts_with("alterado depois da leitura; leia de novo"));
    assert_eq!(task_of(&store, 0).title, "Renomeada na janela");
    assert_eq!(task_of(&store, 0).notes, "nota 1");
}

/// A2. The record is checked and written with no gap: a save of the window
/// between the check and the write refuses the edit, and the fields the
/// revision did not name are never written back to what was read.
///
/// Red on `263b8e7`: the edit is applied with the fields read before, and
/// the origin saved in the window goes back to the old one.
#[test]
fn the_record_edit_is_refused_when_the_record_changed_between_check_and_write() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let record = record_id(&store);
    between_check_and_write(move |store| {
        store
            .update_manual_document(
                record,
                &ManualFields {
                    kind: "reuniao".into(),
                    title: "Reunião com o fornecedor".into(),
                    origin: "Origem corrigida na janela".into(),
                    document_date: "2026-11-25".into(),
                    text: ORIGINAL_TEXT.into(),
                },
            )
            .unwrap();
    });
    let revision = json!({
        "request_id": REVISION,
        "changes": {"document": with(doc_reading(&read), json!({"text": NEW_TEXT}))}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
    assert_eq!(
        entries(&result, "refused")[0]["motivo"],
        "alterado_depois_da_leitura"
    );
    let detail = store.load_document(record).unwrap();
    assert_eq!(detail.capture.text, ORIGINAL_TEXT);
    assert_eq!(
        detail.capture.metadata["origin"],
        "Origem corrigida na janela"
    );
}

/// A2. The same for the Lixeira: the record and a task changed between the
/// check and the write are not sent there.
///
/// Red on `263b8e7`: both go to the Lixeira.
#[test]
fn the_lixeira_is_refused_when_the_item_changed_between_check_and_write() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let id = task_of(&store, 3).id;
    between_check_and_write(move |store| {
        let mut task = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        task.notes = "anotada na janela".into();
        store.save_task(&task).unwrap();
    });
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 3), json!({"trash": true}))]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[1]"], "{result}");
    assert!(!crate::trash::contains(&store.conn, Kind::Task, id).unwrap());

    let now = state(&store, PLAN);
    let record = record_id(&store);
    between_check_and_write(move |store| {
        store.save_note(record, "Nota escrita na janela").unwrap();
        store
            .update_manual_document(
                record,
                &ManualFields {
                    kind: "reuniao".into(),
                    title: "Reunião com o fornecedor (janela)".into(),
                    origin: "Fornecedor X".into(),
                    document_date: "2026-11-25".into(),
                    text: ORIGINAL_TEXT.into(),
                },
            )
            .unwrap();
    });
    let revision = json!({
        "request_id": REVISION_2,
        "changes": {"document": doc_reading(&now), "trash_document": true}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
    assert!(!crate::trash::contains(&store.conn, Kind::Document, record).unwrap());
}

/// A1. On a connected computer the revision first brings what the main
/// computer has: a record and a task changed there after the reading are
/// refused, never written over.
///
/// Red on `263b8e7`: checked against the copy of this computer only, the
/// record edit and the Lixeira are applied there.
#[test]
fn a_connected_computer_brings_the_main_one_before_checking() {
    let (_dir, mut host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    // A colleague (or the phone) changes the record and a task there.
    let record = record_id(&host);
    host.update_manual_document(
        record,
        &ManualFields {
            kind: "reuniao".into(),
            title: "Reunião com o fornecedor".into(),
            origin: "Fornecedor X".into(),
            document_date: "2026-11-25".into(),
            text: "Escrito no principal.".into(),
        },
    )
    .unwrap();
    let mut task = task_of(&host, 3);
    task.notes = "anotada no principal".into();
    host.save_task(&task).unwrap();
    let revision = json!({
        "request_id": REVISION,
        "changes": {
            "document": with(doc_reading(&read), json!({"text": NEW_TEXT})),
            "tasks": [with(task_reading(&read, 3), json!({"trash": true}))]
        }
    });
    let result = revise(&mut client, &revision, false);
    assert_eq!(
        paths(&result, "refused"),
        ["changes.document", "changes.tasks[1]"],
        "{result}"
    );
    assert_eq!(record_text(&host), "Escrito no principal.");
    assert_eq!(task_of(&host, 3).notes, "anotada no principal");
    // The notice reflects the refusal of both changes after checking the host.
    let notices = result["avisos"].as_array().expect("avisos");
    assert!(
        notices.iter().any(|n| n.as_str().unwrap().contains(
            "Nenhuma mudança desta revisão foi confirmada como aplicada no computador principal"
        )),
        "{result}"
    );
}

/// A5. In the team modes the answer says that what was applied is queued
/// (or sent) and that `--sync` comes before `--export-state` and before the
/// revision; alone, it says nothing of the kind.
///
/// Red on `263b8e7`: there is no notice.
#[test]
fn the_answer_says_how_the_team_receives_the_changes() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    let alone = revise(&mut store, &revision, true);
    assert_eq!(alone["avisos"], json!([]), "{alone}");

    let (_dir, _path, mut a, mut b) = two();
    post(&mut a);
    fsync(&mut a);
    fsync(&mut b);
    let read = state(&a, PLAN);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    let result = revise(&mut a, &revision, false);
    let notices = result["avisos"].as_array().expect("avisos");
    assert!(
        notices.iter().any(|n| {
            let n = n.as_str().unwrap();
            n.contains("fila") && n.contains("--sync")
        }),
        "{result}"
    );
}

/// A6. An item whose `--export-state` gave no digest (`content_sha256:
/// null`) is refused with its own motive, never as changed after the
/// reading; the file may hand the `null` back.
///
/// Red on `263b8e7`: `null` is refused as a file error, and a digest of 64
/// digits is refused as "alterado depois da leitura".
#[test]
fn an_item_without_a_digest_is_refused_as_such() {
    let (_dir, mut store) = library();
    post(&mut store);
    // The second task depends on the first, whose uid is lost (a library
    // damaged): nothing stable names the dependency.
    let first = task_of(&store, 0).id;
    let mut second = task_of(&store, 1);
    second.dependencies = vec![first];
    store.save_task(&second).unwrap();
    store
        .conn
        .execute("UPDATE tasks SET uid='' WHERE id=?1", [first])
        .unwrap();
    let read = state(&store, PLAN);
    let reading = task_reading(&read, 1);
    assert_eq!(reading["content_sha256"], Value::Null);
    for (request, digest) in [(REVISION, Value::Null), (REVISION_2, json!("a".repeat(64)))] {
        let mut change = with(reading.clone(), json!({"set": {"notes": "x"}}));
        change["content_sha256"] = digest;
        let revision = json!({"request_id": request, "changes": {"tasks": [change]}});
        let result = revise(&mut store, &revision, false);
        let refused = &entries(&result, "refused")[0];
        assert_eq!(refused["motivo"], "sem_resumo", "{result}");
        assert!(!refused["reason"]
            .as_str()
            .unwrap()
            .contains("alterado depois da leitura"));
    }
    assert_eq!(task_of(&store, 1).notes, "nota 2");
}

/// A7. A task whose record is in the Lixeira (the task itself is not) is
/// not "already there": it comes back when the record is restored. The
/// store cannot send it alone (the screens cannot either), so the change is
/// refused, saying so.
///
/// Red on `263b8e7`: it is answered `unchanged`.
#[test]
fn trashing_a_task_of_a_record_in_the_lixeira_is_refused() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let record = record_id(&store);
    store
        .trash_item(Target {
            kind: Kind::Document,
            id: record,
        })
        .unwrap();
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 3), json!({"trash": true}))]}
    });
    let result = revise(&mut store, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[1]"], "{result}");
    let refused = &entries(&result, "refused")[0];
    assert_eq!(refused["motivo"], "na_lixeira");
    assert!(refused["reason"].as_str().unwrap().contains("restaurado"));
}

// ------------------------------------------------- the resume (A8) --

/// A run that stopped after its first change was settled: the change is
/// answered from the receipt and never applied again, even after the
/// person changed the item.
#[test]
fn a_settled_change_of_an_interrupted_run_is_not_applied_again() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    revise(&mut store, &case_revision(&read), false);
    crate::plan_revision::hooks::reopen(&store, REVISION, 2, false);
    let mut task = task_of(&store, 0);
    task.notes = "editada depois".into();
    store.save_task(&task).unwrap();
    let version = store.item_version("task", task.id).unwrap().version;
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(result["repeated"], false);
    // Settled: answered from the receipt. Not settled: looked at again
    // (they were written, so they are already as asked).
    assert_eq!(
        paths(&result, "applied"),
        ["changes.document", "changes.tasks[1]"],
        "{result}"
    );
    assert_eq!(
        paths(&result, "unchanged"),
        ["changes.tasks[2]", "changes.tasks[3]"]
    );
    assert_eq!(task_of(&store, 0).notes, "editada depois");
    assert_eq!(
        store.item_version("task", task.id).unwrap().version,
        version
    );
}

/// A change started and written by a run that stopped before marking it:
/// answered as applied by that run, with no new version.
#[test]
fn a_started_change_that_was_written_is_said_applied_by_the_run_before() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    revise(&mut store, &case_revision(&read), false);
    crate::plan_revision::hooks::reopen(&store, REVISION, 2, true);
    let id = task_of(&store, 1).id;
    let version = store.item_version("task", id).unwrap().version;
    let result = revise(&mut store, &case_revision(&read), false);
    let second = entries(&result, "applied")
        .iter()
        .find(|e| e["path"] == "changes.tasks[2]")
        .expect("applied")
        .clone();
    assert!(
        second["reason"]
            .as_str()
            .unwrap()
            .contains("aplicada pela execução anterior"),
        "{second}"
    );
    assert_eq!(store.item_version("task", id).unwrap().version, version);
}

/// A change started by a run that stopped before writing it: applied now.
#[test]
fn a_started_change_that_was_not_written_is_applied() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    let parsed = parse_revision(&serde_json::to_vec(&case_revision(&read)).unwrap()).unwrap();
    crate::plan_revision::hooks::plant(&mut store, &parsed, 1);
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(
        paths(&result, "applied"),
        [
            "changes.document",
            "changes.tasks[1]",
            "changes.tasks[2]",
            "changes.tasks[3]"
        ],
        "{result}"
    );
    assert_eq!(task_of(&store, 0).notes, "nota 1 revista");
    assert!(entries(&result, "applied")
        .iter()
        .all(|e| e["reason"].is_null()));
}

/// A change started and written by a run that stopped, and changed by the
/// person afterwards: refused, never written over.
#[test]
fn a_started_change_written_and_changed_since_is_refused() {
    let (_dir, mut store) = library();
    post(&mut store);
    let read = state(&store, PLAN);
    revise(&mut store, &case_revision(&read), false);
    crate::plan_revision::hooks::reopen(&store, REVISION, 2, true);
    let mut task = task_of(&store, 1);
    task.notes = "editada depois".into();
    store.save_task(&task).unwrap();
    let result = revise(&mut store, &case_revision(&read), false);
    assert_eq!(paths(&result, "refused"), ["changes.tasks[2]"], "{result}");
    assert!(entries(&result, "refused")[0]["reason"]
        .as_str()
        .unwrap()
        .contains("interrompida"));
    assert_eq!(task_of(&store, 1).notes, "editada depois");
}

// --------------------------------------- the re-check of 9424c1c (N1-N4) --

/// Points the client at a main computer that does not answer, or back at
/// the one that serves it.
fn reach(client: &mut Store, url: &str) {
    let mut cfg = client.load_intranet_config().unwrap();
    cfg.host_url = url.to_owned();
    client.save_intranet_config(&cfg).unwrap();
}
const NOWHERE: &str = "http://127.0.0.1:1";

/// The colleague (or the phone) changes, on the main computer, the text of
/// the record and the notes of the fourth task.
fn colleague_edits(host: &mut Store) {
    let record = record_id(host);
    host.update_manual_document(
        record,
        &ManualFields {
            kind: "reuniao".into(),
            title: "Reunião com o fornecedor".into(),
            origin: "Fornecedor X".into(),
            document_date: "2026-11-25".into(),
            text: "Escrito no principal.".into(),
        },
    )
    .unwrap();
    let mut task = task_of(host, 3);
    task.notes = "anotada no principal".into();
    host.save_task(&task).unwrap();
}

/// The record's text, the fourth task to the Lixeira and the notes of the
/// first task.
fn connected_revision(read: &Value) -> Value {
    json!({
        "request_id": REVISION,
        "changes": {
            "document": with(doc_reading(read), json!({"text": NEW_TEXT})),
            "tasks": [
                with(task_reading(read, 3), json!({"trash": true})),
                with(task_reading(read, 0), json!({"set": {"notes": "nota 1 revista"}})),
            ]
        }
    })
}

/// N1. On a connected computer that cannot synchronise first, the record
/// edit and the Lixeira (which carry no version the main computer checks)
/// are refused with `sem_sincronia` and stay pending; `set` goes, queued,
/// checked by the main computer when it arrives. The dry run says the same.
/// When the main computer answers again, the same command checks them again:
/// the colleague's text stays and the task stays out of the Lixeira.
///
/// Red on `9424c1c`: the three changes are applied against the old copy,
/// and on the way back the revision's text goes over the colleague's and
/// the task he changed goes to the Lixeira.
#[test]
fn a_connected_computer_that_cannot_sync_holds_back_the_record_and_the_lixeira() {
    let (_dir, mut host, server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    colleague_edits(&mut host);
    reach(&mut client, NOWHERE);
    for dry_run in [true, false] {
        let result = revise(&mut client, &connected_revision(&read), dry_run);
        assert_eq!(
            paths(&result, "refused"),
            ["changes.document", "changes.tasks[1]"],
            "{result}"
        );
        assert_eq!(paths(&result, "applied"), ["changes.tasks[2]"], "{result}");
        for refused in entries(&result, "refused") {
            assert_eq!(refused["motivo"], "sem_sincronia", "{result}");
            let said = refused["reason"].as_str().unwrap();
            assert!(said.contains("computador principal"), "{said}");
            assert!(said.contains("não foi aplicada"), "{said}");
        }
    }
    // What went is queued, and the answer says so.
    let queued = revise(&mut client, &connected_revision(&read), false);
    assert!(
        queued["avisos"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("na fila")),
        "{queued}"
    );
    // The main computer answers again: the same command checks the pending
    // changes against what is there now.
    reach(&mut client, &format!("http://{}", server.local_addr()));
    let again = revise(&mut client, &connected_revision(&read), false);
    assert_eq!(
        paths(&again, "refused"),
        ["changes.document", "changes.tasks[1]"],
        "{again}"
    );
    assert!(entries(&again, "refused")
        .iter()
        .all(|r| r["motivo"] == "alterado_depois_da_leitura"));
    client.sync_from_host(false).unwrap();
    assert_eq!(record_text(&host), "Escrito no principal.");
    let fourth = task_of(&host, 3);
    assert_eq!(fourth.notes, "anotada no principal");
    assert!(!crate::trash::contains(&host.conn, Kind::Task, fourth.id).unwrap());
    assert_eq!(task_of(&host, 0).notes, "nota 1 revista");
}

/// N2. On a connected computer the answer says whether the changes were
/// sent to the main computer or wait in the queue here.
///
/// Red on `9424c1c`: it always says they were sent.
#[test]
fn the_connected_notice_says_sent_or_queued() {
    let (_dir, _host, server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    let first = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    let sent = revise(&mut client, &first, false);
    let said = |result: &Value| {
        result["avisos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(said(&sent).contains("enviadas"), "{sent}");
    assert!(!said(&sent).contains("na fila"), "{sent}");
    reach(&mut client, NOWHERE);
    let second = json!({
        "request_id": REVISION_2,
        "changes": {"tasks": [with(task_reading(&read, 1), json!({"set": {"notes": "y"}}))]}
    });
    let queued = revise(&mut client, &second, false);
    assert!(said(&queued).contains("na fila"), "{queued}");
    drop(server);
}

/// R1 and R3 (replacing N3). On a connected computer, a record edit that
/// would only be queued (an older change waits in the queue, the main
/// computer stopped answering after the synchronisation) is held back with
/// `sem_sincronia`: in the queue it would reach the main computer with no
/// check. And no local transaction is open around a write that may be a
/// request to the main computer: the decision to send or queue is taken
/// where the write is made, not foreseen outside.
///
/// Red on `52bc3d4`: the edit is foreseen as queued, written in a local
/// transaction and queued.
#[test]
fn a_connected_record_edit_that_would_only_be_queued_is_held_back() {
    let (dir, _host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    between_check_and_write(|store| {
        reach(store, NOWHERE);
        let mut task = task_of(store, 2);
        task.notes = "outra mudança, na fila".into();
        store.save_task(&task).unwrap();
        assert!(!store.list_offline_outbox().unwrap().is_empty());
    });
    let path = dir.path().join("client.sqlite3");
    let blocked = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = blocked.clone();
    crate::plan_revision::hooks::INSIDE_CHECKED_WRITE.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let other = rusqlite::Connection::open(&path).unwrap();
            other.busy_timeout(std::time::Duration::ZERO).unwrap();
            match other.execute_batch("BEGIN IMMEDIATE") {
                Ok(()) => {
                    other.execute_batch("ROLLBACK").unwrap();
                    seen.set(Some(false));
                }
                Err(_) => seen.set(Some(true)),
            }
        }))
    });
    let queued_before = client.list_offline_outbox().unwrap().len();
    let revision = json!({
        "request_id": REVISION,
        "changes": {"document": with(doc_reading(&read), json!({"text": NEW_TEXT}))}
    });
    let result = revise(&mut client, &revision, false);
    assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
    assert_eq!(entries(&result, "refused")[0]["motivo"], "sem_sincronia");
    assert_eq!(
        blocked.get(),
        Some(false),
        "no local transaction around a write that may go to the main computer"
    );
    assert_eq!(record_text(&client), ORIGINAL_TEXT);
    // Only the older change waits: the edit was not queued.
    assert_eq!(
        client.list_offline_outbox().unwrap().len(),
        queued_before + 1
    );
}

/// R1. The reviewer's scenario: the synchronisation works, and the main
/// computer stops answering right before the first write. The record edit
/// and the Lixeira are held back (`sem_sincronia`), `set` goes to the queue
/// and the answer names it. Hours later the colleague changes the task and
/// the record there; the main computer answers again, and the same command
/// checks the pending changes: the colleague's work stays, and the task is
/// not sent to the Lixeira.
///
/// Red on `52bc3d4`: the three changes go to the queue, and on the way
/// there the task the colleague changed goes to the Lixeira, with no card.
#[test]
fn the_main_computer_gone_before_the_write_holds_back_the_record_and_the_lixeira() {
    let (_dir, mut host, server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    between_check_and_write(|store| reach(store, NOWHERE));
    let result = revise(&mut client, &connected_revision(&read), false);
    assert_eq!(
        paths(&result, "refused"),
        ["changes.document", "changes.tasks[1]"],
        "{result}"
    );
    assert!(entries(&result, "refused")
        .iter()
        .all(|r| r["motivo"] == "sem_sincronia"));
    assert_eq!(paths(&result, "applied"), ["changes.tasks[2]"]);
    let notices = result["avisos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        notices.contains("na fila") && notices.contains("changes.tasks[2]"),
        "{notices}"
    );
    assert!(!notices.contains("changes.tasks[1] ficaram"), "{notices}");
    colleague_edits(&mut host);
    reach(&mut client, &format!("http://{}", server.local_addr()));
    let again = revise(&mut client, &connected_revision(&read), false);
    assert_eq!(
        paths(&again, "refused"),
        ["changes.document", "changes.tasks[1]"],
        "{again}"
    );
    assert!(entries(&again, "refused")
        .iter()
        .all(|r| r["motivo"] == "alterado_depois_da_leitura"));
    client.sync_from_host(false).unwrap();
    assert_eq!(record_text(&host), "Escrito no principal.");
    let fourth = task_of(&host, 3);
    assert_eq!(fourth.notes, "anotada no principal");
    assert!(!crate::trash::contains(&host.conn, Kind::Task, fourth.id).unwrap());
    assert_eq!(task_of(&host, 0).notes, "nota 1 revista");
}

/// R2. While the revision synchronises in the place of the windows, a
/// window is told a deadline the revision keeps: its own, short.
///
/// Red on `52bc3d4`: the window is told the 15 minutes of `--sync`.
#[test]
fn the_window_is_told_a_short_deadline_of_the_revision() {
    let (dir, _host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    let told = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = told.clone();
    crate::plan_revision::hooks::DURING_SYNC.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |data: &std::path::Path| {
            *seen.borrow_mut() = crate::single_instance::command_info(data);
        }))
    });
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    revise(&mut client, &revision, false);
    let info = told.borrow().clone().expect("the command named itself");
    let at = |text: &str| chrono::DateTime::parse_from_rfc3339(text).unwrap();
    let span = at(&info.deadline) - at(&info.started_at);
    assert!(span <= chrono::Duration::minutes(5), "{info:?}");
    assert_eq!(info.pid, std::process::id());
    drop(dir);
}

/// R2. The revision keeps that deadline: a synchronisation that passes it
/// ends the revision (exit code 7), with nothing of it written.
///
/// Red on `52bc3d4`: nothing ends the synchronisation of the revision.
#[test]
fn a_synchronisation_past_its_deadline_ends_the_revision() {
    let (_dir, _host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    crate::plan_revision::hooks::SYNC_DEADLINE
        .with(|h| *h.borrow_mut() = Some(std::time::Duration::from_millis(300)));
    crate::plan_revision::hooks::SLOW_SYNC
        .with(|h| *h.borrow_mut() = Some(std::time::Duration::from_secs(2)));
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"notes": "x"}}))]}
    });
    let parsed = parse_revision(&serde_json::to_vec(&revision).unwrap()).unwrap();
    let error = client.revise_plan(&parsed, false).unwrap_err();
    assert_eq!(
        crate::cli_output::motivo_of(&error),
        "prazo_esgotado",
        "{error:#}"
    );
    let refusal = error
        .downcast_ref::<crate::cli_output::Refusal>()
        .expect("a refusal with its exit code");
    assert_eq!(refusal.exit_code, crate::cli_sync::EXIT_DEADLINE);
    assert_eq!(task_of(&client, 0).notes, "nota 1");
    assert!(!client.revision_uses(REVISION).unwrap(), "nothing reserved");
}

/// N4. A revision refused for its file (a name to correct) synchronises
/// nothing: what the main computer has is not brought here by it.
///
/// Red on `9424c1c`: it synchronises first, then refuses.
#[test]
fn a_revision_refused_for_its_file_synchronises_nothing() {
    let (_dir, mut host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    colleague_edits(&mut host);
    let revision = json!({
        "request_id": REVISION,
        "changes": {"tasks": [with(task_reading(&read, 0), json!({"set": {"categories": ["Inexistente"]}}))]}
    });
    let said = refusal(&mut client, &revision);
    assert!(
        said.contains("changes.tasks[1].set.categories[1]"),
        "{said}"
    );
    assert_eq!(task_of(&client, 3).notes, "", "nothing was brought here");
    assert_eq!(record_text(&client), ORIGINAL_TEXT);
}

/// N4. With a window of the library open, the revision does not
/// synchronise (the window does, and two exchanges never run together, as
/// for `--sync`): the record edit and the Lixeira are refused with
/// `sem_sincronia`, saying why; `set` goes.
///
/// Red on `9424c1c`: it synchronises beside the window and applies all.
#[cfg(windows)]
#[test]
fn with_the_window_open_a_connected_revision_holds_back_the_record_and_the_lixeira() {
    let (dir, mut host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    colleague_edits(&mut host);
    let crate::single_instance::Window::Mine(_window) = crate::single_instance::acquire(dir.path())
    else {
        panic!("the window of the library")
    };
    let result = revise(&mut client, &connected_revision(&read), false);
    assert_eq!(
        paths(&result, "refused"),
        ["changes.document", "changes.tasks[1]"],
        "{result}"
    );
    for refused in entries(&result, "refused") {
        assert_eq!(refused["motivo"], "sem_sincronia");
        assert!(refused["reason"].as_str().unwrap().contains("aberto"));
    }
    assert_eq!(paths(&result, "applied"), ["changes.tasks[2]"]);
    assert_eq!(record_text(&host), "Escrito no principal.");
}

/// N5. The refusal of a save whose version moved is known by words that the
/// store, the screens and the revision share (here and in an answer of the
/// main computer, which comes as text), never by a copy of them.
///
/// Red on `9424c1c`: there are no shared words (it does not compile).
#[test]
fn a_version_refusal_is_known_by_the_shared_words() {
    use crate::intranet::{is_edit_conflict, EDIT_CONFLICT};
    let (_dir, mut store) = library();
    post(&mut store);
    let task = task_of(&store, 0);
    let version = store.item_version("task", task.id).unwrap().version;
    store.save_task(&task).unwrap();
    let error = store.save_task_checked(&task, Some(version)).unwrap_err();
    assert!(format!("{error:#}").starts_with(EDIT_CONFLICT), "{error:#}");
    assert!(is_edit_conflict(&error));
    // As the main computer's answer brings it: only its text.
    assert!(is_edit_conflict(&anyhow::anyhow!("{error:#}")));
    let meta = store.item_version("task", task.id).unwrap();
    let screen = crate::edit_check::changed_since_read("esta tarefa foi alterada", &meta, "", "");
    assert!(screen.starts_with(EDIT_CONFLICT), "{screen}");
    assert!(!is_edit_conflict(&anyhow::anyhow!(
        "Tarefa não encontrada."
    )));
}

// ---------------------------------------- reconferência 3 (S1, S2, S3) --

/// The record edit of the case, alone.
fn record_edit(read: &Value) -> Value {
    json!({
        "request_id": REVISION,
        "changes": {"document": with(doc_reading(read), json!({"text": NEW_TEXT}))}
    })
}

/// S1. `send_only` is put back by a guard: a write that panics on a
/// connected computer does not leave it on.
///
/// Red on `2ad113b`: the panic skips the line that puts it back.
#[test]
fn send_only_is_put_back_even_when_the_write_panics() {
    let (_dir, _host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    crate::plan_revision::hooks::INSIDE_CHECKED_WRITE
        .with(|h| *h.borrow_mut() = Some(Box::new(|| panic!("queda simulada na gravação"))));
    let parsed = parse_revision(&serde_json::to_vec(&record_edit(&read)).unwrap()).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.revise_plan(&parsed, false)
    }));
    assert!(outcome.is_err(), "the write panicked");
    assert!(!client.send_only, "send_only was put back");
}

/// S2. A repeated revision (its receipt reserved by the run before, with a
/// change pending) whose synchronisation passes the deadline does not say
/// that the receipt was never reserved.
///
/// Red on `2ad113b`: "o recibo nem foi reservado".
#[test]
fn the_deadline_of_a_repeated_revision_does_not_say_the_receipt_was_never_reserved() {
    let (_dir, _host, server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    reach(&mut client, NOWHERE);
    let held = revise(&mut client, &record_edit(&read), false);
    assert_eq!(paths(&held, "refused"), ["changes.document"], "{held}");
    assert!(client.revision_uses(REVISION).unwrap(), "reserved");
    reach(&mut client, &format!("http://{}", server.local_addr()));
    crate::plan_revision::hooks::SYNC_DEADLINE
        .with(|h| *h.borrow_mut() = Some(std::time::Duration::from_millis(300)));
    crate::plan_revision::hooks::SLOW_SYNC
        .with(|h| *h.borrow_mut() = Some(std::time::Duration::from_secs(2)));
    let parsed = parse_revision(&serde_json::to_vec(&record_edit(&read)).unwrap()).unwrap();
    let error = client.revise_plan(&parsed, false).unwrap_err();
    assert_eq!(crate::cli_output::motivo_of(&error), "prazo_esgotado");
    let said = format!("{error:#}");
    assert!(!said.contains("nem foi reservado"), "{said}");
    assert!(said.contains("Nada desta execução foi gravado"), "{said}");
}

/// S3. A change started by a run that stopped, and held back at its write
/// (it would only be queued), keeps its mark: when it is checked again and
/// the item already is as asked, it is said applied by the run before, not
/// `ja_estava_assim`.
///
/// Red on `2ad113b`: the hold-back clears the mark.
#[test]
fn a_started_change_held_back_at_its_write_keeps_its_mark() {
    let (_dir, mut host, server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    let parsed = parse_revision(&serde_json::to_vec(&record_edit(&read)).unwrap()).unwrap();
    crate::plan_revision::hooks::plant(&mut client, &parsed, 0);
    between_check_and_write(|store| {
        reach(store, NOWHERE);
        let mut task = task_of(store, 2);
        task.notes = "outra mudança, na fila".into();
        store.save_task(&task).unwrap();
    });
    let held = revise(&mut client, &record_edit(&read), false);
    assert_eq!(paths(&held, "refused"), ["changes.document"], "{held}");
    assert_eq!(entries(&held, "refused")[0]["motivo"], "sem_sincronia");
    // The run that stopped had reached the main computer after all.
    let record = record_id(&host);
    host.update_manual_document(
        record,
        &ManualFields {
            kind: "reuniao".into(),
            title: "Reunião com o fornecedor".into(),
            origin: "Fornecedor X".into(),
            document_date: "2026-11-25".into(),
            text: NEW_TEXT.into(),
        },
    )
    .unwrap();
    reach(&mut client, &format!("http://{}", server.local_addr()));
    let result = revise(&mut client, &record_edit(&read), false);
    assert_eq!(paths(&result, "applied"), ["changes.document"], "{result}");
    assert!(
        entries(&result, "applied")[0]["reason"]
            .as_str()
            .unwrap()
            .contains("execução anterior"),
        "{result}"
    );
}

/// R2 (re-check of `e687313`). On a connected computer, a revision whose
/// changes all stayed pending does not say that changes were applied and
/// sent to the main computer.
///
/// Red on `e687313`: "as mudanças aplicadas foram enviadas a ele".
#[test]
fn the_connected_notice_does_not_say_sent_when_nothing_was_applied() {
    let (_dir, _host, _server, mut client) = team();
    post(&mut client);
    client.sync_from_host(false).unwrap();
    let read = state(&client, PLAN);
    reach(&mut client, NOWHERE);
    let result = revise(&mut client, &record_edit(&read), false);
    assert!(entries(&result, "applied").is_empty(), "{result}");
    assert_eq!(paths(&result, "refused"), ["changes.document"], "{result}");
    let said = result["avisos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!said.contains("foram enviadas"), "{said}");
    assert!(
        said.contains("Nenhuma mudança desta revisão foi confirmada como aplicada"),
        "{said}"
    );
}
