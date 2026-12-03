//! Review of E3 and of the fixes of E2 (findings E3-1 to E3-8, E2-1 to E2-4,
//! A1, A6, A7). Tests only. Nothing here touches a folder of the person: the
//! recycle bin is a folder of the test, except the tests marked `ignore`, which
//! use the real recycle bin with temporary folders.

use crate::auto_backup::{self, CopyState};
use crate::copy_reminder::{self, State};
use crate::paths;
use crate::recovery::{self, AssemblyStep, Place};
use crate::recycle::{self, RecycleError, Recycler};
use crate::storage::Store;
use crate::trash::{Kind, Target};
use chrono::{NaiveDate, NaiveDateTime};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn day(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
}

fn at(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
}

fn main_library(local: &Path) -> (PathBuf, PathBuf) {
    let home = local.join("PonteProj");
    std::fs::create_dir_all(&home).unwrap();
    let db = paths::db_path_in(&home);
    let mut store = Store::open(&db).unwrap();
    let mut capture = crate::model::sample_capture();
    capture.document_number = "SEFAZ-PRO-2026/00001".into();
    capture.source_url =
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00001"
            .into();
    store.import_capture(&capture).unwrap();
    drop(store);
    (home, db)
}

fn recovered(home: &Path, db: &Path, local: &Path, at_text: &str) -> PathBuf {
    let copy = local.join(format!(
        "copia-{}.sqlite3",
        at_text.replace([':', ' ', '-'], "")
    ));
    Store::open(db).unwrap().backup(&copy).unwrap();
    let when = NaiveDateTime::parse_from_str(at_text, "%Y-%m-%d %H:%M:%S").unwrap();
    recovery::restore_local_copy(&copy, &Place::new(Some(home), home), when)
        .unwrap()
        .folder
}

fn sealed(bytes: &[u8]) -> Vec<u8> {
    crate::protection::seal(bytes).unwrap()
}

fn copy_of(db: &Path, to: &Path) -> PathBuf {
    let copy = to.join("copia.sqlite3");
    Store::open(db).unwrap().backup(&copy).unwrap();
    copy
}

type Hook = Box<dyn FnOnce(&Path)>;

/// A recycle bin that is a folder of the test.
struct FakeBin {
    bin: PathBuf,
    calls: Cell<usize>,
    during: RefCell<Option<Hook>>,
}

impl FakeBin {
    fn new(local: &Path) -> Self {
        let bin = local.join("lixeira-de-teste");
        std::fs::create_dir_all(&bin).unwrap();
        Self {
            bin,
            calls: Cell::new(0),
            during: RefCell::new(None),
        }
    }
}

impl Recycler for FakeBin {
    fn check(&self, _folder: &Path) -> Result<(), RecycleError> {
        Ok(())
    }

    fn recycle(&self, folder: &Path) -> Result<(), RecycleError> {
        self.calls.set(self.calls.get() + 1);
        if let Some(hook) = self.during.borrow_mut().take() {
            hook(folder);
        }
        std::fs::rename(folder, self.bin.join(folder.file_name().unwrap()))
            .map_err(|e| RecycleError::Failed(e.to_string()))
    }
}

#[cfg(windows)]
fn hold(dir: &Path, file: &str) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join(file))
        .unwrap()
}

/// `mklink /J link target`.
#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink falhou");
}

/// Removes a junction without touching what it points to.
#[cfg(windows)]
fn unlink(link: &Path) {
    let _ = std::fs::remove_dir(link);
}

// ---------------------------------------------------------------------------
// E3-1: the recycle bin or nothing
// ---------------------------------------------------------------------------

/// The shell goes on only with an item that goes to the recycle bin, and a
/// deletion counts as done only when the shell made the item there.
#[test]
fn e3r_shell_goes_on_only_with_a_move_to_the_recycle_bin() {
    // Seen with a folder of the local disk (recycled) and of a share (for good).
    assert!(recycle::pre_delete_allowed(0x282));
    assert!(!recycle::pre_delete_allowed(0x202));
    assert!(!recycle::pre_delete_allowed(0x2));
    assert!(recycle::post_delete_recycled(true, true));
    assert!(
        !recycle::post_delete_recycled(true, false),
        "sumiu sem ir à Lixeira"
    );
    assert!(!recycle::post_delete_recycled(false, true));
}

/// The real shell, asked for a folder of a network share (no recycle bin
/// there), refuses and leaves it in place: it never deletes for good.
#[cfg(windows)]
#[test]
#[ignore = "usa o compartilhamento administrativo C$ desta máquina"]
fn e3r_real_shell_refuses_a_folder_it_would_delete_for_good() {
    let local = tempfile::tempdir().unwrap();
    let folder = local.path().join("ponte-teste-e3r-rede");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "teste").unwrap();
    let text = folder.to_string_lossy().into_owned();
    let bytes = text.as_bytes();
    assert!(bytes[1] == b':', "{text}");
    let unc = PathBuf::from(format!(r"\\localhost\{}${}", &text[..1], &text[2..]));
    let result = recycle::SystemRecycler.recycle(&unc);
    assert!(result.is_err(), "o Windows apagou de vez: {result:?}");
    assert!(folder.join("a.txt").is_file(), "a pasta não ficou no lugar");
}

/// The real recycle bin takes a temporary folder of the local disk.
#[cfg(windows)]
#[test]
#[ignore = "põe uma pasta temporária na Lixeira de verdade"]
fn e3r_real_recycle_bin_confirms_the_move() {
    let local = tempfile::tempdir().unwrap();
    let folder = local.path().join("ponte-teste-e3r-lixeira");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "teste").unwrap();
    recycle::SystemRecycler.check(&folder).unwrap();
    recycle::SystemRecycler.recycle(&folder).unwrap();
    assert!(!folder.exists());
}

// ---------------------------------------------------------------------------
// E3-2: the real folder, and the shape of a library of the Ponte
// ---------------------------------------------------------------------------

fn refuses(home: &Path, target: &Path, own: Option<&Path>) -> String {
    let bin = FakeBin::new(home.parent().unwrap());
    let error = match recovery::deletable(home, target, own) {
        Ok(()) => match recovery::delete_library(home, target, own, &bin) {
            Ok(said) => panic!("apagou: {said}"),
            Err(error) => error.to_string(),
        },
        Err(error) => error.to_string(),
    };
    assert_eq!(bin.calls.get(), 0, "chegou a mexer na pasta: {error}");
    error
}

/// A folder named like a library that is a link to another library.
#[cfg(windows)]
#[test]
fn e3r_a_link_is_not_deleted_and_neither_is_what_it_points_to() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let used = recovered(&home, &db, local.path(), "2026-11-21 09:00:00");
    recovery::adopt(&home, &used, None).unwrap();
    let link = local.path().join("PonteProj-recuperacao-20261122-000000");
    junction(&link, &used);
    refuses(&home, &link, None);
    assert!(paths::db_path_in(&used).is_file());
    unlink(&link);
}

/// A library that holds a link to a folder outside: the shell would follow it.
#[cfg(windows)]
#[test]
fn e3r_a_library_with_a_link_inside_is_refused() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let outside = local.path().join("meus-documentos");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.txt"), "meu").unwrap();
    junction(&old.join("atalho"), &outside);
    let error = refuses(&home, &old, None);
    assert!(
        error.contains("atalho") || error.contains("link"),
        "{error}"
    );
    unlink(&old.join("atalho"));
    assert_eq!(
        std::fs::read_to_string(outside.join("a.txt")).unwrap(),
        "meu"
    );
}

/// An old library that holds, inside it, the library in use.
#[test]
fn e3r_a_library_that_holds_the_library_in_use_is_refused() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let inner = recovered(&home, &db, local.path(), "2026-11-21 09:00:00");
    let inside = old.join("dentro");
    std::fs::rename(&inner, &inside).unwrap();
    recovery::adopt(&home, &inside, None).unwrap();
    let error = refuses(&home, &old, None);
    assert!(
        error.contains("em uso") || error.contains("dentro"),
        "{error}"
    );
    assert!(paths::db_path_in(&inside).is_file());
}

/// A folder with the name and the marker of a library that is not one: the
/// database is not a database, and there is a document of the person in it.
#[test]
fn e3r_a_folder_that_is_not_a_library_of_the_ponte_is_refused() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");

    // A good folder is offered.
    assert!(recovery::deletable(&home, &old, None).is_ok());

    // A document of the person in the folder.
    std::fs::write(old.join("tese-do-mestrado.docx"), "meu").unwrap();
    let error = refuses(&home, &old, None);
    assert!(error.contains("tese-do-mestrado.docx"), "{error}");
    std::fs::remove_file(old.join("tese-do-mestrado.docx")).unwrap();

    // A folder of the person in the folder.
    std::fs::create_dir_all(old.join("Fotos")).unwrap();
    let error = refuses(&home, &old, None);
    assert!(error.contains("Fotos"), "{error}");
    std::fs::remove_dir(old.join("Fotos")).unwrap();
    assert!(recovery::deletable(&home, &old, None).is_ok());

    // A "database" that is a text.
    let fake = local.path().join("PonteProj-recuperacao-20260101-000000");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::copy(
        old.join(paths::RECOVERY_MARKER),
        fake.join(paths::RECOVERY_MARKER),
    )
    .unwrap();
    std::fs::write(paths::db_path_in(&fake), "isto não é um acervo").unwrap();
    refuses(&home, &fake, None);
    assert!(paths::db_path_in(&fake).is_file());
}

/// A name that is not the one the Ponte gives its recovery folders.
#[test]
fn e3r_a_folder_with_another_name_is_refused() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let renamed = local.path().join("PonteProj-recuperacao-minha-pasta");
    std::fs::rename(&old, &renamed).unwrap();
    refuses(&home, &renamed, None);
}

// ---------------------------------------------------------------------------
// E3-3: what goes with the folder
// ---------------------------------------------------------------------------

fn pin_a_copy_inside(old: &Path) -> String {
    auto_backup::run(&paths::db_path_in(old), old, at("2026-11-20 10:00")).unwrap();
    let rows = auto_backup::copies(old);
    assert_eq!(rows.len(), 1);
    auto_backup::set_pinned(old, &rows[0].arquivo, true).unwrap();
    rows[0].arquivo.clone()
}

#[test]
fn e3r_a_library_that_holds_a_pinned_copy_is_not_deleted() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let name = pin_a_copy_inside(&old);
    let error = refuses(&home, &old, None);
    assert!(error.contains("fixada"), "{error}");
    assert!(old.join("backups").is_dir());
    // Unpinned, it goes.
    auto_backup::set_pinned(&old, &name, false).unwrap();
    assert!(recovery::deletable(&home, &old, None).is_ok());
}

#[test]
fn e3r_the_confirmation_says_what_goes() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    for n in 0..2 {
        auto_backup::run(
            &paths::db_path_in(&old),
            &old,
            at("2026-11-20 10:00") + chrono::Duration::days(n),
        )
        .unwrap();
    }
    let library = recovery::libraries(&home)
        .into_iter()
        .find(|l| paths::same_folder(&l.folder, &old))
        .unwrap();
    let text = library.delete_confirmation();
    assert!(text.contains("1 documento"), "{text}");
    assert!(text.contains("2 cópias automáticas"), "{text}");
    assert!(text.contains("nenhuma está fixada"), "{text}");
    assert!(
        text.contains("esvaziada"),
        "o espaço só volta quando a Lixeira é esvaziada: {text}"
    );
    // The text no longer says the copies of safety do not change without
    // saying which ones.
    assert!(text.contains("dentro desta pasta"), "{text}");
}

// ---------------------------------------------------------------------------
// E3-4: a copy that fails the strict check
// ---------------------------------------------------------------------------

fn auto_library(local: &Path) -> (PathBuf, PathBuf) {
    let data = local.join("dados");
    std::fs::create_dir_all(&data).unwrap();
    let db = paths::db_path_in(&data);
    let mut store = Store::open(&db).unwrap();
    let mut capture = crate::model::sample_capture();
    capture.document_number = "SEFAZ-PRO-2026/00002".into();
    capture.source_url =
        "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00002"
            .into();
    store.import_capture(&capture).unwrap();
    drop(store);
    (data, db)
}

/// Changes one byte inside a sealed value of the copy and gives the file back
/// its size and its date: what the record can see has not changed.
fn damage_in_place(file: &Path) {
    let before = std::fs::metadata(file).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(file).unwrap();
    let mark = b"PONTE-DPAPI1\0";
    let positions: Vec<usize> = bytes
        .windows(mark.len())
        .enumerate()
        .filter(|(_, w)| *w == mark)
        .map(|(i, _)| i)
        .collect();
    assert!(!positions.is_empty(), "há um valor protegido");
    for position in positions {
        for offset in [10, 40, 70] {
            bytes[position + mark.len() + offset] ^= 0xFF;
        }
    }
    let handle = std::fs::OpenOptions::new().write(true).open(file).unwrap();
    std::io::Write::write_all(&mut &handle, &bytes).unwrap();
    handle.set_modified(before).unwrap();
}

#[test]
fn e3r_pinning_checks_the_content_of_the_copy() {
    let local = tempfile::tempdir().unwrap();
    let (data, db) = auto_library(local.path());
    auto_backup::run(&db, &data, at("2026-10-01 08:00")).unwrap();
    let rows = auto_backup::copies(&data);
    let file = auto_backup::folder(&data).join(&rows[0].arquivo);
    damage_in_place(&file);
    let error = auto_backup::set_pinned(&data, &rows[0].arquivo, true)
        .unwrap_err()
        .to_string();
    assert!(error.contains("não conta como cópia boa"), "{error}");
}

#[test]
fn e3r_a_pinned_copy_that_changed_or_vanished_stays_in_the_list_and_can_be_unpinned() {
    let local = tempfile::tempdir().unwrap();
    let (data, db) = auto_library(local.path());
    for n in 0..2 {
        auto_backup::run(
            &db,
            &data,
            at("2026-10-01 08:00") + chrono::Duration::days(n),
        )
        .unwrap();
    }
    let rows = auto_backup::copies(&data);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        auto_backup::set_pinned(&data, &row.arquivo, true).unwrap();
    }
    let (changed, gone) = (&rows[0].arquivo, &rows[1].arquivo);
    let folder = auto_backup::folder(&data);
    std::fs::write(folder.join(changed), b"outro conteudo").unwrap();
    std::fs::remove_file(folder.join(gone)).unwrap();
    let after = auto_backup::copies(&data);
    let find = |name: &str| after.iter().find(|r| r.arquivo == name);
    let changed_row = find(changed).expect("a fixada alterada sumiu da lista");
    let gone_row = find(gone).expect("a fixada que sumiu não aparece na lista");
    assert!(changed_row.fixada && gone_row.fixada);
    assert_eq!(changed_row.estado, CopyState::Changed);
    assert_eq!(gone_row.estado, CopyState::Missing);
    // The button of the list works on them.
    auto_backup::set_pinned(&data, changed, false).unwrap();
    auto_backup::set_pinned(&data, gone, false).unwrap();
}

// ---------------------------------------------------------------------------
// E3-5: the pinned copies pile up
// ---------------------------------------------------------------------------

#[test]
fn e3r_the_screen_says_pinned_copies_pile_up_and_how_much_they_take() {
    let local = tempfile::tempdir().unwrap();
    let (data, db) = auto_library(local.path());
    auto_backup::run(&db, &data, at("2026-10-01 08:00")).unwrap();
    let rows = auto_backup::copies(&data);
    auto_backup::set_pinned(&data, &rows[0].arquivo, true).unwrap();
    let summary = auto_backup::summary(&data);
    assert_eq!(summary.pinned_count, 1);
    assert_eq!(summary.pinned_bytes, rows[0].bytes);
    let text = auto_backup::pinned_notice(summary.pinned_count, summary.pinned_bytes);
    assert!(text.contains("1 cópia fixada"), "{text}");
    assert!(
        text.contains(&auto_backup::human_size(rows[0].bytes)),
        "{text}"
    );
    assert!(text.contains("nunca são apagadas"), "{text}");
    assert!(
        text.contains("acumulam") || text.contains("somam"),
        "{text}"
    );
    let none = auto_backup::pinned_notice(0, 0);
    assert!(none.contains("nunca são apagadas"), "{none}");
}

// ---------------------------------------------------------------------------
// E3-6: the reminder of the portable copy
// ---------------------------------------------------------------------------

#[test]
fn e3r_the_reminder_counts_everything_a_portable_copy_carries() {
    let local = tempfile::tempdir().unwrap();
    let db = local.path().join("acervo.sqlite3");
    let mut store = Store::open(&db).unwrap();
    assert!(!copy_reminder::has_content(&store), "acervo vazio");
    store
        .save_project(&crate::projects::Project::new("Só um projeto"))
        .unwrap();
    assert!(
        copy_reminder::has_content(&store),
        "um acervo só com projetos entra na cópia portátil"
    );
}

#[test]
fn e3r_a_failed_save_of_the_date_is_told() {
    let local = tempfile::tempdir().unwrap();
    // A "folder" that is a file: the date cannot be written there.
    let not_a_folder = local.path().join("arquivo");
    std::fs::write(&not_a_folder, "x").unwrap();
    let warning = copy_reminder::after_export(&not_a_folder, day("2026-12-01"))
        .expect("a falha ao gravar a data tem de ser dita");
    assert!(warning.contains("lembrete"), "{warning}");
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        copy_reminder::after_export(dir.path(), day("2026-12-01")),
        None
    );
    assert_eq!(
        copy_reminder::load(dir.path()).last_copy,
        Some(day("2026-12-01"))
    );
}

#[test]
fn e3r_the_card_never_shows_a_negative_number_of_days() {
    let today = day("2026-12-01");
    let tomorrow = State {
        last_copy: Some(day("2026-12-02")),
        quiet_until: None,
    };
    let text = copy_reminder::card_text(&tomorrow, today);
    assert!(!text.contains('-') || !text.contains("há -"), "{text}");
    assert!(!text.contains("-1"), "{text}");
    // Still not due: the date is believed.
    assert!(!copy_reminder::due(&tomorrow, today, true));
}

// ---------------------------------------------------------------------------
// E3-7: the steps are told when they happen
// ---------------------------------------------------------------------------

#[test]
fn e3r_detaching_is_not_told_while_the_seals_are_still_being_opened() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = copy_of(&db, local.path());
    // A value that no account opens.
    let mut foreign = b"PONTE-DPAPI1\0".to_vec();
    foreign.extend_from_slice(&[7u8; 40]);
    recovery::open_raw(&copy)
        .unwrap()
        .execute("UPDATE captures SET payload=?1", [foreign])
        .unwrap();
    let seen = RefCell::new(Vec::new());
    let result = recovery::restore_local_copy_with(
        &copy,
        &Place::new(Some(&home), &home),
        at("2026-11-22 10:15"),
        &|step| seen.borrow_mut().push(step),
    );
    assert!(result.is_err());
    assert!(
        !seen.borrow().contains(&AssemblyStep::Detaching),
        "anunciou o desligamento sem ter começado: {:?}",
        seen.borrow()
    );
    // And on a good copy the order is the same as before.
    let seen = RefCell::new(Vec::new());
    let good = local.path().join("copia-boa.sqlite3");
    Store::open(&db).unwrap().backup(&good).unwrap();
    recovery::restore_local_copy_with(
        &good,
        &Place::new(Some(&home), &home),
        at("2026-11-22 10:16"),
        &|step| seen.borrow_mut().push(step),
    )
    .unwrap();
    assert_eq!(*seen.borrow(), AssemblyStep::ALL.to_vec());
}

// ---------------------------------------------------------------------------
// E3-8 and A7: the words of the refusals
// ---------------------------------------------------------------------------

#[cfg(windows)]
#[test]
fn e3r_a_refused_deletion_speaks_of_deleting() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let bin = FakeBin::new(local.path());
    let window = hold(&old, "janela.lock");
    let error = recovery::delete_library(&home, &old, None, &bin)
        .unwrap_err()
        .to_string();
    assert!(error.contains("apagar o acervo"), "{error}");
    assert!(error.contains("Nada foi apagado"), "{error}");
    assert!(!error.contains("trocar"), "{error}");
    drop(window);
    // The browser is writing.
    let request = recovery::hold_browser_request_within(&home, Duration::from_secs(2)).unwrap();
    let error =
        recovery::delete_library_within(&home, &old, None, &bin, Duration::from_millis(200))
            .unwrap_err()
            .to_string();
    assert!(error.contains("Nada foi apagado"), "{error}");
    assert!(!error.contains("Nada foi trocado"), "{error}");
    drop(request);
    assert_eq!(bin.calls.get(), 0);
}

/// What the browser hears while the lock is held is true of a switch and of a
/// deletion.
#[cfg(windows)]
#[test]
fn e3r_the_browser_hears_a_neutral_sentence_while_the_lock_is_held() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let _guard = recovery::ensure_nobody_else_uses_for(
        recovery::LibraryOperation::Delete,
        &home,
        &home,
        None,
        Duration::from_secs(1),
    )
    .unwrap();
    let message =
        recovery::hold_browser_request_within(&home, Duration::from_millis(200)).unwrap_err();
    assert!(message.contains("trocado ou apagado"), "{message}");
    assert!(message.contains("nada foi importado"), "{message}");
}

// ---------------------------------------------------------------------------
// E2-1: the check accepts what the program reads
// ---------------------------------------------------------------------------

fn library_with_a_task(local: &Path) -> (PathBuf, i64, i64) {
    let (_, db) = main_library(local);
    let mut store = Store::open(&db).unwrap();
    let doc: i64 = store
        .conn
        .query_row("SELECT id FROM documents LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let mut task = crate::tasks::Task::new(doc);
    task.title = "Responder".into();
    store.save_task(&task).unwrap();
    let id: i64 = store
        .conn
        .query_row("SELECT id FROM tasks", [], |r| r.get(0))
        .unwrap();
    drop(store);
    (db, doc, id)
}

fn spoil_task(db: &Path, id: i64) {
    recovery::open_raw(db)
        .unwrap()
        .execute(
            "UPDATE tasks SET payload=?1 WHERE id=?2",
            rusqlite::params![sealed(b"[1,2]"), id],
        )
        .unwrap();
}

fn trash_raw(db: &Path, kind: &str, id: i64, document: i64) {
    recovery::open_raw(db)
        .unwrap()
        .execute(
            "INSERT INTO trash(kind,item_id,document_id,deleted_at,passage) VALUES(?1,?2,?3,'2026-11-22T10:00:00Z','l-teste')",
            rusqlite::params![kind, id, document],
        )
        .unwrap();
}

/// A task of the Lixeira that fails to decode, trashed itself: the list of the
/// Lixeira fails on it, so the copy is not a good one.
#[test]
fn e3r_a_task_in_the_trash_that_does_not_decode_is_not_a_good_copy() {
    let local = tempfile::tempdir().unwrap();
    let (db, doc, id) = library_with_a_task(local.path());
    spoil_task(&db, id);
    trash_raw(&db, "task", id, doc);
    let store = Store::open_service(&db).unwrap();
    assert!(
        store.trash_entries().is_err(),
        "a lista da Lixeira falha nessa tarefa"
    );
    let conn = recovery::open_raw(&db).unwrap();
    assert!(
        recovery::verify_sealed_strict(&conn).unwrap().is_err(),
        "a conferência aceitou o que a lista da Lixeira recusa"
    );
}

/// A task that goes with its document into the Lixeira: the list works, the
/// copy is good, and restoring the document says why it cannot instead of
/// leaving an active task that nothing can read.
#[test]
fn e3r_a_task_trashed_with_its_document_is_good_and_its_restore_is_refused_in_words() {
    let local = tempfile::tempdir().unwrap();
    let (db, doc, id) = library_with_a_task(local.path());
    spoil_task(&db, id);
    trash_raw(&db, "document", doc, doc);
    let conn = recovery::open_raw(&db).unwrap();
    assert!(recovery::verify_sealed_strict(&conn).unwrap().is_ok());
    drop(conn);
    let mut store = Store::open_service(&db).unwrap();
    assert!(store.trash_entries().is_ok(), "a Lixeira lista");
    let error = store
        .restore_item(Target {
            kind: Kind::Document,
            id: doc,
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("tarefa"), "{error}");
    assert!(
        store
            .trash_entries()
            .unwrap()
            .iter()
            .any(|e| e.target.id == doc),
        "o documento tem de continuar na Lixeira"
    );
    // The tasks list of the active library still works.
    assert!(store.list_tasks().is_ok());
}

// ---------------------------------------------------------------------------
// E2-2: the lock only for a complete request
// ---------------------------------------------------------------------------

/// A reader that gives an incomplete first frame and records whether the lock
/// was free while it was being waited for.
#[cfg(windows)]
struct Half {
    home: PathBuf,
    free_while_reading: Cell<Option<bool>>,
    sent: Cell<bool>,
}

#[cfg(windows)]
impl std::io::Read for Half {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.free_while_reading.get().is_none() {
            self.free_while_reading.set(Some(
                recovery::ensure_nobody_else_uses_within(
                    &self.home,
                    &self.home,
                    None,
                    Duration::ZERO,
                )
                .is_ok(),
            ));
        }
        if self.sent.replace(true) {
            return Ok(0);
        }
        // A length of 5 and one byte of it.
        let part = [5u8, 0, 0, 0, b'{'];
        let n = part.len().min(buf.len());
        buf[..n].copy_from_slice(&part[..n]);
        Ok(n)
    }
}

#[cfg(windows)]
#[test]
fn e3r_an_incomplete_first_frame_does_not_keep_the_lock() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let mut reader = Half {
        home: home.clone(),
        free_while_reading: Cell::new(None),
        sent: Cell::new(false),
    };
    let result = crate::native::first_request_under_lock(
        &mut reader,
        Some(&home),
        Duration::from_secs(1),
        || (),
    );
    assert!(result.is_err());
    assert_eq!(
        reader.free_while_reading.get(),
        Some(true),
        "a trava ficou presa enquanto o primeiro quadro não chegava inteiro"
    );
    assert!(recovery::ensure_nobody_else_uses_within(&home, &home, None, Duration::ZERO).is_ok());
}

/// A complete first frame: the lock is taken after it, and handed over with
/// what was read under it.
#[cfg(windows)]
#[test]
fn e3r_a_complete_first_frame_comes_with_the_lock_and_what_was_read_under_it() {
    let local = tempfile::tempdir().unwrap();
    let (home, _) = main_library(local.path());
    let body = br#"{"action":"ping"}"#;
    let mut frame = (body.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(body);
    let mut reader = std::io::Cursor::new(frame);
    let (bytes, guard, found) = crate::native::first_request_under_lock(
        &mut reader,
        Some(&home),
        Duration::from_secs(1),
        || 42,
    )
    .unwrap()
    .unwrap();
    assert_eq!(bytes, body);
    assert_eq!(found, 42);
    assert!(guard.is_some());
    assert!(recovery::ensure_nobody_else_uses_within(&home, &home, None, Duration::ZERO).is_err());
    drop(guard);
}

// ---------------------------------------------------------------------------
// E2-3: diagnostics never carry values
// ---------------------------------------------------------------------------

#[test]
fn e3r_the_diagnostic_of_a_wrong_format_names_no_value() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    Store::open(&db)
        .unwrap()
        .save_project(&crate::projects::Project::new("Projeto"))
        .unwrap();
    let copy = copy_of(&db, local.path());
    let conn = recovery::open_raw(&copy).unwrap();
    conn.execute(
        "UPDATE projects SET payload=?1",
        [sealed(br#"{"name":"x","status":"SEGREDO-DA-PESSOA-123"}"#)],
    )
    .unwrap();
    let problem = recovery::verify_sealed_strict(&conn)
        .unwrap()
        .expect_err("a status that does not exist");
    let reason = problem.format.clone().expect("the reason");
    assert!(!reason.contains("SEGREDO-DA-PESSOA-123"), "{reason}");
    let said = recovery::foreign_message(&problem);
    assert!(!said.contains("SEGREDO-DA-PESSOA-123"), "{said}");
    assert!(
        said.contains("projetos") || said.contains("projects"),
        "{said}"
    );
    assert!(said.contains(&format!("nº {}", problem.rowid)), "{said}");
    // The restore says the same.
    let error = recovery::restore_local_copy(
        &copy,
        &Place::new(Some(&home), &home),
        at("2026-11-22 10:15"),
    )
    .unwrap_err();
    assert!(!format!("{error:#}").contains("SEGREDO-DA-PESSOA-123"));
}
