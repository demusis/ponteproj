//! E3 of the 0.54: deleting an old library (to the Windows recycle bin, under
//! the lock of E2), the steps of the restore, and the reminder of the portable
//! copy. Tests only. (The pinned copies are tested in `auto_backup`.)
//!
//! Critique finding S7: the lock lasts until the folder is in the recycle bin.
//! No test here sends anything of the person to the real recycle bin: the
//! recycle bin is a folder of the test, except the one test marked `ignore`.

use crate::copy_reminder::{self, State};
use crate::paths;
use crate::recovery::{self, AssemblyStep, Place};
use crate::recycle::{self, RecycleError, Recycler, VolumeFacts};
use crate::storage::Store;
use chrono::{NaiveDate, NaiveDateTime};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn now() -> NaiveDateTime {
    NaiveDateTime::parse_from_str("2026-11-22 10:15:00", "%Y-%m-%d %H:%M:%S").unwrap()
}

fn day(text: &str) -> NaiveDate {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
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

/// A recovery library of the main folder `home`, made at `at`.
fn recovered(home: &Path, db: &Path, local: &Path, at: &str) -> PathBuf {
    let copy = local.join(format!("copia-{}.sqlite3", at.replace([':', ' ', '-'], "")));
    Store::open(db).unwrap().backup(&copy).unwrap();
    let when = NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S").unwrap();
    recovery::restore_local_copy(&copy, &Place::new(Some(home), home), when)
        .unwrap()
        .folder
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

type Hook = Box<dyn FnOnce(&Path)>;

/// A recycle bin that is a folder of the test.
struct FakeBin {
    bin: PathBuf,
    refuse_check: Option<RecycleError>,
    refuse_recycle: Option<RecycleError>,
    calls: Cell<usize>,
    /// Runs inside the move, before the folder leaves its place.
    during: RefCell<Option<Hook>>,
}

impl FakeBin {
    fn new(local: &Path) -> Self {
        let bin = local.join("lixeira-de-teste");
        std::fs::create_dir_all(&bin).unwrap();
        Self {
            bin,
            refuse_check: None,
            refuse_recycle: None,
            calls: Cell::new(0),
            during: RefCell::new(None),
        }
    }

    fn in_bin(&self) -> Vec<String> {
        std::fs::read_dir(&self.bin)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

impl Recycler for FakeBin {
    fn check(&self, _folder: &Path) -> Result<(), RecycleError> {
        self.refuse_check.clone().map_or(Ok(()), Err)
    }

    fn recycle(&self, folder: &Path) -> Result<(), RecycleError> {
        self.calls.set(self.calls.get() + 1);
        if let Some(error) = self.refuse_recycle.clone() {
            return Err(error);
        }
        if let Some(hook) = self.during.borrow_mut().take() {
            hook(folder);
        }
        std::fs::rename(folder, self.bin.join(folder.file_name().unwrap()))
            .map_err(|e| RecycleError::Failed(e.to_string()))
    }
}

// ---------------------------------------------------------------------------
// Deleting an old library
// ---------------------------------------------------------------------------

/// The lock of E2 is held from the last check until the folder is in the
/// recycle bin, and only then let go.
#[cfg(windows)]
#[test]
fn e3_delete_library_holds_guard_until_moved() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let bin = FakeBin::new(local.path());
    let held_during_move = std::rc::Rc::new(Cell::new(false));
    let probe = held_during_move.clone();
    let probe_home = home.clone();
    *bin.during.borrow_mut() = Some(Box::new(move |folder: &Path| {
        // Inside the move: the folder is still there, and a request of the
        // browser cannot take the lock.
        assert!(folder.exists());
        probe.set(
            recovery::hold_browser_request_within(&probe_home, Duration::from_millis(200)).is_err(),
        );
    }));
    let said = recovery::delete_library(&home, &old, None, &bin).unwrap();
    assert_eq!(said, recovery::LIBRARY_RECYCLED);
    assert!(
        held_during_move.get(),
        "a trava de uso estava solta durante o movimento"
    );
    assert!(!old.exists(), "o acervo continua no lugar");
    assert_eq!(bin.in_bin().len(), 1);
    // Done: the lock is free again.
    assert!(recovery::hold_browser_request_within(&home, Duration::from_secs(2)).is_ok());
}

/// S7: a request of the browser that arrives while the folder is being moved
/// waits, and when it runs the folder is already in the recycle bin and the
/// pointer is where it was.
#[cfg(windows)]
#[test]
fn e3_native_request_waits_for_the_move() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let bin = FakeBin::new(local.path());
    let (seen_tx, seen_rx) = std::sync::mpsc::channel::<(bool, PathBuf)>();
    let waited = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waited_in = waited.clone();
    let (thread_home, thread_old) = (home.clone(), old.clone());
    *bin.during.borrow_mut() = Some(Box::new(move |_| {
        let acquired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let acquired_in = acquired.clone();
        std::thread::spawn(move || {
            let guard =
                recovery::hold_browser_request_within(&thread_home, Duration::from_secs(10))
                    .unwrap();
            acquired_in.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = seen_tx.send((
                thread_old.exists(),
                paths::follow_pointer(&thread_home).data_dir,
            ));
            drop(guard);
        });
        std::thread::sleep(Duration::from_millis(500));
        waited_in.store(
            !acquired.load(std::sync::atomic::Ordering::SeqCst),
            std::sync::atomic::Ordering::SeqCst,
        );
    }));
    recovery::delete_library(&home, &old, None, &bin).unwrap();
    assert!(
        waited.load(std::sync::atomic::Ordering::SeqCst),
        "o pedido do navegador pegou a trava no meio do movimento"
    );
    let (still_there, pointer) = seen_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!still_there, "o pedido viu o acervo ainda no lugar");
    assert!(paths::same_folder(&pointer, &home));
}

/// A disk without a recycle bin: refused with the sentence, nothing touched,
/// the lock let go.
#[test]
fn e3_no_recycle_bin_refuses() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let before = std::fs::read(paths::db_path_in(&old)).unwrap();

    // Said before anything starts.
    let mut bin = FakeBin::new(local.path());
    bin.refuse_check = Some(RecycleError::NoBin);
    let error = recovery::delete_library(&home, &old, None, &bin)
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "Este disco não tem Lixeira do Windows; o Ponte não apaga acervos sem poder desfazer."
    );
    assert_eq!(bin.calls.get(), 0);

    // Said by the move itself (the system found no bin after all).
    let mut bin = FakeBin::new(local.path());
    bin.refuse_recycle = Some(RecycleError::NoBin);
    let error = recovery::delete_library(&home, &old, None, &bin)
        .unwrap_err()
        .to_string();
    assert_eq!(error, recovery::NO_RECYCLE_BIN);

    assert!(old.is_dir());
    assert_eq!(std::fs::read(paths::db_path_in(&old)).unwrap(), before);
    assert!(bin.in_bin().is_empty());
    #[cfg(windows)]
    assert!(recovery::hold_browser_request_within(&home, Duration::from_secs(2)).is_ok());
}

/// The system failing for another reason leaves the library where it was, and
/// says so; the lock is let go.
#[test]
fn e3_failed_move_leaves_the_library_and_says_so() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let mut bin = FakeBin::new(local.path());
    bin.refuse_recycle = Some(RecycleError::Failed("acesso negado".into()));
    let error = format!(
        "{:#}",
        recovery::delete_library(&home, &old, None, &bin).unwrap_err()
    );
    assert!(error.contains("acesso negado"), "{error}");
    assert!(error.contains("Nada foi apagado"), "{error}");
    assert!(old.is_dir());
    #[cfg(windows)]
    assert!(recovery::hold_browser_request_within(&home, Duration::from_secs(2)).is_ok());
}

/// Only a recovery library that is not in use, not the window's own and
/// belongs to this computer's main folder can go: never the main library (it
/// holds the pointer and the copies), never the one in use.
#[test]
fn e3_delete_refuses_the_main_the_one_in_use_and_strangers() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let used = recovered(&home, &db, local.path(), "2026-11-21 09:00:00");
    recovery::adopt(&home, &used, None).unwrap();
    let stranger = local.path().join("Documentos");
    std::fs::create_dir_all(&stranger).unwrap();
    std::fs::write(stranger.join("a.txt"), "meu").unwrap();
    let bin = FakeBin::new(local.path());

    for (target, own, words) in [
        (&home, None, "principal"),
        (&used, None, "em uso"),
        (&old, Some(old.as_path()), "esta janela"),
        (&stranger, None, "não é um acervo"),
    ] {
        let error = recovery::delete_library(&home, target, own, &bin)
            .unwrap_err()
            .to_string();
        assert!(error.contains(words), "{words}: {error}");
        assert!(
            recovery::deletable(&home, target, own).is_err(),
            "{words}: a tela ofereceria o botão"
        );
    }
    assert_eq!(bin.calls.get(), 0);
    assert!(home.is_dir() && used.is_dir() && old.is_dir());
    assert_eq!(
        std::fs::read_to_string(stranger.join("a.txt")).unwrap(),
        "meu"
    );
    // The one that is none of these is offered.
    assert!(recovery::deletable(&home, &old, None).is_ok());
}

/// Another window open on the library: refused, and the folder is not touched.
#[cfg(windows)]
#[test]
fn e3_delete_refuses_a_library_another_window_has_open() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let window = hold(&old, "janela.lock");
    let bin = FakeBin::new(local.path());
    let error = recovery::delete_library(&home, &old, None, &bin)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Feche a outra janela do Ponte"), "{error}");
    assert_eq!(bin.calls.get(), 0);
    assert!(old.is_dir());
    drop(window);
    assert!(recovery::hold_browser_request_within(&home, Duration::from_secs(2)).is_ok());
    // Closed: it goes.
    recovery::delete_library(&home, &old, None, &bin).unwrap();
    assert!(!old.exists());
}

/// Deleting one library touches no other folder: the others, the main folder
/// and its copies stay.
#[test]
fn e3_delete_touches_only_that_library() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let other = recovered(&home, &db, local.path(), "2026-11-21 09:00:00");
    let backups = home.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(backups.join("ponte-1.sqlite3"), "cópia").unwrap();
    let bin = FakeBin::new(local.path());
    recovery::delete_library(&home, &old, None, &bin).unwrap();
    assert!(!old.exists());
    assert!(other.is_dir() && db.is_file());
    assert!(backups.join("ponte-1.sqlite3").is_file());
    let listed: Vec<PathBuf> = recovery::libraries(&home)
        .into_iter()
        .map(|l| l.folder)
        .collect();
    assert!(listed.iter().all(|f| !paths::same_folder(f, &old)));
    assert!(listed.iter().any(|f| paths::same_folder(f, &other)));
}

/// The decision about the disk, from what is known of it.
#[test]
fn e3_the_disk_decides_whether_there_is_a_bin() {
    let fixed = VolumeFacts {
        fixed_local: true,
        nuke_on_delete: false,
        capacity: Some(10 * 1024 * 1024 * 1024),
    };
    assert_eq!(recycle::decide(&fixed, 1024), Ok(()));
    assert_eq!(
        recycle::decide(
            &VolumeFacts {
                fixed_local: false,
                ..fixed.clone()
            },
            1024
        ),
        Err(RecycleError::NoBin),
        "unidade removível ou de rede"
    );
    assert_eq!(
        recycle::decide(
            &VolumeFacts {
                nuke_on_delete: true,
                ..fixed.clone()
            },
            1024
        ),
        Err(RecycleError::NoBin),
        "disco configurado para apagar direto"
    );
    assert_eq!(
        recycle::decide(&fixed, 11 * 1024 * 1024 * 1024),
        Err(RecycleError::NoBin),
        "maior do que a Lixeira daquele disco aceita: o Windows apagaria de vez"
    );
    // No known capacity: the size alone does not refuse.
    assert_eq!(
        recycle::decide(
            &VolumeFacts {
                capacity: None,
                ..fixed
            },
            u64::MAX / 2
        ),
        Ok(())
    );
    assert_eq!(
        recycle::drive_root(Path::new(r"C:\Users\x\PonteProj-a")),
        Some(r"C:\".to_owned())
    );
    assert_eq!(
        recycle::drive_root(Path::new(r"d:\dados\acervo")),
        Some(r"D:\".to_owned())
    );
    assert_eq!(
        recycle::drive_root(Path::new(r"\\servidor\pasta\acervo")),
        None
    );
    assert_eq!(recycle::drive_root(Path::new("relativo")), None);
}

/// The real recycle bin takes a temporary folder (run by hand: it leaves one
/// folder in the recycle bin of the person running it).
#[cfg(windows)]
#[test]
#[ignore = "põe uma pasta temporária na Lixeira de verdade"]
fn e3_real_recycle_bin_takes_a_temp_folder() {
    let local = tempfile::tempdir().unwrap();
    let folder = local.path().join("ponte-teste-e3-lixeira");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "teste").unwrap();
    let bin = recycle::SystemRecycler;
    bin.check(&folder).unwrap();
    bin.recycle(&folder).unwrap();
    assert!(!folder.exists());
}

// ---------------------------------------------------------------------------
// The steps of the restore
// ---------------------------------------------------------------------------

#[test]
fn e3_restore_reports_the_assembly_steps_in_order() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let copy = local.path().join("copia.sqlite3");
    Store::open(&db).unwrap().backup(&copy).unwrap();
    let seen = RefCell::new(Vec::new());
    let built =
        recovery::restore_local_copy_with(&copy, &Place::new(Some(&home), &home), now(), &|step| {
            seen.borrow_mut().push(step)
        })
        .unwrap();
    assert_eq!(*seen.borrow(), AssemblyStep::ALL.to_vec());
    assert!(built.folder.is_dir());
    // The last step is the one that gives the folder its name: it is told
    // before the folder is visible.
    assert_eq!(
        AssemblyStep::Copying.text(),
        "Etapa 2 de 6: copiando o acervo para a pasta nova…"
    );
}

/// A copy that fails stops the steps where it failed and leaves no folder.
#[test]
fn e3_restore_that_fails_stops_the_steps_and_leaves_no_folder() {
    let local = tempfile::tempdir().unwrap();
    let (home, _db) = main_library(local.path());
    let bad = local.path().join("estragada.sqlite3");
    std::fs::write(&bad, b"SQLite format 3\0 mas nao e um acervo").unwrap();
    let seen = RefCell::new(Vec::new());
    let result =
        recovery::restore_local_copy_with(&bad, &Place::new(Some(&home), &home), now(), &|step| {
            seen.borrow_mut().push(step)
        });
    assert!(result.is_err());
    assert_eq!(seen.borrow().first(), Some(&AssemblyStep::Reading));
    assert!(!seen.borrow().contains(&AssemblyStep::Publishing));
    assert!(recovery::libraries(&home).iter().all(|l| l.main));
}

// ---------------------------------------------------------------------------
// The reminder of the portable copy
// ---------------------------------------------------------------------------

#[test]
fn e3_reminder_after_30_days() {
    let today = day("2026-12-01");
    // Never made, and the library has something to protect: reminded.
    assert!(copy_reminder::due(&State::default(), today, true));
    // Nothing to protect: not reminded.
    assert!(!copy_reminder::due(&State::default(), today, false));
    let made = |on: &str| State {
        last_copy: Some(day(on)),
        quiet_until: None,
    };
    // Exactly 30 days: not yet. 31: yes.
    assert!(!copy_reminder::due(&made("2026-11-01"), today, true));
    assert!(copy_reminder::due(&made("2026-10-31"), today, true));
    assert!(!copy_reminder::due(&made("2026-11-30"), today, true));
    // A day well in the future is a clock that was corrected, not a reason
    // to stay quiet.
    assert!(copy_reminder::due(&made("2027-03-01"), today, true));
    // "Lembrar depois": quiet for 7 days.
    let later = State {
        last_copy: None,
        quiet_until: Some(day("2026-12-08")),
    };
    assert!(!copy_reminder::due(&later, today, true));
    assert!(!copy_reminder::due(&later, day("2026-12-07"), true));
    assert!(copy_reminder::due(&later, day("2026-12-08"), true));
}

#[test]
fn e3_reminder_is_kept_in_a_local_file() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(copy_reminder::load(dir.path()), State::default());
    copy_reminder::remind_later(dir.path(), day("2026-12-01")).unwrap();
    assert_eq!(
        copy_reminder::load(dir.path()).quiet_until,
        Some(day("2026-12-08"))
    );
    // A portable copy made: the date is kept and the postponement is gone.
    copy_reminder::record_made(dir.path(), day("2026-12-02")).unwrap();
    let state = copy_reminder::load(dir.path());
    assert_eq!(state.last_copy, Some(day("2026-12-02")));
    assert_eq!(state.quiet_until, None);
    // "Lembrar depois" keeps the date of the last copy.
    copy_reminder::remind_later(dir.path(), day("2027-01-20")).unwrap();
    let state = copy_reminder::load(dir.path());
    assert_eq!(state.last_copy, Some(day("2026-12-02")));
    assert_eq!(state.quiet_until, Some(day("2027-01-27")));
    // A file that cannot be read is "never made", not a failure.
    std::fs::write(dir.path().join("copia-portatil.txt"), b"\xff\xfe nao").unwrap();
    assert_eq!(copy_reminder::load(dir.path()), State::default());
}

#[test]
fn e3_reminder_card_says_how_long_in_portuguese() {
    let today = day("2026-12-01");
    let never = copy_reminder::card_text(&State::default(), today);
    assert!(
        never.contains("Você ainda não fez uma cópia portátil"),
        "{never}"
    );
    let old = copy_reminder::card_text(
        &State {
            last_copy: Some(day("2026-10-17")),
            quiet_until: None,
        },
        today,
    );
    assert!(
        old.contains("há 45 dias") && old.contains("17/10/2026"),
        "{old}"
    );
}

#[test]
fn e3_delete_confirmation_names_the_library() {
    let local = tempfile::tempdir().unwrap();
    let (home, db) = main_library(local.path());
    let old = recovered(&home, &db, local.path(), "2026-11-20 09:00:00");
    let library = recovery::libraries(&home)
        .into_iter()
        .find(|l| paths::same_folder(&l.folder, &old))
        .unwrap();
    let text = library.delete_confirmation();
    assert!(text.contains(&library.title()), "{text}");
    assert!(text.contains("20/11/2026"), "{text}");
    assert!(text.contains("para a Lixeira do Windows"), "{text}");
    assert!(text.contains("recuperá-lo"), "{text}");
}
