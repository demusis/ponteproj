//! P4s (`desenho-fechamento-v4.md` §7.2 "P4s: senhas guardadas"; RF22, m7,
//! V5, V11): o registro das cópias guardadas à parte com a senha que abre
//! cada uma, o descarte da "senha da última sincronização" por dependência
//! (nunca por prazo), nada gravado com "Guardar a senha" desligado, e as
//! tabelas de senha que nunca saem do acervo.
#![allow(clippy::all)]

use crate::intranet::{FolderSyncReport, IntranetConfig, IntranetMode};
use crate::rotation::{hooks, RotationOutcome};
use crate::sharedfolder;
use crate::storage::Store;
use std::path::{Path, PathBuf};

const KEY: &str = "senha-atual-de-teste";
const NEW_A: &str = "senha-nova-de-A-123";
const NEW_5: &str = "senha-quinta-de-teste";
const WRONG: &str = "senha-que-ninguem-usa";

fn folder_config(member: &str, files: Vec<String>, key: &str) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: key.into(),
        ..IntranetConfig::default()
    }
}

fn silent() -> crate::ai::Reporter {
    crate::ai::Reporter::silent()
}

fn sync_with(store: &mut Store, key: &str) -> anyhow::Result<FolderSyncReport> {
    let cfg = store.load_intranet_config().unwrap();
    store.sync_with_folders(&cfg, key, false, &silent())
}

fn type_key(store: &mut Store, key: &str) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_key = key.into();
    store.save_intranet_config(&cfg).unwrap();
}

fn rotate(store: &mut Store, key: &str, nova: &str) -> u32 {
    let cfg = store.load_intranet_config().unwrap();
    match store.rotate_folder_password(&cfg, key, nova, &silent()) {
        Ok(RotationOutcome::Concluida { destino, .. }) => destino,
        Ok(_) => panic!("a troca de senha não terminou"),
        Err(error) => panic!("a troca de senha falhou: {error:#}"),
    }
}

fn error_of<T>(result: anyhow::Result<T>) -> String {
    match result {
        Ok(_) => panic!("deveria ter parado"),
        Err(error) => format!("{error:#}"),
    }
}

fn g(folder: &Path, k: u32) -> PathBuf {
    folder.join(format!("ponte-sync-g{k}.ponte"))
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

fn add_task(store: &mut Store, title: &str) {
    let mut task = crate::tasks::Task::standalone();
    task.title = title.into();
    store.save_task(&task).unwrap();
}

fn has_task(store: &Store, title: &str) -> bool {
    store.list_tasks().unwrap().iter().any(|t| t.title == title)
}

fn remember_off(store: &mut Store) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.remember_folder_key = false;
    store.save_intranet_config(&cfg).unwrap();
}

fn previous_of(store: &Store) -> String {
    store.load_intranet_config().unwrap().folder_key_previous
}

/// A linha do registro de `path`: se existe, e se tem senha.
fn row_of(store: &Store, path: &Path) -> Option<bool> {
    store
        .aside_copy_paths()
        .unwrap()
        .into_iter()
        .find(|(p, _)| Path::new(p) == path)
        .map(|(_, has)| has)
}

/// As cópias guardadas à parte (`-divergente-`) de uma pasta.
fn asides_in(dir: &Path, stem: &str) -> Vec<PathBuf> {
    files_in(dir)
        .into_iter()
        .filter(|n| n.starts_with(stem) && n.contains("-divergente-") && n.ends_with(".ponte"))
        .map(|n| dir.join(n))
        .collect()
}

struct World {
    dir: tempfile::TempDir,
    folder: PathBuf,
    a: Store,
    b: Store,
}

impl World {
    fn files(&self) -> Vec<String> {
        vec![self.folder.join("ponte-sync.ponte").display().to_string()]
    }
}

/// A e B em dia numa pasta de um espelho, no destino 3, com a senha 3.
fn world() -> World {
    crate::idents::hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Drive");
    std::fs::create_dir_all(&folder).unwrap();
    let files = vec![folder.join("ponte-sync.ponte").display().to_string()];
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", files.clone(), KEY))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync_with(&mut a, KEY).unwrap();
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", files, KEY))
        .unwrap();
    sync_with(&mut b, KEY).unwrap();
    assert!(g(&folder, 3).exists());
    World { dir, folder, a, b }
}

/// Uma sessão nova de B: a senha da sessão se perde.
fn reopen_b(w: World) -> World {
    let World { dir, folder, a, b } = w;
    drop(b);
    let b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    World { dir, folder, a, b }
}

/// Depois que A trocou a senha 3 → 4, um escritor com a senha 3 grava o
/// `-g3` (lido antes da troca): A guarda a cópia dele à parte. Devolve o
/// caminho da cópia guardada.
fn old_writer_copy_kept_by_a(w: &mut World) -> PathBuf {
    let f = w.folder.clone();
    let before = std::fs::read(g(&f, 3)).unwrap();
    add_task(&mut w.b, "Tarefa do escritor antigo");
    sync_with(&mut w.b, KEY).unwrap();
    let in_flight = std::fs::read(g(&f, 3)).unwrap();
    std::fs::write(g(&f, 3), before).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    std::fs::write(g(&f, 3), &in_flight).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    let aside = asides_in(&f, "ponte-sync")
        .into_iter()
        .find(|p| std::fs::read(p).ok().as_ref() == Some(&in_flight))
        .unwrap_or_else(|| panic!("a cópia não ficou à parte: {:?}", report.notes));
    aside
}

// ------------------------------------------------------------------ P4s --

/// m7: uma cópia guardada à parte com a senha 3, depois as trocas 3 → 4 → 5
/// e o descarte da senha da última sincronização. A cópia continua abrindo
/// pela senha do registro.
#[test]
fn p4s_aside_copy_password_kept_with_copy() {
    let mut w = world();
    let aside = old_writer_copy_kept_by_a(&mut w);
    assert_eq!(row_of(&w.a, &aside), Some(true), "a linha com a senha");
    assert_eq!(rotate(&mut w.a, NEW_A, NEW_5), 5);
    sync_with(&mut w.a, NEW_5).unwrap();
    hooks::days_ahead(15);
    sync_with(&mut w.a, NEW_5).unwrap();
    assert!(
        previous_of(&w.a).is_empty(),
        "a senha anterior foi descartada"
    );
    let password = w.a.aside_copy_password(&aside).unwrap();
    assert_eq!(password.as_deref(), Some(KEY));
    assert!(matches!(sharedfolder::read_any(&aside, KEY), Ok(Some(_))));
    // A senha fica selada no acervo, nunca em claro.
    let raw: Vec<u8> =
        w.a.conn
            .query_row(
                "SELECT password FROM aside_copies WHERE path=?1",
                [aside.display().to_string()],
                |r| r.get(0),
            )
            .unwrap();
    assert!(!raw.windows(KEY.len()).any(|win| win == KEY.as_bytes()));
}

/// A senha da última sincronização some depois da guarda regravada, não
/// antes. Digitar duas senhas seguidas não a substitui.
#[test]
fn p4s_previous_password_dropped_when_no_local_file_needs_it() {
    let mut w = world();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    type_key(&mut w.b, WRONG);
    type_key(&mut w.b, NEW_A);
    assert_eq!(
        previous_of(&w.b),
        KEY,
        "digitar duas senhas não a substitui"
    );
    // Uma troca que não chega a regravar a guarda não a descarta.
    assert!(sync_with(&mut w.b, WRONG).is_err());
    assert_eq!(previous_of(&w.b), KEY);
    let guard = w.b.guard_copy_path().unwrap();
    assert!(matches!(sharedfolder::read(&guard, KEY), Ok(Some(_))));
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(matches!(sharedfolder::read(&guard, NEW_A), Ok(Some(_))));
    // D1: nunca na primeira troca; só 14 dias depois da conclusão.
    assert_eq!(previous_of(&w.b), KEY, "ainda na janela de 14 dias");
    sync_with(&mut w.a, NEW_A).unwrap();
    assert_eq!(previous_of(&w.a), KEY);
    hooks::days_ahead(13);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(previous_of(&w.b), KEY, "13 dias: ainda fica");
    hooks::days_ahead(15);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(
        previous_of(&w.b).is_empty(),
        "nenhum arquivo local depende mais dela"
    );
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(previous_of(&w.a).is_empty());
}

/// D1: uma gravação com a senha antiga que chega depois da primeira troca
/// pós-troca de senha (dentro da janela) é cópia com a senha antiga
/// (OLD_COPY), e a linha do registro tem a senha.
#[test]
fn p4s_old_writer_after_first_sync_is_old_copy_with_password() {
    let mut w = world();
    let f = w.folder.clone();
    let before = std::fs::read(g(&f, 3)).unwrap();
    add_task(&mut w.b, "Tarefa do escritor atrasado");
    sync_with(&mut w.b, KEY).unwrap();
    let late = std::fs::read(g(&f, 3)).unwrap();
    std::fs::write(g(&f, 3), before).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    sync_with(&mut w.a, NEW_A).unwrap();
    std::fs::write(g(&f, 3), &late).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains(crate::rotation::OLD_COPY)),
        "{:?}",
        report.notes
    );
    let aside = asides_in(&f, "ponte-sync")
        .into_iter()
        .find(|p| std::fs::read(p).ok().as_ref() == Some(&late))
        .expect("a cópia atrasada ficou à parte");
    assert_eq!(
        w.a.aside_copy_password(&aside).unwrap().as_deref(),
        Some(KEY)
    );
}

/// Conserto 9: a guarda que não abre com a senha atual impede o descarte.
#[test]
fn p4s_guard_not_opening_with_current_keeps_previous() {
    let mut w = world();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let guard = w.b.guard_copy_path().unwrap();
    let old_guard = std::fs::read(&guard).unwrap();
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(previous_of(&w.b), KEY);
    hooks::days_ahead(15);
    let good = std::fs::read(&guard).unwrap();
    std::fs::write(&guard, &old_guard).unwrap();
    let cfg = w.b.load_intranet_config().unwrap();
    let report = FolderSyncReport::default();
    w.b.drop_previous_when_unneeded(&cfg, NEW_A, &report, true)
        .unwrap();
    assert_eq!(previous_of(&w.b), KEY, "a guarda ainda depende dela");
    std::fs::write(&guard, &good).unwrap();
    w.b.drop_previous_when_unneeded(&cfg, NEW_A, &report, true)
        .unwrap();
    assert!(previous_of(&w.b).is_empty());
}

/// Conserto 1: uma cópia sem senha não é reaberta a cada troca.
#[test]
fn p4s_registry_never_reopens_a_copy_twice() {
    let mut w = world();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let guard = w.b.guard_copy_path().unwrap();
    let alien = guard.with_file_name("b.sqlite3-guarda-divergente-00000000000000aa.ponte");
    let lineage = w.b.load_intranet_config().unwrap().folder_lineage;
    // Selada com uma senha que este aparelho nunca teve.
    sharedfolder::write_for_test(
        &alien,
        WRONG,
        &sharedfolder::WriteRequest {
            lineage: &lineage,
            revision: 1,
            writer: "b",
            writer_name: "Servidor B",
            schema_version: 23,
        },
        3,
        4,
        "",
        "",
    );
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(row_of(&w.b, &alien), Some(false));
    let first = hooks::opens(&alien);
    assert!(first > 0);
    sync_with(&mut w.b, NEW_A).unwrap();
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(hooks::opens(&alien), first, "reaberta");
}

/// Conserto 5: a cópia `-divergente-` de outro aparelho não é aberta nem
/// registrada numa troca comum.
#[test]
fn p4s_foreign_aside_copy_not_opened_in_ordinary_sync() {
    let mut w = world();
    let foreign = w
        .folder
        .join("ponte-sync-g3-divergente-0123456789abcdef.ponte");
    std::fs::copy(g(&w.folder, 3), &foreign).unwrap();
    let report = sync_with(&mut w.a, KEY).unwrap();
    assert_eq!(hooks::opens(&foreign), 0);
    assert_eq!(row_of(&w.a, &foreign), None);
    assert!(
        !report
            .notes
            .iter()
            .any(|n| n.contains("não abre com a senha atual")),
        "{:?}",
        report.notes
    );
}

/// Conserto 10: uma cópia lida incompleta não fica "sem senha" de vez.
#[test]
fn p4s_incomplete_copy_is_tried_again_when_complete() {
    let mut w = world();
    let guard = w.b.guard_copy_path().unwrap();
    let whole = std::fs::read(&guard).unwrap();
    let aside = guard.with_file_name("b.sqlite3-guarda-divergente-0123456789abcdef.ponte");
    std::fs::write(&aside, &whole[..whole.len() / 2]).unwrap();
    sync_with(&mut w.b, KEY).unwrap();
    assert_ne!(row_of(&w.b, &aside), Some(true));
    std::fs::write(&aside, &whole).unwrap();
    sync_with(&mut w.b, KEY).unwrap();
    assert_eq!(row_of(&w.b, &aside), Some(true));
}

/// Conserto 8: "Continuar sem ela" vale só para a troca em que foi
/// escolhida; uma troca que falhou a descarta.
#[test]
fn p4s_continue_without_only_for_its_sync() {
    let mut w = world();
    remember_off(&mut w.b);
    sync_with(&mut w.b, KEY).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let mut w = reopen_b(w);
    assert!(error_of(sync_with(&mut w.b, NEW_A)).contains(crate::rotation::ASK_GUARD));
    let cfg = w.b.load_intranet_config().unwrap();
    w.b.resume_with_old_folder_password(&cfg, NEW_A, None, &silent())
        .unwrap();
    assert!(sync_with(&mut w.b, WRONG).is_err());
    assert!(error_of(sync_with(&mut w.b, NEW_A)).contains(crate::rotation::ASK_GUARD));
}

/// V5, m7: B não troca a senha; só digita a nova. Uma cópia à parte de
/// antes de P4s, selada com a senha que sai, entra no registro na primeira
/// troca concluída de B, antes de a guarda ser regravada.
#[test]
fn p4s_every_device_registers_old_aside_copies() {
    let mut w = world();
    let guard = w.b.guard_copy_path().unwrap();
    let dir = guard.parent().unwrap().to_path_buf();
    // Cópias de antes do registro, seladas com a senha 3: uma da pasta
    // (antes da troca, quando o `-g3` ainda é a cópia) e uma da guarda de B,
    // ao lado dela.
    let old_folder = sharedfolder::keep_aside(&g(&w.folder, 3)).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let old_guard = sharedfolder::keep_aside(&guard).unwrap();
    assert!(row_of(&w.b, &old_guard).is_none());
    type_key(&mut w.b, NEW_A);
    let (seen, g2) = (std::rc::Rc::new(std::cell::Cell::new(false)), guard.clone());
    let flag = seen.clone();
    hooks::at("registro", move || {
        // Na hora do registro, a guarda ainda é a selada com a senha 3.
        assert!(matches!(sharedfolder::read(&g2, KEY), Ok(Some(_))));
        flag.set(true);
        Ok(())
    });
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(seen.get(), "o registro não aconteceu antes da guarda");
    for path in [&old_guard, &old_folder] {
        assert_eq!(row_of(&w.b, path), Some(true), "{}", path.display());
        assert_eq!(
            w.b.aside_copy_password(path).unwrap().as_deref(),
            Some(KEY),
            "{}",
            path.display()
        );
    }
    // As cópias de A, na mesma pasta do acervo, não são de B.
    assert!(asides_in(&dir, "a.sqlite3")
        .iter()
        .all(|p| row_of(&w.b, p).is_none()));
}

/// V5: "Guardar a senha" desligado. Depois de uma troca de senha e de uma
/// cópia guardada à parte, nem a configuração, nem `rotation_plan`, nem
/// `aside_copies` contêm senha; o aviso da cópia diz a data da senha; numa
/// sessão nova, a guarda selada com a senha anterior faz a troca pedi-la, e
/// "Continuar sem ela" a guarda à parte.
#[test]
fn p4s_nothing_persisted_when_remember_off() {
    let mut w = world();
    remember_off(&mut w.a);
    remember_off(&mut w.b);
    add_task(&mut w.b, "Tarefa de B antes da troca");
    sync_with(&mut w.b, KEY).unwrap();
    let f = w.folder.clone();
    let before = std::fs::read(g(&f, 3)).unwrap();
    add_task(&mut w.b, "Tarefa do escritor antigo");
    sync_with(&mut w.b, KEY).unwrap();
    let in_flight = std::fs::read(g(&f, 3)).unwrap();
    std::fs::write(g(&f, 3), before).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    std::fs::write(g(&f, 3), &in_flight).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    let aside = asides_in(&f, "ponte-sync")
        .into_iter()
        .find(|p| std::fs::read(p).ok().as_ref() == Some(&in_flight))
        .expect("a cópia do escritor antigo ficou à parte");
    assert_eq!(row_of(&w.a, &aside), Some(false), "a linha sem senha");
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("Ela abre com a senha que a pasta tinha em")
                && n.contains("guarde essa senha")),
        "{:?}",
        report.notes
    );
    for store in [&w.a, &w.b] {
        assert_no_password(store);
    }
    // Sessão nova de B, que só digita a senha nova.
    let mut w = reopen_b(w);
    let guard = w.b.guard_copy_path().unwrap();
    let old_guard = std::fs::read(&guard).unwrap();
    let error = error_of(sync_with(&mut w.b, NEW_A));
    assert!(error.contains(crate::rotation::ASK_GUARD), "{error}");
    assert_eq!(std::fs::read(&guard).unwrap(), old_guard, "nada regravado");
    let cfg = w.b.load_intranet_config().unwrap();
    assert!(w
        .b
        .resume_with_old_folder_password(&cfg, NEW_A, None, &silent())
        .unwrap()
        .is_none());
    let report = sync_with(&mut w.b, NEW_A).unwrap();
    let dir = guard.parent().unwrap();
    let kept = asides_in(dir, "b.sqlite3-guarda")
        .into_iter()
        .find(|p| std::fs::read(p).ok().as_ref() == Some(&old_guard))
        .unwrap_or_else(|| panic!("a guarda não ficou à parte: {:?}", report.notes));
    assert_eq!(row_of(&w.b, &kept), Some(false));
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains(&kept.display().to_string())),
        "{:?}",
        report.notes
    );
    assert_no_password(&w.a);
    assert_no_password(&w.b);
}

/// Nenhuma senha de teste em nada que o acervo guarda (aberto do selo).
fn assert_no_password(store: &Store) {
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for sql in [
        "SELECT payload FROM intranet_config",
        "SELECT payload FROM rotation_plan",
        "SELECT password FROM aside_copies WHERE password IS NOT NULL",
    ] {
        let Ok(mut statement) = store.conn.prepare(sql) else {
            continue;
        };
        let rows: Vec<Vec<u8>> = statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        blobs.extend(rows);
    }
    for blob in blobs {
        let plain = crate::protection::unseal(&blob).unwrap_or(blob);
        for key in [KEY, NEW_A] {
            assert!(
                !plain.windows(key.len()).any(|w| w == key.as_bytes()),
                "uma senha foi gravada"
            );
        }
    }
}

/// Com "Guardar a senha" desligado, na mesma sessão: B só digita a senha
/// nova, e a anterior, da sessão, abre a guarda (nada é pedido nem fica à
/// parte); numa sessão nova, a senha anterior digitada quando pedida entra.
#[test]
fn p4s_remember_off_previous_lives_in_the_session() {
    let mut w = world();
    remember_off(&mut w.b);
    add_task(&mut w.b, "Tarefa de B na sessão");
    sync_with(&mut w.b, KEY).unwrap();
    let guard = w.b.guard_copy_path().unwrap();
    let saved = std::fs::read(&guard).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    // Sessão nova: a senha anterior é pedida e, digitada, a guarda entra.
    let mut w = reopen_b(w);
    assert!(error_of(sync_with(&mut w.b, NEW_A)).contains(crate::rotation::ASK_GUARD));
    let cfg = w.b.load_intranet_config().unwrap();
    assert!(w
        .b
        .resume_with_old_folder_password(&cfg, NEW_A, Some(WRONG), &silent())
        .is_err());
    assert_eq!(std::fs::read(&guard).unwrap(), saved);
    assert!(w
        .b
        .resume_with_old_folder_password(&cfg, NEW_A, Some(KEY), &silent())
        .unwrap()
        .is_none());
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa de B na sessão"));
    assert!(asides_in(guard.parent().unwrap(), "b.sqlite3-guarda").is_empty());
    assert_no_password(&w.b);
    // Na mesma sessão: A troca de novo; B digita a nova, a anterior é a da
    // sessão.
    assert_eq!(rotate(&mut w.a, NEW_A, NEW_5), 5);
    add_task(&mut w.b, "Tarefa de B depois");
    sync_with(&mut w.b, NEW_5).unwrap();
    assert!(asides_in(guard.parent().unwrap(), "b.sqlite3-guarda").is_empty());
    assert!(has_task(&w.b, "Tarefa de B depois"));
}

/// V5: o espelho da cópia desligado; a linha fica. O espelho volta sem o
/// arquivo; a linha sai.
#[test]
fn p4s_row_kept_while_mirror_unreachable() {
    let mut w = world();
    let second = w.dir.path().join("Pendrive");
    std::fs::create_dir_all(&second).unwrap();
    let mut cfg = w.a.load_intranet_config().unwrap();
    cfg.folder_files = vec![
        w.files()[0].clone(),
        second.join("ponte-sync.ponte").display().to_string(),
    ];
    w.a.save_intranet_config(&cfg).unwrap();
    sync_with(&mut w.a, KEY).unwrap();
    assert!(g(&second, 3).is_file());
    let aside = sharedfolder::keep_aside(&g(&second, 3)).unwrap();
    sync_with(&mut w.a, KEY).unwrap();
    assert_eq!(row_of(&w.a, &aside), Some(true));
    // O espelho sai do alcance.
    let away = w.dir.path().join("Pendrive-fora");
    std::fs::rename(&second, &away).unwrap();
    let _ = sync_with(&mut w.a, KEY);
    assert_eq!(
        row_of(&w.a, &aside),
        Some(true),
        "espelho fora: a linha fica"
    );
    // Volta, sem a cópia.
    std::fs::rename(&away, &second).unwrap();
    std::fs::remove_file(&aside).unwrap();
    sync_with(&mut w.a, KEY).unwrap();
    assert_eq!(
        row_of(&w.a, &aside),
        Some(true),
        "uma listagem só não basta (conserto 3)"
    );
    hooks::days_ahead(1);
    sync_with(&mut w.a, KEY).unwrap();
    assert_eq!(row_of(&w.a, &aside), None, "comprovadamente ausente: sai");
}

/// V5: com linhas em `aside_copies` e `rotation_plan`, o retrato, a cópia
/// portátil, a exportação aberta e `--export-state` não contêm nenhuma das
/// duas.
#[test]
fn p4s_password_tables_never_leave_the_library() {
    let mut w = world();
    let aside = old_writer_copy_kept_by_a(&mut w);
    assert_eq!(row_of(&w.a, &aside), Some(true));
    // Um plano pela metade (queda logo depois do passo 1).
    hooks::at("plano", || anyhow::bail!("queda simulada"));
    let cfg = w.a.load_intranet_config().unwrap();
    assert!(w
        .a
        .rotate_folder_password(&cfg, NEW_A, NEW_5, &silent())
        .is_err());
    let plan: i64 =
        w.a.conn
            .query_row("SELECT count(*) FROM rotation_plan", [], |r| r.get(0))
            .unwrap();
    assert_eq!(plan, 1);
    let secrets: Vec<Vec<u8>> = {
        let mut all: Vec<Vec<u8>> = vec![KEY.into(), NEW_5.into()];
        for sql in [
            "SELECT payload FROM rotation_plan",
            "SELECT password FROM aside_copies WHERE password IS NOT NULL",
        ] {
            let mut statement = w.a.conn.prepare(sql).unwrap();
            let rows: Vec<Vec<u8>> = statement
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            all.extend(rows);
        }
        all
    };
    let leaks = |what: &str, bytes: &[u8]| {
        for name in ["aside_copies", "rotation_plan"] {
            assert!(
                !bytes.windows(name.len()).any(|win| win == name.as_bytes()),
                "{what} leva {name}"
            );
        }
        for secret in &secrets {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|win| win == secret.as_slice()),
                "{what} leva uma senha ou uma linha selada"
            );
        }
    };
    // O retrato (o que vai para a pasta).
    let snapshot = w.a.export_snapshot().unwrap();
    leaks("o retrato", &serde_json::to_vec(&snapshot).unwrap());
    let copy = sharedfolder::read(&g(&w.folder, 4), NEW_A)
        .unwrap()
        .unwrap();
    leaks(
        "a cópia da pasta",
        &serde_json::to_vec(&copy.payload.snapshot).unwrap(),
    );
    // A cópia portátil.
    let db = w.dir.path().join("a.sqlite3");
    let portable = w.dir.path().join("copia.pontecopia");
    crate::portable_copy::export(&db, &portable, "senha-da-copia-portatil").unwrap();
    let other = w.dir.path().join("outro").join("PonteProj");
    std::fs::create_dir_all(&other).unwrap();
    let now =
        chrono::NaiveDateTime::parse_from_str("2026-11-22 10:15:00", "%Y-%m-%d %H:%M:%S").unwrap();
    let built = crate::portable_copy::import(
        &portable,
        "senha-da-copia-portatil",
        &crate::recovery::Place::new(Some(&other), &other),
        now,
    )
    .unwrap();
    let restored = Store::open(&crate::paths::db_path_in(&built.folder)).unwrap();
    for table in ["aside_copies", "rotation_plan"] {
        let rows: i64 = restored
            .conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(0);
        assert_eq!(rows, 0, "a cópia portátil leva {table}");
    }
    leaks(
        "a cópia portátil",
        &serde_json::to_vec(&restored.export_snapshot().unwrap()).unwrap(),
    );
    // A exportação aberta.
    let target = w.dir.path().join("exportacao");
    std::fs::create_dir_all(&target).unwrap();
    crate::open_export::export_open(&w.a, &target, &|_| {}, &|| false).unwrap();
    fn walk(dir: &Path, out: &mut Vec<u8>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.extend(path.display().to_string().into_bytes());
                out.extend(std::fs::read(&path).unwrap());
            }
        }
    }
    let mut exported = Vec::new();
    walk(&target, &mut exported);
    leaks("a exportação aberta", &exported);
    // --export-state.
    let answer = crate::state_export::export(
        &w.a,
        &crate::state_export::CliOptions {
            filter: crate::state_export::Filter::All,
            with_text: true,
            output: String::new(),
        },
    )
    .unwrap();
    leaks("--export-state", &serde_json::to_vec(&answer).unwrap());
}

// ------------------------------------------------- P4s, segunda revisão --

/// Conserto 1: o espelho com uma cópia à parte de antes do registro está
/// fora na primeira troca depois da troca de senha. A varredura só conta
/// feita quando alcança tudo: com o espelho de volta, a cópia ganha a linha
/// com a senha, e só depois a senha anterior sai.
#[test]
fn p4s2_mirror_away_at_first_sync_keeps_previous_until_scanned() {
    let mut w = world();
    let second = w.dir.path().join("Pendrive");
    std::fs::create_dir_all(&second).unwrap();
    let files = vec![
        w.files()[0].clone(),
        second.join("ponte-sync.ponte").display().to_string(),
    ];
    for store in [&mut w.a, &mut w.b] {
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.folder_files = files.clone();
        store.save_intranet_config(&cfg).unwrap();
    }
    sync_with(&mut w.a, KEY).unwrap();
    sync_with(&mut w.b, KEY).unwrap();
    assert!(g(&second, 3).is_file());
    // Uma cópia à parte de antes do registro, selada com a senha 3.
    let old = sharedfolder::keep_aside(&g(&second, 3)).unwrap();
    sharedfolder::take_kept();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    type_key(&mut w.b, NEW_A);
    let away = w.dir.path().join("Pendrive-fora");
    std::fs::rename(&second, &away).unwrap();
    let _ = sync_with(&mut w.b, NEW_A);
    std::fs::rename(&away, &second).unwrap();
    hooks::days_ahead(15);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(
        row_of(&w.b, &old),
        Some(true),
        "a cópia do espelho que voltou ganhou a linha com a senha"
    );
    assert_eq!(w.b.aside_copy_password(&old).unwrap().as_deref(), Some(KEY));
    hooks::days_ahead(30);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(previous_of(&w.b).is_empty(), "depois, a senha anterior sai");
}

/// Conserto 2: a cópia guardada à parte na finalização de uma troca de
/// senha que parou depois entra no registro mesmo assim.
#[test]
fn p4s2_copy_kept_by_a_stopped_rotation_is_registered() {
    let mut w = world();
    let f = w.folder.clone();
    let before = std::fs::read(g(&f, 3)).unwrap();
    add_task(&mut w.b, "Tarefa do escritor no meio");
    sync_with(&mut w.b, KEY).unwrap();
    let in_flight = std::fs::read(g(&f, 3)).unwrap();
    std::fs::write(g(&f, 3), before).unwrap();
    let (late, g3) = (in_flight.clone(), g(&f, 3));
    hooks::at("sem-volta", move || {
        std::fs::write(&g3, &late)?;
        Ok(())
    });
    hooks::at("fim", || Err(anyhow::anyhow!("parada de teste")));
    let cfg = w.a.load_intranet_config().unwrap();
    assert!(w
        .a
        .rotate_folder_password(&cfg, KEY, NEW_A, &silent())
        .is_err());
    let aside = asides_in(&f, "ponte-sync")
        .into_iter()
        .find(|p| std::fs::read(p).ok().as_ref() == Some(&in_flight))
        .expect("a cópia ficou à parte na finalização");
    assert_eq!(row_of(&w.a, &aside), Some(true));
}

/// Conserto 8: "Continuar sem ela" cuja retomada falhou não vale para a
/// troca seguinte.
#[test]
fn p4s2_continue_without_dropped_when_its_resume_fails() {
    let mut w = world();
    remember_off(&mut w.b);
    sync_with(&mut w.b, KEY).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let mut w = reopen_b(w);
    let guard = w.b.guard_copy_path().unwrap();
    let saved = std::fs::read(&guard).unwrap();
    assert!(error_of(sync_with(&mut w.b, NEW_A)).contains(crate::rotation::ASK_GUARD));
    hooks::at("retomada", || Err(anyhow::anyhow!("falha de teste")));
    let cfg = w.b.load_intranet_config().unwrap();
    assert!(w
        .b
        .resume_with_old_folder_password(&cfg, NEW_A, None, &silent())
        .is_err());
    assert!(error_of(sync_with(&mut w.b, NEW_A)).contains(crate::rotation::ASK_GUARD));
    assert_eq!(
        std::fs::read(&guard).unwrap(),
        saved,
        "nada guardado à parte"
    );
}

/// Conserto 6: no computador, uma leitura da guarda que falhou agora pede
/// nova tentativa, nunca a senha anterior; a senha anterior fica.
#[test]
fn p4s2_guard_read_failing_now_is_retried_not_asked() {
    let mut w = world();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    type_key(&mut w.b, NEW_A);
    hooks::at("guarda-anterior", || {
        Err(std::io::Error::other("arquivo preso").into())
    });
    let error = error_of(sync_with(&mut w.b, NEW_A));
    assert!(!error.contains(crate::rotation::ASK_GUARD), "{error}");
    assert_eq!(previous_of(&w.b), KEY);
    sync_with(&mut w.b, NEW_A).unwrap();
    let guard = w.b.guard_copy_path().unwrap();
    assert!(matches!(sharedfolder::read(&guard, NEW_A), Ok(Some(_))));
}

/// V5: desligar "Guardar a senha" apaga as senhas do registro e as
/// tentativas; as linhas ficam.
#[test]
fn p4s2_remember_off_forgets_registry_passwords() {
    let mut w = world();
    let aside = old_writer_copy_kept_by_a(&mut w);
    assert_eq!(row_of(&w.a, &aside), Some(true));
    remember_off(&mut w.a);
    assert_eq!(row_of(&w.a, &aside), Some(false), "a linha fica, sem senha");
    let tried: i64 =
        w.a.conn
            .query_row(
                "SELECT count(*) FROM aside_copies WHERE tried IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(tried, 0);
    assert_no_password(&w.a);
}

// ------------------------------------------------- P4s, terceira revisão --

/// Ajuste 1: uma cópia de espelho que não abre com nenhuma senha não é
/// reaberta pela varredura seguinte (espelho fora: a varredura se repete).
#[test]
fn p4s3_unopened_mirror_copy_not_reopened_by_next_scan() {
    let mut w = world();
    let second = w.dir.path().join("Pendrive");
    std::fs::create_dir_all(&second).unwrap();
    let files = vec![
        w.files()[0].clone(),
        second.join("ponte-sync.ponte").display().to_string(),
    ];
    for store in [&mut w.a, &mut w.b] {
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.folder_files = files.clone();
        store.save_intranet_config(&cfg).unwrap();
    }
    sync_with(&mut w.a, KEY).unwrap();
    sync_with(&mut w.b, KEY).unwrap();
    assert_eq!(rotate(&mut w.a, KEY, NEW_A), 4);
    let alien = w
        .folder
        .join("ponte-sync-g3-divergente-00000000000000bb.ponte");
    let lineage = w.b.load_intranet_config().unwrap().folder_lineage;
    sharedfolder::write_for_test(
        &alien,
        WRONG,
        &sharedfolder::WriteRequest {
            lineage: &lineage,
            revision: 1,
            writer: "c",
            writer_name: "Servidor C",
            schema_version: 23,
        },
        3,
        4,
        "",
        "",
    );
    type_key(&mut w.b, NEW_A);
    std::fs::rename(&second, w.dir.path().join("Pendrive-fora")).unwrap();
    let _ = sync_with(&mut w.b, NEW_A);
    let first = hooks::opens(&alien);
    assert!(first > 0);
    let _ = sync_with(&mut w.b, NEW_A);
    assert_eq!(hooks::opens(&alien), first, "reaberta");
    assert_eq!(row_of(&w.b, &alien), None);
}

/// Ajuste 2: "Guardar a senha" desligado no meio de uma troca: a senha não
/// é gravada no registro.
#[test]
fn p4s3_remember_turned_off_during_sync_writes_no_password() {
    let mut w = world();
    let guard = w.b.guard_copy_path().unwrap();
    let aside = sharedfolder::keep_aside(&guard).unwrap();
    let db = w.dir.path().join("b.sqlite3");
    hooks::at("antes-do-registro", move || {
        let mut other = Store::open(&db)?;
        let mut cfg = other.load_intranet_config()?;
        cfg.remember_folder_key = false;
        other.save_intranet_config(&cfg)
    });
    sync_with(&mut w.b, KEY).unwrap();
    assert_ne!(row_of(&w.b, &aside), Some(true));
    assert_no_password(&w.b);
}
