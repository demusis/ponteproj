//! N3b2 (`desenho-fechamento-v4.md` §1.2, §1.5 e §1.7; RF1, RF2, RF16,
//! RF18, RF19, emendas 1a, 2a e 3a): o nível 3 no destino novo
//! `<raiz>-g3.ponte`, a subida com todos os espelhos e a retomada dela, os
//! marcadores por `install_stub`, a seleção, o irmão em conflito, a cópia
//! fora do lugar, a pasta nova, o celular e o 503 do principal.
//!
//! Um Ponte antigo é simulado como nos testes da F2b e da F3: o leitor de
//! nível 2 é `read_header_as(…, 9, 2)`; o escritor de nível 2 é uma cópia
//! regravada no nível 2 por `reseal_for_test`; a pasta no formato 8 é feita
//! com a promoção desligada, como a 0.53 a deixaria.
#![allow(clippy::all)]

use crate::formatfloor::Floor;
use crate::idents::hooks;
use crate::intranet::{
    FolderSyncReport, IntranetConfig, IntranetMode, IntranetMutation, RpcRequest, RpcResponse,
    Subida,
};
use crate::sharedfolder::{self, Found, Header, JournalEntry, WriteRequest};
use crate::storage::Store;
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";
const OLD_KEY: &str = "senha-antiga-de-teste";
const G3: &str = "ponte-sync-g3.ponte";

// ---------------------------------------------------------------- helpers --

fn on() {
    hooks::PROMOTION.with(|c| c.set(true));
}

fn off() {
    hooks::PROMOTION.with(|c| c.set(false));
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

fn try_sync(store: &mut Store) -> anyhow::Result<FolderSyncReport> {
    let cfg = store.load_intranet_config().unwrap();
    store.sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
}

fn sync(store: &mut Store) -> FolderSyncReport {
    try_sync(store).unwrap()
}

fn o1(folder: &Path) -> PathBuf {
    folder.join("ponte-sync.ponte")
}

fn o2(folder: &Path) -> PathBuf {
    folder.join("ponte-sync-formato9.ponte")
}

fn g3(folder: &Path) -> PathBuf {
    folder.join(G3)
}

fn copy_at(path: &Path) -> sharedfolder::Copy {
    match sharedfolder::read_any(path, KEY).unwrap() {
        Some(Found::Copy(copy)) => copy,
        Some(Found::Moved { moved_to, .. }) => panic!("{} aponta {moved_to}", path.display()),
        None => panic!("{} não existe", path.display()),
    }
}

/// O marcador em `path`, autenticado: (cabeçalho, para onde aponta).
fn marker(path: &Path) -> (Header, String) {
    match sharedfolder::read_any(path, KEY).unwrap() {
        Some(Found::Moved { header, moved_to }) => (header, moved_to),
        Some(Found::Copy(_)) => panic!("{} é uma cópia, não um marcador", path.display()),
        None => panic!("{} não existe", path.display()),
    }
}

/// `path` guarda o marcador de nível 3 que aponta o `-g3` ao lado.
fn assert_g3_marker(path: &Path) {
    let (header, to) = marker(path);
    assert_eq!(
        (header.format, header.level, header.destino, to.as_str()),
        (9, 3, 3, G3),
        "{}",
        path.display()
    );
}

/// Um leitor de nível 2 (0.52/0.53, computador ou celular) e um de formato 8
/// (0.50/0.51) recusam o arquivo antes de ler qualquer outra coisa.
fn assert_old_readers_refuse(path: &Path) {
    for (format, level) in [(9, 2), (8, 0)] {
        let refused = sharedfolder::read_header_as(path, format, level)
            .expect_err(&format!("{} deveria ser recusado", path.display()))
            .to_string();
        assert!(refused.contains("Atualize o Ponte"), "{refused}");
    }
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

fn aside_bytes(dir: &Path) -> Vec<Vec<u8>> {
    files_in(dir)
        .into_iter()
        .filter(|n| n.contains("-divergente-"))
        .map(|n| std::fs::read(dir.join(n)).unwrap())
        .collect()
}

fn has_task(store: &Store, title: &str) -> bool {
    store.list_tasks().unwrap().iter().any(|t| t.title == title)
}

fn add_task(store: &mut Store, title: &str) {
    let mut task = crate::tasks::Task::standalone();
    task.title = title.into();
    store.save_task(&task).unwrap();
}

fn floor_of(dir: &Path, who: &str, lineage: &str) -> Floor {
    let file = PathBuf::from(format!(
        "{}-{}",
        dir.join(format!("{who}.sqlite3")).display(),
        crate::formatfloor::FILE
    ));
    crate::formatfloor::read(&file, lineage).unwrap()
}

/// Uma criação autocontida e uma edição de um item que a cópia não criou,
/// como um aparelho antigo as grava no diário dele.
fn old_entries(tag: &str, document: i64) -> Vec<JournalEntry> {
    let mut task = crate::tasks::Task::standalone();
    task.title = format!("Tarefa do aparelho antigo {tag}");
    let entry = |uid: String, label: &str, mutation, created| JournalEntry {
        uid,
        created_at: "2026-11-20T12:00:00Z".into(),
        actor: "Servidor B".into(),
        writer: "aparelho-antigo".into(),
        label: label.into(),
        mutation,
        base: None,
        revision: 1000,
        created,
        idents: Vec::new(),
        refs: None,
        legacy: true,
        leaves: None,
    };
    vec![
        entry(
            format!("antigo-tarefa-{tag}"),
            "Criar tarefa",
            IntranetMutation::SaveTask {
                task,
                expected_version: None,
                no_project: false,
            },
            vec![crate::idmap::CreatedId::new(
                crate::idmap::IdKind::Task,
                "",
                900,
            )],
        ),
        entry(
            format!("antigo-nota-{tag}"),
            "Nota",
            IntranetMutation::SaveNote {
                document_id: document,
                note: format!("Nota do aparelho antigo {tag}"),
                expected_version: None,
            },
            Vec::new(),
        ),
    ]
}

/// O que um Ponte de nível 2 grava em `path` depois de ler `read` (os bytes
/// de um 9/2): a mesma cópia, uma revisão adiante, com `entries`. Devolve os
/// bytes gravados.
fn old_level_2_write(path: &Path, read: &[u8], entries: Vec<JournalEntry>) -> Vec<u8> {
    std::fs::write(path, read).unwrap();
    sharedfolder::reseal_for_test(path, KEY, 2, |header, payload| {
        header.revision += 1;
        header.writer = "aparelho-antigo".into();
        header.writer_name = "Aparelho antigo".into();
        for entry in entries {
            payload.applied.push(entry.uid.clone());
            payload.journal.push(entry);
        }
    })
    .unwrap();
    assert_eq!(copy_at(path).header.level, 2);
    std::fs::read(path).unwrap()
}

/// O número, na cópia em `path`, do primeiro documento.
fn first_document(path: &Path) -> i64 {
    copy_at(path).payload.snapshot.documents[0].id
}

/// A e B em dia numa pasta de `n` espelhos.
struct World {
    dir: tempfile::TempDir,
    folders: Vec<PathBuf>,
    a: Store,
    b: Store,
}

impl World {
    fn folder(&self, i: usize) -> &Path {
        &self.folders[i]
    }
    fn lineage(&self) -> String {
        self.a.load_intranet_config().unwrap().folder_lineage
    }
    fn files(&self) -> Vec<String> {
        self.folders
            .iter()
            .map(|f| o1(f).display().to_string())
            .collect()
    }
}

/// A pasta no formato 8, como a 0.53 a deixa: A e B em dia, com um
/// documento.
fn eight_world(n: usize) -> World {
    let dir = tempfile::tempdir().unwrap();
    let folders: Vec<PathBuf> = ["Drive", "Pendrive", "Rede"]
        .iter()
        .take(n)
        .map(|name| dir.path().join(name))
        .collect();
    for folder in &folders {
        std::fs::create_dir_all(folder).unwrap();
    }
    let files: Vec<String> = folders
        .iter()
        .map(|f| o1(f).display().to_string())
        .collect();
    off();
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", files.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", files))
        .unwrap();
    sync(&mut b);
    on();
    assert_eq!(
        sharedfolder::read_header(&o1(&folders[0]))
            .unwrap()
            .unwrap()
            .format,
        8
    );
    World { dir, folders, a, b }
}

/// Grava `who` como um aparelho que só conhece o 9/2: piso (9,2), nível
/// casado 2 e a guarda no 9/2.
fn as_level_2_device(dir: &Path, who: &str, store: &mut Store, lineage: &str, identity: &str) {
    let floor = PathBuf::from(format!(
        "{}-{}",
        dir.join(format!("{who}.sqlite3")).display(),
        crate::formatfloor::FILE
    ));
    let mut all = std::collections::BTreeMap::new();
    all.insert(
        lineage.to_owned(),
        Floor {
            format: 9,
            level: 2,
            destino: 0,
        },
    );
    std::fs::write(&floor, serde_json::to_vec(&all).unwrap()).unwrap();
    let guard = PathBuf::from(format!(
        "{}-guarda.ponte",
        dir.join(format!("{who}.sqlite3")).display()
    ));
    if guard.exists() {
        to_level_2(&guard);
    }
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.synced_level = 2;
    cfg.folder_identity = identity.to_owned();
    store.save_intranet_config(&cfg).unwrap();
}

/// A cópia em `path` regravada como um 9/2 (destino 2, esquemas 22 e 21).
fn to_level_2(path: &Path) {
    sharedfolder::reseal_for_test(path, KEY, 2, |header, payload| {
        header.destino = 0;
        header.schema_version = 22;
        payload.snapshot.schema_version = 21;
        payload.snapshot.subida = None;
    })
    .unwrap();
}

/// A pasta no 9/2 (`-formato9`, marcador de nível 2 no nome configurado),
/// como a 0.53 a deixa: A e B em dia.
fn nine_two_world(n: usize) -> World {
    let mut w = eight_world(n);
    let report = sync(&mut w.a);
    assert!(report.promoted, "A promove: {:?}", report.promotion_wait);
    sync(&mut w.b);
    let lineage = w.lineage();
    if g3(w.folder(0)).exists() {
        // Esta versão subiu para o -g3: a pasta volta a ser o que a 0.53
        // deixaria.
        for folder in &w.folders {
            std::fs::remove_file(o2(folder)).unwrap();
            std::fs::rename(g3(folder), o2(folder)).unwrap();
            to_level_2(&o2(folder));
            let copy = copy_at(&o2(folder));
            sharedfolder::write_for_test(
                &o1(folder),
                KEY,
                &WriteRequest {
                    lineage: &lineage,
                    revision: copy.header.revision,
                    writer: &copy.header.writer,
                    writer_name: &copy.header.writer_name,
                    schema_version: 22,
                },
                2,
                0,
                "",
                "ponte-sync-formato9.ponte",
            );
        }
        let identity = copy_at(&o2(w.folder(0))).content_identity();
        let dir = w.dir.path().to_path_buf();
        as_level_2_device(&dir, "a", &mut w.a, &lineage, &identity);
        as_level_2_device(&dir, "b", &mut w.b, &lineage, &identity);
    }
    for folder in &w.folders {
        assert_eq!(copy_at(&o2(folder)).header.level, 2);
        assert!(!g3(folder).exists());
    }
    w
}

fn phone(dir: &Path, name: &str, files: Vec<String>) -> Store {
    let mut store = Store::open(&dir.join(name)).unwrap();
    store.set_phone_role();
    store
        .save_intranet_config(&folder_config("Celular", files))
        .unwrap();
    store
}

// ------------------------------------------------------------ old readers --

/// 1a e RF1: o -g3 e os marcadores dos nomes antigos são de nível 3; um
/// leitor de nível 2 (ou de formato 8) recusa os três antes de gravar, e um
/// marcador selado com qualquer senha também. Paridade com
/// `f3_0_old_reader_refuses_level_2`.
#[test]
fn n3b_old_reader_refuses_level_3_stub_and_copy() {
    let mut w = eight_world(1);
    let report = sync(&mut w.a);
    assert!(report.promoted, "{:?}", report.promotion_wait);
    let f = w.folder(0).to_path_buf();
    for path in [g3(&f), o1(&f), o2(&f)] {
        assert_old_readers_refuse(&path);
    }
    let other = f.join("outro.ponte");
    let lineage = w.lineage();
    sharedfolder::write_for_test(
        &other,
        OLD_KEY,
        &WriteRequest {
            lineage: &lineage,
            revision: 1,
            writer: "pc",
            writer_name: "Servidor A",
            schema_version: 23,
        },
        3,
        3,
        "",
        G3,
    );
    assert_old_readers_refuse(&other);
    // Este Ponte lê o -g3.
    assert_eq!(copy_at(&g3(&f)).header.level, 3);
}

// ------------------------------------------------------------------- rise --

/// Uma pasta no 8 sobe direto para o destino 3: o -g3 é um 9/3 (cabeçalho e
/// conteúdo 23) com `subida` = a cópia de que nasceu; os dois nomes antigos
/// recebem o marcador; o piso vai a (9,3,3); B adota pelo -g3.
#[test]
fn n3b_format_8_folder_goes_straight_to_g3() {
    let mut w = eight_world(1);
    let f = w.folder(0).to_path_buf();
    let eight = copy_at(&o1(&f));
    let born_from = Subida {
        revision: eight.header.revision,
        identity: eight.content_identity(),
    };
    add_task(&mut w.a, "Tarefa de A");
    let report = sync(&mut w.a);
    assert!(report.promoted, "{:?}", report.promotion_wait);
    let copy = copy_at(&g3(&f));
    assert_eq!(
        (
            copy.header.format,
            copy.header.level,
            copy.header.destino,
            copy.header.schema_version,
            copy.payload.snapshot.schema_version
        ),
        (9, 3, 3, 23, 23)
    );
    assert_eq!(copy.payload.snapshot.subida, Some(born_from));
    assert_g3_marker(&o1(&f));
    assert_g3_marker(&o2(&f));
    let lineage = w.lineage();
    assert_eq!(
        floor_of(w.dir.path(), "a", &lineage),
        Floor {
            format: 9,
            level: 3,
            destino: 3
        }
    );
    assert_eq!(w.a.load_intranet_config().unwrap().synced_level, 3);
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa de A"));
    assert_eq!(w.b.load_intranet_config().unwrap().synced_level, 3);
    // Uma troca normal no destino 3 não grava `subida`, e nada vai a um
    // nome antigo.
    add_task(&mut w.b, "Tarefa de B");
    sync(&mut w.b);
    assert_eq!(copy_at(&g3(&f)).payload.snapshot.subida, None);
    assert_g3_marker(&o1(&f));
    assert_g3_marker(&o2(&f));
}

/// m8: a primeira gravação de uma pasta vazia nasce no -g3, com os
/// marcadores nos dois nomes antigos, e nenhum 8 é gravado.
#[test]
fn n3b_new_folder_born_g3_with_stubs_on_old_names() {
    on();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("Drive");
    std::fs::create_dir_all(&f).unwrap();
    let files = vec![o1(&f).display().to_string()];
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", files.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    let report = sync(&mut a);
    assert!(report.created);
    assert_eq!(
        files_in(&f),
        vec![
            "ponte-sync-formato9.ponte".to_owned(),
            G3.to_owned(),
            "ponte-sync.ponte".to_owned()
        ]
    );
    let copy = copy_at(&g3(&f));
    assert_eq!((copy.header.level, copy.header.destino), (3, 3));
    assert_g3_marker(&o1(&f));
    assert_g3_marker(&o2(&f));
    // Nada mais a fazer.
    let again = sync(&mut a);
    assert!(again.written_to.is_empty(), "{:?}", again.written_to);
    // Um segundo computador entra pelo -g3.
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", files))
        .unwrap();
    sync(&mut b);
    assert_eq!(b.list_documents("").unwrap().len(), 1);
}

/// m8: um Ponte antigo apontado para a pasta nova recusa com "Atualize o
/// Ponte", em vez de ver uma pasta vazia e criar a dele.
#[test]
fn n3b_old_reader_on_new_folder_refuses() {
    on();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("Drive");
    std::fs::create_dir_all(&f).unwrap();
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config(
        "Servidor A",
        vec![o1(&f).display().to_string()],
    ))
    .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a);
    assert_old_readers_refuse(&o1(&f));
    assert_old_readers_refuse(&o2(&f));
}

/// RF19: com o espelho 2 fora no início, nada é gravado no espelho 1 (nem
/// -g3, nem marcador), nada é adotado, a fila fica e a mensagem diz por quê.
/// B (0.53) segue pelo nome antigo. O espelho 2 volta: -g3 nos dois,
/// marcadores, adoção.
#[test]
fn n3b_rise_never_writes_g3_with_a_mirror_out() {
    let mut w = eight_world(2);
    add_task(&mut w.a, "Tarefa de A");
    let (m1, m2) = (w.folder(0).to_path_buf(), w.folder(1).to_path_buf());
    let away = w.dir.path().join("Pendrive-fora");
    std::fs::rename(&m2, &away).unwrap();
    let before = files_in(&m1);
    let bytes = std::fs::read(o1(&m1)).unwrap();
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(
        error.contains("Sincronize antes de atualizar o arquivo da pasta")
            && error.contains("não está acessível"),
        "{error}"
    );
    assert_eq!(files_in(&m1), before);
    assert_eq!(std::fs::read(o1(&m1)).unwrap(), bytes);
    assert_eq!(w.a.list_offline_outbox().unwrap().len(), 1);
    // B, ainda na 0.53, segue sincronizando pelo nome antigo.
    off();
    add_task(&mut w.b, "Tarefa de B");
    sync(&mut w.b);
    on();
    assert_eq!(
        sharedfolder::read_header(&o1(&m1)).unwrap().unwrap().format,
        8
    );
    std::fs::rename(&away, &m2).unwrap();
    let report = sync(&mut w.a);
    assert!(report.promoted, "{:?}", report.promotion_wait);
    for folder in [&m1, &m2] {
        assert_eq!(copy_at(&g3(folder)).header.level, 3);
        assert_g3_marker(&o1(folder));
        assert_g3_marker(&o2(folder));
    }
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    assert!(has_task(&w.a, "Tarefa de B"));
    assert_eq!(w.a.load_intranet_config().unwrap().synced_level, 3);
}

/// RF19 e V3: queda depois de gravar e reler o -g3 nos dois espelhos; o
/// espelho 2 sai em seguida.
///
/// Sem gravação no meio: a troca seguinte de A sobe o piso pelo -g3 do
/// espelho 1, não adota, põe os marcadores no espelho 1 (B, 0.53, passa a
/// recusar); outro computador que só usa o espelho 1 adota pelo -g3 dele; o
/// espelho 2 volta e A adota.
#[test]
fn n3b_partial_rise_resumes_and_stubs_reachable_mirrors() {
    let mut w = nine_two_world(2);
    add_task(&mut w.a, "Tarefa de A");
    let (m1, m2) = (w.folder(0).to_path_buf(), w.folder(1).to_path_buf());
    hooks::CRASH_AFTER_NINE.with(|c| c.set(true));
    let crash = try_sync(&mut w.a).unwrap_err().to_string();
    hooks::CRASH_AFTER_NINE.with(|c| c.set(false));
    assert!(crash.contains("interrompida"), "{crash}");
    assert!(g3(&m1).exists() && g3(&m2).exists());
    let away = w.dir.path().join("Pendrive-fora");
    std::fs::rename(&m2, &away).unwrap();
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(
        error.contains("A atualização do arquivo da pasta ainda não terminou"),
        "{error}"
    );
    let lineage = w.lineage();
    assert_eq!(floor_of(w.dir.path(), "a", &lineage).destino, 3);
    assert_eq!(w.a.load_intranet_config().unwrap().synced_level, 2);
    assert_eq!(w.a.list_offline_outbox().unwrap().len(), 1, "nada adotado");
    assert_g3_marker(&o1(&m1));
    assert_g3_marker(&o2(&m1));
    // B, ainda na 0.53, recusa pelo nome configurado.
    assert_old_readers_refuse(&o1(&m1));
    // B atualizado, só com o espelho 1, adota pelo -g3 dele.
    let mut cfg = w.b.load_intranet_config().unwrap();
    cfg.folder_files = vec![o1(&m1).display().to_string()];
    w.b.save_intranet_config(&cfg).unwrap();
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa de A"));
    // O espelho 2 volta: A conclui.
    std::fs::rename(&away, &m2).unwrap();
    sync(&mut w.a);
    assert_eq!(w.a.load_intranet_config().unwrap().synced_level, 3);
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    for folder in [&m1, &m2] {
        assert_g3_marker(&o1(folder));
        assert_g3_marker(&o2(folder));
    }
}

/// V3, a segunda variante: B (0.53) grava no -formato9 do espelho 1 entre a
/// queda e a retomada. Na retomada (espelho 2 fora) esse nome não guarda mais
/// a cópia registrada em `subida` e fica sem marcador; B segue por ele. O
/// espelho 2 volta: a troca que conclui lê o -formato9 como doador, as
/// criações de B entram e só então o marcador vai para o nome.
#[test]
fn n3b_partial_rise_with_old_writer_in_between_keeps_its_name() {
    let mut w = nine_two_world(2);
    add_task(&mut w.a, "Tarefa de A");
    let (m1, m2) = (w.folder(0).to_path_buf(), w.folder(1).to_path_buf());
    let document = first_document(&o2(&m1));
    hooks::CRASH_AFTER_NINE.with(|c| c.set(true));
    let _ = try_sync(&mut w.a).unwrap_err();
    hooks::CRASH_AFTER_NINE.with(|c| c.set(false));
    let away = w.dir.path().join("Pendrive-fora");
    std::fs::rename(&m2, &away).unwrap();
    let read = std::fs::read(o2(&m1)).unwrap();
    let first = old_level_2_write(&o2(&m1), &read, old_entries("um", document));
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(error.contains("ainda não terminou"), "{error}");
    assert_g3_marker(&o1(&m1));
    assert_eq!(
        std::fs::read(o2(&m1)).unwrap(),
        first,
        "o nome que andou fica sem marcador"
    );
    // B segue por ele.
    let second = old_level_2_write(&o2(&m1), &first, old_entries("dois", document));
    std::fs::rename(&away, &m2).unwrap();
    sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa do aparelho antigo um"));
    assert!(has_task(&w.a, "Tarefa do aparelho antigo dois"));
    assert!(aside_bytes(&m1).contains(&second));
    for folder in [&m1, &m2] {
        assert_g3_marker(&o1(folder));
        assert_g3_marker(&o2(folder));
    }
    assert_eq!(w.a.load_intranet_config().unwrap().synced_level, 3);
}

/// RF18 e V10: uma cópia em conflito de qualquer nome da pasta faz a subida
/// esperar sem gravar nada. Com o -g3 já em todos os espelhos, um computador
/// que chega depois o adota sem esperar e o cartão mostra o irmão.
#[test]
fn n3b_promotion_waits_for_conflict_copies() {
    let mut w = eight_world(1);
    let f = w.folder(0).to_path_buf();
    let stray = f.join("ponte-sync-formato9 (1).ponte");
    std::fs::copy(o1(&f), &stray).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let bytes = std::fs::read(o1(&f)).unwrap();
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(
        error.contains("cópias em conflito") && error.contains("ponte-sync-formato9 (1).ponte"),
        "{error}"
    );
    assert!(!g3(&f).exists());
    assert!(!o2(&f).exists());
    assert_eq!(std::fs::read(o1(&f)).unwrap(), bytes);
    assert_eq!(w.a.list_offline_outbox().unwrap().len(), 1);
    std::fs::remove_file(&stray).unwrap();
    assert!(sync(&mut w.a).promoted);
    // O irmão do -g3: quem chega depois adota sem esperar.
    let sibling = f.join("ponte-sync-g3 (1).ponte");
    std::fs::copy(g3(&f), &sibling).unwrap();
    let sibling_bytes = std::fs::read(&sibling).unwrap();
    let mut c = Store::open(&w.dir.path().join("c.sqlite3")).unwrap();
    c.save_intranet_config(&folder_config("Servidor C", w.files()))
        .unwrap();
    let report = sync(&mut c);
    assert!(has_task(&c, "Tarefa de A"));
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("ponte-sync-g3 (1).ponte")),
        "{:?}",
        report.notes
    );
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
}

/// RF18: A e B sobem sem se ver; a nuvem deixa o -g3 de B e o de A como
/// `-g3 (1)`. A troca seguinte de A lê as duas cópias, junta pelo diário,
/// grava o resultado no -g3, não apaga o irmão e avisa. Uma segunda troca
/// não muda nada; B recebe a criação de A.
#[test]
fn n3b_conflict_sibling_of_g3_is_warned_and_merged() {
    let mut w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    add_task(&mut w.a, "Tarefa de A");
    add_task(&mut w.b, "Tarefa de B");
    let (before1, before2) = (
        std::fs::read(o1(&f)).unwrap(),
        std::fs::read(o2(&f)).unwrap(),
    );
    assert!(sync(&mut w.b).promoted);
    let of_b = std::fs::read(g3(&f)).unwrap();
    std::fs::remove_file(g3(&f)).unwrap();
    std::fs::write(o1(&f), &before1).unwrap();
    std::fs::write(o2(&f), &before2).unwrap();
    assert!(sync(&mut w.a).promoted);
    let sibling = f.join("ponte-sync-g3 (1).ponte");
    std::fs::rename(g3(&f), &sibling).unwrap();
    std::fs::write(g3(&f), &of_b).unwrap();
    let sibling_bytes = std::fs::read(&sibling).unwrap();
    let report = sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa de A") && has_task(&w.a, "Tarefa de B"));
    // O texto do cartão de RF18 (§1.7), sem dizer que tudo entrou: o que
    // não pôde entrar vira cartão de conflito.
    assert!(
        report.notes.iter().any(|n| n
            .contains("O conteúdo de ponte-sync-g3 (1).ponte foi lido nesta sincronização")
            && n.contains("enquanto existir, a troca de senha espera")),
        "{:?}",
        report.notes
    );
    assert!(
        !report
            .notes
            .iter()
            .any(|n| n.contains("foi juntado ao acervo")),
        "{:?}",
        report.notes
    );
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
    let result = std::fs::read(g3(&f)).unwrap();
    assert_ne!(result, of_b);
    let again = sync(&mut w.a);
    assert!(again.written_to.is_empty(), "{:?}", again.written_to);
    assert_eq!(std::fs::read(g3(&f)).unwrap(), result);
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa de A") && has_task(&w.b, "Tarefa de B"));
}

// -------------------------------------------------------- in-flight writers --

/// §1.2 e §1.5: B (nível 2) leu o 9/2; A sobe para o -g3 e põe os
/// marcadores; B grava o 9/2 dele no -formato9, por cima do marcador. O -g3
/// fica intacto; na troca seguinte de A o 9/2 é doador e fica à parte,
/// verificado; o marcador volta; a criação de B entra e a edição vira
/// cartão.
#[test]
fn n3b_in_flight_level_2_writer_never_touches_g3() {
    let mut w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    let read_by_b = std::fs::read(o2(&f)).unwrap();
    let document = first_document(&o2(&f));
    let report = sync(&mut w.a);
    assert!(report.promoted, "{:?}", report.promotion_wait);
    let g3_bytes = std::fs::read(g3(&f)).unwrap();
    let donor = old_level_2_write(&o2(&f), &read_by_b, old_entries("b", document));
    assert_eq!(std::fs::read(g3(&f)).unwrap(), g3_bytes, "-g3 intacto");
    let conflicts = w.a.list_sync_conflicts().unwrap().len();
    sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa do aparelho antigo b"));
    assert!(w.a.list_sync_conflicts().unwrap().len() > conflicts);
    assert!(aside_bytes(&f).contains(&donor));
    assert_g3_marker(&o2(&f));
    assert_old_readers_refuse(&o2(&f));
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa do aparelho antigo b"));
}

/// O mesmo, com o envio de um celular 0.29 simulado por uma cópia de bytes
/// sobre o -formato9.
#[test]
fn n3b_phone_in_flight_upload_lands_on_old_name() {
    let mut w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    let read_by_phone = std::fs::read(o2(&f)).unwrap();
    let document = first_document(&o2(&f));
    assert!(sync(&mut w.a).promoted);
    let g3_bytes = std::fs::read(g3(&f)).unwrap();
    let staged = w.dir.path().join("celular-trabalho.ponte");
    let upload = old_level_2_write(&staged, &read_by_phone, old_entries("celular", document));
    std::fs::copy(&staged, o2(&f)).unwrap();
    assert_eq!(std::fs::read(g3(&f)).unwrap(), g3_bytes);
    sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa do aparelho antigo celular"));
    assert!(aside_bytes(&f).contains(&upload));
    assert_g3_marker(&o2(&f));
}

/// Arma `BEFORE_RENAME` para gravar `bytes` em `target` logo antes de algum
/// arquivo tomar o lugar dele (os outros renomes passam).
fn write_before_rename_of(target: PathBuf, bytes: Vec<u8>) {
    hooks::BEFORE_RENAME.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |path: &Path| {
            if path == target {
                std::fs::write(&target, &bytes).unwrap();
            } else {
                write_before_rename_of(target, bytes);
            }
        }))
    });
}

/// m2: o marcador volta sempre por `install_stub`: o que o nome tinha vai à
/// parte antes; uma gravação entre a leitura e a troca dá `Changed`, e nada
/// é sobrescrito. A troca seguinte recebe o que chegou.
#[test]
fn n3b_stub_back_through_install_stub_keeps_aside() {
    let mut w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    let read_by_b = std::fs::read(o2(&f)).unwrap();
    let document = first_document(&o2(&f));
    assert!(sync(&mut w.a).promoted);
    let donor = old_level_2_write(&o2(&f), &read_by_b, old_entries("b", document));
    let staged = w.dir.path().join("intruso.ponte");
    let intruder = old_level_2_write(&staged, &read_by_b, old_entries("c", document));
    write_before_rename_of(o2(&f), intruder.clone());
    let report = sync(&mut w.a);
    hooks::BEFORE_RENAME.with(|h| h.borrow_mut().take());
    assert_eq!(std::fs::read(o2(&f)).unwrap(), intruder, "nada sobrescrito");
    assert!(aside_bytes(&f).contains(&donor), "guardado antes");
    assert!(
        report.notes.iter().any(|n| n.contains("mudou")),
        "{:?}",
        report.notes
    );
    sync(&mut w.a);
    assert!(has_task(&w.a, "Tarefa do aparelho antigo c"));
    assert!(aside_bytes(&f).contains(&intruder));
    assert_g3_marker(&o2(&f));
}

// ------------------------------------------------------------- selection --

/// 3a: um 9/3 de destino 3 copiado para `-g4` não é base: fica à parte,
/// com aviso, e o piso não passa do 3.
#[test]
fn n3b_misplaced_copy_kept_aside() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let g4 = f.join("ponte-sync-g4.ponte");
    std::fs::copy(g3(&f), &g4).unwrap();
    let misplaced = std::fs::read(&g4).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let report = sync(&mut w.a);
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    assert_eq!(std::fs::read(&g4).unwrap(), misplaced);
    assert!(aside_bytes(&f).contains(&misplaced));
    assert!(
        report
            .notes
            .iter()
            .any(|n| n.contains("ponte-sync-g4.ponte")),
        "{:?}",
        report.notes
    );
    let lineage = w.lineage();
    assert_eq!(floor_of(w.dir.path(), "a", &lineage).destino, 3);
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa de A"));
}

/// m4: o -g3 do espelho 1 trocado à mão por uma cópia de destino 2. Com o
/// espelho 2 bom, o espelho 1 é regravado e a cópia errada fica à parte. Sem
/// ele, a troca para com a mensagem de m4 e nada é regravado da guarda.
#[test]
fn n3b_misplaced_copy_in_current_destination_message_and_rewrite_from_other_mirror() {
    let mut w = eight_world(2);
    assert!(sync(&mut w.a).promoted);
    sync(&mut w.b);
    let m1 = w.folder(0).to_path_buf();
    to_level_2(&g3(&m1));
    let wrong = std::fs::read(g3(&m1)).unwrap();
    add_task(&mut w.a, "Tarefa um");
    sync(&mut w.a);
    let copy = copy_at(&g3(&m1));
    assert_eq!((copy.header.level, copy.header.destino), (3, 3));
    assert!(aside_bytes(&m1).contains(&wrong));
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    // Sem outro espelho.
    to_level_2(&g3(&m1));
    let wrong = std::fs::read(g3(&m1)).unwrap();
    let mut cfg = w.a.load_intranet_config().unwrap();
    cfg.folder_files = vec![o1(&m1).display().to_string()];
    w.a.save_intranet_config(&cfg).unwrap();
    add_task(&mut w.a, "Tarefa dois");
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(
        error.contains("guarda uma cópia de outra etapa da pasta (destino 2)")
            && error.contains("guardada à parte em"),
        "{error}"
    );
    assert_eq!(std::fs::read(g3(&m1)).unwrap(), wrong);
    assert!(aside_bytes(&m1).contains(&wrong));
    assert_eq!(w.a.list_offline_outbox().unwrap().len(), 1);
}

/// 3a: um nome antigo com bytes que não abrem nunca para a troca; ele
/// recebe o marcador depois de guardados os bytes à parte.
#[test]
fn n3b_unreadable_old_name_never_stops_exchange() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let lineage = w.lineage();
    sharedfolder::write_for_test(
        &o1(&f),
        OLD_KEY,
        &WriteRequest {
            lineage: &lineage,
            revision: 50,
            writer: "outro",
            writer_name: "Servidor B",
            schema_version: 22,
        },
        2,
        0,
        "",
        "",
    );
    let unreadable = std::fs::read(o1(&f)).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    sync(&mut w.a);
    assert!(w.a.list_offline_outbox().unwrap().is_empty());
    assert_g3_marker(&o1(&f));
    assert!(aside_bytes(&f).contains(&unreadable));
    sync(&mut w.b);
    assert!(has_task(&w.b, "Tarefa de A"));
}

// ------------------------------------------------------------------ phone --

/// m8: o celular nunca faz a primeira gravação de uma pasta.
#[test]
fn n3b_phone_never_first_writes() {
    on();
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("Drive");
    std::fs::create_dir_all(&f).unwrap();
    let picked = g3(&f);
    std::fs::write(&picked, b"").unwrap();
    let mut p = phone(
        dir.path(),
        "celular.sqlite3",
        vec![picked.display().to_string()],
    );
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(
        error.contains(
            "Crie a pasta num computador com o Ponte atualizado e escolha aqui o arquivo da pasta terminado em -g3.ponte (por exemplo, ponte-sync-g3.ponte)."
        ),
        "{error}"
    );
    assert_eq!(files_in(&f), vec![G3.to_owned()]);
    assert_eq!(std::fs::read(&picked).unwrap().len(), 0);
    std::fs::remove_file(&picked).unwrap();
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(error.contains("Crie a pasta num computador"), "{error}");
    assert!(files_in(&f).is_empty());
}

/// §1.5: o Ponte de bolso 0.30 numa pasta que nenhum computador subiu para:
/// nada é gravado e a fila fica.
#[test]
fn n3b_phone_0_30_with_9_2_stops_and_keeps_queue() {
    let w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    let picked = o2(&f);
    let before = std::fs::read(&picked).unwrap();
    let mut p = phone(
        w.dir.path(),
        "celular.sqlite3",
        vec![picked.display().to_string()],
    );
    p.import_capture(&crate::model::sample_capture()).unwrap();
    let queued = p.list_offline_outbox().unwrap().len();
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(
        error.contains("O arquivo da pasta ainda é da versão anterior. Sincronize primeiro um computador com o Ponte atualizado; até lá o trabalho fica guardado aqui."),
        "{error}"
    );
    assert_eq!(std::fs::read(&picked).unwrap(), before);
    assert_eq!(p.list_offline_outbox().unwrap().len(), queued);
    assert!(!g3(&f).exists());
}

/// §1.7, celular: o arquivo escolhido é um marcador. Autenticado, pede que
/// se escolha o -g3; só pista (outra senha), diz que a senha mudou, com a
/// frase da réplica. Os pendentes ficam como estão.
#[test]
fn n3b_phone_stub_asks_to_pick_g3_and_keeps_pendings() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let pending = w.dir.path().join("pendente.ponte");
    std::fs::copy(g3(&f), &pending).unwrap();
    let kept = std::fs::read(&pending).unwrap();
    let mut p = phone(
        w.dir.path(),
        "celular.sqlite3",
        vec![o1(&f).display().to_string(), pending.display().to_string()],
    );
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(
        error.contains("O arquivo da pasta foi atualizado. Escolha em Ajustes o arquivo ponte-sync-g3.ponte, na mesma pasta do Drive."),
        "{error}"
    );
    assert_eq!(std::fs::read(&pending).unwrap(), kept);
    let lineage = w.lineage();
    sharedfolder::write_for_test(
        &o1(&f),
        OLD_KEY,
        &WriteRequest {
            lineage: &lineage,
            revision: 9,
            writer: "outro",
            writer_name: "Servidor B",
            schema_version: 23,
        },
        3,
        3,
        "",
        G3,
    );
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(
        error.contains("A senha da pasta mudou em outro aparelho. Digite a senha nova e escolha em Ajustes o arquivo ponte-sync-g3.ponte. Também pode ser que a nuvem ainda não tenha terminado de sincronizar esta pasta: espere e tente de novo antes de mudar a senha."),
        "{error}"
    );
    assert_eq!(std::fs::read(&pending).unwrap(), kept);
}

// ------------------------------------------------------------------- team --

/// RF2 e 1a: o principal responde 503 a `Sync`, `Mutate` e `ReceiptOf` de
/// nível 2, antes de abrir o acervo; a um de nível 3 responde, e o retrato
/// diz o esquema 23.
#[test]
fn n3b_host_answers_503_to_level_2_mutate_sync_receiptof() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("host.sqlite3");
    let token = crate::intranet::generate_token();
    let mut host = Store::open(&db).unwrap();
    host.save_intranet_config(&IntranetConfig {
        mode: IntranetMode::Host,
        member_name: "Servidor A".into(),
        bind_addr: "127.0.0.1:0".into(),
        host_url: "http://127.0.0.1:7878".into(),
        cabinet_token: token.clone(),
        ..IntranetConfig::default()
    })
    .unwrap();
    host.import_capture(&crate::model::sample_capture())
        .unwrap();
    drop(host);
    let sync_request = || RpcRequest::Sync {
        since_revision: None,
        known_epoch: String::new(),
    };
    let requests = [
        sync_request(),
        RpcRequest::Mutate {
            actor: "Servidor B".into(),
            mutation: IntranetMutation::SaveNote {
                document_id: 1,
                note: "Nota".into(),
                expected_version: None,
            },
            client_schema: 21,
            expected_generation: String::new(),
            mutation_uid: "0123456789abcdef0123456789abcdef".into(),
            idents: Vec::new(),
            refs: None,
            leaves: None,
            frame: None,
        },
        RpcRequest::ReceiptOf {
            mutation_uid: "0123456789abcdef0123456789abcdef".into(),
            idents: Vec::new(),
        },
    ];
    for request in requests {
        let body = serde_json::to_vec(&RpcRequest::V2 {
            level: 2,
            request: Box::new(request),
        })
        .unwrap();
        let (status, answer) = crate::intranet::answer_rpc(&db, &token, &body);
        assert_eq!(status, 503);
        match answer {
            RpcResponse::Error { message } => {
                assert_eq!(message, crate::intranet::LEVEL_REFUSED)
            }
            other => panic!("{other:?}"),
        }
    }
    let body = serde_json::to_vec(&RpcRequest::V2 {
        level: 3,
        request: Box::new(sync_request()),
    })
    .unwrap();
    let (status, answer) = crate::intranet::answer_rpc(&db, &token, &body);
    assert_eq!(status, 200);
    match answer {
        RpcResponse::Snapshot(snapshot) => assert_eq!(snapshot.schema_version, 23),
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------- revisão da N3b2 --

/// Roda `action` uma vez, logo antes da primeira troca de nome para `target`.
fn once_at(target: PathBuf, action: std::rc::Rc<dyn Fn()>) {
    hooks::BEFORE_RENAME.with(|h| {
        *h.borrow_mut() = Some(Box::new(move |path: &Path| {
            if path == target {
                action();
            } else {
                once_at(target.clone(), action.clone());
            }
        }))
    });
}

/// A cópia em `path` regravada com um cabeçalho de nível 4 (um Ponte mais
/// novo): só a pista em claro diz isso.
fn newer_ponte_at(path: &Path, lineage: &str) {
    sharedfolder::write_for_test(
        path,
        KEY,
        &WriteRequest {
            lineage,
            revision: 999,
            writer: "mais-novo",
            writer_name: "Servidor B",
            schema_version: 23,
        },
        4,
        3,
        "",
        "",
    );
}

/// Revisão 1: numa troca que conclui (primeira tomada do -g3), o espelho
/// novo sem -g3 espera pela cópia em conflito do outro espelho, e a
/// mensagem diz isso, não que um espelho está fora. Nada vai ao espelho
/// novo.
///
/// Vermelho em 7e2ac48: o motivo do espelho retido se perde no `bail!` e a
/// mensagem diz "não está acessível agora".
#[test]
fn n3b2r_resume_names_the_conflict_copy_not_a_mirror_out() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let m1 = w.folder(0).to_path_buf();
    std::fs::copy(g3(&m1), m1.join("ponte-sync-g3 (1).ponte")).unwrap();
    let m2 = w.dir.path().join("Pendrive");
    std::fs::create_dir_all(&m2).unwrap();
    let mut cfg = w.b.load_intranet_config().unwrap();
    cfg.folder_files.push(o1(&m2).display().to_string());
    w.b.save_intranet_config(&cfg).unwrap();
    let error = try_sync(&mut w.b).unwrap_err().to_string();
    assert!(
        error.contains("ponte-sync-g3 (1).ponte") && error.contains("cópias em conflito"),
        "{error}"
    );
    assert!(!error.contains("acessível"), "{error}");
    assert!(files_in(&m2).is_empty(), "{:?}", files_in(&m2));
}

/// Revisão 2 (§1.7, RF18): um irmão em conflito nunca é base sozinho. Sem
/// cópia no nome do destino, a troca para com "ainda não chegou", nada é
/// adotado nem gravado e a fila fica.
///
/// Vermelho em 7e2ac48: o irmão entra como base; com fila, a troca termina
/// em "Nenhuma pasta pôde ser gravada".
#[test]
fn n3b2r_a_conflict_sibling_alone_is_never_the_base() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    sync(&mut w.b);
    let f = w.folder(0).to_path_buf();
    let sibling = f.join("ponte-sync-g3 (1).ponte");
    std::fs::rename(g3(&f), &sibling).unwrap();
    let sibling_bytes = std::fs::read(&sibling).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(error.contains("ainda não chegou"), "{error}");
    // Re-revisão 2: o irmão é nomeado e a saída é dita.
    assert!(
        error.contains("ponte-sync-g3 (1).ponte") && error.contains("Equipe e sincronização"),
        "{error}"
    );
    assert_eq!(w.a.list_offline_outbox().unwrap().len(), 1);
    assert!(!g3(&f).exists());
    assert_eq!(std::fs::read(&sibling).unwrap(), sibling_bytes);
    let error = try_sync(&mut w.b).unwrap_err().to_string();
    assert!(error.contains("ainda não chegou"), "{error}");
}

/// Revisão 3: um nome antigo que não é arquivo do Ponte (lixo) fica à
/// parte, byte a byte, e recebe o marcador; a troca seguinte não tem nada a
/// fazer. Um arquivo vazio pode ser um envio que a nuvem ainda não terminou:
/// fica como está, com o aviso. Um que muda no meio da troca fica como está e é coberto na
/// seguinte, guardado à parte também.
///
/// Vermelho em 7e2ac48: o nome lido como "sem arquivo" nunca é guardado nem
/// coberto (`Stubbed::Changed` para sempre).
#[test]
fn n3b2r_an_old_name_that_is_no_ponte_file_is_kept_aside_and_covered() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let garbage = b"isto nao e um arquivo do Ponte".to_vec();
    std::fs::write(o1(&f), &garbage).unwrap();
    std::fs::write(o2(&f), b"").unwrap();
    add_task(&mut w.a, "Tarefa de A");
    sync(&mut w.a);
    assert_g3_marker(&o1(&f));
    assert_eq!(std::fs::read(o2(&f)).unwrap(), b"", "o vazio fica");
    let aside = aside_bytes(&f);
    assert!(aside.contains(&garbage), "{}", aside.len());
    let again = sync(&mut w.a);
    assert!(again.written_to.is_empty(), "{:?}", again.written_to);
    assert!(
        again
            .notes
            .iter()
            .any(|n| n.contains("ainda está chegando")),
        "{:?}",
        again.notes
    );
    assert!(
        !again.notes.iter().any(|n| n.contains("mudou durante")),
        "{:?}",
        again.notes
    );
    // Mudou no meio da troca: fica como está.
    let first = b"lixo um".to_vec();
    let second = b"lixo dois, gravado no meio".to_vec();
    std::fs::write(o1(&f), &first).unwrap();
    let (target, late) = (o1(&f), second.clone());
    once_at(
        o1(&f),
        std::rc::Rc::new(move || std::fs::write(&target, &late).unwrap()),
    );
    let _ = try_sync(&mut w.a);
    hooks::BEFORE_RENAME.with(|h| *h.borrow_mut() = None);
    assert_eq!(
        std::fs::read(o1(&f)).unwrap(),
        second,
        "nunca coberto às cegas"
    );
    sync(&mut w.a);
    assert_g3_marker(&o1(&f));
    assert!(aside_bytes(&f).contains(&second));
}

/// Re-revisão 1: um arquivo do Ponte que ainda chega pela nuvem (o começo
/// certo, a linha do cabeçalho sem fim; ou só um pedaço do começo) nunca é
/// guardado em pedaço nem coberto: fica como está, com um aviso que não diz
/// que ele "mudou".
///
/// Vermelho em 38c5d83: o pedaço vai à parte e o marcador toma o nome.
#[test]
fn n3b2r_a_ponte_file_still_arriving_at_an_old_name_is_left_alone() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let whole = std::fs::read(g3(&f)).unwrap();
    let line_end = whole.iter().position(|b| *b == b'\n').unwrap();
    let second_end = line_end
        + 1
        + whole[line_end + 1..]
            .iter()
            .position(|b| *b == b'\n')
            .unwrap();
    let truncated = whole[..second_end - 5].to_vec();
    let prefix = whole[..7].to_vec();
    // (A cópia 8 que a subida substituiu já está à parte.)
    let before = aside_bytes(&f);
    std::fs::write(o1(&f), &truncated).unwrap();
    std::fs::write(o2(&f), &prefix).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let report = sync(&mut w.a);
    assert_eq!(std::fs::read(o1(&f)).unwrap(), truncated);
    assert_eq!(std::fs::read(o2(&f)).unwrap(), prefix);
    assert_eq!(aside_bytes(&f), before, "nenhum pedaço à parte");
    for notes in [&report.notes, &sync(&mut w.a).notes] {
        assert!(
            notes
                .iter()
                .filter(|n| n.contains("ainda está chegando"))
                .count()
                == 2,
            "{notes:?}"
        );
        assert!(
            !notes.iter().any(|n| n.contains("mudou durante")),
            "{notes:?}"
        );
    }
}

/// Revisão 3: o nome antigo que um Ponte mais novo gravou nunca é coberto.
#[test]
fn n3b2r_an_old_name_of_a_newer_ponte_is_never_covered() {
    let mut w = eight_world(1);
    assert!(sync(&mut w.a).promoted);
    let f = w.folder(0).to_path_buf();
    let lineage = w.lineage();
    newer_ponte_at(&o2(&f), &lineage);
    let newer = std::fs::read(o2(&f)).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let report = sync(&mut w.a);
    assert_eq!(std::fs::read(o2(&f)).unwrap(), newer);
    assert!(
        report.notes.iter().any(|n| n.contains("Ponte mais novo")),
        "{:?}",
        report.notes
    );
}

/// Revisão 4: no celular, a cópia de trabalho tem outro nome
/// (`sync-work-<instante>.ponte`): a mensagem da pasta nova nunca o usa.
#[test]
fn n3b2r_phone_new_folder_message_never_names_the_working_copy() {
    on();
    let dir = tempfile::tempdir().unwrap();
    let picked = dir.path().join("sync-work-1700000000000.ponte");
    std::fs::write(&picked, b"").unwrap();
    let mut p = phone(
        dir.path(),
        "celular.sqlite3",
        vec![picked.display().to_string()],
    );
    let error = try_sync(&mut p).unwrap_err().to_string();
    assert!(error.contains("terminado em -g3.ponte"), "{error}");
    assert!(!error.contains("sync-work"), "{error}");
}

/// Revisão 5 (RF16): uma pista em claro de um Ponte mais novo no destino de
/// um espelho não para a troca que tem base no outro: o espelho fica retido
/// (nunca gravado) e o aviso pede para atualizar. Sem base em nenhum, para.
///
/// Vermelho em 7e2ac48: a troca para em qualquer caso.
#[test]
fn n3b2r_a_newer_hint_in_one_mirror_holds_it_and_the_exchange_goes_on() {
    let mut w = eight_world(2);
    assert!(sync(&mut w.a).promoted);
    sync(&mut w.b);
    let (m1, m2) = (w.folder(0).to_path_buf(), w.folder(1).to_path_buf());
    let lineage = w.lineage();
    newer_ponte_at(&g3(&m2), &lineage);
    let newer = std::fs::read(g3(&m2)).unwrap();
    add_task(&mut w.a, "Tarefa de A");
    let report = try_sync(&mut w.a).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        report.notes.iter().any(|n| n.contains("Ponte mais novo")),
        "{:?}",
        report.notes
    );
    assert_eq!(std::fs::read(g3(&m2)).unwrap(), newer, "nunca gravado");
    assert!(copy_at(&g3(&m1))
        .payload
        .snapshot
        .tasks
        .iter()
        .any(|t| t.title == "Tarefa de A"));
    newer_ponte_at(&g3(&m1), &lineage);
    let error = try_sync(&mut w.a).unwrap_err().to_string();
    assert!(error.contains("Ponte mais novo"), "{error}");
}

/// F4b: o pedido de número de uma cópia doadora é ignorado.
#[test]
fn f4b_donor_claim_is_ignored() {
    let mut w = nine_two_world(1);
    let f = w.folder(0).to_path_buf();
    let read_by_b = std::fs::read(o2(&f)).unwrap();
    assert!(sync(&mut w.a).promoted);
    let mut capture = crate::manual::ManualFields {
        kind: "ligacao".into(),
        title: "Registro do aparelho antigo".into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: "Texto".into(),
    }
    .capture(crate::model::MANUAL_PENDING, "Servidor B");
    capture.request_id = uuid::Uuid::new_v4().to_string();
    let claim = format!("MANUAL-{}/0050", chrono::Local::now().format("%Y"));
    let mut entry = old_entries("pedido", first_document(&g3(&f))).remove(0);
    entry.label = "Registro manual novo".into();
    entry.mutation = serde_json::from_value(serde_json::json!({
        "ImportCapture": { "capture": capture, "claim": claim }
    }))
    .unwrap();
    entry.created = Vec::new();
    old_level_2_write(&o2(&f), &read_by_b, vec![entry]);
    sync(&mut w.a);
    let numbers: Vec<String> =
        w.a.list_documents("")
            .unwrap()
            .into_iter()
            .filter(|d| d.title == "Registro do aparelho antigo")
            .map(|d| d.document_number)
            .collect();
    assert_eq!(numbers.len(), 1, "{:?}", w.a.list_sync_conflicts());
    assert!(numbers[0].ends_with("/0001"), "{numbers:?}");
}
