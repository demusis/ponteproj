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

/// Held by a command that does the window's work without a window
/// (`--sync`), beside `janela.lock`.
const COMMAND_LOCK: &str = "comando-sincronizar.lock";
/// How long a window that starts while such a command runs waits for it
/// before saying so and leaving.
pub const COMMAND_WAIT: Duration = Duration::from_secs(30);

/// A command holds the library in the window's place: `janela.lock` (so no
/// window opens on it) and `comando-sincronizar.lock` (so a window that
/// finds `janela.lock` taken knows it is a command, which does not answer
/// requests, and waits instead of opening beside it). The system releases
/// both when the process ends, however it ends.
pub struct CommandGuard {
    _command: File,
    _window: File,
}

/// What a command found when it asked for the library.
pub enum CommandStart {
    /// No window and no other command: the command holds the library.
    Ready(CommandGuard),
    /// A window of this library is open.
    WindowOpen,
    /// Another command holds it.
    CommandRunning,
    /// The locks could not be used (permissions, a locked folder): nobody
    /// can tell whether a window is open.
    Unknown(String),
}

/// Takes the command lock, then the window lock (a window that takes its
/// lock in between makes this command stop, never both run).
pub fn acquire_for_command(data_dir: &Path) -> CommandStart {
    let busy = |error: &std::io::Error| cfg!(windows) && error.raw_os_error() == Some(32);
    let command = match open_exclusive(&data_dir.join(COMMAND_LOCK)) {
        Ok(file) => file,
        Err(error) if busy(&error) => return CommandStart::CommandRunning,
        Err(error) => return CommandStart::Unknown(error.to_string()),
    };
    match open_exclusive(&data_dir.join(LOCK_FILE)) {
        Ok(window) => CommandStart::Ready(CommandGuard {
            _command: command,
            _window: window,
        }),
        Err(error) if busy(&error) => CommandStart::WindowOpen,
        Err(error) => CommandStart::Unknown(error.to_string()),
    }
}

/// Whether a command holds the library in the window's place now.
pub fn command_running(data_dir: &Path) -> bool {
    match open_exclusive(&data_dir.join(COMMAND_LOCK)) {
        Ok(_) => false,
        Err(error) => cfg!(windows) && error.raw_os_error() == Some(32),
    }
}

/// A window that found the library held by a command: waits up to `limit`
/// for the command to end and then takes the window lock. `None` when the
/// command still runs (or a window took the library meanwhile).
pub fn wait_for_command(data_dir: &Path, limit: Duration) -> Option<Guard> {
    let started = Instant::now();
    loop {
        if let Window::Mine(guard) = acquire(data_dir) {
            return Some(guard);
        }
        if started.elapsed() >= limit || !command_running(data_dir) {
            // A window holds it now: the caller hands its request over.
            return match acquire(data_dir) {
                Window::Mine(guard) => Some(guard),
                _ => None,
            };
        }
        std::thread::sleep(Duration::from_millis(200));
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
}
