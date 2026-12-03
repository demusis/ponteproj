//! N3a1 (`desenho-fechamento-v4.md` §1.6): the temporary shadows of schema
//! 23, which let the reads of this version run over a library that is open
//! only to be looked at, on both connections (the window's and the
//! read-only one of the exports).
#![allow(clippy::all)]

use crate::consult_shadows::FORA_DA_CONSULTA;
use crate::n3a_tests::{clear_the_hooks, db_in, fail_the_migration, library, passages, version};
use crate::storage::Store;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The passages the update itself gives the Lixeira of the library at
/// `path`, read from an updated copy of it.
fn migrated_passages(path: &Path) -> BTreeMap<(String, i64), String> {
    let dir = tempfile::tempdir().unwrap();
    let copy = db_in(dir.path());
    std::fs::copy(path, &copy).unwrap();
    drop(Store::open(&copy).unwrap());
    passages(&copy)
}

fn shown_passages(conn: &Connection) -> BTreeMap<(String, i64), Option<String>> {
    let mut statement = conn
        .prepare("SELECT kind,item_id,passage FROM trash")
        .expect("a Lixeira se lê com a passagem");
    let rows = statement
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    rows
}

fn in_consult(path: &Path) -> Store {
    fail_the_migration();
    let store = Store::open(path).expect("abre em consulta");
    clear_the_hooks();
    assert!(store.consulta().is_some());
    store
}

/// Writes down every statement that is not a read, refused or not.
fn watch(conn: &mut Connection) -> Arc<Mutex<Vec<String>>> {
    let seen: Arc<Mutex<Vec<String>>> = Default::default();
    let keep = seen.clone();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| {
        if !matches!(
            ctx.action,
            AuthAction::Select
                | AuthAction::Read { .. }
                | AuthAction::Function { .. }
                | AuthAction::Pragma { .. }
                | AuthAction::Transaction { .. }
                | AuthAction::Savepoint { .. }
                | AuthAction::Recursive
        ) {
            keep.lock().unwrap().push(format!("{:?}", ctx.action));
        }
        Authorization::Allow
    }))
    .unwrap();
    seen
}

fn read_every_list(store: &Store) {
    let documents = store.list_documents("").expect("documentos");
    assert!(!documents.is_empty());
    for document in &documents {
        store.load_document(document.id).expect("ficha");
    }
    store.list_documents("Um").expect("busca");
    assert_eq!(store.trash_entries().expect("Lixeira").len(), 4);
    store.list_tasks().expect("tarefas");
    store.list_projects().expect("projetos");
    store.list_categories().expect("categorias");
    store.list_resources().expect("recursos");
    store.list_resource_uses().expect("usos");
    store.list_saiop_attendances().expect("atendimentos");
    store.list_saiop_batches().expect("lotes");
    store.list_templates().expect("modelos");
    store.list_blocks().expect("instruções");
    store.list_examples().expect("exemplos");
}

#[test]
fn n3a_consult_mode_opens_and_every_list_reads_on_a_22_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let expected = migrated_passages(&path);
    assert_eq!(expected.len(), 4);
    let mut store = in_consult(&path);
    let writes = watch(&mut store.conn);
    read_every_list(&store);
    let shown: BTreeMap<_, _> = shown_passages(&store.conn)
        .into_iter()
        .map(|(key, passage)| (key, passage.expect("passagem")))
        .collect();
    assert_eq!(shown, expected, "a mesma passagem da atualização");
    for table in ["manual_number_high", "purge_marks"] {
        let rows: i64 = store
            .conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .expect(table);
        assert_eq!(rows, 0);
    }
    assert_eq!(
        *writes.lock().unwrap(),
        Vec::<String>::new(),
        "nenhuma leitura de lista executa DDL ou DML"
    );
    assert_eq!(version(&path), 22);
}

/// A library left at 21 reads its lists too; the passage of its Lixeira
/// cannot be known before the identities exist.
#[test]
fn n3a1_lists_read_on_a_21_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 21);
    let store = in_consult(&path);
    read_every_list(&store);
    assert!(shown_passages(&store.conn)
        .values()
        .all(|passage| passage.as_deref() == Some("")));
}

/// Every table and column of a new library of 23 is seen on the connection,
/// or its table is declared out of the consult mode.
fn assert_covered(conn: &Connection, at: i64) {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    drop(Store::open(&path).unwrap());
    let fresh = Connection::open(&path).unwrap();
    let tables: Vec<String> = fresh
        .prepare(r"SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\_%' ESCAPE '\'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(tables.len() > 20);
    for table in tables {
        if at < 22 && FORA_DA_CONSULTA.contains(&table.as_str()) {
            continue;
        }
        let columns: Vec<String> = fresh
            .prepare("SELECT name FROM pragma_table_info(?1)")
            .unwrap()
            .query_map([&table], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let list: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
        conn.prepare(&format!(
            "SELECT {} FROM \"{table}\" LIMIT 1",
            list.join(",")
        ))
        .and_then(|mut s| s.query([])?.next().map(|_| ()))
        .unwrap_or_else(|e| panic!("{at}: {table}: {e}"));
    }
}

#[test]
fn n3a_consult_shadows_cover_schema_23() {
    for at in [22, 21] {
        let dir = tempfile::tempdir().unwrap();
        let path = db_in(dir.path());
        library(&path, at);
        let store = in_consult(&path);
        assert_covered(&store.conn, at);
        drop(store);
        assert_covered(&Store::open_read_only(&path).unwrap().conn, at);
        // The identities of 21 are not made up: the reads that need them ask
        // whether the library has them.
        assert_eq!(
            crate::idents::has_idents(&Store::open_read_only(&path).unwrap().conn).unwrap(),
            at >= 22
        );
    }
}

#[test]
fn n3a1_read_only_shadows_before_query_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let expected = migrated_passages(&path);
    let reader = Store::open_read_only(&path).unwrap();
    let query_only: i64 = reader
        .conn
        .pragma_query_value(None, "query_only", |r| r.get(0))
        .unwrap();
    assert_eq!(query_only, 1);
    let shown: BTreeMap<_, _> = shown_passages(&reader.conn)
        .into_iter()
        .map(|(key, passage)| (key, passage.expect("passagem")))
        .collect();
    assert_eq!(shown, expected);
    // Guard of the order: once `query_only` is on, no shadow can be made.
    assert!(reader
        .conn
        .execute_batch("CREATE TEMP TABLE sombra_tardia(x)")
        .is_err());
    assert_eq!(version(&path), 22);
}

/// Making the shadows builds a library in memory: it leaves nothing in the
/// working folder and takes none of the failure hooks of the caller.
#[test]
fn n3a1_shadows_take_nothing_from_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    fail_the_migration();
    let reader = Store::open_read_only(&path).unwrap();
    drop(reader);
    assert!(crate::idents::hooks::BEFORE_MIGRATION_COMMIT.with(|h| h.borrow().is_some()));
    clear_the_hooks();
    assert!(!Path::new(":memory:").exists());
}

/// RF20: shadows that fail never keep the library closed; and the failure is
/// not remembered.
#[test]
fn n3a1_failing_shadows_still_open_in_consult() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    fail_the_migration();
    crate::idents::hooks::BEFORE_SHADOWS.with(|h| {
        *h.borrow_mut() = Some(Box::new(|_: &Path| {
            anyhow::bail!("sombra injetada (teste)")
        }))
    });
    let mut store = Store::open(&path).expect("abre em consulta mesmo assim");
    clear_the_hooks();
    assert!(store.consulta().is_some());
    let notice = store.take_upgrade_notice().unwrap();
    assert!(notice.contains("sombra injetada"), "{notice}");
    store.list_documents("").expect("as listas de hoje abrem");
    drop(store);
    assert!(!shown_passages(&Store::open_read_only(&path).unwrap().conn).is_empty());
}

/// A new library in memory that cannot reach 23 is an error: never a consult
/// opening (which would ask for the shadows, and so for itself), and nothing
/// written in the working folder.
#[test]
fn n3a1_a_library_in_memory_is_whole_or_nothing() {
    let note = Path::new("falhas-da-atualizacao.json");
    let before = note.exists();
    fail_the_migration();
    let opened = Store::open_service(Path::new(":memory:"));
    clear_the_hooks();
    let error = opened.map(|_| ()).expect_err("não abre em consulta");
    assert!(format!("{error:#}").contains("falha injetada"), "{error:#}");
    assert_eq!(note.exists(), before);
}
