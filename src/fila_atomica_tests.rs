//! The queue of changes made here (shared folder, and a client of a main
//! computer out of reach): a change is applied to this library and queued
//! to be sent. A crash between the two left the change here and never in
//! the queue: nothing published it, and the next copy taken from the
//! others made it vanish from this computer too, without a card
//! (`revisao-plano-projetos.md`, "Fila da pasta compartilhada").
//!
//! The crash is the hook `AFTER_LOCAL_COMMIT` stopping the save right
//! after the local commit (a panic that unwinds out of the save, as the
//! process would vanish), then the library is opened again from its file.
//! Written before the fix: on `3ab0608` every test of the first part is
//! red, the change never reaches the other computer and is gone from this
//! one. With the fix the change and its queue entry commit together; the
//! second part stops the save with `BEFORE_QUEUE_COMMIT`, inside that
//! transaction (a hook the fix added), and neither is left.
#![allow(clippy::all)]

use crate::f3a2_tests::{capture, fsync, two, Team};
use crate::idents::hooks;
use crate::projects::Project;
use crate::storage::Store;
use crate::tasks::Task;
use std::panic::AssertUnwindSafe;
use std::path::Path;

const DEATH: &str = "morte simulada do processo (teste)";

type Hook = std::thread::LocalKey<std::cell::RefCell<Option<Box<dyn FnOnce()>>>>;

/// Runs `save` on `store` with the process "dying" where `hook` runs, then
/// opens the library again from `path`, as the next start of Ponte would.
fn crash_at(hook: &'static Hook, store: &mut Store, path: &Path, save: impl FnOnce(&mut Store)) {
    hook.with(|h| *h.borrow_mut() = Some(Box::new(|| panic!("{DEATH}"))));
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| save(store)));
    let unused = hook.with(|h| h.borrow_mut().take());
    assert!(
        unused.is_none(),
        "a gravação não passou pelo ponto da queda"
    );
    let message = outcome.expect_err("a gravação devia ter caído");
    assert_eq!(
        message.downcast_ref::<String>().map(String::as_str),
        Some(DEATH)
    );
    *store = Store::open(path).unwrap();
}

/// The process "dies" right after the local commit of the change.
fn crash_after_local_commit(store: &mut Store, path: &Path, save: impl FnOnce(&mut Store)) {
    crash_at(&hooks::AFTER_LOCAL_COMMIT, store, path, save);
}

/// What a person sees saved on A after the crash: it reaches B, and it
/// is still on A after B publishes something of its own.
fn survives(a: &mut Store, b: &mut Store, what: &str, present: impl Fn(&Store) -> bool) {
    assert!(
        present(a),
        "{what}: A não mostra a alteração depois de reabrir"
    );
    fsync(a);
    fsync(b);
    assert!(
        present(b),
        "{what}: B nunca recebeu o que A mostra como gravado"
    );
    b.save_project(&Project::new("Outro projeto de B")).unwrap();
    fsync(b);
    fsync(a);
    assert!(present(a), "{what}: sumiu de A depois que B publicou");
    assert!(present(b), "{what}: sumiu de B");
    assert!(a.list_offline_outbox().unwrap().is_empty());
}

fn has_project(store: &Store, name: &str) -> bool {
    store
        .list_projects()
        .unwrap()
        .iter()
        .any(|p| p.name == name)
}

fn has_task(store: &Store, title: &str) -> bool {
    store.list_tasks().unwrap().iter().any(|t| t.title == title)
}

fn loose(title: &str) -> Task {
    let mut task = Task::standalone();
    task.title = title.into();
    task
}

fn a_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("a.sqlite3")
}

#[test]
fn a_project_saved_before_a_crash_reaches_the_folder_and_stays() {
    let (dir, _, mut a, mut b) = two();
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        a.save_project(&Project::new("Projeto da queda")).unwrap();
    });
    survives(&mut a, &mut b, "projeto", |s| {
        has_project(s, "Projeto da queda")
    });
}

#[test]
fn a_task_saved_before_a_crash_reaches_the_folder_and_stays() {
    let (dir, _, mut a, mut b) = two();
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        a.save_task(&loose("Tarefa da queda")).unwrap();
    });
    survives(&mut a, &mut b, "tarefa", |s| has_task(s, "Tarefa da queda"));
}

/// The reviewer's probe as it was run: a project and a task in it, each
/// saved with a crash after its local commit.
#[test]
fn a_project_and_its_task_saved_before_crashes_reach_the_folder_and_stay() {
    let (dir, _, mut a, mut b) = two();
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        a.save_project(&Project::new("Projeto da sonda")).unwrap();
    });
    let uid = a
        .list_projects()
        .unwrap()
        .into_iter()
        .find(|p| p.name == "Projeto da sonda")
        .expect("o projeto está em A")
        .uid;
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        let mut task = loose("Tarefa da sonda");
        task.project_uid = uid.clone();
        a.save_task(&task).unwrap();
    });
    survives(&mut a, &mut b, "projeto e tarefa", |s| {
        has_project(s, "Projeto da sonda")
            && s.list_tasks().unwrap().iter().any(|t| {
                t.title == "Tarefa da sonda"
                    && s.list_projects()
                        .unwrap()
                        .iter()
                        .any(|p| p.uid == t.project_uid && p.name == "Projeto da sonda")
            })
    });
}

#[test]
fn a_record_imported_before_a_crash_reaches_the_folder_and_stays() {
    let (dir, _, mut a, mut b) = two();
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        a.import_capture(&capture("SEFAZ-PRO-2026/09101", "Registro da queda."))
            .unwrap();
    });
    survives(&mut a, &mut b, "registro", |s| {
        crate::f31a2_tests::doc(s, "SEFAZ-PRO-2026/09101").is_some()
    });
}

#[test]
fn a_note_saved_before_a_crash_reaches_the_folder_and_stays() {
    let (dir, _, mut a, mut b) = two();
    let doc = a.list_documents("").unwrap()[0].id;
    crash_after_local_commit(&mut a, &a_path(&dir), |a| {
        a.save_note(doc, "Nota da queda").unwrap();
    });
    let number = a.load_document(doc).unwrap().summary.document_number;
    survives(&mut a, &mut b, "nota", |s| {
        crate::f31a2_tests::doc(s, &number)
            .is_some_and(|d| s.load_document(d).unwrap().note.trim() == "Nota da queda")
    });
}

/// A client whose main computer is out of reach queues the change the same
/// way: after the crash it is still queued and the main computer gets it
/// at the next synchronization.
#[test]
fn a_change_queued_offline_by_a_client_before_a_crash_reaches_the_main_computer() {
    let mut t = Team::new();
    t.offline();
    let db = t._dir.path().join("client.sqlite3");
    crash_after_local_commit(&mut t.client, &db, |client| {
        client.save_task(&loose("Tarefa do cliente")).unwrap();
    });
    assert!(has_task(&t.client, "Tarefa do cliente"));
    assert_eq!(
        t.client.list_offline_outbox().unwrap().len(),
        1,
        "a alteração que o cliente mostra não está na fila"
    );
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert!(
        has_task(&t.host, "Tarefa do cliente"),
        "o computador principal nunca recebeu a tarefa"
    );
    assert!(has_task(&t.client, "Tarefa do cliente"));
    assert!(t.client.list_offline_outbox().unwrap().is_empty());
}

// ------------------------------------------- a crash before the commit --

/// The process "dies" after the change was applied here and its queue entry
/// written, before both commit. The store that saw it is left outside any
/// transaction (a failure there rolls back too).
fn crash_before_queue_commit(store: &mut Store, path: &Path, save: impl FnOnce(&mut Store)) {
    crash_at(
        &hooks::BEFORE_QUEUE_COMMIT,
        store,
        path,
        |store: &mut Store| {
            let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| save(store)));
            assert!(
                store.conn.is_autocommit(),
                "a transação ficou aberta depois da falha"
            );
            if let Err(panic) = outcome {
                std::panic::resume_unwind(panic);
            }
        },
    );
}

#[test]
fn a_crash_before_the_commit_leaves_neither_the_project_nor_its_entry() {
    let (dir, _, mut a, mut b) = two();
    crash_before_queue_commit(&mut a, &a_path(&dir), |a| {
        a.save_project(&Project::new("Projeto nunca gravado"))
            .unwrap();
    });
    assert!(!has_project(&a, "Projeto nunca gravado"));
    assert!(a.list_offline_outbox().unwrap().is_empty());
    // The library goes on: the next change is saved, queued and published.
    a.save_project(&Project::new("Projeto seguinte")).unwrap();
    assert_eq!(a.list_offline_outbox().unwrap().len(), 1);
    fsync(&mut a);
    fsync(&mut b);
    assert!(has_project(&b, "Projeto seguinte"));
    assert!(!has_project(&b, "Projeto nunca gravado"));
    assert!(!has_project(&a, "Projeto nunca gravado"));
    assert!(a.list_sync_conflicts().unwrap().is_empty());
    assert!(b.list_sync_conflicts().unwrap().is_empty());
}

/// An edit merged into the entry of an earlier change of the same item: a
/// crash before the commit leaves the item and that entry as they were.
#[test]
fn a_crash_before_the_commit_of_a_merged_edit_keeps_the_earlier_entry() {
    let (dir, _, mut a, mut b) = two();
    let saved = a.save_project(&Project::new("Projeto antes")).unwrap();
    let before = a.list_offline_outbox().unwrap();
    assert_eq!(before.len(), 1);
    crash_before_queue_commit(&mut a, &a_path(&dir), |a| {
        let mut edited = saved.clone();
        edited.name = "Projeto depois".into();
        a.save_project(&edited).unwrap();
    });
    assert!(has_project(&a, "Projeto antes"));
    assert!(!has_project(&a, "Projeto depois"));
    let after = a.list_offline_outbox().unwrap();
    assert_eq!(
        serde_json::to_value(&after).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    fsync(&mut a);
    fsync(&mut b);
    assert!(has_project(&b, "Projeto antes"));
    assert!(!has_project(&b, "Projeto depois"));
}

#[test]
fn a_crash_before_the_commit_of_a_record_leaves_nothing() {
    let (dir, _, mut a, _b) = two();
    let documents = a.list_documents("").unwrap().len();
    crash_before_queue_commit(&mut a, &a_path(&dir), |a| {
        a.import_capture(&capture("SEFAZ-PRO-2026/09102", "Nunca gravado."))
            .unwrap();
    });
    assert!(crate::f31a2_tests::doc(&a, "SEFAZ-PRO-2026/09102").is_none());
    assert_eq!(a.list_documents("").unwrap().len(), documents);
    assert!(a.list_offline_outbox().unwrap().is_empty());
}

#[test]
fn a_crash_before_the_commit_on_an_offline_client_leaves_nothing() {
    let mut t = Team::new();
    t.offline();
    let db = t._dir.path().join("client.sqlite3");
    crash_before_queue_commit(&mut t.client, &db, |client| {
        client.save_task(&loose("Tarefa nunca gravada")).unwrap();
    });
    assert!(!has_task(&t.client, "Tarefa nunca gravada"));
    assert!(t.client.list_offline_outbox().unwrap().is_empty());
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert!(!has_task(&t.host, "Tarefa nunca gravada"));
    assert!(!has_task(&t.client, "Tarefa nunca gravada"));
    assert!(t.client.list_sync_conflicts().unwrap().is_empty());
}
