//! N3a (`desenho-fechamento-v4.md` §1.6): the library goes to schema 23
//! through a checked, step-by-step migration, and a library whose migration
//! fails opens in consult mode (read-only). The folder and the team keep
//! saying what the 0.53 says (9/2, schema 22 in the header and 21 in the
//! content) until N3b2.
#![allow(clippy::all)]

use crate::idents::{hooks, test_support};
use crate::intranet::{IntranetConfig, IntranetMode, RpcRequest, RpcResponse};
use crate::storage::Store;
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) const KEY: &str = "senha-de-teste-123";
pub(crate) const GUARD_MESSAGE: &str = "Use a versão atual do Ponte para salvar alterações.";
/// What every refusal of a write in consult mode says.
pub(crate) const CONSULT: &str = "só para consulta";
pub(crate) const TOKEN: &str = "chave-do-gabinete-de-teste";

// ---------------------------------------------------------------- helpers --

pub(crate) fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

pub(crate) fn capture(number: &str, text: &str) -> crate::model::Capture {
    let mut c = crate::model::sample_capture();
    c.document_number = number.into();
    c.title = format!("Documento {number}");
    c.text = text.into();
    c.source_url = format!(
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla={}",
        number.replace('/', "%2F")
    );
    c
}

/// The copies the migration made beside the library at `db`.
pub(crate) fn copies(db: &Path) -> Vec<PathBuf> {
    let folder = db.parent().unwrap().join("backups");
    let mut out: Vec<PathBuf> = std::fs::read_dir(&folder)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    name.starts_with("antes-do-acervo-23-") && name.ends_with(".sqlite3")
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

pub(crate) fn fail_the_migration() {
    hooks::BEFORE_MIGRATION_COMMIT.with(|h| {
        *h.borrow_mut() = Some(Box::new(|_: &Path| anyhow::bail!("falha injetada (teste)")))
    });
}

pub(crate) fn clear_the_hooks() {
    hooks::BEFORE_MIGRATION_COMMIT.with(|h| h.borrow_mut().take());
    hooks::BEFORE_SHADOWS.with(|h| h.borrow_mut().take());
    hooks::BEFORE_OPEN_TX.with(|h| h.borrow_mut().take());
    hooks::BEFORE_JOURNAL.with(|h| h.borrow_mut().take());
    hooks::OPEN_BUSY_MS.with(|h| h.set(None));
    hooks::FREE_SPACE.with(|h| h.borrow_mut().take());
    hooks::MIGRATION_STAMP.with(|h| h.borrow_mut().take());
}

pub(crate) fn version(path: &Path) -> i64 {
    test_support::user_version(path).unwrap()
}

/// A raw connection as a Ponte of schema `schema` has it.
pub(crate) fn raw_as(path: &Path, schema: i64) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    conn.create_scalar_function(
        "ponte_client_schema",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        move |_| Ok(schema),
    )
    .unwrap();
    crate::idents::register_functions(&conn).unwrap();
    conn
}

pub(crate) fn schema_rows(path: &Path) -> Vec<(String, String, Option<String>)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare(r"SELECT type,name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite\_%' ESCAPE '\' ORDER BY type,name")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    rows
}

pub(crate) fn table_names(path: &Path) -> Vec<String> {
    schema_rows(path)
        .into_iter()
        .filter(|(kind, _, _)| kind == "table")
        .map(|(_, name, _)| name)
        .collect()
}

/// Every row of every table, each as text, sorted.
pub(crate) fn dump_all(path: &Path) -> BTreeMap<String, Vec<String>> {
    let conn = Connection::open(path).unwrap();
    let mut all = BTreeMap::new();
    for table in table_names(path) {
        let mut statement = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = statement.column_count();
        let mut rows: Vec<String> = statement
            .query_map([], |r| {
                let mut text = Vec::new();
                for i in 0..columns {
                    text.push(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?));
                }
                Ok(text.join("|"))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        rows.sort();
        all.insert(table, rows);
    }
    all
}

/// (kind, item, document, deleted_at) of every row of the Lixeira: the four
/// columns every schema has.
pub(crate) fn trash_rows(path: &Path) -> Vec<(String, i64, Option<i64>, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT kind,item_id,document_id,deleted_at FROM trash ORDER BY kind,item_id")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    rows
}

/// The passage of every row of the Lixeira, by (kind, item).
pub(crate) fn passages(path: &Path) -> BTreeMap<(String, i64), String> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT kind,item_id,passage FROM trash")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    rows
}

pub(crate) fn ident_of(path: &Path, kind: &str, row: i64) -> String {
    let conn = Connection::open(path).unwrap();
    conn.query_row(
        "SELECT ident FROM item_ident WHERE kind=?1 AND row_id=?2",
        rusqlite::params![kind, row],
        |r| r.get(0),
    )
    .unwrap()
}

pub(crate) fn outbox_len(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM offline_outbox", [], |r| r.get(0))
        .unwrap()
}

/// A library (shared-folder mode) with documents, versions, a note still
/// queued, an attachment, and one item of each of the four kinds the Lixeira
/// had before the 0.54 in it, left at schema `at` (21 or 22). Returns the
/// document that holds the note.
pub(crate) fn library(path: &Path, at: i64) -> i64 {
    let drive = path
        .parent()
        .unwrap()
        .join("Drive")
        .join("ponte-sync.ponte");
    let document = {
        let mut store = Store::open(path).unwrap();
        store
            .save_intranet_config(&folder_config("Casa", vec![drive.display().to_string()]))
            .unwrap();
        let first = store
            .import_capture(&capture("SEFAZ-PRO-2026/00501", "Um."))
            .unwrap();
        store
            .import_capture(&capture("SEFAZ-PRO-2026/00501", "Um, versão nova."))
            .unwrap();
        let second = store
            .import_capture(&capture("SEFAZ-PRO-2026/00502", "Dois."))
            .unwrap();
        let third = store
            .import_capture(&capture("SEFAZ-PRO-2026/00503", "Três."))
            .unwrap();
        store.save_note(first.document_id, "nota na fila").unwrap();
        let attachment = store
            .add_attachment(
                crate::attachments::Owner::Document(first.document_id),
                "nota.txt",
                "",
                b"conteudo do anexo",
            )
            .unwrap();
        let triage = Store::triage_task_in(&store.conn, third.document_id)
            .unwrap()
            .expect("tarefa de triagem");
        use crate::trash::{Kind, Target};
        store
            .trash_item(Target {
                kind: Kind::Capture,
                id: first.capture_id,
            })
            .unwrap();
        store
            .trash_item(Target {
                kind: Kind::Attachment,
                id: attachment,
            })
            .unwrap();
        store
            .trash_item(Target {
                kind: Kind::Task,
                id: triage,
            })
            .unwrap();
        store
            .trash_item(Target {
                kind: Kind::Document,
                id: second.document_id,
            })
            .unwrap();
        first.document_id
    };
    match at {
        21 => test_support::downgrade_to_21(path).unwrap(),
        22 => test_support::downgrade_to_22(path).unwrap(),
        other => panic!("esquema {other}"),
    }
    assert_eq!(version(path), at);
    document
}

pub(crate) fn db_in(dir: &Path) -> PathBuf {
    dir.join("acervo.sqlite3")
}

// ------------------------------------------------------------------ tests --

/// The failed step never stamps 23 (RF15). Red on `aee2c5c`: a library that
/// is not stamped 22 is stamped with the content schema, so with both
/// constants at 23 the branch of `storage.rs:896` would write 23 over
/// tables that are not there; here the library is not put in consult mode
/// at all.
#[test]
fn n3a_failed_step_never_stamps_23() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    let document = library(&path, 22);
    let queued = outbox_len(&path);
    assert!(queued >= 1);
    let before = schema_rows(&path);
    fail_the_migration();
    let mut store = Store::open(&path).expect("o acervo abre, só para consulta");
    clear_the_hooks();
    assert_eq!(version(&path), 22, "nunca carimbado 23");
    assert_eq!(schema_rows(&path), before);
    assert_eq!(outbox_len(&path), queued, "a fila está intacta");
    let consult = store.consulta().expect("aberto só para consulta");
    assert!(consult.reason.contains("falha injetada"), "{consult:?}");
    let read_only: i64 = store
        .conn
        .pragma_query_value(None, "query_only", |r| r.get(0))
        .unwrap();
    assert_eq!(read_only, 1, "query_only ligado");
    // A write of any kind is refused with the phrase of the notice.
    let error = store.save_note(document, "outra nota").unwrap_err();
    assert!(format!("{error:#}").contains(CONSULT), "{error:#}");
    assert_eq!(outbox_len(&path), queued);
    let notice = store.take_upgrade_notice().expect("um aviso diz por quê");
    assert!(
        notice.contains("Não foi possível atualizar o acervo agora")
            && notice.contains(CONSULT)
            && notice.contains("falha injetada"),
        "{notice}"
    );
    assert_eq!(copies(&path).len(), 1, "uma cópia conferida");
    drop(store);
    // Without the fault the next opening migrates and reuses the copy.
    let store = Store::open(&path).unwrap();
    assert!(store.consulta().is_none());
    drop(store);
    assert_eq!(version(&path), 23);
    assert_eq!(copies(&path).len(), 1, "a cópia foi reaproveitada");
    assert_eq!(outbox_len(&path), queued);
}

/// An interrupted migration (the process dies inside the transaction: here
/// a panic that unwinds through it) leaves the library at 22, intact, never
/// stamped 23.
#[test]
fn n3a_interrupted_migration_leaves_22_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let before_rows = dump_all(&path);
    let before_schema = schema_rows(&path);
    hooks::BEFORE_MIGRATION_COMMIT.with(|h| {
        *h.borrow_mut() = Some(Box::new(|_: &Path| -> anyhow::Result<()> {
            panic!("o processo caiu no meio da atualização (teste)")
        }))
    });
    let interrupted = std::panic::catch_unwind(|| Store::open(&path).map(|_| ()));
    clear_the_hooks();
    assert!(interrupted.is_err(), "a atualização foi interrompida");
    assert_eq!(version(&path), 22);
    assert_eq!(schema_rows(&path), before_schema);
    assert_eq!(dump_all(&path), before_rows);
    assert!(!table_names(&path).contains(&"manual_number_high".to_owned()));
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
}

/// In consult mode the opening steps that write are skipped, in this order:
/// a mark of the queue the opening would write again is still missing
/// afterwards.
#[test]
fn n3a_opening_writes_skipped_in_consult() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    raw_as(&path, 99)
        .execute("DELETE FROM offline_watermark WHERE kind='note'", [])
        .unwrap();
    let before = dump_all(&path);
    fail_the_migration();
    let store = Store::open(&path).expect("abre em consulta, sem erro");
    clear_the_hooks();
    assert!(store.consulta().is_some());
    drop(store);
    assert_eq!(version(&path), 22);
    assert_eq!(dump_all(&path), before, "nada foi gravado pela abertura");
}

/// V9: the lock held by another connection while the opening transaction
/// begins (before any migration) opens the library in consult mode, with
/// the reason "trava", never with an error.
#[test]
fn n3a_lock_in_opening_transaction_opens_in_consult() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let holder: std::rc::Rc<std::cell::RefCell<Option<Connection>>> = Default::default();
    let keep = holder.clone();
    let db = path.clone();
    hooks::OPEN_BUSY_MS.with(|h| h.set(Some(150)));
    hooks::BEFORE_OPEN_TX.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let other = Connection::open(&db).unwrap();
            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            *keep.borrow_mut() = Some(other);
        }))
    });
    let opened = Store::open(&path);
    clear_the_hooks();
    let mut store = opened.expect("a abertura devolve Ok em consulta");
    let consult = store.consulta().expect("em consulta");
    assert!(consult.lock, "{consult:?}");
    let notice = store.take_upgrade_notice().unwrap();
    assert!(
        notice.contains(
            "Outra janela do Ponte está atualizando o acervo; tente de novo em instantes."
        ),
        "{notice}"
    );
    assert_eq!(version(&path), 22);
    drop(store);
    drop(holder.borrow_mut().take());
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
}

/// RF20: the step cannot fail for the content of a library of schema 22.
#[test]
fn n3a_step_23_is_total_over_odd_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    {
        let conn = raw_as(&path, 99);
        // Documents whose current number reads (or not) as a manual one.
        let number = |n: u32, text: &str, readable: bool| {
            let mut c = crate::model::sample_capture();
            c.document_number = text.into();
            let payload = if readable {
                crate::protection::seal(&serde_json::to_vec(&c).unwrap()).unwrap()
            } else {
                b"isto nao e um payload selado".to_vec()
            };
            conn.execute(
                "INSERT INTO documents(identity_hash,latest_capture_id,last_seen_at) VALUES(?1,NULL,'2026-11-01T00:00:00Z')",
                [format!("odd-{n}").into_bytes()],
            )
            .unwrap();
            let document = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO captures(document_id,content_hash,payload,created_at) VALUES(?1,?2,?3,'2026-11-01T00:00:00Z')",
                rusqlite::params![document, format!("hash-{n}").into_bytes(), payload],
            )
            .unwrap();
            let capture = conn.last_insert_rowid();
            conn.execute(
                "UPDATE documents SET latest_capture_id=?1 WHERE id=?2",
                [capture, document],
            )
            .unwrap();
            document
        };
        number(1, "MANUAL-2025/0007", true);
        let trashed = number(2, "MANUAL-2026/0003", true);
        number(3, "EMAIL-2026/0002", true);
        number(4, "MANUAL-2026/abc", true);
        number(5, "MANUAL-/", true);
        number(6, "EMAIL-2026/99999999999999999999", true);
        number(7, "MANUAL-2026/0009", false);
        // The Lixeira: a moment that is empty, and an attachment without
        // owner.
        conn.execute(
            "INSERT INTO trash(kind,item_id,document_id,deleted_at) VALUES('document',?1,NULL,'')",
            [trashed],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attachments(owner_kind,owner_id,document_id,metadata,payload) VALUES('document',999999,NULL,x'00',x'00')",
            [],
        )
        .unwrap();
        let orphan = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO trash(kind,item_id,document_id,deleted_at) VALUES('attachment',?1,NULL,'não é uma data')",
            [orphan],
        )
        .unwrap();
    }
    let rows_before = trash_rows(&path);
    drop(Store::open(&path).expect("a atualização conclui"));
    assert_eq!(version(&path), 23);
    assert_eq!(trash_rows(&path), rows_before);
    let marks: BTreeMap<String, i64> = Connection::open(&path)
        .unwrap()
        .prepare("SELECT series,high FROM manual_number_high")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        marks,
        BTreeMap::from([
            ("EMAIL-2026".to_owned(), 2),
            ("MANUAL-2025".to_owned(), 7),
            ("MANUAL-2026".to_owned(), 3),
        ]),
        "a marca conta os números lidos, também os da Lixeira, e pula o resto"
    );
    for (key, passage) in passages(&path) {
        assert!(passage.starts_with("l-") && passage.len() == 32, "{key:?}");
    }
}

/// The library at 22 in consult mode is exported, whole, by both exports, and
/// the queue is still there. (`open_read_only` accepts 21 to 23.)
#[test]
fn n3a_export_works_in_consult_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let queued = outbox_len(&path);
    fail_the_migration();
    let window = Store::open(&path).unwrap();
    clear_the_hooks();
    assert!(window.consulta().is_some(), "a janela está em consulta");
    let reader = Store::open_read_only(&path).expect("a exportação lê o 22");
    let answer = crate::state_export::export(
        &reader,
        &crate::state_export::CliOptions {
            filter: crate::state_export::Filter::Number("SEFAZ-PRO-2026/00501".into()),
            with_text: false,
            output: String::new(),
        },
    )
    .expect("--export-state sai");
    assert!(answer["documents"]
        .as_array()
        .is_some_and(|d| !d.is_empty()));
    let target = dir.path().join("exportacao");
    std::fs::create_dir_all(&target).unwrap();
    let report = crate::open_export::export_open(&reader, &target, &|_| {}, &|| false)
        .expect("a exportação aberta sai");
    assert!(report.documents >= 2, "{report:?}");
    drop(reader);
    drop(window);
    assert_eq!(version(&path), 22);
    assert_eq!(outbox_len(&path), queued);
    // A library left at 21 too.
    let older = dir.path().join("antigo").join("acervo.sqlite3");
    library(&older, 21);
    assert!(Store::open_read_only(&older).is_ok());
}

/// The second failure in a row for the same reason (not the lack of room)
/// tells where the copy is and how to take the data out; the lack of room
/// never changes the notice.
#[test]
fn n3a_repeated_failure_notice_names_copy_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let mut notices = Vec::new();
    for _ in 0..2 {
        fail_the_migration();
        let mut store = Store::open(&path).unwrap();
        clear_the_hooks();
        notices.push(store.take_upgrade_notice().unwrap());
    }
    assert!(!notices[0].contains("--export-state"), "{}", notices[0]);
    let second = &notices[1];
    assert!(
        second.contains("falhou de novo pelo mesmo motivo")
            && second.contains("antes-do-acervo-23-")
            && second.contains("--export-state")
            && second.contains("Exportar"),
        "{second}"
    );
    let copy = &copies(&path)[0];
    assert!(second.contains(&copy.display().to_string()), "{second}");
    // Lack of room: three times, the notice is always the first one.
    let other = dir.path().join("sem-espaco").join("acervo.sqlite3");
    library(&other, 22);
    for _ in 0..3 {
        hooks::FREE_SPACE.with(|h| *h.borrow_mut() = Some(Ok(1)));
        let mut store = Store::open(&other).unwrap();
        clear_the_hooks();
        let notice = store.take_upgrade_notice().unwrap();
        assert!(notice.contains("falta espaço"), "{notice}");
        assert!(!notice.contains("--export-state"), "{notice}");
    }
    assert!(copies(&other).is_empty());
}

/// 21 → 23 in one transaction: a failure in the middle leaves 21, with its
/// schema; the next opening takes it to 23 with the copy of the 21.
#[test]
fn n3a_chain_21_to_23_one_commit() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 21);
    let before = schema_rows(&path);
    fail_the_migration();
    let store = Store::open(&path).unwrap();
    clear_the_hooks();
    assert!(store.consulta().is_some());
    drop(store);
    assert_eq!(version(&path), 21);
    assert_eq!(schema_rows(&path), before, "nada ficou pela metade");
    assert!(!table_names(&path).contains(&"item_ident".to_owned()));
    let kept = copies(&path);
    assert_eq!(kept.len(), 1);
    assert_eq!(version(&kept[0]), 21);
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
    assert_eq!(copies(&path).len(), 1);
}

/// A new library is born at 23, with every table of 23 and no copy.
#[test]
fn n3a_empty_library_created_at_23() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    let mut store = Store::open(&path).unwrap();
    assert!(store.consulta().is_none());
    assert_eq!(store.take_upgrade_notice(), None);
    drop(store);
    assert_eq!(version(&path), 23);
    let tables = table_names(&path);
    for table in ["manual_number_high", "purge_marks", "item_ident"] {
        assert!(tables.contains(&table.to_owned()), "{table}");
    }
    let columns: Vec<String> = Connection::open(&path)
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info('trash') ORDER BY cid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        columns,
        [
            "kind",
            "item_id",
            "document_id",
            "deleted_at",
            "uid",
            "passage",
            "aliases",
            "from_version"
        ]
    );
    let guards: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'ponte_guard_v23_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(guards > 0, "as proteções v23");
    assert!(copies(&path).is_empty());
}

/// Two openings of the same file at once: one migrates, the other reads 23
/// inside the transaction and does not migrate again.
#[test]
fn n3a_two_openings_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let after_p2: std::rc::Rc<std::cell::RefCell<Option<BTreeMap<(String, i64), String>>>> =
        Default::default();
    let keep = after_p2.clone();
    let db = path.clone();
    hooks::AFTER_ENSURE.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let p2 = Store::open(&db).unwrap();
            *keep.borrow_mut() = Some(test_support::all_idents(&p2));
        }));
    });
    let p1 = Store::open(&path);
    clear_the_hooks();
    hooks::AFTER_ENSURE.with(|h| h.borrow_mut().take());
    let p1 = p1.unwrap();
    let idents = after_p2.borrow_mut().take().expect("P2 migrou");
    assert_eq!(version(&path), 23);
    assert_eq!(test_support::all_idents(&p1), idents, "P1 refez a migração");
    assert_eq!(copies(&path).len(), 1, "P1 fez outra cópia");
    assert!(p1.consulta().is_none());
}

/// A recovery copy of schema 22, mounted through the product, is taken to
/// 23 when it is opened.
#[test]
fn n3a_restored_copy_migrates() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let kept = dir.path().join("backups");
    std::fs::create_dir_all(&kept).unwrap();
    let copy = kept.join("copia-22.sqlite3");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute("VACUUM INTO ?1", [copy.display().to_string()])
            .unwrap();
    }
    assert_eq!(version(&copy), 22);
    let home = dir.path().to_path_buf();
    let built = crate::recovery::restore_local_copy(
        &copy,
        &crate::recovery::Place::new(Some(&home), &home),
        chrono::Local::now().naive_local(),
    )
    .unwrap();
    let restored = crate::paths::db_path_in(&built.folder);
    drop(Store::open(&restored).unwrap());
    assert_eq!(version(&restored), 23);
}

/// The guards of 23 refuse a client that declares 22.
#[test]
fn n3a_guard_refuses_a_22_client() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    raw_as(&path, 22)
        .execute(
            "UPDATE documents SET last_seen_at=last_seen_at WHERE id=1",
            [],
        )
        .expect("um cliente 22 grava num acervo 22");
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
    for sql in [
        "UPDATE documents SET last_seen_at=last_seen_at WHERE id=1",
        "INSERT INTO projects DEFAULT VALUES",
        "DELETE FROM notes",
    ] {
        let error = raw_as(&path, 22).execute(sql, []).expect_err(sql);
        assert!(error.to_string().contains(GUARD_MESSAGE), "{sql}: {error}");
    }
    raw_as(&path, 23)
        .execute(
            "UPDATE documents SET last_seen_at=last_seen_at WHERE id=1",
            [],
        )
        .expect("um cliente 23 grava");
}

/// The four kinds the Lixeira already had survive the rebuild, each with
/// the passage of legacy; it is the same value on every device that holds
/// the same row (a function of the kind, the identity and the moment).
#[test]
fn n3a_trash_rows_survive_rebuild_with_legacy_passage() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let rows = trash_rows(&path);
    let kinds: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(kinds, ["attachment", "capture", "document", "task"]);
    let expected: BTreeMap<(String, i64), String> = rows
        .iter()
        .map(|(kind, item, _, at)| {
            (
                (kind.clone(), *item),
                crate::storage::legacy_passage(kind, &ident_of(&path, kind, *item), at),
            )
        })
        .collect();
    let twin = dir.path().join("gemeo").join("acervo.sqlite3");
    std::fs::create_dir_all(twin.parent().unwrap()).unwrap();
    std::fs::copy(&path, &twin).unwrap();
    drop(Store::open(&path).unwrap());
    drop(Store::open(&twin).unwrap());
    assert_eq!(trash_rows(&path), rows, "as linhas passam iguais");
    assert_eq!(passages(&path), expected);
    assert_eq!(passages(&twin), expected, "o mesmo valor em dois acervos");
}

/// A portable copy of a library of 23 says 23, and a reader of 21 (the
/// 0.53) refuses it by its own comparison.
#[test]
fn n3a_portable_copy_23_refused_by_21_reader() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    drop(Store::open(&path).unwrap());
    let out = dir.path().join("copia.pontecopia");
    crate::portable_copy::export(&path, &out, "senha-portatil-123").unwrap();
    let file = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
    let opened = crate::portable_stream::Reader::open(file, "senha-portatil-123").unwrap();
    assert_eq!(opened.header().esquema, 23);
    let reader_021 = 21;
    assert!(
        opened.header().esquema > reader_021,
        "o leitor 0.53 recusa (`header.esquema <= SCHEMA_VERSION`)"
    );
}

/// V4, as N3b2 leaves it: the library at 23; the first write of a folder
/// is born at the destination 3 (m8), 9/3 with 23 in the header and in the
/// content, another computer takes it as its base, and the main computer
/// serves a client of level 3 the content at 23. (Until N3b2 this said
/// 9/2, 22 and 21, and no `-g3`.)
#[test]
fn n3a_folder_and_team_still_9_2_schema_22_21() {
    assert_eq!(crate::storage::SCHEMA_VERSION, 23);
    assert_eq!(crate::storage::LIBRARY_SCHEMA, 23);
    assert_eq!(crate::storage::FOLDER_HEADER_SCHEMA, 22);
    assert_eq!(crate::storage::FOLDER_CONTENT_SCHEMA, 21);
    hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    let configured = drive.join("ponte-sync.ponte");
    let files = vec![configured.display().to_string()];
    let sync = |store: &mut Store| {
        let cfg = store.load_intranet_config().unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap()
    };
    let mut a = Store::open(&db_in(&dir.path().join("a"))).unwrap();
    a.save_intranet_config(&folder_config("Casa", files.clone()))
        .unwrap();
    a.import_capture(&capture("SEFAZ-PRO-2026/00501", "Um."))
        .unwrap();
    assert!(sync(&mut a).created, "a pasta nasce no destino 3");
    let nine = drive.join("ponte-sync-g3.ponte");
    let header = crate::sharedfolder::read_header(&nine).unwrap().unwrap();
    assert_eq!(header.format, crate::sharedfolder::FORMAT_9);
    assert_eq!((header.level, header.destino), (3, 3));
    assert_eq!(header.schema_version, 23, "esquema 23 no cabeçalho");
    let Some(crate::sharedfolder::Found::Copy(copy)) =
        crate::sharedfolder::read_any(&nine, KEY).unwrap()
    else {
        panic!("a cópia do formato 9");
    };
    assert_eq!(
        copy.payload.snapshot.schema_version, 23,
        "esquema 23 no conteúdo"
    );
    // Another computer takes that 9/3 as its base.
    let mut b = Store::open(&db_in(&dir.path().join("b"))).unwrap();
    b.save_intranet_config(&folder_config("Trabalho", files))
        .unwrap();
    sync(&mut b);
    sync(&mut b);
    assert_eq!(b.list_documents("").unwrap().len(), 1);
    // Only the destination 3 and the stubs of the two old names.
    let mut names: Vec<String> = std::fs::read_dir(&drive)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "ponte-sync-formato9.ponte",
            "ponte-sync-g3.ponte",
            "ponte-sync.ponte"
        ],
        "{names:?}"
    );
    // The main computer serves a client of level 3 the content at 23.
    let host_db = db_in(&dir.path().join("host"));
    let mut host = Store::open(&host_db).unwrap();
    host.import_capture(&capture("SEFAZ-PRO-2026/00507", "Principal."))
        .unwrap();
    host.save_intranet_config(&IntranetConfig {
        mode: IntranetMode::Host,
        member_name: "Principal".into(),
        cabinet_token: TOKEN.into(),
        ..IntranetConfig::default()
    })
    .unwrap();
    drop(host);
    let body = serde_json::to_vec(&RpcRequest::V2 {
        level: crate::sharedfolder::LEVEL,
        request: Box::new(RpcRequest::Sync {
            since_revision: None,
            known_epoch: String::new(),
        }),
    })
    .unwrap();
    let (status, answer) = crate::intranet::answer_rpc(&host_db, TOKEN, &body);
    assert_eq!(status, 200);
    let RpcResponse::Snapshot(snapshot) = answer else {
        panic!("o retrato do principal")
    };
    assert_eq!(snapshot.schema_version, 23);
    hooks::PROMOTION.with(|c| c.set(false));
}

/// V4: moving an item to the Lixeira in a library of 23 works for each of
/// the four kinds; the rows of the migration keep the passage of legacy of
/// their own row, and each new move writes a passage of its own (F6a, RF9).
/// Red on `aee2c5c`: no column `passage`; with the column and nothing else,
/// "NOT NULL constraint failed: trash.passage".
#[test]
fn n3a_move_to_trash_still_works_after_23() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    drop(Store::open(&path).unwrap());
    let rows = trash_rows(&path);
    assert_eq!(rows.len(), 4);
    // Four more, now in a library of 23.
    let mut store = Store::open(&path).unwrap();
    use crate::trash::{Kind, Target};
    let document = store
        .import_capture(&capture("SEFAZ-PRO-2026/00509", "Nove."))
        .unwrap();
    store
        .import_capture(&capture("SEFAZ-PRO-2026/00509", "Nove, versão nova."))
        .unwrap();
    let attachment = store
        .add_attachment(
            crate::attachments::Owner::Document(document.document_id),
            "novo.txt",
            "",
            b"novo anexo",
        )
        .unwrap();
    let triage = Store::triage_task_in(&store.conn, document.document_id)
        .unwrap()
        .expect("tarefa de triagem");
    for target in [
        Target {
            kind: Kind::Capture,
            id: document.capture_id,
        },
        Target {
            kind: Kind::Attachment,
            id: attachment,
        },
        Target {
            kind: Kind::Task,
            id: triage,
        },
        Target {
            kind: Kind::Document,
            id: document.document_id,
        },
    ] {
        store.trash_item(target).unwrap();
    }
    drop(store);
    let all = trash_rows(&path);
    assert_eq!(all.len(), 8);
    let found = passages(&path);
    let mut fresh = std::collections::BTreeSet::new();
    for (kind, item, _, at) in &all {
        let passage = &found[&(kind.clone(), *item)];
        if rows.iter().any(|r| r.0 == *kind && r.1 == *item) {
            assert_eq!(
                *passage,
                crate::storage::legacy_passage(kind, &ident_of(&path, kind, *item), at),
                "{kind} {item}"
            );
        } else {
            assert!(
                passage.len() == 32 && passage.chars().all(|c| c.is_ascii_hexdigit()),
                "{kind} {item}: {passage}"
            );
            fresh.insert(passage.clone());
        }
    }
    assert_eq!(fresh.len(), 4, "one passage per move");
}

/// V4, m1: a snapshot of format 9/2 with the Lixeira, applied in a library
/// of 23, gives each row the passage of legacy, the one the migration gives
/// the same row. The row of A carries the passage of legacy, as a move made
/// before 0.54 left it (since F6a a move writes a uuid of its own).
#[test]
fn n3a_applied_snapshot_trash_row_gets_legacy_passage() {
    hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    let files = vec![drive.join("ponte-sync.ponte").display().to_string()];
    let sync = |store: &mut Store| {
        let cfg = store.load_intranet_config().unwrap();
        store
            .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
            .unwrap()
    };
    let a_path = db_in(&dir.path().join("a"));
    let mut a = Store::open(&a_path).unwrap();
    a.save_intranet_config(&folder_config("Casa", files.clone()))
        .unwrap();
    let doc = a
        .import_capture(&capture("SEFAZ-PRO-2026/00501", "Um."))
        .unwrap();
    a.import_capture(&capture("SEFAZ-PRO-2026/00502", "Dois."))
        .unwrap();
    a.trash_item(crate::trash::Target {
        kind: crate::trash::Kind::Document,
        id: doc.document_id,
    })
    .unwrap();
    let at: String = a
        .conn
        .query_row(
            "SELECT deleted_at FROM trash WHERE kind='document' AND item_id=?1",
            [doc.document_id],
            |r| r.get(0),
        )
        .unwrap();
    let ident = crate::idents::ident_of(&a.conn, "document", doc.document_id)
        .unwrap()
        .unwrap();
    a.conn
        .execute(
            "UPDATE trash SET passage=?1 WHERE kind='document' AND item_id=?2",
            rusqlite::params![
                crate::storage::legacy_passage("document", &ident, &at),
                doc.document_id
            ],
        )
        .unwrap();
    sync(&mut a);
    sync(&mut a);
    let b_path = db_in(&dir.path().join("b"));
    let mut b = Store::open(&b_path).unwrap();
    b.save_intranet_config(&folder_config("Trabalho", files))
        .unwrap();
    sync(&mut b);
    sync(&mut b);
    drop(b);
    let rows = trash_rows(&b_path);
    assert!(!rows.is_empty(), "o retrato levou a Lixeira");
    let adopted = passages(&b_path);
    for (kind, item, _, at) in &rows {
        assert_eq!(
            adopted[&(kind.clone(), *item)],
            crate::storage::legacy_passage(kind, &ident_of(&b_path, kind, *item), at),
            "{kind} {item}"
        );
    }
    // The migration of the same rows gives the same passages.
    test_support::downgrade_to_22(&b_path).unwrap();
    drop(Store::open(&b_path).unwrap());
    assert_eq!(passages(&b_path), adopted);
    hooks::PROMOTION.with(|c| c.set(false));
}

/// V4, V9: with the library in consult mode every entry that writes
/// refuses before it touches the folder or the team: the exchange with the
/// folder reads and writes nothing, the main computer answers 503 to each
/// request of the protocol, the host of the browser answers
/// `library_unavailable`.
#[test]
fn n3a_every_writing_entry_refuses_in_consult() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    let document = library(&path, 22);
    // The library is also the main computer's.
    {
        let mut store = Store::open(&path).unwrap();
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.mode = IntranetMode::Host;
        cfg.cabinet_token = TOKEN.into();
        store.save_intranet_config(&cfg).unwrap();
        drop(store);
        test_support::downgrade_to_22(&path).unwrap();
    }
    let drive = path.parent().unwrap().join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    let queued = outbox_len(&path);
    fail_the_migration();
    let mut store = Store::open(&path).unwrap();
    clear_the_hooks();
    assert!(store.consulta().is_some(), "aberto só para consulta");
    // The exchange with the folder: nothing is listed, read or written.
    let cfg = folder_config(
        "Casa",
        vec![drive.join("ponte-sync.ponte").display().to_string()],
    );
    let error = store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap_err();
    assert!(format!("{error:#}").contains(CONSULT), "{error:#}");
    assert_eq!(std::fs::read_dir(&drive).unwrap().count(), 0, "a pasta");
    // The browser host.
    let request = serde_json::json!({
        "protocol_version": 1,
        "action": "import_capture",
        "capture": capture("SEFAZ-PRO-2026/00599", "Do navegador."),
    });
    let (answer, opened) =
        crate::native::handle_request(&serde_json::to_vec(&request).unwrap(), &mut store);
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "library_unavailable", "{answer}");
    assert!(answer["error"]["message"]
        .as_str()
        .unwrap()
        .contains(CONSULT));
    assert_eq!(opened, None);
    drop(store);
    // The main computer: every request of the protocol V2 gets 503.
    let level = crate::sharedfolder::LEVEL;
    let v2 = |request: RpcRequest| {
        serde_json::to_vec(&RpcRequest::V2 {
            level,
            request: Box::new(request),
        })
        .unwrap()
    };
    fail_the_migration();
    for request in [
        RpcRequest::Sync {
            since_revision: None,
            known_epoch: String::new(),
        },
        RpcRequest::Mutate {
            actor: "Casa".into(),
            mutation: crate::intranet::IntranetMutation::SaveNote {
                document_id: document,
                note: "nota".into(),
                expected_version: None,
            },
            client_schema: crate::storage::FOLDER_CONTENT_SCHEMA,
            expected_generation: String::new(),
            mutation_uid: "uid-de-teste".into(),
            idents: Vec::new(),
            refs: None,
            leaves: None,
            frame: None,
        },
        RpcRequest::ReceiptOf {
            mutation_uid: "uid-de-teste".into(),
            idents: Vec::new(),
        },
    ] {
        let (status, answer) = crate::intranet::answer_rpc(&path, TOKEN, &v2(request));
        let RpcResponse::Error { message } = answer else {
            panic!("503 com a frase, não {answer:?}")
        };
        assert_eq!(status, 503, "{message}");
        assert!(message.contains(CONSULT), "{message}");
        // Each request opened the library anew: the fault is armed again.
        fail_the_migration();
    }
    clear_the_hooks();
    assert_eq!(version(&path), 22);
    assert_eq!(outbox_len(&path), queued, "nada mudou na fila");
}

/// N3a2, review: the phone is never sent to what it does not have, and an
/// update another process did is not waited for.
#[test]
fn n3a2_phone_words_and_update_done_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let mut held = None;
    for _ in 0..2 {
        fail_the_migration();
        held = Some(Store::open(&path).unwrap());
        clear_the_hooks();
    }
    let mut held = held.unwrap();
    assert_eq!(held.consulta().unwrap().failures, 2);
    let words = held.phone_consult_notice().unwrap();
    assert!(words.contains("falhou de novo"), "{words}");
    for absent in ["export-state", "Exportar", "cópia conferida"] {
        assert!(!words.contains(absent), "{words}");
    }
    assert!(!held.retry_if_due(), "dentro do minuto não tenta");
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
    assert!(
        held.retry_if_due(),
        "já atualizado por outro: reabre na hora"
    );
}
