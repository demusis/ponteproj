//! P6a (`desenho-fechamento-v4.md` §5): "Alterações recentes", o núcleo e o
//! computador. Uma lista local do que chegou nas últimas sincronizações, feita
//! na transação da adoção: autor de remoção só com prova, e uma falha da
//! lista nunca aborta a adoção.

use crate::f3a2_tests::Team;
use crate::idents::hooks;
use crate::intranet::{CabinetSnapshot, FolderSyncReport, IntranetConfig, IntranetMode};
use crate::manual::ManualFields;
use crate::recent::{Arrival, Event};
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";

fn config(member: &str, file: &Path) -> IntranetConfig {
    IntranetConfig {
        mode: IntranetMode::SharedFolder,
        member_name: member.into(),
        folder_files: vec![file.display().to_string()],
        folder_key: KEY.into(),
        ..IntranetConfig::default()
    }
}

fn sync(store: &mut Store) -> FolderSyncReport {
    let cfg = store.load_intranet_config().unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap()
}

struct World {
    dir: tempfile::TempDir,
    file: PathBuf,
    a: Store,
    b: Store,
}

fn world() -> World {
    hooks::PROMOTION.with(|c| c.set(true));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Drive");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("ponte-sync.ponte");
    let mut a = Store::open(&dir.path().join("a.sqlite3")).unwrap();
    a.save_intranet_config(&config("Servidor A", &file))
        .unwrap();
    a.import_capture(&crate::model::sample_capture()).unwrap();
    sync(&mut a);
    let mut b = join(&dir, &file, "b", "Servidor B");
    sync(&mut a);
    sync(&mut b);
    World { dir, file, a, b }
}

fn join(dir: &tempfile::TempDir, file: &Path, name: &str, member: &str) -> Store {
    let mut store = Store::open(&dir.path().join(format!("{name}.sqlite3"))).unwrap();
    store.save_intranet_config(&config(member, file)).unwrap();
    sync(&mut store);
    store
}

impl World {
    /// B publica o que fez e A o adota.
    fn b_to_a(&mut self) -> FolderSyncReport {
        sync(&mut self.b);
        sync(&mut self.a)
    }
}

fn task(store: &mut Store, title: &str) -> i64 {
    let mut task = Task::standalone();
    task.title = title.into();
    store.save_task(&task).unwrap()
}

fn retitle(store: &mut Store, id: i64, title: &str) {
    let mut task = store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.id == id)
        .unwrap();
    task.title = title.into();
    store.save_task(&task).unwrap();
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

fn list(store: &Store) -> Vec<Arrival> {
    store.recent_arrivals(2000).unwrap()
}

fn events(store: &Store) -> Vec<Event> {
    list(store).iter().map(|a| a.event).collect()
}

fn exported(store: &Store) -> CabinetSnapshot {
    let mut snapshot = store.export_snapshot().unwrap();
    let epoch = crate::idents::origin(&store.conn).unwrap().2.unwrap();
    crate::idents::attach(&store.conn, &mut snapshot, &epoch).unwrap();
    snapshot
}

fn adopt(store: &mut Store, snapshot: &CabinetSnapshot) {
    store
        .apply_snapshot_and(
            snapshot,
            |_, _| unreachable!(),
            |_| unreachable!(),
            |_| Ok(()),
        )
        .unwrap();
}

/// B cria, edita, manda para a Lixeira e apaga de vez; A sincroniza a cada
/// passo. A lista de A tem as quatro linhas, "por Servidor B"; a de B, nenhuma.
#[test]
fn p6_arrivals_from_other_device_only() {
    let mut w = world();
    let id = task(&mut w.b, "Responder ofício");
    let first = w.b_to_a();
    assert_eq!(first.arrivals, 1, "{first:?}");
    assert!(
        first
            .summary()
            .contains("1 alteração chegou de outros aparelhos"),
        "{}",
        first.summary()
    );
    retitle(&mut w.b, id, "Responder ofício 2");
    w.b_to_a();
    let target = Target {
        kind: Kind::Task,
        id,
    };
    w.b.trash_item(target.clone()).unwrap();
    w.b_to_a();
    w.b.purge_trash_item(target).unwrap();
    w.b_to_a();
    let rows = list(&w.a);
    assert_eq!(
        events(&w.a),
        [Event::Purged, Event::Trashed, Event::Changed, Event::New],
        "{rows:?}"
    );
    for row in &rows {
        assert!(row.words().contains("por Servidor B"), "{}", row.words());
    }
    assert!(rows[3].words().contains("Responder ofício"));
    assert!(rows[3].words().contains("novo"));
    assert!(rows[2].words().contains("alterado"));
    assert!(rows[1].words().contains("movido para a Lixeira"));
    assert!(rows[0].words().contains("apagado de vez"));
    // O que B fez e voltou para B com a mesma versão não aparece.
    sync(&mut w.b);
    assert!(list(&w.b).is_empty(), "{:?}", list(&w.b));
}

/// B altera a tarefa, A a apaga por uma exclusão antiga (sem marca) e C só
/// sincroniza depois: sem prova, sem autor. Com a marca, "apagado de vez por A".
#[test]
fn p6_removal_author_only_with_proof() {
    for with_mark in [false, true] {
        let mut w = world();
        let id = task(&mut w.a, "Tarefa do pedido");
        sync(&mut w.a);
        let mut c = join(&w.dir, &w.file, "c", "Servidor C");
        sync(&mut w.b);
        let on_b = id_in(&w.b, "Tarefa do pedido");
        retitle(&mut w.b, on_b, "Tarefa do pedido, revista");
        sync(&mut w.b);
        sync(&mut w.a);
        sync(&mut c);
        // C tem a versão de B; A a apaga.
        let target = Target {
            kind: Kind::Task,
            id,
        };
        w.a.trash_item(target.clone()).unwrap();
        w.a.purge_trash_item(target).unwrap();
        // A copy as an exclusion of before the marks leaves it: the task is
        // gone and nothing says who took it.
        if !with_mark {
            w.a.conn.execute("DELETE FROM purge_marks", []).unwrap();
        }
        let copy = exported(&w.a);
        assert_eq!(copy.purged.len(), usize::from(with_mark));
        adopt(&mut c, &copy);
        let gone: Vec<Arrival> = list(&c)
            .into_iter()
            .filter(|a| matches!(a.event, Event::Gone | Event::Purged))
            .collect();
        assert_eq!(gone.len(), 1, "{:?}", list(&c));
        let words = gone[0].words();
        assert!(words.contains("Tarefa do pedido, revista"), "{words}");
        if with_mark {
            assert!(words.contains("apagado de vez"), "{words}");
            assert!(words.contains("por Servidor A"), "{words}");
        } else {
            assert!(words.contains("não está mais no acervo"), "{words}");
            assert!(!words.contains("por "), "{words}");
            assert!(!words.contains("Servidor B"), "{words}");
        }
    }
}

fn id_in(store: &Store, title: &str) -> i64 {
    store
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|t| t.title == title)
        .unwrap()
        .id
}

/// A troca de época gera uma linha só e a lista recomeça dali.
#[test]
fn p6_epoch_change_one_line() {
    let mut w = world();
    task(&mut w.a, "Antes da troca");
    let mut copy = exported(&w.a);
    adopt(&mut w.b, &copy);
    assert_eq!(events(&w.b), [Event::New]);
    task(&mut w.a, "Depois da troca");
    copy = exported(&w.a);
    copy.ident_epoch = "f".repeat(64);
    adopt(&mut w.b, &copy);
    let rows = list(&w.b);
    assert_eq!(events(&w.b), [Event::Epoch], "{rows:?}");
    assert!(rows[0].words().contains("foi substituído por outro"));
    assert!(rows[0].words().contains("a lista recomeça a partir daqui"));
}

/// O cliente da equipe lista o que o computador principal mudou.
#[test]
fn p6_team_client_lists_host_changes() {
    let mut team = Team::new();
    assert!(list(&team.client).is_empty());
    team.host
        .create_manual_document(&fields("Pedido de material"))
        .unwrap();
    task(&mut team.host, "Responder ofício");
    team.client.sync_from_host(false).unwrap();
    let rows = list(&team.client);
    // O registro manual, a tarefa de triagem que ele cria sozinho (sem autor)
    // e a tarefa do anfitrião.
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|r| r.event == Event::New));
    assert_eq!(
        rows.iter()
            .filter(|r| r.words().contains("por ANFITRIAO"))
            .count(),
        2,
        "{rows:?}"
    );
    assert!(rows
        .iter()
        .any(|r| r.words().contains("Pedido de material")));
    // Nada mudou: a sincronização seguinte não acrescenta nada.
    team.client.sync_from_host(true).unwrap();
    assert_eq!(list(&team.client).len(), 3);
    assert!(list(&team.host).is_empty());
}

/// O mesmo retrato adotado duas vezes não repete linhas.
#[test]
fn p6_same_snapshot_twice_no_duplicates() {
    let mut w = world();
    task(&mut w.a, "Uma só vez");
    let copy = exported(&w.a);
    adopt(&mut w.b, &copy);
    adopt(&mut w.b, &copy);
    assert_eq!(list(&w.b).len(), 1, "{:?}", list(&w.b));
}

/// Dois registros feitos no mesmo número, um em cada aparelho: a linha diz o
/// registro pelo número e pelo título dele, nunca pelo número da linha.
#[test]
fn p6_labels_use_local_numbers_after_crossing() {
    let (_dir, a, b, _held) = crate::f31a2_tests::crossed();
    let rows = list(&a);
    let y = rows
        .iter()
        .find(|r| r.words().contains("SEFAZ-PRO-2026/07002"))
        .unwrap_or_else(|| panic!("{rows:?}"));
    assert_eq!(y.event, Event::New);
    assert!(y.words().contains("Documento SEFAZ-PRO-2026/07002"));
    assert!(y.words().contains("por Trabalho"), "{}", y.words());
    assert!(!rows.iter().any(|r| r.words().contains('#')), "{rows:?}");
    let x = list(&b);
    assert!(
        x.iter()
            .any(|r| r.words().contains("SEFAZ-PRO-2026/07001") && r.words().contains("por Casa")),
        "{x:?}"
    );
}

/// Uma falha na montagem da lista desfaz só a lista: a adoção conclui e o
/// relatório avisa.
#[test]
fn p6_failure_in_list_never_aborts_adoption() {
    let mut w = world();
    task(&mut w.b, "Chega mesmo assim");
    sync(&mut w.b);
    hooks::FAIL_ARRIVALS.with(|c| c.set(true));
    let report = sync(&mut w.a);
    assert!(
        report.notes.iter().any(|n| n == crate::recent::FAILED),
        "{:?}",
        report.notes
    );
    assert!(w
        .a
        .list_tasks()
        .unwrap()
        .iter()
        .any(|t| t.title == "Chega mesmo assim"));
    assert!(list(&w.a).is_empty(), "{:?}", list(&w.a));
    // A falha não é lembrada: a seguinte lista o que vier.
    task(&mut w.b, "Depois da falha");
    sync(&mut w.b);
    let report = sync(&mut w.a);
    assert!(!report.notes.iter().any(|n| n == crate::recent::FAILED));
    assert_eq!(list(&w.a).len(), 1);
}

/// A lista guarda as 1.000 linhas mais novas.
#[test]
fn p6_trimmed_at_1000() {
    let mut w = world();
    task(&mut w.b, "Primeira");
    w.b_to_a();
    assert_eq!(list(&w.a).len(), 1);
    let now = chrono::Utc::now().to_rfc3339();
    let payload = crate::protection::seal(br#"{"label":"x","by":"y","at":""}"#).unwrap();
    for n in 0..1100 {
        w.a.conn
            .execute(
                "INSERT INTO recent_arrivals(arrived_at,revision,kind,key,version,event,payload) VALUES(?1,1,'task',?2,1,'new',?3)",
                rusqlite::params![now, format!("chave-{n}"), payload],
            )
            .unwrap();
    }
    task(&mut w.b, "Última");
    w.b_to_a();
    let rows = list(&w.a);
    assert_eq!(rows.len(), 1000, "{}", rows.len());
    assert!(rows[0].words().contains("Última"), "{}", rows[0].words());
}

/// Revisão 1: no modo conectado, o que o cliente fez e o computador principal
/// devolve junto com o retrato não é chegada; o que o anfitrião fez no mesmo
/// retrato é.
#[test]
fn p6_team_client_own_changes_are_not_arrivals() {
    let mut team = Team::new();
    task(&mut team.host, "Do anfitrião");
    let id = task(&mut team.client, "Do cliente");
    retitle(&mut team.client, id, "Do cliente, revista");
    team.client
        .create_manual_document(&fields("Registro do cliente"))
        .unwrap();
    let rows = list(&team.client);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].words().contains("Do anfitrião"), "{rows:?}");
    assert!(rows[0].words().contains("por ANFITRIAO"));
}

/// Revisão 2: um acervo que já sincronizou mas ainda não tem identidades (o
/// principal acabou de passar a mandá-las) não lista todo o conteúdo como novo.
#[test]
fn p6_library_without_identities_lists_nothing() {
    let mut w = world();
    task(&mut w.a, "Uma tarefa");
    // Um projeto e uma categoria, que não têm identidade em item_ident, não
    // fazem do acervo um acervo com o que comparar.
    w.b.save_project(&crate::projects::Project::new("Obra Y"))
        .unwrap();
    w.b.save_category(&crate::categories::Category::new("Rotina", 2))
        .unwrap();
    w.b.conn.execute_batch("DELETE FROM item_ident").unwrap();
    adopt(&mut w.b, &exported(&w.a));
    assert!(list(&w.b).is_empty(), "{:?}", list(&w.b));
}

/// Revisão 8: projetos e categorias também chegam.
#[test]
fn p6_projects_and_categories_are_listed() {
    let mut w = world();
    w.b.save_project(&crate::projects::Project::new("Obra X"))
        .unwrap();
    w.b.save_category(&crate::categories::Category::new("Urgente", 1))
        .unwrap();
    w.b_to_a();
    let words: Vec<String> = list(&w.a).iter().map(|a| a.words()).collect();
    assert!(
        words.iter().any(|w| w.contains("Projeto “Obra X”")
            && w.contains("novo")
            && w.contains("por Servidor B")),
        "{words:?}"
    );
    assert!(
        words
            .iter()
            .any(|w| w.contains("Categoria “Urgente”") && w.contains("novo")),
        "{words:?}"
    );
}

/// Segunda revisão 2: uma substituição que falha antes de adotar não deixa a
/// marca "é da fila deste computador" para a adoção seguinte, que continua
/// listando o que saiu do acervo.
#[test]
fn p6_failed_replacement_does_not_hide_a_later_removal() {
    let mut w = world();
    let id = task(&mut w.b, "Tarefa de B");
    w.b_to_a();
    sync(&mut w.b);
    w.b.arrivals_own = Some(crate::recent::Own {
        by: "Servidor B".into(),
        since: String::new(),
        queued: true,
    });
    let failed = w.b.apply_snapshot_staged(
        &exported(&w.a),
        |_, _| unreachable!(),
        |_| unreachable!(),
        |_| anyhow::bail!("falha injetada antes de substituir"),
        |_| Ok(()),
    );
    assert!(failed.is_err());
    assert!(w.b.arrivals_own.is_none(), "a marca ficou");
    // A apaga a tarefa de B por uma exclusão sem marca; B adota a cópia.
    let on_a =
        w.a.list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa de B")
            .unwrap()
            .id;
    let _ = id;
    let target = Target {
        kind: Kind::Task,
        id: on_a,
    };
    w.a.trash_item(target.clone()).unwrap();
    w.a.purge_trash_item(target).unwrap();
    w.a.conn.execute("DELETE FROM purge_marks", []).unwrap();
    adopt(&mut w.b, &exported(&w.a));
    assert!(
        list(&w.b)
            .iter()
            .any(|a| a.event == Event::Gone && a.words().contains("Tarefa de B")),
        "{:?}",
        list(&w.b)
    );
}
