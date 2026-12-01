//! N3a, revisão independente (`revisao-n3a.md`): um teste por achado.
//! Os achados 4 e 5 (janela) estão em `app.rs`, o 9 (celular) em
//! `mobile/rust/src/lib.rs`.
#![allow(clippy::all)]

use crate::idents::{hooks, test_support};
use crate::intranet::{IntranetConfig, IntranetMode};
use crate::n3a_tests::{
    capture, clear_the_hooks, copies, db_in, dump_all, fail_the_migration, library, raw_as,
    schema_rows, table_names, version, CONSULT, GUARD_MESSAGE,
};
use crate::storage::Store;
use rusqlite::Connection;
use std::path::Path;

fn idents_of(path: &Path) -> Vec<(String, i64, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT kind,row_id,ident FROM item_ident ORDER BY kind,row_id")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    rows
}

/// Achado 1 (HIGH). A opens a library of 20, fails its update and is about to
/// stamp 21 over what it read; B, meanwhile, migrates it to 23. The stamp
/// never goes down: the library stays at 23 and no identity is drawn again.
#[test]
fn n3ar_stamp_never_goes_down_when_another_opening_migrates_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    test_support::downgrade_to_21(&path).unwrap();
    raw_as(&path, 99)
        .execute_batch("PRAGMA user_version=20;")
        .unwrap();
    assert_eq!(version(&path), 20);
    let seen: std::rc::Rc<std::cell::RefCell<Vec<(String, i64, String)>>> = Default::default();
    let keep = seen.clone();
    let db = path.clone();
    hooks::BEFORE_STAMP.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            drop(Store::open(&db).unwrap());
            *keep.borrow_mut() = idents_of(&db);
        }));
    });
    fail_the_migration();
    let a = Store::open(&path).expect("A abre, em consulta");
    clear_the_hooks();
    hooks::BEFORE_STAMP.with(|h| h.borrow_mut().take());
    drop(a);
    assert!(
        !seen.borrow().is_empty(),
        "B migrou e sorteou as identidades"
    );
    assert_eq!(version(&path), 23, "o carimbo nunca desce");
    assert_eq!(idents_of(&path), *seen.borrow(), "nenhuma identidade nova");
    drop(Store::open(&path).unwrap());
    assert_eq!(idents_of(&path), *seen.borrow());
}

/// Achado 1 (defesa). Um carimbo que discorda do esquema físico já migrado
/// (aqui o 21 sobre tabelas do 23) nunca refaz as identidades: o acervo abre
/// só para consulta, com o carimbo como estava.
#[test]
fn n3ar_a_stamp_that_disagrees_with_the_tables_is_refused() {
    for stamp in [21, 22] {
        let dir = tempfile::tempdir().unwrap();
        let path = db_in(dir.path());
        library(&path, 22);
        drop(Store::open(&path).unwrap());
        assert_eq!(version(&path), 23);
        let idents = idents_of(&path);
        let rows = dump_all(&path);
        raw_as(&path, 99)
            .execute_batch(&format!("PRAGMA user_version={stamp};"))
            .unwrap();
        let mut store = Store::open(&path).expect("abre, só para consulta");
        assert!(store.consulta().is_some(), "carimbo {stamp}");
        let notice = store.take_upgrade_notice().unwrap();
        assert!(notice.contains("não confere"), "{notice}");
        drop(store);
        assert_eq!(version(&path), stamp, "o carimbo ficou como estava");
        assert_eq!(idents_of(&path), idents, "carimbo {stamp}: identidades");
        assert_eq!(dump_all(&path), rows, "carimbo {stamp}: nada mudou");
    }
}

/// Achado 2. Every table a command creates lazily exists, with its columns,
/// when the guards of 23 are written: a Ponte 0.53 that was already open
/// cannot create one afterwards and write to it.
#[test]
fn n3ar_lazy_tables_exist_and_are_fenced_after_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    // A library of 22 as the 0.53 leaves it: none of them yet.
    raw_as(&path, 99)
        .execute_batch(
            "DROP TABLE IF EXISTS plan_import_log; DROP TABLE IF EXISTS plan_revision_log;
             DROP TABLE IF EXISTS ident_meta; DROP TABLE IF EXISTS id_high;
             DROP TABLE IF EXISTS carry_log; DROP TABLE IF EXISTS ident_alias;
             DROP TABLE IF EXISTS gone_documents;",
        )
        .unwrap();
    let before = table_names(&path);
    assert!(!before.contains(&"plan_revision_log".to_owned()));
    drop(Store::open(&path).unwrap());
    let names = table_names(&path);
    let schema = schema_rows(&path);
    for table in [
        "plan_import_log",
        "plan_revision_log",
        "ident_meta",
        "id_high",
        "carry_log",
        "ident_alias",
        "gone_documents",
    ] {
        assert!(names.contains(&table.to_owned()), "{table} não existe");
        for operation in ["insert", "update", "delete"] {
            let guard = format!("ponte_guard_v23_{table}_{operation}");
            assert!(
                schema
                    .iter()
                    .any(|(kind, name, _)| kind == "trigger" && *name == guard),
                "sem {guard}"
            );
        }
    }
    // A 0.53 already open (it declares 22) reserves the receipt of a revision
    // after the update: refused.
    let old = raw_as(&path, 22);
    let error = old
        .execute(
            "INSERT INTO plan_revision_log(request_id,digest,created_at) VALUES('r','d','2026-12-01T00:00:00Z')",
            [],
        )
        .expect_err("a reserva da 0.53");
    assert!(error.to_string().contains(GUARD_MESSAGE), "{error}");
    let error = old
        .execute(
            "INSERT INTO plan_import_log(request_id,digest,created_at) VALUES('r','d','2026-12-01T00:00:00Z')",
            [],
        )
        .expect_err("a reserva do plano da 0.53");
    assert!(error.to_string().contains(GUARD_MESSAGE), "{error}");
}

/// Achado 3. The checked copy is of the exact state that is migrated: a
/// library created by this very opening is exempt only while it is proved
/// empty under the lock. Here another process migrated it, imported a
/// document and went back to 22 before the lock was taken.
#[test]
fn n3ar_copy_is_made_when_content_appeared_before_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    let db = path.clone();
    hooks::AFTER_ENSURE.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            {
                let mut other = Store::open(&db).unwrap();
                other
                    .import_capture(&capture("SEFAZ-PRO-2026/00700", "Chegou antes."))
                    .unwrap();
            }
            test_support::downgrade_to_22(&db).unwrap();
        }));
    });
    let store = Store::open(&path).unwrap();
    hooks::AFTER_ENSURE.with(|h| h.borrow_mut().take());
    assert!(store.consulta().is_none());
    drop(store);
    assert_eq!(version(&path), 23);
    let with_content: Vec<_> = copies(&path)
        .into_iter()
        .filter(|copy| {
            Connection::open(copy)
                .and_then(|c| {
                    c.query_row("SELECT count(*) FROM documents", [], |r| r.get::<_, i64>(0))
                })
                .is_ok_and(|n| n == 1)
        })
        .collect();
    assert_eq!(
        with_content.len(),
        1,
        "uma cópia do estado com o documento: {:?}",
        copies(&path)
    );
}

/// Achado 6. `--import-plan` and `--revise-plan` (real runs) refuse at their
/// entry when the library is open only for consulting, before anything is
/// synchronised or reserved; the simulation still works. A computer
/// connected to a main one does not open another connection (which would
/// update the library and send the queue).
#[test]
fn n3ar_import_and_revision_refuse_in_consult_before_syncing() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    {
        let mut store = Store::open(&path).unwrap();
        store
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "Casa".into(),
                host_url: "http://127.0.0.1:9".into(),
                cabinet_token: "chave-de-teste-123".into(),
                ..IntranetConfig::default()
            })
            .unwrap();
    }
    test_support::downgrade_to_22(&path).unwrap();
    fail_the_migration();
    let mut store = Store::open(&path).unwrap();
    clear_the_hooks();
    assert!(store.consulta().is_some());
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let plan = crate::plan_import::parse_plan(
        &std::fs::read(fixtures.join("import-plan-exemplo.json")).unwrap(),
    )
    .unwrap();
    let revision = crate::plan_revision::parse_revision(
        &std::fs::read(fixtures.join("revise-plan-exemplo.json")).unwrap(),
    )
    .unwrap();
    let error = store.import_plan(&plan, false).unwrap_err();
    assert!(format!("{error:#}").contains(CONSULT), "{error:#}");
    let error = store.revise_plan(&revision, false).unwrap_err();
    assert!(format!("{error:#}").contains(CONSULT), "{error:#}");
    assert_eq!(
        version(&path),
        22,
        "nenhuma outra conexão atualizou o acervo"
    );
    assert!(
        store.import_plan(&plan, true).is_ok(),
        "a simulação segue funcionando"
    );
}

/// Achado 7. The seeding of the numbers cannot fail for what schema 22
/// allows: a payload stored as TEXT (BLOB affinity keeps it), a row of the
/// Lixeira whose document is gone (a foreign key that was never enforced).
#[test]
fn n3ar_step_23_does_not_fail_on_text_payloads_or_dangling_trash() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    {
        let conn = raw_as(&path, 99);
        conn.execute(
            "INSERT INTO documents(identity_hash,latest_capture_id,last_seen_at) VALUES(x'0102',NULL,'2026-11-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let document = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO captures(document_id,content_hash,payload,created_at) VALUES(?1,x'0a0b','MANUAL-2026/0042','2026-11-01T00:00:00Z')",
            [document],
        )
        .unwrap();
        let capture = conn.last_insert_rowid();
        conn.execute(
            "UPDATE documents SET latest_capture_id=?1 WHERE id=?2",
            [capture, document],
        )
        .unwrap();
        let kind: String = conn
            .query_row(
                "SELECT typeof(payload) FROM captures WHERE id=?1",
                [capture],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kind, "text", "o conteúdo que o 22 admite");
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO trash(kind,item_id,document_id,deleted_at) VALUES('task',777,424242,'2026-11-02T00:00:00Z');",
        )
        .unwrap();
    }
    let rows = crate::n3a_tests::trash_rows(&path);
    let mut store = Store::open(&path).expect("abre");
    assert!(
        store.consulta().is_none(),
        "a atualização conclui: {:?}",
        store.take_upgrade_notice()
    );
    drop(store);
    assert_eq!(version(&path), 23);
    assert_eq!(
        crate::n3a_tests::trash_rows(&path).len(),
        rows.len(),
        "nenhuma linha da Lixeira se perde"
    );
}

/// Achado 8. The switch of the journal to WAL meets a reader that holds the
/// file (a library in rollback-journal mode): the opening goes to consult
/// mode, with the reason "trava", instead of ending in an error.
#[test]
fn n3ar_wal_switch_lock_opens_in_consult() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let mode: String = raw_as(&path, 99)
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode.to_lowercase(), "delete");
    let holder: std::rc::Rc<std::cell::RefCell<Option<Connection>>> = Default::default();
    let keep = holder.clone();
    let db = path.clone();
    hooks::OPEN_BUSY_MS.with(|h| h.set(Some(150)));
    hooks::BEFORE_JOURNAL.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let reader = Connection::open(&db).unwrap();
            reader
                .execute_batch("BEGIN; SELECT count(*) FROM documents;")
                .unwrap();
            *keep.borrow_mut() = Some(reader);
        }))
    });
    let opened = Store::open(&path);
    clear_the_hooks();
    let store = opened.expect("a abertura devolve Ok, em consulta");
    let consult = store.consulta().expect("em consulta");
    assert!(consult.lock, "{consult:?}");
    drop(store);
    drop(holder.borrow_mut().take());
    drop(Store::open(&path).unwrap());
    assert_eq!(version(&path), 23);
}

/// Achado 10. The Lixeira of 23 refuses the combinations of kind and uid
/// the contract forbids: a uid for the kinds by uid, none for the others.
#[test]
fn n3ar_trash_uid_must_match_the_kind() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    drop(Store::open(&path).unwrap());
    let conn = raw_as(&path, 23);
    let put = |kind: &str, uid: Option<&str>, item: i64| {
        conn.execute(
            "INSERT INTO trash(kind,item_id,document_id,deleted_at,uid,passage) VALUES(?1,?2,NULL,'2026-12-01T00:00:00Z',?3,'p')",
            rusqlite::params![kind, item, uid],
        )
    };
    assert!(put("project", Some("uid-1"), 1).is_ok());
    assert!(put("category", Some("uid-2"), 2).is_ok());
    assert!(put("resource_use", Some("uid-3"), 3).is_ok());
    assert!(put("task", None, 4).is_ok());
    assert!(put("saiop", None, 5).is_ok());
    assert!(put("project", None, 6).is_err(), "project sem uid");
    assert!(put("category", None, 7).is_err(), "category sem uid");
    assert!(
        put("resource_use", None, 8).is_err(),
        "resource_use sem uid"
    );
    assert!(
        put("document", Some("uid-4"), 9).is_err(),
        "document com uid"
    );
    assert!(
        put("attachment", Some("uid-5"), 10).is_err(),
        "attachment com uid"
    );
}
