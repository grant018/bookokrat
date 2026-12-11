//! One reader at a time. Two would truncate each other's log and overwrite
//! each other's bookmarks and session, so the first to start holds a lock in
//! the state folder, and a later start hands the file it was given to that
//! one and exits. Test runs keep their own state folder, so they never meet
//! a reader started by hand.
//!
//! macOS starts no second copy: it asks the running app to open the file
//! (a book opened from the Finder), which arrives here the same way.

use serde::Serialize;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

/// Maximum bytes accepted over the local single-instance IPC socket.
const MAX_IPC_BYTES: u64 = 16 * 1024;

/// What a later start, or the system, asked the running reader to open.
#[derive(Clone, Serialize)]
pub struct OpenRequest {
    pub path: String,
    pub is_file: bool,
}

/// Requests not yet taken by the page. Kept in a queue rather than a single
/// slot so opening multiple books at once (e.g. from Finder) does not drop
/// earlier files.
static PENDING: Mutex<VecDeque<OpenRequest>> = Mutex::new(VecDeque::new());

/// The next request waiting for the page, if any; each is taken once.
pub fn take() -> Option<OpenRequest> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
}

/// Brings the window forward and, given a path, keeps it for the page and
/// tells the page to take it.
pub fn deliver(app: &AppHandle, path: Option<PathBuf>) {
    if let Some(window) = app.webview_windows().into_values().next() {
        let _ = window.unminimize();
        let _ = window.show();
        if let Err(e) = window.set_focus() {
            log::error!("Failed to bring the reader forward: {e}");
        }
    }
    let Some(path) = path else {
        return;
    };
    log::info!("Asked to open {path:?}");
    let request = OpenRequest {
        is_file: crate::shelf::is_book(&path),
        path: path.to_string_lossy().into_owned(),
    };
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(request);
    if let Err(e) = app.emit("open-request", ()) {
        log::error!("Failed to pass an open request to the page: {e}");
    }
}

/// Held for as long as this reader runs.
pub struct Instance {
    _lock: File,
    pub socket: PathBuf,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub enum Claim {
    /// This is the only reader; `None` when the lock could not be made.
    First(Option<Instance>),
    /// Another reader is running and has been handed the file.
    Second,
}

fn state_dir() -> Option<PathBuf> {
    let log = bookokrat::library::resolve_log_path().ok()?;
    log.parent().map(Path::to_path_buf)
}

/// The socket (Unix) or port/token file (Windows) for the reader using
/// `state_dir`. On Unix it lives in `XDG_RUNTIME_DIR` or a private `0700`
/// user-owned subdirectory of the temp folder.
fn socket_path(state_dir: &Path) -> PathBuf {
    let slug = bookokrat::library::library_slug(state_dir);
    let hash = slug.split('_').next().unwrap_or("default");
    #[cfg(unix)]
    {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(|| {
                // SAFETY: geteuid is a plain, side-effect-free syscall.
                let uid = unsafe { libc::geteuid() };
                let private = std::env::temp_dir().join(format!("bookokrat-reader-{uid}"));
                let _ = std::fs::create_dir_all(&private);
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700));
                private
            });
        dir.join(format!("bookokrat-reader-{hash}.sock"))
    }
    #[cfg(not(unix))]
    {
        state_dir.join(format!("reader-{hash}.ipc"))
    }
}

/// Becomes the running reader, or passes `target` to the one already running.
/// Runs before logging starts, since starting it empties the log.
pub fn claim(target: Option<&Path>) -> Claim {
    let Some(dir) = state_dir() else {
        return Claim::First(None);
    };
    let lock = match OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("reader.lock"))
    {
        Ok(file) => file,
        Err(_) => return Claim::First(None),
    };
    let socket = socket_path(&dir);
    match lock.try_lock() {
        Ok(()) => Claim::First(Some(Instance {
            _lock: lock,
            socket,
        })),
        Err(TryLockError::WouldBlock) => {
            hand_over(&socket, target);
            Claim::Second
        }
        Err(TryLockError::Error(_)) => Claim::First(None),
    }
}

#[cfg(unix)]
fn hand_over(socket: &Path, target: Option<&Path>) {
    use std::io::Write;
    let text = target
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Retry briefly in case the first instance acquired the lock and is still
    // binding its socket during startup.
    for attempt in 0..20 {
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(mut stream) => {
                let _ = stream.write_all(text.as_bytes());
                return;
            }
            Err(_) if attempt < 19 => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => return,
        }
    }
}

#[cfg(not(unix))]
fn hand_over(ipc_file: &Path, target: Option<&Path>) {
    use std::io::Write;
    let text = target
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_default();
    for attempt in 0..20 {
        if let Ok(info) = std::fs::read_to_string(ipc_file)
            && let Some((port_str, token)) = info.trim().split_once(':')
            && let Ok(port) = port_str.parse::<u16>()
            && let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port))
        {
            let _ = write!(stream, "{token}\n{text}");
            return;
        }
        if attempt < 19 {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

/// Takes what later starts hand over: brings the window forward and asks
/// the page to open the file, if one was named.
#[cfg(unix)]
pub fn listen(socket: PathBuf, app: AppHandle) {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    // Left behind by a reader that did not exit cleanly; the lock says no
    // other reader is using it.
    let _ = std::fs::remove_file(&socket);
    let listener = match UnixListener::bind(&socket) {
        Ok(listener) => listener,
        Err(e) => {
            log::error!("Failed to listen on {socket:?}: {e}");
            return;
        }
    };
    let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    log::error!("Failed to accept a later start of the reader: {e}");
                    continue;
                }
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut text = String::new();
            if let Err(e) = stream.take(MAX_IPC_BYTES).read_to_string(&mut text) {
                log::error!("Failed to read what a later start asked for: {e}");
                continue;
            }
            deliver(&app, (!text.is_empty()).then(|| PathBuf::from(text)));
        }
    });
}

#[cfg(not(unix))]
pub fn listen(ipc_file: PathBuf, app: AppHandle) {
    use std::io::Read;
    use std::net::TcpListener;

    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(e) => {
            log::error!("Failed to bind local IPC listener: {e}");
            return;
        }
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let token = format!(
        "{:x}-{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    if let Err(e) = crate::place::write_whole(&ipc_file, &format!("{}:{token}", addr.port())) {
        log::error!("Failed to write IPC endpoint {ipc_file:?}: {e}");
        return;
    }
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(e) => {
                    log::error!("Failed to accept a later start of the reader: {e}");
                    continue;
                }
            };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut buf = String::new();
            if let Err(e) = stream.take(MAX_IPC_BYTES).read_to_string(&mut buf) {
                log::error!("Failed to read what a later start asked for: {e}");
                continue;
            }
            let Some((got_token, rest)) = buf.split_once('\n') else {
                continue;
            };
            if got_token != token {
                continue;
            }
            deliver(&app, (!rest.is_empty()).then(|| PathBuf::from(rest)));
        }
    });
}
