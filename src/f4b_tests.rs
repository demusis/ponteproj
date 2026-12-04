//! F4b (`desenho-fechamento-v4.md` §3.2, RF3, contrato C4): o número de quem
//! criou, quando está livre; um número manual nunca é dado de novo. A marca
//! d'água por série e ano, publicada no retrato (`manual_high`), é levada ao
//! máximo de todas as cópias lidas numa troca antes da primeira atribuição, e
//! o número pedido viaja no envelope (`claim`), nunca no registro.

use crate::idents::hooks;
use crate::intranet::{FolderSyncReport, IntranetConfig, IntranetMode, IntranetMutation};
use crate::manual::ManualFields;
use crate::sharedfolder::{self, Found};
use crate::storage::Store;
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";

fn year() -> String {
    chrono::Local::now().format("%Y").to_string()
}

fn manual(sequence: u32) -> String {
    format!("MANUAL-{}/{sequence:04}", year())
}

fn series(prefix: &str) -> String {
    format!("{prefix}{}", year())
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

fn fields(title: &str) -> ManualFields {
    ManualFields {
        kind: "ligacao".into(),
        title: title.into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: format!("Texto de {title}"),
    }
}

fn sync_in(store: &mut Store, files: &[&Path]) -> FolderSyncReport {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_files = files.iter().map(|p| p.display().to_string()).collect();
    store.save_intranet_config(&cfg).unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap()
}

fn create(store: &mut Store, title: &str) -> (i64, String) {
    let receipt = store.create_manual_document(&fields(title)).unwrap();
    let number = store
        .load_document(receipt.document_id)
        .unwrap()
        .summary
        .document_number;
    (receipt.document_id, number)
}

fn number_of(store: &Store, title: &str) -> String {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.title == title)
        .unwrap_or_else(|| panic!("sem “{title}”"))
        .document_number
}

fn purge(store: &mut Store, document: i64) {
    let target = crate::trash::Target {
        kind: crate::trash::Kind::Document,
        id: document,
    };
    store.trash_item(target.clone()).unwrap();
    store.purge_trash_item(target).unwrap();
}

fn add_tasks(store: &mut Store, tag: &str, count: usize) {
    for n in 0..count {
        let mut task = crate::tasks::Task::standalone();
        task.title = format!("Tarefa {tag} {n}");
        store.save_task(&task).unwrap();
    }
}

/// A marca que esta biblioteca guarda para a série.
fn mark(store: &Store, series: &str) -> i64 {
    store
        .conn
        .query_row(
            "SELECT coalesce((SELECT high FROM manual_number_high WHERE series=?1),0)",
            [series],
            |r| r.get(0),
        )
        .unwrap()
}

/// Como se esta biblioteca já tivesse visto números até `high`.
fn set_mark(store: &Store, series: &str, high: i64) {
    store
        .conn
        .execute(
            "INSERT OR REPLACE INTO manual_number_high(series,high) VALUES(?1,?2)",
            rusqlite::params![series, high],
        )
        .unwrap();
}

/// O número pedido de cada criação na fila, pelo JSON da mudança.
fn queued_claims(store: &Store) -> Vec<String> {
    store
        .list_offline_outbox()
        .unwrap()
        .iter()
        .filter_map(|e| {
            let value = serde_json::to_value(&e.mutation).unwrap();
            value["ImportCapture"]["claim"].as_str().map(str::to_owned)
        })
        .collect()
}

fn copy_at(path: &Path) -> sharedfolder::Copy {
    match sharedfolder::read_any(path, KEY).unwrap() {
        Some(Found::Copy(copy)) => copy,
        _ => panic!("{} não é uma cópia", path.display()),
    }
}

fn published(folder_file: &Path) -> i64 {
    let g3 = folder_file.with_file_name("ponte-sync-g3.ponte");
    i64::from(
        copy_at(&g3)
            .payload
            .snapshot
            .manual_high
            .get(&series("MANUAL-"))
            .copied()
            .unwrap_or(0),
    )
}

/// A e B em dia numa pasta de `n` espelhos, já no destino de nível 3.
struct World {
    _dir: tempfile::TempDir,
    files: Vec<PathBuf>,
    a: Store,
    b: Store,
}

fn world(n: usize) -> World {
    hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = ["Drive", "Pendrive", "Rede"]
        .iter()
        .take(n)
        .map(|name| {
            let folder = dir.path().join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder.join("ponte-sync.ponte")
        })
        .collect();
    let paths: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", paths.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    let all: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    sync_in(&mut a, &all);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", paths))
        .unwrap();
    sync_in(&mut b, &all);
    World {
        _dir: dir,
        files,
        a,
        b,
    }
}

/// Os avisos de renumeração, como (de, para).
fn notices(store: &Store) -> Vec<(String, String)> {
    store
        .pending_renumber_notices()
        .unwrap()
        .into_iter()
        .map(|n| (n.from, n.to))
        .collect()
}

// ------------------------------------------------------------- the folder --

/// Um número dado e apagado de vez, que quem cria sem rede nunca viu, não é
/// dado de novo.
#[test]
fn f4b_purged_top_never_reused_folder() {
    let mut w = world(1);
    let f = w.files[0].clone();
    let (x, given) = create(&mut w.a, "Registro apagado");
    assert_eq!(given, manual(1));
    purge(&mut w.a, x);
    sync_in(&mut w.a, &[&f]);
    let (_, asked) = create(&mut w.b, "Registro de B");
    assert_eq!(asked, manual(1), "B nunca viu o 0001");
    sync_in(&mut w.b, &[&f]);
    sync_in(&mut w.a, &[&f]);
    assert_eq!(number_of(&w.b, "Registro de B"), manual(2));
    assert_eq!(number_of(&w.a, "Registro de B"), manual(2));
    assert_eq!(notices(&w.b), vec![(manual(1), manual(2))]);
    assert_eq!(published(&f), 2);
}

/// RF3: o número apagado de vez numa cópia que não é a base também conta.
#[test]
fn f4b_high_from_every_copy_read_before_first_allocation() {
    let mut w = world(2);
    let (drive, pen) = (w.files[0].clone(), w.files[1].clone());
    sharedfolder::set_journal_cap_for_test(3);
    let (y, y_number) = create(&mut w.b, "Registro só do pendrive");
    sync_in(&mut w.b, &[&pen]);
    purge(&mut w.b, y);
    add_tasks(&mut w.b, "do pendrive", 4);
    sync_in(&mut w.b, &[&pen]);
    // The Drive goes further, so it is the base.
    add_tasks(&mut w.a, "do Drive", 12);
    sync_in(&mut w.a, &[&drive]);
    let (_, asked) = create(&mut w.a, "Registro de A");
    assert_eq!(asked, y_number);
    let pen_g3 = copy_at(&pen.with_file_name("ponte-sync-g3.ponte"));
    let drive_g3 = copy_at(&drive.with_file_name("ponte-sync-g3.ponte"));
    assert!(drive_g3.header.revision > pen_g3.header.revision);
    assert!(
        !pen_g3
            .payload
            .journal
            .iter()
            .any(|e| matches!(&e.mutation, IntranetMutation::ImportCapture { .. })),
        "a criação já saiu do diário"
    );
    sync_in(&mut w.a, &[&drive, &pen]);
    assert_eq!(number_of(&w.a, "Registro de A"), manual(2));
    assert_eq!(notices(&w.a), vec![(manual(1), manual(2))]);
    assert_eq!(published(&drive), 2);
    assert_eq!(published(&pen), 2);
}

/// O número pedido fica quando está acima da marca da cópia, mesmo que o
/// próximo dela fosse outro.
#[test]
fn f4b_claim_kept_when_free() {
    let mut w = world(1);
    let f = w.files[0].clone();
    set_mark(&w.b, &series("MANUAL-"), 5);
    let (_, asked) = create(&mut w.b, "Registro de B");
    assert_eq!(asked, manual(6));
    assert_eq!(queued_claims(&w.b), vec![manual(6)]);
    sync_in(&mut w.b, &[&f]);
    sync_in(&mut w.a, &[&f]);
    assert_eq!(number_of(&w.b, "Registro de B"), manual(6));
    assert_eq!(number_of(&w.a, "Registro de B"), manual(6));
    assert!(notices(&w.b).is_empty());
    assert_eq!(published(&f), 6);
}

fn collision_converges(first_is_a: bool) {
    let mut w = world(1);
    let f = w.files[0].clone();
    create(&mut w.a, "Registro de A");
    create(&mut w.b, "Registro de B");
    let (first, second, kept, moved) = if first_is_a {
        (&mut w.a, &mut w.b, "Registro de A", "Registro de B")
    } else {
        (&mut w.b, &mut w.a, "Registro de B", "Registro de A")
    };
    sync_in(first, &[&f]);
    sync_in(second, &[&f]);
    sync_in(first, &[&f]);
    for store in [&*first, &*second] {
        assert_eq!(number_of(store, kept), manual(1));
        assert_eq!(number_of(store, moved), manual(2));
    }
    assert!(notices(first).is_empty(), "{:?}", notices(first));
    assert_eq!(notices(second), vec![(manual(1), manual(2))]);
    let again = sync_in(second, &[&f]);
    let last = sync_in(first, &[&f]);
    assert!(again.written_to.is_empty() && last.written_to.is_empty());
    assert_eq!(again.revision, last.revision);
    assert_eq!(notices(second).len(), 1);
}

#[test]
fn f4b_claim_collision_converges_a_then_b() {
    collision_converges(true);
}

#[test]
fn f4b_claim_collision_converges_b_then_a() {
    collision_converges(false);
}

/// A mesma criação pedida com dois números continua a mesma criação: junta-se
/// pela regra 9a, sem cartão.
#[test]
fn f4b_same_creation_two_claims_is_same_creation() {
    let mut w = world(1);
    let f = w.files[0].clone();
    let mut capture = fields("Registro repetido").capture(crate::model::MANUAL_PENDING, "Teste");
    capture.request_id = uuid::Uuid::new_v4().to_string();
    w.a.import_capture(&capture).unwrap();
    set_mark(&w.b, &series("MANUAL-"), 4);
    w.b.import_capture(&capture).unwrap();
    assert_eq!(queued_claims(&w.a), vec![manual(1)]);
    assert_eq!(queued_claims(&w.b), vec![manual(5)]);
    sync_in(&mut w.a, &[&f]);
    let report = sync_in(&mut w.b, &[&f]);
    assert_eq!(report.conflicts, 0, "{:?}", w.b.list_sync_conflicts());
    for store in [&w.a, &w.b] {
        assert_eq!(
            store
                .list_documents("")
                .unwrap()
                .iter()
                .filter(|d| d.title == "Registro repetido")
                .count(),
            1
        );
    }
    assert_eq!(number_of(&w.b, "Registro repetido"), manual(1));
}

/// Uma criação recuperada de outro espelho pede o número que a cópia dela
/// mostra: o fato de a própria cópia o guardar não o toma.
#[test]
fn f4b_creation_of_another_mirror_keeps_its_number() {
    let mut w = world(2);
    let (drive, pen) = (w.files[0].clone(), w.files[1].clone());
    set_mark(&w.a, &series("MANUAL-"), 6);
    create(&mut w.a, "Registro do pendrive");
    sync_in(&mut w.a, &[&pen]);
    assert_eq!(number_of(&w.a, "Registro do pendrive"), manual(7));
    add_tasks(&mut w.b, "do Drive", 12);
    sync_in(&mut w.b, &[&drive]);
    sync_in(&mut w.b, &[&drive, &pen]);
    assert_eq!(number_of(&w.b, "Registro do pendrive"), manual(7));
    sync_in(&mut w.a, &[&drive, &pen]);
    assert_eq!(number_of(&w.a, "Registro do pendrive"), manual(7));
    assert!(notices(&w.a).is_empty(), "{:?}", notices(&w.a));
}

/// Duas criações diferentes com o mesmo número, cada uma num espelho: a da
/// base fica; a outra passa de tudo o que alguma cópia deu, também do número
/// já apagado de vez no espelho que não é a base.
#[test]
fn f4b_colliding_mirror_creation_gets_a_number_no_copy_gave() {
    let mut w = world(2);
    let (drive, pen) = (w.files[0].clone(), w.files[1].clone());
    create(&mut w.a, "Registro do pendrive");
    sync_in(&mut w.a, &[&pen]);
    set_mark(&w.a, &series("MANUAL-"), 8);
    let (z, _) = create(&mut w.a, "Registro apagado do pendrive");
    purge(&mut w.a, z);
    sync_in(&mut w.a, &[&pen]);
    create(&mut w.b, "Registro do Drive");
    add_tasks(&mut w.b, "do Drive", 12);
    sync_in(&mut w.b, &[&drive]);
    let g3 = |p: &Path| copy_at(&p.with_file_name("ponte-sync-g3.ponte"));
    assert!(g3(&drive).header.revision > g3(&pen).header.revision);
    sync_in(&mut w.b, &[&drive, &pen]);
    assert_eq!(number_of(&w.b, "Registro do Drive"), manual(1));
    let moved = number_of(&w.b, "Registro do pendrive");
    assert!(moved >= manual(10), "{moved}");
    assert!(published(&drive) >= 10, "{}", published(&drive));
    let (_, next) = create(&mut w.b, "Registro seguinte");
    assert!(next > moved, "{next}");
}

/// A marca é publicada com a cópia, nunca desce e não leva à cópia os números
/// provisórios que só este aparelho viu.
#[test]
fn f4b_high_published_and_never_descends() {
    let mut w = world(1);
    let f = w.files[0].clone();
    create(&mut w.a, "Registro de A");
    sync_in(&mut w.a, &[&f]);
    assert_eq!(published(&f), 1);
    set_mark(&w.b, &series("MANUAL-"), 50);
    add_tasks(&mut w.b, "de B", 1);
    sync_in(&mut w.b, &[&f]);
    assert_eq!(published(&f), 1, "a marca local não é publicada");
    assert_eq!(mark(&w.b, &series("MANUAL-")), 50, "nem desce");
    assert_eq!(mark(&w.a, &series("MANUAL-")), 1);
    let mut lower = w.a.export_snapshot().unwrap();
    lower.manual_high.insert(series("MANUAL-"), 0);
    w.b.apply_snapshot(&lower, |_, _| unreachable!(), |_| unreachable!())
        .unwrap();
    assert_eq!(mark(&w.b, &series("MANUAL-")), 50);
}

// ----------------------------------------------------- the library itself --

/// O número pedido só vale para a mesma série e ano.
#[test]
fn f4b_claim_of_another_year_or_series_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    let mut ask = |title: &str, claim: String| {
        let mut capture = fields(title).capture(crate::model::MANUAL_PENDING, "Teste");
        capture.request_id = uuid::Uuid::new_v4().to_string();
        let mutation: IntranetMutation = serde_json::from_value(serde_json::json!({
            "ImportCapture": { "capture": capture, "claim": claim }
        }))
        .unwrap();
        store.execute_mutation("Servidor A", mutation).unwrap();
        number_of(&store, title)
    };
    assert_eq!(ask("Pede o nono", manual(9)), manual(9));
    assert_eq!(ask("Ano passado", "MANUAL-2019/0030".into()), manual(10));
    assert_eq!(
        ask("Outra série", format!("EMAIL-{}/0030", year())),
        manual(11)
    );
    assert_eq!(ask("Já dado", manual(9)), manual(12));
}

/// A marca que a atualização semeia conta os da Lixeira, e a atribuição a
/// respeita depois de apagados de vez.
#[test]
fn f4b_high_seeded_by_migration_counts_trashed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.sqlite3");
    let mut store = Store::open(&path).unwrap();
    create(&mut store, "Primeiro");
    let (top, number) = create(&mut store, "Segundo");
    assert_eq!(number, manual(2));
    let target = crate::trash::Target {
        kind: crate::trash::Kind::Document,
        id: top,
    };
    store.trash_item(target.clone()).unwrap();
    drop(store);
    crate::idents::test_support::downgrade_to_22(&path).unwrap();
    let mut store = Store::open(&path).unwrap();
    assert_eq!(mark(&store, &series("MANUAL-")), 2);
    store.purge_trash_item(target).unwrap();
    assert_eq!(create(&mut store, "Terceiro").1, manual(3));
}

/// E-mails antigos renumerados sobem a marca da série deles.
#[test]
fn f4b_email_renumber_raises_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    let mut email = fields("Mensagem");
    email.kind = "email".into();
    let receipt = store.create_manual_document(&email).unwrap();
    let capture = store.load_document(receipt.document_id).unwrap().capture;
    assert!(crate::storage::tests_support::renumber_for_test(
        &store,
        receipt.document_id,
        &capture,
        &manual(1),
    ));
    store
        .conn
        .execute("DELETE FROM manual_number_high", [])
        .unwrap();
    assert_eq!(
        crate::storage::renumber_imported_emails(&mut store).unwrap(),
        1
    );
    assert_eq!(mark(&store, &series("EMAIL-")), 1);
}

// ------------------------------------------------------- review of the stage --

/// O número pedido por uma criação que não fica com ele (juntou-se ao
/// registro do mesmo e-mail) foi publicado pela cópia dela: outra criação
/// não o toma.
#[test]
fn f4b_number_asked_by_a_creation_that_joined_is_not_given_to_another() {
    let mut w = world(3);
    let files = w.files.clone();
    let all: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    let mut c = Store::open(&w._dir.path().join("c.sqlite3")).unwrap();
    c.save_intranet_config(&folder_config(
        "Servidor C",
        files.iter().map(|p| p.display().to_string()).collect(),
    ))
    .unwrap();
    sync_in(&mut c, &all);
    let mail: &[u8] = b"From: servidor.a@exemplo.org
To: servidor.b@exemplo.org
Subject: Pedido de ORG-X
Date: Tue, 3 Nov 2026 14:05:00 -0300
Message-ID: <f4b-1@exemplo.org>
Content-Type: text/plain; charset=utf-8

Texto comum
";
    let email = |sequence: u32| format!("{}/{sequence:04}", series("EMAIL-"));

    set_mark(&w.a, &series("EMAIL-"), 4);
    w.a.import_eml_bytes(mail).unwrap();
    assert_eq!(number_of(&w.a, "Pedido de ORG-X"), email(5));
    add_tasks(&mut w.a, "do Drive", 24);
    sync_in(&mut w.a, &[all[0]]);

    set_mark(&w.b, &series("EMAIL-"), 5);
    w.b.import_eml_bytes(mail).unwrap();
    assert_eq!(number_of(&w.b, "Pedido de ORG-X"), email(6));
    add_tasks(&mut w.b, "do pendrive", 12);
    sync_in(&mut w.b, &[all[1]]);

    set_mark(&c, &series("EMAIL-"), 5);
    let mut other = fields("Outra mensagem");
    other.kind = "email".into();
    c.create_manual_document(&other).unwrap();
    assert_eq!(number_of(&c, "Outra mensagem"), email(6));
    sync_in(&mut c, &[all[2]]);

    let revision = |p: &Path| {
        copy_at(&p.with_file_name("ponte-sync-g3.ponte"))
            .header
            .revision
    };
    assert!(revision(all[0]) > revision(all[1]) && revision(all[1]) > revision(all[2]));
    sync_in(&mut w.a, &all);
    assert_eq!(number_of(&w.a, "Pedido de ORG-X"), email(5));
    assert_eq!(number_of(&w.a, "Outra mensagem"), email(7));
}

/// Marcas que um Ponte nunca publica (chave de outro formato, número além de
/// oito algarismos) não entram.
#[test]
fn f4b_marks_out_of_bounds_are_ignored() {
    let mut w = world(1);
    let f = w.files[0].clone();
    create(&mut w.a, "Primeiro");
    sync_in(&mut w.a, &[&f]);
    let g3 = f.with_file_name("ponte-sync-g3.ponte");
    sharedfolder::reseal_for_test(&g3, KEY, sharedfolder::LEVEL, |header, payload| {
        header.revision += 50;
        let high = &mut payload.snapshot.manual_high;
        high.insert(series("MANUAL-"), u32::MAX);
        high.insert(series("EMAIL-"), 100_000_000);
        high.insert("OUTRA-2026".into(), 5);
        high.insert("manual-2026".into(), 5);
    })
    .unwrap();
    sync_in(&mut w.b, &[&f]);
    assert_eq!(create(&mut w.b, "Segundo").1, manual(2));
    sync_in(&mut w.b, &[&f]);
    let high = copy_at(&g3).payload.snapshot.manual_high;
    assert_eq!(high.get(&series("MANUAL-")), Some(&2), "{high:?}");
    assert!(high.values().all(|h| *h <= 99_999_999), "{high:?}");
    assert!(!high
        .keys()
        .any(|k| k.starts_with("OUTRA") || k.starts_with("manual")));
}

/// No fim da série não se faz um número que o Ponte recusaria: a criação
/// falha dizendo por quê.
#[test]
fn f4b_series_at_the_limit_fails_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    set_mark(&store, &series("MANUAL-"), 99_999_998);
    assert_eq!(create(&mut store, "O último").1, manual(99_999_999));
    let error = store
        .create_manual_document(&fields("Um além"))
        .unwrap_err();
    assert!(format!("{error:#}").contains("limite"), "{error:#}");
    assert_eq!(store.list_documents("").unwrap().len(), 1);
}

/// Um número pedido muito acima de tudo o que o principal conhece não leva a
/// série para perto do fim.
#[test]
fn f4b_claim_far_above_the_highest_is_ignored() {
    let mut t = Team::new();
    t.offline();
    set_mark(&t.client, &series("MANUAL-"), 99_999_990);
    assert_eq!(create(&mut t.client, "Do cliente").1, manual(99_999_991));
    t.online();
    t.client.sync_from_host(false).unwrap();
    for store in [&t.host, &t.client] {
        assert_eq!(number_of(store, "Do cliente"), manual(1));
    }
    assert_eq!(mark(&t.host, &series("MANUAL-")), 1);
}

// ----------------------------------------------------------------- the team --

struct Team {
    _dir: tempfile::TempDir,
    host: Store,
    client: Store,
    db: PathBuf,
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
    }
}

/// Sem rede, o cliente leva o número pedido e o principal aplica a regra com
/// a marca dele: o apagado de vez não volta; o livre fica.
#[test]
fn f4b_team_offline_claim() {
    let mut t = Team::new();
    let (x, given) = create(&mut t.host, "Registro apagado no principal");
    assert_eq!(given, manual(1));
    purge(&mut t.host, x);
    t.offline();
    assert_eq!(create(&mut t.client, "Primeiro do cliente").1, manual(1));
    t.online();
    t.client.sync_from_host(false).unwrap();
    for store in [&t.host, &t.client] {
        assert_eq!(number_of(store, "Primeiro do cliente"), manual(2));
    }
    assert_eq!(notices(&t.client), vec![(manual(1), manual(2))]);

    t.offline();
    set_mark(&t.client, &series("MANUAL-"), 6);
    assert_eq!(create(&mut t.client, "Segundo do cliente").1, manual(7));
    assert_eq!(queued_claims(&t.client), vec![manual(7)]);
    t.online();
    t.client.sync_from_host(false).unwrap();
    for store in [&t.host, &t.client] {
        assert_eq!(number_of(store, "Segundo do cliente"), manual(7));
    }
    assert_eq!(mark(&t.host, &series("MANUAL-")), 7);
    assert_eq!(notices(&t.client).len(), 1);
}
