//! F3.2 of Frente F: acceptance tests of the tasks addressed by identity
//! (`desenho-f3-v2.md` §3 F3.2, §2.1 and §2.9; `desenho-f3.md` §3.2;
//! `desenho-f3-v3-adendo.md` §12; `plano-frente-f.md` §9): a mapped
//! adoption keeps this library's task numbers, a number held across it
//! still names its task, a dependency or a parent follows the identity of
//! the task it names (after its creation left the journal, after a crash
//! of the main computer between the creation and the dependent), the
//! cascade of a conclusion concludes the children of the right document,
//! and a write by uid refuses when two rows share that uid. Written before
//! the code: each test says why it fails on `83beb21` (v0.52.0).
#![allow(clippy::all)]

use crate::f31a2_tests::{cards, sync};
use crate::f3a2_tests::{count, two, Team};
use crate::idents::hooks;
use crate::storage::Store;
use crate::tasks::Task;

// ---------------------------------------------------------------- helpers --

fn mapped(store: &Store) -> bool {
    crate::idents::is_mapped(&store.conn).unwrap()
}

/// A task without document, titled `title`.
fn loose(title: &str) -> Task {
    let mut task = Task::standalone();
    task.title = title.into();
    task
}

/// The task titled `title` in `store` (exactly one).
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

/// The tasks of the document numbered `number` in `store`.
fn tasks_of(store: &Store, number: &str) -> Vec<Task> {
    let doc = crate::f31a2_tests::doc(store, number).unwrap_or_else(|| panic!("sem {number}"));
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .filter(|t| t.document_id == Some(doc))
        .collect()
}

/// A capture of the SIGADOC numbered `number` (the juntada is read from
/// the text, as in the cascade test of `tasks.rs`).
fn sigadoc(number: &str, text: &str) -> crate::model::Capture {
    let mut c = crate::model::sample_capture();
    c.document_number = number.into();
    c.source_url = format!(
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc/exibir?sigla={}-A",
        number.replace('/', "%2F")
    );
    c.title = format!("Documento {number}");
    c.text = text.into();
    c
}

/// The journal of the shared file at `path` (format 9).
fn journal(path: &std::path::Path) -> Vec<crate::sharedfolder::JournalEntry> {
    match crate::sharedfolder::read_any(&crate::sharedfolder::nine_path(path), "senha-de-teste-123")
        .unwrap()
    {
        Some(crate::sharedfolder::Found::Copy(copy)) => copy.payload.journal,
        _ => panic!("no copy of format 9"),
    }
}

// ------------------------------------------------------------ v2 F3.2 --

/// v2 F3.2 `f3_2_dependency_after_compaction`. A makes X and B makes P,
/// offline, at the same number; B's screen holds P's number (the form of a
/// new subtask of P) across the exchanges that cross them. P's creation
/// then leaves the journal (compaction). The subtask B saves through the
/// number it held depends on P and hangs from P, on both devices; X has no
/// child; B kept P at its number; no card.
///
/// Red on `83beb21`: tasks are adopted verbatim, so B's adoption gives P
/// the copy's number and the number B held names X: the subtask depends
/// on X.
#[test]
fn f3_2_dependency_after_compaction() {
    let (_dir, path, mut a, mut b) = two();
    assert!(mapped(&a) && mapped(&b), "both libraries are mapped");
    let x = a.save_task(&loose("X, de A")).unwrap();
    let held = b.save_task(&loose("P, de B")).unwrap();
    assert_eq!(x, held, "the same number on both");
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    // P's creation leaves the journal: only the newest entry is kept.
    crate::sharedfolder::set_journal_cap_for_test(1);
    let first = a.list_documents("").unwrap()[0].id;
    for round in 0..2 {
        a.save_note(first, &format!("Nota {round}")).unwrap();
        sync(&mut a);
        sync(&mut b);
    }
    let p_uid = titled(&a, "P, de B").uid;
    assert!(
        journal(&path).iter().all(|e| !matches!(
            &e.mutation,
            crate::intranet::IntranetMutation::SaveTask { task, .. } if task.uid == p_uid
        )),
        "P's creation left the journal"
    );
    let mut child = loose("Subtarefa de P");
    child.parent_task_id = Some(held);
    child.dependencies = vec![held];
    b.save_task(&child).unwrap();
    sync(&mut b);
    sync(&mut a);
    sync(&mut b);
    for store in [&a, &b] {
        let p = titled(store, "P, de B");
        let child = titled(store, "Subtarefa de P");
        assert_eq!(child.parent_task_id, Some(p.id), "hangs from P");
        assert_eq!(child.dependencies, vec![p.id], "depends on P");
        let x = titled(store, "X, de A");
        assert!(store
            .list_tasks()
            .unwrap()
            .iter()
            .all(|t| t.parent_task_id != Some(x.id) && !t.dependencies.contains(&x.id)));
        assert!(cards(store).is_empty(), "{:?}", cards(store));
    }
    assert_eq!(titled(&b, "P, de B").id, held, "B keeps P at its number");
}

/// v2 F3.2 `f3_2_crash_between_creation_and_dependent`. While the client
/// is offline, the main computer makes X and the client makes P at the
/// same number, then a subtask of P. The main computer falls right after
/// P's effect (before its rekey) and opens again; the next exchange
/// resolves the subtask through P's identity there. On the client P keeps
/// its number, which still names P, and the subtask hangs from it; X is
/// elsewhere; no card.
///
/// Red on `83beb21`: the client adopts the main computer's tasks
/// verbatim, so P takes the host's number of it and the client's number of
/// P names X (the save through it lands on X).
#[test]
fn f3_2_crash_between_creation_and_dependent() {
    let mut t = Team::new();
    t.client.sync_from_host(false).unwrap();
    t.client.sync_from_host(false).unwrap();
    assert!(mapped(&t.client), "the client is mapped");
    t.offline();
    let x = t.host.save_task(&loose("X, do principal")).unwrap();
    let held = t.client.save_task(&loose("P, do cliente")).unwrap();
    assert_eq!(x, held, "the same number on both");
    let mut child = loose("Subtarefa de P");
    child.parent_task_id = Some(held);
    child.dependencies = vec![held];
    t.client.save_task(&child).unwrap();
    t.online();
    hooks::CRASH_BEFORE_REKEY.arm(&t.db);
    let first = t.client.sync_from_host(false);
    assert!(
        !hooks::CRASH_BEFORE_REKEY.disarm(&t.db),
        "the main computer fell at the rekey"
    );
    assert!(first.is_err(), "the main computer fell before the rekey");
    t.online();
    t.client.sync_from_host(false).unwrap();
    t.client.sync_from_host(false).unwrap();
    let on_host = titled(&t.host, "P, do cliente");
    let child_there = titled(&t.host, "Subtarefa de P");
    assert_eq!(child_there.parent_task_id, Some(on_host.id));
    assert_eq!(child_there.dependencies, vec![on_host.id]);
    assert_eq!(count(&t.host, "SELECT count(*) FROM carry_log"), 0);
    assert_eq!(t.cards(), 0, "{:?}", t.client.list_sync_conflicts());
    // The number the client held still names P.
    let mut edited = t
        .client
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == held)
        .unwrap();
    edited.notes = "Editada pelo número guardado".into();
    t.client.save_task(&edited).unwrap();
    assert_eq!(
        titled(&t.host, "P, do cliente").notes,
        "Editada pelo número guardado"
    );
    assert_eq!(titled(&t.host, "X, do principal").notes, "");
    assert_eq!(
        titled(&t.client, "P, do cliente").id,
        held,
        "the client keeps P at its number"
    );
    assert_ne!(titled(&t.client, "X, do principal").id, held);
    let child_here = titled(&t.client, "Subtarefa de P");
    assert_eq!(child_here.parent_task_id, Some(held));
    assert_eq!(child_here.dependencies, vec![held]);
}

const MAIN_A: &str = "ORG-DIC-2026/10001";
const JOINED_A: &str = "ORG-DES-2026/10002";
const MAIN_B: &str = "ORG-DIC-2026/20001";
const JOINED_B: &str = "ORG-DES-2026/20002";

/// A main document and one joined to it, imported into `store`: the
/// number of the main document's triage task.
fn main_with_joined(store: &mut Store, main: &str, joined: &str) -> i64 {
    store
        .import_capture(&sigadoc(main, "Processo principal."))
        .unwrap();
    store
        .import_capture(&sigadoc(
            joined,
            &format!("| Juntada | Juntado ao documento: {main}-A |"),
        ))
        .unwrap();
    let main_tasks = tasks_of(store, main);
    assert_eq!(main_tasks.len(), 1);
    assert_eq!(tasks_of(store, joined).len(), 1);
    main_tasks[0].id
}

fn concluded(store: &Store, number: &str) -> bool {
    let tasks = tasks_of(store, number);
    assert!(!tasks.is_empty());
    tasks.iter().all(|t| t.status == "concluida")
}

/// v2 F3.2 `f3_2_cascade_conclude_with_held_ids`. A and B each import a
/// main document with a joined one (each with its triage task), offline,
/// at the same numbers; each screen holds the number of its main task
/// from before the exchanges that cross them. Concluding through the held
/// number concludes that main task and, in cascade, the joined document of
/// the same device only; after both and the exchanges, every task is
/// concluded on both devices, each cascade noted with its own main
/// document; no card.
///
/// Red on `83beb21`: B's adoption gives the copy's task numbers verbatim,
/// so B's held number names A's main task: B concludes A's document and
/// its joined one, and its own stay open.
#[test]
fn f3_2_cascade_conclude_with_held_ids() {
    let (_dir, _path, mut a, mut b) = two();
    let held_a = main_with_joined(&mut a, MAIN_A, JOINED_A);
    let held_b = main_with_joined(&mut b, MAIN_B, JOINED_B);
    assert_eq!(held_a, held_b, "the same number on both");
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    b.complete_task(held_b).unwrap();
    assert!(concluded(&b, MAIN_B) && concluded(&b, JOINED_B), "B's own");
    assert!(
        !concluded(&b, MAIN_A) && !concluded(&b, JOINED_A),
        "A's documents stay open on B"
    );
    sync(&mut b);
    sync(&mut a);
    assert!(!concluded(&a, MAIN_A) && !concluded(&a, JOINED_A));
    a.complete_task(held_a).unwrap();
    assert!(concluded(&a, MAIN_A) && concluded(&a, JOINED_A), "A's own");
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    for store in [&a, &b] {
        for number in [MAIN_A, JOINED_A, MAIN_B, JOINED_B] {
            assert!(concluded(store, number), "{number}");
        }
        assert!(tasks_of(store, JOINED_A)[0].notes.contains(MAIN_A));
        assert!(tasks_of(store, JOINED_B)[0].notes.contains(MAIN_B));
        assert!(!tasks_of(store, JOINED_A)[0].notes.contains(MAIN_B));
        assert!(cards(store).is_empty(), "{:?}", cards(store));
    }
}

/// Two rows of `store` with the uid of task `id` (a library damaged, or
/// joined by hand): the number of the second.
fn twin_of(store: &Store, id: i64) -> i64 {
    store
        .conn
        .execute(
            "INSERT INTO tasks(document_id,payload,uid) SELECT document_id,payload,uid FROM tasks WHERE id=?1",
            [id],
        )
        .unwrap();
    store.conn.last_insert_rowid()
}

fn payload(store: &Store, id: i64) -> Vec<u8> {
    store
        .conn
        .query_row("SELECT payload FROM tasks WHERE id=?1", [id], |r| r.get(0))
        .unwrap()
}

/// v2 §2.9 / F3.2 `f3_2_duplicate_uid_write_is_refused`. Two rows share a
/// task's uid. A write that finds the task by that uid (the repeated
/// creation of a form or of a queued change, a repetition, the main
/// computer's retry of a change) refuses, saying the task is duplicated,
/// and neither row changes.
///
/// Red on `83beb21`: `WHERE uid=? ORDER BY id LIMIT 1` takes whichever
/// row is first here and answers it as the task.
#[test]
fn f3_2_duplicate_uid_write_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("dup.sqlite3")).unwrap();
    let mut task = loose("Tarefa com identidade repetida");
    task.uid = uuid::Uuid::new_v4().to_string();
    let id = store.save_task(&task).unwrap();
    let twin = twin_of(&store, id);
    let before = (payload(&store, id), payload(&store, twin));
    let duplicated = |error: anyhow::Error| {
        let text = format!("{error:#}");
        assert!(text.contains("tarefa duplicada"), "{text}");
    };
    // The repeated creation of the form.
    duplicated(store.save_task(&task).unwrap_err());
    // A repetition naming that uid.
    duplicated(
        store
            .save_repeated_tasks(std::slice::from_ref(&task))
            .unwrap_err(),
    );
    // The replay of a queued creation (the main computer, the folder).
    duplicated(
        store
            .execute_mutation(
                "Teste",
                crate::intranet::IntranetMutation::SaveTask {
                    task: task.clone(),
                    expected_version: None,
                    no_project: false,
                },
            )
            .unwrap_err(),
    );
    assert_eq!((payload(&store, id), payload(&store, twin)), before);
}

/// v2 §2.9 for the plan import (`plan_import.rs` `task_row`): a plan
/// resumed when one of its tasks has two rows with its uid refuses,
/// saying the task is duplicated, and changes nothing.
///
/// Red on `83beb21`: the resume takes the first row and reports the task
/// as already made.
#[test]
fn f3_2_plan_resume_on_a_duplicated_task_is_refused() {
    const FIXTURE: &str = include_str!("../tests/fixtures/import-plan-exemplo.json");
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("plano.sqlite3")).unwrap();
    let plan: crate::plan_import::Plan = serde_json::from_str(FIXTURE).unwrap();
    store.import_plan(&plan, false).unwrap();
    let checked = crate::plan_import::check_plan(&plan).unwrap();
    let uid = &checked.tasks[0].uid;
    let id: i64 = store
        .conn
        .query_row("SELECT id FROM tasks WHERE uid=?1", [uid], |r| r.get(0))
        .unwrap();
    let twin = twin_of(&store, id);
    let tasks = count(&store, "SELECT count(*) FROM tasks");
    let error = store.import_plan(&plan, false).unwrap_err();
    assert!(
        format!("{error:#}").contains("tarefa duplicada"),
        "{error:#}"
    );
    assert_eq!(count(&store, "SELECT count(*) FROM tasks"), tasks);
    assert!(twin > id);
}

// ------------------------------------------------ the family is mapped --

/// The tasks are mapped on this build, and the records stay so.
///
/// Red on `83beb21`: `ADDRESSED` lists the records only.
#[test]
fn f3_2_tasks_are_addressed() {
    for kind in [
        "document", "capture", "note", "draft", "analysis", "link", "task",
    ] {
        assert!(
            crate::mapper::ADDRESSED.contains(&kind),
            "{kind} is not mapped on this build"
        );
    }
}

/// A task saved through a held number after the adoption that crosses
/// (the T1 of `desenho-f3.md` §3.0 with K = task): on both devices X has
/// A's edit and Y has B's; X and Y keep their numbers where they were
/// made, and the other is at the same other number on both.
///
/// Red on `83beb21`: B's adoption is verbatim, so B's held number names X
/// and B's edit lands on X.
#[test]
fn f3_2_held_task_survives_crossing() {
    let (_dir, _path, mut a, mut b) = two();
    let x = a.save_task(&loose("X")).unwrap();
    let y = b.save_task(&loose("Y")).unwrap();
    assert_eq!(x, y);
    sync(&mut a);
    sync(&mut b);
    sync(&mut a);
    let mut on_b = b
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == y)
        .unwrap();
    on_b.notes = "De B em Y".into();
    b.save_task(&on_b).unwrap();
    let mut on_a = a
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == x)
        .unwrap();
    on_a.notes = "De A em X".into();
    a.save_task(&on_a).unwrap();
    // A move and a deletion through held numbers, too.
    let target = a.list_documents("").unwrap()[0].id;
    b.relink_task(y, Some(target), None).unwrap();
    sync(&mut b);
    sync(&mut a);
    sync(&mut b);
    for store in [&a, &b] {
        assert_eq!(titled(store, "Y").notes, "De B em Y");
        assert_eq!(titled(store, "X").notes, "De A em X");
        assert!(titled(store, "Y").document_id.is_some());
        assert!(titled(store, "X").document_id.is_none());
        assert!(cards(store).is_empty(), "{:?}", cards(store));
    }
    assert_eq!(titled(&a, "X").id, x);
    assert_eq!(titled(&b, "Y").id, y, "B keeps Y at its number");
    assert_eq!(titled(&a, "Y").id, titled(&b, "X").id);
    b.trash_item(crate::trash::Target {
        kind: crate::trash::Kind::Task,
        id: y,
    })
    .unwrap();
    sync(&mut b);
    sync(&mut a);
    for store in [&a, &b] {
        assert!(store.list_tasks().unwrap().iter().all(|t| t.title != "Y"));
        assert_eq!(titled(store, "X").notes, "De A em X");
    }
}

/// `plano-frente-f.md` §9: the coverage of a task without uid (a copy
/// written before task uids) by its number and title holds only in the
/// same numbering. In a mapped library a task's number is its own: a task
/// of the result at the same number and with the same title, but another
/// identity, is another task, and the task here is not found by it (a
/// false match would lose it without a copy of the library kept aside).
/// The same task at another number of the result (its identity there) is
/// found: no false alarm.
///
/// Red on `83beb21`: the library's number-and-title key of a task is
/// matched against the result's numbers, and nothing finds a task by its
/// identity.
#[test]
fn f3_2_coverage_finds_a_task_here_by_identity_not_by_a_copy_s_number() {
    let (_dir, _path, mut a, _b) = two();
    assert!(mapped(&a));
    let id = a.save_task(&loose("Sem identidade")).unwrap();
    a.conn
        .execute("UPDATE tasks SET uid=NULL WHERE id=?1", [id])
        .unwrap();
    let lost = |result: &crate::intranet::CabinetSnapshot| {
        let index = crate::coverage::ResultIndex::of(result);
        crate::coverage::dropped(
            &crate::coverage::LibraryHolder::new(&a.conn).unwrap(),
            &crate::coverage::Check {
                result: &index,
                explained: &[],
                same_numbering: true,
                replayed: None,
            },
        )
        .unwrap()
    };
    let epoch = crate::idents::origin(&a.conn)
        .unwrap()
        .2
        .unwrap_or_default();
    let mine = crate::f3a2_tests::ident(&a, "task", id);
    // The result has, at this number and with this title, a task without
    // uid of another identity.
    let mut result = a.export_with_idents(&epoch).unwrap();
    for row in result.tasks.iter_mut().filter(|t| t.id == id) {
        row.uid.clear();
    }
    for row in result
        .idents
        .iter_mut()
        .filter(|r| r.0 == "task" && r.1 == id)
    {
        row.2 = crate::f3b2_tests::fresh_ident();
    }
    assert_eq!(lost(&result), vec!["tarefa “Sem identidade”".to_owned()]);
    // The result has this task, by its identity, at another number.
    let mut result = a.export_with_idents(&epoch).unwrap();
    let other = result.tasks.iter().map(|t| t.id).max().unwrap() + 10;
    for row in result.tasks.iter_mut().filter(|t| t.id == id) {
        row.uid.clear();
        row.id = other;
    }
    for row in result
        .idents
        .iter_mut()
        .filter(|r| r.0 == "task" && r.1 == id)
    {
        assert_eq!(row.2, mine);
        row.1 = other;
    }
    assert!(lost(&result).is_empty(), "{:?}", lost(&result));
}

// ------------------------------------------- the phone's content check --

/// What the phone's screens send back with a save (`read`): a task's mark
/// leaves out only the moment of a conclusion (the store's stamp, as the
/// computer's form compares), a project's only the stamps of every save;
/// any other field changes it.
#[test]
fn f3_2_read_marks_leave_out_only_the_store_s_stamps() {
    let mut task = loose("Marca");
    task.status = "concluida".into();
    task.completed_at = Some("2026-01-02T03:04:05+00:00".into());
    let mark = task.read_mark();
    assert_eq!(mark.len(), 32);
    let mut stamped = task.clone();
    stamped.completed_at = Some("2026-02-03T04:05:06+00:00".into());
    assert_eq!(stamped.read_mark(), mark);
    for edit in [
        |t: &mut Task| t.notes = "outra".into(),
        |t: &mut Task| t.status = "pendente".into(),
        |t: &mut Task| t.dependencies = vec![7],
        |t: &mut Task| t.document_id = Some(3),
    ] {
        let mut other = task.clone();
        edit(&mut other);
        assert_ne!(other.read_mark(), mark);
    }
    let project = crate::projects::Project {
        name: "Sede".into(),
        created_at: "2026-01-01".into(),
        updated_at: "2026-01-02".into(),
        ..Default::default()
    };
    let replayed = crate::projects::Project {
        updated_at: "2026-03-04".into(),
        ..project.clone()
    };
    assert_eq!(replayed.read_mark(), project.read_mark());
    let edited = crate::projects::Project {
        objective: "Levar tudo".into(),
        ..project.clone()
    };
    assert_ne!(edited.read_mark(), project.read_mark());
}
