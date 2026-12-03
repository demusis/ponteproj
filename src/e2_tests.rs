//! E2 of the 0.54: the lock on the use of the libraries (RF12) and the check
//! of the copies by the type of the content (RF13). Tests only.
//!
//! Critique findings S7 (the lock lasts until the pointer is written) and S8
//! (a binary attachment is a good copy; the bytes must be the ones the
//! metadata names).

use crate::native::{read_frame, serve_guarded, write_frame};
use crate::paths;
use crate::recovery::{self, Place};
use crate::storage::Store;
use chrono::NaiveDateTime;
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn capture(number: &str) -> crate::model::Capture {
    let mut c = crate::model::sample_capture();
    c.document_number = number.into();
    c.source_url = format!(
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla={}",
        number.replace('/', "%2F")
    );
    c
}

fn now() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-11-22 10:15:00", "%Y-%m-%d %H:%M:%S").unwrap()
}

/// A main folder with a library of one document.
fn main_library(local: &Path) -> (PathBuf, PathBuf) {
    let home = local.join("PonteProj");
    std::fs::create_dir_all(&home).unwrap();
    let db = paths::db_path_in(&home);
    let mut store = Store::open(&db).unwrap();
    store
        .import_capture(&capture("SEFAZ-PRO-2026/00001"))
        .unwrap();
    drop(store);
    (home, db)
}

/// A copy of the library, as the automatic copy and the portable one make.
fn copy_of(db: &Path, to: &Path) -> PathBuf {
    let copy = to.join("copia.sqlite3");
    Store::open(db).unwrap().backup(&copy).unwrap();
    copy
}

fn folders(local: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(local)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
        .collect();
    names.sort();
    names
}

/// An exclusive handle, as a window of the Ponte keeps on its lock.
#[cfg(windows)]
fn hold(dir: &Path, file: &str) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join(file))
        .unwrap()
}

fn import_frame() -> Vec<u8> {
    let mut input = Vec::new();
    write_frame(
        &mut input,
        &json!({
            "protocol_version": 1,
            "action": "import_capture",
            "capture": capture("SEFAZ-PRO-2026/00077"),
        }),
    )
    .unwrap();
    input
}

fn answer(output: &[u8]) -> Value {
    serde_json::from_slice(&read_frame(&mut &output[..]).unwrap().unwrap()).unwrap()
}

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

fn document_id(conn: &Connection) -> i64 {
    conn.query_row("SELECT id FROM documents ORDER BY id LIMIT 1", [], |r| {
        r.get(0)
    })
    .unwrap()
}

fn sealed(bytes: &[u8]) -> Vec<u8> {
    crate::protection::seal(bytes).unwrap()
}

// ---------------------------------------------------------------------------
// RF12: the lock
// ---------------------------------------------------------------------------

/// S7: a request of the browser in flight keeps the library from being
/// switched; the switch says why, and works when the request is over.
#[cfg(windows)]
#[test]
fn e2_native_request_in_flight_blocks_switch() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let (in_flight_tx, in_flight_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let host = {
        let (home, db) = (home.clone(), db.clone());
        std::thread::spawn(move || {
            let mut store = Store::open(&db).unwrap();
            let input = import_frame();
            let mut output = Vec::new();
            serve_guarded(
                &mut input.as_slice(),
                &mut output,
                &mut store,
                |_| false,
                || recovery::hold_browser_request_within(&home, Duration::from_secs(5)),
                || {
                    // The request is in flight: the lock is held here.
                    in_flight_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    None
                },
            )
            .unwrap();
            answer(&output)
        })
    };
    in_flight_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let error =
        recovery::ensure_nobody_else_uses_within(&home, &home, None, Duration::from_millis(300))
            .unwrap_err()
            .to_string();
    assert!(
        error.contains(
            "O navegador está gravando no acervo agora; tente de novo em alguns segundos."
        ),
        "{error}"
    );
    release_tx.send(()).unwrap();
    let reply = host.join().unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    // Once the request is over, the switch can start.
    let guard =
        recovery::ensure_nobody_else_uses_within(&home, &home, None, Duration::from_secs(5))
            .unwrap();
    drop(guard);
}

/// S7: the switch holds the lock from the last check until the pointer is
/// written. A request that arrives in that instant waits, and then sees the
/// new pointer (it was opened on the old library, so it is refused there).
#[cfg(windows)]
#[test]
fn e2_switch_holds_lock_until_pointer_written() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    let built =
        recovery::restore_local_copy(&copy, &Place::new(Some(&home), &home), now()).unwrap();
    let acquired = Arc::new(AtomicBool::new(false));
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<PathBuf>();
    let waited = Arc::new(AtomicBool::new(false));
    let hook = {
        let (home, acquired, waited) = (home.clone(), acquired.clone(), waited.clone());
        move || {
            // Between the last check and the write of the pointer.
            let (thread_home, thread_acquired) = (home.clone(), acquired.clone());
            std::thread::spawn(move || {
                let guard =
                    recovery::hold_browser_request_within(&thread_home, Duration::from_secs(10))
                        .unwrap();
                thread_acquired.store(true, Ordering::SeqCst);
                let seen = paths::follow_pointer(&thread_home).data_dir;
                drop(guard);
                seen_tx.send(seen).unwrap();
            });
            std::thread::sleep(Duration::from_millis(500));
            // The request is still waiting: the pointer is not written yet.
            waited.store(!acquired.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    };
    recovery::BEFORE_POINTER_WRITE.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
    recovery::adopt(&home, &built.folder, None).unwrap();
    assert!(
        waited.load(Ordering::SeqCst),
        "o pedido do navegador pegou a trava antes de a troca gravar o ponteiro"
    );
    let seen = seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        paths::same_folder(&seen, &built.folder),
        "o pedido do navegador viu {seen:?}, não o acervo novo"
    );
    assert!(
        acquired.load(Ordering::SeqCst),
        "o pedido do navegador acabou sem pegar a trava"
    );
}

/// A host that cannot get the lock refuses the request and does nothing.
#[cfg(windows)]
#[test]
fn e2_native_refuses_while_a_switch_holds_the_lock() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let guard = recovery::ensure_nobody_else_uses(&home, &home, None).unwrap();
    let mut store = Store::open(&db).unwrap();
    let before = store.list_documents("").unwrap().len();
    let input = import_frame();
    let mut output = Vec::new();
    serve_guarded(
        &mut input.as_slice(),
        &mut output,
        &mut store,
        |_| false,
        || recovery::hold_browser_request_within(&home, Duration::from_millis(300)),
        || None,
    )
    .unwrap();
    let reply = answer(&output);
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "library_unavailable", "{reply}");
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(message.contains("sendo trocado"), "{message}");
    assert_eq!(store.list_documents("").unwrap().len(), before);
    drop(guard);
}

/// A switch that is refused (another window is open) lets go of the lock.
#[cfg(windows)]
#[test]
fn e2_refused_switch_releases_the_lock() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    let built =
        recovery::restore_local_copy(&copy, &Place::new(Some(&home), &home), now()).unwrap();
    let other_window = hold(&home, "janela.lock");
    let error = recovery::adopt(&home, &built.folder, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Feche a outra janela do Ponte"), "{error}");
    let request = recovery::hold_browser_request_within(&home, Duration::from_millis(300));
    assert!(request.is_ok(), "{request:?}");
    drop(request);
    drop(other_window);
    assert_eq!(paths::follow_pointer(&home).data_dir, home);
}

/// Several hosts (one per tab of the browser) hold the lock together.
#[cfg(windows)]
#[test]
fn e2_requests_of_the_browser_share_the_lock() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let first = recovery::hold_browser_request_within(&home, Duration::from_millis(300)).unwrap();
    let second = recovery::hold_browser_request_within(&home, Duration::from_millis(300)).unwrap();
    drop((first, second));
}

// ---------------------------------------------------------------------------
// RF13: the check by the type of the content
// ---------------------------------------------------------------------------

/// What a restore of `copy` says, and whether it left a folder behind.
fn restore_error(local: &Path, home: &Path, copy: &Path) -> String {
    let before = folders(local);
    let error = recovery::restore_local_copy(copy, &Place::new(Some(home), home), now())
        .unwrap_err()
        .to_string();
    assert_eq!(folders(local), before, "a restore refused leaves nothing");
    error
}

#[test]
fn e2_copy_with_wrong_json_is_not_good() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    // The value opens with this account and is JSON, but is not a capture.
    recovery::open_raw(&copy)
        .unwrap()
        .execute("UPDATE captures SET payload=?1", [sealed(b"[1,2,3]")])
        .unwrap();
    let conn = recovery::open_raw(&copy).unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("a capture that is not a capture is not a good copy");
    assert_eq!(problem.table, "captures");
    drop(conn);
    let error = restore_error(local.path(), &home, &copy);
    assert!(
        error.contains("A cópia abre com a sua conta, mas o item"),
        "{error}"
    );
    assert!(error.contains("não está no formato esperado"), "{error}");
    assert!(error.contains("captures"), "{error}");
    // The automatic copy does not count it as good either.
    let said = crate::auto_backup::copy_problem(&copy).expect("not a good copy");
    assert!(said.contains("captures"), "{said}");
}

#[test]
fn e2_copy_with_text_where_a_record_is_expected_is_not_good() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    let doc = document_id(&store.conn);
    let mut task = crate::tasks::Task::new(doc);
    task.title = "Responder".into();
    store.save_task(&task).unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    // A task that is a bare JSON string.
    conn.execute("UPDATE tasks SET payload=?1", [sealed(b"\"texto solto\"")])
        .unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("a task that is a string is not a good copy");
    assert_eq!(problem.table, "tasks");
}

/// S8: the file of an attachment is the sealed bytes of an image or a PDF,
/// not JSON. A check that wanted JSON in every BLOB column would refuse this.
#[test]
fn e2_copy_with_image_and_pdf_attachment_is_good() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    let doc = document_id(&store.conn);
    store
        .add_attachment(
            crate::attachments::Owner::Document(doc),
            "foto.png",
            "",
            PNG,
        )
        .unwrap();
    store
        .add_attachment(
            crate::attachments::Owner::Document(doc),
            "oficio.pdf",
            "",
            PDF,
        )
        .unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    let opened = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("a copy with an image and a PDF is a good copy");
    assert!(opened > 0);
    drop(conn);
    let built =
        recovery::restore_local_copy(&copy, &Place::new(Some(&home), &home), now()).unwrap();
    let restored = Store::open(&paths::db_path_in(&built.folder)).unwrap();
    let count: i64 = restored
        .conn
        .query_row("SELECT count(*) FROM attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(crate::auto_backup::copy_problem(&copy), None);
}

/// S8: the bytes of an attachment must be the ones its metadata names.
#[test]
fn e2_attachment_bytes_not_matching_sha_is_not_good() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    let doc = document_id(&store.conn);
    store
        .add_attachment(
            crate::attachments::Owner::Document(doc),
            "oficio.pdf",
            "",
            PDF,
        )
        .unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    // Same signature, other bytes (a damaged file that still looks like one).
    let mut other = PDF.to_vec();
    other.extend_from_slice(b"% lixo");
    recovery::open_raw(&copy)
        .unwrap()
        .execute("UPDATE attachments SET payload=?1", [sealed(&other)])
        .unwrap();
    let conn = recovery::open_raw(&copy).unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("bytes that do not match the sha are not a good copy");
    assert_eq!(problem.table, "attachments");
    drop(conn);
    let error = restore_error(local.path(), &home, &copy);
    assert!(error.contains("não está no formato esperado"), "{error}");
}

/// The PDFs of the captures follow the same rule.
#[test]
fn e2_pdf_of_a_capture_follows_its_summary() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let store = Store::open(&db).unwrap();
    let capture_id: i64 = store
        .conn
        .query_row("SELECT id FROM captures LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let file = |sha: String| crate::files::PreparedFile {
        summary: crate::files::FileSummary {
            id: 0,
            label: "Anexo".into(),
            url: "https://www.sigadoc.mt.gov.br/x".into(),
            sha256: sha,
            size: PDF.len(),
            text_status: "PDF salvo".into(),
        },
        data: PDF.to_vec(),
    };
    let good = format!("{:x}", Sha256::digest(PDF));
    crate::files::save_files(&store.conn, capture_id, &[file(good)]).unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("the PDF of the capture matches its summary");
    // Another summary for the same bytes.
    crate::files::save_files(&conn, capture_id, &[file("0".repeat(64))]).unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("a PDF that does not match its summary is not a good copy");
    assert_eq!(problem.table, "files");
}

/// The one digest column that is not named `…_hash` is a digest all the same:
/// a library with a notice of renumbering is a good copy.
#[test]
fn e2_copy_with_renumber_notice_is_good() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let store = Store::open(&db).unwrap();
    let notice = json!({
        "id": 0, "uids": ["uid-1"], "title": "Registro 1",
        "from": "MANUAL-2026/0001", "to": "MANUAL-2026/0002",
        "at": "2026-11-22T10:00:00Z", "dismissed": false
    });
    store
        .conn
        .execute(
            "INSERT INTO renumber_notices(dedup,dismissed,payload) VALUES(?1,0,?2)",
            rusqlite::params![
                Sha256::digest(b"aviso-1").to_vec(),
                sealed(&serde_json::to_vec(&notice).unwrap())
            ],
        )
        .unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("a notice of renumbering is not a damaged value");
}

/// What the program's own reader of a column skips (a value of another
/// shape) cannot refuse a copy: the check accepts what the reader accepts.
fn assert_good_copy_after(db: &Path, local: &Path, change: impl FnOnce(&Connection)) {
    let copy = copy_of(db, local);
    let conn = recovery::open_raw(&copy).unwrap();
    change(&conn);
    recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("a row the program's reader skips is not a damaged copy");
}

#[test]
fn e2_notice_of_another_shape_is_still_a_good_copy() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    Store::open(&db).unwrap().ensure_renumber_notices().unwrap();
    assert_good_copy_after(&db, local.path(), |conn| {
        conn.execute(
            "INSERT INTO renumber_notices(dedup,dismissed,payload) VALUES(?1,0,?2)",
            rusqlite::params![
                Sha256::digest(b"aviso-estranho").to_vec(),
                sealed(b"[1,2,3]")
            ],
        )
        .unwrap();
        // The reader skips it and opens the rest.
        let store_rows: i64 = conn
            .query_row("SELECT count(*) FROM renumber_notices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(store_rows, 1);
    });
}

#[test]
fn e2_conference_of_another_shape_is_still_a_good_copy() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    store.ensure_draft_conferences().unwrap();
    drop(store);
    assert_good_copy_after(&db, local.path(), |conn| {
        conn.execute(
            "INSERT INTO draft_conferences(text_sha256,document_identity,payload,at) VALUES('a','b',?1,'2026-11-22T10:00:00Z')",
            [sealed(b"{\"forma\":\"de outra versao\"}")],
        )
        .unwrap();
    });
}

/// A task in the trash that does not decode is skipped by the program (a
/// warning); one outside the trash is an error there, and stays one here.
#[test]
fn e2_trashed_task_of_another_shape_is_a_good_copy_but_a_live_one_is_not() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    let doc = document_id(&store.conn);
    let mut task = crate::tasks::Task::new(doc);
    task.title = "Responder".into();
    store.save_task(&task).unwrap();
    let id: i64 = store
        .conn
        .query_row("SELECT id FROM tasks", [], |r| r.get(0))
        .unwrap();
    drop(store);
    let trashed = copy_of(&db, local.path());
    let conn = recovery::open_raw(&trashed).unwrap();
    conn.execute(
        "UPDATE tasks SET payload=?1 WHERE id=?2",
        rusqlite::params![sealed(b"[1,2]"), id],
    )
    .unwrap();
    assert!(
        recovery::verify_sealed_strict(&conn).unwrap().is_err(),
        "outside the trash the program fails on it"
    );
    // Trashed itself: the list of the Lixeira fails on it (E2-1), so it is no
    // good copy either.
    conn.execute(
        "INSERT INTO trash(kind,item_id,document_id,deleted_at,passage) VALUES('task',?1,?2,'2026-11-22T10:00:00Z','l-teste')",
        rusqlite::params![id, doc],
    )
    .unwrap();
    assert!(
        recovery::verify_sealed_strict(&conn).unwrap().is_err(),
        "the list of the Lixeira fails on a task trashed itself"
    );
    // Trashed with its document: the program skips it everywhere.
    conn.execute("DELETE FROM trash", []).unwrap();
    conn.execute(
        "INSERT INTO trash(kind,item_id,document_id,deleted_at,passage) VALUES('document',?1,?1,'2026-11-22T10:00:00Z','l-teste')",
        rusqlite::params![doc],
    )
    .unwrap();
    recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("with its document in the trash the program skips it");
}

/// A2/A3: the person reads the name of the table as they know it, and the
/// reason of the refusal.
#[test]
fn e2_format_refusal_names_the_table_and_gives_the_reason() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    recovery::open_raw(&copy)
        .unwrap()
        .execute("UPDATE captures SET payload=?1", [sealed(b"[1,2,3]")])
        .unwrap();
    let error = restore_error(local.path(), &home, &copy);
    assert!(error.contains("o conteúdo dos documentos"), "{error}");
    assert!(error.contains("Detalhe técnico"), "{error}");
    let conn = recovery::open_raw(&copy).unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("not a capture");
    let reason = problem.format.clone().expect("the reason");
    assert!(error.contains(&reason), "{error}");
}

/// A digest of the wrong size is a damaged value.
#[test]
fn e2_digest_of_the_wrong_size_is_not_good() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    conn.execute("UPDATE documents SET identity_hash=randomblob(5)", [])
        .unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("a digest of 5 bytes is not a good copy");
    assert_eq!(problem.table, "documents");
}

/// A library with one of each kind of item is a good copy: the registry
/// does not refuse what the program itself writes.
#[test]
fn e2_a_populated_library_is_a_good_copy() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    let doc = document_id(&store.conn);
    let (capture_id, document): (i64, i64) = store
        .conn
        .query_row("SELECT id, document_id FROM captures LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    store.save_note(doc, "Primeira nota").unwrap();
    store
        .save_draft(document, capture_id, "resposta", "Minuta 1")
        .unwrap();
    store
        .add_attachment(
            crate::attachments::Owner::Document(doc),
            "foto.png",
            "",
            PNG,
        )
        .unwrap();
    let mut task = crate::tasks::Task::new(doc);
    task.title = "Responder o ofício".into();
    store.save_task(&task).unwrap();
    let mut alone = crate::tasks::Task::standalone();
    alone.title = "Tarefa sem documento".into();
    store.save_task(&alone).unwrap();
    store
        .save_project(&crate::projects::Project::new("Projeto"))
        .unwrap();
    store
        .save_category(&crate::categories::Category::new("Urgente", 1))
        .unwrap();
    store
        .set_library_setting("holidays", "uf MT\nanual 09-07 Independência\n")
        .unwrap();
    store
        .save_block(
            &crate::work_templates::InstructionBlock::new("Linguagem", "Estilo", "Frases curtas."),
            None,
        )
        .unwrap();
    store
        .save_template(
            &crate::work_templates::WorkTemplate::new(
                "Ofício",
                "resposta",
                "Ref. {{numero_documento}}",
            ),
            None,
        )
        .unwrap();
    store
        .save_intranet_config(&crate::intranet::IntranetConfig::default())
        .unwrap();
    drop(store);
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    let opened = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect("what the program writes is a good copy");
    assert!(opened > 10, "{opened}");
}

/// Every BLOB column of the schema has a validator in the registry, and the
/// registry names no column that does not exist (RF13, contract C7: a step
/// that creates a BLOB column registers it).
#[test]
fn e2_every_blob_column_has_a_content_type() {
    let local = tempfile::tempdir().unwrap();
    let (_, db) = main_library(local.path());
    let mut store = Store::open(&db).unwrap();
    // The tables that are made when their feature is first used.
    store.ensure_renumber_notices().unwrap();
    // The receipts of the command line, so a BLOB column added to them is
    // seen (only the desktop has them).
    #[cfg(feature = "desktop")]
    store
        .conn
        .execute_batch(&format!(
            "{};{}",
            crate::plan_import::PLAN_TABLE,
            crate::plan_revision::REVISION_TABLE
        ))
        .unwrap();
    let mut found: Vec<(String, String)> = Vec::new();
    let tables: Vec<String> = store
        .conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for table in &tables {
        let columns: Vec<(String, String)> = store
            .conn
            .prepare(&format!(
                "SELECT name, upper(type) FROM pragma_table_info('{table}')"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for (column, kind) in columns {
            if kind == "BLOB" {
                found.push((table.clone(), column));
            }
        }
    }
    assert!(found.len() > 30, "{found:?}");
    let missing: Vec<String> = found
        .iter()
        .filter(|(t, c)| {
            !recovery::CONTENT_TYPES
                .iter()
                .any(|e| e.table == t && e.column == c)
        })
        .map(|(t, c)| format!("{t}.{c}"))
        .collect();
    assert!(
        missing.is_empty(),
        "colunas BLOB sem tipo de conteúdo em recovery::CONTENT_TYPES: {missing:?}"
    );
    // A column of the registry that exists nowhere is a typo.
    let unknown: Vec<String> = recovery::CONTENT_TYPES
        .iter()
        .filter(|e| !found.iter().any(|(t, c)| t == e.table && c == e.column))
        .map(|e| format!("{}.{}", e.table, e.column))
        .collect();
    assert!(
        unknown.is_empty(),
        "tipos de conteúdo de colunas que não existem: {unknown:?}"
    );
}

/// A4: the host takes the lock BEFORE it reads the pointer and opens the
/// library; while a switch holds it, the reader does not even run.
#[cfg(windows)]
#[test]
fn e2_host_reads_the_pointer_only_after_taking_the_lock() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let switching = hold(&home, "pedido-do-navegador.lock");
    let mut ran = false;
    let refused =
        crate::native::read_under_request_lock(Some(&home), Duration::from_millis(300), || {
            ran = true
        });
    assert!(refused.is_err());
    assert!(!ran, "the pointer was read without the lock");
    drop(switching);
    let mut guard_held_while_reading = false;
    let (guard, ()) =
        crate::native::read_under_request_lock(Some(&home), Duration::from_secs(5), || {
            // A switch cannot take the lock while the host reads.
            guard_held_while_reading = recovery::ensure_nobody_else_uses_within(
                &home,
                &home,
                None,
                Duration::from_millis(200),
            )
            .is_err();
        })
        .unwrap();
    assert!(guard.is_some());
    assert!(guard_held_while_reading);
}

/// A7: the refusals name the operation.
#[cfg(windows)]
#[test]
fn e2_refusals_name_the_operation() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let _window = hold(&home, "janela.lock");
    let error = recovery::ensure_nobody_else_uses_for(
        recovery::LibraryOperation::Delete,
        &home,
        &home,
        None,
        Duration::from_millis(300),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("para apagar o acervo"), "{error}");
    assert!(error.contains("Nada foi apagado."), "{error}");
    let error =
        recovery::ensure_nobody_else_uses_within(&home, &home, None, Duration::from_millis(300))
            .unwrap_err()
            .to_string();
    assert!(error.contains("para trocar de acervo"), "{error}");
    assert!(error.contains("Nada foi trocado."), "{error}");
}
