//! N3a2 (`desenho-fechamento-v4.md` §1.6.1): the consult mode outside the
//! window. Whoever keeps a library open for long tries the update again
//! before a request that writes: at every request when the cause is the lock,
//! at most once a minute otherwise, and always when asked by hand.
#![allow(clippy::all)]

use crate::idents::hooks;
use crate::intranet::IntranetMode;
use crate::n3a_tests::{
    capture, clear_the_hooks, db_in, fail_the_migration, library, outbox_len, version, CONSULT,
};
use crate::storage::Store;
use rusqlite::Connection;
use std::cell::RefCell;
use std::net::TcpListener;
use std::rc::Rc;
use std::time::Duration;

/// What a refusal for the lock says besides the phrase of the notice.
const LOCKED: &str = "Outra janela do Ponte está atualizando o acervo";

fn import(store: &mut Store, number: &str) -> serde_json::Value {
    let request = serde_json::json!({
        "protocol_version": 1,
        "action": "import_capture",
        "capture": capture(number, "Do navegador."),
    });
    crate::native::handle_request(&serde_json::to_vec(&request).unwrap(), store).0
}

/// The host of the browser opened its library while another opening held the
/// lock: the first request that writes is refused in the words of the lock;
/// once it is free, the next one opens again, updates and stores.
#[test]
fn n3a_headless_host_retries_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let holder: Rc<RefCell<Option<Connection>>> = Default::default();
    let keep = holder.clone();
    let db = path.clone();
    hooks::OPEN_BUSY_MS.with(|h| h.set(Some(50)));
    hooks::BEFORE_OPEN_TX.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let other = Connection::open(&db).unwrap();
            other.execute_batch("BEGIN IMMEDIATE").unwrap();
            *keep.borrow_mut() = Some(other);
        }))
    });
    let mut store = Store::open(&path).unwrap();
    assert!(store.consulta().is_some_and(|c| c.lock));
    let answer = import(&mut store, "SEFAZ-PRO-2026/00611");
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["error"]["code"], "library_unavailable", "{answer}");
    let message = answer["error"]["message"].as_str().unwrap();
    assert!(message.contains(LOCKED), "{message}");
    assert!(message.contains(CONSULT), "{message}");
    assert_eq!(version(&path), 22);
    drop(holder.borrow_mut().take());
    let answer = import(&mut store, "SEFAZ-PRO-2026/00611");
    clear_the_hooks();
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(store.consulta().is_none());
    assert_eq!(version(&path), 23);
}

/// The main computer opened for consulting does not listen and saves no
/// configuration: it says why and tries again; once the cause is gone it
/// starts.
#[test]
fn n3a2_serve_waits_for_normal_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let bind = {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().to_string()
    };
    let saved = || {
        Store::open_read_only(&path)
            .unwrap()
            .load_intranet_config()
            .unwrap()
    };
    let before = saved();
    assert_ne!(before.mode, IntranetMode::Host);
    let queued = outbox_len(&path);
    fail_the_migration();
    let mut waits = Vec::new();
    let (server, config) = crate::intranet::start_serving(&path, Some(&bind), |reason| {
        waits.push(reason.to_owned());
        drop(TcpListener::bind(&bind).expect("ninguém escuta enquanto espera"));
        assert_eq!(saved().mode, before.mode, "a configuração não foi gravada");
        assert_eq!(version(&path), 22);
        if waits.len() < 2 {
            fail_the_migration();
        }
    })
    .unwrap();
    clear_the_hooks();
    assert_eq!(waits.len(), 2, "{waits:?}");
    assert!(waits[0].contains("falha injetada"), "{}", waits[0]);
    assert!(waits[0].contains("só para consulta"), "{}", waits[0]);
    assert_eq!(server.local_addr().to_string(), bind);
    assert_eq!(version(&path), 23);
    assert_eq!(saved().mode, IntranetMode::Host);
    assert_eq!(config.mode, IntranetMode::Host);
    assert!(!config.cabinet_token.is_empty());
    assert_eq!(outbox_len(&path), queued);
}

/// One try of the update, or none: the measure of free space armed for it
/// was taken or not.
fn tried(work: impl FnOnce()) -> bool {
    hooks::FREE_SPACE.with(|h| *h.borrow_mut() = Some(Ok(0)));
    work();
    hooks::FREE_SPACE.with(|h| h.borrow_mut().take()).is_none()
}

fn at(seconds: u64) {
    hooks::RETRY_CLOCK_AHEAD.with(|h| h.set(Duration::from_secs(seconds)));
}

/// With no room, the update is tried again at most once a minute in a
/// process, whoever asks (a library kept open or one opened for each
/// request), and always when asked by hand.
#[test]
fn n3a2_retry_rate_limited_for_space() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_in(dir.path());
    library(&path, 22);
    let mut store = None;
    assert!(tried(|| store = Some(Store::open(&path).unwrap())));
    let mut store = store.unwrap();
    let consult = store.consulta().expect("em consulta");
    assert!(
        !consult.lock && consult.reason.contains("falta espaço"),
        "{consult:?}"
    );
    // Ten requests in ten seconds, within the minute of the opening.
    for second in 0..10 {
        at(second);
        assert!(!tried(|| assert!(!store.retry_if_due())), "{second}");
    }
    // Ten requests in ten seconds, after it: one try.
    let mut tries = 0;
    for second in 0..10 {
        at(70 + second);
        tries += usize::from(tried(|| assert!(!store.retry_if_due())));
    }
    assert_eq!(tries, 1);
    // A library opened for each request (the main computer, the jobs of the
    // window) follows the same minute, and opens for consulting meanwhile.
    at(75);
    assert!(!tried(|| {
        let service = Store::open_service(&path).unwrap();
        let consult = service.consulta().expect("em consulta");
        assert!(consult.reason.contains("falta espaço"), "{consult:?}");
        assert!(service.refuse_in_consult().is_err());
    }));
    at(140);
    assert!(tried(|| drop(Store::open_service(&path).unwrap())));
    // By hand there is no wait.
    assert!(tried(|| store.retry_update(&path).unwrap()));
    assert!(store.consulta().is_some());
    assert_eq!(version(&path), 22);
    // Room again, a minute later: the next request updates.
    at(260);
    assert!(store.retry_if_due());
    assert!(store.consulta().is_none());
    assert_eq!(version(&path), 23);
    at(0);
}
