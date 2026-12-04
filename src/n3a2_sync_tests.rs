//! N3a2: the synchronization worker of the window keeps its library open for
//! ever; opened for consulting, it opens it again (tests only; a child of
//! `intranet`, whose worker is private).
#![allow(clippy::all)]

use super::{SyncRequest, SyncWorker};
use crate::n3a_tests::{db_in, library, version, KEY};
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

fn exchange(worker: &SyncWorker) -> Result<String, String> {
    worker
        .requests
        .send(SyncRequest {
            force_full: false,
            manual: true,
            folder_key: Some(KEY.into()),
            allow_replace: false,
            accept_bad_copy: false,
            rotation: None,
        })
        .unwrap();
    let outcome = worker
        .outcomes
        .recv_timeout(Duration::from_secs(120))
        .expect("o trabalhador responde");
    outcome.result.map(|done| done.summary)
}

fn drive_of(db: &Path) -> std::path::PathBuf {
    let drive = db.parent().unwrap().join("Drive");
    std::fs::create_dir_all(&drive).unwrap();
    drive
}

/// The worker opened while another opening held the lock: the next request
/// after the lock is free opens again, updates and synchronizes. A cause that
/// is not the lock is tried again at once when the window asks for it.
#[test]
fn n3a2_sync_worker_reopens_after_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let drive = drive_of(&path);
    let worker = SyncWorker::start(path.clone(), None).unwrap();
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let refused = exchange(&worker).unwrap_err();
    assert!(refused.contains("só para consulta"), "{refused}");
    assert_eq!(std::fs::read_dir(&drive).unwrap().count(), 0);
    drop(holder);
    exchange(&worker).expect("reabre, atualiza e sincroniza");
    assert_eq!(version(&path), 23);
    assert!(drive.join("ponte-sync.ponte").is_file());
    drop(worker);

    // A cause that is not the lock (the copy cannot be made): the worker
    // waits its minute, unless the window asks it to open again.
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let drive = drive_of(&path);
    let backups = dir.path().join("backups");
    let _ = std::fs::remove_dir_all(&backups);
    std::fs::write(&backups, b"no lugar da pasta").unwrap();
    let worker = SyncWorker::start(path.clone(), None).unwrap();
    assert!(exchange(&worker).is_err());
    std::fs::remove_file(&backups).unwrap();
    let refused = exchange(&worker).unwrap_err();
    assert!(refused.contains("só para consulta"), "{refused}");
    assert_eq!(version(&path), 22);
    worker.reopen();
    exchange(&worker).expect("o pedido da janela reabre");
    assert_eq!(version(&path), 23);
    assert!(drive.join("ponte-sync.ponte").is_file());
}
