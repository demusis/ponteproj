//! A folder of format 8 (the old exchange, before the promotion): what a
//! second exchange without any change does to the identities of this
//! library, to what the report counts as received and to the list of recent
//! arrivals (P6a).

use crate::intranet::{FolderSyncReport, IntranetConfig, IntranetMode};
use crate::storage::Store;
use std::collections::BTreeMap;
use std::path::Path;

const KEY: &str = "senha-de-teste-123";

fn config(member: &str, file: &Path) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: vec![file.display().to_string()],
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn sync(store: &mut Store) -> FolderSyncReport {
    let cfg = store.load_intranet_config().unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap()
}

/// Two libraries on one folder of format 8 (no promotion), with a document
/// and a task, both already in step with the copy.
fn pair() -> (tempfile::TempDir, Store, Store) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Drive");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("ponte-sync.ponte");
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&config("Servidor A", &file))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    let mut task = crate::tasks::Task::standalone();
    task.title = "Tarefa de exemplo".into();
    a.save_task(&task).unwrap();
    sync(&mut a);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&config("Servidor B", &file))
        .unwrap();
    sync(&mut b);
    sync(&mut a);
    sync(&mut b);
    (dir, a, b)
}

fn idents(store: &Store) -> BTreeMap<(String, i64), String> {
    store
        .conn
        .prepare("SELECT kind,row_id,ident FROM item_ident")
        .unwrap()
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// The identity of each row of a library stays as it was through an
/// exchange that changes nothing, on the library that only adopts.
#[test]
fn ident8_an_exchange_without_changes_keeps_the_identities() {
    let (_dir, mut a, mut b) = pair();
    let (before_a, before_b) = (idents(&a), idents(&b));
    assert!(!before_b.is_empty());
    sync(&mut a);
    sync(&mut b);
    assert_eq!(idents(&a), before_a, "A");
    assert_eq!(idents(&b), before_b, "B");
}

/// An exchange that changes nothing receives nothing.
#[test]
fn ident8_an_exchange_without_changes_receives_nothing() {
    let (_dir, mut a, mut b) = pair();
    let ra = sync(&mut a);
    let rb = sync(&mut b);
    assert_eq!(
        (ra.imported_new, ra.imported_changed),
        (0, 0),
        "A: {}",
        ra.summary()
    );
    assert_eq!(
        (rb.imported_new, rb.imported_changed),
        (0, 0),
        "B: {}",
        rb.summary()
    );
}

/// P6a: an exchange that changes nothing adds no row to the list of recent
/// arrivals.
#[test]
fn ident8_an_exchange_without_changes_lists_no_arrival() {
    let (_dir, mut a, mut b) = pair();
    let before = (
        a.recent_arrivals(2000).unwrap().len(),
        b.recent_arrivals(2000).unwrap().len(),
    );
    let ra = sync(&mut a);
    let rb = sync(&mut b);
    assert_eq!((ra.arrivals, rb.arrivals), (0, 0));
    assert_eq!(
        (
            a.recent_arrivals(2000).unwrap().len(),
            b.recent_arrivals(2000).unwrap().len()
        ),
        before
    );
}

/// A brings one new task: what B already had.
fn one_new_task(a: &mut Store) {
    let mut task = crate::tasks::Task::standalone();
    task.title = "Tarefa nova de A".into();
    a.save_task(&task).unwrap();
}

/// DEFECT kept for the record (not fixed here, see F3.0b and F2b): the rows
/// both libraries already had keep their identities through an exchange
/// that brings one new task. In a folder of format 8 every adoption deletes
/// and inserts every row again, the insert triggers of `item_ident` draw a
/// new random identity for each, and `idents::adopt_triples` puts nothing
/// back because the copy carries none. FAILS when run with `--ignored`.
#[test]
#[ignore = "formato 8: cada adoção sorteia identidades novas (até a promoção)"]
fn ident8_one_change_keeps_the_other_identities() {
    let (_dir, mut a, mut b) = pair();
    let (before_a, before_b) = (idents(&a), idents(&b));
    one_new_task(&mut a);
    sync(&mut a);
    sync(&mut b);
    let changed = |before: &BTreeMap<(String, i64), String>,
                   now: BTreeMap<(String, i64), String>| {
        before
            .iter()
            .filter(|(k, v)| now.get(*k) != Some(*v))
            .map(|(k, v)| format!("{k:?}: {v} -> {:?}", now.get(k)))
            .collect::<Vec<_>>()
    };
    assert_eq!(changed(&before_a, idents(&a)), Vec::<String>::new(), "A");
    assert_eq!(changed(&before_b, idents(&b)), Vec::<String>::new(), "B");
}

/// The report of an exchange that brings one new task: A, which made it,
/// receives nothing; B receives exactly that task. The identities drawn
/// again by the adoption (see above) do not make every item "new".
#[test]
fn ident8_one_change_is_all_that_is_received() {
    let (_dir, mut a, mut b) = pair();
    one_new_task(&mut a);
    let ra = sync(&mut a);
    let rb = sync(&mut b);
    assert_eq!(
        (ra.imported_new, ra.imported_changed),
        (0, 0),
        "A: {}",
        ra.summary()
    );
    assert_eq!(
        (rb.imported_new, rb.imported_changed),
        (1, 0),
        "B: {}",
        rb.summary()
    );
}
