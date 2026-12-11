//! The books on the shelf: the folders and single books the reader was given,
//! kept from one run to the next. A folder brings every book inside it, at
//! any depth. Taking a book off the shelf never touches the file: a book that
//! came with a folder is only hidden, and comes back if it is added again.

use bookokrat::book_manager::{BookFormat, BookManager};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use walkdir::WalkDir;

const LIBRARY_FILE: &str = "reader_library.json";
/// Deep enough for Calibre's Author/Title/book under a folder or two.
const MAX_DEPTH: usize = 8;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    folders: Vec<String>,
    books: Vec<String>,
    /// Books inside a folder on the shelf that were taken off it.
    hidden: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct Shelved {
    pub path: String,
    pub title: String,
    pub format: &'static str,
}

/// What an addition brought: the folders new to the shelf, how many books
/// appeared on it, and the paths that were neither a folder nor a book.
#[derive(Serialize)]
pub struct Added {
    pub folders: Vec<String>,
    pub books: usize,
    pub skipped: Vec<String>,
}

pub struct Library {
    saved: Mutex<Saved>,
}

fn library_file() -> Result<PathBuf, String> {
    crate::place::reader_data_file(LIBRARY_FILE)
}

fn within(path: &Path, folder: &str) -> bool {
    path.starts_with(folder)
}

pub fn format_name(format: BookFormat) -> &'static str {
    match format {
        BookFormat::Epub => "epub",
        BookFormat::Html => "html",
        BookFormat::Pdf => "pdf",
        BookFormat::Djvu => "djvu",
    }
}

fn shelved(path: &Path) -> Option<Shelved> {
    let text = path.to_str()?;
    let format = BookManager::detect_format(text)?;
    let name = if format == BookFormat::Html {
        path.file_name()
    } else {
        path.file_stem()
    };
    Some(Shelved {
        path: text.to_string(),
        title: name?.to_string_lossy().into_owned(),
        format: format_name(format),
    })
}

/// Whether the path is something the reader can open as one book: a file
/// in a format it reads, or an EPUB unpacked into a folder.
pub fn is_book(path: &Path) -> bool {
    let Some(format) = path.to_str().and_then(BookManager::detect_format) else {
        return false;
    };
    path.is_file() || (path.is_dir() && format == BookFormat::Epub)
}

/// Every book in a folder and the folders inside it. Hidden folders are
/// passed over, and so are web pages below the top: there they are far more
/// often a saved site or a program's documentation than a book.
fn scan(folder: &Path, found: &mut Vec<Shelved>) {
    let mut walker = WalkDir::new(folder)
        .follow_links(true)
        .max_depth(MAX_DEPTH)
        .into_iter();
    while let Some(entry) = walker.next() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                log::warn!("Skipped part of {folder:?} while looking for books: {e}");
                continue;
            }
        };
        if entry.depth() == 0 {
            continue;
        }
        let is_dir = entry.file_type().is_dir();
        if entry.file_name().to_string_lossy().starts_with('.') {
            if is_dir {
                walker.skip_current_dir();
            }
            continue;
        }
        if !is_book(entry.path()) {
            continue;
        }
        // An unpacked EPUB is one book, not a folder of them.
        if is_dir {
            walker.skip_current_dir();
        }
        let Some(book) = shelved(entry.path()) else {
            continue;
        };
        if book.format == "html" && entry.depth() > 1 {
            continue;
        }
        found.push(book);
    }
}

impl Library {
    /// The shelf as it was left. The first time, it starts with the one
    /// folder earlier versions of the reader showed.
    pub fn load() -> Self {
        let saved = match library_file() {
            Ok(file) if file.exists() => std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
                .unwrap_or_else(|e| {
                    log::error!("Failed to load {file:?}: {e}");
                    crate::place::backup_corrupt(&file);
                    Saved::default()
                }),
            Ok(_) => {
                let saved = Saved {
                    folders: crate::place::last_library()
                        .map(|dir| dir.to_string_lossy().into_owned())
                        .into_iter()
                        .collect(),
                    ..Saved::default()
                };
                if let Err(e) = save(&saved) {
                    log::error!("Failed to start the library file: {e}");
                }
                saved
            }
            Err(e) => {
                log::error!("No place to keep the library: {e}");
                Saved::default()
            }
        };
        Self {
            saved: Mutex::new(saved),
        }
    }

    fn saved(&self) -> MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn folders(&self) -> Vec<String> {
        self.saved().folders.clone()
    }

    /// Every book on the shelf, by name. Folders and books that are not
    /// there now (a drive not plugged in, a file moved) are kept, unshown.
    pub fn books(&self) -> Vec<Shelved> {
        let (folders, books, hidden) = {
            let saved = self.saved();
            (
                saved.folders.clone(),
                saved.books.clone(),
                saved.hidden.iter().cloned().collect::<HashSet<_>>(),
            )
        };
        let mut found = Vec::new();
        for folder in &folders {
            scan(Path::new(folder), &mut found);
        }
        found.extend(
            books
                .iter()
                .map(Path::new)
                .filter(|path| is_book(path))
                .filter_map(shelved),
        );
        let mut seen = HashSet::new();
        found.retain(|book| !hidden.contains(&book.path) && seen.insert(book.path.clone()));
        found.sort_by_cached_key(|book| (book.title.to_lowercase(), book.path.clone()));
        found
    }

    /// Adds folders and books to the persisted shelf without walking every
    /// folder on disk (used at cold startup so the window opens immediately).
    pub fn add_quiet(&self, paths: &[PathBuf]) -> Result<(), String> {
        let mut saved = self.saved();
        let mut changed = false;
        for path in paths {
            let Some(text) = path.to_str().map(str::to_string) else {
                continue;
            };
            if is_book(path) {
                let before = saved.hidden.len();
                saved.hidden.retain(|hidden| *hidden != text);
                if saved.hidden.len() != before {
                    changed = true;
                }
                if !saved.books.contains(&text) {
                    saved.books.push(text);
                    changed = true;
                }
            } else if path.is_dir() {
                let before = saved.hidden.len();
                saved
                    .hidden
                    .retain(|hidden| !within(Path::new(hidden), &text));
                if saved.hidden.len() != before {
                    changed = true;
                }
                if !saved.folders.contains(&text) {
                    saved.folders.push(text);
                    changed = true;
                }
            }
        }
        if changed {
            save(&saved)?;
        }
        Ok(())
    }

    /// Puts folders and books on the shelf. A book or folder already there
    /// that was taken off brings its books back. Returns the summary alongside
    /// the refreshed shelf so callers need not walk every folder again.
    pub fn add(&self, paths: &[PathBuf]) -> Result<(Added, Vec<Shelved>), String> {
        let before: HashSet<String> = self.books().into_iter().map(|b| b.path).collect();
        let mut folders = Vec::new();
        let mut skipped = Vec::new();
        {
            let mut saved = self.saved();
            for path in paths {
                let Some(text) = path.to_str().map(str::to_string) else {
                    skipped.push(path.to_string_lossy().into_owned());
                    continue;
                };
                if is_book(path) {
                    saved.hidden.retain(|hidden| *hidden != text);
                    if !saved.books.contains(&text) {
                        saved.books.push(text);
                    }
                } else if path.is_dir() {
                    saved
                        .hidden
                        .retain(|hidden| !within(Path::new(hidden), &text));
                    if !saved.folders.contains(&text) {
                        saved.folders.push(text.clone());
                        folders.push(text);
                    }
                } else {
                    skipped.push(text);
                }
            }
            save(&saved)?;
        }
        let all = self.books();
        let books = all
            .iter()
            .filter(|book| !before.contains(&book.path))
            .count();
        Ok((
            Added {
                folders,
                books,
                skipped,
            },
            all,
        ))
    }

    pub fn remove_book(&self, book: &str) -> Result<(), String> {
        let mut saved = self.saved();
        saved.books.retain(|path| path != book);
        let in_folder = saved
            .folders
            .iter()
            .any(|folder| within(Path::new(book), folder));
        if in_folder && !saved.hidden.iter().any(|path| path == book) {
            saved.hidden.push(book.to_string());
        }
        save(&saved)
    }

    pub fn remove_folder(&self, folder: &str) -> Result<(), String> {
        let mut saved = self.saved();
        saved.folders.retain(|path| path != folder);
        let Saved {
            folders, hidden, ..
        } = &mut *saved;
        hidden.retain(|book| folders.iter().any(|folder| within(Path::new(book), folder)));
        save(&saved)
    }

    /// Whether a book is on the shelf, by its path alone (without looking
    /// through the folders for it).
    pub fn holds(&self, book: &str) -> bool {
        let saved = self.saved();
        saved.books.iter().any(|path| path == book)
            || saved
                .folders
                .iter()
                .any(|folder| within(Path::new(book), folder))
                && !saved.hidden.iter().any(|path| path == book)
    }

    /// The folder whose bookmarks and notes a book is filed with, as the
    /// terminal app would file them: a Calibre library on the shelf when the
    /// book is inside one, and otherwise the folder the book is in.
    pub fn owner_of(&self, book: &Path) -> PathBuf {
        let parent = book.parent().unwrap_or(book).to_path_buf();
        let saved = self.saved();
        let top = saved
            .folders
            .iter()
            .map(Path::new)
            .filter(|folder| book.starts_with(folder))
            .min_by_key(|folder| folder.components().count());
        if let Some(top) = top {
            for dir in parent.ancestors() {
                if dir.join("metadata.db").is_file() {
                    return dir.to_path_buf();
                }
                if dir == top {
                    break;
                }
            }
        }
        parent
    }
}

fn save(saved: &Saved) -> Result<(), String> {
    let text = serde_json::to_string_pretty(saved).map_err(|e| e.to_string())?;
    crate::place::write_whole(&library_file()?, &text)
}
