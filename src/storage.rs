//! The library: SQLite schema, migrations, write guards and the document
//! API. `Store` is the only way in; every stored payload is sealed with DPAPI
//! (`protection::seal`) and every change goes through
//! `intranet::record_mutation`. Expensive reads are memoized until the
//! library changes (`Store::cached`).
use crate::model::*;
use crate::protection::{seal, unseal};
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The library schema this build writes. 15 added the recursos; 16 adds the
/// facts, proposals and run of an analysis and the proposal ids of the tasks,
/// uses and atendimentos made from them (all inside sealed payloads, so no
/// table changes): the number is raised so that an older Ponte refuses to
/// open the library instead of saving over fields it does not know. 17 adds
/// the categories (a table, and the uids kept in the payloads of tasks and
/// of the document context), a new synced entity. 20 adds the library
/// settings (a table and a synced entity again: the holidays shared by every
/// computer and phone of the library). 21 adds the projects (a table, a
/// synced entity, and the project uid kept in the payload of the tasks): the
/// number is stamped only once the table and the write guards exist.
///
/// Since schema 22 this is the schema of the CONTENT (what a snapshot, the
/// header of a shared file, a portable copy and the team protocol carry)
/// and the library file has its own number, [`LIBRARY_SCHEMA`]. Since 23
/// (N3a) it is the schema of the library and of the portable copy ALONE:
/// the folder and the team keep [`FOLDER_CONTENT_SCHEMA`] until N3b2.
pub(crate) const SCHEMA_VERSION: i64 = 23;
/// The schema of the library file (`user_version`, the guards and
/// `ponte_client_schema`). 22 adds the identities of the items
/// (`item_ident`), the current note and analysis of each document
/// (`current_pointer`), the origin of the identities (`ident_state`) and the
/// guards over every table; the content is unchanged (schema 21), so the
/// shared file stays at format 8 and the team protocol as it was. 23 (N3a)
/// rebuilds the Lixeira (more kinds, a uid, the passage of each stay and its
/// aliases) and adds the high-water mark of the manual numbers and the marks
/// of the permanent deletions; the folder and the team do not change.
pub(crate) const LIBRARY_SCHEMA: i64 = 23;
/// The step that gave the library its identities.
pub(crate) const IDENTITIES_SCHEMA: i64 = 22;
/// What the `ensure_*` steps of the opening produce: the library as the
/// Ponte before the identities (0.51) leaves it. The steps of
/// `migrate_to_library_schema` go from here to [`LIBRARY_SCHEMA`].
pub(crate) const PRE_LIBRARY_SCHEMA: i64 = 21;
/// The schema a shared file of format 9 and a team request carry in this
/// build: the header of the file (`Header.schema_version`). Separate from
/// [`LIBRARY_SCHEMA`] since N3a: the folder and the team keep saying what
/// the 0.53 says until the step that writes level 3 (N3b2).
pub(crate) const FOLDER_HEADER_SCHEMA: i64 = 22;
/// The schema of the CONTENT the folder and the team carry (the snapshot,
/// the `client_schema` of a request, `keep_unseen_fields`), separate from
/// [`SCHEMA_VERSION`] for the same reason.
pub(crate) const FOLDER_CONTENT_SCHEMA: i64 = 21;
const MAX_HUMAN_BYTES: usize = 500 * 1024;

/// The passage of an item that went to the Lixeira before the passages
/// existed, the same on every device that holds the same row: `l-` and 30
/// hex digits of the digest of the kind, the key (the identity of the item,
/// or its uid) and the moment it was moved.
pub(crate) fn legacy_passage(kind: &str, key: &str, deleted_at: &str) -> String {
    let digest = Sha256::digest(format!("ponte-passagem-v1\n{kind}\n{key}\n{deleted_at}"));
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("l-{}", &hex[..30])
}

/// What every refusal of a write says while the library is open only to be
/// looked at: the sentence of the notice.
pub const CONSULT_PHRASE: &str = "O acervo está aberto só para consulta: nada pode ser gravado nem sincronizado até a atualização terminar, e nada foi perdido.";

/// The reason of a library opened for consulting because another opening
/// holds the lock (and is updating it).
const LOCK_REASON: &str =
    "Outra janela do Ponte está atualizando o acervo; tente de novo em instantes.";

/// How long a try of the update that failed for a cause other than the lock
/// keeps this process from trying again on its own: the proof that lets the
/// verified copy be used again reads the whole library.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// The last try, by library file, that left it only for consulting for a
/// cause other than the lock: when it was and what it found. One per process.
static FAILED_TRIES: std::sync::Mutex<std::collections::BTreeMap<String, (Instant, Consulta)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn clock() -> Instant {
    #[cfg(any(test, feature = "test-support"))]
    let now = Instant::now() + crate::idents::hooks::RETRY_CLOCK_AHEAD.with(|h| h.get());
    #[cfg(not(any(test, feature = "test-support")))]
    let now = Instant::now();
    now
}

/// What the try of the library `file` found, when it failed (not for the
/// lock) less than [`RETRY_INTERVAL`] ago.
fn tried_recently(file: &str) -> Option<Consulta> {
    let tries = FAILED_TRIES.lock().unwrap_or_else(|e| e.into_inner());
    tries
        .get(file)
        .filter(|(at, _)| clock().saturating_duration_since(*at) < RETRY_INTERVAL)
        .map(|(_, consult)| consult.clone())
}

/// Notes how a try of the library `file` ended (`None`: it opened normally).
/// The lock is never noted: the next try is not delayed for it. A library in
/// memory (no file) is never noted.
fn note_try(file: &str, ended: Option<&Consulta>) {
    if file.is_empty() {
        return;
    }
    let mut tries = FAILED_TRIES.lock().unwrap_or_else(|e| e.into_inner());
    match ended {
        None => {
            tries.remove(file);
        }
        Some(consult) if !consult.lock => {
            tries.insert(file.to_owned(), (clock(), consult.clone()));
        }
        Some(_) => {}
    }
}

/// A small file beside the library that counts the failures of the update
/// (outside SQLite, which is only readable then).
const FAILURES_FILE: &str = "falhas-da-atualizacao.json";

/// Why the library is open only to be looked at (`Store::consulta`).
#[derive(Clone, Debug)]
pub struct Consulta {
    /// What stopped the update, in words.
    pub reason: String,
    /// When the library was opened this way (RFC 3339).
    pub since: String,
    /// The update waits for another opening to finish (the lock): the next
    /// try is not delayed.
    pub lock: bool,
    /// How many updates in a row failed for this reason (1 for the first;
    /// 0 when the update was not even tried).
    pub failures: u32,
}

#[derive(Serialize, Deserialize, Default)]
struct UpdateFailure {
    reason: String,
    at: String,
    count: u32,
}

impl Consulta {
    fn now() -> String {
        Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
    }

    /// The opening transaction (or a step of the opening) met `error`.
    fn of_opening(error: &anyhow::Error) -> Self {
        let lock = consult_cause(error) == Some(true);
        Self {
            reason: if lock {
                LOCK_REASON.to_owned()
            } else {
                format!("{error:#}")
            },
            since: Self::now(),
            lock,
            failures: 0,
        }
    }

    /// The update of the library at `db` failed with `error`.
    fn of_update(db: &Path, error: &anyhow::Error) -> Self {
        let lock = consult_cause(error) == Some(true);
        let reason = if lock {
            LOCK_REASON.to_owned()
        } else {
            format!("{error:#}")
        };
        let failures = if lock { 0 } else { note_failure(db, &reason) };
        Self {
            reason,
            since: Self::now(),
            lock,
            failures,
        }
    }

    /// The same for the phone, which has no exports, no folder of copies
    /// the person can open and no other window: only its button.
    fn phone_notice(&self) -> String {
        if self.failures >= 2 && !self.reason.contains("falta espaço") {
            format!(
                "A atualização do acervo falhou de novo pelo mesmo motivo ({}). O acervo continua só para consulta e nada foi perdido, inclusive as alterações que ainda não foram sincronizadas. Toque em “Tentar de novo” mais tarde; se continuar, procure o suporte com este aviso.",
                self.reason
            )
        } else {
            format!(
                "Não foi possível atualizar o acervo agora ({}). Ele foi aberto só para consulta: nada pode ser gravado nem sincronizado até a atualização terminar, e nada foi perdido. Libere espaço, se for o caso, e toque em “Tentar de novo”.",
                self.reason
            )
        }
    }

    /// What the person is told, once.
    fn notice(&self, db: &Path) -> String {
        if self.failures >= 2 && !self.reason.contains("falta espaço") {
            let copy = latest_migration_copy(db)
                .map(|path| {
                    format!(
                        " A cópia conferida de antes da atualização está em {}.",
                        path.display()
                    )
                })
                .unwrap_or_default();
            format!(
                "A atualização do acervo falhou de novo pelo mesmo motivo ({}). O acervo continua só para consulta e nada foi perdido, inclusive as alterações que ainda não foram sincronizadas.{copy} Para levar os dados agora: Ajustes ▸ Exportar (exportação aberta) ou `--export-state`. Procure o suporte com este aviso.",
                self.reason
            )
        } else {
            format!(
                "Não foi possível atualizar o acervo agora ({}). Ele foi aberto só para consulta: nada pode ser gravado nem sincronizado até a atualização terminar, e nada foi perdido. Libere espaço, se for o caso, e use “Tentar de novo” ou abra o Ponte outra vez.",
                self.reason
            )
        }
    }
}

/// Whether `error` is something a library already at 21 or more is opened
/// for consulting over: the lock (`Some(true)`), no room or a failing disk
/// (`Some(false)`). Any other error is a refusal as it always was.
fn consult_cause(error: &anyhow::Error) -> Option<bool> {
    use rusqlite::ErrorCode;
    for cause in error.chain() {
        if let Some(rusqlite::Error::SqliteFailure(failure, _)) =
            cause.downcast_ref::<rusqlite::Error>()
        {
            match failure.code {
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => return Some(true),
                ErrorCode::DiskFull | ErrorCode::SystemIoFailure | ErrorCode::CannotOpen => {
                    return Some(false)
                }
                _ => {}
            }
        }
        if cause.downcast_ref::<std::io::Error>().is_some() {
            return Some(false);
        }
    }
    None
}

/// A library in memory has no file: nothing is written beside it (the names
/// would be looked for in the working folder).
fn in_memory(db: &Path) -> bool {
    db == Path::new(":memory:")
}

fn failures_path(db: &Path) -> PathBuf {
    db.with_file_name(FAILURES_FILE)
}

/// Writes down a failure of the update and says how many in a row had this
/// reason. A failure to write the note counts as a first failure.
fn note_failure(db: &Path, reason: &str) -> u32 {
    if in_memory(db) {
        return 0;
    }
    let path = failures_path(db);
    let before: UpdateFailure = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let count = if before.reason == reason {
        before.count.saturating_add(1)
    } else {
        1
    };
    let now = UpdateFailure {
        reason: reason.to_owned(),
        at: Consulta::now(),
        count,
    };
    if let Ok(bytes) = serde_json::to_vec(&now) {
        let _ = std::fs::write(&path, bytes);
    }
    count
}

/// The update worked: the count of failures goes away.
fn forget_failures(db: &Path) {
    if in_memory(db) {
        return;
    }
    let _ = std::fs::remove_file(failures_path(db));
}

/// The newest copy the update made beside the library at `db`.
fn latest_migration_copy(db: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(copies_folder(db))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .is_some_and(|n| n.starts_with(MIGRATION_COPY_FAMILY) && n.ends_with(".sqlite3"))
        })
        .collect();
    found.sort();
    found.pop()
}

/// The SQL function `legacy_passage(kind, key, deleted_at)` (see
/// [`legacy_passage`]); registered on the connection of every opening.
fn register_passage_function(conn: &Connection) -> Result<()> {
    conn.create_scalar_function(
        "legacy_passage",
        3,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        |ctx| {
            let text = |at: usize| -> String {
                match ctx.get_raw(at) {
                    rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                    rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                    _ => String::new(),
                }
            };
            Ok(legacy_passage(&text(0), &text(1), &text(2)))
        },
    )?;
    Ok(())
}

pub struct Store {
    pub(crate) conn: Connection,
    pub(crate) suppress_remote: bool,
    /// On a computer connected to a main one, a change made now must reach
    /// the main computer or not be made at all: one that would be applied
    /// here and queued without the main computer receiving it now is
    /// refused with [`crate::intranet::WouldQueue`], with nothing written.
    /// Off for every screen; `--revise-plan` sets it around the writes the
    /// main computer does not check again (the record, the Lixeira, the
    /// files), and `--import-plan` around the files of a resume (see
    /// [`SendOnly`], which puts it back however the write ends).
    pub(crate) send_only: bool,
    /// The last change sent to the main computer may be stored there even
    /// though this call failed: the request reached it and no refusal came
    /// back (the answer was lost, or could not be applied here). Reset at
    /// the start of every send; never kept in the library. Read by the
    /// command line of the desktop build.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) may_be_stored_there: bool,
    pub(crate) actor_override: String,
    /// On the main computer, while it applies an edit without proofs: the
    /// frame its sender matched, checked inside that change's transaction
    /// (RF21).
    pub(crate) expected_frame: Option<crate::intranet::MatchedFrame>,
    /// No acervo temporário de uma troca, os números já dados por série em
    /// alguma cópia lida nela (RF3): quem não pode ficar com o número pedido
    /// passa deles.
    pub(crate) number_reserve: BTreeMap<String, u32>,
    /// Mutations applied locally and queued because the host was unreachable,
    /// not yet reported to the person. Saves in shared-folder mode are never
    /// counted: queueing is how that mode works. The UI drains it with
    /// `take_offline_queued` so every such save is announced once.
    pub(crate) offline_queued: usize,
    /// Set by the background synchronization when the host did not answer.
    /// While it lasts, saves are queued at once instead of waiting for a
    /// connection timeout on the interface thread.
    pub(crate) host_unreachable_until: Option<std::time::Instant>,
    /// O endereço e o nível do principal, pela última resposta a um `Sync`
    /// desta sessão (RF2). Nunca guardado.
    pub(crate) host_level: Option<(String, u32)>,
    /// True while concluding the tasks of joined documents, so the nested
    /// saves do not start cascades of their own.
    pub(crate) cascade_suppressed: bool,
    /// What the last adoption did with the list of recent arrivals (P6a):
    /// read once by the exchange that asked for it.
    pub(crate) arrivals_outcome: Option<crate::recent::Outcome>,
    /// What the next adoption owes to this computer (see [`crate::recent::Own`]).
    pub(crate) arrivals_own: Option<crate::recent::Own>,
    /// Human-readable results of the last cascade, drained by the UI.
    pub(crate) cascade_notes: Vec<String>,
    /// Results of expensive reads (every row is unsealed with DPAPI), kept
    /// until the library changes. See [`Store::cached`].
    pub(crate) read_cache: std::cell::RefCell<ReadCache>,
    /// This library is open only to be looked at (a library that is not the
    /// one in use on this computer): nothing leaves it. Changes made here
    /// are kept in its queue, as when the main computer is out of reach, and
    /// no exchange runs (`Store::set_transport_off`).
    pub(crate) transport_off: bool,
    /// Safety copies kept before a replacement that are not good copies, for
    /// the report of the synchronization.
    pub(crate) replacement_notes: std::cell::RefCell<Vec<String>>,
    /// The person chose "Substituir mesmo assim": a replacement goes on
    /// although its safety copy is not a good one (set for one exchange).
    pub(crate) accept_bad_safety_copy: bool,
    /// Why the library could not move to the library schema of this build
    /// at this opening (it opened as it was, schema 21): told to the person
    /// once ([`Store::take_upgrade_notice`]); the next opening tries again.
    pub(crate) upgrade_notice: Option<String>,
    /// O que a troca de senha da pasta guarda só nesta sessão.
    pub(crate) rotation: crate::rotation::Session,
    /// Set when the library is open only to be looked at: its update to the
    /// schema of this build failed (or the opening met the lock, no room, a
    /// failing disk) and nothing may be written or sent until it is done.
    pub(crate) consulta: Option<Consulta>,
    /// Where this device keeps what must outlive a library (the minimum
    /// format of each shared folder, `formatfloor`); `None`: the default
    /// (`Store::device_dir`).
    pub(crate) device_dir: Option<std::path::PathBuf>,
    /// Which kind of device exchanges through the folder (the phone never
    /// promotes it to format 9).
    pub(crate) folder_role: crate::formatfloor::FolderRole,
}

#[derive(Serialize, Deserialize)]
struct DraftPayload {
    #[serde(default)]
    materials: Vec<crate::evidence::Source>,
    kind: String,
    body: String,
    #[serde(default)]
    provenance: Option<crate::model::DraftProvenance>,
}

/// Memo of expensive reads. Valid while the library is unchanged: `stamp`
/// combines the rows this connection has written (`total_changes()`) with
/// SQLite's `data_version`, which moves when any other connection (the team
/// server thread, a synchronization) commits.
#[derive(Default)]
pub(crate) struct ReadCache {
    stamp: Option<(i64, i64)>,
    values: std::collections::HashMap<String, Box<dyn std::any::Any + Send>>,
}

/// Distinct reads kept at once. Large enough for one entry per document (the
/// Tarefas area reads the context of every document on each frame; a smaller
/// memo was emptied on every frame of a library with more than some sixty
/// documents, and nothing stayed memoized), and still a bound for a search
/// typed letter by letter. The memo is dropped whenever the library changes.
const READ_CACHE_ENTRIES: usize = 8192;

impl Store {
    /// Library state the read memo is tied to, or `None` when it cannot be
    /// read (the memo is then bypassed).
    pub(crate) fn library_stamp(&self) -> Option<(i64, i64)> {
        self.conn
            .query_row(
                "SELECT total_changes(), (SELECT data_version FROM pragma_data_version)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    /// Returns the value of `load` for `key`, computing it only when the
    /// library changed since it was last computed. `load` must be a pure read
    /// of the library (same data, same result); it may itself use `cached`.
    pub(crate) fn cached<T: Clone + Send + 'static>(
        &self,
        key: &str,
        load: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let Some(stamp) = self.library_stamp() else {
            return load();
        };
        {
            let mut cache = self.read_cache.borrow_mut();
            if cache.stamp != Some(stamp) {
                cache.values.clear();
                cache.stamp = Some(stamp);
            }
            if let Some(value) = cache.values.get(key).and_then(|v| v.downcast_ref::<T>()) {
                return Ok(value.clone());
            }
        }
        let value = load()?;
        let mut cache = self.read_cache.borrow_mut();
        if cache.stamp == Some(stamp) {
            if cache.values.len() >= READ_CACHE_ENTRIES {
                cache.values.clear();
            }
            cache.values.insert(key.to_owned(), Box::new(value.clone()));
        }
        Ok(value)
    }

    /// Runs `work` as ONE write transaction of the library: what it writes,
    /// through any number of [`write_tx`], commits together when it answers
    /// `Ok`, and none of it does when it fails or panics. A crash in the
    /// middle leaves the same as a failure: SQLite never keeps what did not
    /// commit. Inside a transaction already, it is a savepoint of it.
    pub(crate) fn in_one_transaction<T>(
        &mut self,
        work: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        self.refuse_in_consult()?;
        let nested = !self.conn.is_autocommit();
        self.conn.execute_batch(if nested {
            "SAVEPOINT ponte_one"
        } else {
            "BEGIN IMMEDIATE"
        })?;
        let _enclosing = Enclosing::mark(&self.conn);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(self)));
        match outcome {
            // The database undid the transaction under `work` (disk full,
            // out of memory) and `work` went on: none of it is kept.
            Ok(Ok(_)) if self.conn.is_autocommit() => {
                self.abandon_transaction(nested);
                bail!("{TRANSACTION_LOST}")
            }
            Ok(Ok(value)) => {
                match self.conn.execute_batch(if nested {
                    "RELEASE ponte_one"
                } else {
                    "COMMIT"
                }) {
                    Ok(()) => Ok(value),
                    Err(error) => {
                        self.abandon_transaction(nested);
                        Err(error.into())
                    }
                }
            }
            Ok(Err(error)) => {
                self.abandon_transaction(nested);
                Err(error)
            }
            Err(panic) => {
                self.abandon_transaction(nested);
                std::panic::resume_unwind(panic)
            }
        }
    }

    /// Rolls back what [`Store::in_one_transaction`] began, and forgets the
    /// reads memoized inside it: they may describe rows that are gone now
    /// (the count of changes a rollback undoes stays counted).
    fn abandon_transaction(&self, nested: bool) {
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch(if nested {
                "ROLLBACK TO ponte_one; RELEASE ponte_one"
            } else {
                "ROLLBACK"
            });
        }
        *self.read_cache.borrow_mut() = ReadCache::default();
    }
}

/// [`Store::send_only`] on while the guard lives, put back as it was when
/// it goes, however the write it guards ends (a return, an error, a panic).
#[cfg(feature = "desktop")]
pub(crate) struct SendOnly<'a> {
    store: &'a mut Store,
    before: bool,
}

#[cfg(feature = "desktop")]
impl<'a> SendOnly<'a> {
    pub(crate) fn on(store: &'a mut Store) -> Self {
        let before = std::mem::replace(&mut store.send_only, true);
        Self { store, before }
    }
}

#[cfg(feature = "desktop")]
impl std::ops::Deref for SendOnly<'_> {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.store
    }
}

#[cfg(feature = "desktop")]
impl std::ops::DerefMut for SendOnly<'_> {
    fn deref_mut(&mut self) -> &mut Store {
        self.store
    }
}

#[cfg(feature = "desktop")]
impl Drop for SendOnly<'_> {
    fn drop(&mut self) {
        self.store.send_only = self.before;
    }
}

/// What a save is told when the database undid its transaction in the
/// middle (disk full, out of memory) in a step that swallowed the error.
pub(crate) const TRANSACTION_LOST: &str = "O banco de dados desfez a gravação no meio do caminho (disco cheio ou falta de memória?); nada foi salvo. Tente de novo.";

thread_local! {
    /// The connections of this thread, by address, inside
    /// [`Store::in_one_transaction`].
    static ENCLOSED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn conn_key(conn: &Connection) -> usize {
    std::ptr::from_ref(conn) as usize
}

/// Marks a connection as inside [`Store::in_one_transaction`] while it
/// lives (the connection does not move: the store is borrowed meanwhile).
struct Enclosing(usize);

impl Enclosing {
    fn mark(conn: &Connection) -> Self {
        let key = conn_key(conn);
        ENCLOSED.with(|e| e.borrow_mut().push(key));
        Self(key)
    }
}

impl Drop for Enclosing {
    fn drop(&mut self) {
        ENCLOSED.with(|e| {
            let mut e = e.borrow_mut();
            if let Some(at) = e.iter().rposition(|key| *key == self.0) {
                e.remove(at);
            }
        });
    }
}

/// A write transaction of the library that nests in the one already open on
/// its connection. Outside any transaction it is the transaction every write
/// always opened (`BEGIN IMMEDIATE`). Inside one (a change applied here and
/// queued with it, [`Store::in_one_transaction`]) it is a savepoint of it:
/// its commit keeps its writes in the enclosing transaction, which commits
/// or rolls back all of them at once, and dropping it uncommitted undoes its
/// own writes only, as its rollback always did. On a connection inside
/// [`Store::in_one_transaction`] found outside any transaction (the database
/// undid it, and the step that met the error swallowed it) it refuses:
/// committed alone, its writes would outlive the change they belong to.
pub(crate) struct WriteTx<'c> {
    conn: &'c Connection,
    /// The transaction it opened; `None` when it is a savepoint.
    own: Option<rusqlite::Transaction<'c>>,
    /// A savepoint not released yet.
    open: bool,
}

/// The savepoint of a nested [`WriteTx`]: a release or a rollback names the
/// innermost one of that name, which is its own.
const NESTED_TX: &str = "ponte_nested";

/// A library open only to be looked at (`PRAGMA query_only`) refuses every
/// write in words, before SQLite does in its own.
fn refuse_in_query_only(conn: &Connection) -> Result<()> {
    let only: i64 = conn
        .pragma_query_value(None, "query_only", |r| r.get(0))
        .unwrap_or(0);
    ensure!(only == 0, "{CONSULT_PHRASE}");
    Ok(())
}

/// Opens a [`WriteTx`] on `conn`.
pub(crate) fn write_tx(conn: &Connection) -> Result<WriteTx<'_>> {
    refuse_in_query_only(conn)?;
    if conn.is_autocommit() {
        ensure!(
            !ENCLOSED.with(|e| e.borrow().contains(&conn_key(conn))),
            "{TRANSACTION_LOST}"
        );
        let own = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        return Ok(WriteTx {
            conn,
            own: Some(own),
            open: false,
        });
    }
    conn.execute_batch(&format!("SAVEPOINT {NESTED_TX}"))?;
    Ok(WriteTx {
        conn,
        own: None,
        open: true,
    })
}

impl WriteTx<'_> {
    pub(crate) fn commit(mut self) -> rusqlite::Result<()> {
        match self.own.take() {
            Some(own) => own.commit(),
            None => {
                self.conn.execute_batch(&format!("RELEASE {NESTED_TX}"))?;
                self.open = false;
                Ok(())
            }
        }
    }
}

impl std::ops::Deref for WriteTx<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Drop for WriteTx<'_> {
    fn drop(&mut self) {
        // A transaction of its own rolls itself back when dropped.
        if self.open && !self.conn.is_autocommit() {
            let _ = self
                .conn
                .execute_batch(&format!("ROLLBACK TO {NESTED_TX}; RELEASE {NESTED_TX}"));
        }
    }
}

/// Every table of the library (not SQLite's own).
fn library_tables(conn: &Connection) -> Result<Vec<String>> {
    Ok(conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The number of rows of each table.
fn table_counts(conn: &Connection, tables: &[String]) -> Result<BTreeMap<String, i64>> {
    let mut counts = BTreeMap::new();
    for table in tables {
        let n: i64 = conn.query_row(
            &format!("SELECT count(*) FROM \"{}\"", table.replace('"', "\"\"")),
            [],
            |r| r.get(0),
        )?;
        counts.insert(table.clone(), n);
    }
    Ok(counts)
}

/// The start of the names of the copies made before the update of the
/// library (21 and 22 go to 23 in one transaction, after one copy).
const MIGRATION_COPY_FAMILY: &str = "antes-do-acervo-23-";

/// Free space on the volume of `folder` (a failure is an error, never "no
/// limit").
fn measured_free_space(folder: &Path) -> std::io::Result<u64> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(answer) = crate::idents::hooks::FREE_SPACE.with(|h| h.borrow_mut().take()) {
        return answer;
    }
    crate::auto_backup::free_space(folder)
}

/// A digest of everything a library holds: `user_version`, every schema
/// object and every row of every table, in a fixed order. Two libraries
/// with the same digest hold the same thing: it is the proof that a copy
/// is the state it was made from.
fn state_digest(conn: &Connection) -> Result<String> {
    let mut hash = Sha256::new();
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    hash.update(version.to_le_bytes());
    let field = |hash: &mut Sha256, value: rusqlite::types::ValueRef<'_>| {
        use rusqlite::types::ValueRef as V;
        match value {
            V::Null => hash.update([0u8]),
            V::Integer(n) => {
                hash.update([1u8]);
                hash.update(n.to_le_bytes());
            }
            V::Real(f) => {
                hash.update([2u8]);
                hash.update(f.to_bits().to_le_bytes());
            }
            V::Text(bytes) | V::Blob(bytes) => {
                hash.update([if matches!(value, V::Text(_)) {
                    3u8
                } else {
                    4u8
                }]);
                hash.update((bytes.len() as u64).to_le_bytes());
                hash.update(bytes);
            }
        }
    };
    {
        let mut statement = conn.prepare(
            "SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY type,name,tbl_name",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            for i in 0..4 {
                field(&mut hash, row.get_ref(i)?);
            }
        }
    }
    let tables: Vec<(String, bool)> = conn
        .prepare(
            "SELECT name,wr FROM pragma_table_list WHERE schema='main' AND type='table' AND name NOT LIKE 'sqlite\\_stat%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (table, without_rowid) in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let columns: i64 = conn.query_row(
            &format!(
                "SELECT count(*) FROM pragma_table_info('{}')",
                table.replace('\'', "''")
            ),
            [],
            |r| r.get(0),
        )?;
        let order = if without_rowid {
            (1..=columns)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        } else {
            "rowid".to_owned()
        };
        hash.update(table.as_bytes());
        let mut statement = conn.prepare(&format!("SELECT * FROM {quoted} ORDER BY {order}"))?;
        let width = statement.column_count();
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            hash.update([9u8]);
            for i in 0..width {
                field(&mut hash, row.get_ref(i)?);
            }
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Whether the copy at `path` is the state with `version`, `counts` and
/// `digest`. Opened by its plain path, as the library itself (a path SQLite
/// opens for the library, a network one included, opens the copy beside
/// it); the copy is only read, and closed cleanly.
fn copy_is_state(
    path: &Path,
    version: i64,
    counts: &BTreeMap<String, i64>,
    digest: &str,
) -> Result<bool> {
    let copy = Connection::open(path)
        .with_context(|| format!("Não foi possível abrir a cópia {}.", path.display()))?;
    copy.busy_timeout(Duration::from_secs(5))?;
    let same = (|| -> Result<bool> {
        let copied: i64 = copy.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if copied != version {
            return Ok(false);
        }
        let tables: Vec<String> = counts.keys().cloned().collect();
        if table_counts(&copy, &tables).ok().as_ref() != Some(counts) {
            return Ok(false);
        }
        Ok(state_digest(&copy)? == digest)
    })();
    copy.close()
        .map_err(|(_, e)| e)
        .with_context(|| format!("Não foi possível fechar a cópia {}.", path.display()))?;
    same
}

/// The folder of the copies made before the step to schema 22.
fn copies_folder(db: &Path) -> PathBuf {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join("backups")
}

/// A copy an earlier attempt already published that is proved to be this
/// very state (same version, counts and digest) and checks out
/// (`quick_check`): an update that keeps failing after its copy does not
/// pile up copies, and needs no room for another one.
fn earlier_copy_of_state(
    db: &Path,
    version: i64,
    counts: &BTreeMap<String, i64>,
    digest: &str,
) -> Option<PathBuf> {
    let mut earlier: Vec<PathBuf> = std::fs::read_dir(copies_folder(db))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .is_some_and(|n| n.starts_with(MIGRATION_COPY_FAMILY) && n.ends_with(".sqlite3"))
        })
        .collect();
    earlier.sort();
    earlier.into_iter().find(|path| {
        copy_is_state(path, version, counts, digest).unwrap_or(false)
            && crate::upgrade_backup::verify(path).is_ok()
    })
}

/// The copy made before the update, of the state the caller holds locked
/// (its write transaction has not written yet, so a second, read-only
/// connection reads exactly that state), in `backups` beside the library as
/// `antes-do-acervo-23-<data>.sqlite3`.
///
/// It is made as the installer makes its copies
/// (`upgrade_backup::backup_named_checked`): a partial file of this attempt
/// alone, created exclusively under a random name, checked (`quick_check`,
/// `user_version`, the rows of every table and the digest of the whole
/// state equal to the locked one) and published under a name nobody has,
/// never over another file. A failed attempt leaves no partial file of its
/// own.
fn copy_locked_state(
    db: &Path,
    version: i64,
    counts: &BTreeMap<String, i64>,
    digest: &str,
) -> Result<PathBuf> {
    let folder = copies_folder(db);
    let now = || chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    #[cfg(any(test, feature = "test-support"))]
    let stamp = crate::idents::hooks::MIGRATION_STAMP
        .with(|h| h.borrow().clone())
        .unwrap_or_else(now);
    #[cfg(not(any(test, feature = "test-support")))]
    let stamp = now();
    let stem = format!("{MIGRATION_COPY_FAMILY}{stamp}");
    let outcome = crate::upgrade_backup::backup_named_checked(
        db,
        &folder,
        &stem,
        MIGRATION_COPY_FAMILY,
        |partial| {
            ensure!(
                copy_is_state(partial, version, counts, digest)?,
                "A cópia não saiu igual ao acervo travado para a atualização."
            );
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pause) =
                crate::idents::hooks::MIGRATION_COPY_WRITTEN.with(|h| h.borrow_mut().take())
            {
                pause();
            }
            Ok(())
        },
    )?;
    match outcome {
        crate::upgrade_backup::Outcome::BackedUp(path) => Ok(path),
        crate::upgrade_backup::Outcome::NoLibrary => {
            bail!("O arquivo do acervo não foi encontrado para copiá-lo.")
        }
    }
}

/// The schema the TABLES show, whatever the stamp says: 23 when the Lixeira
/// has its passage (or the mark of the numbers exists), 22 when the tables
/// of the identities exist, 0 otherwise (a library of 21 or before).
fn physical_schema(conn: &Connection) -> Result<i64> {
    let has = |sql: &str| -> Result<bool> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
    if has("SELECT EXISTS(SELECT 1 FROM pragma_table_info('trash') WHERE name='passage')")?
        || has("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='manual_number_high')")?
    {
        return Ok(LIBRARY_SCHEMA);
    }
    if has("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='item_ident')")? {
        return Ok(IDENTITIES_SCHEMA);
    }
    Ok(0)
}

/// The tables the commands of the library used to create the first time they
/// needed them (the receipts of the plans, the durable logs of the identities,
/// the deletions proved by an adoption; NOT `ident_alias`, which lives only
/// in the temporary library of an exchange and never in a real one). A Ponte 0.53 that was already open
/// when the library was updated would create one afterwards, with no guard,
/// and write to it: they are made here, with their current columns, before
/// the guards of 23 are written (every statement is `IF NOT EXISTS`).
pub(crate) const PLAN_IMPORT_LOG_SQL: &str = "CREATE TABLE IF NOT EXISTS plan_import_log(
                request_id TEXT PRIMARY KEY,
                digest TEXT NOT NULL,
                doc_created INTEGER NOT NULL DEFAULT 0,
                tasks_created INTEGER NOT NULL DEFAULT 0,
                note_step INTEGER NOT NULL DEFAULT 0,
                categories_step INTEGER NOT NULL DEFAULT 0,
                triage_step INTEGER NOT NULL DEFAULT 0,
                triage_uid TEXT NOT NULL DEFAULT '',
                target TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                entries TEXT NOT NULL DEFAULT '',
                attachments_step INTEGER NOT NULL DEFAULT 0,
                files BLOB
            )";
pub(crate) const PLAN_REVISION_LOG_SQL: &str = "CREATE TABLE IF NOT EXISTS plan_revision_log(
                request_id TEXT PRIMARY KEY,
                digest TEXT NOT NULL,
                finished INTEGER NOT NULL DEFAULT 0,
                progress BLOB,
                result BLOB,
                created_at TEXT NOT NULL
            )";
pub(crate) const IDENT_META_SQL: &str =
    "CREATE TABLE IF NOT EXISTS ident_meta(key TEXT PRIMARY KEY, value INTEGER NOT NULL);";
pub(crate) const ID_HIGH_SQL: &str =
    "CREATE TABLE IF NOT EXISTS id_high(tbl TEXT PRIMARY KEY, high INTEGER NOT NULL);";
pub(crate) const CARRY_LOG_SQL: &str = "CREATE TABLE IF NOT EXISTS carry_log(uid TEXT NOT NULL, kind TEXT NOT NULL, row_id INTEGER NOT NULL, ident TEXT NOT NULL, PRIMARY KEY(uid,kind,row_id,ident));";
pub(crate) const IDENT_ALIAS_SQL: &str = "CREATE TABLE IF NOT EXISTS ident_alias(kind TEXT NOT NULL, alias TEXT NOT NULL, ident TEXT NOT NULL, PRIMARY KEY(kind,alias));";
pub(crate) const GONE_DOCUMENTS_SQL: &str =
    "CREATE TABLE IF NOT EXISTS gone_documents(ident TEXT PRIMARY KEY, gone_at TEXT NOT NULL);";

fn lazy_tables_step(tx: &Connection) -> Result<()> {
    for sql in [
        PLAN_IMPORT_LOG_SQL,
        PLAN_REVISION_LOG_SQL,
        IDENT_META_SQL,
        ID_HIGH_SQL,
        CARRY_LOG_SQL,
        GONE_DOCUMENTS_SQL,
        crate::rotation::ROTATION_PLAN_SQL,
        crate::recent::RECENT_ARRIVALS_SQL,
        crate::rotation::ASIDE_COPIES_SQL,
    ] {
        tx.execute_batch(sql)?;
    }
    Ok(())
}

/// Every guard trigger of the library goes (the steps rebuild tables the
/// guards name, and the guards are written again for every table at the
/// end).
fn drop_every_guard(tx: &Connection) -> Result<()> {
    let names: Vec<String> = tx
        .prepare(r"SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE 'ponte\_%' ESCAPE '\'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for name in names {
        tx.execute_batch(&format!("DROP TRIGGER IF EXISTS \"{name}\";"))?;
    }
    Ok(())
}

/// The step to schema 22: the tables of the identities, an identity for
/// every row and the pointers of every document. Every guard goes first:
/// what 0.51 showed is kept (review F3.1a-i, finding 4) in documents in the
/// Lixeira too, whose guards would refuse the change, and the identities and
/// pointers are written before any trigger exists.
fn identities_step(tx: &Connection) -> Result<()> {
    tx.execute_batch(crate::idents::TABLES_SQL)?;
    drop_every_guard(tx)?;
    crate::idents::keep_shown_in_library(tx)?;
    tx.execute_batch(&crate::idents::backfill_sql())?;
    Ok(())
}

/// The key of a row of the Lixeira for its passage of legacy: the identity
/// of the item (the number only for a row whose item has none, which a
/// library of schema 22 does not have).
const LEGACY_KEY_SQL: &str =
    "coalesce((SELECT i.ident FROM item_ident i WHERE i.kind=t.kind AND i.row_id=t.item_id),'sem-ident:'||t.item_id)";

/// The step to schema 23, total over any library of schema 22 (RF20): the
/// Lixeira is rebuilt (the kinds of the 0.54, a uid, the passage of each
/// stay and its aliases; every old row stays with the passage of legacy),
/// the high-water mark of the manual numbers is seeded (a number that does
/// not read is skipped) and the table of the marks of permanent deletion is
/// born empty. Nothing a library of 22 holds can make it fail.
fn lixeira_step(tx: &Connection) -> Result<()> {
    drop_every_guard(tx)?;
    tx.execute_batch(&format!(
        "DROP TABLE IF EXISTS trash_v23;
         CREATE TABLE trash_v23(kind TEXT NOT NULL CHECK(kind IN ('document','capture','task','attachment','saiop','project','category','resource_use')),item_id INTEGER NOT NULL,document_id INTEGER REFERENCES documents(id) ON DELETE CASCADE,deleted_at TEXT NOT NULL,uid TEXT,passage TEXT NOT NULL,aliases TEXT NOT NULL DEFAULT '',from_version INTEGER,PRIMARY KEY(kind,item_id),CHECK((kind IN ('project','category','resource_use') AND uid IS NOT NULL) OR (kind NOT IN ('project','category','resource_use') AND uid IS NULL)));
         INSERT INTO trash_v23(kind,item_id,document_id,deleted_at,uid,passage,aliases)
           SELECT t.kind,t.item_id,
                  CASE WHEN t.document_id IS NULL OR EXISTS(SELECT 1 FROM documents d WHERE d.id=t.document_id) THEN t.document_id END,
                  t.deleted_at,NULL,legacy_passage(t.kind,{LEGACY_KEY_SQL},coalesce(t.deleted_at,'')),'' FROM trash t;
         DROP TABLE trash;
         ALTER TABLE trash_v23 RENAME TO trash;
         CREATE INDEX trash_document ON trash(document_id);
         DROP TABLE IF EXISTS manual_number_high;
         CREATE TABLE manual_number_high(series TEXT PRIMARY KEY,high INTEGER NOT NULL);
         DROP TABLE IF EXISTS purge_marks;
         CREATE TABLE purge_marks(kind TEXT NOT NULL,key TEXT NOT NULL,number TEXT,purged_version INTEGER NOT NULL,purged_at TEXT,purged_by TEXT,seen TEXT,PRIMARY KEY(kind,key));"
    ))?;
    seed_manual_high(tx)?;
    lazy_tables_step(tx)
}

/// The mark of each series (`MANUAL-2026`, `EMAIL-2026`) is the highest
/// number any record, in the Lixeira too, has now (only the current version
/// of each document is read, as `next_manual_number_in` does). A payload that
/// does not open or a number that does not read as series, year and
/// sequence is skipped.
fn seed_manual_high(tx: &Connection) -> Result<()> {
    // One row at a time: only the highest number of each series is kept in
    // memory, never the payloads (a library may hold thousands of large
    // ones). A payload that is not a BLOB (a column of BLOB affinity keeps
    // what it was given) or does not open is content that cannot be read:
    // skipped, never an error.
    let mut high: BTreeMap<String, i64> = BTreeMap::new();
    let mut statement = tx
        .prepare("SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let rusqlite::types::ValueRef::Blob(payload) = row.get_ref(0)? else {
            continue;
        };
        let Ok(capture) = decode::<Capture>(payload) else {
            continue;
        };
        let number = capture.document_number.trim().to_uppercase();
        if !crate::model::valid_manual_number(&number) {
            continue;
        }
        let Some((series, sequence)) = number.split_once('/') else {
            continue;
        };
        if let Ok(sequence) = sequence.parse::<i64>() {
            let mark = high.entry(series.to_owned()).or_insert(0);
            *mark = (*mark).max(sequence);
        }
    }
    drop(rows);
    drop(statement);
    for (series, mark) in high {
        tx.execute(
            "INSERT INTO manual_number_high(series,high) VALUES(?1,?2)",
            params![series, mark],
        )?;
    }
    Ok(())
}

fn document_active_guard_name(table: &str, operation: &str) -> String {
    format!("ponte_active_{table}_{}", operation.to_lowercase())
}
fn document_active_guard_sql(table: &str, column: &str, operation: &str) -> String {
    let name = document_active_guard_name(table, operation);
    format!("CREATE TRIGGER {name} BEFORE {operation} ON {table} WHEN EXISTS(SELECT 1 FROM trash WHERE kind='document' AND item_id=NEW.{column}) BEGIN SELECT RAISE(ABORT,'Documento na lixeira; restaure antes de editar.'); END;")
}
fn create_document_active_guard(
    conn: &Connection,
    table: &str,
    column: &str,
    operation: &str,
) -> Result<()> {
    let name = document_active_guard_name(table, operation);
    conn.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS {name}; {}",
        document_active_guard_sql(table, column, operation)
    ))?;
    Ok(())
}
fn item_active_guard_name(table: &str) -> String {
    format!("ponte_item_active_{table}")
}
fn item_active_guard_sql(table: &str, column: &str, kind: &str) -> String {
    let name = item_active_guard_name(table);
    format!("CREATE TRIGGER {name} BEFORE UPDATE ON {table} WHEN EXISTS(SELECT 1 FROM trash WHERE kind='{kind}' AND item_id=NEW.{column}) BEGIN SELECT RAISE(ABORT,'Item na lixeira; restaure antes de editar.'); END;")
}
fn create_item_active_guard(
    conn: &Connection,
    table: &str,
    column: &str,
    kind: &str,
) -> Result<()> {
    let name = item_active_guard_name(table);
    conn.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS {name}; {}",
        item_active_guard_sql(table, column, kind)
    ))?;
    Ok(())
}
pub(crate) fn restore_task_write_guards(conn: &Connection) -> Result<()> {
    create_document_active_guard(conn, "tasks", "document_id", "UPDATE")?;
    create_item_active_guard(conn, "tasks", "id", "task")
}

impl Store {
    /// Opens the library as the application does: besides the migrations, the
    /// missing juntada links between documents are created (this reads every
    /// document, so only the main opening and the command line pay for it).
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, true, true)
    }

    /// Opens the library as it is, never moving it to the library schema of
    /// this build (`--import-plan --dry-run`, which must not change it): a
    /// library of schema 21 is read as such.
    #[cfg(feature = "desktop")]
    pub(crate) fn open_as_is(path: &Path) -> Result<Self> {
        Self::open_with(path, false, false)
    }

    /// Why this opening left the library at its previous schema (see
    /// `upgrade_notice`), once.
    pub fn take_upgrade_notice(&mut self) -> Option<String> {
        self.upgrade_notice.take()
    }

    /// Why the library is open only to be looked at, when it is (see
    /// [`Consulta`]).
    pub fn consulta(&self) -> Option<Consulta> {
        self.consulta.clone()
    }

    /// Opens the library for a service that opens it again and again (the
    /// main computer answering a client, the synchronization and the other
    /// background jobs of the window): the same migrations and guards, without
    /// reading every document to look for juntada links. A library whose
    /// schema this opening upgrades is still linked, once; the main opening
    /// of the application does the rest.
    pub(crate) fn open_service(path: &Path) -> Result<Self> {
        Self::open_with(path, false, true)
    }

    /// Opens the library only to be read (the open export): a read-only
    /// connection to a file that must already exist, with no migration, no
    /// `ensure_*` step and no write of any kind. The library must already be
    /// in the schema of this version (the window opened it); otherwise it is
    /// refused rather than read with tables that may be missing.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        ensure!(path.is_file(), "O acervo não foi encontrado.");
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .context("Não foi possível abrir o acervo só para leitura.")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        // The library file of this build (23), or one whose update could not
        // be done yet and that stayed as it was (22, or 21): exported as it is.
        ensure!(
            (PRE_LIBRARY_SCHEMA..=LIBRARY_SCHEMA).contains(&version),
            "O acervo não está na versão desta cópia do Ponte (abra o Ponte e deixe-o atualizar o acervo antes de exportar)."
        );
        // In this order: the functions, the shadows of what an older library
        // lacks, `query_only` (which would refuse them).
        register_passage_function(&conn)?;
        crate::consult_shadows::install(&conn)?;
        conn.pragma_update(None, "query_only", "ON")?;
        Ok(Self {
            conn,
            suppress_remote: true,
            send_only: false,
            may_be_stored_there: false,
            actor_override: String::new(),
            expected_frame: None,
            number_reserve: BTreeMap::new(),
            offline_queued: 0,
            host_unreachable_until: None,
            host_level: None,
            cascade_suppressed: false,
            arrivals_outcome: None,
            arrivals_own: None,
            cascade_notes: Vec::new(),
            read_cache: Default::default(),
            transport_off: true,
            replacement_notes: Default::default(),
            accept_bad_safety_copy: false,
            upgrade_notice: None,
            rotation: Default::default(),
            consulta: None,
            device_dir: None,
            folder_role: crate::formatfloor::FolderRole::Desktop,
        })
    }

    fn open_with(path: &Path, link_juntadas: bool, upgrade: bool) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).context("Não foi possível criar a pasta do acervo.")?;
        }
        let mut conn =
            Connection::open(path).context("Não foi possível abrir o acervo deste computador.")?;
        #[cfg(any(test, feature = "test-support"))]
        let wait = crate::idents::hooks::OPEN_BUSY_MS
            .with(|h| h.get())
            .map_or(Duration::from_secs(5), Duration::from_millis);
        #[cfg(not(any(test, feature = "test-support")))]
        let wait = Duration::from_secs(5);
        conn.busy_timeout(wait)?;
        conn.create_scalar_function(
            "ponte_client_schema",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
                | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
            |_| Ok(LIBRARY_SCHEMA),
        )?;
        crate::idents::register_functions(&conn)?;
        register_passage_function(&conn)?;
        // Check the version before changing any persistent database pragma.
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version <= LIBRARY_SCHEMA,
            "Este acervo foi criado por uma versão mais nova do Ponte; atualize o Ponte antes de abri-lo."
        );
        // The juntada links are reconciled by a service opening only when the
        // CONTENT schema moves (the steps to 22 and 23 change the file alone).
        let upgrading = version < PRE_LIBRARY_SCHEMA;
        // `cache_size` is in KiB when negative: 64 MB of pages kept in memory
        // (the default, about 2 MB, made a library of some size read its
        // pages from the file again at every query).
        conn.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA cache_size=-65536;",
        )?;
        // A lock, no room or a failing disk met by the opening transaction of
        // a library of 21 or more (the file is read, the update is not
        // started) opens it for consulting, never with an error (RF20).
        let mut consult: Option<Consulta> = None;
        let first = (|| -> Result<()> {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pause) =
                crate::idents::hooks::BEFORE_OPEN_TX.with(|h| h.borrow_mut().take())
            {
                pause();
            }
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
            ensure!(
                version <= LIBRARY_SCHEMA,
                "Este acervo foi criado por uma versão mais nova do Ponte."
            );
            if version == 0 {
                let tables: i64 = tx.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'", [], |row| row.get(0))?;
                ensure!(
                tables == 0,
                "Este acervo não tem versão e contém dados desconhecidos; ele não será modificado."
            );
                tx.execute_batch(
                    "CREATE TABLE documents (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    identity_hash BLOB NOT NULL UNIQUE,
                    latest_capture_id INTEGER,
                    last_seen_at TEXT NOT NULL
                );
                CREATE TABLE captures (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    content_hash BLOB NOT NULL,
                    payload BLOB NOT NULL,
                    created_at TEXT NOT NULL,
                    UNIQUE(document_id,content_hash)
                );
                CREATE TABLE requests (
                    request_id TEXT PRIMARY KEY,
                    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    capture_id INTEGER NOT NULL REFERENCES captures(id) ON DELETE CASCADE
                );
                CREATE TABLE notes (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    payload BLOB NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE drafts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    capture_id INTEGER NOT NULL REFERENCES captures(id) ON DELETE CASCADE,
                    payload BLOB NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE TABLE analyses (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    capture_id INTEGER NOT NULL REFERENCES captures(id) ON DELETE CASCADE,
                    payload BLOB NOT NULL,
                    created_at TEXT NOT NULL
                );
                CREATE INDEX captures_document ON captures(document_id,id);
                CREATE INDEX notes_document ON notes(document_id,id);
                CREATE INDEX drafts_document ON drafts(document_id,id);
                CREATE INDEX analyses_document ON analyses(document_id,id);
                PRAGMA user_version=1;",
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        match first {
            Ok(()) => {}
            Err(error) if version >= PRE_LIBRARY_SCHEMA && consult_cause(&error).is_some() => {
                consult = Some(Consulta::of_opening(&error));
            }
            Err(error) => return Err(error),
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) = crate::idents::hooks::BEFORE_JOURNAL.with(|h| h.borrow_mut().take()) {
            pause();
        }
        conn.execute_batch("PRAGMA synchronous=FULL;")?;
        if consult.is_none() {
            // Switching to WAL asks for the file alone: a lock, no room or a
            // failing disk met here is the same cause as in the transaction
            // above and has the same end.
            if let Err(error) = conn.execute_batch("PRAGMA journal_mode=WAL;") {
                let error = anyhow::Error::from(error);
                if version >= PRE_LIBRARY_SCHEMA && consult_cause(&error).is_some() {
                    consult = Some(Consulta::of_opening(&error));
                } else {
                    return Err(error);
                }
            }
        }
        let mut store = Self {
            conn,
            suppress_remote: false,
            send_only: false,
            may_be_stored_there: false,
            actor_override: String::new(),
            expected_frame: None,
            number_reserve: BTreeMap::new(),
            offline_queued: 0,
            host_unreachable_until: None,
            host_level: None,
            cascade_suppressed: false,
            arrivals_outcome: None,
            arrivals_own: None,
            cascade_notes: Vec::new(),
            read_cache: Default::default(),
            transport_off: false,
            replacement_notes: Default::default(),
            accept_bad_safety_copy: false,
            upgrade_notice: None,
            rotation: Default::default(),
            consulta: None,
            device_dir: None,
            folder_role: crate::formatfloor::FolderRole::Desktop,
        };
        if consult.is_none() {
            if let Err(error) = store.ensure_steps() {
                if version >= PRE_LIBRARY_SCHEMA && consult_cause(&error).is_some() {
                    consult = Some(Consulta::of_opening(&error));
                } else {
                    return Err(error);
                }
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if consult.is_none() {
            if let Some(pause) = crate::idents::hooks::AFTER_ENSURE.with(|h| h.borrow_mut().take())
            {
                pause();
            }
        }
        // The last word: the steps to schema 22 (identities, pointers) and to
        // 23 (the Lixeira, the marks of the numbers) and the guard set over
        // every table stamp the library in ONE transaction, after a verified
        // copy of exactly the state it locked.
        //
        // When the update cannot be done (no room, a measure of free space
        // that fails, a copy or a write that fails: it rolls back, the library
        // stays as it was), the library is NOT left closed: it opens only for
        // consulting (RF20), the person is told why, and the next opening
        // tries again.
        let file = store.conn.path().unwrap_or_default().to_owned();
        // A library opened again and again (`open_service`: the main computer
        // at each request, the jobs of the window) keeps to the minute of a
        // try that failed: it opens for consulting without another one.
        let mut waiting = false;
        if upgrade && consult.is_none() {
            let recent = (!link_juntadas && version < LIBRARY_SCHEMA)
                .then(|| tried_recently(&file))
                .flatten();
            if let Some(previous) = recent {
                consult = Some(previous);
                waiting = true;
            } else {
                match store.migrate_to_library_schema(path, version == 0) {
                    Ok(()) => forget_failures(path),
                    Err(error) => consult = Some(Consulta::of_update(path, &error)),
                }
            }
        }
        if let Some(consult) = consult {
            // The new library made in memory (for the shadows) is whole or
            // nothing.
            ensure!(!in_memory(path), "{}", consult.reason);
            if !waiting {
                note_try(&file, Some(&consult));
            }
            return store.into_consult(path, consult);
        }
        note_try(&file, None);
        let library_schema = store
            .conn
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?;
        if library_schema >= LIBRARY_SCHEMA {
            store.ensure_write_guards()?;
        }
        if library_schema >= IDENTITIES_SCHEMA {
            crate::idents::install_insert_log(&store.conn)?;
        } else if library_schema < PRE_LIBRARY_SCHEMA {
            // Left before 21: the earlier steps are in place, as an opening
            // before F2a stamped them. No path stamps a number above what
            // was physically built, and none puts one back down.
            store.stamp_pre_library()?;
        }
        crate::idmap::init_watermark(&store.conn)?;
        // Lazy, idempotent: libraries imported before this feature gain the
        // juntada links too. Unreadable content never prevents opening.
        if link_juntadas || upgrading {
            let _ = store.link_juntadas();
        }
        // A main computer notes its history at every opening, so a backup put
        // in place of the file is noticed before the library moves forward.
        store.note_host_history();
        Ok(store)
    }

    /// Stamps 21 on a library the `ensure_*` steps left before it (their
    /// tables are in place, as an opening before F2a stamped them). The
    /// number is read and written under ONE write lock, and only RAISES: a
    /// library another opening moved meanwhile (22, 23) is never put back,
    /// which would make the next opening draw its identities again.
    fn stamp_pre_library(&mut self) -> Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) = crate::idents::hooks::BEFORE_STAMP.with(|h| h.borrow_mut().take()) {
            pause();
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if (1..PRE_LIBRARY_SCHEMA).contains(&version) {
            tx.pragma_update(None, "user_version", PRE_LIBRARY_SCHEMA)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What the opening does once it is settled that the library is open only
    /// to be looked at, in this order: the steps of the opening that write
    /// were not run; a library the update left before 21 is stamped 21 (its
    /// earlier steps are in place); the person is told once; the shadows of
    /// what the library lacks are made (the SQL functions are registered
    /// since the start); then `query_only` closes every write, whoever tries
    /// it.
    fn into_consult(mut self, path: &Path, consult: Consulta) -> Result<Self> {
        if consult.failures > 0 {
            let _ = self.stamp_pre_library();
        }
        let mut notice = consult.notice(path);
        // A failure here never keeps the library closed (RF20): it opens
        // without the shadows and says so.
        if let Err(error) = crate::consult_shadows::install(&self.conn) {
            notice.push_str(&format!(
                " Algumas listas podem não abrir até a atualização terminar ({error:#})."
            ));
        }
        self.upgrade_notice = Some(notice);
        self.conn.pragma_update(None, "query_only", "ON")?;
        self.consulta = Some(consult);
        Ok(self)
    }

    /// "Tentar de novo": opens the library at `path` once more, which tries
    /// the update again, and takes the new connection (and the state of the
    /// opening: consult mode or not, the notice) in place of this one's. The
    /// settings the application gave this store stay as they are.
    pub fn retry_update(&mut self, path: &Path) -> Result<()> {
        let mut fresh = Self::open(path)?;
        std::mem::swap(&mut self.conn, &mut fresh.conn);
        self.consulta = fresh.consulta.take();
        self.upgrade_notice = fresh.upgrade_notice.take();
        self.read_cache = Default::default();
        Ok(())
    }

    /// The rule of whoever keeps a library open for long, before a request
    /// that writes (RF20): open only for consulting, it is opened again, which
    /// tries the update again: at every request when the cause is the lock,
    /// otherwise at most once every [`RETRY_INTERVAL`] in this process. "Tentar
    /// de novo" does not wait ([`Store::retry_update`]). Answers whether the
    /// library may be written now; when it may not, the request is refused by
    /// its own entry and what waits stays where it was.
    pub fn retry_if_due(&mut self) -> bool {
        let Some(consult) = self.consulta.clone() else {
            return true;
        };
        let file = self.conn.path().unwrap_or_default().to_owned();
        // An update that failed here and that another process has done since:
        // nothing to wait for.
        let done_elsewhere = consult.failures > 0
            && self
                .conn
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .is_ok_and(|version| version >= LIBRARY_SCHEMA);
        if file.is_empty() || (!consult.lock && !done_elsewhere && tried_recently(&file).is_some())
        {
            return false;
        }
        // A try that does not even open leaves this connection as it was.
        if self.retry_update(Path::new(&file)).is_err() {
            note_try(&file, Some(&consult));
        }
        self.consulta.is_none()
    }

    /// The notice of the consult mode again (the first one is told once, by
    /// `take_upgrade_notice`): for a screen opened after the first told.
    pub fn consult_notice(&self) -> Option<String> {
        let path = self.conn.path().map(PathBuf::from)?;
        self.consulta.as_ref().map(|consult| consult.notice(&path))
    }

    /// [`Store::consult_notice`] in the words of the phone.
    pub fn phone_consult_notice(&self) -> Option<String> {
        self.consulta.as_ref().map(Consulta::phone_notice)
    }

    /// Refuses, in the words of the notice, what writes (or sends) while the
    /// library is open only to be looked at. Every entry that writes asks
    /// this before it reads or writes the folder, the team or the library.
    pub fn refuse_in_consult(&self) -> Result<()> {
        ensure!(self.consulta.is_none(), "{CONSULT_PHRASE}");
        Ok(())
    }

    /// The `ensure_*` steps of the opening: the tables and columns every
    /// earlier version added, each in a transaction of its own; on a library
    /// of 21 or more they write nothing.
    fn ensure_steps(&mut self) -> Result<()> {
        self.ensure_tasks()?;
        crate::tasks::backfill_task_uids(&mut self.conn)?;
        self.ensure_files()?;
        self.ensure_work_context()?;
        self.ensure_page_text()?;
        self.ensure_dossier()?;
        self.ensure_templates()?;
        self.ensure_trash()?;
        self.ensure_intranet()?;
        self.ensure_saiop()?;
        crate::saiop::prune_dead_task_ids_once(&self.conn);
        self.ensure_ai_config()?;
        self.ensure_ai_consent()?;
        self.ensure_draft_conferences()?;
        self.ensure_attachments()?;
        self.ensure_work_templates()?;
        self.ensure_mail_accounts()?;
        self.ensure_resources()?;
        self.ensure_categories()?;
        self.ensure_library_settings()?;
        self.ensure_projects()?;
        self.ensure_renumber_notices()?;
        Ok(())
    }

    /// Writes the guard triggers that are missing or differ from the expected
    /// text (the repair at every opening). A library whose guards are all in
    /// place is not written to at all: this runs at every opening, and a
    /// commit would move SQLite's `data_version` for every other connection
    /// (the window's memo of reads is emptied by it). The rewrite runs under
    /// the write lock and only on a library of this schema: another process
    /// may have changed it since this one read it.
    fn ensure_write_guards(&mut self) -> Result<()> {
        // `sqlite_master` keeps the statement as written, without the final
        // semicolon.
        let normal = |sql: &str| sql.trim().trim_end_matches(';').trim_end().to_owned();
        let stale = |conn: &Connection| -> Result<Vec<(String, String)>> {
            let existing: std::collections::HashMap<String, String> = conn
                .prepare("SELECT name,sql FROM sqlite_master WHERE type='trigger' AND name LIKE 'ponte\\_%' ESCAPE '\\'")?
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .filter_map(|row| row.ok())
                .filter_map(|(name, sql)| Some((name, normal(&sql?))))
                .collect();
            Ok(Self::expected_guards(&library_tables(conn)?)
                .into_iter()
                .filter(|(name, sql)| existing.get(name) != Some(&normal(sql)))
                .collect())
        };
        if stale(&self.conn)?.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            version == LIBRARY_SCHEMA,
            "Este acervo foi alterado por outra versão do Ponte enquanto abria; feche o Ponte e abra de novo."
        );
        let repairs = stale(&tx)?;
        for (name, sql) in &repairs {
            tx.execute_batch(&format!("DROP TRIGGER IF EXISTS {name}; {sql}"))?;
        }
        // Pointers kept by other triggers (an older build's) are read again
        // by this build's order, with the triggers that keep them.
        if repairs
            .iter()
            .any(|(name, _)| name.starts_with("ponte_pointer_"))
        {
            crate::idents::refresh_pointers(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The steps to the library schema 23 (22: identities and pointers, 23:
    /// the Lixeira and the marks of the numbers), all the ones the library
    /// lacks in ONE transaction under the write lock (`desenho-f2-v2.md`
    /// §2.5, `desenho-fechamento-v4.md` §1.6): with the version read again
    /// under the lock (a library another process already moved is left as it
    /// is), the space checked, the rows of every table counted, and a copy
    /// of exactly that state made from a second, read-only connection and
    /// verified (`quick_check`, version, every count) beside the library in
    /// `backups`; then the tables of each step, the guards written again for
    /// every table, and `user_version` last. Any error rolls back to the
    /// library as it was (the copy stays): no path stamps a number above
    /// what was built. A library created by this very opening has nothing to
    /// copy.
    fn migrate_to_library_schema(&mut self, db: &Path, created_now: bool) -> Result<()> {
        let stopped =
            |step: &str| format!("A atualização do acervo parou em “{step}”; nada foi alterado.");
        // Already at 23 (every opening after the first): no write lock asked.
        let seen: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if seen >= LIBRARY_SCHEMA {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .with_context(|| stopped("trava do acervo"))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= LIBRARY_SCHEMA {
            return Ok(());
        }
        ensure!(version >= 1, "{}", stopped("versão do acervo"));
        let tables = library_tables(&tx).with_context(|| stopped("contagem das linhas"))?;
        let counts = table_counts(&tx, &tables).with_context(|| stopped("contagem das linhas"))?;
        // A library this very opening created has nothing to copy, but only
        // while it is PROVED so under the lock: no number above the first
        // steps of the opening and every table empty. Another process may
        // have updated it, put content in it or gone back since the first
        // read.
        // (The opening itself writes one default row, in `saiop_settings`.)
        let pristine = created_now
            && version <= PRE_LIBRARY_SCHEMA
            && counts
                .iter()
                .all(|(table, rows)| *rows == 0 || (table == "saiop_settings" && *rows <= 1));
        // A stamp lower than the tables disagrees with them: the identities
        // and the passages would be drawn again over rows that already have
        // them (and proofs in the queue). Refused, and nothing is changed.
        let physical = physical_schema(&tx).with_context(|| stopped("conferência do acervo"))?;
        ensure!(
            physical <= version,
            "o número do acervo ({version}) não confere com as tabelas, que já são as do {physical}: o acervo não foi alterado e precisa de suporte"
        );
        if !pristine {
            // A copy an earlier attempt made of this very state is looked
            // for first: then no room for another copy is needed.
            let digest = state_digest(&tx).with_context(|| stopped("cópia de segurança"))?;
            let earlier = earlier_copy_of_state(db, version, &counts, &digest);
            let (size, _) = crate::auto_backup::needed_space(db);
            // The steps' own writes (identities, pointers, the Lixeira,
            // guards) and, without a copy, the copy too.
            let needed = if earlier.is_some() {
                size
            } else {
                size.saturating_mul(2)
            };
            let folder = db
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            // A measure that fails is never taken for "room enough".
            let free = measured_free_space(folder).map_err(|error| {
                anyhow::anyhow!(
                    "não foi possível medir o espaço livre em {} ({error})",
                    folder.display()
                )
            })?;
            ensure!(
                free >= needed,
                "falta espaço no disco do acervo: são necessários {} MB livres e há {} MB; libere espaço",
                needed.div_ceil(1024 * 1024).max(1),
                free / (1024 * 1024)
            );
            if earlier.is_none() {
                copy_locked_state(db, version, &counts, &digest)
                    .with_context(|| stopped("cópia de segurança"))?;
            }
        }
        if version < IDENTITIES_SCHEMA {
            identities_step(&tx).with_context(|| stopped("identidades e proteções"))?;
        }
        if version < LIBRARY_SCHEMA {
            lixeira_step(&tx).with_context(|| stopped("Lixeira e marcas de numeração"))?;
        }
        (|| -> Result<()> {
            // The guards go back last, over every table the steps left.
            let tables = library_tables(&tx)?;
            for (_, sql) in &Self::expected_guards(&tables) {
                tx.execute_batch(sql)?;
            }
            tx.pragma_update(None, "user_version", LIBRARY_SCHEMA)?;
            #[cfg(any(test, feature = "test-support"))]
            if let Some(fault) =
                crate::idents::hooks::BEFORE_MIGRATION_COMMIT.with(|h| h.borrow_mut().take())
            {
                fault(db)?;
            }
            Ok(())
        })()
        .with_context(|| stopped("proteções"))?;
        tx.commit().with_context(|| stopped("gravação"))?;
        Ok(())
    }

    /// Every guard trigger of the library as (name, `CREATE TRIGGER` text),
    /// for the tables `tables` (every table of the library). Names and texts
    /// must stay as they are: an older Ponte rewrites the guards it knows
    /// under the same names, and the library is compared with this.
    fn expected_guards(tables: &[String]) -> Vec<(String, String)> {
        let mut guards = Vec::new();
        for table in tables {
            for operation in ["INSERT", "UPDATE", "DELETE"] {
                let name = format!("ponte_guard_{table}_{}", operation.to_lowercase());
                let sql = format!("CREATE TRIGGER {name} BEFORE {operation} ON {table} BEGIN SELECT CASE WHEN ponte_client_schema() < {LIBRARY_SCHEMA} THEN RAISE(ABORT,'Use a versão atual do Ponte para salvar alterações.') END; END;");
                guards.push((name, sql));
                // The same guard under a name that carries the schema: an
                // older Ponte that opens the library meanwhile drops and
                // writes again the guard it knows by the name above, with
                // its own (lower) number, and must not weaken this one.
                let versioned = format!(
                    "ponte_guard_v{LIBRARY_SCHEMA}_{table}_{}",
                    operation.to_lowercase()
                );
                let sql = format!("CREATE TRIGGER {versioned} BEFORE {operation} ON {table} BEGIN SELECT CASE WHEN ponte_client_schema() < {LIBRARY_SCHEMA} THEN RAISE(ABORT,'Use a versão atual do Ponte para salvar alterações.') END; END;");
                guards.push((versioned, sql));
            }
        }
        for (table, column) in [
            ("captures", "document_id"),
            ("requests", "document_id"),
            ("notes", "document_id"),
            ("drafts", "document_id"),
            ("analyses", "document_id"),
            ("tasks", "document_id"),
            ("work_context", "document_id"),
            ("capture_refs", "owner_document"),
            ("attachments", "document_id"),
        ] {
            for operation in ["INSERT", "UPDATE"] {
                guards.push((
                    document_active_guard_name(table, operation),
                    document_active_guard_sql(table, column, operation),
                ));
            }
        }
        for (table, column, kind) in [
            ("documents", "id", "document"),
            ("captures", "id", "capture"),
            ("tasks", "id", "task"),
            ("files", "capture_id", "capture"),
            ("requests", "capture_id", "capture"),
            ("drafts", "capture_id", "capture"),
            ("analyses", "capture_id", "capture"),
        ] {
            guards.push((
                item_active_guard_name(table),
                item_active_guard_sql(table, column, kind),
            ));
        }
        for operation in ["INSERT", "UPDATE"] {
            for (table,condition) in [
                ("files","EXISTS(SELECT 1 FROM captures c JOIN trash t ON (t.kind='document' AND t.item_id=c.document_id) OR (t.kind='capture' AND t.item_id=c.id) WHERE c.id=NEW.capture_id)"),
                ("page_text","EXISTS(SELECT 1 FROM files f JOIN captures c ON c.id=f.capture_id JOIN trash t ON (t.kind='document' AND t.item_id=c.document_id) OR (t.kind='capture' AND t.item_id=c.id) WHERE f.id=NEW.file_id)"),
                ("document_links","EXISTS(SELECT 1 FROM trash t WHERE t.kind='document' AND t.item_id IN (NEW.source_id,NEW.target_id))")
            ] {
                let name=format!("ponte_parent_active_{table}_{}",operation.to_lowercase());
                let sql = format!("CREATE TRIGGER {name} BEFORE {operation} ON {table} WHEN {condition} BEGIN SELECT RAISE(ABORT,'Item ou documento na lixeira; restaure antes de editar.'); END;");
                guards.push((name, sql));
            }
        }
        for (table, kind) in [("drafts", "draft"), ("analyses", "analysis")] {
            let name = format!("ponte_refs_cleanup_{table}");
            let sql = format!("CREATE TRIGGER {name} AFTER DELETE ON {table} BEGIN DELETE FROM capture_refs WHERE owner_kind='{kind}' AND owner_id=OLD.id; END;");
            guards.push((name, sql));
        }
        // Schema 22: the triggers that give every new row its identity and
        // keep the pointers of the documents.
        guards.extend(crate::idents::triggers());
        guards
    }

    /// Imports a page captured by the extension. A new document or new content
    /// is stored as a version; identical content stores nothing. The first
    /// import of a document also creates its triage task, its automatic
    /// atendimento and its juntada links. Idempotent by `request_id`; on a
    /// client computer it is sent to the main one.
    pub fn import_capture(&mut self, capture: &Capture) -> Result<ImportReceipt> {
        self.import_capture_to(capture, None)
    }

    /// [`Store::import_capture`] of a numbered manual edit written to the
    /// record `target` names (adendo §9): sent, queued and applied with it.
    pub(crate) fn import_capture_to(
        &mut self,
        capture: &Capture,
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<ImportReceipt> {
        if let Some(cfg) = self.client_config()? {
            match self.remote_mutate_to(
                &cfg,
                crate::intranet::IntranetMutation::ImportCapture {
                    capture: capture.clone(), claim: None
                },
                target,
            )? {
                crate::intranet::MutationReply::Receipt(r) => return Ok(r),
                _ => anyhow::bail!("O computador principal respondeu de forma inesperada ao importar o documento. Tente de novo."),
            }
        }
        self.import_capture_with_files(capture, &[], target)
    }
    pub(crate) fn import_capture_with_files(
        &mut self,
        capture: &Capture,
        files: &[crate::files::PreparedFile],
        target: Option<&crate::idrefs::ManualTarget>,
    ) -> Result<ImportReceipt> {
        self.import_capture_core(capture, files, None, target, false, None)
            .map(|(receipt, _)| receipt)
    }

    /// [`Store::import_capture_with_files`], and with `extras` the attachments
    /// of the record (and, in shared-folder mode, the queued copies of the
    /// changes) written in the very same transaction: all of it is in the
    /// library or none of it. Also answers how many attachments were stored.
    ///
    /// A numbered manual edit with a `target` is written only to the record
    /// the target names, bound inside this transaction (adendo §9 rule 1):
    /// a live manual record, whose own number the version takes; otherwise
    /// it is refused ([`crate::idrefs::TARGET_GONE`]).
    ///
    /// `claim` is the number asked for a creation without one (F4b); it is
    /// no part of the record.
    pub(crate) fn import_capture_core(
        &mut self,
        capture: &Capture,
        files: &[crate::files::PreparedFile],
        extras: Option<&ImportExtras<'_>>,
        target: Option<&crate::idrefs::ManualTarget>,
        replayed_creation: bool,
        claim: Option<&str>,
    ) -> Result<(ImportReceipt, usize)> {
        capture.validate()?;
        let queued_capture = capture;
        let actor = self.active_actor();
        let request_key = uuid::Uuid::parse_str(&capture.request_id)?
            .hyphenated()
            .to_string();
        let seen = now();
        #[cfg(any(test, feature = "test-support"))]
        if let Some(hook) = crate::idents::hooks::BEFORE_IMPORT_TX.with(|h| h.borrow_mut().take()) {
            hook(&self.conn);
        }
        let tx = crate::storage::write_tx(&self.conn)?;
        if let Some(frame) = &self.expected_frame {
            if target.is_none() && capture.is_numbered_manual() {
                ensure!(frame.holds(&tx)?, crate::renumber::FRAME_MOVED);
            }
        }
        // Queued inside this transaction (shared-folder mode): the queue
        // entries carry the identities of the rows it inserts. A rollback
        // closes the log again.
        if extras.is_some_and(|e| e.queue_actor.is_some()) {
            crate::idents::start_log(&tx)?;
        }
        // A manual record created without a number (connected computer, or
        // first creation here) gets the next one now, inside the transaction.
        let pending_manual = capture.is_pending_manual();
        let bound = match target.filter(|_| capture.is_manual() && !pending_manual) {
            Some(target) => {
                let Some(row) = target.bind(&tx)? else {
                    // Apagado de vez, quando a marca o diz (F4c).
                    let key = match &target.target.proof {
                        crate::idrefs::Proof::Ident(ident) => Some(ident.as_str()),
                        _ => None,
                    };
                    anyhow::bail!(crate::purge_marks::refusal(&tx, key, replayed_creation)?);
                };
                crate::trash::require_active_document(&tx, row)?;
                let number = manual_number_of(&tx, row)?.context(crate::idrefs::TARGET_GONE)?;
                Some((row, number))
            }
            None => None,
        };
        let assigned;
        let capture: &Capture = if pending_manual {
            ensure!(
                files.is_empty(),
                "Registro manual não leva PDFs importados."
            );
            assigned = with_manual_number(
                capture,
                &next_manual_number_in(
                    &tx,
                    crate::model::manual_prefix_for(capture),
                    None,
                    claim,
                    &self.number_reserve,
                )?,
            );
            &assigned
        } else if let Some((_, number)) = &bound {
            // The number the record has now, read from it.
            assigned = with_manual_number(capture, number);
            &assigned
        } else {
            capture
        };
        let identity_hash = identity_hash(capture);
        let content_hash = content_hash(capture)?;
        let payload = encode(capture)?;
        // An e-mail is looked up by all its keys, in this same transaction
        // (F5a): proved by its digest, the record there prevails; without
        // proof it is a question, never a join.
        let mail = if pending_manual {
            crate::mail::find_record(&tx, queued_capture)?
        } else {
            crate::mail::Found::Nothing
        };
        let same_mail = match mail {
            crate::mail::Found::Same { document, capture } => Some((document, capture)),
            crate::mail::Found::Question(candidate) => {
                // Replayed, it is asked even with the candidate in the
                // Lixeira: the card then keeps the files with it.
                if !replayed_creation {
                    crate::trash::require_active_capture(&tx, candidate.capture)?;
                }
                anyhow::bail!("{}", candidate.reason);
            }
            crate::mail::Found::Nothing => None,
        };
        let proven = same_mail.is_some();
        let prior: Option<(i64, i64, Vec<u8>, Vec<u8>)> = match same_mail {
            Some((document, capture)) => Some((document, capture, Vec::new(), Vec::new())),
            None => tx.query_row(
                "SELECT r.document_id,r.capture_id,d.identity_hash,c.content_hash FROM requests r
                 JOIN documents d ON d.id=r.document_id JOIN captures c ON c.id=r.capture_id WHERE r.request_id=?1",
                [&request_key], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            ).optional()?,
        };
        if let Some((document_id, capture_id, old_identity, old_content)) = prior {
            // Compare the original creation while holding the same write lock
            // as the request lookup, including on a connected principal.
            if replayed_creation && pending_manual && !proven {
                ensure!(
                    creation_here(&tx, queued_capture)? != CreationHere::Other,
                    REQUEST_OF_ANOTHER_RECORD
                );
            }
            // The request is on another record: refused, never answered as
            // a repeat (adendo §9 rule 2).
            ensure!(
                bound.as_ref().is_none_or(|(row, _)| *row == document_id),
                "Este identificador de importação já foi usado em outro registro; a edição não foi gravada."
            );
            // A replayed manual creation was numbered on its first arrival;
            // the stored copy is the one that counts.
            ensure!(
                pending_manual || (old_identity == identity_hash && old_content == content_hash),
                "Este identificador de importação já foi usado em outra importação."
            );
            crate::trash::require_active_capture(&tx, capture_id)?;
            let receipt = ImportReceipt {
                request_id: capture.request_id.clone(),
                document_id,
                capture_id,
                duplicate: true,
                outcome: Some(ImportOutcome::Confirmed),
                existing_captured_at: None,
                previous_version: false,
            };
            // A retry: if this import has its receipt nothing is added; a
            // record an older version left with no file at all gets them once.
            let added = finish_import_extras(
                &tx,
                extras,
                queued_capture,
                &actor,
                &receipt,
                &request_key,
                false,
            )?;
            close_import_log(&tx, extras)?;
            tx.commit()?;
            return Ok((receipt, added));
        }
        let mut new_document = false;
        let document_id: i64 = match tx
            .query_row(
                "SELECT id FROM documents WHERE identity_hash=?1",
                [&identity_hash],
                |row| row.get(0),
            )
            .optional()?
        {
            Some(id) => id,
            None => {
                ensure!(bound.is_none(), crate::idrefs::TARGET_GONE);
                tx.execute(
                    "INSERT INTO documents(identity_hash,last_seen_at) VALUES(?1,?2)",
                    params![identity_hash, seen],
                )?;
                new_document = true;
                tx.last_insert_rowid()
            }
        };
        // Its number selects the bound record itself.
        ensure!(
            bound.as_ref().is_none_or(|(row, _)| *row == document_id),
            crate::idrefs::TARGET_GONE
        );
        crate::trash::require_active_document(&tx, document_id)?;
        let existing: Option<(i64, String)> = tx
            .query_row(
                "SELECT id,created_at FROM captures WHERE document_id=?1 AND content_hash=?2",
                params![document_id, content_hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, _)) = &existing {
            crate::trash::require_active_capture(&tx, *id)?;
        }
        let latest: Option<i64> = tx
            .query_row(
                "SELECT latest_capture_id FROM documents WHERE id=?1",
                [document_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some((capture_id, created_at)) = &existing {
            if latest == Some(*capture_id) {
                // The page shows exactly what is already current: nothing to
                // store, not even the request. The person is warned instead.
                let receipt = ImportReceipt {
                    request_id: capture.request_id.clone(),
                    document_id,
                    capture_id: *capture_id,
                    duplicate: true,
                    outcome: Some(ImportOutcome::Unchanged),
                    existing_captured_at: Some(created_at.clone()),
                    previous_version: false,
                };
                let added = finish_import_extras(
                    &tx,
                    extras,
                    queued_capture,
                    &actor,
                    &receipt,
                    &request_key,
                    false,
                )?;
                close_import_log(&tx, extras)?;
                tx.commit()?;
                return Ok((receipt, added));
            }
        }
        // Identical to an older version: that version becomes current again,
        // without storing anything new.
        let duplicate = existing.is_some();
        let capture_id = match &existing {
            Some((id, _)) => *id,
            None => {
                // Stored after the current version (a clock behind, or the
                // same millisecond): the order of versions places a new
                // version captured at the same moment after it, everywhere.
                let current: Option<String> = match latest {
                    Some(current) => Some(tx.query_row(
                        "SELECT created_at FROM captures WHERE id=?1",
                        [current],
                        |r| r.get(0),
                    )?),
                    None => None,
                };
                let stored = moment_after(current.as_deref());
                tx.execute("INSERT INTO captures(document_id,content_hash,payload,created_at) VALUES(?1,?2,?3,?4)", params![document_id, content_hash, payload, stored])?;
                let id = tx.last_insert_rowid();
                // The mark rises with every number given (F4b).
                raise_manual_number(&tx, &capture.document_number)?;
                id
            }
        };
        // The current version follows the document's own time, not the order
        // in which the versions reached this library: a version captured
        // before the current one (an import replayed late by a
        // synchronization) is kept in the history and the current one stays.
        // At an equal moment of capture the one order of versions (adendo
        // §8) decides by the moment stored, and a new version was stored
        // after the current one: it becomes current, as an identical older
        // version brought back does.
        let becomes_current = match latest {
            Some(current) if current != capture_id => {
                !capture_order(&tx, current)?.is_after(&CaptureOrder::of(capture))
            }
            _ => true,
        };
        if becomes_current {
            tx.execute(
                "UPDATE documents SET latest_capture_id=?1,last_seen_at=?2 WHERE id=?3",
                params![capture_id, seen, document_id],
            )?;
        } else {
            tx.execute(
                "UPDATE documents SET last_seen_at=?1 WHERE id=?2",
                params![seen, document_id],
            )?;
        }
        tx.execute(
            "INSERT INTO requests(request_id,document_id,capture_id) VALUES(?1,?2,?3)",
            params![request_key, document_id, capture_id],
        )?;
        if pending_manual {
            crate::mail::register_aliases(&tx, queued_capture, document_id, capture_id)?;
        }
        crate::tasks::ensure_document_task(&tx, document_id)?;
        if !duplicate {
            crate::files::save_files(&tx, capture_id, files)?;
            crate::intranet::record_mutation(
                &tx,
                &actor,
                "document",
                document_id,
                None,
                "import_capture",
                Some(document_id),
                &format!(
                    "Importou {} (captura #{capture_id})",
                    capture.document_number
                ),
            )?;
        }
        let receipt = ImportReceipt {
            request_id: capture.request_id.clone(),
            document_id,
            capture_id,
            duplicate,
            outcome: Some(if duplicate {
                ImportOutcome::Unchanged
            } else {
                ImportOutcome::Imported
            }),
            existing_captured_at: existing.map(|(_, created_at)| created_at),
            previous_version: duplicate && becomes_current,
        };
        let added = finish_import_extras(
            &tx,
            extras,
            queued_capture,
            &actor,
            &receipt,
            &request_key,
            new_document,
        )?;
        close_import_log(&tx, extras)?;
        tx.commit()
            .context("Não foi possível concluir a importação; tente de novo.")?;
        // The capture is already committed; a failure here must not undo the
        // import. The next open/import retries the idempotent reconciliation.
        let _ = self.link_juntadas();
        // First arrival of a SIGADOC document: its passage through the
        // cabinet is recorded in Atendimentos (when the person wants that).
        // Runs on whichever computer holds the library, never queued on
        // its own: a replay of the import recreates it deterministically.
        if new_document && !duplicate && !capture.is_manual() {
            let outcome = self.attendance_for_import(document_id, capture);
            self.note_auto_attendance(document_id, &capture.document_number, outcome);
        }
        Ok((receipt, added))
    }

    /// The document that holds a manual number in this library (trashed
    /// ones included), by the number alone.
    pub(crate) fn document_id_by_number(&self, number: &str) -> Result<Option<i64>> {
        doc_by_number(&self.conn, number)
    }

    /// The number of a document as its latest version tells it (trashed
    /// ones included).
    pub(crate) fn document_number_by_id(&self, id: i64) -> Result<Option<String>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        match blob {
            Some(blob) => Ok(Some(decode::<Capture>(&blob)?.document_number)),
            None => Ok(None),
        }
    }

    /// Os números apagados de vez que a busca encontra (F4c).
    pub fn purged_numbers(&self, query: &str) -> Result<Vec<String>> {
        crate::purge_marks::numbers(&self.conn, query)
    }

    /// Active documents matching `query` (empty: all), memoized per query
    /// until the library changes.
    pub fn list_documents(&self, query: &str) -> Result<Vec<DocumentSummary>> {
        self.cached(&format!("documents\u{1}{query}"), || {
            self.list_documents_uncached(query)
        })
    }
    fn list_documents_uncached(&self, query: &str) -> Result<Vec<DocumentSummary>> {
        ensure!(query.len() <= 8192, "Busca grande demais.");
        let terms = tokens(query);
        let mut out = Vec::new();
        let mut details = self
            .document_ids()?
            .into_iter()
            .map(|id| self.load_document(id))
            .collect::<Result<Vec<_>>>()?;
        // Juntada relations are computed over the whole active library so that
        // a search or filter never changes a parent's count of joined pieces.
        let by_number: BTreeMap<String, i64> = details
            .iter()
            .map(|d| {
                (
                    d.summary.document_number.trim().to_uppercase(),
                    d.summary.id,
                )
            })
            .collect();
        let mut children = BTreeMap::<i64, usize>::new();
        for detail in &mut details {
            let summary = &mut detail.summary;
            summary.joined_to_id = summary
                .joined_to_number
                .as_ref()
                .and_then(|number| by_number.get(number).copied())
                .filter(|parent| *parent != summary.id);
            if let Some(parent) = summary.joined_to_id {
                *children.entry(parent).or_default() += 1;
            }
        }
        // The numbers a record had before the shared copy renumbered it are
        // found here too (a local convenience, not part of the record).
        let old_numbers = if terms.is_empty() {
            BTreeMap::new()
        } else {
            self.old_numbers_by_document().unwrap_or_default()
        };
        for mut detail in details {
            detail.summary.joined_children_count =
                children.get(&detail.summary.id).copied().unwrap_or(0);
            if terms.is_empty() || {
                let mut text = search_text(&detail);
                for number in old_numbers.get(&detail.summary.id).into_iter().flatten() {
                    text.push(' ');
                    text.push_str(number);
                }
                let searchable = normalize(&text);
                let mut matched = terms
                    .iter()
                    .map(|term| searchable.contains(term))
                    .collect::<Vec<_>>();
                if !matched.iter().all(|value| *value) {
                    for file in self.list_files(detail.summary.latest_capture_id)? {
                        for (_, page) in self.page_texts_for_file(file.id)? {
                            let text = normalize(&page.text);
                            for (index, term) in terms.iter().enumerate() {
                                matched[index] |= text.contains(term);
                            }
                        }
                        if matched.iter().all(|value| *value) {
                            break;
                        }
                    }
                }
                matched.iter().all(|value| *value)
            } {
                out.push(detail.summary);
            }
        }
        Ok(out)
    }

    /// The text of the current note of document `id` (empty without one).
    pub(crate) fn current_note_text(&self, id: i64) -> Result<String> {
        Ok(self
            .conn
            .query_row(&current_note_query(&self.conn)?, [id], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
            .map(|bytes| decode(&bytes))
            .transpose()?
            .unwrap_or_default())
    }

    pub fn load_document(&self, id: i64) -> Result<DocumentDetail> {
        crate::trash::require_active_document(&self.conn, id)?;
        let (latest_capture_id, last_seen_at, blob): (i64, String, Vec<u8>) = self.conn.query_row(
            "SELECT d.latest_capture_id,d.last_seen_at,c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id AND c.document_id=d.id WHERE d.id=?1",
            [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        ).optional()?.context("Documento não encontrado.")?;
        let capture: Capture = decode(&blob)?;
        let note: String = self
            .conn
            .query_row(&current_note_query(&self.conn)?, [id], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
            .map(|bytes| decode(&bytes))
            .transpose()?
            .unwrap_or_default();
        let analysis: Option<Analysis> = current_analysis(&self.conn, id, latest_capture_id)?;
        let mut stmt = self.conn.prepare("SELECT id,capture_id,payload,created_at FROM drafts WHERE document_id=?1 ORDER BY id DESC")?;
        let rows = stmt.query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut drafts = Vec::new();
        for row in rows {
            let (draft_id, capture_id, bytes, created_at) = row?;
            let payload: DraftPayload = decode(&bytes)?;
            drafts.push(DraftVersion {
                id: draft_id,
                kind: payload.kind,
                body: payload.body,
                capture_id,
                created_at,
                stale: capture_id != latest_capture_id || self.sources_stale(&payload.materials),
                materials: payload.materials,
                provenance: payload.provenance,
            });
        }
        let work_context = self.load_work_context(id)?;
        let juntada = crate::dossier::detect_juntada(&capture);
        let joined_to_number = juntada
            .as_ref()
            .and_then(|j| j.parent_document_number.clone());
        let joined_to_id = match &joined_to_number {
            Some(number) => self.active_document_by_number(number)?.filter(|p| *p != id),
            None => None,
        };
        let summary = DocumentSummary {
            is_joined: juntada.is_some(),
            joined_to_number,
            joined_to_id,
            // Requires the whole library; filled by list_documents/joined_children.
            joined_children_count: 0,
            manual: capture.is_manual(),
            provisional: capture.is_manual()
                && self
                    .provisional_documents()
                    .map(|waiting| waiting.contains(&id))
                    .unwrap_or(false),
            categories: self.known_categories_of(&work_context.categories)?,
            email: capture.is_manual()
                && capture.metadata.get("manual_kind").map(String::as_str) == Some("email"),
            email_from: capture
                .metadata
                .get("mail_from")
                .cloned()
                .unwrap_or_default(),
            whatsapp: capture.is_manual()
                && capture.metadata.get("manual_kind").map(String::as_str) == Some("whatsapp"),
            whatsapp_chat: capture.metadata.get("wa_chat").cloned().unwrap_or_default(),
            added_at: self
                .conn
                .query_row(
                    "SELECT min(created_at) FROM captures WHERE document_id=?1",
                    [id],
                    |r| r.get::<_, Option<String>>(0),
                )?
                .unwrap_or_default(),
            id,
            document_number: capture.document_number.clone(),
            title: capture.title.clone(),
            last_seen_at,
            latest_capture_id,
            subjects: if !work_context.subjects.trim().is_empty() {
                work_context
                    .subjects
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            } else {
                analysis
                    .as_ref()
                    .map(|a| a.subjects.clone())
                    .unwrap_or_default()
            },
            priority: if !work_context.priority.is_empty() {
                work_context.priority.clone()
            } else {
                analysis
                    .as_ref()
                    .map(|a| a.priority.clone())
                    .unwrap_or_else(|| "não classificada".into())
            },
            analysis_stale: analysis.as_ref().is_some_and(|a| {
                a.capture_id != latest_capture_id
                    || self.sources_stale(&a.materials)
                    || work_context.analysis_text(&note) != a.human_context
            }),
        };
        Ok(DocumentDetail {
            summary,
            capture,
            note,
            drafts,
            analysis,
            work_context,
        })
    }

    pub fn save_note(&mut self, id: i64, note: &str) -> Result<()> {
        self.save_note_checked(id, note, None)
    }

    pub fn save_note_checked(
        &mut self,
        id: i64,
        note: &str,
        expected_version: Option<i64>,
    ) -> Result<()> {
        ensure!(note.len() <= MAX_HUMAN_BYTES, "A nota passa de 500 KB.");
        if let Some(cfg) = self.client_config()? {
            self.remote_mutate(
                &cfg,
                crate::intranet::IntranetMutation::SaveNote {
                    document_id: id,
                    note: note.to_owned(),
                    expected_version,
                },
            )?;
            return Ok(());
        }
        let actor = self.active_actor();
        let payload = encode(&note)?;
        let tx = crate::storage::write_tx(&self.conn)?;
        require_document(&tx, id)?;
        crate::intranet::record_mutation(
            &tx,
            &actor,
            "note",
            id,
            expected_version,
            "save_note",
            Some(id),
            &format!("Atualizou notas do documento #{id}"),
        )?;
        // Never before the current note (a clock behind another computer's):
        // the note saved is the current one, here and wherever its moment
        // travels (the order of versions starts by it).
        let current: Option<String> = tx
            .query_row(
                &format!(
                    "SELECT n.created_at FROM notes n WHERE n.document_id=?1 ORDER BY {} LIMIT 1",
                    crate::idents::version_order(
                        "note",
                        "n",
                        "created_at",
                        crate::idents::has_idents(&tx)?
                    )
                ),
                [id],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO notes(document_id,payload,created_at) VALUES(?1,?2,?3)",
            params![id, payload, moment_after(current.as_deref())],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn save_draft(&mut self, id: i64, capture_id: i64, kind: &str, body: &str) -> Result<i64> {
        self.save_draft_with_sources(id, capture_id, kind, body, &[])
    }
    pub fn save_draft_with_sources(
        &mut self,
        id: i64,
        capture_id: i64,
        kind: &str,
        body: &str,
        materials: &[crate::evidence::Source],
    ) -> Result<i64> {
        self.save_draft_full(id, capture_id, kind, body, materials, None)
    }

    /// Saves a draft version with where it came from (`provenance`: the
    /// generation record, template version and request). On a client
    /// computer it goes to the main one.
    pub fn save_draft_full(
        &mut self,
        id: i64,
        capture_id: i64,
        kind: &str,
        body: &str,
        materials: &[crate::evidence::Source],
        provenance: Option<&crate::model::DraftProvenance>,
    ) -> Result<i64> {
        // A source already retired with the number 0 (stored by an earlier
        // build) takes the numbers of the record: `validate` refuses 0
        // (review R1). The one shape of a retired source has live numbers.
        let mut materials = materials.to_vec();
        crate::evidence::inert_retired(&mut materials, id, capture_id);
        let materials = &materials[..];
        crate::evidence::validate(materials, &[])?;
        ensure!(valid_kind(kind), "Tipo de minuta inválido.");
        if let Some(provenance) = provenance {
            crate::work_templates::validate_provenance(provenance)?;
        }
        ensure!(
            !body.trim().is_empty() && body.len() <= MAX_HUMAN_BYTES,
            "A minuta está vazia ou passa de 500 KB."
        );
        if let Some(cfg) = self.client_config()? {
            match self.remote_mutate(
                &cfg,
                crate::intranet::IntranetMutation::SaveDraft {
                    document_id: id,
                    capture_id,
                    kind: kind.to_owned(),
                    body: body.to_owned(),
                    materials: materials.to_vec(),
                    provenance: provenance.cloned(),
                },
            )? {
                crate::intranet::MutationReply::Id(draft_id) => return Ok(draft_id),
                _ => anyhow::bail!("O computador principal respondeu de forma inesperada ao salvar a minuta. Tente de novo."),
            }
        }
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        // The sources a draft keeps are those it was made from, and a new
        // version carries the same list: one whose attachment was purged
        // becomes its retired key, in this transaction (a change sent or
        // queued does it where its proofs are taken; review F3.3/F3.4, F1
        // and R3). A dead name stored before this build is cleaned the same
        // way, whenever a version is saved over it.
        let mut materials = materials.to_vec();
        crate::evidence::retire_dead_sources(&tx, &mut materials, id, capture_id)?;
        let materials = &materials[..];
        let payload = encode(&DraftPayload {
            materials: materials.to_vec(),
            kind: kind.into(),
            body: body.into(),
            provenance: provenance.cloned(),
        })?;
        require_capture(&tx, id, capture_id)?;
        tx.execute(
            "INSERT INTO drafts(document_id,capture_id,payload,created_at) VALUES(?1,?2,?3,?4)",
            params![id, capture_id, payload, now()],
        )?;
        let draft_id = tx.last_insert_rowid();
        if let Some(generation) = provenance.and_then(|p| p.generation_uid.as_deref()) {
            crate::work_templates::link_generation(&tx, generation, id, draft_id)?;
        }
        crate::trash::register_refs(&tx, "draft", draft_id, id, capture_id, materials)?;
        crate::intranet::record_mutation(
            &tx,
            &actor,
            "draft",
            draft_id,
            None,
            "save_draft",
            Some(id),
            &format!("Salvou minuta ({kind}) versão #{draft_id}"),
        )?;
        tx.commit()?;
        Ok(draft_id)
    }

    /// What the checks of a draft read of a document, in one pass (the capture
    /// is decrypted once): the latest capture, what the person wrote and the
    /// verified facts (those the document itself writes) of the latest analysis when it is not stale (made on the
    /// latest capture, with sources and context unchanged).
    pub fn draft_materials(&self, document_id: i64) -> Result<DraftMaterials> {
        crate::trash::require_active_document(&self.conn, document_id)?;
        let (capture_id, blob): (i64, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT d.latest_capture_id,c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id AND c.document_id=d.id WHERE d.id=?1",
                [document_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("Documento não encontrado.")?;
        let capture: Capture = decode(&blob)?;
        let note: String = self
            .conn
            .query_row(&current_note_query(&self.conn)?, [document_id], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
            .map(|bytes| decode(&bytes))
            .transpose()?
            .unwrap_or_default();
        let work_context = self.load_work_context(document_id)?;
        let context = work_context.analysis_text(&note);
        let analysis: Option<Analysis> = current_analysis(&self.conn, document_id, capture_id)?;
        let facts = analysis
            .filter(|a| {
                a.capture_id == capture_id
                    && a.human_context == context
                    && !self.sources_stale(&a.materials)
            })
            .map(|a| {
                // Only what the document of this very draft writes: a fact
                // whose quote is in a source (another document, an attachment)
                // would leave under the consent given for this document.
                a.facts
                    .into_iter()
                    .filter(|f| {
                        f.checked.quote && f.checked.origin == crate::model::Origin::Document
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(DraftMaterials {
            capture_id,
            document_number: capture.document_number,
            capture_text: capture.text,
            context_values: crate::evidence::context_values(&context),
            facts,
        })
    }

    /// The verified facts the Redator is given: those of the latest analysis
    /// of the document, when it is not stale and was made on `capture_id`;
    /// none otherwise (or when the document cannot be read).
    pub fn verified_facts_for(&self, document_id: i64, capture_id: i64) -> Vec<Fact> {
        match self.draft_materials(document_id) {
            Ok(materials) if materials.capture_id == capture_id => materials.facts,
            _ => Vec::new(),
        }
    }

    /// The text of one capture of a document, when it is in this library.
    pub fn capture_text(&self, document_id: i64, capture_id: i64) -> Option<String> {
        let blob: Vec<u8> = self
            .conn
            .query_row(
                "SELECT payload FROM captures WHERE id=?1 AND document_id=?2",
                params![capture_id, document_id],
                |row| row.get(0),
            )
            .optional()
            .ok()??;
        decode::<Capture>(&blob).ok().map(|capture| capture.text)
    }

    /// Saves an analysis just made on this device (not one replayed from
    /// another device or sent by a client: those go to
    /// [`Store::save_analysis`] with the moment they carry).
    ///
    /// Never before the newest analysis of the same version (a clock behind
    /// the one that made it, here or on another device): the current
    /// analysis follows the moment each was made, and one made now but
    /// stamped before it would stay hidden behind it on every device. An
    /// equal moment would go to the identity, so it is stamped a
    /// millisecond after.
    pub fn save_new_analysis(&mut self, id: i64, analysis: &Analysis) -> Result<()> {
        let Ok(made) = chrono::DateTime::parse_from_rfc3339(analysis.created_at.trim()) else {
            return self.save_analysis(id, analysis);
        };
        let newest: Option<String> = self
            .conn
            .prepare("SELECT created_at FROM analyses WHERE document_id=?1 AND capture_id=?2")?
            .query_map(params![id, analysis.capture_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|at| crate::idents::analysis_micros(&at).map(|micros| (micros, at)))
            .max()
            .map(|(_, at)| at);
        let mut stamped = analysis.clone();
        stamped.created_at = moment_after_at(newest.as_deref(), made.with_timezone(&Utc));
        self.save_analysis(id, &stamped)
    }

    /// Saves an analysis. The program checks it again against the document
    /// first ([`crate::evidence::recheck_analysis`]) when the capture is at
    /// hand: a fact whose quote the document does not write, or a value its
    /// quote does not say, is saved cleared, never as "conferido".
    pub fn save_analysis(&mut self, id: i64, analysis: &Analysis) -> Result<()> {
        let mut rechecked = analysis.clone();
        // A source already retired with the number 0 (stored by an earlier
        // build) takes the numbers of the record: `validate` refuses 0
        // (review R1).
        crate::evidence::inert_retired(&mut rechecked.materials, id, analysis.capture_id);
        validate_analysis(&rechecked)?;
        crate::evidence::validate(&rechecked.materials, &rechecked.citations)?;
        if let Some(text) = self.capture_text(id, analysis.capture_id) {
            let context = rechecked.human_context.clone();
            crate::evidence::recheck_analysis(&mut rechecked, &text, &context);
            validate_analysis(&rechecked)?;
        }
        let analysis = &rechecked;
        if let Some(cfg) = self.client_config()? {
            if !analysis.facts.is_empty() || analysis.proposals.is_some() || analysis.run.is_some()
            {
                self.ensure_host_stores_proposals(&cfg)?;
            }
            self.remote_mutate(
                &cfg,
                crate::intranet::IntranetMutation::SaveAnalysis {
                    document_id: id,
                    analysis: analysis.clone(),
                },
            )?;
            return Ok(());
        }
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        // A source whose attachment was purged becomes its retired key,
        // jointly in the citations and facts, in this transaction (a change
        // sent or queued does it where its proofs are taken).
        let mut analysis = analysis.clone();
        crate::evidence::retire_dead_in_analysis(&tx, &mut analysis, id)?;
        let analysis = &analysis;
        let payload = encode(analysis)?;
        require_capture(&tx, id, analysis.capture_id)?;
        tx.execute(
            "INSERT INTO analyses(document_id,capture_id,payload,created_at) VALUES(?1,?2,?3,?4)",
            params![id, analysis.capture_id, payload, analysis.created_at],
        )?;
        let analysis_id = tx.last_insert_rowid();
        crate::trash::register_refs(
            &tx,
            "analysis",
            analysis_id,
            id,
            analysis.capture_id,
            &analysis.materials,
        )?;
        crate::intranet::record_mutation(
            &tx,
            &actor,
            "analysis",
            analysis_id,
            None,
            "save_analysis",
            Some(id),
            &format!("Registrou análise assistida no documento #{id}"),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a document and everything it holds for good, bypassing the
    /// trash (the interface uses `trash_item`). Goes through
    /// `record_mutation`; on a client computer it is sent to the main one.
    pub fn delete_document(&mut self, id: i64) -> Result<()> {
        if let Some(cfg) = self.client_config()? {
            self.remote_mutate(
                &cfg,
                crate::intranet::IntranetMutation::DeleteDocument { id },
            )?;
            return Ok(());
        }
        let actor = self.active_actor();
        let tx = crate::storage::write_tx(&self.conn)?;
        // What was kept of the conferences of its drafts goes with it.
        tx.execute(
            "DELETE FROM draft_conferences WHERE document_identity IN (SELECT hex(identity_hash) FROM documents WHERE id=?1)",
            [id],
        )?;
        let tasks: i64 = tx.query_row(
            "SELECT count(*) FROM tasks WHERE document_id=?1",
            [id],
            |r| r.get(0),
        )?;
        crate::purge_marks::record(&tx, &actor, "document", id)?;
        ensure!(
            tx.execute("DELETE FROM documents WHERE id=?1", [id])? == 1,
            "Documento não encontrado."
        );
        // Its tasks went with it: no atendimento keeps their numbers (no
        // scan when it had none).
        if tasks > 0 {
            crate::saiop::prune_dead_task_ids(&tx)?;
        }
        crate::intranet::record_mutation(
            &tx,
            &actor,
            "document",
            id,
            None,
            "delete_document",
            Some(id),
            &format!("Removeu documento #{id}"),
        )?;
        crate::intranet::forget_orphan_versions(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn backup(&self, path: &Path) -> Result<()> {
        ensure!(
            !path.exists(),
            "Já existe um arquivo neste destino; escolha outro nome."
        );
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .context("Não foi possível criar a pasta da cópia de segurança.")?;
        }
        // SQLite's online backup includes committed WAL pages as a consistent snapshot.
        self.conn
            .backup("main", path, rusqlite::backup::NO_PROGRESS)
            .context("Não foi possível criar uma cópia de segurança consistente.")?;
        Ok(())
    }

    /// Documents whose text resembles document `id`, memoized until the
    /// library changes.
    pub fn similar_documents(&self, id: i64, limit: usize) -> Result<Vec<DocumentSummary>> {
        self.cached(&format!("similar\u{1}{id}\u{1}{limit}"), || {
            self.similar_documents_uncached(id, limit)
        })
    }
    fn similar_documents_uncached(&self, id: i64, limit: usize) -> Result<Vec<DocumentSummary>> {
        let target = self.load_document(id)?;
        if limit == 0 {
            return Ok(vec![]);
        }
        let mut documents = vec![target];
        for other in self
            .document_ids()?
            .into_iter()
            .filter(|other| *other != id)
        {
            documents.push(self.load_document(other)?);
        }
        let term_sets: Vec<BTreeMap<String, usize>> = documents
            .iter()
            .map(|d| lexical_terms(&similarity_text(d)))
            .collect();
        let mut frequency = BTreeMap::<String, usize>::new();
        for terms in &term_sets {
            for term in terms.keys() {
                *frequency.entry(term.clone()).or_default() += 1;
            }
        }
        let vectors: Vec<BTreeMap<String, f64>> = term_sets
            .iter()
            .map(|terms| {
                terms
                    .iter()
                    .map(|(word, count)| {
                        let idf = 1.0
                            + ((documents.len() as f64 + 1.0)
                                / (*frequency.get(word).unwrap_or(&1) as f64 + 1.0))
                                .ln();
                        (word.clone(), (1.0 + (*count as f64).ln()) * idf)
                    })
                    .collect()
            })
            .collect();
        let norm = |v: &BTreeMap<String, f64>| v.values().map(|x| x * x).sum::<f64>().sqrt();
        let target_norm = norm(&vectors[0]);
        if target_norm == 0.0 {
            return Ok(vec![]);
        }
        let mut scored = Vec::new();
        for index in 1..documents.len() {
            let dot = vectors[0]
                .iter()
                .map(|(word, value)| value * vectors[index].get(word).unwrap_or(&0.0))
                .sum::<f64>();
            let denominator = target_norm * norm(&vectors[index]);
            if dot > 0.0 && denominator > 0.0 {
                scored.push((dot / denominator, index));
            }
        }
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| documents[a.1].summary.id.cmp(&documents[b.1].summary.id))
        });
        Ok(scored
            .into_iter()
            .take(limit.min(50))
            .map(|(_, index)| documents[index].summary.clone())
            .collect())
    }

    /// Number of saves queued for the host since the last call.
    pub fn take_offline_queued(&mut self) -> usize {
        std::mem::take(&mut self.offline_queued)
    }

    /// What the last conclusion cascaded to joined documents, if anything.
    pub fn take_cascade_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.cascade_notes)
    }

    /// Latest result of the background synchronization. An unreachable host
    /// is remembered for a few seconds, so the next save is queued at once.
    pub fn note_host_reachability(&mut self, reachable: bool) {
        self.host_unreachable_until =
            (!reachable).then(|| std::time::Instant::now() + std::time::Duration::from_secs(12));
    }

    pub(crate) fn host_known_unreachable(&self) -> bool {
        self.host_unreachable_until
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// For the extension: the active document imported under this official
    /// number, with the time of its latest version. One indexed read; nothing
    /// is opened. Records typed in the Ponte are never answered for.
    pub fn imported_document_by_number(&self, number: &str) -> Result<Option<(i64, String)>> {
        if crate::model::is_manual_number(number) {
            return Ok(None);
        }
        let hash = identity_hash_for_number(number);
        Ok(self
            .conn
            .query_row(
                "SELECT d.id,d.last_seen_at FROM documents d WHERE d.identity_hash=?1 AND d.latest_capture_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM trash t WHERE t.kind='document' AND t.item_id=d.id)",
                [hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Whether this local id is a document of the library, out of the Lixeira.
    pub fn is_active_document(&self, id: i64) -> bool {
        require_document(&self.conn, id).is_ok()
    }

    /// Active (not trashed) local document with this official number.
    pub(crate) fn active_document_by_number(&self, number: &str) -> Result<Option<i64>> {
        let hash = identity_hash_for_number(number);
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT d.id FROM documents d WHERE d.identity_hash=?1 AND d.latest_capture_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM trash t WHERE t.kind='document' AND t.item_id=d.id)",
                [hash],
                |row| row.get(0),
            )
            .optional()?;
        Ok(id)
    }

    /// The document with this number as the library compares numbers (no
    /// spaces, upper case), with whether it is in the Lixeira. One indexed
    /// read on the unique identity; nothing is decoded. `None`: no such
    /// document, not even in the Lixeira.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub(crate) fn document_by_number_any(&self, number: &str) -> Result<Option<(i64, bool)>> {
        let hash = identity_hash_for_number(number);
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT d.id FROM documents d WHERE d.identity_hash=?1 AND d.latest_capture_id IS NOT NULL",
                [hash],
                |row| row.get(0),
            )
            .optional()?;
        match id {
            Some(id) => Ok(Some((
                id,
                crate::trash::contains(&self.conn, crate::trash::Kind::Document, id)?,
            ))),
            None => Ok(None),
        }
    }

    pub(crate) fn document_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT d.id FROM documents d WHERE NOT EXISTS(SELECT 1 FROM trash t WHERE t.kind='document' AND t.item_id=d.id) ORDER BY d.last_seen_at DESC,d.id DESC")?;
        let ids = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(ids)
    }
}

/// Where a version stands in its document's own time: when it was captured
/// (`Capture::captured_at`, which travels with the version). Two versions
/// captured at the same moment, or one whose time cannot be read, are not
/// ordered by it: the order in which they arrived decides, as it always did.
pub(crate) struct CaptureOrder {
    at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl CaptureOrder {
    pub(crate) fn of(capture: &Capture) -> Self {
        Self {
            at: chrono::DateTime::parse_from_rfc3339(capture.captured_at.trim()).ok(),
        }
    }
    /// Captured strictly later than `other`.
    pub(crate) fn is_after(&self, other: &Self) -> bool {
        match (self.at, other.at) {
            (Some(a), Some(b)) => a > b,
            _ => false,
        }
    }
}

/// The [`CaptureOrder`] of a stored version.
pub(crate) fn capture_order(conn: &Connection, capture_id: i64) -> Result<CaptureOrder> {
    let blob: Vec<u8> = conn.query_row(
        "SELECT payload FROM captures WHERE id=?1",
        [capture_id],
        |r| r.get(0),
    )?;
    let capture: Capture = decode(&blob)?;
    Ok(CaptureOrder::of(&capture))
}

/// Of `candidates` (versions of one document), the newest by the one order
/// of versions (adendo §8): the time (the document's own moment, then the
/// moment the version was stored; both travel with it, and unreadable ones
/// come first), then the identity, then the number; `None` when there is
/// none.
pub(crate) fn newest_capture(conn: &Connection, candidates: &[i64]) -> Result<Option<i64>> {
    let mut keyed = Vec::with_capacity(candidates.len());
    for &id in candidates {
        keyed.push(version_key(conn, id)?);
    }
    Ok(keyed.into_iter().max().map(|(_, _, id)| id))
}

/// Where the version `capture` stands in the one order of versions: its
/// time, then its identity, then its number.
pub(crate) type VersionKey = (VersionTime, Option<String>, i64);

/// The time of a version: the moment it was captured, then the one it was
/// stored at (a version captured in the same second as another, as a
/// manual record edited twice, is placed by when it was stored, wherever
/// the two are; only an equal pair goes to the identity).
pub(crate) type VersionTime = (Option<chrono::DateTime<chrono::FixedOffset>>, Option<i64>);

fn version_time(conn: &Connection, capture: i64) -> Result<VersionTime> {
    let stored: String = conn.query_row(
        "SELECT created_at FROM captures WHERE id=?1",
        [capture],
        |r| r.get(0),
    )?;
    Ok((
        capture_order(conn, capture)?.at,
        crate::idents::analysis_micros(&stored),
    ))
}

pub(crate) fn version_key(conn: &Connection, capture: i64) -> Result<VersionKey> {
    Ok((
        version_time(conn, capture)?,
        crate::idents::ident_of(conn, "capture", capture)?,
        capture,
    ))
}

/// The statement that reads the payload of the current note of the
/// document `?1` (the order of [`crate::idents::version_order`]).
fn current_note_query(conn: &Connection) -> Result<String> {
    Ok(format!(
        "SELECT n.payload FROM notes n WHERE n.document_id=?1 ORDER BY {} LIMIT 1",
        crate::idents::version_order("note", "n", "created_at", crate::idents::has_idents(conn)?)
    ))
}

/// The current analysis of a document: of the analyses of its current
/// version, the one made last by its own time (`created_at`, the moment the
/// analysis was made, which travels with it), not the one that reached this
/// library last; ties by identity, then by number (adendo §8). Only when the
/// current version has none, the one made last of any version (shown as
/// made on another version).
fn current_analysis(
    conn: &Connection,
    document_id: i64,
    current_capture: i64,
) -> Result<Option<Analysis>> {
    Ok(current_analysis_row(conn, document_id, current_capture)?.map(|(_, analysis)| analysis))
}

/// [`current_analysis`] with its row number. The rows it chooses from and
/// the content it answers come from ONE statement: a change committed by
/// another connection meanwhile can never pair the choice with the content
/// of another row. The tests compare `current_pointer` with this read.
pub(crate) fn current_analysis_row(
    conn: &Connection,
    document_id: i64,
    current_capture: i64,
) -> Result<Option<(i64, Analysis)>> {
    let ident = crate::idents::ident_sql("analysis", "a.id", crate::idents::has_idents(conn)?);
    type Row = (i64, i64, String, Option<String>, Vec<u8>);
    let rows: Vec<Row> = conn
        .prepare(&format!(
            "SELECT a.id,a.capture_id,a.created_at,{ident},a.payload FROM analyses a WHERE a.document_id=?1"
        ))?
        .query_map([document_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    #[cfg(any(test, feature = "test-support"))]
    if let Some(pause) = crate::idents::hooks::AFTER_ANALYSIS_SELECT.with(|h| h.borrow_mut().take())
    {
        pause();
    }
    let of_current = rows
        .iter()
        .any(|(_, capture, _, _, _)| *capture == current_capture);
    rows.into_iter()
        .filter(|(_, capture, _, _, _)| !of_current || *capture == current_capture)
        // The order of the triggers of `current_pointer`, with the same
        // converter of the time.
        .max_by_key(|(id, _, at, ident, _)| {
            (crate::idents::analysis_micros(at), ident.clone(), *id)
        })
        .map(|(id, _, _, _, blob)| decode(&blob).map(|analysis| (id, analysis)))
        .transpose()
}

fn require_document(conn: &Connection, id: i64) -> Result<()> {
    ensure!(
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM documents WHERE id=?1)",
            [id],
            |row| row.get::<_, bool>(0)
        )?,
        "Documento não encontrado."
    );
    crate::trash::require_active_document(conn, id)?;
    Ok(())
}

fn require_capture(conn: &Connection, id: i64, capture_id: i64) -> Result<()> {
    ensure!(
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM captures WHERE document_id=?1 AND id=?2)",
            params![id, capture_id],
            |row| row.get::<_, bool>(0)
        )?,
        "A importação não pertence a este documento."
    );
    ensure!(
        crate::trash::require_active_capture(conn, capture_id)? == id,
        "A importação não pertence ao documento."
    );
    Ok(())
}

fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    seal(&serde_json::to_vec(value)?)
        .context("Não foi possível proteger o conteúdo para esta conta do Windows.")
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let plain = unseal(bytes).context(
        "Não foi possível abrir o conteúdo protegido; use a conta do Windows que o gravou.",
    )?;
    serde_json::from_slice(&plain)
        .context("O conteúdo protegido está danificado ou em formato incompatível.")
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Now, or a millisecond after `previous` (the moment of the current
/// version) when that is not before now: a version made here is always
/// strictly after the current one in the order of versions.
fn moment_after(previous: Option<&str>) -> String {
    moment_after_at(previous, Utc::now())
}

/// [`moment_after`] with the clock read as `now`. Now is taken at the
/// precision a moment is stored at (milliseconds) before it is compared:
/// a clock a fraction of a millisecond after the current version would
/// otherwise be stored as that very moment.
pub(crate) fn moment_after_at(previous: Option<&str>, now: chrono::DateTime<Utc>) -> String {
    let now = chrono::DateTime::<Utc>::from_timestamp_millis(now.timestamp_millis()).unwrap_or(now);
    match previous
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t.trim()).ok())
        .map(|t| t.with_timezone(&Utc))
    {
        Some(t) if t >= now => {
            (t + chrono::Duration::milliseconds(1)).to_rfc3339_opts(SecondsFormat::Millis, true)
        }
        _ => now.to_rfc3339_opts(SecondsFormat::Millis, true),
    }
}

fn identity_hash(capture: &Capture) -> Vec<u8> {
    identity_hash_for_number(&capture.document_number)
}

pub(crate) fn identity_hash_for_number(number: &str) -> Vec<u8> {
    let number = number.split_whitespace().collect::<String>().to_uppercase();
    // Manual records live under their own origin: the same digits in an
    // official number name a different document.
    let origin = if is_manual_number(&number) {
        "ponte://manual"
    } else {
        "https://www.sigadoc.mt.gov.br"
    };
    Sha256::digest(format!("{origin}\n{number}").as_bytes()).to_vec()
}

/// Next free `MANUAL-AAAA/NNNN` (or `EMAIL-…`, per `kind_prefix`) for this
/// year, looking at every document (trashed ones included, so a number is
/// never reused). Runs inside the import transaction, so two creations
/// cannot pick the same number.
/// What an import writes in its own transaction besides the record.
pub(crate) struct ImportExtras<'a> {
    /// The files of the record, in order.
    pub attachments: &'a [crate::attachments::AttachmentInput<'a>],
    /// Shared-folder mode: whose changes these are; the copies that wait for
    /// the next exchange are queued in the same transaction.
    pub queue_actor: Option<&'a str>,
    /// The phone's operation id (see [`record_operation`]), written in the
    /// same transaction as the record.
    pub operation: Option<&'a str>,
}

/// What a committed phone operation left (see [`record_operation`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationRecord {
    /// `create_record` or `attach`.
    pub kind: String,
    pub document_id: i64,
    /// The attachment an `attach` stored.
    pub attachment_id: Option<i64>,
    /// Its size in bytes.
    pub size: Option<i64>,
    /// `accepted`, `pending` (queued, waiting for an exchange), `refused`
    /// (its file kept in card `card_id`), or `recovered`/`discarded` after
    /// the person dealt with that card (F3.1b2).
    pub outcome: String,
    pub card_id: Option<i64>,
    /// The identity of the record the file was taken for.
    pub document_ident: Option<String>,
    /// Why the record could not take its file, in the card's own words
    /// (`None`: the record was not proved here).
    pub refusal_reason: Option<String>,
}

/// Writes the row of a phone operation: the idempotency key of one action of
/// the app (a share saved as a record, a file attached to a document). It is
/// written INSIDE the transaction of the action, so "the row is there" and
/// "the action was committed" are the same fact. A repeated id is refused by the
/// primary key (the whole transaction with it): callers look the id up first.
/// Local to this library: never queued, never sent to the team.
pub(crate) fn record_operation(
    conn: &rusqlite::Connection,
    operation_id: &str,
    kind: &str,
    document_id: i64,
    attachment_id: Option<i64>,
    size: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO phone_operations(operation_id,kind,document_id,attachment_id,size,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![operation_id, kind, document_id, attachment_id, size, now()],
    )?;
    crate::phoneops::recovered(conn, operation_id)
}

impl Store {
    /// What the operation `operation_id` committed, or `None` when it did not
    /// (unknown, empty, or never committed). Read only.
    pub fn operation_record(&self, operation_id: &str) -> Result<Option<OperationRecord>> {
        let id = operation_id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        // A library left at schema 21 has none of the F3.1b2 columns.
        let sql = if crate::phoneops::ready(&self.conn)? {
            "SELECT kind,document_id,attachment_id,size,outcome,card_id,document_ident,refusal_reason FROM phone_operations WHERE operation_id=?1"
        } else {
            "SELECT kind,document_id,attachment_id,size,'accepted',NULL,NULL,NULL FROM phone_operations WHERE operation_id=?1"
        };
        Ok(self
            .conn
            .query_row(sql, [id], |r| {
                Ok(OperationRecord {
                    kind: r.get(0)?,
                    document_id: r.get(1)?,
                    attachment_id: r.get(2)?,
                    size: r.get(3)?,
                    outcome: r.get(4)?,
                    card_id: r.get(5)?,
                    document_ident: r.get(6)?,
                    refusal_reason: r.get(7)?,
                })
            })
            .optional()?)
    }

    /// Forgets the operations older than `days` days (the app only asks about
    /// an operation after a process death, so a month is plenty), except the
    /// ones still waiting for an exchange or holding a refused file.
    pub fn prune_operations(&self, days: i64) -> Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(days))
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let sql = if crate::phoneops::ready(&self.conn)? {
            "DELETE FROM phone_operations WHERE created_at < ?1 AND outcome NOT IN ('pending','refused')"
        } else {
            "DELETE FROM phone_operations WHERE created_at < ?1"
        };
        Ok(self.conn.execute(sql, [cutoff])?)
    }

    /// The number (`MANUAL-2026/0003`) of the current version of a document
    /// that is not in the trash; `None` when there is no such document.
    pub(crate) fn live_document_number(
        conn: &rusqlite::Connection,
        document_id: i64,
    ) -> Result<Option<String>> {
        if crate::trash::require_active_document(conn, document_id).is_err() {
            return Ok(None);
        }
        let blob: Option<Vec<u8>> = conn
            .query_row(
                "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id AND c.document_id=d.id WHERE d.id=?1",
                [document_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(blob) = blob else {
            return Ok(None);
        };
        let capture: Capture = decode(&blob)?;
        Ok(Some(capture.document_number))
    }
}

/// The sorted SHA-256 digests of the files of an import: what its receipt keeps.
fn manifest_of(hashes: impl IntoIterator<Item = String>) -> String {
    let sorted: BTreeSet<String> = hashes.into_iter().collect();
    serde_json::to_string(&sorted).unwrap_or_else(|_| "[]".to_owned())
}

/// Whether the import with this request id was completed here (its receipt is
/// in the library, in the state "done"). The receipts are local: never sent to
/// the team. A receipt "in progress" (see [`ReceiptState`]) does not count.
pub(crate) fn import_receipt_exists(
    conn: &rusqlite::Connection,
    request_key: &str,
) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM import_receipts WHERE request_id=?1 AND state='done')",
        [request_key],
        |r| r.get(0),
    )?)
}

/// What the local receipt of an import says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReceiptState {
    /// Every file of the import is on the record.
    Completed,
    /// A connected computer started sending the files (one request each) and
    /// did not finish: the sorted digests of the files of that import.
    InProgress(BTreeSet<String>),
}

pub(crate) fn import_receipt_state(
    conn: &rusqlite::Connection,
    request_key: &str,
) -> Result<Option<ReceiptState>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT state,manifest FROM import_receipts WHERE request_id=?1",
            [request_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        None => None,
        Some((state, _)) if state != "in_progress" => Some(ReceiptState::Completed),
        Some((_, manifest)) => Some(ReceiptState::InProgress(serde_json::from_str::<
            BTreeSet<String>,
        >(&manifest)?)),
    })
}

/// Writes the receipt of an import that has begun but whose files are not all
/// on the record yet (state "in progress", with the manifest of the import),
/// before the first request to the main computer. Only when there is no
/// receipt: a completed one is never taken back.
pub(crate) fn write_import_receipt_in_progress(
    conn: &rusqlite::Connection,
    request_key: &str,
    hashes: impl IntoIterator<Item = String>,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO import_receipts(request_id,manifest,completed_at,state) VALUES(?1,?2,?3,'in_progress')",
        params![request_key, manifest_of(hashes), now()],
    )?;
    Ok(())
}

/// Removes the receipt of an import that never got to exist (only while it is
/// still "in progress").
pub(crate) fn remove_in_progress_import_receipt(
    conn: &rusqlite::Connection,
    request_key: &str,
) -> Result<()> {
    conn.execute(
        "DELETE FROM import_receipts WHERE request_id=?1 AND state='in_progress'",
        [request_key],
    )?;
    Ok(())
}

/// Closes the log of inserted rows that `import_capture_core` opened for a
/// change queued inside its transaction, right before that transaction
/// commits, on every way out (the import of a request that already has its
/// receipt included). A failure to close fails the import.
fn close_import_log(tx: &Connection, extras: Option<&ImportExtras<'_>>) -> Result<()> {
    if extras.is_some_and(|e| e.queue_actor.is_some()) {
        crate::idents::stop_log(tx)?;
    }
    Ok(())
}

/// Writes (or replaces) the receipt of an import: the request id and the sorted
/// digests of the files the record has because of it. Inside the transaction
/// that stored the record and its files, so that "completed" is never claimed
/// for an import that did not commit.
pub(crate) fn write_import_receipt(
    conn: &rusqlite::Connection,
    request_key: &str,
    hashes: impl IntoIterator<Item = String>,
) -> Result<()> {
    put_done_receipt(conn, request_key, &manifest_of(hashes))
}

/// The receipt of an e-mail, whose manifest says its version, names the
/// record (by identity) and lists the files of the MESSAGE, never those the
/// record happens to have. Written only once that record had every one of
/// them: one listed and no longer there was deleted for good, and does not
/// come back (F5b).
pub(crate) fn write_mail_receipt(
    conn: &rusqlite::Connection,
    request_key: &str,
    document: i64,
    files: impl IntoIterator<Item = String>,
) -> Result<()> {
    let manifest = serde_json::json!({
        "v": 2,
        "registro": crate::idents::ident_of(conn, "document", document)?,
        "anexos": files.into_iter().collect::<BTreeSet<_>>(),
    });
    put_done_receipt(conn, request_key, &manifest.to_string())
}

/// The files the record `document` had, by the receipt of an e-mail (see
/// [`write_mail_receipt`]); none without one, with a manifest of the old,
/// unversioned form, or with one about another record (this computer's own,
/// dropped when an exchange asked or joined, or one deleted since).
pub(crate) fn mail_receipt_files(
    conn: &rusqlite::Connection,
    request_key: &str,
    document: i64,
) -> Result<BTreeSet<String>> {
    let manifest: Option<String> = conn
        .query_row(
            "SELECT manifest FROM import_receipts WHERE request_id=?1 AND state='done'",
            [request_key],
            |r| r.get(0),
        )
        .optional()?;
    let manifest: serde_json::Value = match manifest {
        Some(text) => serde_json::from_str(&text)?,
        None => return Ok(BTreeSet::new()),
    };
    let ident = crate::idents::ident_of(conn, "document", document)?;
    let versioned = manifest.get("v").and_then(|v| v.as_i64()) == Some(2);
    let about_it = ident.is_some() && manifest["registro"].as_str() == ident.as_deref();
    if !(versioned && about_it) {
        return Ok(BTreeSet::new());
    }
    Ok(serde_json::from_value(manifest["anexos"].clone())?)
}

fn put_done_receipt(conn: &rusqlite::Connection, request_key: &str, manifest: &str) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO import_receipts(request_id,manifest,completed_at,state) VALUES(?1,?2,?3,'done')",
        params![request_key, manifest, now()],
    )?;
    Ok(())
}

/// The tail of an import, still inside its transaction: the files of the
/// record (in order, each with its own version and team-event entries, as
/// `add_attachment` writes them), then the queued copies of the changes in
/// shared-folder mode, then the receipt of the import.
///
/// The files are only added to a record this very import created (`fresh`) or,
/// for a record that was already there without a receipt (an older version
/// left it), when it has no attachment at all, not even in the trash: that is a
/// record whose files never arrived. A request id that has its receipt never
/// adds anything, whatever happened to the files afterwards (a request id can be
/// reused for other content, and a file the person purged must not come back).
fn finish_import_extras(
    tx: &rusqlite::Connection,
    extras: Option<&ImportExtras<'_>>,
    capture: &Capture,
    actor: &str,
    receipt: &ImportReceipt,
    request_key: &str,
    fresh: bool,
) -> Result<usize> {
    let Some(extras) = extras else {
        return Ok(0);
    };
    let step = |source: anyhow::Error| {
        anyhow::Error::new(crate::attachments::AttachmentStepFailed {
            completing: !fresh,
            source,
        })
    };
    if !fresh && import_receipt_exists(tx, request_key)? {
        return Ok(0);
    }
    let owner = crate::attachments::Owner::Document(receipt.document_id);
    let present = crate::attachments::hashes_including_trash(tx, owner).map_err(step)?;
    let to_add: &[crate::attachments::AttachmentInput<'_>] = if fresh || present.is_empty() {
        extras.attachments
    } else {
        &[]
    };
    if !to_add.is_empty() {
        crate::record_import::injected_failure().map_err(step)?;
    }
    let added =
        crate::attachments::attach_missing(tx, actor, receipt.document_id, to_add).map_err(step)?;
    if let Some(queue_actor) = extras.queue_actor {
        crate::intranet::queue_import_locally(
            tx,
            queue_actor,
            capture,
            receipt,
            extras.attachments,
            &added,
        )?;
    }
    let in_the_record = if to_add.is_empty() {
        present
    } else {
        to_add
            .iter()
            .map(|file| format!("{:x}", Sha256::digest(file.data)))
            .collect()
    };
    write_import_receipt(tx, request_key, in_the_record)?;
    if let Some(operation) = extras.operation {
        record_operation(
            tx,
            operation,
            "create_record",
            receipt.document_id,
            None,
            None,
        )?;
    }
    Ok(added.len())
}

/// A série (`MANUAL-2026`) e a sequência de um número manual válido.
pub(crate) fn number_series(number: &str) -> Option<(String, u32)> {
    let number = number.trim().to_uppercase();
    if !crate::model::valid_manual_number(&number) {
        return None;
    }
    let (series, sequence) = number.split_once('/')?;
    Some((series.to_owned(), sequence.parse().ok()?))
}

/// O maior número de uma série: oito algarismos
/// ([`crate::model::valid_manual_number`]).
const LAST_SEQUENCE: u32 = 99_999_999;

/// Quanto um número pedido pode passar de tudo o que se conhece da série.
/// Folga muito acima do que um aparelho cria longe dos outros; sem ela, um
/// pedido qualquer levaria a série ao fim.
const CLAIM_AHEAD: u32 = 100_000;

/// Se a marca é de uma série que o Ponte numera e cabe num número dele.
pub(crate) fn valid_mark(series: &str, high: u32) -> bool {
    high <= LAST_SEQUENCE
        && number_series(&format!("{series}/1")).is_some_and(|(of, _)| of == series)
}

/// Sobe a marca ao número que uma criação pediu, tenha ou não ficado com
/// ele: a cópia dela o publicou. `reserve`, o que as cópias já deram.
pub(crate) fn raise_asked_number(
    conn: &Connection,
    number: &str,
    reserve: &BTreeMap<String, u32>,
) -> Result<()> {
    let Some((series, asked)) = number_series(number) else {
        return Ok(());
    };
    let known = manual_high(conn)?
        .get(&series)
        .max(reserve.get(&series))
        .copied()
        .unwrap_or(0);
    if asked <= known.saturating_add(CLAIM_AHEAD) {
        raise_manual_high(conn, &BTreeMap::from([(series, asked)]))?;
    }
    Ok(())
}

/// A marca d'água de cada série: o maior número já dado (F4b).
pub(crate) fn manual_high(conn: &Connection) -> Result<BTreeMap<String, u32>> {
    if !has_manual_high(conn)? {
        return Ok(BTreeMap::new());
    }
    let mut statement = conn.prepare("SELECT series,high FROM manual_number_high")?;
    let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Um acervo que ficou no esquema 21 não tem a tabela: numera como antes.
fn has_manual_high(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('manual_number_high'))",
        [],
        |r| r.get(0),
    )?)
}

/// Sobe as marcas; nenhuma desce.
pub(crate) fn raise_manual_high(conn: &Connection, marks: &BTreeMap<String, u32>) -> Result<()> {
    if marks.is_empty() || !has_manual_high(conn)? {
        return Ok(());
    }
    for (series, high) in marks.iter().filter(|(s, h)| valid_mark(s, **h)) {
        conn.execute(
            "INSERT INTO manual_number_high(series,high) VALUES(?1,?2)
             ON CONFLICT(series) DO UPDATE SET high=max(high,excluded.high)",
            params![series, high],
        )?;
    }
    Ok(())
}

pub(crate) fn raise_manual_number(conn: &Connection, number: &str) -> Result<()> {
    match number_series(number) {
        Some(mark) => raise_manual_high(conn, &BTreeMap::from([mark])),
        None => Ok(()),
    }
}

/// O próximo número, num ano dado (o corrente em `None`). O pedido
/// (`claim`) fica se for da mesma série e ano e estiver acima da marca e de
/// todo número existente: ali nada foi dado nem apagado (e não mais de
/// [`CLAIM_AHEAD`] além do que se conhece). Senão, um acima de tudo,
/// inclusive do que `reserve` diz que outra cópia já deu.
fn next_manual_number_in(
    tx: &Connection,
    kind_prefix: &str,
    year: Option<&str>,
    claim: Option<&str>,
    reserve: &BTreeMap<String, u32>,
) -> Result<String> {
    let year = year
        .map(str::to_owned)
        .unwrap_or_else(|| chrono::Local::now().format("%Y").to_string());
    let series = format!("{kind_prefix}{year}");
    let prefix = format!("{series}/");
    let mut statement = tx
        .prepare("SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id")?;
    let rows = statement.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
    let mut highest = manual_high(tx)?.get(&series).copied().unwrap_or(0);
    for row in rows {
        let capture: Capture = decode(&row?)?;
        if let Some(rest) = capture
            .document_number
            .trim()
            .to_uppercase()
            .strip_prefix(&prefix)
        {
            if let Ok(sequence) = rest.parse::<u32>() {
                if sequence <= LAST_SEQUENCE {
                    highest = highest.max(sequence);
                }
            }
        }
    }
    let known = highest.max(reserve.get(&series).copied().unwrap_or(0));
    if let Some((_, asked)) = claim.and_then(number_series).filter(|(of, asked)| {
        *of == series && *asked > highest && *asked <= known.saturating_add(CLAIM_AHEAD)
    }) {
        return Ok(format!("{prefix}{asked:04}"));
    }
    let next = known
        .checked_add(1)
        .filter(|next| *next <= LAST_SEQUENCE)
        .with_context(|| {
            format!("A numeração {series} chegou ao limite ({LAST_SEQUENCE}); não há mais número a dar neste ano.")
        })?;
    Ok(format!("{prefix}{next:04}"))
}
#[cfg(any(feature = "desktop", test))]
/// E-mails imported before they had a numbering of their own (0.22–0.23)
/// get an `EMAIL-` number, once. Only where numbers are given (a computer
/// alone or the main one); the others receive the result with the library.
/// Every version of the record is renumbered; the record stays the same
/// document (same id, notes, tasks and attachments).
pub(crate) fn renumber_imported_emails(store: &mut Store) -> Result<usize> {
    let done: bool = store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_template_settings WHERE key='email_numbers' AND value='1')",
        [],
        |r| r.get(0),
    )?;
    // Only a library used alone: in a team, other computers (and their
    // queued edits) still know the old number, and an edit arriving with it
    // would become a second record. There the old number stays and the
    // record still shows as an e-mail.
    let alone = store
        .load_intranet_config()
        .map(|c| c.mode == crate::intranet::IntranetMode::Local)
        .unwrap_or(false);
    if done || !alone {
        return Ok(0);
    }
    let actor = store.active_actor();
    let tx = store
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let latest: Vec<(i64, Vec<u8>)> = {
        let mut statement = tx.prepare(
            "SELECT d.id,c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id ORDER BY d.id",
        )?;
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let mut renumbered = 0;
    for (document_id, payload) in latest {
        let capture: Capture = decode(&payload)?;
        if !capture.is_manual()
            || crate::model::manual_prefix_for(&capture) != crate::model::EMAIL_PREFIX
            || !capture
                .document_number
                .to_uppercase()
                .starts_with(MANUAL_PREFIX)
            || capture.document_number == MANUAL_PENDING
        {
            continue;
        }
        // Anything of it in the trash stays as it is (the trash keeps items
        // unchanged until restored or removed).
        let trashed: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM trash WHERE (kind='document' AND item_id=?1)
                OR (kind='capture' AND item_id IN (SELECT id FROM captures WHERE document_id=?1)))",
            [document_id],
            |r| r.get(0),
        )?;
        if trashed {
            continue;
        }
        // The year of the old number is kept.
        let year = capture
            .document_number
            .get(MANUAL_PREFIX.len()..MANUAL_PREFIX.len() + 4)
            .filter(|y| y.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_owned);
        let number = next_manual_number_in(
            &tx,
            crate::model::EMAIL_PREFIX,
            year.as_deref(),
            None,
            &Default::default(),
        )?;
        raise_manual_number(&tx, &number)?;
        let versions: Vec<(i64, Vec<u8>)> = {
            let mut statement =
                tx.prepare("SELECT id,payload FROM captures WHERE document_id=?1")?;
            let rows = statement
                .query_map([document_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let mut identity = None;
        for (capture_id, payload) in versions {
            let old: Capture = decode(&payload)?;
            let mut new = with_manual_number(&old, &number);
            // Older versions wrote "arquivo .eml" for every e-mail, also the
            // ones downloaded from the mailbox: the true part is kept.
            if new.metadata.get("imported_from").map(String::as_str) == Some("arquivo .eml") {
                new.metadata
                    .insert("imported_from".to_owned(), "e-mail".to_owned());
            }
            new.coverage.recognized = vec!["e-mail importado".to_owned()];
            identity = Some(identity_hash(&new));
            tx.execute(
                "UPDATE captures SET payload=?1,content_hash=?2 WHERE id=?3",
                params![encode(&new)?, content_hash(&new)?, capture_id],
            )?;
        }
        if let Some(identity) = identity {
            tx.execute(
                "UPDATE documents SET identity_hash=?1 WHERE id=?2",
                params![identity, document_id],
            )?;
        }
        crate::intranet::record_mutation(
            &tx,
            &actor,
            "document",
            document_id,
            None,
            "renumber_email",
            Some(document_id),
            &format!(
                "E-mail {} renumerado como {number}",
                capture.document_number
            ),
        )?;
        renumbered += 1;
    }
    tx.execute(
        "INSERT INTO work_template_settings(key,value) VALUES('email_numbers','1')
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [],
    )?;
    tx.commit()?;
    Ok(renumbered)
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    /// Gives a document the number an older version would have given it.
    pub(crate) fn renumber_for_test(
        store: &Store,
        document_id: i64,
        capture: &Capture,
        number: &str,
    ) -> bool {
        let old = with_manual_number(capture, number);
        store
            .conn
            .execute(
                "UPDATE captures SET payload=?1,content_hash=?2 WHERE document_id=?3",
                params![
                    encode(&old).unwrap(),
                    content_hash(&old).unwrap(),
                    document_id
                ],
            )
            .unwrap()
            > 0
            && store
                .conn
                .execute(
                    "UPDATE documents SET identity_hash=?1 WHERE id=?2",
                    params![identity_hash(&old), document_id],
                )
                .unwrap()
                > 0
    }
}

/// Helpers for tests of this crate and of the phone core: a manual
/// record's number changed in place, as the renumbering of a creation in
/// the shared copy changes it.
#[cfg(any(test, feature = "test-support"))]
pub mod test_numbers {
    use super::*;

    /// The number of document `id` in the library on `conn`.
    pub fn number_of(conn: &Connection, id: i64) -> String {
        let blob: Vec<u8> = conn
            .query_row(
                "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        decode::<Capture>(&blob).unwrap().document_number
    }

    /// Gives manual record `id` the number `number`: every version, and
    /// the record's identity.
    pub fn give_number(conn: &Connection, id: i64, number: &str) {
        let versions: Vec<(i64, Vec<u8>)> = conn
            .prepare("SELECT id,payload FROM captures WHERE document_id=?1")
            .unwrap()
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for (capture_id, blob) in versions {
            let new = with_manual_number(&decode::<Capture>(&blob).unwrap(), number);
            conn.execute(
                "UPDATE captures SET payload=?1,content_hash=?2 WHERE id=?3",
                params![
                    encode(&new).unwrap(),
                    content_hash(&new).unwrap(),
                    capture_id
                ],
            )
            .unwrap();
        }
        conn.execute(
            "UPDATE documents SET identity_hash=?1 WHERE id=?2",
            params![identity_hash_for_number(number), id],
        )
        .unwrap();
    }

    /// Swaps the numbers of manual records `a` and `b`.
    pub fn swap_numbers(conn: &Connection, a: i64, b: i64) {
        let (of_a, of_b) = (number_of(conn, a), number_of(conn, b));
        give_number(conn, a, "MANUAL-1999/99999999");
        give_number(conn, b, &of_a);
        give_number(conn, a, &of_b);
    }

    /// The row of the document whose identity is `ident` there.
    pub fn row_of_ident(conn: &Connection, ident: &str) -> i64 {
        conn.query_row(
            "SELECT row_id FROM item_ident WHERE kind='document' AND ident=?1",
            [ident],
            |r| r.get(0),
        )
        .unwrap()
    }
}

/// The document that holds a manual number in the library on `conn`
/// (trashed ones included), by the number alone.
pub(crate) fn doc_by_number(conn: &Connection, number: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM documents WHERE identity_hash=?1",
            [identity_hash_for_number(number)],
            |row| row.get(0),
        )
        .optional()?)
}

/// The number of document `id` as its current version tells it, when it is
/// a manual record.
pub(crate) fn manual_number_of(conn: &Connection, id: i64) -> Result<Option<String>> {
    let blob: Option<Vec<u8>> = conn
        .query_row(
            "SELECT c.payload FROM documents d JOIN captures c ON c.id=d.latest_capture_id WHERE d.id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match blob {
        Some(blob) => Some(decode::<Capture>(&blob)?)
            .filter(Capture::is_manual)
            .map(|c| c.document_number),
        None => None,
    })
}

fn with_manual_number(capture: &Capture, number: &str) -> Capture {
    let mut assigned = capture.clone();
    assigned.document_number = number.to_owned();
    assigned.source_url = format!("{MANUAL_ORIGIN}{number}");
    assigned
}

/// Where a record came from, not what it holds: who registered it and how
/// it reached the library (a file, an account, the extension). The same
/// record imported through two of them on two computers is the same record.
const PROVENANCE_KEYS: [&str; 4] = [
    "registered_by",
    "imported_from",
    "mail_account",
    "mail_account_name",
];

/// What this library holds under the request of `capture`, the creation of
/// a manual record (still to be numbered) replayed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreationHere {
    /// Not such a creation, or its request is not here.
    Absent,
    /// The record that request made here is this very record: the same
    /// title, text, kind, date, origin and every other field (with a plan,
    /// its digest: the same plan), whoever registered it, how it arrived,
    /// whenever, and whatever number each library gave it.
    Same { document: i64, capture: i64 },
    /// Another record holds the request: another content, or another plan
    /// under the same `request_id`.
    Other,
    /// The version that request made cannot be read here: nothing is told.
    Unreadable,
}

/// See [`CreationHere`].
pub(crate) fn creation_here(conn: &Connection, capture: &Capture) -> Result<CreationHere> {
    if !capture.is_pending_manual() {
        return Ok(CreationHere::Absent);
    }
    let Ok(request) = uuid::Uuid::parse_str(&capture.request_id) else {
        return Ok(CreationHere::Absent);
    };
    // For an e-mail with the digest of its MIME the digests decide by
    // themselves: no other field is compared (rule 9b).
    if capture.metadata.contains_key(crate::mail::MIME_DIGEST) {
        if let crate::mail::Found::Same { document, capture } =
            crate::mail::find_record(conn, capture)?
        {
            return Ok(CreationHere::Same { document, capture });
        }
    }
    let stored: Option<(i64, i64, Vec<u8>)> = conn
        .query_row(
            "SELECT r.document_id,r.capture_id,c.payload FROM requests r JOIN captures c ON c.id=r.capture_id WHERE r.request_id=?1",
            [request.hyphenated().to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((document, capture_id, blob)) = stored else {
        return Ok(CreationHere::Absent);
    };
    let Ok(stored) = decode::<Capture>(&blob) else {
        return Ok(CreationHere::Unreadable);
    };
    let record = |capture: &Capture| {
        let mut record = capture.clone();
        record.request_id.clear();
        record.captured_at.clear();
        record.document_number.clear();
        record.source_url.clear();
        for key in PROVENANCE_KEYS {
            record.metadata.remove(key);
        }
        record
    };
    Ok(
        if stored.is_manual() && record(&stored) == record(capture) {
            CreationHere::Same {
                document,
                capture: capture_id,
            }
        } else {
            CreationHere::Other
        },
    )
}

/// What a replay of the creation of another record under a request this
/// library already holds is told (review of `723fcc6`, finding 2): the
/// creation is kept whole in a card, never answered with the other record.
pub const REQUEST_OF_ANOTHER_RECORD: &str = "O identificador desta criação (request_id) já é de outro registro, criado em outro computador com outro conteúdo ou por outro plano. Este registro não foi juntado àquele nem gravado; use “Manter a minha” para guardá-lo como um registro à parte, com um identificador novo.";

fn content_hash(capture: &Capture) -> Result<Vec<u8>> {
    let mut canonical = capture.clone();
    canonical.request_id.clear();
    canonical.captured_at.clear();
    canonical.document_number = capture
        .document_number
        .split_whitespace()
        .collect::<String>()
        .to_uppercase();
    // Manual records carry their own origin, not a SIGADOC address.
    if !canonical.is_manual() {
        canonical.source_url = canonical_url(&canonical.source_url)?;
    }
    for reference in &mut canonical.references {
        reference.url = canonical_url(&reference.url)?;
    }
    canonical
        .references
        .sort_by(|a, b| (&a.kind, &a.url, &a.label).cmp(&(&b.kind, &b.url, &b.label)));
    canonical.coverage.recognized.sort();
    canonical.coverage.recognized.dedup();
    canonical.coverage.pending.sort();
    canonical.coverage.pending.dedup();
    Ok(Sha256::digest(serde_json::to_vec(&canonical)?).to_vec())
}

fn canonical_url(value: &str) -> Result<String> {
    let mut url = validate_sigadoc_url(value)?;
    let mut pairs = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    pairs.sort();
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    Ok(url.into())
}

pub(crate) fn validate_analysis(analysis: &Analysis) -> Result<()> {
    ensure!(
        analysis.human_context.len() <= 32 * 1024
            && analysis.suggested_actions.len() <= 8
            && analysis.missing_context.len() <= 16,
        "Contexto ou sugestões excedem o limite."
    );
    for action in &analysis.suggested_actions {
        ensure!(
            crate::tasks::ACTIONS.contains(&action.action.as_str())
                && !action.reason.trim().is_empty()
                && action.reason.len() <= 2000
                && !action.evidence.trim().is_empty()
                && action.evidence.len() <= 2000,
            "Providência sugerida inválida ou sem justificativa/base."
        );
    }
    ensure!(
        analysis
            .missing_context
            .iter()
            .all(|s| !s.trim().is_empty() && s.len() <= 2000),
        "Pendência de contexto inválida."
    );
    ensure!(
        analysis.capture_id > 0,
        "Análise sem captura de origem válida."
    );
    ensure!(
        matches!(
            analysis.priority.as_str(),
            "baixa" | "normal" | "alta" | "urgente"
        ),
        "Prioridade de análise inválida."
    );
    ensure!(
        analysis.subjects.len() <= 32
            && analysis
                .subjects
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 500),
        "Assuntos de análise inválidos."
    );
    ensure!(
        !analysis.reason.trim().is_empty()
            && analysis.reason.len() <= 16 * 1024
            && analysis.summary.len() <= 64 * 1024
            && !analysis.summary.trim().is_empty(),
        "Resumo ou justificativa de análise vazio ou grande demais."
    );
    ensure!(
        analysis
            .deadline_candidate
            .as_ref()
            .is_none_or(|s| !s.trim().is_empty() && s.len() <= 2048),
        "Prazo candidato inválido."
    );
    ensure!(
        !analysis.model.trim().is_empty() && analysis.model.len() <= 512,
        "Modelo da análise inválido."
    );
    DateTime::parse_from_rfc3339(&analysis.created_at).context("Data da análise inválida.")?;
    validate_ai_parts(analysis)?;
    ensure!(
        serde_json::to_vec(analysis)?.len() <= 128 * 1024,
        "Análise grande demais."
    );
    Ok(())
}

fn collapse(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the checks of a draft read of a document ([`Store::draft_materials`]).
#[derive(Clone, Debug)]
pub struct DraftMaterials {
    pub capture_id: i64,
    pub document_number: String,
    pub capture_text: String,
    /// What the person wrote (purpose, notes) as plain text.
    pub context_values: String,
    /// The verified facts of the latest analysis that is not stale.
    pub facts: Vec<Fact>,
}

/// The facts, proposals and run of an analysis (schema 16). The program sets
/// what is "conferido": here every claim of that kind is re-derived from the
/// analysis itself, so one that cannot be (a checked date that its quote does
/// not write, a deadline without its fact, a quantity above 1 without a fact
/// that says it) is refused, whatever wrote it.
fn validate_ai_parts(analysis: &Analysis) -> Result<()> {
    use crate::evidence::{date_of_quote, fact_times, quantity_before, quantity_of_quote};
    ensure!(
        analysis.facts.len() <= MAX_FACTS,
        "A análise tem fatos demais."
    );
    let mut ids = BTreeSet::new();
    for fact in &analysis.facts {
        ensure!(
            valid_proposal_id(&fact.id) && ids.insert(fact.id.as_str()),
            "Identificação de fato inválida ou repetida."
        );
        ensure!(
            FACT_KINDS.contains(&fact.kind.as_str()),
            "Tipo de fato inválido."
        );
        ensure!(
            !fact.statement.trim().is_empty()
                && fact.statement.chars().count() <= MAX_FACT_STATEMENT
                && !fact.statement.chars().any(|c| c.is_control() && c != '\n'),
            "Enunciado de fato vazio ou longo demais."
        );
        let quote_len = collapse(&fact.quote).chars().count();
        ensure!(
            (FACT_QUOTE_MIN..=FACT_QUOTE_MAX).contains(&quote_len),
            "Trecho de fato fora dos limites."
        );
        let source_text = if fact.source_id.is_empty() {
            None
        } else {
            let source = analysis
                .materials
                .iter()
                .find(|s| s.id == fact.source_id)
                .context("Um fato aponta para uma fonte que não está na análise.")?;
            Some(&source.text)
        };
        if let (true, Some(text)) = (fact.checked.quote, source_text) {
            ensure!(
                collapse(text).contains(&collapse(&fact.quote)),
                "Um fato marcado como conferido não tem o trecho na fonte."
            );
        }
        ensure!(
            !fact.checked.quote || fact.checked.origin != crate::model::Origin::Nowhere,
            "Um fato marcado como conferido não diz onde o trecho foi encontrado."
        );
        ensure!(
            fact.checked.origin.is_written()
                || !(fact.checked.date
                    || fact.checked.time
                    || fact.checked.end_time
                    || fact.checked.quantity),
            "Um valor conferido não pode vir só do que a pessoa escreveu."
        );
        let claims = [
            ("data", fact.date.is_some(), fact.checked.date),
            ("hora", fact.time.is_some(), fact.checked.time),
            ("hora final", fact.end_time.is_some(), fact.checked.end_time),
            ("quantidade", fact.quantity.is_some(), fact.checked.quantity),
        ];
        for (label, present, checked) in claims {
            ensure!(
                !checked || (present && fact.checked.quote),
                "Um fato marcado como conferido ({label}) não tem o valor ou o trecho conferido."
            );
        }
        if let Some(date) = &fact.date {
            ensure!(
                chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok() && date.len() == 10,
                "Data de fato inválida."
            );
            ensure!(
                !fact.checked.date
                    || date_of_quote(&fact.quote, &fact.kind).as_deref() == Some(date.as_str()),
                "Uma data conferida não está escrita no trecho do fato."
            );
        }
        let read_times = fact_times(&fact.quote, &fact.kind);
        for (value, checked, read) in [
            (&fact.time, fact.checked.time, &read_times.start),
            (&fact.end_time, fact.checked.end_time, &read_times.end),
        ] {
            if let Some(time) = value {
                ensure!(
                    time.len() == 5 && chrono::NaiveTime::parse_from_str(time, "%H:%M").is_ok(),
                    "Hora de fato inválida."
                );
                ensure!(
                    !checked || read.as_deref() == Some(time.as_str()),
                    "Uma hora conferida não está escrita no trecho do fato."
                );
            }
        }
        if let Some(quantity) = fact.quantity {
            ensure!(
                (1..=9999).contains(&quantity),
                "Quantidade de fato inválida."
            );
            ensure!(
                !fact.checked.quantity || quantity_of_quote(&fact.quote) == Some(quantity),
                "Uma quantidade conferida não está escrita no trecho do fato."
            );
        }
    }
    let fact_of = |id: &str| analysis.facts.iter().find(|f| f.id == id);
    // Every id a proposal cites exists and has its quote checked.
    let cited = |list: &[String], at_least_one: bool| -> Result<()> {
        ensure!(
            !at_least_one || !list.is_empty(),
            "Uma proposta não cita nenhum fato."
        );
        ensure!(list.len() <= MAX_FACTS, "Uma proposta cita fatos demais.");
        for id in list {
            let fact = fact_of(id).context("Uma proposta cita um fato que não existe.")?;
            ensure!(
                fact.checked.quote,
                "Uma proposta cita um fato cujo trecho não foi conferido."
            );
        }
        Ok(())
    };
    // The deadline of a proposal: the date and its source come from a fact
    // whose date was checked, or are absent.
    let deadline = |due_fact: &Option<String>,
                    due_date: &Option<String>,
                    due_source: &str|
     -> Result<()> {
        match (due_fact, due_date) {
            (Some(id), Some(date)) => {
                let fact =
                    fact_of(id).context("O prazo de uma proposta cita um fato que não existe.")?;
                ensure!(
                    matches!(fact.kind.as_str(), "prazo" | "data_hora")
                        && fact.checked.origin.is_written()
                        && fact.checked.date
                        && fact.date.as_deref() == Some(date.as_str())
                        && collapse(due_source) == collapse(&fact.quote),
                    "O prazo de uma proposta não corresponde a um fato com data conferida."
                );
            }
            (None, None) => ensure!(
                due_source.trim().is_empty(),
                "Origem de prazo sem prazo na proposta."
            ),
            (Some(_), None) => bail!("O fato do prazo de uma proposta não trouxe data conferida."),
            (None, Some(_)) => bail!("Uma proposta tem prazo sem o fato que o sustenta."),
        }
        Ok(())
    };
    let priority_ok = |value: &str| matches!(value, "baixa" | "normal" | "alta" | "urgente");
    if let Some(proposals) = &analysis.proposals {
        ensure!(
            proposals.tasks.len() <= MAX_TASK_PROPOSALS
                && proposals.reservations.len() <= MAX_RESERVATION_PROPOSALS,
            "A análise tem propostas demais."
        );
        ensure!(
            proposals.nothing_reason.chars().count() <= 600
                && proposals.nothing_reason_ai.chars().count() <= 300
                && !proposals.nothing_reason_ai.chars().any(char::is_control)
                && (!proposals.is_empty() || !proposals.nothing_reason.trim().is_empty()),
            "Sem propostas, a análise precisa dizer por quê."
        );
        let mut proposal_ids = BTreeSet::new();
        for task in &proposals.tasks {
            ensure!(
                valid_proposal_id(&task.id) && proposal_ids.insert(task.id.as_str()),
                "Identificação de proposta inválida ou repetida."
            );
            ensure!(
                crate::tasks::ACTIONS.contains(&task.action.as_str())
                    && !task.title.trim().is_empty()
                    && task.title.chars().count() <= 160
                    && priority_ok(&task.priority)
                    && task.reason.chars().count() <= 600
                    && task.remark.chars().count() <= 600,
                "Proposta de tarefa inválida."
            );
            cited(&task.facts, true)?;
            deadline(&task.due_fact, &task.due_date, &task.due_source)?;
        }
        if let Some(attendance) = &proposals.attendance {
            ensure!(
                valid_proposal_id(&attendance.id) && proposal_ids.insert(attendance.id.as_str()),
                "Identificação de proposta inválida ou repetida."
            );
            ensure!(
                !attendance.subject.trim().is_empty()
                    && attendance.subject.chars().count() <= 300
                    && attendance.received_from.chars().count() <= 300
                    && crate::saiop::DUE_KIND_OPTIONS
                        .iter()
                        .any(|(key, _)| *key == attendance.due_kind)
                    && priority_ok(&attendance.priority)
                    && attendance.priority_reason.chars().count() <= 600
                    && (attendance.planned_doc_type.is_empty()
                        || crate::saiop::DOC_TYPE_OPTIONS
                            .contains(&attendance.planned_doc_type.as_str()))
                    && attendance.remark.chars().count() <= 600,
                "Proposta de atendimento inválida."
            );
            ensure!(
                !attendance.received_from_checked || !attendance.received_from.trim().is_empty(),
                "Recebido de conferido sem o nome."
            );
            cited(&attendance.facts, false)?;
            deadline(
                &attendance.due_fact,
                &attendance.due_date,
                &attendance.due_source,
            )?;
        }
        for reservation in &proposals.reservations {
            ensure!(
                valid_proposal_id(&reservation.id) && proposal_ids.insert(reservation.id.as_str()),
                "Identificação de proposta inválida ou repetida."
            );
            ensure!(
                !reservation.what.trim().is_empty()
                    && reservation.what.chars().count() <= 200
                    && (1..=9999).contains(&reservation.quantity)
                    && reservation.purpose.chars().count() <= 300
                    && reservation.remark.chars().count() <= 600,
                "Proposta de reserva inválida."
            );
            cited(&reservation.facts, false)?;
            let what_fact = fact_of(&reservation.what_fact)
                .context("Uma reserva não cita o fato do que foi pedido.")?;
            ensure!(
                what_fact.kind == "recurso"
                    && what_fact.checked.quote
                    && collapse(&what_fact.quote)
                        .to_lowercase()
                        .contains(&collapse(&reservation.what).to_lowercase()),
                "O que a reserva pede não está escrito no trecho do fato citado."
            );
            ensure!(
                what_fact.checked.origin.is_written(),
                "O que a reserva pede vem só do que a pessoa escreveu."
            );
            if reservation.quantity > 1 {
                ensure!(
                    quantity_before(&what_fact.quote, &reservation.what)
                        == Some(reservation.quantity),
                    "Uma reserva de mais de uma unidade não tem a quantidade escrita antes do nome do que pede."
                );
            }
            let moment = |date: &str, time: &str| format!("{date}T{time}");
            match (&reservation.when_fact, &reservation.start, &reservation.end) {
                (None, None, None) => {}
                (Some(id), start, end) => {
                    let when =
                        fact_of(id).context("Uma reserva cita um horário que não existe.")?;
                    ensure!(
                        when.kind == "data_hora"
                            && when.checked.quote
                            && when.checked.origin.is_written(),
                        "O horário de uma reserva não vem de um fato de data e hora."
                    );
                    if let Some(start) = start {
                        let (Some(date), Some(time)) = (&when.date, &when.time) else {
                            bail!("O início de uma reserva não tem data e hora conferidas.");
                        };
                        ensure!(
                            when.checked.date && when.checked.time && *start == moment(date, time),
                            "O início de uma reserva não corresponde ao fato citado."
                        );
                        if let Some(end) = end {
                            let (Some(date), Some(end_time)) = (&when.date, &when.end_time) else {
                                bail!("O fim de uma reserva não tem hora final conferida.");
                            };
                            ensure!(
                                when.checked.end_time
                                    && *end == moment(date, end_time)
                                    && end > start,
                                "O fim de uma reserva não corresponde ao fato citado."
                            );
                        }
                    } else {
                        ensure!(end.is_none(), "Reserva com fim sem início.");
                    }
                }
                _ => bail!("Reserva com início ou fim sem o fato do horário."),
            }
        }
    }
    if let Some(run) = &analysis.run {
        ensure!(
            run.provider.chars().count() <= 200
                && run.calls <= 64
                && run.steps.len() <= 8
                && run.steps.iter().all(|step| {
                    matches!(step.role.as_str(), "extrator" | "propositor")
                        && step.attempts <= 64
                        && step.dropped <= 256
                        && step.refused.len() <= 64
                        && step.refused.iter().all(|r| r.chars().count() <= 300)
                }),
            "Registro da execução da análise inválido."
        );
    }
    Ok(())
}

fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

fn tokens(value: &str) -> BTreeSet<String> {
    normalize(value)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn search_text(detail: &DocumentDetail) -> String {
    // This string exists only in memory; no plaintext search index reaches SQLite.
    let mut value = format!(
        "{} {} {} {}",
        detail.capture.document_number, detail.capture.title, detail.capture.text, detail.note
    );
    for (key, field) in &detail.capture.metadata {
        if crate::manual::internal_metadata(key) {
            continue;
        }
        value.push(' ');
        value.push_str(key);
        value.push(' ');
        value.push_str(field);
    }
    value.push(' ');
    value.push_str(&detail.work_context.analysis_text(""));
    for reference in &detail.capture.references {
        value.push(' ');
        value.push_str(&reference.label);
        value.push(' ');
        value.push_str(&reference.url);
    }
    for field in detail
        .capture
        .coverage
        .recognized
        .iter()
        .chain(&detail.capture.coverage.pending)
    {
        value.push(' ');
        value.push_str(field);
    }
    for draft in &detail.drafts {
        value.push(' ');
        value.push_str(&draft.body);
    }
    if let Some(analysis) = &detail.analysis {
        for field in analysis
            .subjects
            .iter()
            .chain([&analysis.summary, &analysis.reason, &analysis.priority])
            .chain(analysis.deadline_candidate.iter())
        {
            value.push(' ');
            value.push_str(field);
        }
    }
    value
}

fn similarity_text(detail: &DocumentDetail) -> String {
    let mut text = format!(
        "{} {} {}",
        detail.capture.title, detail.capture.title, detail.capture.text
    );
    for value in detail.capture.metadata.values() {
        text.push(' ');
        text.push_str(value);
    }
    text
}

pub(crate) fn lexical_terms(value: &str) -> BTreeMap<String, usize> {
    const STOP: &[&str] = &[
        "para",
        "pela",
        "pelo",
        "pelas",
        "pelos",
        "como",
        "com",
        "uma",
        "umas",
        "uns",
        "dos",
        "das",
        "que",
        "de",
        "da",
        "do",
        "em",
        "ao",
        "aos",
        "as",
        "os",
        "se",
        "na",
        "no",
        "nas",
        "nos",
        "por",
        "ser",
        "sao",
        "foi",
        "este",
        "esta",
        "esse",
        "essa",
        "isso",
        "isto",
        "entre",
        "sobre",
        "mais",
        "sem",
        "seu",
        "sua",
        "seus",
        "suas",
        "documento",
        "processo",
        "sigadoc",
        "solicitacao",
    ];
    let mut terms = BTreeMap::new();
    for term in normalize(value).split(|c: char| !c.is_alphanumeric()) {
        if term.chars().count() >= 3
            && !STOP.contains(&term)
            && !term.chars().all(|c| c.is_ascii_digit())
        {
            *terms.entry(term.to_owned()).or_default() += 1;
        }
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store() -> (TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(&dir.path().join("documents.sqlite3")).unwrap();
        (dir, db)
    }

    #[test]
    fn memoized_reads_follow_writes_from_this_and_other_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.sqlite3");
        let mut here = Store::open(&path).unwrap();
        let mut there = Store::open(&path).unwrap();
        let receipt = here.import_capture(&sample_capture()).unwrap();
        let before = here.list_tasks().unwrap().len();
        // Same answer while nothing changes (served from memory).
        assert_eq!(here.list_tasks().unwrap().len(), before);

        // A write on this connection is seen at once.
        let mut task = crate::tasks::Task::new(receipt.document_id);
        task.title = "Daqui".into();
        here.save_task(&task).unwrap();
        assert_eq!(here.list_tasks().unwrap().len(), before + 1);

        // So is a write committed by another connection (the team server).
        task.title = "De lá".into();
        task.uid = uuid::Uuid::new_v4().to_string();
        there.save_task(&task).unwrap();
        let titles: Vec<String> = here
            .list_tasks()
            .unwrap()
            .into_iter()
            .map(|t| t.title)
            .collect();
        assert_eq!(titles.len(), before + 2);
        assert!(titles.iter().any(|t| t == "De lá"), "{titles:?}");

        // And a change through raw SQL (a migration, a test) as well.
        here.conn
            .execute("DELETE FROM tasks WHERE id=(SELECT max(id) FROM tasks)", [])
            .unwrap();
        assert_eq!(here.list_tasks().unwrap().len(), before + 1);
        // Searches are kept apart.
        assert_eq!(here.list_documents("").unwrap().len(), 1);
        assert!(here
            .list_documents("palavra-que-nao-existe")
            .unwrap()
            .is_empty());
        assert_eq!(here.list_documents("").unwrap().len(), 1);
    }

    fn analysis(capture_id: i64) -> Analysis {
        Analysis {
            capture_id,
            subjects: vec!["material".into()],
            priority: "normal".into(),
            reason: "Sem prazo expresso.".into(),
            deadline_candidate: None,
            summary: "Solicitação de material.".into(),
            model: "synthetic-test".into(),
            created_at: now(),
            ..Default::default()
        }
    }

    #[test]
    fn lost_ack_and_new_request_reuse_the_immutable_capture() {
        let (_dir, mut db) = store();
        let mut c = sample_capture();
        let first = db.import_capture(&c).unwrap();
        assert!(!first.duplicate);
        assert_eq!(first.outcome, Some(ImportOutcome::Imported));
        let retry = db.import_capture(&c).unwrap();
        assert!(retry.duplicate);
        assert_eq!(retry.outcome, Some(ImportOutcome::Confirmed));
        let requests = |db: &Store| {
            db.conn
                .query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let seen_before = db
            .load_document(first.document_id)
            .unwrap()
            .summary
            .last_seen_at;
        c.request_id = uuid::Uuid::new_v4().to_string();
        c.captured_at = "2026-11-02T12:00:00Z".into();
        let repeat = db.import_capture(&c).unwrap();
        // Same content, new request: refused as unchanged, nothing written.
        assert!(repeat.duplicate);
        assert_eq!(repeat.outcome, Some(ImportOutcome::Unchanged));
        assert!(!repeat.previous_version);
        assert!(repeat.existing_captured_at.is_some());
        assert_eq!(first.capture_id, repeat.capture_id);
        assert_eq!(first.document_id, repeat.document_id);
        assert_eq!(requests(&db), 1, "an ignored import leaves no trace");
        let detail = db.load_document(first.document_id).unwrap();
        assert_eq!(detail.capture.captured_at, "2026-11-01T12:00:00Z");
        assert_eq!(detail.summary.last_seen_at, seen_before);
        // The first request's UUID cannot be reused for other content.
        c.request_id = first.request_id.clone();
        c.text.push_str(" Novo conteúdo com UUID repetido.");
        assert!(db.import_capture(&c).is_err());
        assert_eq!(db.list_documents("").unwrap().len(), 1);
    }

    #[test]
    fn identical_content_is_ignored_and_an_older_version_can_become_current_again() {
        let (_dir, mut db) = store();
        let mut a = sample_capture();
        let first = db.import_capture(&a).unwrap();
        let mut b = a.clone();
        b.request_id = uuid::Uuid::new_v4().to_string();
        b.text.push_str(" Despacho acrescentado.");
        let second = db.import_capture(&b).unwrap();
        assert_eq!(second.outcome, Some(ImportOutcome::Imported));
        assert_ne!(second.capture_id, first.capture_id);
        let requests = |db: &Store| {
            db.conn
                .query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let captures = |db: &Store| {
            db.conn
                .query_row("SELECT count(*) FROM captures", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!((captures(&db), requests(&db)), (2, 2));

        // The page shows the older version again: it becomes current, nothing new stored.
        a.request_id = uuid::Uuid::new_v4().to_string();
        let back = db.import_capture(&a).unwrap();
        assert_eq!(back.outcome, Some(ImportOutcome::Unchanged));
        assert!(back.previous_version);
        assert_eq!(back.capture_id, first.capture_id);
        assert_eq!(
            db.load_document(first.document_id)
                .unwrap()
                .summary
                .latest_capture_id,
            first.capture_id
        );
        assert_eq!((captures(&db), requests(&db)), (2, 3));

        // Once more, identical to what is now current: ignored outright.
        let seen = db
            .load_document(first.document_id)
            .unwrap()
            .summary
            .last_seen_at;
        a.request_id = uuid::Uuid::new_v4().to_string();
        let again = db.import_capture(&a).unwrap();
        assert_eq!(again.outcome, Some(ImportOutcome::Unchanged));
        assert!(!again.previous_version);
        let stored_at: String = db
            .conn
            .query_row(
                "SELECT created_at FROM captures WHERE id=?1",
                [first.capture_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            again.existing_captured_at.as_deref(),
            Some(stored_at.as_str())
        );
        assert_eq!((captures(&db), requests(&db)), (2, 3));
        assert_eq!(
            db.load_document(first.document_id)
                .unwrap()
                .summary
                .last_seen_at,
            seen
        );

        // A receipt from an older team host (no outcome) still behaves as before.
        let legacy: ImportReceipt = serde_json::from_str(
            r#"{"request_id":"x","document_id":1,"capture_id":1,"duplicate":true}"#,
        )
        .unwrap();
        assert_eq!(legacy.effective_outcome(), ImportOutcome::Confirmed);
        assert!(!legacy.previous_version);
    }

    #[test]
    fn new_information_keeps_human_versions_and_marks_old_derivatives_stale() {
        let (_dir, mut db) = store();
        let mut c = sample_capture();
        let first = db.import_capture(&c).unwrap();
        db.save_note(first.document_id, "Nota humana preservada")
            .unwrap();
        db.save_note(first.document_id, "Correção humana preservada")
            .unwrap();
        db.save_draft(
            first.document_id,
            first.capture_id,
            "resposta",
            "Minuta humana",
        )
        .unwrap();
        db.save_analysis(first.document_id, &analysis(first.capture_id))
            .unwrap();
        c.request_id = uuid::Uuid::new_v4().to_string();
        c.text.push_str(" Prazo informado: 10/11/2026.");
        let changed = db.import_capture(&c).unwrap();
        assert_ne!(first.capture_id, changed.capture_id);
        assert!(!changed.duplicate);
        assert_eq!(changed.outcome, Some(ImportOutcome::Imported));
        let detail = db.load_document(first.document_id).unwrap();
        assert_eq!(detail.note, "Correção humana preservada");
        assert!(detail.drafts[0].stale);
        assert!(detail.summary.analysis_stale);
        assert_eq!(detail.analysis.unwrap().capture_id, first.capture_id);
        assert_eq!(
            db.conn
                .query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        // Retrying the original acknowledged request cannot roll back the latest observation.
        let original: Capture = decode(
            &db.conn
                .query_row(
                    "SELECT payload FROM captures WHERE id=?1",
                    [first.capture_id],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            db.import_capture(&original).unwrap().outcome,
            Some(ImportOutcome::Confirmed)
        );
        assert_eq!(
            db.load_document(first.document_id)
                .unwrap()
                .summary
                .latest_capture_id,
            changed.capture_id
        );
    }

    #[test]
    fn all_documentary_content_is_encrypted_and_backup_is_complete() {
        let (dir, mut db) = store();
        let mut c = sample_capture();
        c.title = "MARCADOR_TITULO_CONFIDENCIAL".into();
        c.text = "MARCADOR_TEXTO_CONFIDENCIAL".into();
        let receipt = db.import_capture(&c).unwrap();
        db.save_note(receipt.document_id, "MARCADOR_NOTA_CONFIDENCIAL")
            .unwrap();
        db.save_draft(
            receipt.document_id,
            receipt.capture_id,
            "resposta",
            "MARCADOR_MINUTA_CONFIDENCIAL",
        )
        .unwrap();
        let mut a = analysis(receipt.capture_id);
        a.summary = "MARCADOR_ANALISE_CONFIDENCIAL".into();
        db.save_analysis(receipt.document_id, &a).unwrap();
        let resource_uid = db
            .save_resource(
                &crate::resources::Resource {
                    name: "MARCADOR_RECURSO_CONFIDENCIAL".into(),
                    location: "MARCADOR_LOCAL_CONFIDENCIAL".into(),
                    identification: "MARCADOR_TOMBO_CONFIDENCIAL".into(),
                    notes: "MARCADOR_RECURSO_NOTA_CONFIDENCIAL".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        db.save_resource_use(
            &crate::resources::ResourceUse {
                resource_uid: resource_uid.clone(),
                who: "MARCADOR_USO_QUEM_CONFIDENCIAL".into(),
                sector: "MARCADOR_USO_SETOR_CONFIDENCIAL".into(),
                purpose: "MARCADOR_USO_FINALIDADE_CONFIDENCIAL".into(),
                notes: "MARCADOR_USO_NOTA_CONFIDENCIAL".into(),
                start: "2031-03-04T09:00".into(),
                end: "2031-03-04T10:00".into(),
                document_id: Some(receipt.document_id),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let backup = dir.path().join("backup.sqlite3");
        db.backup(&backup).unwrap();
        let mut restored = Store::open(&backup).unwrap();
        assert_eq!(
            restored.load_document(receipt.document_id).unwrap().note,
            "MARCADOR_NOTA_CONFIDENCIAL"
        );
        // The backup carries the recursos and their uses, with the link.
        assert_eq!(restored.list_resources().unwrap().len(), 1);
        assert_eq!(
            restored.list_resource_uses().unwrap()[0].document_id,
            Some(receipt.document_id)
        );
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(path).unwrap();
            for marker in [
                c.title.as_str(),
                c.text.as_str(),
                c.document_number.as_str(),
                "MARCADOR_NOTA_CONFIDENCIAL",
                "MARCADOR_MINUTA_CONFIDENCIAL",
                "MARCADOR_ANALISE_CONFIDENCIAL",
                "MARCADOR_RECURSO_CONFIDENCIAL",
                "MARCADOR_LOCAL_CONFIDENCIAL",
                "MARCADOR_TOMBO_CONFIDENCIAL",
                "MARCADOR_RECURSO_NOTA_CONFIDENCIAL",
                "MARCADOR_USO_QUEM_CONFIDENCIAL",
                "MARCADOR_USO_SETOR_CONFIDENCIAL",
                "MARCADOR_USO_FINALIDADE_CONFIDENCIAL",
                "MARCADOR_USO_NOTA_CONFIDENCIAL",
                "2031-03-04T09:00",
            ] {
                assert!(
                    !bytes
                        .windows(marker.len())
                        .any(|window| window == marker.as_bytes()),
                    "plaintext marker found"
                );
            }
        }
        assert!(db.backup(&backup).is_err());
        restored.delete_document(receipt.document_id).unwrap();
        for table in [
            "documents",
            "captures",
            "requests",
            "notes",
            "drafts",
            "analyses",
        ] {
            assert_eq!(
                restored
                    .conn
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }

    #[test]
    fn future_schema_is_rejected_without_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("future.sqlite3");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 42).unwrap();
        drop(conn);
        assert!(Store::open(&path).is_err());
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
    }

    #[test]
    fn search_and_similar_documents_use_decrypted_content_and_prevent_cross_document_derivatives() {
        let (_dir, mut db) = store();
        let c = sample_capture();
        let first = db.import_capture(&c).unwrap();
        let mut related = c.clone();
        related.request_id = uuid::Uuid::new_v4().to_string();
        related.document_number = "SEFAZ-PRO-2026/00002".into();
        related.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00002"
                .into();
        related.text = "Aquisição de papel para escritório e material de expediente.".into();
        let second = db.import_capture(&related).unwrap();
        let mut unrelated = related;
        unrelated.request_id = uuid::Uuid::new_v4().to_string();
        unrelated.document_number = "SEFAZ-PRO-2026/00003".into();
        unrelated.source_url =
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00003"
                .into();
        unrelated.title = "Pavimentação de rodovia".into();
        unrelated.text = "Obra rodoviária, asfalto e ponte de concreto.".into();
        db.import_capture(&unrelated).unwrap();
        db.save_note(first.document_id, "Aquisição ÚNICA de grampeadores")
            .unwrap();
        assert_eq!(
            db.list_documents("unica grampeadores").unwrap()[0].id,
            first.document_id
        );
        assert_eq!(
            db.similar_documents(first.document_id, 5).unwrap()[0].id,
            second.document_id
        );
        assert!(db
            .save_draft(
                first.document_id,
                second.capture_id,
                "resposta",
                "não deve salvar"
            )
            .is_err());
        assert!(db
            .save_analysis(first.document_id, &analysis(second.capture_id))
            .is_err());
    }
}

#[cfg(test)]
mod writer_guard_tests {
    use super::*;
    #[test]
    fn legacy_connections_can_read_but_cannot_discard_new_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guard.sqlite3");
        let mut store = Store::open(&path).unwrap();
        let receipt = store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        let old = Connection::open(&path).unwrap();
        assert_eq!(
            old.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(old
            .execute(
                "UPDATE tasks SET payload=zeroblob(1) WHERE document_id=?1",
                [receipt.document_id]
            )
            .is_err());
        store
            .save_note(receipt.document_id, "Nota protegida atual")
            .unwrap();
        assert_eq!(store.list_tasks().unwrap().len(), 1);
        store.backup(&dir.path().join("backup.sqlite3")).unwrap();
        // The recursos tables are guarded like the others: a connection of an
        // older Ponte (schema below the current one) may read, not write.
        let uid = store
            .save_resource(
                &crate::resources::Resource {
                    name: "Auditório".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(
            old.query_row("SELECT count(*) FROM resources", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(old
            .execute(
                "UPDATE resources SET payload=zeroblob(1) WHERE uid=?1",
                [&uid]
            )
            .is_err());
        assert!(old.execute("DELETE FROM resource_uses", []).is_err());
    }
}

#[cfg(test)]
mod ai_parts_tests {
    use super::*;
    use crate::model::sample_proposed_analysis;

    fn good() -> Analysis {
        sample_proposed_analysis(1)
    }

    fn refused(mutate: impl FnOnce(&mut Analysis), why: &str) {
        let mut analysis = good();
        mutate(&mut analysis);
        let error = validate_analysis(&analysis)
            .err()
            .unwrap_or_else(|| panic!("not refused: {why}"))
            .to_string();
        assert!(!error.is_empty(), "{why}");
    }

    #[test]
    fn an_analysis_with_checked_facts_and_proposals_is_accepted_and_round_trips() {
        let analysis = good();
        validate_analysis(&analysis).unwrap();
        let again: Analysis =
            serde_json::from_str(&serde_json::to_string(&analysis).unwrap()).unwrap();
        validate_analysis(&again).unwrap();
        assert_eq!(again.facts, analysis.facts);
        assert_eq!(again.proposals, analysis.proposals);
        // An analysis written before schema 16 has none of them and still reads.
        let mut old = serde_json::to_value(&analysis).unwrap();
        for key in ["facts", "proposals", "run"] {
            old.as_object_mut().unwrap().remove(key);
        }
        let old: Analysis = serde_json::from_value(old).unwrap();
        assert!(old.facts.is_empty() && old.proposals.is_none() && old.run.is_none());
        validate_analysis(&old).unwrap();
        // And an analysis without them does not even write the keys.
        let plain = serde_json::to_value(&old).unwrap();
        assert!(plain.get("facts").is_none() && plain.get("proposals").is_none());
        // Fields a newer Ponte may add are ignored.
        let mut future = serde_json::to_value(&analysis).unwrap();
        future["facts"][0]["novidade"] = serde_json::json!(1);
        future["proposals"]["tasks"][0]["novidade"] = serde_json::json!(1);
        let _: Analysis = serde_json::from_value(future).unwrap();
    }

    #[test]
    fn facts_are_checked_against_their_own_quote_and_limits() {
        refused(|a| a.facts[1].id = "f1".into(), "repeated id");
        refused(|a| a.facts[0].id = String::new(), "empty id");
        refused(|a| a.facts[0].kind = "palpite".into(), "unknown kind");
        refused(|a| a.facts[0].statement = String::new(), "empty statement");
        refused(|a| a.facts[0].statement = "x".repeat(301), "long statement");
        refused(|a| a.facts[0].quote = "curto".into(), "short quote");
        refused(|a| a.facts[0].quote = "palavra ".repeat(100), "long quote");
        refused(
            |a| a.facts[0].source_id = "C9".into(),
            "source not in the analysis",
        );
        refused(
            |a| {
                a.facts = (0..65)
                    .map(|i| Fact {
                        id: format!("g{i}"),
                        ..a.facts[0].clone()
                    })
                    .collect()
            },
            "too many facts",
        );
        // A checked date the quote does not write.
        refused(
            |a| a.facts[0].date = Some("2026-12-01".into()),
            "date not in the quote",
        );
        // A check without the value, or without the quote check.
        refused(|a| a.facts[0].date = None, "checked date without a date");
        refused(
            |a| a.facts[0].checked.quote = false,
            "checked date, unchecked quote",
        );
        refused(
            |a| a.facts[1].quantity = Some(21),
            "quantity not in the quote",
        );
        refused(
            |a| a.facts[2].time = Some("15:00".into()),
            "time not in the quote",
        );
        refused(
            |a| a.facts[2].end_time = Some("18:00".into()),
            "end not in the quote",
        );
        refused(|a| a.facts[0].date = Some("30/11/2026".into()), "not ISO");
        refused(|a| a.facts[2].time = Some("25:00".into()), "invalid time");
        // An unchecked claim is allowed to stay (shown as "não conferido").
        let mut analysis = good();
        analysis.facts[0].checked.date = false;
        analysis.facts[0].date = None;
        analysis.proposals.as_mut().unwrap().tasks[0].due_fact = None;
        analysis.proposals.as_mut().unwrap().tasks[0].due_date = None;
        analysis.proposals.as_mut().unwrap().tasks[0].due_source = String::new();
        validate_analysis(&analysis).unwrap();
    }

    #[test]
    fn a_source_fact_must_find_its_quote_in_the_material_when_checked() {
        let source = crate::evidence::Source {
            id: "C1F2P1".into(),
            document_id: 1,
            capture_id: 1,
            label: "Anexo".into(),
            file_id: Some(2),
            page: Some(1),
            method: "pdf".into(),
            text: "Anexo: responder até 30/11/2026 ao setor.".into(),
        };
        let mut analysis = good();
        analysis.facts[0].source_id = "C1F2P1".into();
        analysis.materials = vec![source.clone()];
        validate_analysis(&analysis).unwrap();
        analysis.materials[0].text = "Texto sem o trecho".into();
        assert!(validate_analysis(&analysis).is_err());
    }

    #[test]
    fn proposals_cite_existing_checked_facts_and_the_program_set_fields_must_agree() {
        // Task.
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].facts = vec![],
            "no fact",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].facts = vec!["f9".into()],
            "missing fact",
        );
        refused(
            |a| a.facts[0].checked = FactCheck::default(),
            "cites an unchecked quote",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].action = "inventar".into(),
            "action",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].title = String::new(),
            "title",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].title = "t".repeat(161),
            "long title",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].priority = "máxima".into(),
            "priority",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].reason = "r".repeat(601),
            "reason",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].id = "com espaço".into(),
            "id",
        );
        // The deadline of a task.
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].due_fact = None,
            "date without its fact",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].due_date = None,
            "fact without a date",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].due_date = Some("2026-12-01".into()),
            "date different from the fact",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().tasks[0].due_source = "outro trecho qualquer".into(),
            "source different from the quote",
        );
        refused(
            |a| a.facts[0].kind = "assunto".into(),
            "deadline from the wrong kind of fact",
        );
        refused(
            |a| {
                let task = &mut a.proposals.as_mut().unwrap().tasks[0];
                task.due_fact = None;
                task.due_date = None;
            },
            "source without a deadline",
        );
        // More than six tasks, or a repeated proposal id.
        refused(
            |a| {
                let p = a.proposals.as_mut().unwrap();
                let task = p.tasks[0].clone();
                p.tasks = (0..7)
                    .map(|i| TaskProposal {
                        id: format!("t{i}"),
                        ..task.clone()
                    })
                    .collect();
            },
            "seven tasks",
        );
        refused(
            |a| {
                let p = a.proposals.as_mut().unwrap();
                p.attendance.as_mut().unwrap().id = p.tasks[0].id.clone();
            },
            "repeated proposal id",
        );
        // Attendance.
        refused(
            |a| {
                a.proposals
                    .as_mut()
                    .unwrap()
                    .attendance
                    .as_mut()
                    .unwrap()
                    .subject = String::new()
            },
            "subject",
        );
        refused(
            |a| {
                a.proposals
                    .as_mut()
                    .unwrap()
                    .attendance
                    .as_mut()
                    .unwrap()
                    .due_kind = "talvez".into()
            },
            "due kind",
        );
        refused(
            |a| {
                a.proposals
                    .as_mut()
                    .unwrap()
                    .attendance
                    .as_mut()
                    .unwrap()
                    .planned_doc_type = "Poema".into()
            },
            "doc type",
        );
        refused(
            |a| {
                a.proposals
                    .as_mut()
                    .unwrap()
                    .attendance
                    .as_mut()
                    .unwrap()
                    .facts = vec!["f9".into()]
            },
            "fact",
        );
        // Reservation.
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].what = "mesas".into(),
            "what not in the quote",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].what_fact = "f1".into(),
            "what from the wrong fact",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].what_fact = "f9".into(),
            "missing what fact",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].quantity = 0,
            "quantity 0",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].quantity = 30,
            "quantity not said by a fact",
        );
        refused(
            |a| {
                a.facts[1].quote = "reserva de cadeiras brancas".into();
                a.facts[1].quantity = None;
                a.facts[1].checked.quantity = false;
            },
            "quantity not written before the name in the quote of its own fact",
        );
        refused(
            |a| {
                // The number stands in another fact, not in the quote of the
                // resource: it does not count.
                a.facts[1].quote = "reserva de cadeiras brancas".into();
                a.facts[1].quantity = None;
                a.facts[1].checked.quantity = false;
                a.facts[0].quantity = Some(20);
                a.facts[0].checked.quantity = false;
            },
            "quantity from another fact",
        );
        refused(
            |a| a.facts[1].checked.origin = crate::model::Origin::Context,
            "what asked only in the context",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].when_fact = None,
            "start without its fact",
        );
        refused(
            |a| {
                a.proposals.as_mut().unwrap().reservations[0].start =
                    Some("2026-11-12T15:00".into())
            },
            "start differs",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].end = Some("2026-11-12T18:00".into()),
            "end differs",
        );
        refused(
            |a| a.proposals.as_mut().unwrap().reservations[0].when_fact = Some("f1".into()),
            "when from the wrong fact",
        );
        refused(
            |a| a.facts[2].checked.time = false,
            "start from an unchecked time",
        );
        refused(
            |a| {
                let p = a.proposals.as_mut().unwrap();
                p.reservations[0].start = None;
            },
            "end without start",
        );
        refused(
            |a| {
                let p = a.proposals.as_mut().unwrap();
                let r = p.reservations[0].clone();
                p.reservations = (0..5)
                    .map(|i| ReservationProposal {
                        id: format!("r{i}"),
                        ..r.clone()
                    })
                    .collect();
            },
            "five reservations",
        );
        // A reservation may leave the end for the person.
        let mut analysis = good();
        analysis.proposals.as_mut().unwrap().reservations[0].end = None;
        validate_analysis(&analysis).unwrap();
        // One unit needs no fact for the quantity.
        let mut analysis = good();
        let r = &mut analysis.proposals.as_mut().unwrap().reservations[0];
        r.quantity = 1;
        validate_analysis(&analysis).unwrap();
    }

    #[test]
    fn nothing_to_propose_needs_its_reason_and_the_run_has_limits() {
        let mut analysis = good();
        analysis.proposals = Some(Proposals::default());
        assert!(validate_analysis(&analysis).is_err());
        analysis.proposals = Some(Proposals {
            nothing_reason: "O documento é só para ciência.".into(),
            ..Proposals::default()
        });
        validate_analysis(&analysis).unwrap();
        analysis.proposals = Some(Proposals {
            nothing_reason: "x".repeat(601),
            ..Proposals::default()
        });
        assert!(validate_analysis(&analysis).is_err());
        let mut analysis = good();
        analysis.run.as_mut().unwrap().steps[0].role = "redator".into();
        assert!(validate_analysis(&analysis).is_err());
        let mut analysis = good();
        analysis.run.as_mut().unwrap().steps[0].refused = vec!["m".repeat(301)];
        assert!(validate_analysis(&analysis).is_err());
    }

    #[test]
    fn the_store_saves_and_reads_back_an_analysis_with_proposals() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("a.sqlite3")).unwrap();
        let receipt = store.import_capture(&sample_proposed_capture()).unwrap();
        let analysis = sample_proposed_analysis(receipt.capture_id);
        store.save_analysis(receipt.document_id, &analysis).unwrap();
        let loaded = store
            .load_document(receipt.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert_eq!(loaded.facts, analysis.facts);
        assert_eq!(loaded.proposals, analysis.proposals);
        assert_eq!(loaded.run, analysis.run);
        // The document is checked again at the door: a library whose document
        // does not write the quotes keeps the facts unchecked and the
        // proposals that stood on them are gone.
        let other = store
            .import_capture(&{
                let mut other = sample_capture();
                other.document_number = "SEFAZ-PRO-2026/00002".into();
                other.source_url = "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc?sigla=SEFAZ-PRO-2026%2F00002".into();
                other
            })
            .unwrap();
        let tampered = sample_proposed_analysis(other.capture_id);
        store.save_analysis(other.document_id, &tampered).unwrap();
        let kept = store
            .load_document(other.document_id)
            .unwrap()
            .analysis
            .unwrap();
        assert!(kept
            .facts
            .iter()
            .all(|f| !f.checked.quote && f.date.is_none()));
        let proposals = kept.proposals.unwrap();
        assert!(proposals.tasks.is_empty() && proposals.reservations.is_empty());
        assert!(kept.deadline_candidate.is_none());
        // A claim that cannot be re-derived is refused at the door.
        let mut forged = analysis;
        forged.facts[0].date = Some("2026-01-01".into());
        assert!(store.save_analysis(receipt.document_id, &forged).is_err());
    }
}

#[cfg(test)]
mod proposal_id_tests {
    use super::*;

    #[test]
    fn records_made_from_a_proposal_keep_its_id_and_refuse_a_malformed_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("p.sqlite3")).unwrap();
        let mut task = crate::tasks::Task::standalone();
        task.title = "Responder o ofício".into();
        task.action = "responder".into();
        task.proposal_id = "com espaço".into();
        assert!(store.save_task(&task).is_err());
        task.proposal_id = "a1b2c3d4e5f60718293a4b5c6d7e8f90".into();
        let id = store.save_task(&task).unwrap();
        let saved = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        assert_eq!(saved.proposal_id, task.proposal_id);
        // A task of today carries no `proposal_id` in its sealed payload.
        let plain = crate::tasks::Task::standalone();
        assert!(serde_json::to_value(&plain)
            .unwrap()
            .get("proposal_id")
            .is_none());
        let old: crate::tasks::Task =
            serde_json::from_value(serde_json::to_value(&plain).unwrap()).unwrap();
        assert!(old.proposal_id.is_empty());

        let mut attendance = crate::saiop::SaiopAttendance::new_manual();
        attendance.subject = "Pedido de cadeiras".into();
        attendance.proposal_ids = vec!["x".repeat(65)];
        assert!(store.save_saiop_attendance(&attendance, None).is_err());
        attendance.proposal_ids = (0..9).map(|n| format!("p{n}")).collect();
        assert!(store.save_saiop_attendance(&attendance, None).is_err());
        attendance.proposal_ids = vec!["b1b2c3d4e5f60718293a4b5c6d7e8f91".into()];
        let id = store.save_saiop_attendance(&attendance, None).unwrap();
        let saved = store
            .list_saiop_attendances()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap();
        assert_eq!(saved.proposal_ids, attendance.proposal_ids);

        let mut resource = crate::resources::Resource {
            name: "Sala de reuniões".into(),
            quantity: 1,
            ..Default::default()
        };
        resource.uid = String::new();
        let resource_uid = store.save_resource(&resource, None).unwrap();
        let mut item = crate::resources::ResourceUse {
            resource_uid,
            who: "Servidor A".into(),
            start: "2026-11-12T14:00".into(),
            end: "2026-11-12T17:00".into(),
            proposal_id: "não vale!".into(),
            ..Default::default()
        };
        assert!(store.save_resource_use(&item, None).is_err());
        item.proposal_id = "c1b2c3d4e5f60718293a4b5c6d7e8f92".into();
        let uid = store.save_resource_use(&item, None).unwrap();
        let saved = store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.uid == uid)
            .unwrap();
        assert_eq!(saved.proposal_id, item.proposal_id);
        // The proposal id is part of what `same_content` compares.
        let mut other = saved.clone();
        other.proposal_id.clear();
        assert!(!saved.same_content(&other));
    }
}

#[cfg(test)]
mod reopen_tests {
    use super::*;

    /// What another connection sees move when a library is opened again.
    fn stamp_seen_by(observer: &Store) -> (i64, i64) {
        observer.library_stamp().unwrap()
    }

    #[test]
    fn opening_a_current_library_again_commits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reopen.sqlite3");
        // The first opening creates the library; a document makes the
        // migrations and the juntada links have something to look at.
        let mut first = Store::open(&path).unwrap();
        first.import_capture(&sample_capture()).unwrap();
        drop(first);
        let observer = Store::open(&path).unwrap();
        let before = stamp_seen_by(&observer);
        let a = Store::open(&path).unwrap();
        let b = Store::open_service(&path).unwrap();
        drop((a, b));
        assert_eq!(
            stamp_seen_by(&observer),
            before,
            "an opening of an up-to-date library committed something"
        );
    }

    fn guard_sql(store: &Store, name: &str) -> Option<String> {
        store
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?1",
                [name],
                |r| r.get(0),
            )
            .optional()
            .unwrap()
    }

    #[test]
    fn missing_or_altered_guards_are_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("guards.sqlite3");
        let store = Store::open(&path).unwrap();
        let expected = Store::expected_guards(&library_tables(&store.conn).unwrap());
        assert!(expected.len() > 200, "{}", expected.len());
        // What is on file is exactly what is expected (otherwise every
        // opening would rewrite them).
        for (name, sql) in &expected {
            let on_file = guard_sql(&store, name).unwrap_or_default();
            assert_eq!(on_file.trim_end_matches(';'), sql.trim_end_matches(';'));
        }
        // Dropped.
        store
            .conn
            .execute_batch(
                "DROP TRIGGER ponte_guard_tasks_update; DROP TRIGGER ponte_item_active_tasks;",
            )
            .unwrap();
        // Altered: an older Ponte writes the unversioned guard with its own
        // number.
        store
            .conn
            .execute_batch(
                "DROP TRIGGER ponte_guard_notes_insert; CREATE TRIGGER ponte_guard_notes_insert BEFORE INSERT ON notes BEGIN SELECT CASE WHEN ponte_client_schema() < 1 THEN RAISE(ABORT,'x') END; END;",
            )
            .unwrap();
        drop(store);
        let again = Store::open_service(&path).unwrap();
        for (name, sql) in &expected {
            let on_file = guard_sql(&again, name).unwrap_or_default();
            assert_eq!(
                on_file.trim_end_matches(';'),
                sql.trim_end_matches(';'),
                "{name}"
            );
        }
        // And once they are back, the next opening leaves the library alone.
        let observer = Store::open(&path).unwrap();
        let before = stamp_seen_by(&observer);
        drop(Store::open_service(&path).unwrap());
        assert_eq!(stamp_seen_by(&observer), before);
    }
}

#[cfg(test)]
mod pragma_tests {
    use super::*;

    #[test]
    fn the_page_cache_is_64_mb_and_the_durability_pragmas_stay() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("p.sqlite3")).unwrap();
        let pragma = |name: &str| -> i64 {
            store
                .conn
                .pragma_query_value(None, name, |r| r.get(0))
                .unwrap()
        };
        assert_eq!(pragma("cache_size"), -65536);
        assert_eq!(pragma("synchronous"), 2, "FULL");
        assert_eq!(pragma("secure_delete"), 1);
        let mode: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
    }
}
