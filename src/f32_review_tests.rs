//! Review of F3.2 (`revisao-f3-2.md`): one test per finding, written before
//! the fix; each says why it fails on `135b16b`, or that it is a guard.
//! The prefix matrix of `desenho-f3-v2.md` §6 (F2) simulates a device of
//! Ponte 0.52.0 (the first level-2 release, which maps only the records)
//! with the per-thread kind set of the mapper: on the test thread for the
//! device the test drives, and on the connection threads of a main
//! computer through `mapper::hooks::host_addressed`.
#![allow(clippy::all)]

use crate::f31a2_tests::{cards, sync};
use crate::f3a2_tests::{edit_last_queued, two, Team};
use crate::idmap::IdKind;
use crate::idrefs::Proof;
use crate::saiop::SaiopAttendance;
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
use std::collections::BTreeMap;

/// The kinds Ponte 0.52.0 maps.
const OLD: &[&str] = &["document", "capture", "note", "draft", "analysis", "link"];

/// Runs `f` on this thread with the kind set of 0.52.0 (`old`) or of this
/// build.
fn on<T>(old: bool, f: impl FnOnce() -> T) -> T {
    crate::mapper::hooks::ADDRESSED.with(|k| *k.borrow_mut() = old.then(|| OLD.to_vec()));
    let out = f();
    crate::mapper::hooks::ADDRESSED.with(|k| *k.borrow_mut() = None);
    out
}

fn loose(title: &str) -> Task {
    let mut task = Task::standalone();
    task.title = title.into();
    task
}

fn titled(store: &Store, title: &str) -> Task {
    let found: Vec<Task> = store
        .list_tasks()
        .unwrap()
        .into_iter()
        .filter(|t| t.title == title)
        .collect();
    assert_eq!(found.len(), 1, "one task “{title}”: {found:?}");
    found.into_iter().next().unwrap()
}

fn att(store: &Store, subject: &str) -> SaiopAttendance {
    store
        .list_saiop_attendances()
        .unwrap()
        .into_iter()
        .find(|a| a.subject == subject)
        .unwrap()
}

fn new_attendance(store: &mut Store, subject: &str) -> i64 {
    let mut a = SaiopAttendance::new_manual();
    a.subject = subject.into();
    store.save_saiop_attendance(&a, None).unwrap()
}

fn task(id: i64) -> Target {
    Target {
        kind: Kind::Task,
        id,
    }
}

fn purge(store: &mut Store, id: i64) {
    store.trash_item(task(id)).unwrap();
    store.purge_trash_item(task(id)).unwrap();
}

// ------------------------------------------------------------------ F1 --

/// F1, the sender half: purging a task takes it out of the atendimentos
/// that named it, in the same transaction (as a restore repairs the
/// dependencies); purging the record of a task too.
///
/// Red on `135b16b`: nothing prunes `task_ids`; the dead number stays.
#[test]
fn rev_f32_1_purge_takes_the_task_out_of_its_atendimentos() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("p.sqlite3")).unwrap();
    let aid = new_attendance(&mut store, "Atendimento");
    let first = store
        .create_task_for_saiop(aid, "Primeira", "normal", "", "")
        .unwrap()
        .unwrap();
    let second = store
        .create_task_for_saiop(aid, "Segunda", "normal", "", "")
        .unwrap()
        .unwrap();
    assert_eq!(att(&store, "Atendimento").task_ids, vec![first, second]);
    purge(&mut store, first);
    assert_eq!(att(&store, "Atendimento").task_ids, vec![second]);
    // The record of a task purged: its tasks go with it, and so do their
    // numbers in the atendimentos.
    let doc = store
        .import_capture(&crate::f3a2_tests::capture(
            "SEFAZ-PRO-2026/03001",
            "Registro com tarefa.",
        ))
        .unwrap()
        .document_id;
    let of_doc = store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.document_id == Some(doc))
        .unwrap()
        .id;
    let mut a = att(&store, "Atendimento");
    a.task_ids.push(of_doc);
    store.save_saiop_attendance(&a, None).unwrap();
    let target = Target {
        kind: Kind::Document,
        id: doc,
    };
    store.trash_item(target.clone()).unwrap();
    store.purge_trash_item(target).unwrap();
    assert_eq!(att(&store, "Atendimento").task_ids, vec![second]);
}

/// F1, the sender half on the queue: a save of an atendimento that still
/// names a task this library no longer has drops that number before its
/// proofs are taken, so no site of it is unprovable; the edit reaches the
/// main computer, with no card.
///
/// Red on `135b16b`: the dead number is queued with an `Unprovable` proof
/// and the main computer refuses the edit (a card).
#[test]
fn rev_f32_1_a_dead_task_number_is_never_sent() {
    let mut t = Team::new();
    t.client.sync_from_host(false).unwrap();
    let aid = new_attendance(&mut t.host, "Atendimento");
    let live = t
        .host
        .create_task_for_saiop(aid, "Viva", "normal", "", "")
        .unwrap()
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    t.offline();
    let mut mine = att(&t.client, "Atendimento");
    let here = titled(&t.client, "Viva").id;
    assert_eq!(mine.task_ids, vec![here]);
    mine.task_ids.push(here + 1000);
    mine.observation = "edição com número morto".into();
    t.client.save_saiop_attendance(&mine, None).unwrap();
    let queued = t.client.list_offline_outbox().unwrap().pop().unwrap();
    match &queued.mutation {
        crate::intranet::IntranetMutation::SaveSaiopAttendance { attendance, .. } => {
            assert_eq!(
                attendance.task_ids,
                vec![here],
                "the dead number is dropped"
            )
        }
        other => panic!("{other:?}"),
    }
    let refs = queued.refs.expect("refs");
    assert!(
        refs.mutation
            .iter()
            .all(|r| !matches!(r.proof, Proof::Unprovable | Proof::Frame)),
        "{refs:?}"
    );
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    let there = att(&t.host, "Atendimento");
    assert_eq!(there.observation, "edição com número morto");
    assert_eq!(there.task_ids, vec![live]);
}

/// F1 in the shared folder (`probe_folder_dangling_new`): A purges the task
/// of an atendimento and edits the atendimento before the next exchange.
/// B gets the edit, nobody gets a card, and no device keeps a dead number.
///
/// Red on `135b16b`: A's edit is a card (its dead task site is
/// unprovable), and B never gets it.
#[test]
fn rev_f32_1_folder_edit_after_a_purge_reaches_the_other_device() {
    let (_dir, _path, mut a, mut b) = two();
    let aid = new_attendance(&mut a, "Atendimento");
    let tid = a
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    purge(&mut a, tid);
    let mut mine = att(&a, "Atendimento");
    mine.observation = "edição depois de apagar a tarefa".into();
    a.save_saiop_attendance(&mine, None).unwrap();
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    for store in [&a, &b] {
        let there = att(store, "Atendimento");
        assert_eq!(there.observation, "edição depois de apagar a tarefa");
        assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
        assert!(cards(store).is_empty(), "{:?}", cards(store));
    }
}

/// F1 against a main computer of this build: a client of Ponte 0.52.0
/// (tasks not mapped) whose atendimento still names a task that no longer
/// exists there (purged under 0.52.0, which pruned nothing) edits it
/// online. The main computer applies the edit and keeps no dead number.
///
/// Red on `135b16b`: the client proves the dead number by its frame (a
/// row without identity of a kind it does not map), and this build
/// refuses a task's `Frame` even in the identical frame: a card, for good.
#[test]
fn rev_f32_1_an_old_client_edits_an_atendimento_with_a_dead_task() {
    let mut t = Team::new();
    on(true, || {
        t.client.sync_from_host(false).unwrap();
        t.client.sync_from_host(false).unwrap();
    });
    let aid = new_attendance(&mut t.host, "Atendimento");
    let tid = t
        .host
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    // Purged as 0.52.0 purged it: the row goes, the atendimento keeps the
    // number.
    t.host
        .conn
        .execute("DELETE FROM tasks WHERE id=?1", [tid])
        .unwrap();
    on(true, || {
        t.client.sync_from_host(false).unwrap();
        let mut mine = att(&t.client, "Atendimento");
        mine.observation = "edição do cliente antigo".into();
        // The dead number goes as 0.52.0 sends it.
        mine.task_ids = vec![tid];
        t.client.save_saiop_attendance(&mine, None)
    })
    .unwrap();
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    let there = att(&t.host, "Atendimento");
    assert_eq!(there.observation, "edição do cliente antigo");
    assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
}

/// F1, the receiver half, as 0.52.0 writes it: the queued edit of an
/// atendimento with a dead task number proved by `Frame` (made here by
/// hand, as 0.52.0 queues it) reaches the main computer in the identical
/// frame and applies. And this build never writes `Frame` for a task: a
/// task without identity is `Unprovable`, one with identity `Ident`.
///
/// Red on `135b16b`: the main computer refuses a task's `Frame` (a card).
#[test]
fn rev_f32_1_a_task_frame_holds_in_the_identical_frame() {
    let mut t = Team::new();
    t.client.sync_from_host(false).unwrap();
    let aid = new_attendance(&mut t.host, "Atendimento");
    let tid = t
        .host
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    t.offline();
    let here = titled(&t.client, "Tarefa do atendimento").id;
    let mut mine = att(&t.client, "Atendimento");
    mine.observation = "edição com Frame".into();
    t.client.save_saiop_attendance(&mine, None).unwrap();
    edit_last_queued(&t.client, |entry| {
        for site in &mut entry.refs.as_mut().unwrap().mutation {
            if site.kind == IdKind::Task {
                site.proof = Proof::Frame;
            }
        }
    });
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    let there = att(&t.host, "Atendimento");
    assert_eq!(there.observation, "edição com Frame");
    assert_eq!(there.task_ids, vec![tid]);
    // What this build writes for a task.
    t.offline();
    let doc = t.client.list_documents("").unwrap()[0].id;
    t.client.relink_task(here, Some(doc), None).unwrap();
    let proofs = |store: &Store| -> Vec<Proof> {
        let entry = store.list_offline_outbox().unwrap().pop().unwrap();
        entry
            .refs
            .unwrap()
            .mutation
            .into_iter()
            .filter(|r| r.kind == IdKind::Task)
            .map(|r| r.proof)
            .collect()
    };
    assert!(matches!(proofs(&t.client)[..], [Proof::Ident(_)]));
    t.client
        .conn
        .execute(
            "DELETE FROM item_ident WHERE kind='task' AND row_id=?1",
            [here],
        )
        .unwrap();
    t.client.relink_task(here, None, None).unwrap();
    assert_eq!(proofs(&t.client), vec![Proof::Unprovable]);
}

// ------------------------------------------------------------------ F3 --

/// F3: a mapped adoption of a copy whose atendimento and task name a task
/// the copy does not have removes that number from the list; it never
/// writes 0 there.
///
/// Red on `135b16b`: the dead number becomes 0 (`task_ids = [0, n]`,
/// `dependencies = [0]`).
#[test]
fn rev_f32_3_a_dead_task_number_is_removed_never_zero() {
    let (_dir, _path, mut a, _b) = two();
    let aid = new_attendance(&mut a, "Atendimento");
    let live = a
        .create_task_for_saiop(aid, "Viva", "normal", "", "")
        .unwrap()
        .unwrap();
    let with_deps = a.save_task(&loose("Com dependências")).unwrap();
    let epoch = crate::idents::origin(&a.conn)
        .unwrap()
        .2
        .unwrap_or_default();
    let mut copy = a.export_with_idents(&epoch).unwrap();
    let dead = copy.tasks.iter().map(|t| t.id).max().unwrap() + 50;
    for row in &mut copy.saiop_attendances {
        row.attendance.task_ids = vec![dead, live];
    }
    for row in copy.tasks.iter_mut().filter(|t| t.id == with_deps) {
        row.dependencies = vec![dead];
        row.parent_task_id = Some(dead);
    }
    let tx = a.conn.unchecked_transaction().unwrap();
    let floor = crate::idents::id_floor(&tx).unwrap();
    let mapping = crate::mapper::plan(&tx, &copy, &floor).unwrap();
    let mapped = crate::mapper::apply(&copy, &mapping);
    drop(tx);
    let here_live = mapped.tasks.iter().find(|t| t.title == "Viva").unwrap().id;
    assert_eq!(
        mapped.saiop_attendances[0].attendance.task_ids,
        vec![here_live]
    );
    let deps = mapped
        .tasks
        .iter()
        .find(|t| t.title == "Com dependências")
        .unwrap();
    assert!(deps.dependencies.is_empty(), "{:?}", deps.dependencies);
    assert_eq!(deps.parent_task_id, None);
}

// ------------------------------------------------------------------ F4 --

/// F4: the mapping stays one-to-one. A row here whose identity L the main
/// computer bound to H is the copy's row of H; if the copy also carried a
/// row with L (it never should), that row gets a number of its own instead
/// of the same one.
///
/// Red on `135b16b`: both rows of the copy get the number of the row here.
#[test]
fn rev_f32_4_the_mapping_stays_one_to_one() {
    let (_dir, _path, mut a, _b) = two();
    let id = a.save_task(&loose("Ligada")).unwrap();
    let mine = crate::f3a2_tests::ident(&a, "task", id);
    let bound = crate::f3b2_tests::fresh_ident();
    a.conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS ident_alias(kind TEXT NOT NULL, alias TEXT NOT NULL, ident TEXT NOT NULL, PRIMARY KEY(kind,alias));",
        )
        .unwrap();
    a.conn
        .execute(
            "INSERT INTO ident_alias(kind,alias,ident) VALUES('task',?1,?2)",
            [&mine, &bound],
        )
        .unwrap();
    let epoch = crate::idents::origin(&a.conn)
        .unwrap()
        .2
        .unwrap_or_default();
    let mut copy = a.export_with_idents(&epoch).unwrap();
    // The copy holds the item under H at one row and, at another, a row
    // that still carries L.
    let top = copy.tasks.iter().map(|t| t.id).max().unwrap();
    let mut twin = copy.tasks.iter().find(|t| t.id == id).unwrap().clone();
    twin.id = top + 1;
    twin.uid = uuid::Uuid::new_v4().to_string();
    copy.tasks.push(twin);
    for row in copy
        .idents
        .iter_mut()
        .filter(|r| r.0 == "task" && r.1 == id)
    {
        row.2 = bound.clone();
    }
    copy.idents.push(crate::idents::IdentRow(
        "task".into(),
        top + 1,
        mine.clone(),
    ));
    let tx = a.conn.unchecked_transaction().unwrap();
    let floor = crate::idents::id_floor(&tx).unwrap();
    let mapping = crate::mapper::plan(&tx, &copy, &floor).unwrap();
    let mapped = crate::mapper::apply(&copy, &mapping);
    drop(tx);
    let mut numbers: Vec<i64> = mapped.tasks.iter().map(|t| t.id).collect();
    let all = numbers.len();
    numbers.sort();
    numbers.dedup();
    assert_eq!(numbers.len(), all, "two rows of the copy got one number");
}

// ------------------------------------------------------------------ F5 --

/// F5: the refusal of a duplicated task says where the two copies are and
/// how to end it (one in the Lixeira must be deleted for good there).
///
/// Red on `135b16b`: the message says only "apague a que sobra", which
/// sends it to the Lixeira, where it still holds the uid.
#[test]
fn rev_f32_5_the_duplicate_message_says_where_the_copies_are() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("dup.sqlite3")).unwrap();
    let mut t = loose("Repetida");
    t.uid = uuid::Uuid::new_v4().to_string();
    let id = store.save_task(&t).unwrap();
    store
        .conn
        .execute(
            "INSERT INTO tasks(document_id,payload,uid) SELECT document_id,payload,uid FROM tasks WHERE id=?1",
            [id],
        )
        .unwrap();
    let twin = store.conn.last_insert_rowid();
    let both = format!("{:#}", store.save_task(&t).unwrap_err());
    assert!(both.contains("tarefa duplicada"), "{both}");
    assert!(both.contains("as duas estão na lista"), "{both}");
    store.trash_item(task(twin)).unwrap();
    let one = format!("{:#}", store.save_task(&t).unwrap_err());
    assert!(one.contains("tarefa duplicada"), "{one}");
    assert!(one.contains("Lixeira"), "{one}");
    assert!(one.contains("apague de vez"), "{one}");
}

// ------------------------------------------------------- F2: the matrix --

/// What a device holds of the scenario, by title (numbers differ between
/// devices): each task with its notes, situation, record, parent and
/// dependencies; the atendimento with its observation and tasks; the
/// number of cards.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    tasks: BTreeMap<String, (String, String, String, String, Vec<String>)>,
    attendances: BTreeMap<String, (String, Vec<String>)>,
    cards: usize,
}

fn outcome(store: &Store) -> Outcome {
    let tasks = store.list_tasks().unwrap();
    let name = |id: i64| {
        tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.clone())
            .unwrap_or_else(|| format!("(sem tarefa {id})"))
    };
    let docs = store.list_documents("").unwrap();
    let number = |id: Option<i64>| {
        id.and_then(|d| docs.iter().find(|x| x.id == d))
            .map(|d| d.document_number.clone())
            .unwrap_or_default()
    };
    Outcome {
        tasks: tasks
            .iter()
            .filter(|t| t.action != "triar")
            .map(|t| {
                let mut deps: Vec<String> = t.dependencies.iter().map(|d| name(*d)).collect();
                deps.sort();
                (
                    t.title.clone(),
                    (
                        t.notes.clone(),
                        t.status.clone(),
                        number(t.document_id),
                        t.parent_task_id.map(name).unwrap_or_default(),
                        deps,
                    ),
                )
            })
            .collect(),
        attendances: store
            .list_saiop_attendances()
            .unwrap()
            .into_iter()
            .map(|a| {
                let mut names: Vec<String> = a.task_ids.iter().map(|d| name(*d)).collect();
                names.sort();
                (a.subject.clone(), (a.observation.clone(), names))
            })
            .collect(),
        cards: cards(store).len(),
    }
}

fn edit_notes(store: &mut Store, title: &str, notes: &str) {
    let mut t = titled(store, title);
    t.notes = notes.into();
    store.save_task(&t).unwrap();
}

fn child(store: &mut Store, title: &str, parent: &str, deps: &[&str]) {
    let mut t = loose(title);
    t.parent_task_id = Some(titled(store, parent).id);
    t.dependencies = deps.iter().map(|d| titled(store, d).id).collect();
    store.save_task(&t).unwrap();
}

fn relink(store: &mut Store, title: &str, number: &str) {
    let id = titled(store, title).id;
    let doc = crate::f31a2_tests::doc(store, number).unwrap();
    store.relink_task(id, Some(doc), None).unwrap();
}

fn delete(store: &mut Store, title: &str) {
    let id = titled(store, title).id;
    store.trash_item(task(id)).unwrap();
}

fn edit_attendance(store: &mut Store, subject: &str, observation: &str, tasks: &[&str]) {
    let mut a = att(store, subject);
    a.observation = observation.into();
    a.task_ids = tasks.iter().map(|t| titled(store, t).id).collect();
    store.save_saiop_attendance(&a, None).unwrap();
}

const RECORD: &str = "SEFAZ-PRO-2026/04001";

/// One cell of the shared-folder matrix: A with the kind set of 0.52.0
/// (`a_old`) or of this build, B likewise. Both share tasks and an
/// atendimento, cross two new tasks made at the same number, then each
/// changes, on its side, a task, a subtask with parent and dependencies, a
/// move to a record, a deletion and the atendimento's tasks.
fn folder_cell(a_old: bool, b_old: bool) -> (Outcome, Outcome) {
    let (_dir, _path, mut a, mut b) = two();
    on(a_old, || {
        a.import_capture(&crate::f3a2_tests::capture(RECORD, "Registro."))
            .unwrap();
        for title in ["T1", "T2", "T3", "T4"] {
            a.save_task(&loose(title)).unwrap();
        }
        let aid = new_attendance(&mut a, "Atendimento");
        let _ = aid;
        edit_attendance(&mut a, "Atendimento", "", &["T1"]);
    });
    let (sa, sb) = (
        |s: &mut Store| on(a_old, || sync(s)),
        |s: &mut Store| on(b_old, || sync(s)),
    );
    sa(&mut a);
    sb(&mut b);
    on(a_old, || a.save_task(&loose("X")).unwrap());
    on(b_old, || b.save_task(&loose("Y")).unwrap());
    sa(&mut a);
    sb(&mut b);
    sa(&mut a);
    sb(&mut b);
    on(a_old, || {
        edit_notes(&mut a, "T1", "de A");
        child(&mut a, "Filha de X", "X", &["X", "T2"]);
        relink(&mut a, "T2", RECORD);
        delete(&mut a, "T3");
        edit_attendance(&mut a, "Atendimento", "de A", &["T1", "X"]);
    });
    on(b_old, || {
        edit_notes(&mut b, "X", "de B");
        child(&mut b, "Filha de Y", "Y", &["Y", "T1"]);
        relink(&mut b, "Y", RECORD);
        delete(&mut b, "T4");
    });
    sa(&mut a);
    sb(&mut b);
    sa(&mut a);
    sb(&mut b);
    (outcome(&a), outcome(&b))
}

/// F2 / v2 §6 `f3_0_prefix_matrix`, shared folder: 0.52.0 and this build,
/// in every combination of sender and receiver (both directions in each
/// cell), give identical outcomes, the same on both devices.
///
/// Guard on `135b16b` (the scenario has no dead number): it proves the
/// wire is the same for both prefixes.
#[test]
fn f3_0_prefix_matrix_folder() {
    let reference = folder_cell(false, false);
    assert_eq!(reference.0, reference.1, "A and B agree");
    assert_eq!(reference.0.cards, 0, "{:?}", reference.0);
    assert_eq!(reference.0.tasks["T1"].0, "de A");
    assert_eq!(reference.0.tasks["X"].0, "de B");
    assert_eq!(reference.0.tasks["Filha de X"].3, "X");
    assert_eq!(reference.0.tasks["Filha de Y"].4, vec!["T1", "Y"]);
    assert_eq!(reference.0.tasks["Y"].2, RECORD);
    assert!(!reference.0.tasks.contains_key("T3") && !reference.0.tasks.contains_key("T4"));
    assert_eq!(reference.0.attendances["Atendimento"].1, vec!["T1", "X"]);
    for (a_old, b_old) in [(true, false), (false, true), (true, true)] {
        let cell = folder_cell(a_old, b_old);
        assert_eq!(cell.0, reference.0, "A in cell ({a_old}, {b_old})");
        assert_eq!(cell.1, reference.1, "B in cell ({a_old}, {b_old})");
    }
}

/// Restores the main computer's kind set when a cell ends.
struct HostKinds(std::path::PathBuf);

impl Drop for HostKinds {
    fn drop(&mut self) {
        crate::mapper::hooks::host_addressed(&self.0, None);
    }
}

/// One cell of the team matrix: the client with the kind set of 0.52.0
/// (`client_old`) or of this build, the main computer likewise. The client
/// changes offline (a task, a subtask with parent and dependencies on a
/// task it made offline at the number the main computer gave another, a
/// move, a deletion, the atendimento's tasks, adding one to those it
/// adopted after the main computer purged another of them) and online; the
/// main computer changes too.
fn team_cell(client_old: bool, host_old: bool) -> (Outcome, Outcome) {
    let mut t = Team::new();
    let _kinds = HostKinds(t.db.clone());
    crate::mapper::hooks::host_addressed(&t.db, host_old.then_some(OLD));
    let sync = |t: &mut Team| on(client_old, || t.client.sync_from_host(false).unwrap());
    sync(&mut t);
    sync(&mut t);
    on(host_old, || {
        t.host
            .import_capture(&crate::f3a2_tests::capture(RECORD, "Registro."))
            .unwrap();
        for title in ["T1", "T2", "T3", "T5"] {
            t.host.save_task(&loose(title)).unwrap();
        }
        new_attendance(&mut t.host, "Atendimento");
        edit_attendance(&mut t.host, "Atendimento", "", &["T1", "T5"]);
    });
    sync(&mut t);
    on(host_old, || {
        let id = titled(&t.host, "T5").id;
        purge(&mut t.host, id);
    });
    sync(&mut t);
    t.offline();
    on(host_old, || t.host.save_task(&loose("X")).unwrap());
    on(client_old, || {
        t.client.save_task(&loose("Y")).unwrap();
        edit_notes(&mut t.client, "T1", "do cliente");
        child(&mut t.client, "Filha de Y", "Y", &["Y", "T2"]);
        relink(&mut t.client, "T2", RECORD);
        delete(&mut t.client, "T3");
        let mut a = att(&t.client, "Atendimento");
        a.observation = "do cliente".into();
        a.task_ids.push(titled(&t.client, "T2").id);
        t.client.save_saiop_attendance(&a, None).unwrap();
    });
    on(host_old, || edit_notes(&mut t.host, "X", "do principal"));
    t.online();
    sync(&mut t);
    sync(&mut t);
    on(client_old, || {
        edit_notes(&mut t.client, "Y", "online");
        let mut a = att(&t.client, "Atendimento");
        a.observation = "online".into();
        t.client.save_saiop_attendance(&a, None).unwrap();
    });
    sync(&mut t);
    let out = (on(host_old, || outcome(&t.host)), outcome(&t.client));
    out
}

/// F2 / v2 §6 `f3_0_prefix_matrix`, team: a client and a main computer of
/// 0.52.0 or of this build, in every combination, give identical outcomes
/// on both sides, with no card.
///
/// Red on `135b16b`: the main computer's purge leaves the dead number in
/// the atendimento; the client keeps it (0.52.0) or turns it into 0 (this
/// build), and its edit of the atendimento carries it: a card where the
/// main computer maps tasks, a 0 or a dead number in the list elsewhere.
#[test]
fn f3_0_prefix_matrix_team() {
    let reference = team_cell(false, false);
    let (host, client) = &reference;
    assert_eq!(host.tasks, client.tasks, "host and client agree");
    assert_eq!(host.attendances, client.attendances);
    assert_eq!(client.cards, 0, "{client:?}");
    assert_eq!(host.tasks["T1"].0, "do cliente");
    assert_eq!(host.tasks["X"].0, "do principal");
    assert_eq!(host.tasks["Y"].0, "online");
    assert_eq!(host.tasks["Filha de Y"].3, "Y");
    assert_eq!(host.tasks["Filha de Y"].4, vec!["T2", "Y"]);
    assert_eq!(host.tasks["T2"].2, RECORD);
    assert!(!host.tasks.contains_key("T3"));
    assert_eq!(
        host.attendances["Atendimento"],
        ("online".to_owned(), vec!["T1".to_owned(), "T2".to_owned()])
    );
    for (client_old, host_old) in [(true, false), (false, true), (true, true)] {
        let cell = team_cell(client_old, host_old);
        assert_eq!(
            cell.0, reference.0,
            "host in cell ({client_old}, {host_old})"
        );
        assert_eq!(
            cell.1, reference.1,
            "client in cell ({client_old}, {host_old})"
        );
    }
}

// ------------------------------------------- re-check (revisao-f3-2-recheck) --

/// Leaves the atendimento of `store` that names the task `title` with a
/// dead number, as 0.52.0 left it after a purge (the row gone, the number
/// kept): the task row is deleted by hand, nothing prunes.
fn dead_as_0_52(store: &Store, title: &str) -> i64 {
    let id = titled(store, title).id;
    store
        .conn
        .execute("DELETE FROM tasks WHERE id=?1", [id])
        .unwrap();
    id
}

/// N1, team, a client that is up to date and queues: the atendimento
/// already held a dead task number when this build opened the libraries
/// (both sides). The client's offline edit, which leaves the tasks alone,
/// reaches the main computer with no card.
///
/// Red on `7d03ac5`: the queue proves the base from the stored row, the
/// dead number is `Unprovable`, and the edit becomes a card.
#[test]
fn recheck_n1_dead_number_from_before_the_build_team_queue() {
    let mut t = Team::new();
    t.client.sync_from_host(false).unwrap();
    let aid = new_attendance(&mut t.host, "Atendimento");
    t.host
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    dead_as_0_52(&t.host, "Tarefa do atendimento");
    let dead = dead_as_0_52(&t.client, "Tarefa do atendimento");
    assert_eq!(att(&t.client, "Atendimento").task_ids, vec![dead]);
    t.offline();
    let mut mine = att(&t.client, "Atendimento");
    mine.observation = "edição na fila".into();
    t.client.save_saiop_attendance(&mine, None).unwrap();
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    for store in [&t.host, &t.client] {
        let there = att(store, "Atendimento");
        assert_eq!(there.observation, "edição na fila");
        assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
    }
}

/// N1, team, an online client and the main computer itself: the same
/// atendimento with a dead number from before the build, edited online by
/// the client, then by the main computer: both apply, no card.
///
/// Guard on `7d03ac5` (an online save captures no base).
#[test]
fn recheck_n1_dead_number_from_before_the_build_online_and_host() {
    let mut t = Team::new();
    t.client.sync_from_host(false).unwrap();
    let aid = new_attendance(&mut t.host, "Atendimento");
    t.host
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    dead_as_0_52(&t.host, "Tarefa do atendimento");
    dead_as_0_52(&t.client, "Tarefa do atendimento");
    let mut mine = att(&t.client, "Atendimento");
    mine.observation = "edição online".into();
    t.client.save_saiop_attendance(&mine, None).unwrap();
    assert_eq!(att(&t.host, "Atendimento").observation, "edição online");
    let mut theirs = att(&t.host, "Atendimento");
    theirs.observation = "edição do principal".into();
    t.host.save_saiop_attendance(&theirs, None).unwrap();
    t.client.sync_from_host(false).unwrap();
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    for store in [&t.host, &t.client] {
        let there = att(store, "Atendimento");
        assert_eq!(there.observation, "edição do principal");
        assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
    }
}

/// N1, shared folder: A's queued edit of an atendimento with a dead number
/// from before the build reaches B, with no card.
///
/// Red on `7d03ac5`: the base of A's queued edit carries the dead number
/// as `Unprovable`: a card, and B never gets the edit.
#[test]
fn recheck_n1_dead_number_from_before_the_build_folder_queue() {
    let (_dir, _path, mut a, mut b) = two();
    let aid = new_attendance(&mut a, "Atendimento");
    a.create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    dead_as_0_52(&a, "Tarefa do atendimento");
    dead_as_0_52(&b, "Tarefa do atendimento");
    let mut mine = att(&a, "Atendimento");
    mine.observation = "edição na pasta".into();
    a.save_saiop_attendance(&mine, None).unwrap();
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    for store in [&a, &b] {
        let there = att(store, "Atendimento");
        assert_eq!(there.observation, "edição na pasta");
        assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
        assert!(cards(store).is_empty(), "{:?}", cards(store));
    }
}

/// N1, the clean-up at opening: a library opened by this build takes the
/// dead task numbers out of its atendimentos once (a second opening finds
/// nothing to do and changes nothing).
///
/// Red on `7d03ac5`: nothing prunes what is already stored.
#[test]
fn recheck_n1_opening_prunes_dead_numbers_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("abrir.sqlite3");
    let mut store = Store::open(&path).unwrap();
    let aid = new_attendance(&mut store, "Atendimento");
    let live = store
        .create_task_for_saiop(aid, "Viva", "normal", "", "")
        .unwrap()
        .unwrap();
    store
        .create_task_for_saiop(aid, "Morta", "normal", "", "")
        .unwrap()
        .unwrap();
    dead_as_0_52(&store, "Morta");
    // As 0.52.0 left it: never pruned.
    store
        .conn
        .execute(
            "DELETE FROM saiop_settings WHERE key=?1",
            ["dead_task_ids_pruned"],
        )
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(att(&store, "Atendimento").task_ids, vec![live]);
    let payload: Vec<u8> = store
        .conn
        .query_row("SELECT payload FROM saiop_attendances", [], |r| r.get(0))
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    let again: Vec<u8> = store
        .conn
        .query_row("SELECT payload FROM saiop_attendances", [], |r| r.get(0))
        .unwrap();
    assert_eq!(again, payload, "the second opening changes nothing");
}

/// N3: the old device's side carries a dead number this build's pruning did
/// not remove, as 0.52.0 sends it (the change and its base name it, proved
/// by its frame). Team, queued: the main computer of this build applies the
/// edit, with no card, and keeps no dead number.
///
/// Guard on `7d03ac5` (the receiver half of F1).
#[test]
fn recheck_n3_old_client_queue_carries_a_dead_number() {
    let mut t = Team::new();
    on(true, || {
        t.client.sync_from_host(false).unwrap();
        t.client.sync_from_host(false).unwrap();
    });
    let aid = new_attendance(&mut t.host, "Atendimento");
    t.host
        .create_task_for_saiop(aid, "Tarefa do atendimento", "normal", "", "")
        .unwrap()
        .unwrap();
    on(true, || t.client.sync_from_host(false).unwrap());
    dead_as_0_52(&t.host, "Tarefa do atendimento");
    let dead = dead_as_0_52(&t.client, "Tarefa do atendimento");
    t.offline();
    on(true, || {
        let mut mine = att(&t.client, "Atendimento");
        mine.observation = "edição antiga na fila".into();
        t.client.save_saiop_attendance(&mine, None).unwrap();
    });
    // What 0.52.0 queues: the dead number in the change and in its base,
    // proved by its frame.
    edit_last_queued(&t.client, |entry| {
        let with_dead = |m: &mut crate::intranet::IntranetMutation| {
            if let crate::intranet::IntranetMutation::SaveSaiopAttendance { attendance, .. } = m {
                attendance.task_ids = vec![dead];
            }
        };
        with_dead(&mut entry.mutation);
        if let Some(base) = entry.base.as_mut() {
            with_dead(base);
        }
        let refs = entry.refs.as_mut().unwrap();
        let site = crate::idrefs::Ref {
            kind: IdKind::Task,
            row: dead,
            proof: Proof::Frame,
            link: None,
        };
        refs.mutation.retain(|r| r.kind != IdKind::Task);
        refs.mutation.push(site.clone());
        refs.base.retain(|r| r.kind != IdKind::Task);
        if entry.base.is_some() {
            refs.base.push(site);
        }
    });
    t.online();
    on(true, || t.client.sync_from_host(false).unwrap());
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    let there = att(&t.host, "Atendimento");
    assert_eq!(there.observation, "edição antiga na fila");
    assert!(there.task_ids.is_empty(), "{:?}", there.task_ids);
}

/// N4: when the copy carries both identities of one row here (its own and
/// the one a binding gave it), the row of the copy with the row's own
/// identity keeps the number here, whatever the copy's order.
///
/// Red on `7d03ac5`: the first in the copy's order keeps it.
#[test]
fn recheck_n4_the_own_identity_keeps_the_number() {
    for alias_first in [true, false] {
        let (_dir, _path, mut a, _b) = two();
        let id = a.save_task(&loose("Ligada")).unwrap();
        let mine = crate::f3a2_tests::ident(&a, "task", id);
        let bound = crate::f3b2_tests::fresh_ident();
        a.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS ident_alias(kind TEXT NOT NULL, alias TEXT NOT NULL, ident TEXT NOT NULL, PRIMARY KEY(kind,alias));",
            )
            .unwrap();
        a.conn
            .execute(
                "INSERT INTO ident_alias(kind,alias,ident) VALUES(?1,?2,?3)",
                ["task", mine.as_str(), bound.as_str()],
            )
            .unwrap();
        let epoch = crate::idents::origin(&a.conn)
            .unwrap()
            .2
            .unwrap_or_default();
        let mut copy = a.export_with_idents(&epoch).unwrap();
        let top = copy.tasks.iter().map(|t| t.id).max().unwrap();
        let mut twin = copy.tasks.iter().find(|t| t.id == id).unwrap().clone();
        twin.id = top + 1;
        twin.uid = uuid::Uuid::new_v4().to_string();
        twin.title = "Gêmea".into();
        copy.tasks.push(twin);
        // One of the two copy rows carries the alias H, the other the
        // row's own identity L.
        let (h_row, l_row) = if alias_first {
            (id, top + 1)
        } else {
            (top + 1, id)
        };
        copy.idents.retain(|r| !(r.0 == "task" && r.1 == id));
        copy.idents
            .push(crate::idents::IdentRow("task".into(), h_row, bound.clone()));
        copy.idents
            .push(crate::idents::IdentRow("task".into(), l_row, mine.clone()));
        let tx = a.conn.unchecked_transaction().unwrap();
        let floor = crate::idents::id_floor(&tx).unwrap();
        let mapping = crate::mapper::plan(&tx, &copy, &floor).unwrap();
        let mapped = crate::mapper::apply(&copy, &mapping);
        drop(tx);
        let own_title = copy
            .tasks
            .iter()
            .find(|t| t.id == l_row)
            .unwrap()
            .title
            .clone();
        let kept = mapped.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(kept.title, own_title, "alias first: {alias_first}");
    }
}
