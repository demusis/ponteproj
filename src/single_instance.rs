//! One window per library. A second start hands its request (open this
//! document, or just come to the front) to the window already open and
//! leaves, instead of opening another window over the same library.
//!
//! The first window keeps `janela.lock` open without sharing; a later start
//! cannot open it, writes `janela-pedido.txt` and waits for the window to
//! take it. The request holds an action and a local id, never content.
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "janela.lock";
const REQUEST_FILE: &str = "janela-pedido.txt";
/// How long a second start waits for the open window to take the request
/// before opening a window of its own, as older versions did.
const HANDOFF_WAIT: Duration = Duration::from_secs(4);

/// What a start asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Come to the front.
    Focus,
    /// Come to the front showing this document.
    Document(i64),
    /// Come to the front on the Modelos area.
    Templates,
}

impl Request {
    fn encode(self) -> String {
        match self {
            Self::Focus => "janela".to_owned(),
            Self::Document(id) => format!("documento {id}"),
            Self::Templates => "modelos".to_owned(),
        }
    }

    fn decode(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let request = match (words.next()?, words.next()) {
            ("janela", None) => Self::Focus,
            ("modelos", None) => Self::Templates,
            ("documento", Some(id)) => Self::Document(id.parse().ok().filter(|id| *id > 0)?),
            _ => return None,
        };
        words.next().is_none().then_some(request)
    }
}

/// Held by the window for as long as it lives; the system releases it when
/// the process ends, however it ends.
pub struct Guard {
    _lock: File,
}

pub(crate) fn open_exclusive(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // No sharing: a second open fails while this handle lives.
        options.share_mode(0);
    }
    options.open(path)
}

/// What a start found about the window of this library.
pub enum Window {
    /// No other window: this start is the window.
    Mine(Guard),
    /// Another window holds the library.
    Other,
    /// The lock could not be used (permissions, a locked folder): this start
    /// opens its window as older versions did, without answering requests.
    Unknown,
}

pub fn acquire(data_dir: &Path) -> Window {
    match open_exclusive(&data_dir.join(LOCK_FILE)) {
        Ok(lock) => Window::Mine(Guard { _lock: lock }),
        // ERROR_SHARING_VIOLATION: the file is open in another process.
        Err(error) if cfg!(windows) && error.raw_os_error() == Some(32) => Window::Other,
        Err(_) => Window::Unknown,
    }
}

/// Opened, shared, by every window for as long as it lives, whether or not
/// it got `janela.lock` (a window that opened after an unanswered hand-over,
/// one whose lock could not be used, the pictures of the screens). A
/// command that does the window's work (`--sync`) opens it without sharing:
/// it cannot while any window lives, and no window can while it runs.
const PRESENCE_FILE: &str = crate::recovery::PRESENCE_LOCK;
/// Held by such a command, beside the other two; it carries who the command
/// is (process, start, deadline), which a window can read while it runs.
const COMMAND_LOCK: &str = "comando-sincronizar.lock";
/// How long a window that starts while such a command runs waits for it
/// before saying so and leaving.
pub const COMMAND_WAIT: Duration = Duration::from_secs(30);
/// A lock found busy is tried again this many times, this far apart, before
/// the answer is given: another process may only be looking at it.
const BUSY_TRIES: u32 = 10;
const BUSY_PAUSE: Duration = Duration::from_millis(100);

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;

fn open_sharing(path: &Path, share: u32) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(share);
    }
    #[cfg(not(windows))]
    let _ = share;
    options.open(path)
}

/// ERROR_SHARING_VIOLATION: the file is open in another process in a way
/// that excludes this opening.
fn taken(error: &std::io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(32)
}

/// A window's share of `janelas.lock`, released with the process.
pub struct Presence {
    _file: File,
}

/// What a window found when it asked to be present.
pub enum PresenceStart {
    Held(Presence),
    /// A command (`--sync`) holds the library in the window's place.
    Command,
    /// The file could not be used (permissions, a locked folder).
    Unknown,
}

/// The window's share of `janelas.lock` (many windows hold it together).
pub fn hold_presence(data_dir: &Path) -> PresenceStart {
    // Something that only looks at the file, or a command ending in this
    // instant, holds it for a moment: tried again before the window opens
    // without presence for its whole life.
    let mut tries = 0;
    loop {
        tries += 1;
        match presence_once(data_dir) {
            PresenceStart::Unknown if tries < BUSY_TRIES => std::thread::sleep(BUSY_PAUSE),
            other => return other,
        }
    }
}

fn presence_once(data_dir: &Path) -> PresenceStart {
    match open_sharing(
        &data_dir.join(PRESENCE_FILE),
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    ) {
        Ok(file) => PresenceStart::Held(Presence { _file: file }),
        // Only a command that really holds its own lock: anything else that
        // holds the file (a cloud client, an antivirus) lets the window open
        // without presence, as `janela.lock` does.
        Err(error) if taken(&error) && command_lock_held(data_dir) => PresenceStart::Command,
        Err(_) => PresenceStart::Unknown,
    }
}

/// Whether a command holds `comando-sincronizar.lock` now: it keeps the file
/// open to writing for nobody else, so opening it to write fails.
fn command_lock_held(data_dir: &Path) -> bool {
    match OpenOptions::new()
        .write(true)
        .open(data_dir.join(COMMAND_LOCK))
    {
        Ok(_) => false,
        Err(error) => taken(&error),
    }
}

/// [`hold_presence`] again and again while a command runs, up to `limit`.
pub fn wait_for_presence(data_dir: &Path, limit: Duration) -> PresenceStart {
    let started = Instant::now();
    loop {
        match hold_presence(data_dir) {
            PresenceStart::Command if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(200))
            }
            other => return other,
        }
    }
}

/// Who the running command is, as it wrote itself in its lock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandInfo {
    pub pid: u32,
    /// RFC 3339, local time.
    pub started_at: String,
    /// When it ends by itself at the latest (RFC 3339, local time).
    pub deadline: String,
}

impl CommandInfo {
    /// This process, started now, ending by itself within `limit`.
    pub fn now(limit: Duration) -> Self {
        let now = chrono::Local::now();
        let end = now + chrono::Duration::from_std(limit).unwrap_or_default();
        Self {
            pid: std::process::id(),
            started_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            deadline: end.to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        }
    }

    fn encode(&self) -> String {
        format!(
            "pid={}\ninicio={}\nprazo={}\n",
            self.pid, self.started_at, self.deadline
        )
    }

    fn decode(text: &str) -> Option<Self> {
        let mut info = Self::default();
        for line in text.lines() {
            match line.split_once('=')? {
                ("pid", value) => info.pid = value.trim().parse().ok()?,
                ("inicio", value) => info.started_at = value.trim().to_owned(),
                ("prazo", value) => info.deadline = value.trim().to_owned(),
                _ => {}
            }
        }
        (info.pid != 0).then_some(info)
    }
}

/// What the running command wrote of itself: `None` when no command holds
/// its lock now (what a finished one left is never named) or nothing could be
/// read.
pub fn command_info(data_dir: &Path) -> Option<CommandInfo> {
    let text = std::fs::read_to_string(data_dir.join(COMMAND_LOCK)).ok()?;
    if !command_lock_held(data_dir) {
        return None;
    }
    CommandInfo::decode(&text)
}

/// What a window says when a command still holds the library after
/// [`COMMAND_WAIT`]: which process it is and how to end it.
pub fn command_message(data_dir: &Path) -> String {
    let clock = |at: &str| {
        chrono::DateTime::parse_from_rfc3339(at)
            .map(|t| t.format("%H:%M").to_string())
            .unwrap_or_else(|_| at.to_owned())
    };
    match command_info(data_dir) {
        Some(info) => format!(
            "O Ponte está sincronizando pela linha de comando (ponteproj.exe --sync ou --revise-plan, processo {pid}, desde {start}) e ainda não terminou; ele termina sozinho até {end}. Abra o Ponte de novo depois disso. Para encerrá-lo antes, finalize no Gerenciador de Tarefas o ponteproj.exe de PID {pid} (aba Detalhes) ou rode: taskkill /PID {pid}",
            pid = info.pid,
            start = clock(&info.started_at),
            end = clock(&info.deadline),
        ),
        None => "O Ponte está sincronizando pela linha de comando (ponteproj.exe --sync ou --revise-plan) e ainda não terminou. Abra o Ponte de novo daqui a pouco; para encerrá-lo antes, finalize o ponteproj.exe no Gerenciador de Tarefas.".to_owned(),
    }
}

/// A command holds the library in the window's place: `janela.lock`,
/// `janelas.lock` (no window lives, none can start) and its own lock. The
/// fields are released in this order, its own lock last, so that a window
/// never finds the window's locks taken and the command gone.
pub struct CommandGuard {
    _window: File,
    _presence: File,
    _command: File,
}

/// What a command found when it asked for the library.
pub enum CommandStart {
    /// No window and no other command: the command holds the library.
    Ready(CommandGuard),
    /// A window of this library is open (with or without `janela.lock`).
    WindowOpen,
    /// Another command holds it.
    CommandRunning,
    /// The locks could not be used (permissions, a locked folder): nobody
    /// can tell whether a window is open.
    Unknown(String),
}

/// Takes the command's own lock (and writes `info` in it), then
/// `janelas.lock` and `janela.lock` without sharing. A lock found taken is
/// tried again a few times before the answer.
pub fn acquire_for_command(data_dir: &Path, info: &CommandInfo) -> CommandStart {
    let mut tries = 0;
    loop {
        tries += 1;
        match try_command(data_dir, info) {
            CommandStart::WindowOpen | CommandStart::CommandRunning if tries < BUSY_TRIES => {
                std::thread::sleep(BUSY_PAUSE)
            }
            other => return other,
        }
    }
}

fn try_command(data_dir: &Path, info: &CommandInfo) -> CommandStart {
    // Readable by a window (which names the process), never by a second
    // command (which opens it to write).
    let mut command = match open_sharing(&data_dir.join(COMMAND_LOCK), FILE_SHARE_READ) {
        Ok(file) => file,
        Err(error) if taken(&error) => return CommandStart::CommandRunning,
        Err(error) => return CommandStart::Unknown(error.to_string()),
    };
    {
        use std::io::Write;
        if let Err(error) = command
            .set_len(0)
            .and_then(|_| command.write_all(info.encode().as_bytes()))
            .and_then(|_| command.flush())
        {
            return CommandStart::Unknown(error.to_string());
        }
    }
    // A command that does not get the library leaves no name behind.
    let give_up = |command: File, answer: CommandStart| {
        let _ = command.set_len(0);
        answer
    };
    let presence = match open_exclusive(&data_dir.join(PRESENCE_FILE)) {
        Ok(file) => file,
        Err(error) if taken(&error) => return give_up(command, CommandStart::WindowOpen),
        Err(error) => return give_up(command, CommandStart::Unknown(error.to_string())),
    };
    match open_exclusive(&data_dir.join(LOCK_FILE)) {
        Ok(window) => CommandStart::Ready(CommandGuard {
            _window: window,
            _presence: presence,
            _command: command,
        }),
        Err(error) if taken(&error) => give_up(command, CommandStart::WindowOpen),
        Err(error) => give_up(command, CommandStart::Unknown(error.to_string())),
    }
}

fn request_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REQUEST_FILE)
}

/// Leaves the request for the open window and waits for it to be taken.
/// False when nobody took it (the caller then opens its own window).
pub fn hand_over(data_dir: &Path, request: Request) -> bool {
    let path = request_path(data_dir);
    let temporary = data_dir.join(format!("{REQUEST_FILE}.{}", std::process::id()));
    if std::fs::write(&temporary, request.encode()).is_err()
        || std::fs::rename(&temporary, &path).is_err()
    {
        let _ = std::fs::remove_file(&temporary);
        return false;
    }
    let started = Instant::now();
    while started.elapsed() < HANDOFF_WAIT {
        if !path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(&path);
    false
}

/// Whether another start left a request that nobody took yet (a look at the
/// file, nothing is read or removed).
pub fn request_pending(data_dir: &Path) -> bool {
    request_path(data_dir).exists()
}

/// The request another start left, if any; taking it removes it. A request
/// that cannot be taken away is not acted on (it would be acted on forever).
pub fn take_request(data_dir: &Path) -> Option<Request> {
    let path = request_path(data_dir);
    if !path.exists() {
        return None;
    }
    let taken = data_dir.join(format!("{REQUEST_FILE}.lido.{}", std::process::id()));
    std::fs::rename(&path, &taken).ok()?;
    let text = std::fs::read_to_string(&taken);
    let _ = std::fs::remove_file(&taken);
    Request::decode(&text.ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_survive_the_file_and_garbage_is_refused() {
        for request in [Request::Focus, Request::Templates, Request::Document(42)] {
            assert_eq!(Request::decode(&request.encode()), Some(request));
        }
        for bad in [
            "",
            "documento",
            "documento x",
            "documento -3",
            "documento 0",
            "documento 1 2",
            "janela 1",
            "outra coisa",
        ] {
            assert_eq!(Request::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_pending_request_is_seen_without_taking_it() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!request_pending(dir.path()));
        std::fs::write(request_path(dir.path()), Request::Focus.encode()).unwrap();
        assert!(request_pending(dir.path()));
        // Looking does not take it.
        assert!(request_pending(dir.path()));
        assert_eq!(take_request(dir.path()), Some(Request::Focus));
        assert!(!request_pending(dir.path()));
    }
    #[test]
    fn a_request_is_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(take_request(dir.path()), None);
        std::fs::write(request_path(dir.path()), Request::Document(7).encode()).unwrap();
        assert_eq!(take_request(dir.path()), Some(Request::Document(7)));
        assert_eq!(take_request(dir.path()), None);
    }

    #[cfg(windows)]
    #[test]
    fn only_one_window_holds_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path());
        assert!(matches!(first, Window::Mine(_)));
        assert!(matches!(acquire(dir.path()), Window::Other));
        drop(first);
        assert!(matches!(acquire(dir.path()), Window::Mine(_)));
    }

    #[test]
    fn an_unanswered_request_is_withdrawn() {
        // Nobody takes it: the caller is told, and nothing is left behind.
        let dir = tempfile::tempdir().unwrap();
        let taker = {
            let path = dir.path().to_path_buf();
            std::thread::spawn(move || {
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(3) {
                    if let Some(request) = take_request(&path) {
                        return Some(request);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                None
            })
        };
        assert!(hand_over(dir.path(), Request::Focus));
        assert_eq!(taker.join().unwrap(), Some(Request::Focus));
        assert!(!request_path(dir.path()).exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_presence_file_held_for_a_moment_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PRESENCE_FILE);
        let held = open_exclusive(&path).unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        assert!(matches!(hold_presence(dir.path()), PresenceStart::Held(_)));
        releaser.join().unwrap();
    }
}
