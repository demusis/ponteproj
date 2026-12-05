//! F6a (`desenho-fechamento-v4.md` §6, contrato C6): a passagem pela
//! Lixeira (RF9) com os apelidos, os tipos novos endereçados por uid e o
//! vínculo que não é "ativo" (RF7). Dois acervos, pasta e equipe.

use crate::intranet::{IntranetConfig, IntranetMode, IntranetMutation, SyncConflict};
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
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

/// A e B em dia numa pasta; o documento X (o da captura de exemplo) nos dois.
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
    let store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
    (dir, store)
}

/// O documento X, ativo ou na Lixeira.
fn x(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT min(id) FROM documents", [], |r| r.get(0))
        .unwrap()
}

fn doc(id: i64) -> Target {
    Target {
        kind: Kind::Document,
        id,
    }
}

fn passage(store: &Store, kind: Kind, id: i64) -> Option<(String, String)> {
    use rusqlite::OptionalExtension;
    store
        .conn
        .query_row(
            "SELECT passage,aliases FROM trash WHERE kind=?1 AND item_id=?2",
            rusqlite::params![kind.key(), id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap()
}

fn in_trash(store: &Store, kind: Kind, id: i64) -> bool {
    crate::trash::contains(&store.conn, kind, id).unwrap()
}

fn exists(store: &Store, table: &str, id: i64) -> bool {
    store
        .conn
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"),
            [id],
            |r| r.get(0),
        )
        .unwrap()
}

fn cards(store: &Store) -> Vec<SyncConflict> {
    store.list_sync_conflicts().unwrap()
}

fn reasons(store: &Store) -> Vec<String> {
    cards(store).into_iter().map(|c| c.reason).collect()
}

fn task(store: &mut Store, title: &str, document: Option<i64>, project: &str) -> i64 {
    let mut task = Task::standalone();
    task.title = title.into();
    task.document_id = document;
    task.project_uid = project.into();
    store.save_task(&task).unwrap()
}

fn task_payload(store: &Store, id: i64) -> Task {
    let blob: Vec<u8> = store
        .conn
        .query_row("SELECT payload FROM tasks WHERE id=?1", [id], |r| r.get(0))
        .unwrap();
    serde_json::from_slice(&crate::protection::unseal(&blob).unwrap()).unwrap()
}

fn project(store: &mut Store, name: &str) -> (String, i64) {
    let uid = store
        .save_project(&crate::projects::Project::new(name))
        .unwrap()
        .uid;
    let row = crate::trash::row_of_uid(&store.conn, Kind::Project, &uid)
        .unwrap()
        .unwrap();
    (uid, row)
}

fn category(store: &mut Store, name: &str) -> (String, i64) {
    let uid = store
        .save_category(&crate::categories::Category {
            name: name.into(),
            ..Default::default()
        })
        .unwrap()
        .uid;
    let row = crate::trash::row_of_uid(&store.conn, Kind::Category, &uid)
        .unwrap()
        .unwrap();
    (uid, row)
}

fn row(store: &Store, kind: Kind, uid: &str) -> i64 {
    crate::trash::row_of_uid(&store.conn, kind, uid)
        .unwrap()
        .unwrap_or_else(|| panic!("sem {uid}"))
}

// ------------------------------------------------------------ passages --

/// Cada "mover para a Lixeira" grava uma passagem nova (uuid), não a de
/// legado; ela vai na alteração e é a mesma nos dois acervos.
#[test]
fn f6_local_move_writes_a_new_passage_each_stay() {
    let mut w = world();
    let xa = x(&w.a);
    w.a.trash_item(doc(xa)).unwrap();
    let (first, _) = passage(&w.a, Kind::Document, xa).unwrap();
    assert!(!first.starts_with("l-") && first.len() == 32, "{first}");
    let queued = w.a.list_offline_outbox().unwrap();
    assert!(
        queued.iter().any(|e| matches!(&e.mutation,
            IntranetMutation::TrashItem { passage, .. } if *passage == first)),
        "a passagem vai na alteração"
    );
    w.sa();
    w.sb();
    let xb = x(&w.b);
    assert_eq!(passage(&w.b, Kind::Document, xb).unwrap().0, first);
    w.a.restore_item(doc(xa)).unwrap();
    w.a.trash_item(doc(xa)).unwrap();
    let (second, _) = passage(&w.a, Kind::Document, xa).unwrap();
    assert_ne!(first, second, "uma estadia nova, uma passagem nova");
}

/// m1: A e B mandam X para a Lixeira sem rede. Fica a passagem de quem foi
/// aplicado primeiro; a de B vira apelido, sem cartão; a purga e a
/// restauração de B, com a passagem dele, valem pelo apelido. No terceiro
/// ensaio, B manda e apaga de vez sem rede, e A, antes de B voltar, manda,
/// restaura e manda de novo: a alteração de B viu outra versão de X, não
/// vira apelido da estadia nova, e a purga de B vira o cartão de passagem.
#[test]
fn f6_move_to_trash_already_trashed_keeps_first_passage_and_alias() {
    // Ensaio 1: purga pelo apelido.
    let mut w = world();
    let (xa, xb) = (x(&w.a), x(&w.b));
    w.a.trash_item(doc(xa)).unwrap();
    w.b.trash_item(doc(xb)).unwrap();
    let pa = passage(&w.a, Kind::Document, xa).unwrap().0;
    let pb = passage(&w.b, Kind::Document, xb).unwrap().0;
    assert_ne!(pa, pb);
    w.sa();
    w.sb();
    let (kept, aliases) = passage(&w.b, Kind::Document, x(&w.b)).unwrap();
    assert_eq!(kept, pa, "fica a passagem do primeiro aplicado");
    assert!(aliases.split_whitespace().any(|a| a == pb), "{aliases}");
    assert!(cards(&w.b).is_empty(), "sem cartão: {:?}", reasons(&w.b));
    let xb = x(&w.b);
    w.b.purge_trash_item(doc(xb)).unwrap();
    w.sb();
    w.sa();
    assert!(!exists(&w.a, "documents", xa) && !exists(&w.b, "documents", xb));
    assert!(cards(&w.a).is_empty() && cards(&w.b).is_empty());

    // Ensaio 2: a restauração de B, sem rede, com a passagem dele.
    let mut w = world();
    let (xa, xb) = (x(&w.a), x(&w.b));
    w.a.trash_item(doc(xa)).unwrap();
    w.b.trash_item(doc(xb)).unwrap();
    w.sa();
    // B restaura antes de voltar: a restauração leva pb.
    w.b.restore_item(doc(xb)).unwrap();
    w.sb();
    w.sa();
    assert!(cards(&w.b).is_empty(), "sem cartão: {:?}", reasons(&w.b));
    for store in [&w.a, &w.b] {
        let id = x(store);
        assert!(
            !in_trash(store, Kind::Document, id),
            "restaurado pelo apelido"
        );
        assert!(store.document_state(id).unwrap() == crate::trash::ItemState::Active);
    }

    // Ensaio 3: a estadia nova não é a que B viu (§6.5, ordem sem rede).
    let mut w = world();
    let (xa, xb) = (x(&w.a), x(&w.b));
    w.b.trash_item(doc(xb)).unwrap();
    w.b.purge_trash_item(doc(xb)).unwrap();
    w.a.trash_item(doc(xa)).unwrap();
    w.a.restore_item(doc(xa)).unwrap();
    w.a.trash_item(doc(xa)).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        let id = x(store);
        assert!(exists(store, "documents", id), "nada apagado");
        assert!(in_trash(store, Kind::Document, id), "X continua na Lixeira");
        let (_, aliases) = passage(store, Kind::Document, id).unwrap();
        assert!(aliases.is_empty(), "sem apelido: {aliases}");
    }
    let said = reasons(&w.b);
    assert!(
        said.iter()
            .any(|r| r.contains("voltou para a Lixeira depois")),
        "{said:?}"
    );
}

/// A manda P para a Lixeira e B adota; B, sem rede, pede "Apagar de vez";
/// A restaura, liga uma tarefa e manda P de novo. B volta: P continua na
/// Lixeira, a tarefa mantém o vínculo e B recebe o cartão de passagem. O
/// mesmo pela expiração automática.
#[test]
fn f6_purge_second_passage_refused() {
    for by_expiry in [false, true] {
        let mut w = world();
        let xa = x(&w.a);
        w.a.trash_item(doc(xa)).unwrap();
        w.sa();
        w.sb();
        let xb = x(&w.b);
        if by_expiry {
            let old = (chrono::Utc::now() - chrono::Duration::days(40)).to_rfc3339();
            w.b.conn
                .execute("UPDATE trash SET deleted_at=?1", [old])
                .unwrap();
            assert_eq!(w.b.purge_expired_trash(30).unwrap(), 1);
        } else {
            w.b.purge_trash_item(doc(xb)).unwrap();
        }
        w.a.restore_item(doc(xa)).unwrap();
        let linked = task(&mut w.a, "Tarefa ligada", Some(xa), "");
        w.a.trash_item(doc(xa)).unwrap();
        w.sa();
        w.sb();
        w.sa();
        for store in [&w.a, &w.b] {
            let id = x(store);
            assert!(exists(store, "documents", id), "nada apagado");
            assert!(in_trash(store, Kind::Document, id), "P na Lixeira");
        }
        assert_eq!(task_payload(&w.a, linked).document_id, Some(xa));
        let said = reasons(&w.b);
        assert!(
            said.iter()
                .any(|r| r.contains("voltou para a Lixeira depois")),
            "{said:?}"
        );
    }
}

/// §6.4: B manda X para a Lixeira e apaga de vez sem rede; A manda,
/// restaura e deixa X em uso. B volta: X continua em uso nos dois, o
/// "mover" de B vira o cartão de edição e a purga o de restaurado.
#[test]
fn f6_stale_move_and_purge_never_touch_an_item_restored_elsewhere() {
    let mut w = world();
    let (xa, xb) = (x(&w.a), x(&w.b));
    w.b.trash_item(doc(xb)).unwrap();
    w.b.purge_trash_item(doc(xb)).unwrap();
    w.a.trash_item(doc(xa)).unwrap();
    w.a.restore_item(doc(xa)).unwrap();
    w.sa();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        let id = x(store);
        assert!(exists(store, "documents", id), "nada apagado");
        assert!(!in_trash(store, Kind::Document, id), "X segue em uso");
    }
    let said = reasons(&w.b);
    assert!(
        said.iter()
            .any(|r| r.contains(crate::trash::PURGE_RESTORED)),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|r| r.contains(crate::intranet::EDIT_CONFLICT)),
        "{said:?}"
    );
}

/// O mesmo numa equipe: o cliente pede "Apagar de vez" fora de alcance; o
/// principal restaura e manda de novo para a Lixeira.
#[test]
fn f6_team_purge_second_passage_refused() {
    let mut t = crate::f3a2_tests::Team::new();
    let x_host = x(&t.host);
    t.host.trash_item(doc(x_host)).unwrap();
    t.client.sync_from_host(false).unwrap();
    let x_client = x(&t.client);
    assert_eq!(
        passage(&t.client, Kind::Document, x_client),
        passage(&t.host, Kind::Document, x_host),
        "a mesma passagem nos dois"
    );
    t.offline();
    t.client.purge_trash_item(doc(x_client)).unwrap();
    t.host.restore_item(doc(x_host)).unwrap();
    t.host.trash_item(doc(x_host)).unwrap();
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert!(exists(&t.host, "documents", x_host), "nada apagado");
    assert!(in_trash(&t.host, Kind::Document, x_host));
    let said = reasons(&t.client);
    assert!(
        said.iter()
            .any(|r| r.contains("voltou para a Lixeira depois")),
        "{said:?}"
    );
}

/// A ordem inversa: a purga de B chega à base antes; a restauração sem rede
/// de A vira cartão e X continua apagado nos dois.
#[test]
fn f6_purge_confirmed_first_beats_offline_restore() {
    let mut w = world();
    let xa = x(&w.a);
    w.a.trash_item(doc(xa)).unwrap();
    w.sa();
    w.sb();
    let xb = x(&w.b);
    w.b.purge_trash_item(doc(xb)).unwrap();
    w.a.restore_item(doc(xa)).unwrap();
    w.sb();
    w.sa();
    w.sb();
    for store in [&w.a, &w.b] {
        let none: i64 = store
            .conn
            .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(none, 0, "a purga vence");
    }
    assert_eq!(cards(&w.a).len(), 1, "A é avisado: {:?}", reasons(&w.a));
    assert!(
        matches!(
            cards(&w.a)[0].mutation,
            IntranetMutation::RestoreItem { .. }
        ),
        "{:?}",
        cards(&w.a)[0].mutation
    );
}

/// Uma purga sem passagem (fila anterior à 0.54) não apaga; uma restauração
/// sem passagem vale só sobre a passagem de legado.
#[test]
fn f6_legacy_purge_without_passage_is_unproven() {
    let (_dir, mut c) = local();
    let id = c
        .import_capture(&crate::model::sample_capture())
        .unwrap()
        .document_id;
    c.trash_item(doc(id)).unwrap();
    let purge = IntranetMutation::PurgeTrash {
        kind: "document".into(),
        id,
        expected_passage: String::new(),
    };
    let error = c
        .execute_mutation("Servidor A", purge)
        .unwrap_err()
        .to_string();
    assert!(error.contains(crate::trash::PURGE_UNPROVEN), "{error}");
    assert!(in_trash(&c, Kind::Document, id), "continua na Lixeira");
    // Restauração sem passagem sobre uma passagem nova (uuid): cartão.
    let restore = IntranetMutation::RestoreItem {
        kind: "document".into(),
        id,
        expected_passage: String::new(),
    };
    let error = c
        .execute_mutation("Servidor A", restore.clone())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(crate::trash::RESTORE_OTHER_PASSAGE),
        "{error}"
    );
    assert!(in_trash(&c, Kind::Document, id));
    // Sobre a passagem de legado: restaura.
    c.conn
        .execute(
            "UPDATE trash SET passage='l-000000000000000000000000000000' WHERE item_id=?1",
            [id],
        )
        .unwrap();
    c.execute_mutation("Servidor A", restore).unwrap();
    assert!(!in_trash(&c, Kind::Document, id));
}

// ------------------------------------------------------- kinds by uid --

/// Um projeto na Lixeira vai no retrato pelo uid (`item_id` 0) e a outra
/// ponta acha a linha dela pelo uid, com a mesma passagem.
#[test]
fn f6_trash_rows_by_uid_round_trip_snapshot() {
    let mut w = world();
    let (uid, pa) = project(&mut w.a, "Projeto da Lixeira");
    w.sa();
    w.sb();
    w.a.trash_item(Target {
        kind: Kind::Project,
        id: pa,
    })
    .unwrap();
    let snapshot = w.a.export_snapshot().unwrap();
    let r = snapshot
        .trash
        .iter()
        .find(|t| t.kind == "project")
        .expect("linha do projeto");
    assert_eq!((r.item_id, r.uid.as_deref()), (0, Some(uid.as_str())));
    let sent = passage(&w.a, Kind::Project, pa).unwrap().0;
    assert_eq!(r.passage, sent);
    w.sa();
    w.sb();
    let pb = row(&w.b, Kind::Project, &uid);
    assert_eq!(passage(&w.b, Kind::Project, pb).unwrap().0, sent);
    // Restaurado do outro lado, volta nos dois.
    w.b.restore_item(Target {
        kind: Kind::Project,
        id: pb,
    })
    .unwrap();
    w.sb();
    w.sa();
    assert!(!in_trash(&w.a, Kind::Project, pa));
    assert!(w.a.list_projects().unwrap().iter().any(|p| p.uid == uid));
}

/// Pela equipe, o projeto vai para a Lixeira por uid.
#[test]
fn f6_team_trash_by_uid() {
    let mut t = crate::f3a2_tests::Team::new();
    let (uid, _) = project(&mut t.host, "Projeto da equipe");
    t.client.sync_from_host(false).unwrap();
    let pc = row(&t.client, Kind::Project, &uid);
    t.client
        .trash_item(Target {
            kind: Kind::Project,
            id: pc,
        })
        .unwrap();
    let ph = row(&t.host, Kind::Project, &uid);
    assert!(in_trash(&t.host, Kind::Project, ph));
    t.client.sync_from_host(false).unwrap();
    let pc = row(&t.client, Kind::Project, &uid);
    assert_eq!(
        passage(&t.client, Kind::Project, pc),
        passage(&t.host, Kind::Project, ph)
    );
}

/// Vínculo não é "ativo" (RF7): com o projeto e a categoria na Lixeira, as
/// tarefas (ativa, na Lixeira e escondida sob documento na Lixeira) e o
/// documento mantêm o uid; as listas de escolha não os mostram. O efeito
/// final limpa o vínculo de todas, grava a versão nova de cada uma e vai no
/// retrato para o outro acervo.
#[test]
fn f6_purge_clears_links_of_trashed_and_hidden_dependents() {
    let mut w = world();
    let xa = x(&w.a);
    let (p, prow) = project(&mut w.a, "Projeto P");
    let (c, crow) = category(&mut w.a, "Categoria C");
    let active = task(&mut w.a, "Ativa", None, &p);
    let trashed = task(&mut w.a, "Na Lixeira", None, &p);
    let hidden = task(&mut w.a, "Escondida", Some(xa), &p);
    for id in [active, trashed, hidden] {
        let mut t = task_payload(&w.a, id);
        t.categories = vec![c.clone()];
        t.id = id;
        w.a.save_task(&t).unwrap();
    }
    w.a.set_document_categories(xa, std::slice::from_ref(&c))
        .unwrap();
    w.a.trash_item(Target {
        kind: Kind::Task,
        id: trashed,
    })
    .unwrap();
    w.a.trash_item(doc(xa)).unwrap();
    w.a.trash_item(Target {
        kind: Kind::Project,
        id: prow,
    })
    .unwrap();
    w.a.trash_item(Target {
        kind: Kind::Category,
        id: crow,
    })
    .unwrap();
    w.sa();
    w.sb();
    // Na Lixeira: o vínculo fica; a escolha não mostra.
    for id in [active, trashed, hidden] {
        let t = task_payload(&w.a, id);
        assert_eq!(t.project_uid, p);
        assert_eq!(t.categories, vec![c.clone()]);
    }
    assert!(!w
        .a
        .list_projects_active()
        .unwrap()
        .iter()
        .any(|x| x.uid == p));
    assert!(w.a.list_projects().unwrap().iter().any(|x| x.uid == p));
    assert!(!w
        .a
        .list_categories_active()
        .unwrap()
        .iter()
        .any(|x| x.uid == c));
    // Salvar um dependente não solta o vínculo.
    let mut t = task_payload(&w.a, active);
    t.id = active;
    t.title = "Ativa, editada".into();
    w.a.save_task(&t).unwrap();
    assert_eq!(task_payload(&w.a, active).project_uid, p);
    let before = w.a.item_version("task", hidden).unwrap().version;
    // O efeito final.
    w.a.purge_trash_item(Target {
        kind: Kind::Project,
        id: prow,
    })
    .unwrap();
    w.a.purge_trash_item(Target {
        kind: Kind::Category,
        id: crow,
    })
    .unwrap();
    for id in [active, trashed, hidden] {
        let t = task_payload(&w.a, id);
        assert!(t.project_uid.is_empty(), "{}", t.title);
        assert!(t.categories.is_empty(), "{}", t.title);
    }
    assert!(w.a.item_version("task", hidden).unwrap().version > before);
    let blob: Vec<u8> =
        w.a.conn
            .query_row(
                "SELECT payload FROM work_context WHERE document_id=?1",
                [xa],
                |r| r.get(0),
            )
            .unwrap();
    let context: crate::work_context::WorkContext =
        serde_json::from_slice(&crate::protection::unseal(&blob).unwrap()).unwrap();
    assert!(context.categories.is_empty(), "documento sem a categoria");
    w.sa();
    w.sb();
    let tasks_b: Vec<Task> = w
        .b
        .conn
        .prepare("SELECT payload FROM tasks")
        .unwrap()
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|b| serde_json::from_slice(&crate::protection::unseal(&b.unwrap()).unwrap()).unwrap())
        .collect();
    assert!(tasks_b.len() >= 3);
    assert!(tasks_b
        .iter()
        .all(|t| t.project_uid.is_empty() && t.categories.is_empty()));
    assert!(crate::trash::row_of_uid(&w.b.conn, Kind::Project, &p)
        .unwrap()
        .is_none());
}

/// O atendimento apagado de vez solta o vínculo de todo uso ligado, com a
/// versão nova do uso; até lá, o vínculo fica.
#[test]
fn f6_attendance_purge_clears_use_links() {
    let (_dir, mut c) = local();
    c.import_capture(&crate::model::sample_capture()).unwrap();
    let attendance = c.list_saiop_attendances().unwrap().remove(0);
    let resource = c
        .save_resource(
            &crate::resources::Resource {
                name: "Projetor".into(),
                kind: "equipamento".into(),
                quantity: 1,
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let mut item = crate::resources::ResourceUse {
        resource_uid: resource,
        who: "Servidor A".into(),
        start: "2099-01-05T09:00".into(),
        end: "2099-01-05T10:00".into(),
        ..Default::default()
    };
    item.saiop_id = Some(attendance.id);
    let uid = c.save_resource_use(&item, None).unwrap();
    let use_of = |c: &Store| {
        c.list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.uid == uid)
            .unwrap()
    };
    let target = Target {
        kind: Kind::Saiop,
        id: attendance.id,
    };
    c.trash_item(target.clone()).unwrap();
    assert_eq!(use_of(&c).saiop_id, Some(attendance.id), "o vínculo fica");
    let before = c
        .item_version("resource_use", crate::work_templates::version_key(&uid))
        .unwrap()
        .version;
    c.purge_trash_item(target).unwrap();
    assert!(!exists(&c, "saiop_attendances", attendance.id));
    let blob: Vec<u8> = c
        .conn
        .query_row(
            "SELECT payload FROM resource_uses WHERE uid=?1",
            [&uid],
            |r| r.get(0),
        )
        .unwrap();
    let raw: serde_json::Value =
        serde_json::from_slice(&crate::protection::unseal(&blob).unwrap()).unwrap();
    assert!(raw.get("saiop_id").is_none_or(|v| v.is_null()), "{raw}");
    assert!(
        c.item_version("resource_use", crate::work_templates::version_key(&uid))
            .unwrap()
            .version
            > before
    );
}

/// A expiração e o "Esvaziar" incluem os tipos novos e gravam a marca com
/// o uid verdadeiro.
#[test]
fn f6_expiry_purges_new_kinds_and_writes_marks() {
    let (_dir, mut c) = local();
    let mut cfg = c.load_intranet_config().unwrap();
    cfg.member_name = "Servidor A".into();
    c.save_intranet_config(&cfg).unwrap();
    let (p, prow) = project(&mut c, "Projeto vencido");
    let (k, krow) = category(&mut c, "Categoria vencida");
    for (kind, id) in [(Kind::Project, prow), (Kind::Category, krow)] {
        c.trash_item(Target { kind, id }).unwrap();
    }
    let old = (chrono::Utc::now() - chrono::Duration::days(40)).to_rfc3339();
    c.conn
        .execute("UPDATE trash SET deleted_at=?1", [old])
        .unwrap();
    assert_eq!(c.purge_expired_trash(30).unwrap(), 2);
    assert!(c.list_projects().unwrap().iter().all(|x| x.uid != p));
    assert!(c.list_categories().unwrap().iter().all(|x| x.uid != k));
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

// ------------------------------------------------------------ revisão --

/// "Por uid" só para os tipos endereçados por uid: uma tarefa (que também
/// tem uid) não vai para a Lixeira por essa via.
#[test]
fn f6_trash_by_uid_takes_only_kinds_by_uid() {
    let (_dir, mut c) = local();
    let id = task(&mut c, "Tarefa", None, "");
    let uid = task_payload(&c, id).uid;
    assert!(!uid.is_empty());
    let by_uid = IntranetMutation::TrashByUid {
        kind: "task".into(),
        uid,
        expected_version: None,
        passage: crate::trash::new_passage(),
    };
    assert!(c.execute_mutation("Servidor A", by_uid).is_err());
    assert!(!in_trash(&c, Kind::Task, id));
}

/// Um atendimento na Lixeira só vai a um principal de nível 3 (um anterior
/// não conhece o tipo); os tipos de antes seguem como sempre.
#[test]
fn f6_attendance_in_the_lixeira_waits_for_a_host_of_level_3() {
    let purge = |kind: &str| IntranetMutation::PurgeTrash {
        kind: kind.into(),
        id: 1,
        expected_passage: String::new(),
    };
    assert!(crate::intranet::needs_host_level_3(&purge("saiop")));
    assert!(!crate::intranet::needs_host_level_3(&purge("task")));
}

/// A marca de "cópia de formato 8" volta ao valor de antes ao sair, mesmo
/// aninhada ou depois de um pânico.
#[test]
fn f6_writing_format_8_restores_the_previous_value() {
    let purge = IntranetMutation::PurgeTrash {
        kind: "task".into(),
        id: 1,
        expected_passage: "abc".into(),
    };
    let shown = || serde_json::to_string(&purge).unwrap().contains("abc");
    crate::intranet::writing_format_8(|| {
        crate::intranet::writing_format_8(|| ());
        assert!(!shown(), "ainda numa cópia de formato 8");
    });
    assert!(shown());
    let _ = std::panic::catch_unwind(|| crate::intranet::writing_format_8(|| panic!("teste")));
    assert!(shown(), "o pânico não deixa a marca ligada");
}

/// Uma tarefa ilegível não segura para sempre a exclusão definitiva de um
/// projeto: ela fica como está, e as outras perdem o vínculo.
#[test]
fn f6_unreadable_task_does_not_block_the_purge_of_a_project() {
    let (_dir, mut c) = local();
    let (uid, prow) = project(&mut c, "Projeto");
    let linked = task(&mut c, "Tarefa ligada", None, &uid);
    let broken = task(&mut c, "Tarefa ilegível", None, "");
    c.conn
        .execute("UPDATE tasks SET payload=X'00' WHERE id=?1", [broken])
        .unwrap();
    let target = Target {
        kind: Kind::Project,
        id: prow,
    };
    c.trash_item(target.clone()).unwrap();
    c.purge_trash_item(target).unwrap();
    assert!(c.list_projects().unwrap().iter().all(|p| p.uid != uid));
    assert!(task_payload(&c, linked).project_uid.is_empty());
    assert!(exists(&c, "tasks", broken), "a ilegível fica");
}

/// B, sem rede, manda T para a Lixeira; A altera T. O "mover" de B vira o
/// cartão de edição; "Usar só a minha versão" leva T para a Lixeira, sem
/// voltar ao mesmo cartão.
#[test]
fn f6_keep_mine_on_a_move_card_moves_the_item() {
    let mut w = world();
    let xa = x(&w.a);
    task(&mut w.a, "Tarefa T", Some(xa), "");
    w.sa();
    w.sb();
    let of = |store: &Store| -> Task {
        store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title.starts_with("Tarefa T"))
            .unwrap()
    };
    let tb = of(&w.b).id;
    w.b.trash_item(Target {
        kind: Kind::Task,
        id: tb,
    })
    .unwrap();
    let mut edited = of(&w.a);
    edited.title = "Tarefa T, alterada".into();
    w.a.save_task(&edited).unwrap();
    w.sa();
    w.sb();
    let card = cards(&w.b)
        .into_iter()
        .find(|c| matches!(c.mutation, IntranetMutation::TrashItem { .. }))
        .expect("o cartão do mover");
    assert!(
        card.reason.contains(crate::intranet::EDIT_CONFLICT),
        "{}",
        card.reason
    );
    w.b.resolve_sync_conflict(card.id, crate::intranet::ConflictResolution::KeepLocal)
        .unwrap();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        let id: i64 = store
            .conn
            .query_row("SELECT max(id) FROM tasks", [], |r| r.get(0))
            .unwrap();
        assert!(in_trash(store, Kind::Task, id), "T na Lixeira");
        assert!(cards(store).is_empty(), "{:?}", reasons(store));
    }
}

/// Equipe: o cliente, sem rede, edita um registro manual, move-o para a
/// Lixeira e o apaga de vez. Na equipe a edição leva a prova do registro
/// (`manual_target`), então o principal a aplica, e não a recusa: o
/// "mover", que viu a versão dessa edição, acha essa versão lá, e a purga
/// também passa. As três alterações chegam ao principal, nessa ordem, e
/// nenhum cartão fica.
#[test]
fn f6_team_move_after_an_own_edit_applies_edit_move_and_purge() {
    let mut t = crate::f3a2_tests::Team::new();
    let fields = |text: &str| crate::manual::ManualFields {
        kind: "ligacao".into(),
        title: "Registro do principal".into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: text.into(),
    };
    let on_host = t
        .host
        .create_manual_document(&fields("Texto do principal"))
        .unwrap()
        .document_id;
    t.client.sync_from_host(false).unwrap();
    let count = |store: &Store| -> i64 {
        store
            .conn
            .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
            .unwrap()
    };
    let before = count(&t.host);
    assert_eq!(count(&t.client), before);
    let id = t
        .client
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.title == "Registro do principal")
        .unwrap()
        .id;
    t.offline();
    t.client
        .update_manual_document(id, &fields("Texto escrito no cliente"))
        .unwrap();
    t.client.trash_item(doc(id)).unwrap();
    t.client.purge_trash_item(doc(id)).unwrap();
    t.online();
    t.client.sync_from_host(false).unwrap();
    assert!(
        !exists(&t.host, "documents", on_host),
        "apagado no principal"
    );
    for store in [&t.host, &t.client] {
        assert_eq!(count(store), before - 1);
    }
    let said = reasons(&t.client);
    assert!(
        said.iter()
            .all(|r| !r.contains(crate::intranet::EDIT_CONFLICT)
                && !r.contains(crate::trash::PURGE_RESTORED)),
        "{said:?}"
    );
    assert!(said.is_empty(), "{said:?}");
    let by_client: Vec<String> = t
        .host
        .list_team_events(50)
        .unwrap()
        .into_iter()
        .rev()
        .filter(|e| e.actor == "SERVIDOR-A")
        .map(|e| e.action)
        .collect();
    assert_eq!(
        by_client,
        ["import_capture", "trash_item", "purge_trash"],
        "a edição foi aplicada no principal, depois o mover e a purga"
    );
}

fn manual_fields(text: &str) -> crate::manual::ManualFields {
    crate::manual::ManualFields {
        kind: "ligacao".into(),
        title: "Registro de A".into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: text.into(),
    }
}

/// O registro manual "Registro de A", feito por A e já nos dois.
fn manual_in_both(w: &mut World) {
    w.a.create_manual_document(&manual_fields("Texto de A"))
        .unwrap();
    w.sa();
    w.sb();
}

fn manual_id(store: &Store) -> Option<i64> {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.title == "Registro de A")
        .map(|d| d.id)
}

fn documents(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
        .unwrap()
}

/// Formato 9: B edita o registro, manda para a Lixeira e apaga de vez antes
/// da troca. Ninguém mais mexeu nele: nada vira conflito de edição nem
/// "restaurado", o registro sai dos dois e, se houver cartão, é só o da
/// edição recusada.
#[test]
fn f6_format_9_move_after_an_own_edit_is_not_a_conflict() {
    let mut w = world();
    manual_in_both(&mut w);
    let before = documents(&w.a);
    let id = manual_id(&w.b).unwrap();
    w.b.update_manual_document(id, &manual_fields("Texto escrito por B"))
        .unwrap();
    w.b.trash_item(doc(id)).unwrap();
    w.b.purge_trash_item(doc(id)).unwrap();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert_eq!(documents(store), before - 1, "{:?}", reasons(store));
        assert!(manual_id(store).is_none());
    }
    for store in [&w.a, &w.b] {
        let all = cards(store);
        assert!(
            all.iter()
                .all(|c| crate::renumber::refused_manual_edit(c).is_some()),
            "{:?}",
            reasons(store)
        );
        assert!(all.len() <= 1, "{:?}", reasons(store));
    }
}

/// O controle do teste acima: enquanto B (sem troca) edita, manda para a
/// Lixeira e apaga de vez, A edita o registro e grava. O "mover" de B
/// continua o cartão de edição e a purga o de restaurado; o registro fica
/// nos dois.
#[test]
fn f6_format_9_move_after_an_own_edit_over_another_edit_is_a_conflict() {
    let mut w = world();
    manual_in_both(&mut w);
    let before = documents(&w.a);
    let ida = manual_id(&w.a).unwrap();
    w.a.update_manual_document(ida, &manual_fields("Texto escrito por A"))
        .unwrap();
    w.sa();
    let id = manual_id(&w.b).unwrap();
    w.b.update_manual_document(id, &manual_fields("Texto escrito por B"))
        .unwrap();
    w.b.trash_item(doc(id)).unwrap();
    w.b.purge_trash_item(doc(id)).unwrap();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert_eq!(documents(store), before, "{:?}", reasons(store));
        let id = manual_id(store).unwrap();
        assert!(!in_trash(store, Kind::Document, id), "segue em uso");
    }
    let said = reasons(&w.b);
    assert!(
        said.iter()
            .any(|r| r.contains(crate::intranet::EDIT_CONFLICT)),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|r| r.contains(crate::trash::PURGE_RESTORED)),
        "{said:?}"
    );
}

/// O mesmo controle com a restauração: A manda X para a Lixeira, restaura e
/// grava enquanto B, sem troca, edita, manda e apaga de vez.
#[test]
fn f6_format_9_move_after_an_own_edit_over_a_restore_is_a_conflict() {
    let mut w = world();
    manual_in_both(&mut w);
    let before = documents(&w.a);
    let ida = manual_id(&w.a).unwrap();
    w.a.trash_item(doc(ida)).unwrap();
    w.a.restore_item(doc(ida)).unwrap();
    w.sa();
    let id = manual_id(&w.b).unwrap();
    w.b.update_manual_document(id, &manual_fields("Texto escrito por B"))
        .unwrap();
    w.b.trash_item(doc(id)).unwrap();
    w.b.purge_trash_item(doc(id)).unwrap();
    w.sb();
    w.sa();
    for store in [&w.a, &w.b] {
        assert_eq!(documents(store), before, "{:?}", reasons(store));
        let id = manual_id(store).unwrap();
        assert!(!in_trash(store, Kind::Document, id), "segue em uso");
    }
    let said = reasons(&w.b);
    assert!(
        said.iter()
            .any(|r| r.contains(crate::intranet::EDIT_CONFLICT)),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|r| r.contains(crate::trash::PURGE_RESTORED)),
        "{said:?}"
    );
}
