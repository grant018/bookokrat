//! Shared application state, concurrency guards, and book metadata caching.

use crate::{epub, lookup, pdf, place, shelf};
use bookokrat::book_manager::{BookFormat, BookManager};
use bookokrat::settings::{RuntimeSettings, Settings};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Condvar, Mutex, MutexGuard};
use tauri::{AppHandle, Manager};

/// Simple counting semaphore for bounding parallel cover decode/render jobs
/// without pulling in extra dependencies.
pub(crate) struct Permits {
    available: Mutex<usize>,
    ready: Condvar,
}

impl Permits {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            available: Mutex::new(max),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn acquire(&self) -> PermitGuard<'_> {
        let mut avail = self.available.lock().unwrap_or_else(|e| e.into_inner());
        while *avail == 0 {
            avail = self.ready.wait(avail).unwrap_or_else(|e| e.into_inner());
        }
        *avail -= 1;
        PermitGuard { permits: self }
    }
}

pub(crate) struct PermitGuard<'a> {
    permits: &'a Permits,
}

impl Drop for PermitGuard<'_> {
    fn drop(&mut self) {
        let mut avail = self
            .permits
            .available
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *avail += 1;
        self.permits.ready.notify_one();
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct BookDetails {
    pub(crate) title: Option<String>,
    pub(crate) author: Option<String>,
    pub(crate) cover: bool,
}

#[derive(Default)]
pub(crate) struct DetailsCache {
    loaded: bool,
    pub(crate) entries: HashMap<String, CachedDetails>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedDetails {
    pub(crate) len: u64,
    pub(crate) modified_secs: u64,
    pub(crate) modified_nanos: u32,
    pub(crate) details: BookDetails,
}

pub(crate) type FileStamp = (u64, u64, u32);

pub(crate) fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

fn details_cache_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_cache_dir()
        .ok()
        .map(|dir| dir.join("book_details.json"))
}

impl DetailsCache {
    pub(crate) fn ensure_loaded(&mut self, app: &AppHandle) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(path) = details_cache_path(app) else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        if let Ok(entries) = serde_json::from_str::<HashMap<String, CachedDetails>>(&text) {
            self.entries = entries;
        }
    }

    pub(crate) fn save(&self, app: &AppHandle) {
        let Some(path) = details_cache_path(app) else {
            return;
        };
        if let Ok(text) = serde_json::to_string(&self.entries)
            && let Err(e) = place::write_whole(&path, &text)
        {
            log::warn!("Failed to write the book details cache at {path:?}: {e}");
        }
    }
}

pub(crate) struct AppState {
    pub(crate) library: shelf::Library,
    pub(crate) open_path: Option<String>,
    #[cfg_attr(not(feature = "test-harness"), allow(dead_code))]
    pub(crate) perf_out: Option<PathBuf>,
    /// A replay script for automated visual checks: a JSON list of steps the
    /// frontend plays back (key presses, pauses, screenshots) before quitting.
    pub(crate) script: Option<PathBuf>,
    pub(crate) book: Mutex<Option<epub::OpenBook>>,
    pub(crate) pdf: pdf::Shared,
    /// Serializes open-book transitions so `book` and `pdf` are never both `Some`.
    pub(crate) open_lock: Mutex<()>,
    /// Monotonic counter identifying the latest `open_book` request.
    pub(crate) open_seq: AtomicU64,
    /// Single-flight lock preventing duplicate concurrent full-book indexing.
    pub(crate) indexing: Mutex<()>,
    /// Bounds concurrent cover decoding/rendering tasks.
    pub(crate) cover_permits: Permits,
    pub(crate) lookups: lookup::Running,
    pub(crate) details_cache: Mutex<DetailsCache>,
}

impl AppState {
    pub(crate) fn from_env() -> Self {
        let target = std::env::args().skip(1).find(|a| !a.starts_with('-'));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let library = shelf::Library::load();
        // A book or folder the reader is started with goes on the shelf
        // without walking every existing folder during cold startup.
        // Without a book to open, the one open last time comes back.
        let target = target.map(|t| absolute(&cwd, &t));
        if let Some(path) = &target
            && let Err(e) = library.add_quiet(std::slice::from_ref(path))
        {
            log::error!("Failed to add {path:?} to the library: {e}");
        }
        let open_path = target
            .filter(|path| shelf::is_book(path))
            .or_else(|| place::resume_target().map(PathBuf::from));
        #[cfg(feature = "test-harness")]
        let (perf_out, script) = (
            std::env::var_os("BOOKOKRAT_READER_PERF").map(PathBuf::from),
            std::env::var_os("BOOKOKRAT_READER_SCRIPT").map(PathBuf::from),
        );
        #[cfg(not(feature = "test-harness"))]
        let (perf_out, script) = (None, None);
        Self {
            library,
            open_path: open_path.map(|p| p.to_string_lossy().into_owned()),
            perf_out,
            script,
            book: Mutex::new(None),
            pdf: Mutex::new(None),
            open_lock: Mutex::new(()),
            open_seq: AtomicU64::new(0),
            indexing: Mutex::new(()),
            cover_permits: Permits::new(4),
            lookups: lookup::Running::default(),
            details_cache: Mutex::new(DetailsCache::default()),
        }
    }

    pub(crate) fn is_allowed_book(&self, path: &str) -> bool {
        if self.library.holds(path) {
            return true;
        }
        if self.open_path().ok().as_deref() == Some(path) {
            return true;
        }
        self.details_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .contains_key(path)
    }

    pub(crate) fn manager(&self) -> BookManager {
        let mut manager =
            BookManager::without_library(RuntimeSettings::in_memory(Settings::default()));
        // The core lists PDFs only for terminals that can draw them.
        manager.supports_graphics = true;
        manager
    }

    pub(crate) fn book(&self) -> MutexGuard<'_, Option<epub::OpenBook>> {
        self.book.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn pdf(&self) -> MutexGuard<'_, Option<pdf::OpenPdf>> {
        self.pdf.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The file on screen, whichever kind it is.
    pub(crate) fn open_path(&self) -> Result<String, String> {
        if let Some(book) = self.book().as_ref() {
            return Ok(book.path.clone());
        }
        self.pdf()
            .as_ref()
            .map(|open| open.path.clone())
            .ok_or_else(|| "No book is open".to_string())
    }

    /// The folder a book's bookmarks and notes are filed with.
    pub(crate) fn home_of(&self, book: &str) -> PathBuf {
        self.library.owner_of(Path::new(book))
    }
}

/// A name for one opening of a book, never reused, not even by a later run
/// of the app. It leads the URLs of the book's images and pages, so the web
/// view's cache cannot answer for one book with another's pictures.
pub(crate) fn new_opening() -> String {
    static LAUNCHED: std::sync::LazyLock<u128> = std::sync::LazyLock::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or_default()
    });
    static OPENED: AtomicU64 = AtomicU64::new(0);
    let count = OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:x}-{count}", *LAUNCHED)
}

pub(crate) fn absolute(cwd: &Path, target: &str) -> PathBuf {
    let path = Path::new(target);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

pub(crate) fn is_paged(path: &str) -> bool {
    matches!(
        BookManager::detect_format(path),
        Some(BookFormat::Pdf | BookFormat::Djvu)
    )
}

pub(crate) fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

pub(crate) fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Validates and sanitizes an untrusted `.synctex` source path before handing
/// it to a shell command.
pub(crate) fn sanitize_synctex_file(file: &str) -> Result<String, String> {
    if file.is_empty() || file.contains(['\0', '\r', '\n']) {
        return Err("SyncTeX returned an invalid source path".to_string());
    }
    #[cfg(windows)]
    {
        if file.contains(['&', '|', '<', '>', '^', '%', '"']) {
            return Err("SyncTeX source path contains unsafe shell characters".to_string());
        }
        Ok(file.to_string())
    }
    #[cfg(not(windows))]
    {
        // Guard against leading-`-` argument injection (e.g., `--cmd=...`).
        if file.starts_with('-') {
            Ok(format!("./{file}"))
        } else {
            Ok(file.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_synctex_file_rejects_control_chars_and_prefixes_dashes() {
        assert!(sanitize_synctex_file("").is_err());
        assert!(sanitize_synctex_file("main.tex\nrm -rf").is_err());
        assert!(sanitize_synctex_file("main.tex\0evil").is_err());
        assert_eq!(sanitize_synctex_file("chapters/intro.tex").unwrap(), "chapters/intro.tex");
        #[cfg(not(windows))]
        assert_eq!(sanitize_synctex_file("--cmd=evil.tex").unwrap(), "./--cmd=evil.tex");
    }

    #[test]
    fn permits_semaphore_releases_on_drop() {
        let permits = Permits::new(2);
        let a = permits.acquire();
        let b = permits.acquire();
        drop(a);
        let _c = permits.acquire();
        drop(b);
    }
}
