//! Where the reader left off. The place in each book goes into the terminal
//! app's bookmarks, so either app picks up where the other stopped. Beside
//! that, this module keeps what only the desktop reader needs: how far into
//! a block the view started, and whether a book was open when the app closed.

use bookokrat::library;
use bookokrat::marks::{GlobalMarks, MarkLocation};
use chrono::{SecondsFormat, Utc};
use epub::doc::EpubDoc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const SESSION_FILE: &str = "reader_session.json";

/// Held across each read-change-write of the session file: places and the
/// open book are recorded by separate commands that can run at once.
static SESSION: Mutex<()> = Mutex::new(());

/// Held across each read-change-write of a bookmarks file: places, marks and
/// forgotten history entries are written by commands that can run at once.
static BOOKMARKS: Mutex<()> = Mutex::new(());

/// Held across each read-change-write of the global marks file.
static GLOBAL_MARKS: Mutex<()> = Mutex::new(());

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Place {
    pub chapter: usize,
    /// The chapter block at the top of the view, as the terminal app counts them.
    pub node: usize,
    /// How far down that block the view starts, as a fraction of its height.
    #[serde(default)]
    pub offset: f32,
}

/// What a book says about itself, written into its bookmark the way the
/// terminal app does, so its reading history can name the book.
pub struct BookFacts<'a> {
    pub path: &'a str,
    pub title: &'a str,
    pub author: Option<&'a str>,
    pub chapter_count: usize,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Session {
    /// The book that was open when the app was last used, if one was.
    #[serde(skip_serializing_if = "Option::is_none")]
    reading: Option<String>,
    /// The one library folder earlier versions showed, which starts the
    /// shelf for a reader that has none yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    library: Option<String>,
    places: HashMap<String, Place>,
}

/// A file of the reader's own, beside the libraries the terminal app keeps.
pub fn reader_data_file(name: &str) -> Result<PathBuf, String> {
    let libraries = library::libraries_data_dir().map_err(|e| e.to_string())?;
    let dir = libraries
        .parent()
        .ok_or("The data directory has no parent")?;
    Ok(dir.join(name))
}

fn session_path() -> Result<PathBuf, String> {
    reader_data_file(SESSION_FILE)
}

/// Backs up a file that failed to parse so the next save does not silently
/// destroy the user's data.
pub fn backup_corrupt(path: &Path) {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".corrupt");
    let backup = path.with_file_name(name);
    if !backup.exists()
        && let Err(e) = fs::copy(path, &backup)
    {
        log::error!("Failed to back up corrupt file {path:?} to {backup:?}: {e}");
    }
}

fn load_session() -> Session {
    let Ok(path) = session_path() else {
        return Session::default();
    };
    if !path.exists() {
        return Session::default();
    }
    fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
        .unwrap_or_else(|e| {
            log::error!("Failed to load {path:?}: {e}");
            backup_corrupt(&path);
            Session::default()
        })
}

fn save_session(session: &Session) -> Result<(), String> {
    let path = session_path()?;
    let text = serde_json::to_string_pretty(session).map_err(|e| e.to_string())?;
    write_whole(&path, &text)
}

/// Writes raw bytes beside the target file, flushes to disk, and atomically
/// moves the result into place using a process- and thread-unique temp name.
pub fn write_whole_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Failed to create {dir:?}: {e}"))?;
    }
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmp");
    let partial = path.with_file_name(format!(".{base}.{}.{seq}.part", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&partial)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&partial);
        return Err(format!("Failed to write {partial:?}: {e}"));
    }
    if let Err(e) = fs::rename(&partial, path) {
        let _ = fs::remove_file(&partial);
        return Err(format!("Failed to replace {path:?}: {e}"));
    }
    Ok(())
}

/// Writes beside the file and moves the result into place, so a crash or a
/// second writer never leaves half a file.
pub fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    write_whole_bytes(path, text.as_bytes())
}

/// The book to reopen when the app starts with no file named, if the last
/// session ended inside one that still exists.
pub fn resume_target() -> Option<String> {
    load_session()
        .reading
        .filter(|path| crate::shelf::is_book(Path::new(path)))
}

/// The library folder of the last session, if it is still there.
pub fn last_library() -> Option<PathBuf> {
    load_session()
        .library
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
}

/// Records whether a book is being read, for the next start.
pub fn set_reading(book: Option<&str>) {
    let _held = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = load_session();
    if session.reading.as_deref() == book {
        return;
    }
    session.reading = book.map(str::to_string);
    if let Err(e) = save_session(&session) {
        log::error!("Failed to record the open book: {e}");
    }
}

/// The terminal app keeps one bookmarks file per library, the folder it was
/// started in. `library_dir` is the folder the book is filed with (see
/// `Library::owner_of`); a book outside it belongs to the folder it sits in.
fn library_of(library_dir: &Path, book: &Path) -> Result<(library::LibraryPaths, PathBuf), String> {
    let dir = if book.starts_with(library_dir) {
        library_dir
    } else {
        book.parent().unwrap_or(library_dir)
    };
    let paths = library::resolve_library_paths(dir).map_err(|e| format!("{e:#}"))?;
    Ok((paths, dir.to_path_buf()))
}

fn bookmarks_file(library_dir: &Path, book: &Path) -> Result<(PathBuf, PathBuf), String> {
    let (paths, dir) = library_of(library_dir, book)?;
    Ok((paths.bookmarks_file, dir))
}

/// Where the terminal app keeps the notes and highlights for a book's library.
pub fn comments_dir(library_dir: &Path, book: &str) -> Result<PathBuf, String> {
    Ok(library_of(library_dir, Path::new(book))?.0.comments_dir)
}

/// The book's own marks, `a` to `z`, which live in its bookmark.
pub fn local_marks(library_dir: &Path, book: &str) -> Vec<(char, MarkLocation)> {
    let read = || -> Result<Vec<(char, MarkLocation)>, String> {
        let (file, library) = bookmarks_file(library_dir, Path::new(book))?;
        let bookmarks = load_bookmarks(&file)?;
        let Some(books) = bookmarks.get("books").and_then(Value::as_object) else {
            return Ok(Vec::new());
        };
        let marks = bookmark_key(books, &library, book)
            .and_then(|key| books.get(&key))
            .and_then(|mark| mark.get("marks"))
            .cloned()
            .unwrap_or(Value::Null);
        if marks.is_null() {
            return Ok(Vec::new());
        }
        serde_json::from_value::<HashMap<char, MarkLocation>>(marks)
            .map(|marks| marks.into_iter().collect())
            .map_err(|e| format!("Failed to read the marks of {book}: {e}"))
    };
    read().unwrap_or_else(|e| {
        log::error!("{e}");
        Vec::new()
    })
}

/// Sets one of the book's own marks, or removes it when given no place.
/// When `facts` is provided and the book has no bookmark entry yet, a minimal
/// entry is created lazily without overwriting any existing reading position.
pub fn set_local_mark(
    library_dir: &Path,
    book: &str,
    facts: Option<&BookFacts>,
    letter: char,
    place: Option<&MarkLocation>,
) -> Result<(), String> {
    let (file, library) = bookmarks_file(library_dir, Path::new(book))?;
    change_bookmarks(&file, |books| {
        let key = match bookmark_key(books, &library, book) {
            Some(key) => key,
            None => match (place, facts) {
                (Some(_), Some(facts)) => {
                    let key = facts.path.to_string();
                    let mut obj = Map::new();
                    obj.insert("book_title".into(), json!(facts.title));
                    if let Some(author) = facts.author {
                        obj.insert("book_author".into(), json!(author));
                    }
                    obj.insert("total_chapters".into(), json!(facts.chapter_count.max(1)));
                    obj.insert("absolute_path".into(), json!(facts.path));
                    books.insert(key.clone(), Value::Object(obj));
                    key
                }
                (None, _) => return Ok(()),
                (Some(_), None) => {
                    return Err(format!("{book} has no bookmark to keep a mark in"));
                }
            },
        };
        let fields = books
            .get_mut(&key)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| format!("The bookmark for {book} is not an object"))?;
        let marks = fields.entry("marks").or_insert_with(|| json!({}));
        if !marks.is_object() {
            *marks = json!({});
        }
        let Some(marks) = marks.as_object_mut() else {
            return Err(format!("The marks of {book} could not be changed"));
        };
        match place {
            Some(place) => {
                let value = serde_json::to_value(place).map_err(|e| e.to_string())?;
                marks.insert(letter.to_string(), value);
            }
            None => {
                marks.remove(&letter.to_string());
            }
        }
        if marks.is_empty() {
            fields.remove("marks");
        }
        Ok(())
    })
}

fn global_marks_store() -> Result<GlobalMarks, String> {
    library::global_marks_file()
        .map(GlobalMarks::load)
        .map_err(|e| format!("{e:#}"))
}

/// The marks shared by every library, `A` to `Z`.
pub fn global_marks() -> Vec<(char, MarkLocation)> {
    let _held = GLOBAL_MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let read = || -> Result<Vec<(char, MarkLocation)>, String> {
        let store = global_marks_store()?;
        Ok(('A'..='Z')
            .filter_map(|letter| Some((letter, store.get(letter)?.clone())))
            .collect())
    };
    read().unwrap_or_else(|e| {
        log::error!("Failed to read the global marks: {e}");
        Vec::new()
    })
}

pub fn set_global_mark(letter: char, place: Option<MarkLocation>) -> Result<(), String> {
    let _held = GLOBAL_MARKS.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = global_marks_store()?;
    match place {
        Some(place) => store
            .try_set(letter, place)
            .map_err(|e| format!("Failed to save global mark {letter}: {e}")),
        None => store
            .try_remove(letter)
            .map(|_| ())
            .map_err(|e| format!("Failed to remove global mark {letter}: {e}")),
    }
}

/// The bookmarks file is read and written as plain JSON rather than through
/// the core's types: a build without PDF support would otherwise drop the
/// PDF settings other books in the file carry.
fn load_bookmarks(file: &Path) -> Result<Value, String> {
    if !file.exists() {
        return Ok(json!({ "books": {} }));
    }
    let text = fs::read_to_string(file).map_err(|e| format!("Failed to read {file:?}: {e}"))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("Failed to parse {file:?}: {e}"))?;
    if !value.get("books").is_some_and(Value::is_object) {
        return Err(format!("{file:?} is not a bookmarks file"));
    }
    Ok(value)
}

/// Reads a bookmarks file, lets `change` edit its books and writes it back,
/// with no other change to a bookmarks file in between.
pub fn change_bookmarks(
    file: &Path,
    change: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let _held = BOOKMARKS.lock().unwrap_or_else(|e| e.into_inner());
    let mut bookmarks = load_bookmarks(file)?;
    let books = bookmarks
        .get_mut("books")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{file:?} is not a bookmarks file"))?;
    change(books)?;
    let text = serde_json::to_string_pretty(&bookmarks).map_err(|e| e.to_string())?;
    write_whole(file, &text)
}

/// The key a book is filed under. The terminal app names books relative to
/// its library folder, with or without a leading `./`, or by their full path.
fn bookmark_key(books: &Map<String, Value>, library: &Path, book: &str) -> Option<String> {
    let relative = Path::new(book)
        .strip_prefix(library)
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let mut names = vec![book.to_string()];
    if let Some(relative) = relative {
        names.push(format!("./{relative}"));
        names.push(relative);
    }
    names
        .into_iter()
        .find(|name| books.contains_key(name))
        .or_else(|| {
            books
                .iter()
                .find(|(_, mark)| mark.get("absolute_path").and_then(Value::as_str) == Some(book))
                .map(|(key, _)| key.clone())
        })
}

fn chapter_href<R: Read + Seek>(doc: &EpubDoc<R>, chapter: usize) -> String {
    doc.spine
        .get(chapter)
        .and_then(|item| doc.resources.get(&item.idref))
        .map(|resource| resource.path.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("chapter_{chapter}"))
}

/// Matches a spine resource path against a stored `chapter_href` by exact
/// equality or full `/`-delimited path-segment suffix, avoiding substring
/// false positives like `appendix_ch1.xhtml` matching `ch1.xhtml`.
pub fn path_matches_href(path: &str, href: &str) -> bool {
    let norm = |s: &str| {
        let trimmed = s.replace('\\', "/");
        trimmed
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string()
    };
    let a = norm(path);
    let b = norm(href);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    (a.len() > b.len() && a.ends_with(&b) && a.as_bytes()[a.len() - b.len() - 1] == b'/')
        || (b.len() > a.len() && b.ends_with(&a) && b.as_bytes()[b.len() - a.len() - 1] == b'/')
}

/// Matches a bookmark's chapter the way the terminal app does: by the
/// chapter's file, falling back to its position in the book.
fn chapter_of<R: Read + Seek>(doc: &EpubDoc<R>, mark: &Value) -> Option<usize> {
    let by_href = mark
        .get("chapter_href")
        .and_then(Value::as_str)
        .and_then(|href| {
            // Prefer exact match before suffix match.
            doc.spine
                .iter()
                .position(|item| {
                    doc.resources
                        .get(&item.idref)
                        .is_some_and(|r| r.path.to_string_lossy() == href)
                })
                .or_else(|| {
                    doc.spine.iter().position(|item| {
                        doc.resources.get(&item.idref).is_some_and(|resource| {
                            path_matches_href(&resource.path.to_string_lossy(), href)
                        })
                    })
                })
        });
    let by_index = || {
        mark.get("chapter_index")
            .and_then(Value::as_u64)
            .map(|index| index as usize)
    };
    by_href
        .or_else(by_index)
        .filter(|index| *index < doc.get_num_chapters())
}

/// Where the book was left, or `None` if it has not been read before.
pub fn restore<R: Read + Seek>(library_dir: &Path, book: &str, doc: &EpubDoc<R>) -> Option<Place> {
    let (file, library) = bookmarks_file(library_dir, Path::new(book))
        .inspect_err(|e| log::error!("No bookmarks for {book}: {e}"))
        .ok()?;
    let bookmarks = load_bookmarks(&file)
        .inspect_err(|e| log::error!("{e}"))
        .ok()?;
    let books = bookmarks.get("books")?.as_object()?;
    let mark = books.get(&bookmark_key(books, &library, book)?)?;

    let chapter = chapter_of(doc, mark)?;
    let node = mark
        .get("node_index")
        .and_then(Value::as_u64)
        .map_or(0, |n| n as usize);
    // The finer position is only good while the bookmark still points at the
    // block it was measured in; the terminal app may have moved on since.
    let offset = load_session()
        .places
        .get(book)
        .filter(|place| place.chapter == chapter && place.node == node)
        .map_or(0.0, |place| place.offset);
    Some(Place {
        chapter,
        node,
        offset,
    })
}

/// Records the place in the open book, in the shared bookmarks and in the
/// reader's own session file.
pub fn remember<R: Read + Seek>(
    library_dir: &Path,
    facts: &BookFacts,
    doc: &EpubDoc<R>,
    place: Place,
    progress: f32,
) -> Result<(), String> {
    let (file, library) = bookmarks_file(library_dir, Path::new(facts.path))?;
    change_bookmarks(&file, |books| {
        let key =
            bookmark_key(books, &library, facts.path).unwrap_or_else(|| facts.path.to_string());

        let mark = books.entry(key).or_insert_with(|| json!({}));
        let fields = mark
            .as_object_mut()
            .ok_or_else(|| format!("The bookmark for {} is not an object", facts.path))?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true);
        fields.insert(
            "chapter_href".into(),
            json!(chapter_href(doc, place.chapter)),
        );
        fields.insert("node_index".into(), json!(place.node));
        fields.insert("last_read".into(), json!(now));
        fields.insert("chapter_index".into(), json!(place.chapter));
        fields.insert("total_chapters".into(), json!(facts.chapter_count));
        fields.insert("book_progress".into(), json!(progress.clamp(0.0, 1.0)));
        // The terminal app counts every block in the book for this; a count
        // left over from it would no longer match the progress written here.
        fields.remove("total_nodes");
        fields.insert("book_title".into(), json!(facts.title));
        if let Some(author) = facts.author {
            fields.insert("book_author".into(), json!(author));
        }
        fields.insert("absolute_path".into(), json!(facts.path));
        Ok(())
    })?;

    let _held = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = load_session();
    session.places.insert(facts.path.to_string(), place);
    save_session(&session)
}

/// Where a PDF or DjVu document was left, and how its pages were coloured.
#[derive(Debug, Default)]
pub struct PagedPlace {
    pub page: usize,
    /// How far down the page the view started, as a fraction of its height.
    pub offset: f32,
    pub themed: Option<bool>,
    pub tint_images: Option<bool>,
}

/// The name the terminal app files a book under, if it has a bookmark.
/// Its notes on a PDF are filed under the same name.
pub fn book_key(library_dir: &Path, book: &str) -> Option<String> {
    let (file, library) = bookmarks_file(library_dir, Path::new(book)).ok()?;
    let bookmarks = load_bookmarks(&file)
        .inspect_err(|e| log::error!("{e}"))
        .ok()?;
    bookmark_key(bookmarks.get("books")?.as_object()?, &library, book)
}

pub fn restore_paged(library_dir: &Path, book: &str) -> PagedPlace {
    let read = || -> Option<PagedPlace> {
        let (file, library) = bookmarks_file(library_dir, Path::new(book))
            .inspect_err(|e| log::error!("No bookmarks for {book}: {e}"))
            .ok()?;
        let bookmarks = load_bookmarks(&file)
            .inspect_err(|e| log::error!("{e}"))
            .ok()?;
        let books = bookmarks.get("books")?.as_object()?;
        let mark = books.get(&bookmark_key(books, &library, book)?)?;
        let number = |name: &str| mark.get(name).and_then(Value::as_u64).map(|n| n as usize);
        let page = number("pdf_page")
            .or_else(|| number("chapter_index"))
            .or_else(|| {
                mark.get("chapter_href")
                    .and_then(Value::as_str)
                    .and_then(|href| href.parse().ok())
            })
            .unwrap_or(0);
        let offset = load_session()
            .places
            .get(book)
            .filter(|place| place.chapter == page)
            .map_or(0.0, |place| place.offset);
        Some(PagedPlace {
            page,
            offset,
            themed: mark.get("pdf_themed_rendering").and_then(Value::as_bool),
            tint_images: mark.get("pdf_invert_images").and_then(Value::as_bool),
        })
    };
    read().unwrap_or_default()
}

/// Records the page a PDF or DjVu document is open at, the way the
/// terminal app does. Its zoom and pan there are left as they are: they
/// are measured in terminal cells and mean nothing here.
pub fn remember_paged(
    library_dir: &Path,
    facts: &BookFacts,
    place: &PagedPlace,
) -> Result<(), String> {
    let (file, library) = bookmarks_file(library_dir, Path::new(facts.path))?;
    change_bookmarks(&file, |books| {
        let key =
            bookmark_key(books, &library, facts.path).unwrap_or_else(|| facts.path.to_string());

        let mark = books.entry(key).or_insert_with(|| json!({}));
        let fields = mark
            .as_object_mut()
            .ok_or_else(|| format!("The bookmark for {} is not an object", facts.path))?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::AutoSi, true);
        let pages = facts.chapter_count.max(1);
        fields.insert("chapter_href".into(), json!(place.page.to_string()));
        fields.insert("last_read".into(), json!(now));
        fields.insert("total_chapters".into(), json!(pages));
        fields.insert("pdf_page".into(), json!(place.page));
        fields.insert(
            "book_progress".into(),
            json!(((place.page + 1) as f32 / pages as f32).clamp(0.0, 1.0)),
        );
        if let Some(themed) = place.themed {
            fields.insert("pdf_themed_rendering".into(), json!(themed));
        }
        if let Some(tint) = place.tint_images {
            fields.insert("pdf_invert_images".into(), json!(tint));
        }
        fields.insert("book_title".into(), json!(facts.title));
        if let Some(author) = facts.author {
            fields.insert("book_author".into(), json!(author));
        }
        fields.insert("absolute_path".into(), json!(facts.path));
        Ok(())
    })?;

    let _held = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let mut session = load_session();
    session.places.insert(
        facts.path.to_string(),
        Place {
            chapter: place.page,
            node: 0,
            offset: place.offset,
        },
    );
    save_session(&session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_matches_href_exact_and_segment_suffix_only() {
        assert!(path_matches_href("OEBPS/Text/ch1.xhtml", "OEBPS/Text/ch1.xhtml"));
        assert!(path_matches_href("OEBPS/Text/ch1.xhtml", "ch1.xhtml"));
        assert!(path_matches_href("OEBPS/Text/ch1.xhtml", "Text/ch1.xhtml"));
        assert!(path_matches_href("ch1.xhtml", "./OEBPS/Text/ch1.xhtml"));
        assert!(path_matches_href("OEBPS\\Text\\ch1.xhtml", "Text/ch1.xhtml"));

        // Must NOT match substring filenames across segment boundaries.
        assert!(!path_matches_href("OEBPS/appendix_ch1.xhtml", "ch1.xhtml"));
        assert!(!path_matches_href("OEBPS/not_intro.xhtml", "intro.xhtml"));
        assert!(!path_matches_href("OEBPS/ch1.xhtml", ""));
        assert!(!path_matches_href("", "ch1.xhtml"));
    }

    #[test]
    fn write_whole_atomic_and_thread_safe() {
        let dir = std::env::temp_dir().join(format!("bookokrat-test-write-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("state.json");

        let handles: Vec<_> = (0..8)
            .map(|i| {
                let target = file.clone();
                std::thread::spawn(move || {
                    for j in 0..10 {
                        write_whole(&target, &format!("{{\"t\":{i},\"n\":{j}}}")).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let final_text = fs::read_to_string(&file).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&final_text).unwrap();
        assert!(parsed.is_object());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_corrupt_preserves_first_backup() {
        let dir = std::env::temp_dir().join(format!("bookokrat-test-corrupt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("reader_session.json");
        let backup = dir.join("reader_session.json.corrupt");
        fs::write(&file, "{broken").unwrap();
        backup_corrupt(&file);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{broken");
        // Second call must not clobber the original backup.
        fs::write(&file, "{broken2").unwrap();
        backup_corrupt(&file);
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{broken");
        let _ = fs::remove_dir_all(&dir);
    }
}
