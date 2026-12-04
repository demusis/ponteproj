//! F4c (`desenho-fechamento-v4.md` §3.3, RF4, contrato C5): as marcas de
//! exclusão definitiva. Gravadas na transação da exclusão, levadas no
//! retrato, retiradas quando o item está presente; explicam uma ausência só
//! até a versão apagada, nunca impedem uma criação e nunca provam sozinhas
//! uma perda.

use crate::attachments::Owner;
use crate::coverage::{self, Check, LibraryHolder, Removed, ResultIndex, SnapshotHolder};
use crate::idents::hooks;
use crate::intranet::{CabinetSnapshot, FolderSyncReport, IntranetConfig, IntranetMode, PurgeMark};
use crate::manual::ManualFields;
use crate::storage::Store;
use crate::tasks::Task;
use crate::trash::{Kind, Target};
use std::path::{Path, PathBuf};

const KEY: &str = "senha-de-teste-123";

fn year() -> String {
    chrono::Local::now().format("%Y").to_string()
}

fn manual(sequence: u32) -> String {
    format!("MANUAL-{}/{sequence:04}", year())
}

fn today() -> String {
    chrono::Local::now().format("%d/%m/%Y").to_string()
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

fn fields(title: &str, text: &str) -> ManualFields {
    ManualFields {
        kind: "ligacao".into(),
        title: title.into(),
        origin: "Setor A".into(),
        document_date: String::new(),
        text: text.into(),
    }
}

fn sync(store: &mut Store, file: &Path) -> FolderSyncReport {
    let mut cfg = store.load_intranet_config().unwrap();
    cfg.folder_files = vec![file.display().to_string()];
    store.save_intranet_config(&cfg).unwrap();
    store
        .sync_with_folders(&cfg, KEY, false, &crate::ai::Reporter::silent())
        .unwrap()
}

/// A e B em dia numa pasta, no destino de nível 3.
struct World {
    _dir: tempfile::TempDir,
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
    fn meet(&mut self) {
        sync(&mut self.a, &self.file);
        sync(&mut self.b, &self.file);
    }
}

fn local() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("c.sqlite3")).unwrap();
    (dir, store)
}

fn create(store: &mut Store, title: &str) -> i64 {
    store
        .create_manual_document(&fields(title, &format!("Texto de {title}")))
        .unwrap()
        .document_id
}

fn by_title(store: &Store, title: &str) -> i64 {
    store
        .list_documents("")
        .unwrap()
        .into_iter()
        .find(|d| d.title == title)
        .unwrap_or_else(|| panic!("sem “{title}”"))
        .id
}

fn task(store: &mut Store, title: &str, document: Option<i64>) -> i64 {
    let mut task = Task::standalone();
    task.title = title.into();
    task.document_id = document;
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

fn purge(store: &mut Store, kind: Kind, id: i64) {
    let target = Target { kind, id };
    store.trash_item(target.clone()).unwrap();
    store.purge_trash_item(target).unwrap();
}

fn ident(store: &Store, kind: &str, id: i64) -> String {
    crate::idents::ident_of(&store.conn, kind, id)
        .unwrap()
        .unwrap()
}

fn version(store: &Store, kind: &str, id: i64) -> i64 {
    store.item_version(kind, id).unwrap().version
}

#[derive(Debug)]
struct Row {
    kind: String,
    key: String,
    number: Option<String>,
    version: i64,
    by: String,
}

fn marks(store: &Store) -> Vec<Row> {
    store
        .conn
        .prepare("SELECT kind,key,number,purged_version,coalesce(purged_by,'') FROM purge_marks ORDER BY kind,key")
        .unwrap()
        .query_map([], |r| {
            Ok(Row {
                kind: r.get(0)?,
                key: r.get(1)?,
                number: r.get(2)?,
                version: r.get(3)?,
                by: r.get(4)?,
            })
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn mark_of<'a>(rows: &'a [Row], key: &str) -> &'a Row {
    rows.iter()
        .find(|r| r.key == key)
        .unwrap_or_else(|| panic!("sem a marca de {key}: {rows:?}"))
}

fn gone(store: &Store) -> Vec<String> {
    crate::phoneops::ready(&store.conn).unwrap();
    store
        .conn
        .prepare("SELECT ident FROM gone_documents ORDER BY ident")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// O retrato com as identidades, como o que vai na pasta.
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

fn forged(kind: &str, key: &str, at: chrono::DateTime<chrono::Utc>) -> PurgeMark {
    PurgeMark {
        kind: kind.into(),
        key: key.into(),
        number: None,
        purged_version: 1,
        purged_at: at.to_rfc3339(),
        purged_by: "Servidor A".into(),
        seen: None,
    }
}

fn key(n: usize) -> String {
    format!("{n:032x}")
}

// ---------------------------------------------------------------- writing --

/// A exclusão definitiva grava a marca na mesma transação: o registro, com o
/// número manual e a versão do instante, e as tarefas que foram com ele.
#[test]
fn f4c_purge_writes_marks() {
    let (_dir, mut c) = local();
    let mut cfg = c.load_intranet_config().unwrap();
    cfg.member_name = "Servidor A".into();
    c.save_intranet_config(&cfg).unwrap();
    let doc = create(&mut c, "Registro apagado");
    let inside = task(&mut c, "Tarefa do registro", Some(doc));
    let (doc_key, task_key) = (ident(&c, "document", doc), ident(&c, "task", inside));
    c.trash_item(Target {
        kind: Kind::Document,
        id: doc,
    })
    .unwrap();
    let (doc_version, task_version) = (version(&c, "document", doc), version(&c, "task", inside));
    c.purge_trash_item(Target {
        kind: Kind::Document,
        id: doc,
    })
    .unwrap();
    let rows = marks(&c);
    let of_doc = mark_of(&rows, &doc_key);
    assert_eq!(of_doc.kind, "document");
    assert_eq!(of_doc.number.as_deref(), Some(manual(1).as_str()));
    assert_eq!(of_doc.version, doc_version);
    assert_eq!(of_doc.by, "Servidor A");
    let of_task = mark_of(&rows, &task_key);
    assert_eq!(
        (of_task.kind.as_str(), of_task.version),
        ("task", task_version)
    );
    assert_eq!(of_task.number, None);
    // "Esvaziar" e a exclusão direta também gravam.
    let alone = task(&mut c, "Tarefa avulsa", None);
    let alone_key = ident(&c, "task", alone);
    c.trash_item(Target {
        kind: Kind::Task,
        id: alone,
    })
    .unwrap();
    assert_eq!(c.purge_all_trash().unwrap().0, 1);
    mark_of(&marks(&c), &alone_key);
    let direct = create(&mut c, "Registro excluído direto");
    let direct_key = ident(&c, "document", direct);
    c.delete_document(direct).unwrap();
    assert_eq!(
        mark_of(&marks(&c), &direct_key).number.as_deref(),
        Some(manual(2).as_str())
    );
    // O retrato as leva: os dois registros, com a triagem de cada um, e as
    // duas tarefas.
    assert_eq!(c.export_snapshot().unwrap().purged.len(), 6);
}

/// A marca vai pela pasta, de quem apagou aos outros, também quando quem
/// apagou foi o que entrou depois.
#[test]
fn f4c_marks_travel_through_the_folder() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    w.meet();
    let x_key = ident(&w.a, "document", x);
    let there = by_title(&w.b, "Registro X");
    purge(&mut w.b, Kind::Document, there);
    sync(&mut w.b, &w.file);
    sync(&mut w.a, &w.file);
    for store in [&w.a, &w.b] {
        let rows = marks(store);
        assert_eq!(mark_of(&rows, &x_key).by, "Servidor B");
    }
}

// --------------------------------------------------------------- coverage --

#[test]
fn f4c_guard_not_kept_aside_when_purge_left_the_journal() {
    crate::sharedfolder::set_journal_cap_for_test(3);
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    let inside = task(&mut w.a, "Tarefa de X", Some(x));
    children(&mut w.a, x);
    attach(&mut w.a, Owner::Task(inside), "da-tarefa.txt");
    w.meet();
    purge(&mut w.a, Kind::Document, x);
    for n in 0..6 {
        task(&mut w.a, &format!("Enchimento {n}"), None);
    }
    sync(&mut w.a, &w.file);
    let report = sync(&mut w.b, &w.file);
    assert!(
        !report.notes.iter().any(|n| n.contains("no resultado")),
        "{:?}",
        report.notes
    );
    assert!(w
        .b
        .list_documents("")
        .unwrap()
        .iter()
        .all(|d| d.title != "Registro X"));
}

#[test]
fn f4c_later_version_elsewhere_is_not_explained() {
    let mut w = world();
    let t = task(&mut w.a, "Tarefa T", None);
    w.meet();
    let same = exported(&w.b);
    let there = same
        .tasks
        .iter()
        .find(|t| t.title == "Tarefa T")
        .unwrap()
        .id;
    retitle(&mut w.b, there, "Tarefa T, editada em B");
    retitle(&mut w.b, there, "Tarefa T, editada de novo em B");
    let later = exported(&w.b);
    purge(&mut w.a, Kind::Task, t);
    let result = exported(&w.a);
    let index = ResultIndex::of(&result);
    let mut removed = Removed::default();
    removed.purged(&result.purged);
    let by_uid = removed.by_uid_only();
    let lost = |copy: &CabinetSnapshot, explained: &Removed| {
        coverage::dropped(
            &SnapshotHolder(copy),
            &Check {
                result: &index,
                explained: &[explained],
                same_numbering: false,
                replayed: None,
            },
        )
        .unwrap()
    };
    assert_eq!(lost(&same, &by_uid), Vec::<String>::new());
    assert_eq!(lost(&later, &removed).len(), 1);
}

// --------------------------------------------------------------- adoption --

#[test]
fn f4c_mark_dropped_when_item_present_in_result() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    w.meet();
    let x_key = ident(&w.a, "document", x);
    let mut result = exported(&w.a);
    result.purged = vec![
        forged("document", &x_key, chrono::Utc::now()),
        forged("document", &key(7), chrono::Utc::now()),
    ];
    // Uma marca já guardada aqui para um item que o resultado traz.
    w.b.conn
        .execute(
            "INSERT INTO purge_marks(kind,key,number,purged_version,purged_at,purged_by) VALUES('document',?1,NULL,9,?2,'Servidor B')",
            rusqlite::params![x_key, chrono::Utc::now().to_rfc3339()],
        )
        .unwrap();
    adopt(&mut w.b, &result);
    let rows = marks(&w.b);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].key, key(7));
    assert!(gone(&w.b).is_empty());
    assert_eq!(w.b.export_snapshot().unwrap().purged.len(), 1);
}

#[test]
fn f4c_same_epoch_unites_and_another_epoch_replaces() {
    let mut w = world();
    let mine = forged("task", &key(1), chrono::Utc::now());
    let mut first = exported(&w.a);
    first.purged = vec![mine];
    adopt(&mut w.b, &first);
    let mut second = first.clone();
    second.purged = vec![forged("task", &key(2), chrono::Utc::now())];
    adopt(&mut w.b, &second);
    assert_eq!(marks(&w.b).len(), 2);
    let mut other = second.clone();
    other.ident_epoch = "f".repeat(64);
    other.purged = vec![forged("task", &key(3), chrono::Utc::now())];
    adopt(&mut w.b, &other);
    let rows = marks(&w.b);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].key, key(3));
}

#[test]
fn f4c_marks_trimmed_keep_high() {
    let mut w = world();
    let now = chrono::Utc::now();
    let mut copy = exported(&w.a);
    let mut old = forged("document", &key(0), now - chrono::Duration::days(401));
    old.number = Some(manual(77));
    copy.purged = (1..=10_005)
        .map(|n| forged("task", &key(n), now - chrono::Duration::seconds(n as i64)))
        .collect();
    copy.purged.push(old);
    adopt(&mut w.b, &copy);
    let rows = marks(&w.b);
    assert_eq!(rows.len(), 10_000);
    assert!(rows.iter().all(|r| r.key != key(0) && r.key != key(10_005)));
    assert!(rows.iter().any(|r| r.key == key(1)));
    let high: i64 =
        w.b.conn
            .query_row(
                "SELECT high FROM manual_number_high WHERE series=?1",
                [format!("MANUAL-{}", year())],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(high, 77);
    // Uma marca vencida sai quando outra é gravada, e a marca d'água fica.
    w.b.conn
        .execute(
            "UPDATE purge_marks SET purged_at=?1 WHERE key=?2",
            rusqlite::params![(now - chrono::Duration::days(401)).to_rfc3339(), key(1)],
        )
        .unwrap();
    let t = task(&mut w.b, "Tarefa que sai", None);
    purge(&mut w.b, Kind::Task, t);
    assert!(marks(&w.b).iter().all(|r| r.key != key(1)));
}

/// O que vem de outra cópia é conferido: o que o Ponte não escreve não entra.
#[test]
fn f4c_marks_from_a_copy_are_checked() {
    let mut w = world();
    let now = chrono::Utc::now();
    let mut copy = exported(&w.a);
    let mut negative = forged("task", &key(2), now);
    negative.purged_version = -1;
    let mut undated = forged("task", &key(3), now);
    undated.purged_at = "ontem".into();
    let mut long = forged("task", &key(4), now + chrono::Duration::days(3000));
    long.purged_by = format!("Servidor\n{}", "A".repeat(5000));
    long.number = Some(manual(5));
    let mut odd = forged("document", &key(5), now);
    odd.number = Some("x".repeat(5000));
    copy.purged = vec![
        forged("qualquer", &key(1), now),
        forged("task", "não é identidade", now),
        forged("project", &"u".repeat(5000), now),
        negative,
        undated,
        long,
        odd,
    ];
    adopt(&mut w.b, &copy);
    let rows = marks(&w.b);
    assert_eq!(rows.len(), 2, "{rows:?}");
    let long = mark_of(&rows, &key(4));
    assert_eq!(long.number, None);
    assert!(long.by.chars().count() <= 120 && !long.by.contains('\n'));
    assert_eq!(mark_of(&rows, &key(5)).number, None);
    let at: String =
        w.b.conn
            .query_row(
                "SELECT purged_at FROM purge_marks WHERE key=?1",
                [key(4)],
                |r| r.get(0),
            )
            .unwrap();
    let at = chrono::DateTime::parse_from_rfc3339(&at).unwrap();
    assert!(at <= chrono::Utc::now() + chrono::Duration::days(2));
}

/// Uma marca nunca impede uma criação: o documento apagado e importado de
/// novo volta normalmente.
#[test]
fn f4c_mark_never_blocks_sigadoc_reimport() {
    let mut w = world();
    let sample = crate::model::sample_capture();
    let doc = w.a.list_documents("").unwrap()[0].id;
    purge(&mut w.a, Kind::Document, doc);
    w.meet();
    let mut again = sample.clone();
    again.request_id = uuid::Uuid::new_v4().to_string();
    let back = w.b.import_capture(&again).unwrap().document_id;
    assert_eq!(w.b.load_document(back).unwrap().summary.title, sample.title);
    let report = sync(&mut w.b, &w.file);
    assert_eq!(report.conflicts, 0);
    sync(&mut w.a, &w.file);
    for store in [&w.a, &w.b] {
        assert_eq!(store.list_documents("").unwrap().len(), 1);
    }
}

// ----------------------------------------------------------------- phone --

#[test]
fn f4c_phone_never_gone_from_mark_alone() {
    let mut w = world();
    let mut copy = exported(&w.a);
    copy.purged = vec![forged("document", &key(9), chrono::Utc::now())];
    adopt(&mut w.b, &copy);
    assert_eq!(marks(&w.b).len(), 1);
    assert!(gone(&w.b).is_empty());
    assert_eq!(
        crate::phoneops::immediate_message(&w.b.conn, Some(&key(9))).unwrap(),
        crate::phoneops::NOT_HERE
    );
}

#[test]
fn f4c_live_row_beats_gone_cache() {
    let mut w = world();
    let doc = w.b.list_documents("").unwrap()[0].id;
    let doc_key = ident(&w.b, "document", doc);
    let remember = |store: &Store| {
        crate::phoneops::ready(&store.conn).unwrap();
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO gone_documents(ident,gone_at) VALUES(?1,?2)",
                rusqlite::params![doc_key, chrono::Utc::now().to_rfc3339()],
            )
            .unwrap();
    };
    remember(&w.b);
    let said = |store: &Store| {
        crate::phoneops::refusal_message(&store.conn, Some(&doc_key), None).unwrap()
    };
    assert_eq!(said(&w.b), crate::phoneops::WAS_UNAVAILABLE);
    w.b.trash_item(Target {
        kind: Kind::Document,
        id: doc,
    })
    .unwrap();
    assert_eq!(said(&w.b), crate::phoneops::IN_TRASH);
    // A adoção que traz a identidade de volta apaga a entrada.
    let copy = exported(&w.a);
    remember(&w.a);
    adopt(&mut w.a, &copy);
    assert!(gone(&w.a).is_empty());
}

#[test]
fn f4c_phone_gone_words_completed_by_the_mark() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    w.meet();
    let x_key = ident(&w.a, "document", x);
    purge(&mut w.a, Kind::Document, x);
    w.meet();
    assert_eq!(gone(&w.b), vec![x_key.clone()]);
    assert_eq!(
        crate::phoneops::immediate_message(&w.b.conn, Some(&x_key)).unwrap(),
        format!(
            "O registro foi apagado em outro aparelho (apagado de vez em {} por Servidor A).",
            today()
        )
    );
}

// --------------------------------------------------------- words and search --

#[test]
fn f4c_refused_edit_says_purged() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    w.meet();
    let there = by_title(&w.b, "Registro X");
    w.b.update_manual_document(there, &fields("Registro X", "Texto editado em B"))
        .unwrap();
    purge(&mut w.a, Kind::Document, x);
    sync(&mut w.a, &w.file);
    let report = sync(&mut w.b, &w.file);
    assert_eq!(report.conflicts, 1);
    let cards = w.b.list_sync_conflicts().unwrap();
    assert_eq!(
        cards[0].reason,
        format!(
            "O registro desta edição foi apagado de vez em {} por Servidor A. A edição não foi gravada; o texto está guardado neste aviso.",
            today()
        ),
    );
}

#[test]
fn f4c_search_finds_purged_number() {
    let (_dir, mut c) = local();
    let doc = create(&mut c, "Registro apagado");
    create(&mut c, "Registro vivo");
    assert!(c.purged_numbers("0001").unwrap().is_empty());
    purge(&mut c, Kind::Document, doc);
    let line = format!("{} — apagado de vez em {}", manual(1), today());
    assert_eq!(c.purged_numbers("0001").unwrap(), vec![line.clone()]);
    assert_eq!(
        c.purged_numbers(&manual(1).to_lowercase()).unwrap(),
        vec![line]
    );
    assert!(c.purged_numbers("0002").unwrap().is_empty());
    assert!(c.purged_numbers("manual").unwrap().is_empty());
}

// ------------------------------------------------- what the mark had seen --

fn attach(store: &mut Store, owner: Owner, name: &str) {
    store
        .add_attachment(owner, name, "Anexo de teste", name.as_bytes())
        .unwrap();
}

fn context(store: &mut Store, document: i64, notes: &str) {
    let value = crate::work_context::WorkContext {
        notes: notes.into(),
        ..Default::default()
    };
    store.save_work_context(document, &value).unwrap();
}

/// Uma nota, um anexo e um contexto no registro.
fn children(store: &mut Store, document: i64) {
    store.save_note(document, "Nota do registro").unwrap();
    attach(store, Owner::Document(document), "do-registro.txt");
    context(store, document, "Contexto do registro");
}

/// O que, de `holder`, o resultado não tem nem as marcas dele explicam.
fn unexplained(holder: &dyn coverage::Holder, result: &CabinetSnapshot) -> Vec<String> {
    let index = ResultIndex::of(result);
    let mut removed = Removed::default();
    removed.purged(&result.purged);
    coverage::dropped(
        holder,
        &Check {
            result: &index,
            explained: &[&removed],
            same_numbering: false,
            replayed: None,
        },
    )
    .unwrap()
}

fn published(file: &Path) -> CabinetSnapshot {
    let g3 = file.with_file_name("ponte-sync-g3.ponte");
    match crate::sharedfolder::read_any(&g3, KEY).unwrap() {
        Some(crate::sharedfolder::Found::Copy(copy)) => copy.payload.snapshot,
        _ => panic!("sem a cópia da pasta"),
    }
}

/// Como a marca que vai no arquivo, alterada.
fn altered(mark: &PurgeMark, change: impl FnOnce(&mut serde_json::Value)) -> PurgeMark {
    let mut value = serde_json::to_value(mark).unwrap();
    change(&mut value);
    serde_json::from_value(value).unwrap()
}

/// O que mudou dentro do registro noutro lugar (nota, anexo, versão nova,
/// contexto, anexo de uma tarefa) não é explicado, mesmo com a versão do item
/// igual ou menor.
#[test]
fn f4c_child_edit_elsewhere_is_not_explained() {
    let mut w = world();
    let titles = ["Com nota", "Com anexo", "Com versão", "Com contexto"];
    let records: Vec<i64> = titles.iter().map(|t| create(&mut w.a, t)).collect();
    for record in &records {
        children(&mut w.a, *record);
    }
    let alone = task(&mut w.a, "Tarefa com anexo", None);
    w.meet();
    let same = exported(&w.b);
    let ids: Vec<i64> = titles.iter().map(|t| by_title(&w.b, t)).collect();
    let there =
        w.b.list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.title == "Tarefa com anexo")
            .unwrap()
            .id;
    for record in &records {
        purge(&mut w.a, Kind::Document, *record);
    }
    purge(&mut w.a, Kind::Task, alone);
    let result = exported(&w.a);
    assert_eq!(
        unexplained(&SnapshotHolder(&same), &result),
        Vec::<String>::new()
    );
    assert_eq!(
        unexplained(&LibraryHolder::new(&w.b.conn).unwrap(), &result),
        Vec::<String>::new()
    );
    w.b.save_note(ids[0], "Nota nova em B").unwrap();
    attach(&mut w.b, Owner::Document(ids[1]), "novo-em-b.txt");
    w.b.update_manual_document(ids[2], &fields("Com versão", "Texto novo em B"))
        .unwrap();
    context(&mut w.b, ids[3], "Contexto novo em B");
    attach(&mut w.b, Owner::Task(there), "na-tarefa.txt");
    let changed = exported(&w.b);
    for lost in [
        unexplained(&SnapshotHolder(&changed), &result),
        unexplained(&LibraryHolder::new(&w.b.conn).unwrap(), &result),
    ] {
        for title in titles.iter().chain(&["Tarefa com anexo"]) {
            assert!(lost.iter().any(|l| l.contains(title)), "{title}: {lost:?}");
        }
        assert_eq!(lost.len(), 5, "{lost:?}");
    }
}

/// Cada cópia conta as suas versões: a edição feita aqui empata com a ida
/// para a Lixeira lá, e o empate não explica.
#[test]
fn f4c_tie_is_not_explained() {
    let mut w = world();
    let t = task(&mut w.a, "Tarefa T", None);
    w.meet();
    let there = exported(&w.b)
        .tasks
        .iter()
        .find(|t| t.title == "Tarefa T")
        .unwrap()
        .id;
    retitle(&mut w.b, there, "Tarefa T, editada em B");
    purge(&mut w.a, Kind::Task, t);
    let result = exported(&w.a);
    assert_eq!(
        version(&w.b, "task", there),
        result.purged[0].purged_version,
        "o empate do cenário"
    );
    assert_eq!(
        unexplained(&SnapshotHolder(&exported(&w.b)), &result).len(),
        1
    );
}

/// A exclusão reaplicada na pasta, sobre o que quem apagou nunca viu, não o
/// cobre.
#[test]
fn f4c_replayed_purge_covers_only_what_was_seen() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    w.meet();
    let there = by_title(&w.b, "Registro X");
    w.b.save_note(there, "Nota que A nunca viu").unwrap();
    sync(&mut w.b, &w.file);
    purge(&mut w.a, Kind::Document, x);
    sync(&mut w.a, &w.file);
    let result = published(&w.file);
    assert!(!result.purged.is_empty());
    let lost = unexplained(&SnapshotHolder(&exported(&w.b)), &result);
    assert!(lost.iter().any(|l| l.contains("Registro X")), "{lost:?}");
}

/// Sem o que viu, a marca só explica uma versão anterior.
#[test]
fn f4c_mark_without_what_it_saw_explains_only_older_versions() {
    let mut w = world();
    let t = task(&mut w.a, "Tarefa T", None);
    w.meet();
    let older = exported(&w.b);
    let there = older
        .tasks
        .iter()
        .find(|t| t.title == "Tarefa T")
        .unwrap()
        .id;
    purge(&mut w.a, Kind::Task, t);
    let mut result = exported(&w.a);
    result.purged[0] = altered(&result.purged[0], |m| {
        m.as_object_mut().unwrap().remove("seen");
    });
    assert!(unexplained(&SnapshotHolder(&older), &result).is_empty());
    retitle(&mut w.b, there, "Tarefa T, editada em B");
    assert_eq!(
        unexplained(&SnapshotHolder(&exported(&w.b)), &result).len(),
        1
    );
}

#[test]
fn f4c_mark_carries_what_it_saw_and_it_is_checked() {
    let mut w = world();
    let x = create(&mut w.a, "Registro X");
    children(&mut w.a, x);
    let x_key = ident(&w.a, "document", x);
    w.meet();
    purge(&mut w.a, Kind::Document, x);
    let result = exported(&w.a);
    let mark = result.purged.iter().find(|m| m.key == x_key).unwrap();
    let seen = serde_json::to_value(mark).unwrap()["seen"].clone();
    assert!(!seen["children"].as_array().unwrap().is_empty(), "{seen}");
    let carried = |store: &Store, key: &str| {
        let mark = store.export_snapshot().unwrap().purged;
        let mark = mark.into_iter().find(|m| m.key == key).unwrap();
        serde_json::to_value(mark).unwrap()["seen"].clone()
    };
    adopt(&mut w.b, &result);
    assert_eq!(carried(&w.b, &x_key), seen);
    // O que o Ponte não escreve não entra: a marca fica sem o que viu.
    for (n, bad) in [
        serde_json::json!(["não é um resumo"]),
        serde_json::json!(vec!["0123456789abcdef"; 100_000]
            .iter()
            .enumerate()
            .map(|(i, _)| format!("{i:016x}"))
            .collect::<Vec<_>>()),
    ]
    .into_iter()
    .enumerate()
    {
        let mut forged_result = result.clone();
        let wrong = altered(mark, |m| {
            m["key"] = key(n + 1).into();
            m["seen"]["children"] = bad;
        });
        forged_result.purged = vec![wrong];
        adopt(&mut w.b, &forged_result);
        assert!(carried(&w.b, &key(n + 1)).is_null());
    }
}

#[test]
fn f4c_absurd_version_is_refused() {
    let mut w = world();
    let mut copy = exported(&w.a);
    let mut huge = forged("task", &key(1), chrono::Utc::now());
    huge.purged_version = i64::MAX;
    copy.purged = vec![huge];
    adopt(&mut w.b, &copy);
    assert!(marks(&w.b).is_empty(), "{:?}", marks(&w.b));
}

/// A busca olha poucas marcas por tecla.
#[test]
fn f4c_search_reads_a_bounded_number_of_marks() {
    let (_dir, c) = local();
    for n in 1..=300 {
        c.conn
            .execute(
                "INSERT INTO purge_marks(kind,key,number,purged_version,purged_at,purged_by) VALUES('document',?1,?2,1,?3,'Servidor A')",
                rusqlite::params![key(n), manual(n as u32), chrono::Utc::now().to_rfc3339()],
            )
            .unwrap();
    }
    assert_eq!(c.purged_numbers(&year()).unwrap().len(), 50);
}
