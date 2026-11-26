//! The same `--import-plan` with a `document` run on two computers of one
//! shared folder before they sync with each other (`CONTRIBUINDO.md`,
//! `--import-plan`, Limites, item 2). Both create the record under the
//! plan's `request_id` and the tasks under the uids derived from it; after
//! the exchange the two creations are one record and one task per uid, with
//! no card when nobody edited anything in between. Tests only.
//!
//! Red on `b7f368d`: the second creation of the record lands on the first
//! as a duplicate of its request, which lends no identity, so the tasks,
//! the note and the categories queued against the second record are cards
//! ("não pôde ser reconhecido aqui com certeza"), and the second triage
//! task is reported missing. The request reused with another record and
//! the connected computer are guards, green there already.
#![allow(clippy::all)]

use crate::categories::Category;
use crate::f3a2_tests::{fsync, two};
use crate::intranet::SyncConflict;
use crate::manual::ManualFields;
use crate::plan_import::{parse_plan, uid, Plan};
use crate::state_export::{export, CliOptions as ExportOptions, Filter};
use crate::storage::Store;
use crate::tasks::Task;
use serde_json::{json, Value};

const REQUEST: &str = "8c2f4a10-6b1d-4e7a-9f35-2d0c7b9e4a61";
const TITLE: &str = "Pedido de informações do fornecedor";
const TEXT: &str = "Conferir os dados recebidos e responder ao fornecedor.";
const NOTE: &str = "Acompanhar o prazo da resposta.";
const CATEGORY: &str = "Contratos";

fn plan_of(value: &Value) -> Plan {
    parse_plan(&serde_json::to_vec(value).unwrap()).unwrap()
}
fn run(store: &mut Store, value: &Value) -> Value {
    let result = store.import_plan(&plan_of(value), false).unwrap();
    serde_json::to_value(&result).unwrap()
}

/// A record with a note and a category, and two tasks.
fn document_plan() -> Value {
    json!({
        "request_id": REQUEST,
        "document": {
            "title": TITLE,
            "text": TEXT,
            "type": "email",
            "date": "2026-11-20",
            "origin": "Fornecedor X",
            "note": NOTE,
            "categories": [CATEGORY]
        },
        "tasks": [
            {"title": "Examinar o pedido", "action": "examinar", "priority": "alta",
             "notes": "Ver os anexos.", "checklist": [[false, "Conferir os dados"]],
             "due_date": "2026-12-01"},
            {"title": "Responder ao fornecedor", "action": "responder"}
        ]
    })
}

/// A and B of one shared folder, both with the category the plan names
/// (made on A and exchanged, so it is one category on both).
fn computers() -> (tempfile::TempDir, Store, Store) {
    let (dir, _path, mut a, mut b) = two();
    a.save_category(&Category::new(CATEGORY, 1)).unwrap();
    fsync(&mut a);
    fsync(&mut b);
    (dir, a, b)
}

fn record_id(store: &Store) -> i64 {
    store
        .conn
        .query_row(
            "SELECT document_id FROM requests WHERE request_id=?1",
            [REQUEST],
            |r| r.get(0),
        )
        .unwrap()
}
/// The active manual records (`EMAIL-…`): the plan's is the only one.
fn records(store: &Store) -> usize {
    store
        .list_documents("")
        .unwrap()
        .iter()
        .filter(|d| d.document_number.starts_with("EMAIL-"))
        .count()
}
/// Every row (active, trashed or not) holding the uid of task `index`.
fn rows_of_task(store: &Store, index: usize) -> i64 {
    store
        .conn
        .query_row(
            "SELECT count(*) FROM tasks WHERE uid=?1",
            [uid(REQUEST, index)],
            |r| r.get(0),
        )
        .unwrap()
}
fn task_of(store: &Store, index: usize) -> Task {
    let wanted = uid(REQUEST, index);
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.uid == wanted)
        .expect("the task of the plan is active")
}
fn cards(store: &Store) -> Vec<SyncConflict> {
    store.list_sync_conflicts().unwrap()
}
fn described(cards: &[SyncConflict]) -> Vec<String> {
    cards
        .iter()
        .map(|c| format!("{}: {}", c.item_label, c.reason))
        .collect()
}
fn category_uid(store: &Store) -> String {
    store
        .list_categories()
        .unwrap()
        .into_iter()
        .find(|c| c.name == CATEGORY)
        .unwrap()
        .uid
}

/// What `--export-state --pedido` answers now.
fn state(store: &Store) -> Value {
    export(
        store,
        &ExportOptions {
            filter: Filter::Request(REQUEST.into()),
            with_text: false,
            output: String::new(),
        },
    )
    .unwrap()
}

/// The record, its note and categories, and the tasks with their fields,
/// as each computer shows them: one record, one task per uid, all on it.
fn assert_converged(store: &Store, who: &str) {
    assert_eq!(records(store), 1, "{who}: one record");
    let id = record_id(store);
    let record = store.load_document(id).unwrap();
    assert_eq!(record.capture.title, TITLE, "{who}");
    assert_eq!(record.note, NOTE, "{who}");
    assert_eq!(
        store.document_categories(id).unwrap(),
        vec![category_uid(store)],
        "{who}"
    );
    for index in 0..2 {
        assert_eq!(
            rows_of_task(store, index),
            1,
            "{who}: task {index}, one row"
        );
        assert_eq!(task_of(store, index).document_id, Some(id), "{who}");
    }
    let first = task_of(store, 0);
    assert_eq!(first.title, "Examinar o pedido", "{who}");
    assert_eq!(first.priority, "alta", "{who}");
    assert_eq!(first.notes, "Ver os anexos.", "{who}: no merge note");
    assert_eq!(
        first.checklist,
        vec![(false, "Conferir os dados".to_owned())],
        "{who}"
    );
    assert_eq!(task_of(store, 1).title, "Responder ao fornecedor", "{who}");
}

/// Both computers run the plan before they sync, nobody edits anything:
/// after the exchange (either one first) there is one record with its note
/// and category and one task per uid, on both, and no card on either.
#[test]
fn the_same_plan_on_two_computers_converges_without_cards() {
    for b_first in [false, true] {
        let (_dir, mut a, mut b) = computers();
        run(&mut a, &document_plan());
        run(&mut b, &document_plan());
        let mut notes = Vec::new();
        for _ in 0..2 {
            let (first, second) = if b_first {
                (&mut b, &mut a)
            } else {
                (&mut a, &mut b)
            };
            notes.extend(fsync(first).notes);
            notes.extend(fsync(second).notes);
        }
        for (who, store) in [("A", &a), ("B", &b)] {
            let who = format!("{who} (B first: {b_first})");
            assert!(
                cards(store).is_empty(),
                "{who}: {:?}",
                described(&cards(store))
            );
            assert_converged(store, &who);
            assert!(store.list_offline_outbox().unwrap().is_empty(), "{who}");
        }
        // Nothing of either computer is missing from the result.
        assert!(notes.is_empty(), "B first: {b_first}: {notes:?}");
    }
}

/// The reference of the record and the uids of the tasks, as
/// `--export-state` reports them, are the same before and after the
/// exchange and on both computers: `pedido:<request_id>`.
#[test]
fn the_reference_and_the_task_uids_stay_stable_in_export_state() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    let expected = format!("pedido:{REQUEST}");
    let uids = |state: &Value| -> Vec<String> {
        let mut out: Vec<String> = state["documents"][0]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["uid"].as_str().map(str::to_owned))
            .filter(|u| *u == uid(REQUEST, 0) || *u == uid(REQUEST, 1))
            .collect();
        out.sort();
        out
    };
    let mut wanted = vec![uid(REQUEST, 0), uid(REQUEST, 1)];
    wanted.sort();
    for store in [&a, &b] {
        let before = state(store);
        assert_eq!(before["documents"].as_array().unwrap().len(), 1);
        assert_eq!(before["documents"][0]["reference"], json!(expected));
        assert_eq!(uids(&before), wanted);
    }
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    let after: Vec<Value> = [&a, &b].iter().map(|s| state(s)).collect();
    for (who, state) in ["A", "B"].iter().zip(&after) {
        let documents = state["documents"].as_array().unwrap();
        assert_eq!(documents.len(), 1, "{who}: {state}");
        assert_eq!(documents[0]["reference"], json!(expected), "{who}");
        assert_eq!(uids(state), wanted, "{who}");
        assert_eq!(state["idents_stable"], json!(true), "{who}");
    }
    // The same record on both: the same identity.
    assert_eq!(
        after[0]["documents"][0]["ident"],
        after[1]["documents"][0]["ident"]
    );
    assert!(cards(&a).is_empty() && cards(&b).is_empty());
}

/// A edits the record and the first task between running the plan and the
/// exchange, B's copy reaches the folder first: A's edits are applied to
/// the one record and the one task, with no card and nothing else changed.
#[test]
fn an_edit_on_a_in_between_reaches_the_converged_items_when_b_syncs_first() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    edit_on(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    fsync(&mut b);
    for (who, store) in [("A", &a), ("B", &b)] {
        assert!(
            cards(store).is_empty(),
            "{who}: {:?}",
            described(&cards(store))
        );
        assert_eq!(records(store), 1, "{who}");
        assert_eq!(
            store.load_document(record_id(store)).unwrap().capture.title,
            "Pedido do fornecedor, revisto em A",
            "{who}"
        );
        assert_eq!(rows_of_task(store, 0), 1, "{who}");
        let edited = task_of(store, 0);
        assert_eq!(edited.title, "Examinar o pedido, revisto em A", "{who}");
        assert_eq!(edited.status, "concluida", "{who}");
        assert_eq!(edited.notes, "Ver os anexos.", "{who}");
        assert_eq!(task_of(store, 1).title, "Responder ao fornecedor", "{who}");
    }
}

/// The same edit on A, A's copy reaches the folder first: B's creation of
/// the task finds A's edited task (the uid is the task), so it is not
/// duplicated; the plan's values come back in the fields A changed and A's
/// values are written in the task's notes (the documented rule of a
/// replayed creation over an edited task). The record keeps A's edit.
/// Nothing is lost, and no card is made.
#[test]
fn an_edit_on_a_in_between_is_kept_in_the_task_notes_when_a_syncs_first() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    edit_on(&mut a);
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        assert!(
            cards(store).is_empty(),
            "{who}: {:?}",
            described(&cards(store))
        );
        assert_eq!(records(store), 1, "{who}");
        assert_eq!(
            store.load_document(record_id(store)).unwrap().capture.title,
            "Pedido do fornecedor, revisto em A",
            "{who}"
        );
        assert_eq!(rows_of_task(store, 0), 1, "{who}");
        let merged = task_of(store, 0);
        assert_eq!(merged.title, "Examinar o pedido", "{who}");
        assert!(merged.notes.starts_with("Ver os anexos."), "{who}");
        assert!(
            merged.notes.contains("Campos alterados nos dois lados")
                && merged.notes.contains("Examinar o pedido, revisto em A")
                && merged.notes.contains("Concluída"),
            "{who}: {}",
            merged.notes
        );
    }
}

/// The edit both last two tests make on A: the record's title (the form of
/// the computer) and the first task's title and conclusion.
fn edit_on(a: &mut Store) {
    let id = record_id(a);
    let mut fields = ManualFields::from_capture(&a.load_document(id).unwrap().capture);
    fields.title = "Pedido do fornecedor, revisto em A".into();
    a.update_manual_document(id, &fields).unwrap();
    let mut task = task_of(a, 0);
    task.title = "Examinar o pedido, revisto em A".into();
    a.save_task(&task).unwrap();
    a.complete_task(task.id).unwrap();
}

/// The same `request_id` reused with another record on the other computer
/// (the plan's digest does not travel): the second record is not taken for
/// the first, so B's tasks, note and categories are never written to A's
/// record. They stay as cards on B, and A's record and tasks are untouched.
#[test]
fn a_request_reused_with_another_record_is_never_taken_for_the_first() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    let mut other = document_plan();
    other["document"]["title"] = json!("Outro registro com o mesmo pedido");
    other["document"]["note"] = json!("Nota do outro registro.");
    other["tasks"][0]["title"] = json!("Tarefa do outro registro");
    run(&mut b, &other);
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        let id = record_id(store);
        let record = store.load_document(id).unwrap();
        assert_eq!(record.capture.title, TITLE, "{who}");
        assert_eq!(record.note, NOTE, "{who}");
        assert_eq!(task_of(store, 0).title, "Examinar o pedido", "{who}");
        assert_eq!(task_of(store, 0).notes, "Ver os anexos.", "{who}");
    }
    let held = cards(&b);
    assert!(
        held.iter()
            .any(|c| c.item_label.contains("Tarefa do outro registro")),
        "{:?}",
        described(&held)
    );
    assert!(
        held.iter()
            .all(|c| c.reason.starts_with(crate::idrefs::UNPROVEN)),
        "{:?}",
        described(&held)
    );
}

/// Known limit: with `complete_triage`, each computer concludes the
/// automatic triage task its own creation of the record made. After the
/// exchange the record has the triage task of the computer whose copy
/// reached the folder first, concluded; the other computer's triage task is
/// not that one (frozen rule 9), so its conclusion is a card there, and
/// nothing else is.
#[test]
fn known_limit_the_second_conclusion_of_the_triage_is_a_card() {
    let (_dir, mut a, mut b) = computers();
    let mut plan = document_plan();
    plan["complete_triage"] = json!(true);
    run(&mut a, &plan);
    run(&mut b, &plan);
    let mut notes = Vec::new();
    for _ in 0..2 {
        notes.extend(fsync(&mut a).notes);
        notes.extend(fsync(&mut b).notes);
    }
    assert!(notes.is_empty(), "{notes:?}");
    for (who, store) in [("A", &a), ("B", &b)] {
        let id = record_id(store);
        let triage: Vec<Task> = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .filter(|t| t.document_id == Some(id) && t.action == "triar")
            .collect();
        assert_eq!(triage.len(), 1, "{who}: {triage:?}");
        assert_eq!(triage[0].status, "concluida", "{who}");
        assert_eq!(rows_of_task(store, 0), 1, "{who}");
    }
    assert!(cards(&a).is_empty(), "{:?}", described(&cards(&a)));
    let held = cards(&b);
    assert_eq!(held.len(), 1, "{:?}", described(&held));
    assert!(held[0].item_label.contains("Triar documento"));
    assert!(held[0].reason.starts_with(crate::idrefs::UNPROVEN));
}

/// Known limit: on a computer connected to a main computer, a plan run
/// while the main one was out of reach (queued) after the main one ran it
/// too still leaves cards when the queue is sent: the convergence is made
/// in the shared folder's exchange only.
#[test]
fn known_limit_a_connected_computer_that_queued_the_plan_still_gets_cards() {
    let mut t = crate::f3a2_tests::Team::new();
    let mut plan = document_plan();
    plan["document"]["categories"] = json!([]);
    run(&mut t.host, &plan);
    t.offline();
    run(&mut t.client, &plan);
    t.online();
    t.client.sync_from_host(false).unwrap();
    let held = cards(&t.client);
    assert!(
        held.iter().any(|c| c.item_label.starts_with("Nova tarefa")),
        "{:?}",
        described(&held)
    );
    assert!(cards(&t.host).is_empty());
    // Nothing of the client reached the main computer's record.
    assert_eq!(rows_of_task(&t.host, 0), 1);
}
