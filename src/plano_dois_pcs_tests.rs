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
use crate::intranet::{ConflictResolution, IntranetMutation, SyncConflict};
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

/// The plan B runs under the same `request_id`, with another record.
fn other_plan() -> Value {
    let mut other = document_plan();
    other["document"]["title"] = json!(OTHER_TITLE);
    other["document"]["note"] = json!("Nota do outro registro.");
    other["tasks"][0]["title"] = json!("Tarefa do outro registro");
    other
}
const OTHER_TITLE: &str = "Outro registro com o mesmo pedido";

/// The card that holds the whole creation of B's record (its title).
fn creation_card(store: &Store) -> Option<SyncConflict> {
    cards(store).into_iter().find(|c| {
        matches!(&c.mutation, IntranetMutation::ImportCapture { capture, .. } if capture.title == OTHER_TITLE)
    })
}
/// The active records titled `title`.
fn titled(store: &Store, title: &str) -> usize {
    store
        .list_documents("")
        .unwrap()
        .iter()
        .filter(|d| d.title == title)
        .count()
}

/// Finding 2 of the review of `723fcc6`. The same `request_id` reused with
/// another record on the other computer: the second record is not taken
/// for the first, so B's tasks, note and categories are never written to
/// A's record, and B's record itself is kept in a card on B (before, it
/// vanished: its creation was answered as the first one's). "Manter a
/// minha" makes it a record of its own, under a request of its own, which
/// reaches A too. A's record and tasks are untouched throughout.
///
/// Red on `723fcc6`: no card holds B's record.
#[test]
fn a_request_reused_with_another_record_keeps_that_record_in_a_card() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &other_plan());
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    let untouched = |store: &Store, who: &str| {
        let id = record_id(store);
        let record = store.load_document(id).unwrap();
        assert_eq!(record.capture.title, TITLE, "{who}");
        assert_eq!(record.note, NOTE, "{who}");
        assert_eq!(task_of(store, 0).title, "Examinar o pedido", "{who}");
        assert_eq!(task_of(store, 0).notes, "Ver os anexos.", "{who}");
    };
    for (who, store) in [("A", &a), ("B", &b)] {
        untouched(store, who);
        assert_eq!(titled(store, OTHER_TITLE), 0, "{who}");
    }
    let held = cards(&b);
    assert!(
        held.iter()
            .any(|c| c.item_label.contains("Tarefa do outro registro")
                && c.reason.starts_with(crate::idrefs::UNPROVEN)),
        "{:?}",
        described(&held)
    );
    let card = creation_card(&b).unwrap_or_else(|| panic!("{:?}", described(&held)));
    b.resolve_sync_conflict(card.id, ConflictResolution::KeepLocal)
        .unwrap();
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        untouched(store, who);
        assert_eq!(titled(store, OTHER_TITLE), 1, "{who}: B's record");
    }
    assert!(creation_card(&b).is_none());
}

/// A competing writer takes the request just before the import acquires its
/// write lock. The replay must still compare the creation inside that lock.
#[test]
fn a_request_taken_just_before_the_replay_is_kept_in_a_card() {
    let (_dir, mut a, mut b) = computers();
    let mut first = document_plan();
    let other_request = "992ec93e-7c84-499a-9eca-bdfe122d2a12";
    first["request_id"] = json!(other_request);
    run(&mut a, &first);
    fsync(&mut a);
    run(&mut b, &other_plan());
    crate::idents::hooks::before_import_tx(move |conn| {
        assert_eq!(
            conn.execute(
                "UPDATE requests SET request_id=?1 WHERE request_id=?2",
                [REQUEST, other_request],
            )
            .unwrap(),
            1
        );
    });
    fsync(&mut b);
    assert_eq!(b.load_document(record_id(&b)).unwrap().capture.title, TITLE);
    let card = creation_card(&b).unwrap();
    assert_eq!(card.reason, crate::storage::REQUEST_OF_ANOTHER_RECORD);
    assert!(
        matches!(card.mutation, IntranetMutation::ImportCapture { capture, .. } if capture.title == OTHER_TITLE)
    );
}

/// Finding 2 on a computer connected to a main computer: the client ran the
/// other plan while the main one was out of reach (queued). When the queue
/// is sent, the main computer refuses the creation of the other record
/// instead of answering with its own, so the client keeps it in a card;
/// "Manter a minha" sends it again under a request of its own.
///
/// Red on `723fcc6`: the main computer answers with its record and the
/// client's record vanishes.
#[test]
fn a_request_reused_with_another_record_keeps_that_record_in_a_card_when_connected() {
    let mut t = crate::f3a2_tests::Team::new();
    let mut plan = document_plan();
    plan["document"]["categories"] = json!([]);
    let mut other = other_plan();
    other["document"]["categories"] = json!([]);
    run(&mut t.host, &plan);
    t.offline();
    run(&mut t.client, &other);
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(titled(&t.host, OTHER_TITLE), 0);
    assert_eq!(
        t.host
            .load_document(record_id(&t.host))
            .unwrap()
            .capture
            .title,
        TITLE
    );
    let card =
        creation_card(&t.client).unwrap_or_else(|| panic!("{:?}", described(&cards(&t.client))));
    t.client
        .resolve_sync_conflict(card.id, ConflictResolution::KeepLocal)
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(
        titled(&t.host, OTHER_TITLE),
        1,
        "B's record on the main one"
    );
    assert_eq!(titled(&t.client, OTHER_TITLE), 1);
    assert_eq!(
        t.host
            .load_document(record_id(&t.host))
            .unwrap()
            .capture
            .title,
        TITLE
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

// -------------------------------------------- the review of `723fcc6` --

/// Whether the library holds the table of identity aliases at all (they
/// live only in the temporary library of an exchange).
fn has_aliases(store: &Store) -> bool {
    store
        .conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ident_alias')",
            [],
            |r| r.get(0),
        )
        .unwrap()
}
/// The same plan on both, exchanged until it settles: no card, no note.
fn converged() -> (tempfile::TempDir, Store, Store) {
    let (dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    for _ in 0..2 {
        assert!(fsync(&mut a).notes.is_empty());
        assert!(fsync(&mut b).notes.is_empty());
    }
    (dir, a, b)
}

/// Finding 1. A runs the plan and concludes its first task; B runs the same
/// `request_id` and the same record with a new task at the front of the
/// list. The record alone does not make it the same plan (the uid of a task
/// is only the request and the position): nothing of B is joined to A's
/// items, A's tasks stay as they are on both, and what B made is kept in
/// cards on B, never written over A's tasks.
///
/// Red on `723fcc6`: A's first task becomes "Tarefa nova na frente",
/// pending, and its values survive only in a merge note.
#[test]
fn the_same_record_with_another_task_list_is_not_joined() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    let first = task_of(&a, 0).id;
    a.complete_task(first).unwrap();
    let mut other = document_plan();
    let mut tasks = other["tasks"].as_array().unwrap().clone();
    tasks.insert(
        0,
        json!({"title": "Tarefa nova na frente", "action": "acompanhar"}),
    );
    other["tasks"] = json!(tasks);
    run(&mut b, &other);
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    for (who, store) in [("A", &a), ("B", &b)] {
        assert_eq!(records(store), 1, "{who}");
        let kept = task_of(store, 0);
        assert_eq!(kept.title, "Examinar o pedido", "{who}");
        assert_eq!(kept.status, "concluida", "{who}");
        assert_eq!(kept.priority, "alta", "{who}");
        assert_eq!(kept.notes, "Ver os anexos.", "{who}: no merge note");
        assert_eq!(task_of(store, 1).title, "Responder ao fornecedor", "{who}");
        assert_eq!(rows_of_task(store, 2), 0, "{who}: B's third task is a card");
    }
    assert!(cards(&a).is_empty(), "{:?}", described(&cards(&a)));
    let held = cards(&b);
    assert!(
        held.iter()
            .any(|c| c.item_label.contains("Tarefa nova na frente")),
        "{:?}",
        described(&held)
    );
}

/// Finding 1: the digest of the plan travels with the record it creates,
/// under a key of the Ponte's own (never shown as a field, exported or
/// searched, like `creation_request`).
///
/// Red on `723fcc6`: the record holds no digest.
#[test]
fn the_plan_digest_travels_with_its_record_under_an_internal_key() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
    let mut plan = document_plan();
    plan["document"]["categories"] = json!([]);
    run(&mut store, &plan);
    let digest = crate::plan_import::check_plan(&plan_of(&plan))
        .unwrap()
        .digest;
    let capture = store.load_document(record_id(&store)).unwrap().capture;
    assert_eq!(capture.metadata.get("plan_digest"), Some(&digest));
    assert!(crate::manual::internal_metadata("plan_digest"));
    assert!(store.list_documents("plan_digest").unwrap().is_empty());
    assert!(store.list_documents(&digest).unwrap().is_empty());
    assert_eq!(store.list_documents("fornecedor").unwrap().len(), 1);
}

/// Finding 3. B publishes the copy with the joined plan and stops before
/// adopting it here (the process ends). The next exchange finds B's
/// changes already in the copy; what the joined creation of the record
/// found there still counts, so nothing of B is reported missing and no
/// copy is kept aside.
///
/// Red on `723fcc6`: B's triage task is reported missing.
#[test]
fn an_exchange_that_published_and_stopped_here_reports_nothing_missing() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    fsync(&mut a);
    crate::idents::hooks::BEFORE_ADOPTION
        .with(|h| *h.borrow_mut() = Some(Box::new(|| panic!("processo encerrado (teste)"))));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fsync(&mut b)));
    crate::idents::hooks::BEFORE_ADOPTION.with(|h| *h.borrow_mut() = None);
    assert!(stopped.is_err(), "the process stopped");
    assert!(!b.list_offline_outbox().unwrap().is_empty(), "not adopted");
    let notes = fsync(&mut b).notes;
    assert!(notes.is_empty(), "{notes:?}");
    assert!(cards(&b).is_empty(), "{:?}", described(&cards(&b)));
    assert_converged(&b, "B");
    fsync(&mut a);
    assert_converged(&a, "A");
}

const EML: &str = "From: Fornecedor X <fornecedor@exemplo.gov.br>\r\nTo: setor@exemplo.gov.br\r\nSubject: Proposta comercial do fornecedor\r\nDate: Tue, 03 Nov 2026 10:00:00 -0300\r\nMessage-ID: <proposta-42@exemplo.gov.br>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSegue a proposta em anexo.\r\n--b\r\nContent-Type: application/pdf; name=\"proposta.pdf\"\r\nContent-Disposition: attachment; filename=\"proposta.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQKJWFuZXhvIGRlIHRlc3RlCg==\r\n--b--\r\n";

/// Finding 5. The same `.eml`, with an attachment, imported on both
/// computers before they sync: its request comes from the message, so the
/// two creations are one record, and the attachment of the second (the
/// same file, name and description, on the same proven record) is the
/// first one's, with no card.
///
/// Red on `723fcc6`: B's attachment is a card ("já está anexado").
#[test]
fn the_same_eml_on_two_computers_is_one_record_with_one_attachment() {
    let (_dir, mut a, mut b) = computers();
    let on_a = a.import_eml_bytes(EML.as_bytes()).unwrap();
    let on_b = b.import_eml_bytes(EML.as_bytes()).unwrap();
    assert_eq!(on_a.attachments_added, 1);
    assert_eq!(on_b.attachments_added, 1);
    let request = crate::mail::request_id_for_message_id("proposta-42@exemplo.gov.br");
    let mut notes = Vec::new();
    for _ in 0..2 {
        notes.extend(fsync(&mut a).notes);
        notes.extend(fsync(&mut b).notes);
    }
    assert!(notes.is_empty(), "{notes:?}");
    for (who, store) in [("A", &a), ("B", &b)] {
        assert!(
            cards(store).is_empty(),
            "{who}: {:?}",
            described(&cards(store))
        );
        let id: i64 = store
            .conn
            .query_row(
                "SELECT document_id FROM requests WHERE request_id=?1",
                [&request],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            titled(store, "Proposta comercial do fornecedor"),
            1,
            "{who}"
        );
        let files = store
            .list_attachments(crate::attachments::Owner::Document(id))
            .unwrap();
        assert_eq!(files.len(), 1, "{who}: {files:?}");
        assert_eq!(files[0].name, "proposta.pdf", "{who}");
    }
}

/// Finding 6. B edits the record's title, the first task and the note
/// between running the plan and the exchange, and A's copy reaches the
/// folder first. B's record and task edits reach the joined items; B's
/// note, merged in the queue with the plan's note, finds the plan's note
/// there and is kept in a card on B. Nothing is lost.
#[test]
fn edits_on_b_before_the_exchange_are_kept_when_a_syncs_first() {
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    let id = record_id(&b);
    let mut fields = ManualFields::from_capture(&b.load_document(id).unwrap().capture);
    fields.title = "Pedido do fornecedor, revisto em B".into();
    b.update_manual_document(id, &fields).unwrap();
    let mut task = task_of(&b, 0);
    task.title = "Examinar o pedido, revisto em B".into();
    b.save_task(&task).unwrap();
    b.save_note(id, "Nota escrita em B.").unwrap();
    for _ in 0..2 {
        fsync(&mut a);
        fsync(&mut b);
    }
    for (who, store) in [("A", &a), ("B", &b)] {
        assert_eq!(records(store), 1, "{who}");
        assert_eq!(
            store.load_document(record_id(store)).unwrap().capture.title,
            "Pedido do fornecedor, revisto em B",
            "{who}"
        );
        assert_eq!(rows_of_task(store, 0), 1, "{who}");
        assert_eq!(
            task_of(store, 0).title,
            "Examinar o pedido, revisto em B",
            "{who}"
        );
        assert_eq!(task_of(store, 1).title, "Responder ao fornecedor", "{who}");
    }
    assert!(cards(&a).is_empty(), "{:?}", described(&cards(&a)));
    let held = cards(&b);
    let note_kept = held.iter().any(|c| {
        matches!(&c.mutation, IntranetMutation::SaveNote { note, .. } if note == "Nota escrita em B.")
    }) || b.load_document(record_id(&b)).unwrap().note == "Nota escrita em B.";
    assert!(note_kept, "{:?}", described(&held));
    assert!(
        held.iter()
            .all(|c| matches!(c.mutation, IntranetMutation::SaveNote { .. })),
        "{:?}",
        described(&held)
    );
}

/// Finding 6. Once joined, edits made on either computer are proved by the
/// one identity both now have: they reach the other with no card, and no
/// alias of identities is left in either library.
#[test]
fn edits_after_the_convergence_reach_both_computers_without_cards() {
    let (_dir, mut a, mut b) = converged();
    for store in [&a, &b] {
        assert!(!has_aliases(store));
    }
    a.save_note(record_id(&a), "Nota de A depois da junção.")
        .unwrap();
    let mut task = task_of(&b, 0);
    task.priority = "urgente".into();
    b.save_task(&task).unwrap();
    b.complete_task(task_of(&b, 1).id).unwrap();
    for _ in 0..2 {
        assert!(fsync(&mut a).notes.is_empty());
        assert!(fsync(&mut b).notes.is_empty());
    }
    for (who, store) in [("A", &a), ("B", &b)] {
        assert!(
            cards(store).is_empty(),
            "{who}: {:?}",
            described(&cards(store))
        );
        assert_eq!(
            store.load_document(record_id(store)).unwrap().note,
            "Nota de A depois da junção.",
            "{who}"
        );
        assert_eq!(task_of(store, 0).priority, "urgente", "{who}");
        assert_eq!(task_of(store, 1).status, "concluida", "{who}");
        assert!(!has_aliases(store), "{who}");
    }
}

/// Finding 6. A task, or the record, that A sent to the Lixeira before B's
/// copy arrives is never joined: B's creation of it is refused there, and
/// it and what B did to it stay in cards on B; the item stays in A's
/// Lixeira, on both.
#[test]
fn a_trashed_task_or_record_of_a_is_never_joined() {
    use crate::trash::{Kind, Target};
    // The task.
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    a.trash_item(Target {
        kind: Kind::Task,
        id: task_of(&a, 0).id,
    })
    .unwrap();
    b.complete_task(task_of(&b, 0).id).unwrap();
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    let wanted = uid(REQUEST, 0);
    for (who, store) in [("A", &a), ("B", &b)] {
        assert_eq!(rows_of_task(store, 0), 1, "{who}");
        assert!(
            !store.list_tasks().unwrap().iter().any(|t| t.uid == wanted),
            "{who}: still in the Lixeira"
        );
        assert_eq!(task_of(store, 1).title, "Responder ao fornecedor", "{who}");
    }
    let held = cards(&b);
    assert!(
        held.iter()
            .any(|c| c.item_label.contains("Examinar o pedido")
                && c.reason.to_lowercase().contains("lixeira")),
        "{:?}",
        described(&held)
    );
    assert!(!has_aliases(&a) && !has_aliases(&b));

    // The record.
    let (_dir, mut a, mut b) = computers();
    run(&mut a, &document_plan());
    run(&mut b, &document_plan());
    a.trash_item(Target {
        kind: Kind::Document,
        id: record_id(&a),
    })
    .unwrap();
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    for (who, store) in [("A", &a), ("B", &b)] {
        assert_eq!(records(store), 0, "{who}: in the Lixeira");
        let rows: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM requests WHERE request_id=?1",
                [REQUEST],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1, "{who}: one record");
    }
    let held = cards(&b);
    assert!(
        held.iter().any(|c| {
            matches!(&c.mutation, IntranetMutation::ImportCapture { capture, .. } if capture.title == TITLE)
                && c.reason.to_lowercase().contains("lixeira")
        }),
        "{:?}",
        described(&held)
    );
}
