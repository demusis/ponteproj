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

// ------------------------------------------------ revisão da fila atômica --
//
// One test per finding of `revisao-fila-atomica.md`. Red on `a22d9e9`
// (said test by test), or a guard (green there, kept green).

/// A second connection to the library at `path`, as another writer (the
/// browser extension's process, the command line, a background job) has.
fn other_writer(path: &Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.busy_timeout(std::time::Duration::from_millis(300))
        .unwrap();
    conn.create_scalar_function(
        "ponte_client_schema",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        |_| Ok(22i64),
    )
    .unwrap();
    crate::idents::register_functions(&conn).unwrap();
    conn
}

/// Whether another writer of the library at `path` takes the write lock at
/// once (it waits 300 ms at most).
fn another_writer_gets_the_lock(path: &Path) -> Result<(), String> {
    let conn = other_writer(path);
    conn.execute_batch("BEGIN IMMEDIATE; COMMIT;")
        .map_err(|error| error.to_string())
}

type Seen<T> = std::rc::Rc<std::cell::RefCell<Option<T>>>;

/// Arms `DURING_EXTRACTION` to run `then` and keep what it answers.
fn during_extraction<T: 'static>(then: impl FnOnce() -> T + 'static) -> Seen<T> {
    let seen: Seen<T> = Default::default();
    let keep = seen.clone();
    hooks::DURING_EXTRACTION
        .with(|h| *h.borrow_mut() = Some(Box::new(move || *keep.borrow_mut() = Some(then()))));
    seen
}

fn extraction_hook_ran() -> bool {
    hooks::DURING_EXTRACTION.with(|h| h.borrow_mut().take().is_none())
}

/// A published template with one approved example, in `store`.
fn example(store: &mut Store) -> crate::work_templates::Example {
    use crate::work_templates::{Example, ExampleStatus, Status, WorkTemplate};
    let template = store
        .save_template(&WorkTemplate::new("Ofício", "resposta", "Texto"), None)
        .unwrap();
    store
        .set_template_status(&template.uid, Status::Published, None)
        .unwrap();
    store
        .save_example(
            &Example {
                template_uid: template.uid.clone(),
                title: "Caso".into(),
                reply: "Resposta".into(),
                status: ExampleStatus::Approved,
                ..Default::default()
            },
            None,
        )
        .unwrap()
}

fn example_file(store: &mut Store, example: i64, name: &str, text: &str) -> i64 {
    store
        .add_attachment(
            crate::attachments::Owner::Example(example),
            name,
            "",
            text.as_bytes(),
        )
        .unwrap()
}

/// Finding 1. Extracting the text of the file of an example in the shared
/// folder: while the text is extracted (a PDF may take 15 s) another
/// writer of the library takes the write lock at once.
///
/// Red on `a22d9e9`: the extraction runs inside the transaction of the
/// change, and the other writer gets "database is locked".
#[test]
fn a_slow_extraction_of_an_example_file_does_not_hold_the_write_lock() {
    let (dir, _, mut a, _b) = two();
    let made = example(&mut a);
    let id = example_file(
        &mut a,
        made.id,
        "exemplo.txt",
        "Texto do arquivo do exemplo",
    );
    let db = a_path(&dir);
    let seen = during_extraction(move || another_writer_gets_the_lock(&db));
    let text = a.extract_attachment_text(id).unwrap();
    assert!(extraction_hook_ran());
    assert_eq!(
        seen.borrow_mut().take(),
        Some(Ok(())),
        "outro escritor esperou a extração"
    );
    assert_eq!(text.text, "Texto do arquivo do exemplo");
    assert_eq!(
        a.attachment_text(id).unwrap().map(|t| t.text).as_deref(),
        Some("Texto do arquivo do exemplo")
    );
    assert!(matches!(
        a.list_offline_outbox().unwrap().pop().unwrap().mutation,
        crate::intranet::IntranetMutation::ExtractAttachmentText { attachment_id } if attachment_id == id
    ));
}

/// Finding 1, the file changed while its text was extracted (another
/// writer put other content under its number): no text is stored for
/// content it was not read from, and nothing is queued.
///
/// Red on `a22d9e9`: the other writer cannot change the file during the
/// extraction (locked), and the text is stored.
#[test]
fn a_file_changed_during_its_extraction_gets_no_text() {
    let (dir, _, mut a, _b) = two();
    let made = example(&mut a);
    let x = example_file(&mut a, made.id, "x.txt", "Conteúdo de X");
    let y = example_file(&mut a, made.id, "y.txt", "Conteúdo de Y");
    let queued = a.list_offline_outbox().unwrap().len();
    let db = a_path(&dir);
    let seen = during_extraction(move || {
        other_writer(&db)
            .execute(
                "UPDATE attachments SET metadata=(SELECT metadata FROM attachments WHERE id=?2), payload=(SELECT payload FROM attachments WHERE id=?2) WHERE id=?1",
                [x, y],
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    let outcome = a.extract_attachment_text(x);
    assert!(extraction_hook_ran());
    assert_eq!(
        seen.borrow_mut().take(),
        Some(Ok(())),
        "o outro escritor trocou o arquivo"
    );
    assert!(
        outcome.is_err(),
        "texto gravado para o arquivo errado: {outcome:?}"
    );
    assert!(a.attachment_text(x).unwrap().is_none());
    assert_eq!(a.list_offline_outbox().unwrap().len(), queued);
}

/// Finding 1, the PDFs of an import (`ImportBundle`): their text is read
/// before the write lock is taken.
///
/// Red on `a22d9e9`: the PDF is read inside the transaction of the change.
#[test]
fn a_slow_pdf_of_an_import_does_not_hold_the_write_lock() {
    use base64::Engine;
    let (dir, _, mut a, _b) = two();
    let mut record = capture("SEFAZ-PRO-2026/09201", "Registro com PDF.");
    let url = "https://www.sigadoc.mt.gov.br/arquivos/fila.pdf".to_owned();
    record.references.push(crate::model::DocumentReference {
        label: "PDF da fila".into(),
        url: url.clone(),
        kind: "attachment".into(),
    });
    let file = crate::files::FileInput {
        url,
        data_base64: base64::engine::general_purpose::STANDARD
            .encode(include_bytes!("../tests/fixtures/document.pdf")),
    };
    let db = a_path(&dir);
    let seen = during_extraction(move || another_writer_gets_the_lock(&db));
    let receipt = a.import_bundle(&record, &[file]).unwrap();
    assert!(extraction_hook_ran());
    assert_eq!(
        seen.borrow_mut().take(),
        Some(Ok(())),
        "outro escritor esperou a leitura do PDF"
    );
    assert_eq!(a.list_files(receipt.capture_id).unwrap().len(), 1);
    assert!(a
        .load_document(receipt.document_id)
        .unwrap()
        .capture
        .text
        .contains("MARCADOR_PDF_TESTE"));
}

/// Finding 2. A step that swallows its own error (the automatic
/// atendimento of an import) meets a failure the database answers by
/// undoing the whole transaction (disk full; here a `RAISE(ROLLBACK)`):
/// the import is refused, and neither the record nor a queue entry, nor
/// anything else, is left to be published.
///
/// Red on `a22d9e9`: the queue entry is committed alone after the
/// transaction was undone, and the next exchange publishes the record.
#[test]
fn a_transaction_undone_by_the_database_in_a_secondary_step_leaves_nothing() {
    let (dir, _, mut a, mut b) = two();
    let documents = a.list_documents("").unwrap().len();
    a.conn
        .execute_batch(
            "CREATE TEMP TRIGGER disco_cheio BEFORE INSERT ON main.saiop_attendances \
             BEGIN SELECT RAISE(ROLLBACK,'disco cheio simulado'); END;",
        )
        .unwrap();
    let refused = a.import_capture(&capture("SEFAZ-PRO-2026/09301", "Disco cheio."));
    assert!(refused.is_err(), "{refused:?}");
    assert!(a.conn.is_autocommit());
    a.conn
        .execute_batch("DROP TRIGGER temp.disco_cheio")
        .unwrap();
    let left = |s: &Store| crate::f31a2_tests::doc(s, "SEFAZ-PRO-2026/09301").is_some();
    assert!(!left(&a));
    assert_eq!(a.list_documents("").unwrap().len(), documents);
    assert!(a.list_offline_outbox().unwrap().is_empty());
    assert_eq!(
        crate::f3a2_tests::count(&a, "SELECT count(*) FROM saiop_auto_failures"),
        0
    );
    a = Store::open(&a_path(&dir)).unwrap();
    fsync(&mut a);
    fsync(&mut b);
    fsync(&mut a);
    assert!(!left(&a) && !left(&b), "o registro recusado foi publicado");
    // The library goes on.
    a.import_capture(&capture("SEFAZ-PRO-2026/09302", "Depois."))
        .unwrap();
    assert_eq!(a.list_offline_outbox().unwrap().len(), 1);
}

/// Finding 3. Keeping one's own version of a card in the shared folder: a
/// crash leaves the change and the end of the card together (both done,
/// or neither), and the card resolved (again) ends with that version
/// everywhere.
///
/// Red on `a22d9e9`: the change is applied and queued, and the card is
/// still there.
#[test]
fn a_crash_while_resolving_a_card_keeps_the_change_and_the_card_together() {
    use crate::intranet::ConflictResolution;
    let (dir, _, mut a, mut b) = two();
    let number = a.list_documents("").unwrap()[0].document_number.clone();
    let doc = |s: &Store| crate::f31a2_tests::doc(s, &number).unwrap();
    let note = |s: &Store| s.load_document(doc(s)).unwrap().note.trim().to_owned();
    a.save_note(doc(&a), "Nota de A").unwrap();
    b.save_note(doc(&b), "Nota de B").unwrap();
    fsync(&mut a);
    fsync(&mut b);
    let card = b.list_sync_conflicts().unwrap();
    assert_eq!(card.len(), 1, "{card:?}");
    assert_eq!(note(&b), "Nota de A");
    let b_path = dir.path().join("b.sqlite3");
    crash_after_local_commit(&mut b, &b_path, |b| {
        b.resolve_sync_conflict(card[0].id, ConflictResolution::KeepLocal)
            .unwrap();
    });
    let cards = b.list_sync_conflicts().unwrap();
    let queued = b.list_offline_outbox().unwrap().len();
    let done = note(&b) == "Nota de B";
    assert!(
        (done && cards.is_empty() && queued == 1) || (!done && cards.len() == 1 && queued == 0),
        "a alteração e o cartão se separaram: nota {:?}, cartões {}, fila {}",
        note(&b),
        cards.len(),
        queued
    );
    if !done {
        b.resolve_sync_conflict(cards[0].id, ConflictResolution::KeepLocal)
            .unwrap();
    }
    fsync(&mut b);
    fsync(&mut a);
    for store in [&a, &b] {
        assert_eq!(note(store), "Nota de B");
        assert!(store.list_sync_conflicts().unwrap().is_empty());
    }
}

/// Finding 4. An error (not a crash) after the change was applied here,
/// when its queue entry is written: neither is left, the log of inserted
/// rows is closed, and the library goes on. Guard on `a22d9e9`.
#[test]
fn an_error_after_the_local_apply_leaves_neither_the_row_nor_the_entry() {
    let (dir, _, mut a, _b) = two();
    a.conn
        .execute_batch(
            "CREATE TEMP TRIGGER fila_recusa BEFORE INSERT ON main.offline_outbox \
             BEGIN SELECT RAISE(ABORT,'falha simulada na fila'); END;",
        )
        .unwrap();
    let refused = a
        .save_project(&Project::new("Projeto recusado"))
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("falha simulada na fila"),
        "{refused:#}"
    );
    assert!(a.conn.is_autocommit());
    assert!(!has_project(&a, "Projeto recusado"));
    assert!(a.list_offline_outbox().unwrap().is_empty());
    let triggers: Vec<String> = a
        .conn
        .prepare("SELECT name FROM sqlite_temp_master WHERE type='trigger'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(triggers, vec!["fila_recusa".to_owned()]);
    assert_eq!(
        crate::f3a2_tests::count(&a, "SELECT count(*) FROM temp.ponte_inserted"),
        0
    );
    a.conn
        .execute_batch("DROP TRIGGER temp.fila_recusa")
        .unwrap();
    a.save_project(&Project::new("Projeto seguinte")).unwrap();
    assert_eq!(a.list_offline_outbox().unwrap().len(), 1);
    a = Store::open(&a_path(&dir)).unwrap();
    assert!(!has_project(&a, "Projeto recusado"));
    assert!(has_project(&a, "Projeto seguinte"));
}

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

fn tasks_of(store: &Store, number: &str) -> Vec<Task> {
    let doc = crate::f31a2_tests::doc(store, number).unwrap_or_else(|| panic!("sem {number}"));
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .filter(|t| t.document_id == Some(doc))
        .collect()
}

fn concluded(store: &Store, number: &str) -> bool {
    let tasks = tasks_of(store, number);
    assert!(!tasks.is_empty());
    tasks.iter().all(|t| t.status == "concluida")
}

const MAIN: &str = "ORG-DIC-2026/30001";
const JOINED: &str = "ORG-DES-2026/30002";

/// Finding 4, a change with a secondary step: concluding the task of a
/// main document concludes, in cascade, the task of the document joined to
/// it. A crash before the commit undoes the cascade with the conclusion;
/// done again, both reach the other computer. Guard on `a22d9e9`.
#[test]
fn a_crash_before_the_commit_of_a_conclusion_undoes_its_cascade() {
    let (dir, _, mut a, mut b) = two();
    a.import_capture(&sigadoc(MAIN, "Processo principal."))
        .unwrap();
    a.import_capture(&sigadoc(
        JOINED,
        &format!("| Juntada | Juntado ao documento: {MAIN}-A |"),
    ))
    .unwrap();
    let main = tasks_of(&a, MAIN)[0].id;
    assert_eq!(tasks_of(&a, JOINED).len(), 1);
    let queued = serde_json::to_value(a.list_offline_outbox().unwrap()).unwrap();
    crash_before_queue_commit(&mut a, &a_path(&dir), |a| {
        a.complete_task(main).unwrap();
    });
    assert!(!concluded(&a, MAIN) && !concluded(&a, JOINED));
    assert_eq!(
        serde_json::to_value(a.list_offline_outbox().unwrap()).unwrap(),
        queued
    );
    a.complete_task(main).unwrap();
    assert!(concluded(&a, MAIN) && concluded(&a, JOINED), "a cascata");
    fsync(&mut a);
    fsync(&mut b);
    assert!(concluded(&b, MAIN) && concluded(&b, JOINED));
}

/// Finding 4, an import whose secondary step records its automatic
/// atendimento: a crash before the commit leaves neither the record, nor
/// its task, nor its atendimento; imported again, the atendimento is made.
/// Guard on `a22d9e9`.
#[test]
fn a_crash_before_the_commit_of_an_import_undoes_its_automatic_attendance() {
    let (dir, _, mut a, _b) = two();
    let number = "SEFAZ-PRO-2026/09401";
    let attendances = a.list_saiop_attendances().unwrap().len();
    let tasks = a.list_tasks().unwrap().len();
    crash_before_queue_commit(&mut a, &a_path(&dir), |a| {
        a.import_capture(&capture(number, "Com atendimento."))
            .unwrap();
    });
    assert!(crate::f31a2_tests::doc(&a, number).is_none());
    assert_eq!(a.list_saiop_attendances().unwrap().len(), attendances);
    assert_eq!(a.list_tasks().unwrap().len(), tasks);
    assert!(a.list_offline_outbox().unwrap().is_empty());
    a.import_capture(&capture(number, "Com atendimento."))
        .unwrap();
    let doc = crate::f31a2_tests::doc(&a, number).unwrap();
    assert_eq!(a.list_saiop_attendances().unwrap().len(), attendances + 1);
    assert!(a
        .list_saiop_attendances()
        .unwrap()
        .iter()
        .any(|x| x.document_id == Some(doc)));
}
