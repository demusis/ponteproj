//! P4p1 (`desenho-fechamento-v4.md` §7.2; RF11, RF17, RF18; V1, V2, V5,
//! V6, V7): a troca de senha da pasta, no computador, até o ponto sem volta.
//! O número do destino novo com teto, a senha nova diferente da atual, o
//! plano e a cópia em preparo, o abandono (com as cópias em conflito), o
//! desfazer retomável e a retomada sem senha guardada.
//!
//! O que vem depois do ponto sem volta (finalização, marcadores) é da P4p2:
//! aqui, uma troca que "termina" chega até o destino em preparo conferido em
//! todos os espelhos, e uma troca concluída em outro aparelho é simulada por
//! uma cópia finalizada gravada com a senha dele.
#![allow(clippy::all)]

use crate::intranet::{FolderSyncReport, IntranetConfig, IntranetMode};
use crate::rotation::{hooks, RotationOutcome};
use crate::sharedfolder::{self, Found, WriteRequest};
use crate::storage::Store;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const KEY: &str = "senha-atual-de-teste";
const NEW_A: &str = "senha-nova-de-A-123";
const NEW_B: &str = "senha-nova-de-B-456";
const OTHER: &str = "senha-de-outro-aparelho";
const UNDONE: &str = "Outro aparelho começou a trocar a senha da pasta ao mesmo tempo. Esta troca foi desfeita e a senha continua a anterior; nada se perdeu.";

// ---------------------------------------------------------------- helpers --

fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn silent() -> crate::ai::Reporter {
    crate::ai::Reporter::silent()
}

fn try_sync(store: &mut Store) -> anyhow::Result<FolderSyncReport> {
    let cfg = store.load_intranet_config().unwrap();
    store.sync_with_folders(&cfg, KEY, false, &silent())
}

fn sync(store: &mut Store) -> FolderSyncReport {
    try_sync(store).unwrap()
}

fn rotate(store: &mut Store, nova: &str) -> anyhow::Result<RotationOutcome> {
    let cfg = store.load_intranet_config().unwrap();
    store.rotate_folder_password(&cfg, KEY, nova, &silent())
}

/// O passo 1 só: o número do destino novo.
fn begin(store: &mut Store, nova: &str) -> u32 {
    let cfg = store.load_intranet_config().unwrap();
    store
        .begin_folder_rotation(&cfg, KEY, nova, &silent())
        .unwrap()
        .0
}

fn resume(store: &mut Store, typed: Option<&str>) -> anyhow::Result<Option<RotationOutcome>> {
    let cfg = store.load_intranet_config().unwrap();
    store.resume_folder_rotation(&cfg, KEY, typed, &silent())
}

fn prepared(outcome: Option<RotationOutcome>) -> (u32, Vec<String>) {
    match outcome {
        Some(RotationOutcome::Preparada { destino, notes }) => (destino, notes),
        Some(RotationOutcome::Desfeita { message }) => panic!("desfeita: {message}"),
        Some(RotationOutcome::Concluida { destino, .. }) => panic!("concluída em {destino}"),
        None => panic!("sem plano"),
    }
}

fn undone(outcome: Option<RotationOutcome>) -> String {
    match outcome {
        Some(RotationOutcome::Desfeita { message }) => message,
        Some(RotationOutcome::Preparada { destino, .. }) => panic!("preparada em {destino}"),
        Some(RotationOutcome::Concluida { destino, .. }) => panic!("concluída em {destino}"),
        None => panic!("sem plano"),
    }
}

fn g(folder: &Path, k: u32) -> PathBuf {
    folder.join(format!("ponte-sync-g{k}.ponte"))
}

/// O `em_preparo` da cópia em `path` aberta com `password`, se abrir.
fn preparation(path: &Path, password: &str) -> Option<String> {
    match sharedfolder::read_any(path, password) {
        Ok(Some(Found::Copy(copy))) => Some(copy.header.em_preparo),
        _ => None,
    }
}

/// Uma cópia de nível 3 do destino `destino`, selada com `password`, como
/// outro aparelho a gravaria (`em_preparo` vazio: finalizada).
fn foreign_at(path: &Path, password: &str, lineage: &str, destino: u32, em_preparo: &str) {
    sharedfolder::write_for_test(
        path,
        password,
        &WriteRequest {
            lineage,
            revision: 1,
            writer: "outro-aparelho",
            writer_name: "Servidor C",
            schema_version: 23,
        },
        3,
        destino,
        em_preparo,
        "",
    );
}

/// O plano gravado, aberto: `None` sem plano (ou sem a tabela).
fn plan_json(store: &Store) -> Option<serde_json::Value> {
    let sealed: Vec<u8> = store
        .conn
        .query_row("SELECT payload FROM rotation_plan", [], |r| r.get(0))
        .ok()?;
    let plain = crate::protection::unseal(&sealed).unwrap();
    Some(serde_json::from_slice(&plain).unwrap())
}

fn has_plan(store: &Store) -> bool {
    plan_json(store).is_some()
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn folder_bytes(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    files_in(dir)
        .into_iter()
        .map(|n| {
            let bytes = std::fs::read(dir.join(&n)).unwrap();
            (n, bytes)
        })
        .collect()
}

fn add_task(store: &mut Store, title: &str) {
    let mut task = crate::tasks::Task::standalone();
    task.title = title.into();
    store.save_task(&task).unwrap();
}

fn has_task(store: &Store, title: &str) -> bool {
    store.list_tasks().unwrap().iter().any(|t| t.title == title)
}

fn lineage(store: &Store) -> String {
    store.load_intranet_config().unwrap().folder_lineage
}

/// A e B em dia numa pasta nova de `n` espelhos, no destino 3.
struct World {
    dir: tempfile::TempDir,
    folders: Vec<PathBuf>,
    a: Store,
    b: Store,
}

fn world(n: usize) -> World {
    crate::idents::hooks::PROMOTION.with(|c| c.set(true));
    // Estes testes param no destino em preparo; o ponto sem volta é da P4p2.
    hooks::hold_before_commit();
    let dir = tempfile::tempdir().unwrap();
    let folders: Vec<PathBuf> = ["Drive", "Pendrive"]
        .iter()
        .take(n)
        .map(|name| dir.path().join(name))
        .collect();
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let files: Vec<String> = folders
        .iter()
        .map(|f| f.join("ponte-sync.ponte").display().to_string())
        .collect();
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", files.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", files))
        .unwrap();
    sync(&mut b);
    for folder in &folders {
        assert!(g(folder, 3).exists());
    }
    World { dir, folders, a, b }
}

// -------------------------------------------------------------------- V1 --

/// V1: a senha nova igual à atual é recusada antes de qualquer coisa: nada
/// é gravado na pasta nem no acervo.
#[test]
fn p4_rotation_refuses_new_password_equal_to_current() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let before = folder_bytes(&f);
    let error = match rotate(&mut w.a, KEY) {
        Ok(_) => panic!("a troca com a mesma senha deveria ser recusada"),
        Err(error) => error.to_string(),
    };
    assert!(
        error
            .contains("A senha nova é igual à atual. Escolha uma senha que esta pasta nunca usou."),
        "{error}"
    );
    assert_eq!(folder_bytes(&f), before);
    assert!(!has_plan(&w.a));
}

// ------------------------------------------------------- two at once (N3) --

/// N3, um espelho: A e B pedem a troca juntos e os dois escolhem o destino
/// 4. A grava o dele; B encontra o nome ocupado por um arquivo que não é
/// dele e desfaz, sem deixar nada, com a mensagem. B continua sincronizando
/// no destino 3.
#[test]
fn p4_two_rotations_at_once_one_abandons() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    assert_eq!(begin(&mut w.a, NEW_A), 4);
    assert_eq!(begin(&mut w.b, NEW_B), 4);
    let (destino, _) = prepared(resume(&mut w.a, None).unwrap());
    assert_eq!(destino, 4);
    let message = undone(resume(&mut w.b, None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert!(!has_plan(&w.b));
    assert!(has_plan(&w.a));
    let a_plan = preparation(&g(&f, 4), NEW_A).expect("o -g4 é a cópia em preparo de A");
    assert!(!a_plan.is_empty());
    assert_eq!(
        files_in(&f),
        vec![
            "ponte-sync-formato9.ponte".to_owned(),
            "ponte-sync-g3.ponte".to_owned(),
            "ponte-sync-g4.ponte".to_owned(),
            "ponte-sync.ponte".to_owned(),
        ]
    );
    // B continua no destino 3, e A recebe o que B faz.
    add_task(&mut w.b, "Tarefa de B depois da troca desfeita");
    sync(&mut w.b);
    sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa de B depois da troca desfeita"));
    let lineage = lineage(&w.b);
    assert_eq!(w.b.floor(&lineage).unwrap().destino, 3);
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(a_plan));
}

/// N3, dois espelhos: A grava o -g4 no espelho 1 e B no espelho 2 (B lista
/// os espelhos na ordem inversa). Cada um encontra no outro espelho um -g4
/// que não é dele, e os dois desfazem; cada um apaga só o seu, e nenhum -g4
/// sobra. Uma nova troca de A termina.
#[test]
fn p4_two_rotations_two_mirrors_both_abandon_and_retry_works() {
    let World {
        dir: _dir,
        folders,
        mut a,
        b,
    } = world(2);
    let (f1, f2) = (folders[0].clone(), folders[1].clone());
    let b = Rc::new(RefCell::new(b));
    {
        let mut b = b.borrow_mut();
        let mut cfg = b.load_intranet_config().unwrap();
        cfg.folder_files.reverse();
        b.save_intranet_config(&cfg).unwrap();
    }
    assert_eq!(begin(&mut a, NEW_A), 4);
    assert_eq!(begin(&mut b.borrow_mut(), NEW_B), 4);
    // Logo antes de A gravar o espelho 1, B grava o espelho 2 e cai.
    let b_in = b.clone();
    hooks::at("antes-de-gravar", move || {
        let result = resume(&mut b_in.borrow_mut(), None);
        assert!(result.is_err(), "B cai depois de gravar o espelho 2");
        Ok(())
    });
    hooks::at("gravada", || anyhow::bail!("queda simulada de B"));
    // A vê o -g4 de B e começa a desfazer, mas cai antes de apagar.
    hooks::at("desfazendo", || anyhow::bail!("queda simulada de A"));
    assert!(resume(&mut a, None).is_err());
    assert!(preparation(&g(&f1, 4), NEW_A).is_some_and(|p| !p.is_empty()));
    assert!(preparation(&g(&f2, 4), NEW_B).is_some_and(|p| !p.is_empty()));
    // B vê o -g4 de A e desfaz: apaga só o seu.
    let message = undone(resume(&mut b.borrow_mut(), None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert!(!g(&f2, 4).exists());
    assert!(preparation(&g(&f1, 4), NEW_A).is_some());
    assert!(!has_plan(&b.borrow()));
    // A retoma o desfazer.
    let message = undone(resume(&mut a, None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert!(!g(&f1, 4).exists() && !g(&f2, 4).exists());
    assert!(!has_plan(&a));
    // A pede de novo e chega ao destino 4 em preparo nos dois espelhos.
    let (destino, _) = prepared(Some(rotate(&mut a, NEW_A).unwrap()));
    assert_eq!(destino, 4);
    for f in [&f1, &f2] {
        assert!(preparation(&g(f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
    }
}

/// V2, variante estreita: o plano de B está entre os passos 2 e 3, e chega
/// `-g4 (1)`, de outro plano. Ele não é um `-g<k>`, mas conta: B desfaz na
/// sincronização seguinte. A cópia em conflito nunca é apagada.
#[test]
fn p4_conflict_copy_of_higher_destination_abandons_plan() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let lineage = lineage(&w.b);
    let (destino, _) = prepared(Some(rotate(&mut w.b, NEW_B).unwrap()));
    assert_eq!(destino, 4);
    let sibling = f.join("ponte-sync-g4 (1).ponte");
    foreign_at(&sibling, OTHER, &lineage, 4, "plano-de-outro-aparelho");
    let sibling_bytes = std::fs::read(&sibling).unwrap();
    let report = sync(&mut w.b);
    assert!(
        report.notes.iter().any(|n| n.contains(UNDONE)),
        "{:?}",
        report.notes
    );
    assert!(!has_plan(&w.b));
    assert!(!g(&f, 4).exists());
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
}

/// O plano de B parou no passo 2; A completou outra troca para o -g5. A
/// retomada de B vê o -g5 (k ≥ 4, não dele) e desfaz, em vez de completar
/// uma troca para o -g4 por baixo da de A.
#[test]
fn p4_resume_abandons_when_higher_destination_appeared() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let lineage = lineage(&w.b);
    assert_eq!(begin(&mut w.b, NEW_B), 4);
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.b, None).is_err());
    assert!(preparation(&g(&f, 4), NEW_B).is_some());
    // A troca de A, concluída noutro aparelho.
    foreign_at(&g(&f, 5), NEW_A, &lineage, 5, "");
    let g5 = std::fs::read(g(&f, 5)).unwrap();
    let report = sync(&mut w.b);
    assert!(
        report.notes.iter().any(|n| n.contains(UNDONE)),
        "{:?}",
        report.notes
    );
    assert!(!has_plan(&w.b));
    assert!(!g(&f, 4).exists());
    assert_eq!(std::fs::read(g(&f, 5)).unwrap(), g5);
}

// ----------------------------------------------------------- number (V7) --

/// RF17, V7: o destino novo pula um `-g7` que não abre; um nome de mais de
/// nove algarismos e um `-g5000` que não abre (mais de 1000 acima do piso)
/// ficam fora da conta e aparecem no cartão.
#[test]
fn p4_destination_number_skips_orphans() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let lineage = lineage(&w.a);
    foreign_at(&g(&f, 7), OTHER, &lineage, 7, "");
    std::fs::write(f.join("ponte-sync-g4294967295.ponte"), b"qualquer conteudo").unwrap();
    foreign_at(&g(&f, 5000), OTHER, &lineage, 5000, "");
    let (destino, notes) = prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    assert_eq!(destino, 8);
    assert!(preparation(&g(&f, 8), NEW_A).is_some_and(|p| !p.is_empty()));
    for name in ["ponte-sync-g4294967295.ponte", "ponte-sync-g5000.ponte"] {
        assert!(notes.iter().any(|n| n.contains(name)), "{name}: {notes:?}");
    }
    assert!(g(&f, 7).exists() && g(&f, 5000).exists());
}

/// RF18 (N4): com `-g4 (1)` na pasta, a troca não começa e diz por quê.
#[test]
fn p4_rotation_waits_for_conflict_copies() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    std::fs::copy(g(&f, 3), f.join("ponte-sync-g4 (1).ponte")).unwrap();
    let error = match rotate(&mut w.a, NEW_A) {
        Ok(_) => panic!("a troca deveria esperar"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("cópias em conflito") && error.contains("ponte-sync-g4 (1).ponte"),
        "{error}"
    );
    assert!(!has_plan(&w.a));
    assert!(!g(&f, 4).exists());
}

// --------------------------------------------------------- resume (V6) --

/// Uma queda depois do passo 1, depois do passo 2 num espelho de dois, e no
/// desfazer (depois de gravar "desfazendo", depois de apagar a cópia de um
/// espelho): a retomada termina o que faltava; o plano só sai depois da
/// última cópia dele; uma cópia trocada por outra entre a conferência e o
/// apagar não é apagada.
#[test]
fn p4_rotation_resumes_after_crash_at_each_step() {
    let World {
        dir: _dir,
        folders,
        mut a,
        b: _b,
    } = world(2);
    let (f1, f2) = (folders[0].clone(), folders[1].clone());
    let lineage = lineage(&a);
    // Depois do passo 1: plano gravado, nada na pasta.
    hooks::at("plano", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut a, NEW_A).is_err());
    assert!(has_plan(&a));
    assert!(!g(&f1, 4).exists() && !g(&f2, 4).exists());
    // Depois do passo 2 num espelho só.
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut a, None).is_err());
    assert!(preparation(&g(&f1, 4), NEW_A).is_some());
    assert!(!g(&f2, 4).exists());
    // A retomada completa.
    let (destino, _) = prepared(resume(&mut a, None).unwrap());
    assert_eq!(destino, 4);
    let id = preparation(&g(&f1, 4), NEW_A).unwrap();
    assert!(!id.is_empty());
    assert_eq!(preparation(&g(&f2, 4), NEW_A), Some(id));
    // Um -g5 alheio aparece: o plano desfaz, e cai depois de gravar
    // "desfazendo".
    foreign_at(&g(&f2, 5), OTHER, &lineage, 5, "");
    hooks::at("desfazendo", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut a, None).is_err());
    assert!(has_plan(&a));
    assert!(g(&f1, 4).exists() && g(&f2, 4).exists());
    // Cai depois de apagar a cópia do espelho 1.
    hooks::at("apagada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut a, None).is_err());
    assert!(!g(&f1, 4).exists());
    assert!(g(&f2, 4).exists());
    assert!(has_plan(&a), "o plano fica enquanto resta uma cópia dele");
    let message = undone(resume(&mut a, None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert!(!g(&f1, 4).exists() && !g(&f2, 4).exists());
    assert!(!has_plan(&a));
    assert!(g(&f2, 5).exists());
    // De novo (o -g5 alheio faz o destino ser 6); um -g7 alheio desfaz, e
    // a cópia do espelho 1 é trocada por outra entre a conferência e o
    // apagar: ela fica.
    let (destino, _) = prepared(Some(rotate(&mut a, NEW_A).unwrap()));
    assert_eq!(destino, 6);
    foreign_at(&g(&f1, 7), OTHER, &lineage, 7, "");
    let swapped = g(&f1, 6);
    let swapped_lineage = lineage.clone();
    hooks::at("antes-de-apagar", move || {
        foreign_at(&swapped, OTHER, &swapped_lineage, 6, "");
        Ok(())
    });
    let message = undone(resume(&mut a, None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert_eq!(preparation(&g(&f1, 6), OTHER), Some(String::new()));
    assert!(!g(&f2, 6).exists());
    assert!(!has_plan(&a));
}

// ---------------------------------------------------- remember off (V5) --

/// V5: com "Guardar a senha" desligado, o plano não guarda senha; numa
/// sessão nova, a sincronização pede a senha nova e a fila fica; uma senha
/// que não abre as cópias em preparo é recusada sem desfazer nada; a certa
/// retoma e termina. "Desistir da troca" desfaz sem apagar e deixa as
/// cópias para o cartão.
#[test]
fn p4_resume_without_remembered_password_asks_again() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let mut cfg = w.a.load_intranet_config().unwrap();
    cfg.remember_folder_key = false;
    w.a.save_intranet_config(&cfg).unwrap();
    assert_eq!(begin(&mut w.a, NEW_A), 4);
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.a, None).is_err());
    assert!(preparation(&g(&f, 4), NEW_A).is_some());
    let plan = plan_json(&w.a).expect("o plano ficou gravado").to_string();
    assert!(!plan.contains(NEW_A) && !plan.contains(KEY), "{plan}");
    // Sessão nova.
    let World { dir, a, mut b, .. } = w;
    drop(a);
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    add_task(&mut a, "Tarefa feita com a troca pela metade");
    let error = try_sync(&mut a).unwrap_err().to_string();
    assert!(
        error.contains(
            "Uma troca de senha da pasta ficou pela metade. Digite a senha nova escolhida para ela."
        ),
        "{error}"
    );
    assert_eq!(a.list_offline_outbox().unwrap().len(), 1);
    let g4 = std::fs::read(g(&f, 4)).unwrap();
    assert!(resume(&mut a, Some("senha-errada-qualquer")).is_err());
    assert_eq!(std::fs::read(g(&f, 4)).unwrap(), g4);
    assert!(has_plan(&a));
    let (destino, _) = prepared(resume(&mut a, Some(NEW_A)).unwrap());
    assert_eq!(destino, 4);
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
    // Desistir: o plano sai, a cópia em preparo fica para o cartão.
    a.give_up_folder_rotation().unwrap();
    assert!(!has_plan(&a));
    assert!(preparation(&g(&f, 4), NEW_A).is_some());
    sync(&mut a);
    sync(&mut b);
    assert!(has_task(&b, "Tarefa feita com a troca pela metade"));
}

// ------------------------------------------------------------ revisão --

fn plan_rows(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT count(*) FROM rotation_plan", [], |r| r.get(0))
        .unwrap()
}

/// Uma sessão nova de A (o acervo aberto de novo, sem a senha nova).
fn reopen_a(w: World) -> (tempfile::TempDir, Store) {
    let World { dir, a, .. } = w;
    drop(a);
    let a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    (dir, a)
}

fn remember_off(store: &mut Store) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.remember_folder_key = false;
    store.save_intranet_config(&cfg).unwrap();
}

/// RF17: um `-g999999999` plantado que abre com a senha atual não leva o
/// número para fora dos nove algarismos: acima do teto ele fica fora da
/// conta, abrindo ou não, e não desfaz o plano.
#[test]
fn p4r_planted_destination_that_opens_never_sets_the_number() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let lineage = lineage(&w.a);
    foreign_at(&g(&f, 999_999_999), KEY, &lineage, 999_999_999, "");
    let (destino, notes) = prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    assert_eq!(destino, 4);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("ponte-sync-g999999999.ponte")),
        "{notes:?}"
    );
    prepared(resume(&mut w.a, None).unwrap());
    assert!(has_plan(&w.a));
}

/// V5: uma queda entre gravar a cópia em preparo e registrá-la no plano,
/// sem senha guardada: a senha errada digitada na sessão nova é recusada
/// (ela não abre a cópia que diz ser do plano), e a certa retoma.
#[test]
fn p4r_typed_password_checked_against_copy_not_yet_recorded() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    remember_off(&mut w.a);
    assert_eq!(begin(&mut w.a, NEW_A), 4);
    hooks::at("escrita", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.a, None).is_err());
    assert!(preparation(&g(&f, 4), NEW_A).is_some());
    let (_dir, mut a) = reopen_a(w);
    assert!(resume(&mut a, Some("senha-errada-qualquer")).is_err());
    assert!(preparation(&g(&f, 4), NEW_A).is_some());
    assert!(has_plan(&a));
    let (destino, _) = prepared(resume(&mut a, Some(NEW_A)).unwrap());
    assert_eq!(destino, 4);
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
}

/// Um plano que não se lê (selo ou conteúdo danificado) não prende a troca:
/// a sincronização o descarta sem apagar nada, a troca começa de novo, e
/// "Desistir da troca" também o tira.
#[test]
fn p4r_damaged_plan_is_dropped_and_rotation_starts() {
    let mut w = world(1);
    let damaged = "INSERT OR REPLACE INTO rotation_plan(id,payload) VALUES(1,x'00')";
    w.a.conn.execute(damaged, []).unwrap();
    sync(&mut w.a);
    let (destino, _) = prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    assert_eq!(destino, 4);
    w.a.conn.execute(damaged, []).unwrap();
    w.a.give_up_folder_rotation().unwrap();
    assert_eq!(plan_rows(&w.a), 0);
}

#[cfg(windows)]
fn locked(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

/// V6: a cópia do próprio plano que não pôde ser lida agora (presa por
/// outro programa) nunca é tomada por alheia: a retomada tenta de novo
/// depois, e o desfazer não tira o plano enquanto ela não for lida.
#[cfg(windows)]
#[test]
fn p4r_unreadable_own_copy_never_counts_as_foreign() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let lineage = lineage(&w.a);
    prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    let lock = locked(&g(&f, 4));
    assert!(resume(&mut w.a, None).is_err());
    assert!(has_plan(&w.a));
    drop(lock);
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
    foreign_at(&g(&f, 5), OTHER, &lineage, 5, "");
    hooks::at("desfazendo", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.a, None).is_err());
    let lock = locked(&g(&f, 4));
    assert!(resume(&mut w.a, None).is_err());
    assert!(has_plan(&w.a));
    drop(lock);
    assert!(g(&f, 4).exists());
    let message = undone(resume(&mut w.a, None).unwrap());
    assert!(message.contains(UNDONE), "{message}");
    assert!(!g(&f, 4).exists());
    assert!(!has_plan(&w.a));
}

/// O plano só começa com uma cópia legível do destino atual em cada
/// espelho: senão nada é gravado, nem o plano.
#[test]
fn p4r_rotation_never_starts_without_a_readable_copy_in_every_mirror() {
    let mut w = world(2);
    let (f1, f2) = (w.folders[0].clone(), w.folders[1].clone());
    let lineage = lineage(&w.a);
    foreign_at(&g(&f2, 3), OTHER, &lineage, 3, "");
    assert!(rotate(&mut w.a, NEW_A).is_err());
    assert!(!has_plan(&w.a));
    assert!(!g(&f1, 4).exists() && !g(&f2, 4).exists());
}

/// Um plano de outras pastas (a lista de espelhos mudou) é desfeito sem
/// pedir senha: com a senha nova, apaga só as cópias dele; sem ela, não
/// apaga nada. Nunca prende a sincronização da pasta nova.
#[test]
fn p4r_plan_for_other_folders_is_undone_without_asking() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let other = w.dir.path().join("Outra");
    std::fs::create_dir_all(&other).unwrap();
    let moved = vec![other.join("ponte-sync.ponte").display().to_string()];
    // B, com a senha guardada: a cópia dele sai.
    assert_eq!(begin(&mut w.b, NEW_B), 4);
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.b, None).is_err());
    assert!(preparation(&g(&f, 4), NEW_B).is_some());
    let mut cfg = w.b.load_intranet_config().unwrap();
    cfg.folder_files = moved.clone();
    w.b.save_intranet_config(&cfg).unwrap();
    let message = undone(resume(&mut w.b, None).unwrap());
    assert!(message.contains("A troca foi desfeita"), "{message}");
    assert!(!g(&f, 4).exists());
    assert!(!has_plan(&w.b));
    // A, sem senha guardada, numa sessão nova: nada é apagado.
    remember_off(&mut w.a);
    assert_eq!(begin(&mut w.a, NEW_A), 4);
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(resume(&mut w.a, None).is_err());
    let (_dir, mut a) = reopen_a(w);
    let mut cfg = a.load_intranet_config().unwrap();
    cfg.folder_files = moved;
    a.save_intranet_config(&cfg).unwrap();
    let message = undone(resume(&mut a, None).unwrap());
    assert!(message.contains("A troca foi desfeita"), "{message}");
    assert!(!has_plan(&a));
    assert!(preparation(&g(&f, 4), NEW_A).is_some());
}

/// V5: "Guardar a senha" desligado no meio do plano tira as duas senhas do
/// plano gravado; a sessão continua com a senha nova.
#[test]
fn p4r_remember_turned_off_mid_plan_strips_passwords() {
    let mut w = world(1);
    prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    assert!(plan_json(&w.a).unwrap().to_string().contains(NEW_A));
    remember_off(&mut w.a);
    let (destino, _) = prepared(resume(&mut w.a, None).unwrap());
    assert_eq!(destino, 4);
    let plan = plan_json(&w.a).unwrap().to_string();
    assert!(!plan.contains(NEW_A) && !plan.contains(KEY), "{plan}");
}

// -------------------------------------------------------- re-revisão --

/// Um arquivo curto demais no nome do destino M (vazio, só o começo da
/// marca, a marca sem a linha do cabeçalho) não é uma leitura que falhou:
/// é outro arquivo. O plano desfaz sem apagá-lo, em vez de esperar sempre.
#[test]
fn p4r2_short_file_at_new_destination_is_other_not_unreadable() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    for (round, bytes) in [&b""[..], b"PONTE", b"PONTE-SYNC1\n{"].iter().enumerate() {
        let (destino, _) = prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
        assert_eq!(destino, 4, "rodada {round}");
        std::fs::write(g(&f, 4), bytes).unwrap();
        let message = undone(resume(&mut w.a, None).unwrap());
        assert!(message.contains(UNDONE), "{message}");
        assert!(!has_plan(&w.a));
        assert_eq!(std::fs::read(g(&f, 4)).unwrap(), *bytes);
        std::fs::remove_file(g(&f, 4)).unwrap();
    }
}

/// A mesma pasta e a mesma raiz duas vezes na lista (o nome configurado e
/// o `-g3` dele) são um espelho só para o plano: ele não se toma por outro.
#[test]
fn p4r2_same_folder_twice_is_one_mirror() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    let mut cfg = w.a.load_intranet_config().unwrap();
    cfg.folder_files.push(g(&f, 3).display().to_string());
    w.a.save_intranet_config(&cfg).unwrap();
    let (destino, _) = prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    assert_eq!(destino, 4);
    prepared(resume(&mut w.a, None).unwrap());
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
}

/// A cópia do plano presa agora, na conferência da senha digitada: a
/// mensagem pede para tentar de novo, não diz que a senha não abre.
#[cfg(windows)]
#[test]
fn p4r2_typed_password_with_unreadable_copy_asks_to_retry() {
    let mut w = world(1);
    let f = w.folders[0].clone();
    remember_off(&mut w.a);
    prepared(Some(rotate(&mut w.a, NEW_A).unwrap()));
    let (_dir, mut a) = reopen_a(w);
    let lock = locked(&g(&f, 4));
    let error = match resume(&mut a, Some(NEW_A)) {
        Ok(_) => panic!("a cópia presa deveria fazer tentar de novo"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("não pôde ser lido agora") && !error.contains("não abre"),
        "{error}"
    );
    drop(lock);
    prepared(resume(&mut a, Some(NEW_A)).unwrap());
}
