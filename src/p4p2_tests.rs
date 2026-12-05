//! P4p2 (`desenho-fechamento-v4.md` §7.2; RF11, RF16, RF17; V1, V2, V6): a
//! troca de senha da pasta, no computador, do ponto sem volta em diante. A
//! finalização do destino novo (refeita do acervo e do destino anterior de
//! agora), os marcadores selados com a senha nova, a "senha da última
//! sincronização", a leitura depois da troca, duas trocas que terminaram sem
//! se ver, a espera e a saída de uma troca em preparo, e o texto da tela.
#![allow(clippy::all)]

use crate::intranet::{FolderSyncReport, IntranetConfig, IntranetMode};
use crate::rotation::{hooks, RotationOutcome};
use crate::sharedfolder::{self, Found, WriteRequest};
use crate::storage::Store;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A senha 3 (a de partida), a 4 (de A) e a 5 (a segunda troca de A).
const KEY: &str = "senha-atual-de-teste";
const NEW_A: &str = "senha-nova-de-A-123";
const NEW_5: &str = "senha-quinta-de-teste";
const NEW_B: &str = "senha-nova-de-B-456";
const OTHER: &str = "senha-de-outro-aparelho";
const CLOUD: &str = "Também pode ser que a nuvem ainda não tenha terminado de sincronizar esta pasta: espere e tente de novo antes de mudar a senha.";
const CHANGED: &str = "A senha da pasta mudou em outro aparelho. Digite a senha nova em Ajustes ▸ Equipe e sincronização; nada foi gravado.";
const OLD_COPY: &str = "Um aparelho gravou na pasta com a senha antiga depois da troca. A cópia foi guardada à parte em";

// ---------------------------------------------------------------- helpers --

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

/// Uma troca pela pasta com a senha `key`, como a janela a pede.
fn sync_with(store: &mut Store, key: &str) -> anyhow::Result<FolderSyncReport> {
    let cfg = store.load_intranet_config().unwrap();
    store.sync_with_folders(&cfg, key, false, &silent())
}

/// A pessoa digita `key` em Ajustes ▸ Equipe e sincronização.
fn type_key(store: &mut Store, key: &str) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_key = key.into();
    store.save_intranet_config(&cfg).unwrap();
}

fn rotate(store: &mut Store, key: &str, nova: &str) -> anyhow::Result<RotationOutcome> {
    let cfg = store.load_intranet_config().unwrap();
    store.rotate_folder_password(&cfg, key, nova, &silent())
}

/// O destino de uma troca de senha que terminou.
fn finished(outcome: anyhow::Result<RotationOutcome>) -> u32 {
    match outcome {
        Ok(RotationOutcome::Concluida { destino, .. }) => destino,
        Ok(RotationOutcome::Preparada { destino, .. }) => {
            panic!("parou no destino {destino} em preparo")
        }
        Ok(RotationOutcome::Desfeita { message }) => panic!("desfeita: {message}"),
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

/// O `em_preparo` da cópia em `path` aberta com `password`, se abrir.
fn preparation(path: &Path, password: &str) -> Option<String> {
    match sharedfolder::read_any(path, password) {
        Ok(Some(Found::Copy(copy))) => Some(copy.header.em_preparo),
        _ => None,
    }
}

/// O nome para onde aponta o marcador em `path`, aberto com `password`.
fn marker_to(path: &Path, password: &str) -> Option<String> {
    match sharedfolder::read_any(path, password) {
        Ok(Some(Found::Moved { moved_to, .. })) => Some(moved_to),
        _ => None,
    }
}

/// Os títulos das tarefas da cópia em `path`, aberta com `password`.
fn tasks_in(path: &Path, password: &str) -> Vec<String> {
    let copy = sharedfolder::read(path, password).unwrap().unwrap();
    copy.payload
        .snapshot
        .tasks
        .iter()
        .map(|t| t.title.clone())
        .collect()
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

fn floor(store: &Store) -> u32 {
    store.floor(&lineage(store)).unwrap().destino
}

fn has_plan(store: &Store) -> bool {
    store
        .conn
        .query_row("SELECT count(*) FROM rotation_plan", [], |r| {
            r.get::<_, i64>(0)
        })
        .is_ok_and(|n| n > 0)
}

/// Uma cópia de nível 3 do destino `destino`, selada com `password`, como
/// outro aparelho a gravaria.
fn foreign_at(path: &Path, password: &str, lineage: &str, destino: u32, points_to: &str) {
    sharedfolder::write_for_test(
        path,
        password,
        &WriteRequest {
            lineage,
            revision: 1,
            writer: "outro-aparelho",
            writer_name: "Servidor L",
            schema_version: 23,
        },
        3,
        destino,
        "",
        points_to,
    );
}

/// A e B em dia numa pasta nova de um espelho, no destino 3, com a senha 3.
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

/// O trabalho de `store` que só a guarda dele tem: gravado no `-g3` e depois
/// perdido pela nuvem antes que outro aparelho o lesse.
fn work_only_in_guard(w: &mut World, title: &str) {
    let before = std::fs::read(g(&w.folder, 3)).unwrap();
    add_task(&mut w.b, title);
    sync_with(&mut w.b, KEY).unwrap();
    std::fs::write(g(&w.folder, 3), before).unwrap();
}

// ------------------------------------------------- finalization, markers --

/// RF11: C, com a senha antiga, leu o `-g3` antes da troca e a gravação
/// dele chega depois dos marcadores. O `-g4` fica intacto; a cópia de C é
/// guardada à parte, nunca juntada, e o marcador volta ao lugar.
#[test]
fn p4_rotation_new_destination_old_writer_in_flight() {
    let mut w = world();
    let f = w.folder.clone();
    let before = std::fs::read(g(&f, 3)).unwrap();
    add_task(&mut w.b, "Tarefa de C em voo");
    sync_with(&mut w.b, KEY).unwrap();
    let in_flight = std::fs::read(g(&f, 3)).unwrap();
    std::fs::write(g(&f, 3), before).unwrap();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    std::fs::write(g(&f, 3), &in_flight).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains(OLD_COPY)),
        "{:?}",
        report.notes
    );
    assert!(!has_task(&w.a, "Tarefa de C em voo"));
    assert!(!tasks_in(&g(&f, 4), NEW_A).contains(&"Tarefa de C em voo".to_owned()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert_eq!(floor(&w.a), 4);
}

/// N1: E, novo, só com a senha 4, aponta para `ponte-sync.ponte` e entra:
/// o marcador está selado com a senha nova.
#[test]
fn p4_new_device_with_only_new_password_joins_by_configured_name() {
    let mut w = world();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    for name in [
        "ponte-sync.ponte",
        "ponte-sync-formato9.ponte",
        "ponte-sync-g3.ponte",
    ] {
        assert_eq!(
            marker_to(&w.folder.join(name), NEW_A).as_deref(),
            Some("ponte-sync-g4.ponte"),
            "{name}"
        );
        assert!(marker_to(&w.folder.join(name), KEY).is_none(), "{name}");
    }
    let mut e = Store::open(&w.dir.path().join("e.sqlite3")).unwrap();
    e.save_intranet_config(&folder_config("Servidor E", w.files(), NEW_A))
        .unwrap();
    sync_with(&mut e, NEW_A).unwrap();
    assert_eq!(lineage(&e), lineage(&w.a));
    assert!(!e.list_documents("").unwrap().is_empty());
    assert_eq!(floor(&e), 4);
}

/// N1: B, desligado durante 3 → 4 → 5. Com a senha 4 digitada antes, a
/// mensagem da senha intermediária, e nada gravado. Com a 5, B entra no
/// `-g5`: a guarda dele (senha 3) é doadora, e a fila chega lá.
#[test]
fn p4_device_that_missed_one_rotation_joins() {
    let mut w = world();
    let f = w.folder.clone();
    work_only_in_guard(&mut w, "Tarefa só na guarda de B");
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    assert_eq!(finished(rotate(&mut w.a, NEW_A, NEW_5)), 5);
    add_task(&mut w.b, "Tarefa da fila de B");
    type_key(&mut w.b, NEW_A);
    let before = folder_bytes(&f);
    let error = error_of(sync_with(&mut w.b, NEW_A));
    assert!(
        error.contains("A senha digitada não abre o arquivo atual da pasta (ponte-sync-g5.ponte). Digite a senha mais recente.")
            && error.contains(CLOUD),
        "{error}"
    );
    assert_eq!(folder_bytes(&f), before);
    assert_eq!(floor(&w.b), 3);
    type_key(&mut w.b, NEW_5);
    assert_eq!(
        w.b.load_intranet_config().unwrap().folder_key_previous,
        KEY,
        "digitar senhas seguidas não substitui a da última sincronização"
    );
    sync_with(&mut w.b, NEW_5).unwrap();
    assert_eq!(floor(&w.b), 5);
    assert!(has_task(&w.b, "Tarefa só na guarda de B"));
    assert!(has_task(&w.b, "Tarefa da fila de B"));
    sync_with(&mut w.a, NEW_5).unwrap();
    assert!(has_task(&w.a, "Tarefa só na guarda de B"));
    assert!(has_task(&w.a, "Tarefa da fila de B"));
}

/// N1: depois que todos sincronizaram com a senha nova e descartaram a
/// anterior, quem aponta para `ponte-sync.ponte` continua sincronizando, e
/// um leitor antigo continua recusando (o nível em claro do marcador).
#[test]
fn p4_markers_still_followed_after_previous_password_discarded() {
    let mut w = world();
    let f = w.folder.clone();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    // P4s: B já a descartou (nenhum arquivo local dependia dela); A a
    // descarta aqui.
    assert!(w
        .b
        .load_intranet_config()
        .unwrap()
        .folder_key_previous
        .is_empty());
    for store in [&mut w.a, &mut w.b] {
        let mut cfg = store.load_intranet_config().unwrap();
        cfg.folder_key_previous.clear();
        store.save_intranet_config(&cfg).unwrap();
    }
    add_task(&mut w.a, "Tarefa depois do descarte");
    sync_with(&mut w.a, NEW_A).unwrap();
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa depois do descarte"));
    let raiz = f.join("ponte-sync.ponte");
    assert_eq!(
        marker_to(&raiz, NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    let hint = sharedfolder::read_hint(&raiz).unwrap();
    assert!(
        hint.level > sharedfolder::PROOF_LEVEL,
        "um leitor antigo recusa pelo nível"
    );
    assert!(sharedfolder::read_any(&raiz, KEY).is_err());
}

/// Um aparelho 0.54 só com a senha 3 depois da troca para 4: a mensagem da
/// senha, com a frase da réplica; nada gravado, o piso e a fila ficam.
#[test]
fn p4_old_password_device_gets_clear_message_from_hint() {
    let mut w = world();
    let f = w.folder.clone();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    add_task(&mut w.b, "Tarefa de B com a senha antiga");
    let before = folder_bytes(&f);
    let error = error_of(sync_with(&mut w.b, KEY));
    assert!(error.contains(CHANGED) && error.contains(CLOUD), "{error}");
    assert_eq!(folder_bytes(&f), before);
    assert_eq!(floor(&w.b), 3);
    assert_eq!(w.b.list_offline_outbox().unwrap().len(), 1);
}

/// N2: L, com a senha 3, grava em `ponte-sync.ponte` um marcador de destino
/// 9 selado com a 3. A e B (senha 4) seguem no `-g4`, o piso fica em 4, o
/// aviso cita o arquivo, e o marcador é recolocado.
#[test]
fn p4_previous_password_marker_never_raises_floor() {
    let mut w = world();
    let f = w.folder.clone();
    let lineage = lineage(&w.a);
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    let raiz = f.join("ponte-sync.ponte");
    foreign_at(&raiz, KEY, &lineage, 9, "ponte-sync-g9.ponte");
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains("ponte-sync.ponte")),
        "{:?}",
        report.notes
    );
    add_task(&mut w.a, "Tarefa depois do marcador alheio");
    sync_with(&mut w.a, NEW_A).unwrap();
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa depois do marcador alheio"));
    assert_eq!((floor(&w.a), floor(&w.b)), (4, 4));
    assert_eq!(
        marker_to(&raiz, NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert!(!g(&f, 9).exists());
}

/// V1: A troca de 3 para 4; B só tem a 3. L, com a 3, grava `-g9`, cópia da
/// linhagem, finalizada. O piso de B fica em 3, B não grava em `-g9`, e o
/// que B vê cita `-g9` com a mensagem do V1. Com a senha 4, B entra no `-g4`.
#[test]
fn p4_old_password_higher_destination_never_raises_laggard_floor() {
    let mut w = world();
    let f = w.folder.clone();
    let lineage = lineage(&w.a);
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    foreign_at(&g(&f, 9), KEY, &lineage, 9, "");
    let g9 = std::fs::read(g(&f, 9)).unwrap();
    let error = error_of(sync_with(&mut w.b, KEY));
    assert!(
        error.contains("ponte-sync-g9.ponte abre com a senha que este computador já usava, mas diz ser de uma troca de senha que este computador não recebeu"),
        "{error}"
    );
    assert_eq!(floor(&w.b), 3);
    assert_eq!(std::fs::read(g(&f, 9)).unwrap(), g9);
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(floor(&w.b), 4);
    assert_eq!(std::fs::read(g(&f, 9)).unwrap(), g9);
}

/// Um `-g9` com o cabeçalho em claro de destino 9 e o corpo que não abre: a
/// pasta segue no `-g4`, e a próxima troca de senha vai para 10.
#[test]
fn p4_forged_hint_never_redirects() {
    let mut w = world();
    let f = w.folder.clone();
    let lineage = lineage(&w.a);
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    foreign_at(&g(&f, 9), OTHER, &lineage, 9, "");
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    add_task(&mut w.a, "Tarefa com o -g9 forjado");
    sync_with(&mut w.a, NEW_A).unwrap();
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa com o -g9 forjado"));
    assert_eq!((floor(&w.a), floor(&w.b)), (4, 4));
    assert_eq!(finished(rotate(&mut w.a, NEW_A, NEW_5)), 10);
}

/// V2: A e B trocam a senha com réplicas que não se veem; o Drive deixa o
/// `-g4` de A e o de B como `-g4 (1)`. A segue e avisa do irmão; B para com
/// a mensagem de duas trocas, sem gravar; com a senha de A, B entra no
/// `-g4`, a guarda dele (senha de B) é doadora, e o irmão fica.
#[test]
fn p4_two_rotations_unseen_both_finish_message_and_exit() {
    let mut w = world();
    let f = w.folder.clone();
    let replica = w.dir.path().join("Replica-B");
    std::fs::create_dir_all(&replica).unwrap();
    for name in files_in(&f) {
        std::fs::copy(f.join(&name), replica.join(&name)).unwrap();
    }
    let mut cfg = w.b.load_intranet_config().unwrap();
    cfg.folder_files = vec![replica.join("ponte-sync.ponte").display().to_string()];
    w.b.save_intranet_config(&cfg).unwrap();
    add_task(&mut w.b, "Tarefa criada por B na troca dele");
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    assert_eq!(finished(rotate(&mut w.b, KEY, NEW_B)), 4);
    let sibling = f.join("ponte-sync-g4 (1).ponte");
    std::fs::copy(g(&replica, 4), &sibling).unwrap();
    let mut cfg = w.b.load_intranet_config().unwrap();
    cfg.folder_files = w.files();
    w.b.save_intranet_config(&cfg).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("ponte-sync-g4 (1).ponte")),
        "{:?}",
        report.notes
    );
    let before = folder_bytes(&f);
    let error = error_of(sync_with(&mut w.b, NEW_B));
    assert!(
        error.contains("Duas trocas de senha foram feitas ao mesmo tempo, em aparelhos que não se viam, e a pasta ficou com a senha definida no outro aparelho. Digite neste computador a senha definida lá; o trabalho deste computador entra a partir da cópia de segurança dele."),
        "{error}"
    );
    assert_eq!(folder_bytes(&f), before);
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa criada por B na troca dele"));
    assert_eq!(floor(&w.b), 4);
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(has_task(&w.a, "Tarefa criada por B na troca dele"));
    assert!(sibling.exists());
}

// ---------------------------------------------------- preparation (V6) --

/// V6: C recebe a senha nova antes do passo 4 de A. C não adota o `-g4` em
/// preparo, não lê o `-g3` com a senha anterior, para com a mensagem e não
/// grava nada; depois da finalização, adota.
#[test]
fn p4_pending_destination_never_adopted_by_others() {
    let mut w = world();
    let f = w.folder.clone();
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
    type_key(&mut w.b, NEW_A);
    add_task(&mut w.b, "Tarefa de C na espera");
    let before = folder_bytes(&f);
    let error = error_of(sync_with(&mut w.b, NEW_A));
    assert!(
        error.contains(
            "Uma troca de senha está em andamento em outro aparelho; tente de novo em instantes."
        ),
        "{error}"
    );
    assert_eq!(folder_bytes(&f), before);
    assert_eq!(floor(&w.b), 3);
    // A volta e termina: a configuração de A já tem a senha nova.
    assert_eq!(w.a.load_intranet_config().unwrap().folder_key, NEW_A);
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(!has_plan(&w.a));
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    sync_with(&mut w.b, NEW_A).unwrap();
    assert_eq!(floor(&w.b), 4);
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(has_task(&w.a, "Tarefa de C na espera"));
}

/// V6: A para entre os passos 3 e 4 e some. Três dias depois, C vê a saída,
/// digita de novo a senha anterior e segue no `-g3`; o aviso diz que o
/// arquivo em preparo pode ser apagado, e a pessoa o apaga. A volta: o passo
/// 4 grava o `-g4` de novo, o 5 junta o que C gravou no `-g3`, e C recebe a
/// mensagem da senha mudada.
#[test]
fn p4_forgotten_preparation_message_card_and_rewrite() {
    let mut w = world();
    let f = w.folder.clone();
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    hooks::days_ahead(4);
    type_key(&mut w.b, NEW_A);
    let error = error_of(sync_with(&mut w.b, NEW_A));
    assert!(
        error.contains("Uma troca de senha começou em")
            && error.contains("em outro aparelho e não terminou. Se aquele aparelho não voltar, digite de novo a senha anterior em Ajustes ▸ Equipe e sincronização: a pasta continua com ela."),
        "{error}"
    );
    type_key(&mut w.b, KEY);
    add_task(&mut w.b, "Tarefa de C enquanto A sumiu");
    let report = sync_with(&mut w.b, KEY).unwrap();
    assert!(
        report.notes.iter().any(|n| n
            .contains("ponte-sync-g4.ponte é de uma troca de senha que começou em")
            && n.contains("Nenhum aparelho o usa; ele pode ser apagado.")),
        "{:?}",
        report.notes
    );
    std::fs::remove_file(g(&f, 4)).unwrap();
    hooks::days_ahead(0);
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(!has_plan(&w.a));
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    assert!(has_task(&w.a, "Tarefa de C enquanto A sumiu"));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    let error = error_of(sync_with(&mut w.b, KEY));
    assert!(error.contains(CHANGED), "{error}");
}

// ------------------------------------------------- around the markers --

/// Passo 5: B grava o `-g3` com a senha anterior entre a finalização e o
/// marcador de A. O marcador encontra o nome mudado, o plano relê, junta e
/// põe o marcador.
#[test]
fn p4_concurrent_write_before_stub_is_merged() {
    let World {
        dir: _dir,
        folder: f,
        mut a,
        b,
    } = world();
    let b = Rc::new(RefCell::new(b));
    let b_in = b.clone();
    hooks::at("antes-dos-marcadores", move || {
        let mut b = b_in.borrow_mut();
        add_task(&mut b, "Tarefa de B no intervalo");
        sync_with(&mut b, KEY).map(|_| ())
    });
    assert_eq!(finished(rotate(&mut a, KEY, NEW_A)), 4);
    assert!(has_task(&a, "Tarefa de B no intervalo"));
    assert!(tasks_in(&g(&f, 4), NEW_A).contains(&"Tarefa de B no intervalo".to_owned()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert!(!has_plan(&a));
}

/// Carry-over de P4p1: a finalização refaz o `-g4` do acervo e do `-g3` de
/// agora, não da cópia em preparo: o que B gravou entre o preparo e o ponto
/// sem volta entra.
#[test]
fn p4p2_finalization_takes_what_was_written_after_preparation() {
    let World {
        dir: _dir,
        folder: f,
        mut a,
        b,
    } = world();
    let b = Rc::new(RefCell::new(b));
    let b_in = b.clone();
    hooks::at("gravada", move || {
        let mut b = b_in.borrow_mut();
        add_task(&mut b, "Tarefa de B depois do preparo");
        sync_with(&mut b, KEY).map(|_| ())
    });
    assert_eq!(finished(rotate(&mut a, KEY, NEW_A)), 4);
    assert!(tasks_in(&g(&f, 4), NEW_A).contains(&"Tarefa de B depois do preparo".to_owned()));
    assert!(has_task(&a, "Tarefa de B depois do preparo"));
}

/// RF11: uma cópia gravada com a senha anterior num nome antigo, depois do
/// marcador, fica à parte e nunca é juntada; o marcador volta.
#[test]
fn p4_old_password_copy_after_stub_never_merged() {
    let mut w = world();
    let f = w.folder.clone();
    let lineage = lineage(&w.a);
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    foreign_at(&g(&f, 3), KEY, &lineage, 3, "");
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(
        report.notes.iter().any(|n| n.contains(OLD_COPY)),
        "{:?}",
        report.notes
    );
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert_eq!(floor(&w.a), 4);
    assert!(!w.a.list_documents("").unwrap().is_empty());
}

/// A guarda deste aparelho, selada com a senha anterior, é lida com a senha
/// da última sincronização depois que a pessoa digita a nova: o que só ela
/// tinha entra.
#[test]
fn p4_local_guard_and_pending_read_with_previous_password() {
    let mut w = world();
    work_only_in_guard(&mut w, "Tarefa que só a guarda de B tem");
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    type_key(&mut w.b, NEW_A);
    assert_eq!(w.b.load_intranet_config().unwrap().folder_key_previous, KEY);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa que só a guarda de B tem"));
    // A guarda foi juntada: não fica uma cópia à parte dela.
    let guard = w.b.guard_copy_path().unwrap();
    let dir = guard.parent().unwrap();
    assert!(
        !files_in(dir)
            .iter()
            .any(|n| n.contains("guarda-divergente")),
        "{:?}",
        files_in(dir)
    );
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(has_task(&w.a, "Tarefa que só a guarda de B tem"));
}

/// Carry-over de P4p1: depois do ponto sem volta, um plano que não se lê
/// nunca é descartado nem desistido; a cópia em preparo fica.
#[test]
fn p4p2_unreadable_plan_after_point_of_no_return_is_kept() {
    let mut w = world();
    let f = w.folder.clone();
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    w.a.conn
        .execute("UPDATE rotation_plan SET payload=x'00'", [])
        .unwrap();
    let _ = sync_with(&mut w.a, NEW_A);
    assert!(has_plan(&w.a));
    assert!(w.a.give_up_folder_rotation().is_err());
    assert!(has_plan(&w.a));
    assert!(preparation(&g(&f, 4), NEW_A).is_some_and(|p| !p.is_empty()));
}

// ------------------------------------------------------------- screen --

/// O texto da tela nunca promete remover um aparelho, e diz o que a troca
/// faz e o que não faz.
#[test]
fn p4_text_never_promises_removal() {
    let text = crate::rotation::SCREEN_TEXT.join(" ");
    assert!(!text.to_lowercase().contains("remov"), "{text}");
    for sentence in [
        "Use uma senha que esta pasta nunca usou.",
        "Trocar a senha impede que um aparelho com a senha antiga leia o que for gravado daqui em diante. Para impedir que ele altere ou apague os arquivos da pasta, retire o acesso dele à pasta no Google Drive.",
    ] {
        assert!(text.contains(sentence), "{text}");
    }
}

// ----------------------------------------------------------- revisão --

const ASK_OLD: &str = "Outro aparelho gravou na pasta com a senha anterior durante a troca. Digite a senha anterior para que esse trabalho entre.";
const NOT_DONE: &str = "A troca de senha da pasta ainda não terminou";

/// Uma sessão nova de A (o acervo aberto de novo: a sessão se perde).
fn reopen_a(w: World) -> World {
    let World { dir, folder, a, b } = w;
    drop(a);
    let a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    World { dir, folder, a, b }
}

fn remember_off(store: &mut Store) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.remember_folder_key = false;
    store.save_intranet_config(&cfg).unwrap();
}

/// "Continuar a troca" com a senha anterior digitada, ou "Continuar sem
/// ela" (`None`).
fn with_old(store: &mut Store, key: &str, old: Option<&str>) -> anyhow::Result<RotationOutcome> {
    let cfg = store.load_intranet_config().unwrap();
    store
        .resume_with_old_folder_password(&cfg, key, old, &silent())
        .map(|o| o.expect("havia um plano"))
}

/// Revisão 1: o plano retomado e concluído dentro de uma sincronização
/// comum não deixa a configuração velha por cima da nova.
#[test]
fn p4p2_resume_in_normal_sync_keeps_new_password() {
    let mut w = world();
    hooks::at("gravada", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    assert!(has_plan(&w.a));
    add_task(&mut w.a, "Tarefa de A na troca retomada");
    sync_with(&mut w.a, KEY).unwrap();
    assert!(!has_plan(&w.a));
    let cfg = w.a.load_intranet_config().unwrap();
    assert_eq!(cfg.folder_key, NEW_A);
    // P4s: descartada na mesma troca, já que nada local depende dela.
    assert!(cfg.folder_key_previous.is_empty());
    sync_with(&mut w.a, NEW_A).unwrap();
}

/// Uma queda depois do passo `step` (3, 4 ou 5), numa sessão nova, retomada
/// por uma sincronização comum com a senha nova; com "Guardar a senha"
/// desligado, a senha anterior é pedida quando um nome anterior ainda a usa.
fn resume_after(step: &'static str, remember: bool) {
    let mut w = world();
    let f = w.folder.clone();
    if !remember {
        remember_off(&mut w.a);
    }
    add_task(&mut w.a, "Tarefa de A antes da troca");
    add_task(&mut w.b, "Tarefa de B antes da troca");
    sync_with(&mut w.b, KEY).unwrap();
    hooks::at(step, || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err(), "{step}");
    let mut w = reopen_a(w);
    match sync_with(&mut w.a, NEW_A) {
        Ok(_) => {}
        Err(error) if !remember && error.to_string().contains(ASK_OLD) => {
            assert_eq!(finished(with_old(&mut w.a, NEW_A, Some(KEY))), 4);
            sync_with(&mut w.a, NEW_A).unwrap();
        }
        Err(error) => panic!("{step}: {error:#}"),
    }
    assert!(!has_plan(&w.a), "{step}");
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte"),
        "{step}"
    );
    assert_eq!(floor(&w.a), 4);
    let cfg = w.a.load_intranet_config().unwrap();
    if remember {
        assert_eq!(cfg.folder_key, NEW_A);
        // P4s: descartada quando nada local depende dela.
        assert!(cfg.folder_key_previous.is_empty());
    } else {
        assert!(cfg.folder_key.is_empty() && cfg.folder_key_previous.is_empty());
    }
    let tasks = tasks_in(&g(&f, 4), NEW_A);
    for title in ["Tarefa de A antes da troca", "Tarefa de B antes da troca"] {
        assert!(tasks.contains(&title.to_owned()), "{step}: {tasks:?}");
    }
    type_key(&mut w.b, NEW_A);
    sync_with(&mut w.b, NEW_A).unwrap();
    assert!(has_task(&w.b, "Tarefa de A antes da troca"));
}

#[test]
fn p4p2_resume_after_step_3_remembered() {
    resume_after("sem-volta", true);
}

#[test]
fn p4p2_resume_after_step_3_not_remembered() {
    resume_after("sem-volta", false);
}

#[test]
fn p4p2_resume_after_step_4_remembered() {
    resume_after("antes-dos-marcadores", true);
}

#[test]
fn p4p2_resume_after_step_4_not_remembered() {
    resume_after("antes-dos-marcadores", false);
}

#[test]
fn p4p2_resume_after_step_5_remembered() {
    resume_after("depois-dos-marcadores", true);
}

#[test]
fn p4p2_resume_after_step_5_not_remembered() {
    resume_after("depois-dos-marcadores", false);
}

/// Revisão 2: sessão nova sem a senha anterior, e B gravou o `-g3` com ela
/// durante a troca. A troca pede a senha anterior sem gravar nada; com
/// "Continuar sem ela", a cópia de B fica à parte, nunca juntada, e o
/// marcador vai.
#[test]
fn p4p2_old_password_asked_and_continue_without() {
    let mut w = world();
    let f = w.folder.clone();
    remember_off(&mut w.a);
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    add_task(&mut w.b, "Tarefa de B com a senha antiga");
    sync_with(&mut w.b, KEY).unwrap();
    let written_by_b = std::fs::read(g(&f, 3)).unwrap();
    let mut w = reopen_a(w);
    let before = folder_bytes(&f);
    let error = error_of(sync_with(&mut w.a, NEW_A));
    assert!(error.contains(ASK_OLD), "{error}");
    assert_eq!(folder_bytes(&f), before);
    assert!(has_plan(&w.a));
    assert_eq!(finished(with_old(&mut w.a, NEW_A, None)), 4);
    assert!(!has_plan(&w.a));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert!(!has_task(&w.a, "Tarefa de B com a senha antiga"));
    assert!(!tasks_in(&g(&f, 4), NEW_A).contains(&"Tarefa de B com a senha antiga".to_owned()));
    assert!(
        folder_bytes(&f)
            .values()
            .any(|bytes| *bytes == written_by_b),
        "a cópia de B não ficou à parte: {:?}",
        files_in(&f)
    );
}

/// Revisão 3: um computador configurado com `<raiz>-g3.ponte` troca a senha
/// pelos nomes da raiz do plano, nunca por `-g3-g4`.
#[test]
fn p4p2_configured_destination_name_rotates() {
    let mut w = world();
    let f = w.folder.clone();
    let mut cfg = w.a.load_intranet_config().unwrap();
    cfg.folder_files = vec![g(&f, 3).display().to_string()];
    w.a.save_intranet_config(&cfg).unwrap();
    sync_with(&mut w.a, KEY).unwrap();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    assert!(!has_plan(&w.a));
    assert!(
        !files_in(&f).iter().any(|n| n.contains("-g3-g")),
        "{:?}",
        files_in(&f)
    );
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    sync_with(&mut w.a, NEW_A).unwrap();
}

/// Revisão 4: o plano só sai com o marcador da senha nova em cada nome
/// anterior; um marcador que não pôde ser gravado deixa a troca para a
/// próxima sincronização, sem nada coberto sem leitura.
#[test]
fn p4p2_plan_kept_until_every_marker() {
    let mut w = world();
    let f = w.folder.clone();
    let g3 = g(&f, 3);
    let locked = g3.clone();
    hooks::at("antes-dos-marcadores", move || {
        let mut permissions = std::fs::metadata(&locked)?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&locked, permissions)?;
        Ok(())
    });
    let error = error_of(rotate(&mut w.a, KEY, NEW_A));
    assert!(error.contains(NOT_DONE), "{error}");
    assert!(has_plan(&w.a));
    assert!(marker_to(&g3, NEW_A).is_none());
    let mut permissions = std::fs::metadata(&g3).unwrap().permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(&g3, permissions).unwrap();
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(!has_plan(&w.a));
    assert_eq!(
        marker_to(&g3, NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
}

/// Tira do plano gravado a prova da senha nova (um plano de antes dela).
fn strip_proof(store: &Store) {
    let sealed: Vec<u8> = store
        .conn
        .query_row("SELECT payload FROM rotation_plan", [], |r| r.get(0))
        .unwrap();
    let plain = crate::protection::unseal(&sealed).unwrap();
    let mut plan: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    plan.as_object_mut().unwrap().remove("proof");
    let sealed = crate::protection::seal(&serde_json::to_vec(&plan).unwrap()).unwrap();
    store
        .conn
        .execute("UPDATE rotation_plan SET payload=?1", [sealed])
        .unwrap();
}

/// Revisão 5: depois do ponto sem volta, sem nenhuma cópia do plano na
/// pasta, uma senha digitada só vale com prova; sem prova nenhuma, digitada
/// duas vezes.
#[test]
fn p4p2_typed_password_after_point_of_no_return_needs_proof() {
    let mut w = world();
    let f = w.folder.clone();
    remember_off(&mut w.a);
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    let mut w = reopen_a(w);
    std::fs::remove_file(g(&f, 4)).unwrap();
    let error = error_of(sync_with(&mut w.a, KEY));
    assert!(error.contains(crate::rotation::ASK_NEW), "{error}");
    let before = folder_bytes(&f);
    let cfg = w.a.load_intranet_config().unwrap();
    assert!(w
        .a
        .resume_folder_rotation(&cfg, KEY, Some("senha-errada-qualquer"), &silent())
        .is_err());
    assert_eq!(folder_bytes(&f), before);
    assert!(has_plan(&w.a));
    // Um plano sem a prova: a senha nova, digitada duas vezes.
    strip_proof(&w.a);
    let error = error_of(w.a.resume_folder_rotation(&cfg, KEY, Some(NEW_A), &silent()));
    assert!(error.contains(crate::rotation::ASK_TWICE), "{error}");
    assert_eq!(folder_bytes(&f), before);
    w.a.rotation.typed_twice = Some(NEW_A.into());
    let outcome =
        w.a.resume_folder_rotation(&cfg, KEY, Some(NEW_A), &silent())
            .map(|o| o.unwrap());
    assert_eq!(finished(outcome), 4);
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
}

/// Revisão 5, com a prova: sem cópia do plano na pasta, a senha nova certa
/// vale de uma vez.
#[test]
fn p4p2_typed_password_proved_by_plan() {
    let mut w = world();
    let f = w.folder.clone();
    remember_off(&mut w.a);
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    let mut w = reopen_a(w);
    std::fs::remove_file(g(&f, 4)).unwrap();
    let cfg = w.a.load_intranet_config().unwrap();
    assert!(w
        .a
        .resume_folder_rotation(&cfg, KEY, Some("senha-errada-qualquer"), &silent())
        .is_err());
    let outcome =
        w.a.resume_folder_rotation(&cfg, KEY, Some(NEW_A), &silent())
            .map(|o| o.unwrap());
    assert_eq!(finished(outcome), 4);
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
}

/// P4s: uma sessão nova de B (a senha da sessão se perde); a troca pede a
/// senha anterior da guarda, sem gravar nada, e B escolhe "Continuar sem ela".
fn continue_without_in_new_session_of_b(w: World) -> World {
    let World { dir, folder, a, b } = w;
    drop(b);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    let guard = b.guard_copy_path().unwrap();
    let saved = std::fs::read(&guard).unwrap();
    let error = error_of(sync_with(&mut b, NEW_A));
    assert!(error.contains(crate::rotation::ASK_GUARD), "{error}");
    assert_eq!(std::fs::read(&guard).unwrap(), saved);
    let cfg = b.load_intranet_config().unwrap();
    assert!(b
        .resume_with_old_folder_password(&cfg, NEW_A, None, &silent())
        .unwrap()
        .is_none());
    World { dir, folder, a, b }
}

/// Revisão 6: com "Guardar a senha" desligado, B só digita a senha nova; a
/// guarda dele, selada com a anterior, fica à parte antes de ser regravada.
#[test]
fn p4p2_guard_sealed_with_other_password_kept_aside() {
    let mut w = world();
    remember_off(&mut w.b);
    add_task(&mut w.b, "Tarefa de B antes da troca");
    sync_with(&mut w.b, KEY).unwrap();
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    let guard = w.b.guard_copy_path().unwrap();
    let old_guard = std::fs::read(&guard).unwrap();
    type_key(&mut w.b, NEW_A);
    // P4s: numa sessão nova a senha anterior é pedida; "Continuar sem ela".
    let mut w = continue_without_in_new_session_of_b(w);
    add_task(&mut w.b, "Tarefa de B com a senha nova");
    let report = sync_with(&mut w.b, NEW_A).unwrap();
    assert_ne!(std::fs::read(&guard).unwrap(), old_guard);
    let dir = guard.parent().unwrap();
    // O computador não muda com o celular (P4q): nada fica pedido.
    assert!(report.previous_asked.is_empty(), "{:?}", report.notes);
    assert!(
        !files_in(dir).iter().any(|n| n.ends_with(".pedir")),
        "{:?}",
        files_in(dir)
    );
    let kept = files_in(dir).into_iter().any(|name| {
        dir.join(&name) != guard && std::fs::read(dir.join(&name)).ok() == Some(old_guard.clone())
    });
    assert!(kept, "{:?}", files_in(dir));
}

/// Revisão 7: nenhum marcador aponta para um destino ainda em preparo.
#[test]
fn p4p2_marker_waits_for_finalized_destination() {
    let mut w = world();
    let f = w.folder.clone();
    let prepared = Rc::new(RefCell::new(Vec::new()));
    let (keep, g4) = (prepared.clone(), g(&f, 4));
    hooks::at("sem-volta", move || {
        *keep.borrow_mut() = std::fs::read(&g4)?;
        Ok(())
    });
    let (back, g4) = (prepared.clone(), g(&f, 4));
    hooks::at("antes-dos-marcadores", move || {
        std::fs::write(&g4, &*back.borrow())?;
        Ok(())
    });
    let error = error_of(rotate(&mut w.a, KEY, NEW_A));
    assert!(error.contains(NOT_DONE), "{error}");
    assert!(marker_to(&g(&f, 3), NEW_A).is_none());
    assert!(has_plan(&w.a));
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(!has_plan(&w.a));
    assert_eq!(preparation(&g(&f, 4), NEW_A), Some(String::new()));
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
}

// --------------------------------------------------- segunda revisão --

/// O `-g3` com o cabeçalho em claro válido desta linhagem, mas com a
/// moldura danificada (o nonce com o tamanho errado).
fn spoil_framing(path: &Path) {
    let bytes = std::fs::read(path).unwrap();
    let line = sharedfolder::header_line(path).unwrap().unwrap();
    let magic = line.iter().position(|b| *b == b'{').unwrap();
    let mut header: serde_json::Value = serde_json::from_slice(&line[magic..]).unwrap();
    header["nonce"] = "AAAA".into();
    let mut spoiled = line[..magic].to_vec();
    spoiled.extend(serde_json::to_vec(&header).unwrap());
    spoiled.extend_from_slice(&bytes[line.len()..]);
    std::fs::write(path, spoiled).unwrap();
}

/// Segunda revisão 1 e 3: um nome anterior estragado de vez não prende a
/// troca: fica à parte, sem ser lido, com um aviso que o diz, e recebe o
/// marcador.
#[test]
fn p4p2_spoiled_earlier_name_never_wedges() {
    let mut w = world();
    let f = w.folder.clone();
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    spoil_framing(&g(&f, 3));
    let spoiled = std::fs::read(g(&f, 3)).unwrap();
    let report = sync_with(&mut w.a, NEW_A).unwrap();
    assert!(!has_plan(&w.a), "{:?}", report.notes);
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
    assert!(folder_bytes(&f).values().any(|b| *b == spoiled));
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("ponte-sync-g3.ponte") && n.contains("sem ser lido")),
        "{:?}",
        report.notes
    );
}

/// Segunda revisão 2: a senha anterior digitada que não abre nenhum nome
/// anterior nem a guarda é pedida de novo; nada é gravado.
#[test]
fn p4p2_typed_old_password_is_checked() {
    let mut w = world();
    let f = w.folder.clone();
    remember_off(&mut w.a);
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    let mut w = reopen_a(w);
    assert!(error_of(sync_with(&mut w.a, NEW_A)).contains(ASK_OLD));
    let before = folder_bytes(&f);
    let error = error_of(with_old(&mut w.a, NEW_A, Some("senha-errada-qualquer")));
    assert!(
        error.contains("A senha digitada não abre") && error.contains(ASK_OLD),
        "{error}"
    );
    assert_eq!(folder_bytes(&f), before);
    assert!(has_plan(&w.a));
    assert_eq!(finished(with_old(&mut w.a, NEW_A, Some(KEY))), 4);
    assert_eq!(
        marker_to(&g(&f, 3), NEW_A).as_deref(),
        Some("ponte-sync-g4.ponte")
    );
}

/// Segunda revisão 5: "Guardar a senha" desligado, trabalho só na guarda de
/// B, e B digita só a senha nova. Nada da guarda se perde (ela fica à
/// parte, com o aviso) e B não fica preso esperando a versão mais recente.
#[test]
fn p4p2_guard_only_work_kept_when_only_new_password_typed() {
    let mut w = world();
    remember_off(&mut w.b);
    work_only_in_guard(&mut w, "Tarefa que só a guarda de B tem");
    assert_eq!(finished(rotate(&mut w.a, KEY, NEW_A)), 4);
    let guard = w.b.guard_copy_path().unwrap();
    let old_guard = std::fs::read(&guard).unwrap();
    type_key(&mut w.b, NEW_A);
    let mut w = continue_without_in_new_session_of_b(w);
    let report = sync_with(&mut w.b, NEW_A).unwrap();
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("cópia de segurança deste computador")),
        "{:?}",
        report.notes
    );
    let dir = guard.parent().unwrap();
    let kept = files_in(dir).into_iter().any(|name| {
        dir.join(&name) != guard && std::fs::read(dir.join(&name)).ok() == Some(old_guard.clone())
    });
    assert!(kept, "{:?}", files_in(dir));
    add_task(&mut w.b, "Tarefa de B depois");
    sync_with(&mut w.b, NEW_A).unwrap();
    sync_with(&mut w.a, NEW_A).unwrap();
    assert!(has_task(&w.a, "Tarefa de B depois"));
}

/// Segunda revisão 6: na finalização, o `-g4` de todo espelho preso (um
/// Ponte mais novo gravou ali): nada é gravado, e nem a revisão nem a guarda
/// registram o que não foi gravado.
#[test]
fn p4p2_finalization_with_every_destination_held_records_nothing() {
    let mut w = world();
    let f = w.folder.clone();
    let lineage = lineage(&w.a);
    hooks::at("sem-volta", || anyhow::bail!("queda simulada"));
    assert!(rotate(&mut w.a, KEY, NEW_A).is_err());
    sharedfolder::write_for_test(
        &g(&f, 4),
        NEW_A,
        &WriteRequest {
            lineage: &lineage,
            revision: 1,
            writer: "outro-aparelho",
            writer_name: "Servidor L",
            schema_version: 23,
        },
        sharedfolder::LEVEL + 1,
        4,
        "",
        "",
    );
    let revision = w.a.load_intranet_config().unwrap().synced_revision;
    let guard = w.a.guard_copy_path().unwrap();
    let guard_bytes = std::fs::read(&guard).unwrap();
    let before = folder_bytes(&f);
    add_task(&mut w.a, "Tarefa de A com o -g4 preso");
    let _ = sync_with(&mut w.a, NEW_A);
    assert!(has_plan(&w.a));
    assert_eq!(folder_bytes(&f), before);
    assert_eq!(
        w.a.load_intranet_config().unwrap().synced_revision,
        revision
    );
    assert_eq!(std::fs::read(&guard).unwrap(), guard_bytes);
    assert!(!w.a.list_offline_outbox().unwrap().is_empty());
}
