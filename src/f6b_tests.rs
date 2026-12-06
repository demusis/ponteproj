//! F6b (`desenho-fechamento-v4.md` §6, contrato C6): projetos e categorias
//! na Lixeira, e as exclusões antigas desses tipos ainda na fila (RF10).
//! Dois acervos numa pasta, e a equipe.

use crate::intranet::{
    ConflictResolution, IntranetConfig, IntranetMode, IntranetMutation, OutboxEntry, SyncConflict,
};
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";

fn folder_config(member: &str, files: Vec<String>) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: files,
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn sync(store: &mut Store, file: &Path) {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_files = vec![file.display().to_string()];
    store.save_intranet_config(&cfg).unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap();
}

/// A e B em dia numa pasta de nível 3.
struct World {
    _dir: tempfile::TempDir,
    file: PathBuf,
    a: Store,
    b: Store,
}

fn world() -> World {
    crate::idents::hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Drive");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("ponte-sync.ponte");
    let paths = vec![file.display().to_string()];
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&folder_config("Servidor A", paths.clone()))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a, &file);
    let mut b = Store::open(&dir.path().join("b.sqlite3")).unwrap();
    b.save_intranet_config(&folder_config("Servidor B", paths))
        .unwrap();
    sync(&mut b, &file);
    World {
        _dir: dir,
        file,
        a,
        b,
    }
}

impl World {
    fn sa(&mut self) {
        sync(&mut self.a, &self.file);
    }
    fn sb(&mut self) {
        sync(&mut self.b, &self.file);
    }
}

fn local() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.member_name = "Servidor A".into();
    store.save_intranet_config(&cfg).unwrap();
    (dir, store)
}

fn project(store: &mut Store, name: &str) -> String {
    store
        .save_project(&crate::projects::Project::new(name))
        .unwrap()
        .uid
}

fn category(store: &mut Store, name: &str) -> String {
    store
        .save_category(&crate::categories::Category {
            name: name.into(),
            ..Default::default()
        })
        .unwrap()
        .uid
}

fn row(store: &Store, kind: Kind, uid: &str) -> i64 {
    crate::trash::row_of_uid(&store.conn, kind, uid)
        .unwrap()
        .unwrap_or_else(|| panic!("sem {uid}"))
}

fn target(store: &Store, kind: Kind, uid: &str) -> Target {
    Target {
        kind,
        id: row(store, kind, uid),
    }
}

fn trashed(store: &Store, kind: Kind, uid: &str) -> bool {
    crate::trash::trashed_uids(&store.conn, kind)
        .unwrap()
        .contains(uid)
}

fn present(store: &Store, kind: Kind, uid: &str) -> bool {
    crate::trash::row_of_uid(&store.conn, kind, uid)
        .unwrap()
        .is_some()
}

/// A passagem e os apelidos da estadia de `uid` na Lixeira.
fn stay(store: &Store, kind: Kind, uid: &str) -> (String, Vec<String>) {
    crate::trash::stay(&store.conn, kind, row(store, kind, uid))
        .unwrap()
        .expect("na Lixeira")
}

fn cards(store: &Store) -> Vec<SyncConflict> {
    store.list_sync_conflicts().unwrap()
}

fn reasons(store: &Store) -> Vec<String> {
    cards(store).into_iter().map(|c| c.reason).collect()
}

fn task_in(store: &mut Store, title: &str, project: &str, categories: &[String]) -> i64 {
    let mut task = Task::standalone();
    task.title = title.into();
    task.project_uid = project.into();
    task.categories = categories.to_vec();
    store.save_task(&task).unwrap()
}

/// A tarefa de título `title`, como gravada (também na Lixeira).
fn task_titled(store: &Store, title: &str) -> Task {
    let rows: Vec<Vec<u8>> = store
        .conn
        .prepare("SELECT payload FROM tasks")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    rows.into_iter()
        .map(|b| serde_json::from_slice::<Task>(&crate::protection::unseal(&b).unwrap()).unwrap())
        .find(|t| t.title == title)
        .unwrap_or_else(|| panic!("sem a tarefa {title}"))
}

/// Uma exclusão feita antes da atualização, ainda na fila deste aparelho,
/// com as provas que a 0.53 já capturava.
fn queue_old(store: &Store, mutation: IntranetMutation) -> String {
    let uid = uuid::Uuid::new_v4().simple().to_string();
    let refs = crate::idrefs::Refs::capture(&store.conn, &mutation, None).unwrap();
    let entry = OutboxEntry {
        id: 0,
        created_at: chrono::Utc::now().to_rfc3339(),
        actor: "Servidor B".into(),
        label: "Exclusão antiga".into(),
        mutation,
        base: None,
        uid: uid.clone(),
        created: Vec::new(),
        attempted: false,
        idents: Vec::new(),
        refs,
        leaves: None,
    };
    store
        .conn
        .execute(
            "INSERT INTO offline_outbox(created_at,payload) VALUES(?1,?2)",
            rusqlite::params![
                entry.created_at,
                crate::protection::seal(&serde_json::to_vec(&entry).unwrap()).unwrap()
            ],
        )
        .unwrap();
    uid
}

/// A passagem derivada do uid da alteração convertida (§6.2).
fn converted(uid: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("ponte-passagem-conv\n{uid}").as_bytes())
    )
}

fn old_delete_project(uid: &str, version: i64) -> IntranetMutation {
    IntranetMutation::DeleteProject {
        uid: uid.into(),
        expected_version: Some(version),
    }
}

// ---------------------------------------------------------- projetos --

/// A exclui o projeto: ele vai para a Lixeira, as tarefas o mantêm (nos dois
/// acervos), a escolha e o resumo dos projetos não o mostram, e a fila leva
/// o "mover" por uid, nunca a exclusão antiga. A restaura e tudo volta.
#[test]
fn f6_project_trash_restore_keeps_tasks() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    task_in(&mut w.a, "Tarefa do projeto", &p, &[]);
    w.sa();
    w.sb();
    w.a.delete_project(&p).unwrap();
    assert!(trashed(&w.a, Kind::Project, &p), "na Lixeira");
    assert!(present(&w.a, Kind::Project, &p), "a linha fica");
    assert_eq!(task_titled(&w.a, "Tarefa do projeto").project_uid, p);
    let queued = w.a.list_offline_outbox().unwrap();
    assert!(queued.iter().any(|e| matches!(&e.mutation,
        IntranetMutation::TrashByUid { kind, uid, .. } if kind == "project" && *uid == p)));
    assert!(!queued
        .iter()
        .any(|e| matches!(e.mutation, IntranetMutation::DeleteProject { .. })));
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
    assert!(!w
        .a
        .project_overview(today)
        .unwrap()
        .iter()
        .any(|o| o.project.uid == p));
    w.sa();
    w.sb();
    assert!(trashed(&w.b, Kind::Project, &p));
    assert_eq!(task_titled(&w.b, "Tarefa do projeto").project_uid, p);
    // Uma tarefa salva com o projeto na Lixeira (tela antiga aberta) o mantém.
    task_in(&mut w.b, "Tarefa nova", &p, &[]);
    assert_eq!(task_titled(&w.b, "Tarefa nova").project_uid, p);
    w.sb();
    let back = target(&w.a, Kind::Project, &p);
    w.a.restore_item(back).unwrap();
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        assert!(!trashed(store, Kind::Project, &p));
        assert!(store
            .list_projects_active()
            .unwrap()
            .iter()
            .any(|x| x.uid == p));
        assert_eq!(task_titled(store, "Tarefa do projeto").project_uid, p);
        assert_eq!(task_titled(store, "Tarefa nova").project_uid, p);
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// O projeto apagado de vez depois de excluído: as tarefas perdem o
/// vínculo e a marca de exclusão leva o uid verdadeiro (F4c).
#[test]
fn f6_project_purge_after_delete_frees_tasks_and_marks_the_uid() {
    let (_dir, mut c) = local();
    let p = project(&mut c, "Projeto vencido");
    let k = category(&mut c, "Categoria vencida");
    task_in(&mut c, "Tarefa", &p, std::slice::from_ref(&k));
    c.delete_project(&p).unwrap();
    c.delete_category(&k).unwrap();
    let (tp, tk) = (
        target(&c, Kind::Project, &p),
        target(&c, Kind::Category, &k),
    );
    c.purge_trash_item(tp).unwrap();
    c.purge_trash_item(tk).unwrap();
    let t = task_titled(&c, "Tarefa");
    assert!(t.project_uid.is_empty() && t.categories.is_empty());
    let marks: Vec<(String, String)> = c
        .conn
        .prepare("SELECT kind,key FROM purge_marks ORDER BY kind")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        marks,
        vec![("category".to_owned(), k), ("project".to_owned(), p)]
    );
}

/// §6.4: B, sem rede, apaga de vez o projeto que A restaurou. Nada é
/// apagado; B recebe o cartão de restaurado.
#[test]
fn f6_project_purge_restored_elsewhere() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    task_in(&mut w.a, "Tarefa do projeto", &p, &[]);
    w.sa();
    w.sb();
    w.a.delete_project(&p).unwrap();
    w.sa();
    w.sb();
    let tb = target(&w.b, Kind::Project, &p);
    w.b.purge_trash_item(tb).unwrap();
    let ta = target(&w.a, Kind::Project, &p);
    w.a.restore_item(ta).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(present(store, Kind::Project, &p), "nada apagado");
        assert!(!trashed(store, Kind::Project, &p));
        assert_eq!(task_titled(store, "Tarefa do projeto").project_uid, p);
    }
    let said = reasons(&w.b);
    assert!(
        said.iter()
            .any(|r| r.contains(crate::trash::PURGE_RESTORED)),
        "{said:?}"
    );
}

/// §6.4: o item na Lixeira de um lado e editado do outro. A edição é
/// recusada aqui e vira cartão lá; nunca restaura sozinha.
#[test]
fn f6_edit_of_project_or_category_in_the_lixeira_is_refused() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    let k = category(&mut w.a, "Categoria K");
    w.sa();
    w.sb();
    w.a.delete_project(&p).unwrap();
    w.a.delete_category(&k).unwrap();
    // Aqui: recusada já.
    let mut edit = w.a.get_project(&p).unwrap().unwrap();
    edit.name = "Projeto P, alterado".into();
    let error = w.a.save_project(&edit).unwrap_err().to_string();
    assert!(error.contains("Lixeira"), "{error}");
    let mut kedit =
        w.a.list_categories()
            .unwrap()
            .into_iter()
            .find(|c| c.uid == k)
            .unwrap();
    kedit.name = "Categoria K, alterada".into();
    let error = w.a.save_category(&kedit).unwrap_err().to_string();
    assert!(error.contains("Lixeira"), "{error}");
    // Do outro lado, sem rede: vira cartão.
    let version = w.b.project_version(&p).unwrap();
    w.b.save_project_checked(&edit, Some(version)).unwrap();
    let version = w.b.category_version(&k).unwrap();
    w.b.save_category_checked(&kedit, Some(version)).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(trashed(store, Kind::Project, &p));
        assert!(trashed(store, Kind::Category, &k));
        assert_eq!(store.get_project(&p).unwrap().unwrap().name, "Projeto P");
    }
    assert_eq!(cards(&w.b).len(), 2, "{:?}", reasons(&w.b));
    assert!(reasons(&w.b).iter().all(|r| r.contains("Lixeira")));
}

/// B, sem rede, exclui o projeto; A o altera. O "mover" de B vira o cartão
/// de edição; "Usar a minha" e "Combinar" levam o projeto para a Lixeira,
/// com a alteração de A, sem voltar ao cartão.
#[test]
fn f6_move_card_of_a_project_keep_mine_and_merge() {
    for resolution in [ConflictResolution::KeepLocal, ConflictResolution::Merge] {
        let mut w = world();
        let p = project(&mut w.a, "Projeto P");
        w.sa();
        w.sb();
        w.b.delete_project(&p).unwrap();
        let mut edit = w.a.get_project(&p).unwrap().unwrap();
        edit.name = "Projeto P, alterado".into();
        let version = w.a.project_version(&p).unwrap();
        w.a.save_project_checked(&edit, Some(version)).unwrap();
        w.sa();
        w.sb();
        let card = cards(&w.b)
            .into_iter()
            .find(|c| matches!(c.mutation, IntranetMutation::TrashByUid { .. }))
            .unwrap_or_else(|| panic!("o cartão do mover: {:?}", reasons(&w.b)));
        assert!(
            card.reason.contains(crate::intranet::EDIT_CONFLICT),
            "{}",
            card.reason
        );
        w.b.resolve_sync_conflict(card.id, resolution).unwrap();
        w.sb();
        w.sa();
        for store in [&w.a, &w.b] {
            assert!(trashed(store, Kind::Project, &p), "{resolution:?}");
            assert_eq!(
                store.get_project(&p).unwrap().unwrap().name,
                "Projeto P, alterado"
            );
            assert!(cards(store).is_empty(), "{:?}", reasons(store));
        }
    }
}

// -------------------------------------------------------- categorias --

/// A exclui a categoria: tarefas e documentos mantêm o uid, a escolha não a
/// mostra. B a restaura e ela volta nos dois.
#[test]
fn f6_category_trash_hides_chip_and_restore_brings_back() {
    let mut w = world();
    let k = category(&mut w.a, "Categoria C");
    task_in(&mut w.a, "Tarefa marcada", "", std::slice::from_ref(&k));
    let doc = w.a.list_documents("").unwrap()[0].id;
    w.a.set_document_categories(doc, std::slice::from_ref(&k))
        .unwrap();
    w.sa();
    w.sb();
    w.a.delete_category(&k).unwrap();
    assert!(w
        .a
        .list_offline_outbox()
        .unwrap()
        .iter()
        .any(|e| matches!(&e.mutation,
            IntranetMutation::TrashByUid { kind, uid, .. } if kind == "category" && *uid == k)));
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        assert!(trashed(store, Kind::Category, &k));
        assert!(!store
            .list_categories_active()
            .unwrap()
            .iter()
            .any(|c| c.uid == k));
        assert_eq!(
            task_titled(store, "Tarefa marcada").categories,
            vec![k.clone()]
        );
        let doc = store.list_documents("").unwrap()[0].id;
        assert_eq!(
            store.load_work_context(doc).unwrap().categories,
            vec![k.clone()]
        );
    }
    let back = target(&w.b, Kind::Category, &k);
    w.b.restore_item(back).unwrap();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(store
            .list_categories_active()
            .unwrap()
            .iter()
            .any(|c| c.uid == k));
        assert_eq!(
            task_titled(store, "Tarefa marcada").categories,
            vec![k.clone()]
        );
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// §6.4: B, sem rede, restaura a categoria que A apagou de vez. Nada é
/// recriado, e o cartão de B diz o nome dela.
#[test]
fn f6_restore_of_a_category_purged_elsewhere_is_a_card_with_its_name() {
    let mut w = world();
    let k = category(&mut w.a, "Categoria Antiga");
    w.sa();
    w.sb();
    w.a.delete_category(&k).unwrap();
    w.sa();
    w.sb();
    let tb = target(&w.b, Kind::Category, &k);
    w.b.restore_item(tb).unwrap();
    let ta = target(&w.a, Kind::Category, &k);
    w.a.purge_trash_item(ta).unwrap();
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        assert!(!present(store, Kind::Category, &k), "nada recriado");
    }
    let card = cards(&w.b)
        .into_iter()
        .find(|c| matches!(c.mutation, IntranetMutation::RestoreByUid { .. }))
        .unwrap_or_else(|| panic!("o cartão: {:?}", reasons(&w.b)));
    assert!(
        card.reason.contains(crate::trash::RESTORE_GONE),
        "{}",
        card.reason
    );
    assert!(
        card.local_summary.contains("Categoria Antiga"),
        "{}",
        card.local_summary
    );
}

// ------------------------------------------------ exclusões antigas --

/// RF10: uma exclusão de projeto e uma de categoria, feitas antes da
/// atualização e ainda na fila de B, viram "mover para a Lixeira", com a
/// passagem derivada do uid da alteração, igual nos dois acervos.
#[test]
fn f6_old_queue_delete_project_becomes_trash() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    let k = category(&mut w.a, "Categoria K");
    task_in(&mut w.a, "Tarefa", &p, std::slice::from_ref(&k));
    w.sa();
    w.sb();
    let vp = w.b.project_version(&p).unwrap();
    let vk = w.b.category_version(&k).unwrap();
    let up = queue_old(&w.b, old_delete_project(&p, vp));
    let uk = queue_old(
        &w.b,
        IntranetMutation::DeleteCategory {
            uid: k.clone(),
            expected_version: Some(vk),
        },
    );
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(trashed(store, Kind::Project, &p), "não apagado: na Lixeira");
        assert!(trashed(store, Kind::Category, &k));
        assert_eq!(stay(store, Kind::Project, &p).0, converted(&up));
        assert_eq!(stay(store, Kind::Category, &k).0, converted(&uk));
        let t = task_titled(store, "Tarefa");
        assert_eq!((t.project_uid, t.categories), (p.clone(), vec![k.clone()]));
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// RF10, passo 3: a versão esperada da exclusão antiga é conferida antes da
/// conversão. Diferente: cartão com o envelope original, nada movido.
#[test]
fn f6_old_queue_delete_with_another_version_is_a_card() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    w.sa();
    w.sb();
    let vp = w.b.project_version(&p).unwrap();
    queue_old(&w.b, old_delete_project(&p, vp));
    let mut edit = w.a.get_project(&p).unwrap().unwrap();
    edit.objective = "Objetivo novo".into();
    w.a.save_project_checked(&edit, Some(vp)).unwrap();
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        assert!(present(store, Kind::Project, &p));
        assert!(!trashed(store, Kind::Project, &p), "nada movido");
    }
    let card = cards(&w.b)
        .into_iter()
        .find(|c| matches!(c.mutation, IntranetMutation::DeleteProject { .. }))
        .unwrap_or_else(|| panic!("cartão com o original: {:?}", reasons(&w.b)));
    assert!(
        card.reason.contains(crate::intranet::EDIT_CONFLICT),
        "{}",
        card.reason
    );
}

/// RF10: alvo já apagado de vez: confirmado, sem recriar nada. Alvo já na
/// Lixeira: confirmado sem efeito, e a passagem derivada vira apelido.
#[test]
fn f6_old_queue_delete_of_a_purged_or_trashed_project() {
    // Apagado de vez.
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    w.sa();
    w.sb();
    let vp = w.b.project_version(&p).unwrap();
    queue_old(&w.b, old_delete_project(&p, vp));
    w.a.delete_project(&p).unwrap();
    let ta = target(&w.a, Kind::Project, &p);
    w.a.purge_trash_item(ta).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(!present(store, Kind::Project, &p), "não recriado");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
    // Já na Lixeira.
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    w.sa();
    w.sb();
    let vp = w.b.project_version(&p).unwrap();
    let up = queue_old(&w.b, old_delete_project(&p, vp));
    w.a.delete_project(&p).unwrap();
    w.sa();
    let first = stay(&w.a, Kind::Project, &p).0;
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        let (kept, aliases) = stay(store, Kind::Project, &p);
        assert_eq!(kept, first, "fica a passagem presente");
        assert!(aliases.contains(&converted(&up)), "{aliases:?}");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// RF10 na equipe: a exclusão antiga da fila do cliente chega ao principal,
/// que a converte com a passagem derivada do uid da alteração.
#[test]
fn f6_team_old_queue_delete_project_becomes_trash() {
    let mut t = crate::f3a2_tests::Team::new();
    let p = project(&mut t.host, "Projeto da equipe");
    t.client.sync_from_host(false).unwrap();
    let vp = t.client.project_version(&p).unwrap();
    let up = queue_old(&t.client, old_delete_project(&p, vp));
    t.client.sync_from_host(false).unwrap();
    assert!(
        trashed(&t.host, Kind::Project, &p),
        "na Lixeira do principal"
    );
    assert_eq!(stay(&t.host, Kind::Project, &p).0, converted(&up));
    assert!(trashed(&t.client, Kind::Project, &p));
    assert!(cards(&t.client).is_empty(), "{:?}", reasons(&t.client));
}

/// Pela equipe, "Excluir" um projeto e uma categoria é o "mover" por uid.
#[test]
fn f6_team_client_delete_moves_to_the_lixeira() {
    let mut t = crate::f3a2_tests::Team::new();
    let p = project(&mut t.host, "Projeto da equipe");
    let k = category(&mut t.host, "Categoria da equipe");
    t.client.sync_from_host(false).unwrap();
    t.client.delete_project(&p).unwrap();
    t.client.delete_category(&k).unwrap();
    assert!(trashed(&t.host, Kind::Project, &p));
    assert!(trashed(&t.host, Kind::Category, &k));
    assert!(present(&t.host, Kind::Project, &p));
}

// ------------------------------------------------------ cópia de 8 --

/// Um acervo que já tem projetos ou categorias na Lixeira e grava uma cópia
/// de formato 8 (a de antes da 0.54) recebe palavras próprias: o que fazer
/// com esses itens, não só "atualize os outros".
#[test]
fn f6_format_8_copy_with_projects_in_the_lixeira_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ponte-sync.ponte");
    let payload = crate::sharedfolder::Payload {
        snapshot: crate::intranet::CabinetSnapshot {
            trash: vec![crate::intranet::TrashRow {
                kind: "project".into(),
                item_id: 0,
                document_id: None,
                deleted_at: "2026-12-01T10:00:00+00:00".into(),
                uid: Some("a".repeat(32)),
                passage: "b".repeat(32),
                aliases: Vec::new(),
                from_version: Some(1),
            }],
            ..Default::default()
        },
        applied: Vec::new(),
        journal: Vec::new(),
        refs_since: None,
    };
    let request = crate::sharedfolder::WriteRequest {
        lineage: "linhagem-de-teste",
        revision: 1,
        writer: "escritor-de-teste",
        writer_name: "Servidor A",
        schema_version: crate::storage::FOLDER_CONTENT_SCHEMA,
    };
    let error = crate::sharedfolder::write_checked(
        &path,
        KEY,
        &request,
        &payload,
        &crate::sharedfolder::Blobs::default(),
        (crate::sharedfolder::FORMAT, 0),
        None,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("projetos ou categorias"), "{error}");
    assert!(error.contains("Lixeira"), "{error}");
    assert!(!path.exists(), "nada gravado");
}

/// "Excluir" e, em seguida, "Apagar de vez" (o que "Excluir" fazia antes da
/// F6b), para os testes de antes que tratam do item apagado.
/// Numa pasta ainda de formato 8 (sem Lixeira para esses tipos), a
/// exclusão antiga, como a 0.53 a fazia.
pub(crate) fn delete_for_good(store: &mut Store, kind: Kind, uid: &str) {
    let moved = match kind {
        Kind::Project => store.delete_project(uid),
        _ => store.delete_category(uid),
    };
    if let Err(error) = moved {
        assert_eq!(error.to_string(), crate::intranet::FOLDER_NOT_LEVEL_3);
        let (uid, expected_version) = (uid.to_owned(), None);
        crate::f2a_parity::old_delete(
            store,
            match kind {
                Kind::Project => IntranetMutation::DeleteProject {
                    uid,
                    expected_version,
                },
                _ => IntranetMutation::DeleteCategory {
                    uid,
                    expected_version,
                },
            },
        );
        return;
    }
    // Um cliente de equipe vê a Lixeira do principal depois de sincronizar.
    if store.load_intranet_config().unwrap().mode == IntranetMode::Client {
        store.sync_from_host(false).unwrap();
    }
    let target = target(store, kind, uid);
    store.purge_trash_item(target).unwrap();
}

// ------------------------------------------------ revisão independente --

/// §6.1: um nome que só um item na Lixeira tem continua tomado, e a recusa
/// diz onde ele está.
#[test]
fn f6_a_name_taken_in_the_lixeira_says_so() {
    let (_dir, mut c) = local();
    let p = project(&mut c, "Projeto P");
    let k = category(&mut c, "Categoria K");
    c.delete_project(&p).unwrap();
    c.delete_category(&k).unwrap();
    let error = c
        .save_project(&crate::projects::Project::new("projeto p"))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Há um projeto com este nome na Lixeira. Restaure-o ou apague-o de vez na Lixeira."
    );
    let error = c
        .save_category(&crate::categories::Category {
            name: "CATEGORIA K".into(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Há uma categoria com este nome na Lixeira. Restaure-a ou apague-a de vez na Lixeira."
    );
    // Fora da Lixeira, a mensagem de sempre.
    project(&mut c, "Projeto Q");
    let error = c
        .save_project(&crate::projects::Project::new("Projeto Q"))
        .unwrap_err();
    assert_eq!(error.to_string(), "Já existe um projeto com este nome.");
}

/// §6.1: o máximo conta os itens na Lixeira, e a recusa diz quantos.
#[test]
fn f6_the_maximum_counts_the_lixeira_and_says_so() {
    let (_dir, mut c) = local();
    let max = crate::categories::MAX_CATEGORIES;
    let mut uids = Vec::new();
    for n in 0..max {
        uids.push(category(&mut c, &format!("Categoria {n}")));
    }
    c.delete_category(&uids[0]).unwrap();
    c.delete_category(&uids[1]).unwrap();
    let error = c
        .save_category(&crate::categories::Category {
            name: "Mais uma".into(),
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains(&format!("{max} categorias")), "{error}");
    assert!(error.contains("2 delas na Lixeira"), "{error}");
}

/// Passo 3 do RF10: a exclusão antiga que encontra o item já na Lixeira,
/// movido depois de outra versão, é cartão; nada vira apelido.
#[test]
fn f6_old_queue_delete_of_a_trashed_project_with_another_version_is_a_card() {
    let mut w = world();
    let p = project(&mut w.a, "Projeto P");
    w.sa();
    w.sb();
    let vp = w.b.project_version(&p).unwrap();
    let up = queue_old(&w.b, old_delete_project(&p, vp));
    let mut edit = w.a.get_project(&p).unwrap().unwrap();
    edit.objective = "Objetivo novo".into();
    w.a.save_project_checked(&edit, Some(vp)).unwrap();
    w.a.delete_project(&p).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert!(trashed(store, Kind::Project, &p), "fica na Lixeira");
        let (_, aliases) = stay(store, Kind::Project, &p);
        assert!(!aliases.contains(&converted(&up)), "{aliases:?}");
    }
    let card = cards(&w.b)
        .into_iter()
        .find(|c| matches!(c.mutation, IntranetMutation::DeleteProject { .. }))
        .unwrap_or_else(|| panic!("cartão com o original: {:?}", reasons(&w.b)));
    assert!(
        card.reason.contains(crate::intranet::EDIT_CONFLICT),
        "{}",
        card.reason
    );
}

/// Item 4 da revisão: uma reaplicação dentro de outra devolve, ao sair, a
/// alteração de fora.
#[test]
fn f6_a_nested_replay_gives_back_the_outer_change() {
    let mutation = old_delete_project(&"a".repeat(32), 1);
    crate::intranet::replaying_change("de-fora", &mutation, None, || {
        crate::intranet::replaying_change("de-dentro", &mutation, None, || {
            assert_eq!(
                crate::intranet::replayed_change_uid().as_deref(),
                Some("de-dentro")
            );
        });
        assert_eq!(
            crate::intranet::replayed_change_uid().as_deref(),
            Some("de-fora")
        );
    });
    assert_eq!(crate::intranet::replayed_change_uid(), None);
}
