//! A clock behind: an edit of a manual record made on a device whose clock
//! is behind the moment of the version it edits (the same device with its
//! clock set back, another device sharing the folder, or a client of a
//! main computer) becomes the record's current version, the same on every
//! device (tests only).
//!
//! The clock of a device cannot be moved in a test; the record is created
//! instead as a device whose clock is ten minutes ahead creates it (or this
//! device before its clock was set back). The edit made now is then made
//! by a clock behind the version it edits.
#![allow(clippy::all)]

use crate::intranet::{IntranetConfig, IntranetMode};
use crate::manual::ManualFields;
use crate::storage::Store;

const KEY: &str = "senha-de-teste-123";

fn fields(title: &str) -> ManualFields {
    ManualFields {
        kind: "ligacao".into(),
        title: title.into(),
        origin: "Gabinete".into(),
        document_date: String::new(),
        text: format!("Texto: {title}"),
    }
}

fn ahead(minutes: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::minutes(minutes))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn doc_by_number(store: &Store, number: &str) -> i64 {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.document_number == number)
        .unwrap_or_else(|| panic!("sem {number}"))
        .id
}

fn title_of(store: &Store, number: &str) -> String {
    store
        .load_document(doc_by_number(store, number))
        .unwrap()
        .capture
        .title
}

fn versions_of(store: &Store, number: &str) -> Vec<String> {
    store
        .capture_versions(doc_by_number(store, number))
        .unwrap()
        .into_iter()
        .map(|v| v.capture.title)
        .collect()
}

/// Creates the record as a device whose clock is `minutes` ahead of now
/// does (what `Store::create_manual_document` sends, stamped by that clock).
fn create_ahead(store: &mut Store, title: &str, minutes: i64) -> (i64, String) {
    let actor = store.active_actor();
    let mut capture = fields(title).capture(crate::model::MANUAL_PENDING, &actor);
    capture.captured_at = ahead(minutes);
    let id = store.import_capture(&capture).unwrap().document_id;
    let number = store.load_document(id).unwrap().capture.document_number;
    (id, number)
}

fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn sync(store: &mut Store) -> crate::intranet::FolderSyncReport {
    let cfg = store.load_intranet_config().unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap()
}

/// Two computers sharing one folder, in sync.
struct Pair {
    _dir: tempfile::TempDir,
    a: Store,
    b: Store,
}

fn pair() -> Pair {
    let dir = tempfile::tempdir().unwrap();
    let drive = dir.path().join("Drive").join("ponte-sync.ponte");
    std::fs::create_dir_all(drive.parent().unwrap()).unwrap();
    let files = vec![drive.display().to_string()];
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Casa", files.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Trabalho", files))
        .unwrap();
    sync(&mut b);
    Pair { _dir: dir, a, b }
}

/// A main computer and a client, on a private port.
struct Team {
    _dir: tempfile::TempDir,
    host: Store,
    client: Store,
    db: std::path::PathBuf,
    token: String,
    server: Option<crate::intranet::HostServer>,
}

impl Team {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("host.sqlite3");
        let token = crate::intranet::generate_token();
        let mut host = Store::open(&db).unwrap();
        host.save_intranet_config(&IntranetConfig {
            mode: IntranetMode::Host,
            member_name: "ANFITRIAO".into(),
            bind_addr: "127.0.0.1:0".into(),
            host_url: "http://127.0.0.1:7878".into(),
            cabinet_token: token.clone(),
            ..IntranetConfig::default()
        })
        .unwrap();
        host.import_capture(&crate::model::sample_capture())
            .unwrap();
        let mut client = Store::open(&dir.path().join("client.sqlite3")).unwrap();
        client
            .save_intranet_config(&IntranetConfig {
                mode: IntranetMode::Client,
                member_name: "SERVIDOR-A".into(),
                host_url: "http://127.0.0.1:1".into(),
                cabinet_token: token.clone(),
                ..IntranetConfig::default()
            })
            .unwrap();
        let mut team = Self {
            _dir: dir,
            host,
            client,
            db,
            token,
            server: None,
        };
        team.online();
        team.client.sync_from_host(false).unwrap();
        team
    }

    fn online(&mut self) {
        self.offline();
        let server = crate::intranet::HostServer::start(self.db.clone(), "127.0.0.1:0").unwrap();
        let mut cfg = self.client.load_intranet_config().unwrap();
        cfg.host_url = format!("http://{}", server.local_addr());
        cfg.cabinet_token = self.token.clone();
        self.client.save_intranet_config(&cfg).unwrap();
        self.server = Some(server);
    }

    fn offline(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
        let mut cfg = self.client.load_intranet_config().unwrap();
        cfg.host_url = "http://127.0.0.1:1".into();
        self.client.save_intranet_config(&cfg).unwrap();
    }
}

impl Drop for Team {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }
}

/// (a) The same device, its clock set back after the record was written:
/// the edit saved is the record's current version.
#[test]
fn an_edit_on_this_device_with_its_clock_set_back_is_the_current_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    let (id, number) = create_ahead(&mut store, "Original", 10);
    let receipt = store
        .update_manual_document(id, &fields("Editado com o relógio atrasado"))
        .unwrap();
    eprintln!(
        "RELOGIO (a) outcome={:?} current={:?} versions={:?}",
        receipt.effective_outcome(),
        title_of(&store, &number),
        versions_of(&store, &number)
    );
    assert_eq!(title_of(&store, &number), "Editado com o relógio atrasado");
    // A second edit, still behind the first version's moment, follows it.
    store
        .update_manual_document(id, &fields("Editado de novo"))
        .unwrap();
    assert_eq!(title_of(&store, &number), "Editado de novo");
}

/// (b) Shared folder: A writes the record (its clock ahead of B's), B
/// edits it with its clock behind; after the exchanges both devices show
/// B's edit.
#[test]
fn an_edit_from_a_device_behind_through_the_shared_folder_is_current_on_both() {
    let mut p = pair();
    let (_, number) = create_ahead(&mut p.a, "Original", 10);
    sync(&mut p.a);
    sync(&mut p.b);
    let on_b = doc_by_number(&p.b, &number);
    p.b.update_manual_document(on_b, &fields("Editado em B, atrasado"))
        .unwrap();
    let b_before = title_of(&p.b, &number);
    sync(&mut p.b);
    sync(&mut p.a);
    sync(&mut p.b);
    eprintln!(
        "RELOGIO (b) folder: B right after saving={b_before:?} A={:?} B={:?} versions A={:?}",
        title_of(&p.a, &number),
        title_of(&p.b, &number),
        versions_of(&p.a, &number)
    );
    for (who, store) in [("A", &p.a), ("B", &p.b)] {
        assert_eq!(title_of(store, &number), "Editado em B, atrasado", "{who}");
    }
}

/// (b) Shared folder, the other way: the device behind is the one that
/// wrote the record, and its own edit made after its clock was set back
/// reaches the other device as the current version.
#[test]
fn an_edit_with_the_clock_set_back_reaches_the_other_device_as_current() {
    let mut p = pair();
    let (id, number) = create_ahead(&mut p.a, "Original", 10);
    sync(&mut p.a);
    sync(&mut p.b);
    p.a.update_manual_document(id, &fields("Editado em A, atrasado"))
        .unwrap();
    sync(&mut p.a);
    sync(&mut p.b);
    for (who, store) in [("A", &p.a), ("B", &p.b)] {
        assert_eq!(title_of(store, &number), "Editado em A, atrasado", "{who}");
    }
}

/// Two devices behind the record's moment edit it without seeing each
/// other's edit: both edits take that moment, and both devices end on the
/// same current version (the one the exchanges stored last).
#[test]
fn two_edits_behind_made_apart_end_on_the_same_current_version() {
    let mut p = pair();
    let (id, number) = create_ahead(&mut p.a, "Original", 10);
    sync(&mut p.a);
    sync(&mut p.b);
    let on_b = doc_by_number(&p.b, &number);
    p.a.update_manual_document(id, &fields("Editado em A"))
        .unwrap();
    p.b.update_manual_document(on_b, &fields("Editado em B"))
        .unwrap();
    sync(&mut p.a);
    sync(&mut p.b);
    sync(&mut p.a);
    let (a, b) = (title_of(&p.a, &number), title_of(&p.b, &number));
    eprintln!("RELOGIO apart: A={a:?} B={b:?}");
    assert_eq!(a, b);
    assert_ne!(a, "Original");
}

/// (b) Connected mode, online: the client's clock is behind the main
/// computer's; its edit is the current version on both.
#[test]
fn an_edit_from_a_client_behind_the_main_computer_online_is_current_on_both() {
    let mut t = Team::new();
    let (_, number) = create_ahead(&mut t.host, "Original", 10);
    t.client.sync_from_host(false).unwrap();
    let on_client = doc_by_number(&t.client, &number);
    t.client
        .update_manual_document(on_client, &fields("Editado no cliente, atrasado"))
        .unwrap();
    t.client.sync_from_host(false).unwrap();
    eprintln!(
        "RELOGIO (b) host online: host={:?} client={:?} versions host={:?}",
        title_of(&t.host, &number),
        title_of(&t.client, &number),
        versions_of(&t.host, &number)
    );
    for (who, store) in [("principal", &t.host), ("cliente", &t.client)] {
        assert_eq!(
            title_of(store, &number),
            "Editado no cliente, atrasado",
            "{who}"
        );
    }
}

/// (b) Connected mode, the edit queued while the main computer was out of
/// reach and sent when it came back.
#[test]
fn an_edit_queued_by_a_client_behind_the_main_computer_is_current_on_both() {
    let mut t = Team::new();
    let (_, number) = create_ahead(&mut t.host, "Original", 10);
    t.client.sync_from_host(false).unwrap();
    t.offline();
    let on_client = doc_by_number(&t.client, &number);
    t.client
        .update_manual_document(on_client, &fields("Editado no cliente, sem rede"))
        .unwrap();
    let client_before = title_of(&t.client, &number);
    t.online();
    t.client.sync_from_host(false).unwrap();
    eprintln!(
        "RELOGIO (b) host queued: client right after saving={client_before:?} host={:?} client={:?}",
        title_of(&t.host, &number),
        title_of(&t.client, &number)
    );
    for (who, store) in [("principal", &t.host), ("cliente", &t.client)] {
        assert_eq!(
            title_of(store, &number),
            "Editado no cliente, sem rede",
            "{who}"
        );
    }
}

/// Analyses go by the moment each was made, which the device that made it
/// stamps: one made later on a device whose clock is behind the moment of
/// the current one. Characterization: prints which one is shown.
#[test]
fn characterize_an_analysis_made_on_a_device_behind() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    let receipt = store
        .import_capture(&crate::model::sample_capture())
        .unwrap();
    let analysis = |summary: &str, at: String| crate::model::Analysis {
        capture_id: receipt.capture_id,
        summary: summary.into(),
        reason: "r".into(),
        model: "modelo-de-teste".into(),
        created_at: at,
        priority: "normal".into(),
        ..Default::default()
    };
    store
        .save_analysis(
            receipt.document_id,
            &analysis("Análise do computador adiantado", ahead(10)),
        )
        .unwrap();
    store
        .save_analysis(
            receipt.document_id,
            &analysis(
                "Análise feita depois, relógio atrasado",
                chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        )
        .unwrap();
    let shown = store
        .load_document(receipt.document_id)
        .unwrap()
        .analysis
        .map(|a| a.summary);
    eprintln!("RELOGIO analysis shown: {shown:?}");
}
