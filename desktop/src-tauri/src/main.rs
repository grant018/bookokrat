#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dto;
mod epub;
#[cfg(all(target_os = "linux", feature = "test-harness"))]
mod harness;
mod history;
mod instance;
mod lookup;
mod notes;
mod pdf;
mod place;
mod prefs;
mod protocols;
mod search;
mod shelf;
mod state;

use crate::epub::{
    OpenBook, TocDto, chapter_names, cover_id, first_heading, group_chapters, reading_start,
    retarget, toc_dto,
};
use crate::protocols::{book_cover, book_resource, page_image, respond_or_500};
use crate::state::{
    AppState, BookDetails, CachedDetails, FileStamp, absolute, file_name, file_stem, file_stamp,
    is_paged, new_opening, sanitize_synctex_file,
};
use bookokrat::annotations::HighlightColor;
use bookokrat::book_manager::{BookFormat, BookManager};
use bookokrat::keybindings::context::KeyContext;
use bookokrat::keybindings::notation::KeyInput;
use bookokrat::marks::MarkLocation;
use bookokrat::parsing::toc_parser::TocParser;
use bookokrat::system_command::{RealSystemCommandExecutor, SystemCommandExecutor};
use crossterm::event::{KeyCode, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

/// How long a closing window waits for the page to save what is pending.
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);

#[derive(Serialize)]
struct LaunchInfo {
    open_path: Option<String>,
    perf: bool,
    script: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct LibraryDto {
    folders: Vec<String>,
    books: Vec<shelf::Shelved>,
}

#[derive(Serialize)]
struct AddedDto {
    library: LibraryDto,
    #[serde(flatten)]
    added: shelf::Added,
}

#[derive(Serialize)]
struct BookMeta {
    path: String,
    /// Leads the URLs of this opening's images and pages.
    opening: String,
    title: String,
    author: Option<String>,
    language: Option<String>,
    chapter_count: usize,
    /// Whether the book carries a cover image.
    cover: bool,
    toc: Vec<TocDto>,
    /// Where the book was left, if it has been read before.
    place: Option<place::Place>,
    /// Set for a PDF or DjVu document, whose "chapters" are its pages.
    pdf: Option<PdfMeta>,
}

#[derive(Serialize)]
struct PdfMeta {
    /// Each page's width and height in the document's own units.
    pages: Vec<(f32, f32)>,
    /// Printed page number minus page position, where it could be told.
    number_offset: Option<i32>,
    /// Where the document was left.
    view: pdf::View,
    themed: bool,
    tint_images: bool,
    /// Whether TeX left the data to jump between the PDF and its source.
    synctex: bool,
    djvu: bool,
}

#[derive(Serialize)]
struct ChapterDto {
    index: usize,
    title: String,
    /// The block each of the chapter's files starts at.
    parts: Vec<usize>,
    blocks: Vec<dto::NodeDto>,
}

#[derive(Serialize)]
struct BindingDto {
    keys: Vec<String>,
    action: serde_json::Value,
}

#[tauri::command]
fn launch_info(state: State<'_, AppState>) -> LaunchInfo {
    LaunchInfo {
        open_path: state.open_path.clone(),
        perf: state.perf_out.is_some(),
        script: state.script.as_ref().and_then(|path| {
            let text = std::fs::read_to_string(path)
                .inspect_err(|e| log::error!("Failed to read script {path:?}: {e}"))
                .ok()?;
            serde_json::from_str(&text)
                .inspect_err(|e| log::error!("Failed to parse script {path:?}: {e}"))
                .ok()
        }),
    }
}

fn library_dto(state: &AppState) -> LibraryDto {
    let started = std::time::Instant::now();
    let folders = state.library.folders();
    let books = state.library.books();
    log::info!(
        "Listed {} books from {} folders in {:.1} ms",
        books.len(),
        folders.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    LibraryDto { folders, books }
}

/// The shelf, looked through again: books put in its folders since show up.
#[tauri::command]
async fn library(app: AppHandle) -> Result<LibraryDto, String> {
    blocking(app, |state| Ok(library_dto(state))).await
}

/// Puts folders and books on the shelf, as when they are dropped on the window.
#[tauri::command]
async fn add_to_library(app: AppHandle, paths: Vec<String>) -> Result<AddedDto, String> {
    blocking(app, move |state| {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let (added, books) = state.library.add(&paths)?;
        Ok(AddedDto {
            library: LibraryDto {
                folders: state.library.folders(),
                books,
            },
            added,
        })
    })
    .await
}

/// Asks for folders, or for books, in the system's file chooser and puts
/// them on the shelf. Nothing, if the chooser is closed.
#[tauri::command]
async fn choose_for_library(app: AppHandle, folders: bool) -> Result<Option<AddedDto>, String> {
    use tauri_plugin_dialog::DialogExt;
    let window = app.get_webview_window("main");
    blocking(app.clone(), move |state| {
        // A replay script cannot drive the system's chooser, which would
        // come up on the user's screen: `chooser.txt` beside the script, a
        // path on each line, stands for what was picked. Without it the
        // chooser was closed.
        if let Some(script) = &state.script {
            let Ok(picked) = std::fs::read_to_string(script.with_file_name("chooser.txt")) else {
                return Ok(None);
            };
            let paths: Vec<PathBuf> = picked
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(PathBuf::from)
                .collect();
            let (added, books) = state.library.add(&paths)?;
            return Ok(Some(AddedDto {
                library: LibraryDto {
                    folders: state.library.folders(),
                    books,
                },
                added,
            }));
        }
        let mut dialog = app.dialog().file();
        if let Some(window) = &window {
            dialog = dialog.set_parent(window);
        }
        if let Ok(home) = app.path().home_dir() {
            dialog = dialog.set_directory(home);
        }
        let chosen = if folders {
            dialog
                .set_title("Add folders to the library")
                .blocking_pick_folders()
        } else {
            dialog
                .set_title("Add books to the library")
                .add_filter("Books", &["epub", "pdf", "djvu", "djv", "html", "htm"])
                .blocking_pick_files()
        };
        let Some(chosen) = chosen else {
            return Ok(None);
        };
        let paths: Vec<PathBuf> = chosen
            .into_iter()
            .filter_map(|path| {
                path.into_path()
                    .inspect_err(|e| log::error!("The file chooser gave no usable path: {e}"))
                    .ok()
            })
            .collect();
        let (added, books) = state.library.add(&paths)?;
        Ok(Some(AddedDto {
            library: LibraryDto {
                folders: state.library.folders(),
                books,
            },
            added,
        }))
    })
    .await
}

/// Takes a book off the shelf. The file itself stays where it is.
#[tauri::command]
async fn remove_from_library(app: AppHandle, path: String) -> Result<LibraryDto, String> {
    blocking(app, move |state| {
        state.library.remove_book(&path)?;
        Ok(library_dto(state))
    })
    .await
}

/// Takes a folder and its books off the shelf, leaving the files alone.
#[tauri::command]
async fn remove_library_folder(app: AppHandle, path: String) -> Result<LibraryDto, String> {
    blocking(app, move |state| {
        state.library.remove_folder(&path)?;
        Ok(library_dto(state))
    })
    .await
}

/// Runs work that can take a while (reading a whole book, waiting for a
/// page to be drawn or for a lookup to finish) on the blocking pool, so it
/// never ties up the async runtime every other command runs on.
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppState) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work(&app.state::<AppState>()))
        .await
        .map_err(|e| format!("Background work failed: {e}"))?
}

/// The title and author a book declares about itself, for the library's covers.
#[tauri::command]
async fn book_details(app: AppHandle, path: String) -> Result<BookDetails, String> {
    let handle = app.clone();
    blocking(app, move |state| book_details_cached(&handle, state, &path)).await
}

/// Fetches titles and authors for a batch of books, returning disk-cached
/// metadata immediately and reading only uncached or modified books.
#[tauri::command]
async fn book_details_batch(
    app: AppHandle,
    paths: Vec<String>,
) -> Result<HashMap<String, BookDetails>, String> {
    let handle = app.clone();
    blocking(app, move |state| {
        let mut out = HashMap::with_capacity(paths.len());
        let mut misses: Vec<(String, Option<FileStamp>)> = Vec::new();
        {
            let mut cache = state.details_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.ensure_loaded(&handle);
            for path in paths {
                let stamp = file_stamp(Path::new(&path));
                if let Some((len, secs, nanos)) = stamp
                    && let Some(hit) = cache.entries.get(&path)
                    && hit.len == len
                    && hit.modified_secs == secs
                    && hit.modified_nanos == nanos
                {
                    out.insert(path, hit.details.clone());
                } else {
                    misses.push((path, stamp));
                }
            }
        }
        if misses.is_empty() {
            return Ok(out);
        }
        let mut fresh: Vec<(String, Option<FileStamp>, BookDetails)> =
            Vec::with_capacity(misses.len());
        for (path, stamp) in misses {
            let details = match book_details_now(state, &path) {
                Ok(details) => details,
                Err(e) => {
                    log::warn!("No details for {path}: {e}");
                    BookDetails {
                        title: None,
                        author: None,
                        cover: false,
                    }
                }
            };
            out.insert(path.clone(), details.clone());
            fresh.push((path, stamp, details));
        }
        let mut cache = state.details_cache.lock().unwrap_or_else(|e| e.into_inner());
        let mut dirty = false;
        for (path, stamp, details) in fresh {
            if let Some((len, modified_secs, modified_nanos)) = stamp {
                cache.entries.insert(
                    path,
                    CachedDetails {
                        len,
                        modified_secs,
                        modified_nanos,
                        details,
                    },
                );
                dirty = true;
            }
        }
        if dirty {
            cache.save(&handle);
        }
        Ok(out)
    })
    .await
}

fn book_details_cached(
    app: &AppHandle,
    state: &AppState,
    path: &str,
) -> Result<BookDetails, String> {
    let stamp = file_stamp(Path::new(path));
    if let Some((len, secs, nanos)) = stamp {
        let mut cache = state.details_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.ensure_loaded(app);
        if let Some(hit) = cache.entries.get(path)
            && hit.len == len
            && hit.modified_secs == secs
            && hit.modified_nanos == nanos
        {
            return Ok(hit.details.clone());
        }
    }
    let details = book_details_now(state, path)?;
    if let Some((len, modified_secs, modified_nanos)) = stamp {
        let mut cache = state.details_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.ensure_loaded(app);
        cache.entries.insert(
            path.to_string(),
            CachedDetails {
                len,
                modified_secs,
                modified_nanos,
                details: details.clone(),
            },
        );
        cache.save(app);
    }
    Ok(details)
}

fn book_details_now(state: &AppState, path: &str) -> Result<BookDetails, String> {
    if is_paged(path) {
        let pdf = BookManager::detect_format(path) == Some(BookFormat::Pdf);
        let doc = pdf
            .then(|| mupdf::Document::open(path))
            .transpose()
            .map_err(|e| format!("Failed to open {path}: {e}"))?;
        let field = |name| {
            doc.as_ref()
                .and_then(|doc| doc.metadata(name).ok())
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
        };
        return Ok(BookDetails {
            title: field(mupdf::MetadataName::Title),
            author: field(mupdf::MetadataName::Author),
            cover: true,
        });
    }
    let doc = state.manager().load_epub(path)?;
    Ok(BookDetails {
        title: doc.mdata("title").map(|m| m.value.clone()),
        author: doc.mdata("creator").map(|m| m.value.clone()),
        cover: cover_id(&doc).is_some(),
    })
}

/// Opens a book or document. `paper` and `ink` are the theme's page and
/// text colours (0xRRGGBB), which a PDF's pages are drawn in.
#[tauri::command]
async fn open_book(app: AppHandle, path: String, paper: i32, ink: i32) -> Result<BookMeta, String> {
    blocking(app.clone(), move |state| {
        open_book_now(app, state, path, paper, ink)
    })
    .await
}

fn open_book_now(
    app: AppHandle,
    state: &AppState,
    path: String,
    paper: i32,
    ink: i32,
) -> Result<BookMeta, String> {
    let seq = state.open_seq.fetch_add(1, Ordering::SeqCst) + 1;
    if is_paged(&path) {
        return open_pdf(app, state, path, paper, ink, seq);
    }
    open_epub(state, path, seq)
}

fn pdf_toc(entries: &[bookokrat::pdf::TocEntry], open: &pdf::OpenPdf) -> Vec<TocDto> {
    fn build(
        entries: &[bookokrat::pdf::TocEntry],
        index: &mut usize,
        level: usize,
        open: &pdf::OpenPdf,
    ) -> Vec<TocDto> {
        let mut out = Vec::new();
        while let Some(entry) = entries.get(*index) {
            if entry.level < level {
                break;
            }
            *index += 1;
            let children = build(entries, index, entry.level + 1, open);
            out.push(TocDto {
                title: entry.title.clone(),
                chapter: pdf::toc_page(entry, open.pages.len(), open.number_offset),
                anchor: None,
                node: None,
                children,
            });
        }
        out
    }
    build(entries, &mut 0, 0, open)
}

fn open_pdf(
    app: AppHandle,
    state: &AppState,
    path: String,
    paper: i32,
    ink: i32,
    seq: u64,
) -> Result<BookMeta, String> {
    let left = place::restore_paged(&state.home_of(&path), &path);
    let look = pdf::Look {
        themed: left.themed.unwrap_or(true),
        tint_images: left.tint_images.unwrap_or(true),
        paper,
        ink,
    };
    let opening = new_opening();
    let reload_opening = opening.clone();
    let forward_opening = opening.clone();
    let reload_app = app.clone();
    let open = pdf::OpenPdf::open(
        &path,
        opening,
        look,
        move |reloaded| {
            let state = reload_app.state::<AppState>();
            let mut guard = state.pdf();
            let Some(open) = guard.as_mut().filter(|o| o.opening == reload_opening) else {
                return;
            };
            open.reloaded(reloaded);
            let now = ReloadedDto {
                pages: open.pages.clone(),
                toc: pdf_toc(&open.toc, open),
            };
            drop(guard);
            if let Err(e) = reload_app.emit("pdf-reloaded", now) {
                log::error!("Failed to announce the reloaded document: {e}");
            }
        },
        move |file, line| {
            let target = app
                .state::<AppState>()
                .pdf()
                .as_ref()
                .filter(|o| o.opening == forward_opening)
                .and_then(|open| open.forward(&file, line));
            let found = SourceLine { file, line, target };
            if let Err(e) = app.emit("synctex-forward", found) {
                log::error!("Failed to pass on the SyncTeX request: {e}");
            }
        },
    )?;
    let page = left.page.min(open.pages.len() - 1);
    let meta = BookMeta {
        path: open.path.clone(),
        opening: open.opening.clone(),
        title: open.title.clone(),
        author: open.author.clone(),
        language: None,
        chapter_count: open.pages.len(),
        cover: true,
        toc: pdf_toc(&open.toc, &open),
        place: None,
        pdf: Some(PdfMeta {
            pages: open.pages.clone(),
            number_offset: open.number_offset,
            view: pdf::View {
                page,
                offset: if page == left.page { left.offset } else { 0.0 },
            },
            themed: look.themed,
            tint_images: look.tint_images,
            synctex: open.synctex.is_some(),
            djvu: open.is_djvu(),
        }),
    };
    let _transition = state.open_lock.lock().unwrap_or_else(|e| e.into_inner());
    if state.open_seq.load(Ordering::SeqCst) == seq {
        place::set_reading(Some(&meta.path));
        *state.book() = None;
        *state.pdf() = Some(open);
    }
    Ok(meta)
}

/// A watched PDF as it is after being read again.
#[derive(Clone, Serialize)]
struct ReloadedDto {
    pages: Vec<(f32, f32)>,
    toc: Vec<TocDto>,
}

/// A source line an editor asked to see, and where it is in the document.
#[derive(Clone, Serialize)]
struct SourceLine {
    file: String,
    line: u32,
    target: Option<pdf::Spot>,
}

fn open_epub(state: &AppState, path: String, seq: u64) -> Result<BookMeta, String> {
    let mut doc = state.manager().load_epub(&path)?;
    let toc_items = TocParser::parse_toc_structure(&mut doc);
    let mut entries = Vec::new();
    let mut toc = toc_dto(&toc_items, &doc, &mut entries);

    let listed: HashSet<usize> = entries.iter().map(|entry| entry.file).collect();
    let titles_by_file = chapter_names(&mut doc, &entries);
    let chapters = group_chapters(&mut doc, &listed);
    let mut chapter_of = vec![(0, 0); doc.get_num_chapters()];
    for (chapter, parts) in chapters.iter().enumerate() {
        for (part, spine_index) in parts.iter().enumerate() {
            chapter_of[*spine_index] = (chapter, part);
        }
    }
    retarget(&mut toc, &chapter_of);

    let title = doc
        .mdata("title")
        .map(|m| m.value.clone())
        .unwrap_or_else(|| file_stem(&path));
    let author = doc.mdata("creator").map(|m| m.value.clone());
    let language = doc.mdata("language").map(|m| m.value.clone());
    let left_at = place::restore(&state.home_of(&path), &path, &doc).or_else(|| {
        Some(place::Place {
            chapter: reading_start(&mut doc),
            node: 0,
            offset: 0.0,
        })
    });
    let chapter_paths = doc
        .spine
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            Some((
                doc.resources.get(&item.idref)?.path.clone(),
                chapter_of[index],
            ))
        })
        .collect();
    let mut book = OpenBook {
        path,
        opening: new_opening(),
        title,
        author,
        doc,
        chapter_titles: titles_by_file
            .into_iter()
            .map(|(spine_index, title)| (chapter_of[spine_index].0, title))
            .collect(),
        chapters,
        chapter_of,
        chapter_paths,
        part_starts: HashMap::new(),
        styles: HashMap::new(),
        engine: None,
        words: None,
    };

    // Some books list only part of themselves (Calibre made one list its
    // endnotes); their headings make a truer contents list.
    let linear = book.doc.spine.iter().filter(|item| item.linear).count();
    if linear >= 4 && listed.len() * 4 < linear {
        let started = std::time::Instant::now();
        match book.heading_contents() {
            Ok(made) if made.len() >= 2 => {
                log::info!(
                    "Listed {} headings as the contents of {} in {:?}",
                    made.len(),
                    book.path,
                    started.elapsed()
                );
                toc = made;
            }
            Ok(_) => {}
            Err(e) => log::error!("Failed to list the headings of {}: {e}", book.path),
        }
    }

    let meta = BookMeta {
        path: book.path.clone(),
        opening: book.opening.clone(),
        title: book.title.clone(),
        author: book.author.clone(),
        language,
        chapter_count: book.chapters.len(),
        cover: cover_id(&book.doc).is_some(),
        toc,
        place: left_at.and_then(|place| {
            book.place_by_chapter(place)
                .inspect_err(|e| log::error!("Failed to restore the place in {}: {e}", book.path))
                .ok()
        }),
        pdf: None,
    };
    let _transition = state.open_lock.lock().unwrap_or_else(|e| e.into_inner());
    if state.open_seq.load(Ordering::SeqCst) == seq {
        place::set_reading(Some(&meta.path));
        *state.pdf() = None;
        *state.book() = Some(book);
    }
    Ok(meta)
}

#[tauri::command]
async fn load_chapter(app: AppHandle, index: usize) -> Result<ChapterDto, String> {
    blocking(app, move |state| load_chapter_now(state, index)).await
}

fn load_chapter_now(state: &AppState, index: usize) -> Result<ChapterDto, String> {
    let mut guard = state.book();
    let book = guard.as_mut().ok_or("No book is open")?;
    let parts = book
        .chapters
        .get(index)
        .cloned()
        .ok_or_else(|| format!("Chapter {index} is out of range"))?;

    let mut blocks = Vec::new();
    let mut starts = Vec::with_capacity(parts.len());
    let mut heading = None;
    for part in parts {
        let (path, document) = book.styled_document(part)?;
        if heading.is_none() {
            heading = first_heading(&document);
        }
        let converter = dto::Converter {
            chapter_path: path.as_deref(),
            chapters: &book.chapter_paths,
        };
        starts.push(blocks.len());
        blocks.extend(converter.document(&document));
    }
    book.part_starts.insert(index, starts.clone());

    let title = book
        .chapter_titles
        .get(&index)
        .cloned()
        .or(heading)
        .unwrap_or_else(|| format!("Chapter {}", index + 1));
    Ok(ChapterDto {
        index,
        title,
        parts: starts,
        blocks,
    })
}

/// Records where the reader is in the open book. `progress` is how far
/// through the whole book that is, from 0 to 1.
#[tauri::command]
async fn save_place(app: AppHandle, place: place::Place, progress: f32) -> Result<(), String> {
    blocking(app, move |state| {
        let mut guard = state.book();
        let book = guard.as_mut().ok_or("No book is open")?;
        let place = book.place_by_file(place)?;
        let facts = place::BookFacts {
            path: &book.path,
            title: &book.title,
            author: book.author.as_deref(),
            chapter_count: book.doc.get_num_chapters(),
        };
        place::remember(
            &state.home_of(&book.path),
            &facts,
            &book.doc,
            place,
            progress,
        )
    })
    .await
}

/// Records whether the open book is on screen, so the next start returns to
/// it, or to the library if that is where the reader went.
#[tauri::command]
async fn set_reading(app: AppHandle, reading: bool) -> Result<(), String> {
    blocking(app, move |state| {
        let path = state.open_path().ok().filter(|_| reading);
        place::set_reading(path.as_deref());
        Ok(())
    })
    .await
}

/// A highlight or note as the reader draws it: in one of its chapters, with
/// blocks counted from the chapter's start.
#[derive(Serialize)]
struct AnnotationDto {
    id: String,
    chapter: usize,
    color: Option<HighlightColor>,
    text: String,
    quote: Option<String>,
    updated: String,
    slices: Vec<notes::Slice>,
    drawable: bool,
    /// On a page of a PDF: the boxes covered, as fractions of the page's
    /// width and height (left, top, right, bottom).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rects: Vec<[f32; 4]>,
}

fn paged_annotation_dtos(state: &AppState) -> Result<Vec<AnnotationDto>, String> {
    let guard = state.pdf();
    let open = guard.as_ref().ok_or("No book is open")?;
    let dir = place::comments_dir(&state.home_of(&open.path), &open.path)?;
    let store = notes::load(&open.path, &dir)?;
    Ok(notes::list_paged(&store)
        .into_iter()
        .filter_map(|note| {
            let (width, height) = *open.pages.get(note.page)?;
            Some(AnnotationDto {
                id: note.id,
                chapter: note.page,
                color: note.color,
                text: note.text,
                quote: note.quote,
                updated: note.updated,
                slices: Vec::new(),
                drawable: true,
                rects: note
                    .rects
                    .iter()
                    .map(|r| {
                        [
                            r.topleft_x as f32 / width,
                            r.topleft_y as f32 / height,
                            r.bottomright_x as f32 / width,
                            r.bottomright_y as f32 / height,
                        ]
                    })
                    .collect(),
            })
        })
        .collect())
}

fn annotation_dtos(state: &AppState) -> Result<Vec<AnnotationDto>, String> {
    if state.pdf().is_some() {
        return paged_annotation_dtos(state);
    }
    let mut guard = state.book();
    let book = guard.as_mut().ok_or("No book is open")?;
    let dir = place::comments_dir(&state.home_of(&book.path), &book.path)?;
    let store = notes::load(&book.path, &dir)?;
    let mut out = Vec::new();
    for annotation in notes::list(&store) {
        let Some(file) = book.file_of(&annotation.href) else {
            log::error!(
                "A note in {} names a chapter the book lacks: {}",
                book.path,
                annotation.href
            );
            continue;
        };
        let (chapter, part) = book.chapter_of[file];
        let first = book.part_starts(chapter)?[part];
        out.push(AnnotationDto {
            id: annotation.id,
            chapter,
            color: annotation.color,
            text: annotation.text,
            quote: annotation.quote,
            updated: annotation.updated,
            slices: annotation
                .slices
                .into_iter()
                .map(|slice| notes::Slice {
                    node: first + slice.node,
                    ..slice
                })
                .collect(),
            drawable: annotation.drawable,
            rects: Vec::new(),
        });
    }
    Ok(out)
}

/// Every highlight and note in the open book.
#[tauri::command]
async fn annotations(app: AppHandle) -> Result<Vec<AnnotationDto>, String> {
    blocking(app, |state| notes::with_lock(|| annotation_dtos(state))).await
}

/// The share of a new highlight or note that lies in one of a chapter's
/// files, with blocks counted from the chapter's start.
#[derive(Deserialize)]
struct PieceDto {
    slices: Vec<notes::Slice>,
    quote: Option<String>,
}

/// Adds a highlight (with a colour) or a note (without) over stretches of
/// text in one of the reader's chapters. A chapter can be several files and
/// an annotation only one, so a selection comes as a piece for each file it
/// runs through, and each piece becomes an annotation of its own.
#[tauri::command]
async fn add_annotation(
    app: AppHandle,
    chapter: usize,
    pieces: Vec<PieceDto>,
    color: Option<HighlightColor>,
    text: String,
) -> Result<Vec<AnnotationDto>, String> {
    blocking(app, move |state| {
        notes::with_lock(|| {
            {
                let mut guard = state.book();
                let book = guard.as_mut().ok_or("No book is open")?;
                let starts = book.part_starts(chapter)?;
                let part_of = |node: usize| starts.iter().rposition(|start| *start <= node).unwrap_or(0);
                let mut filed = Vec::with_capacity(pieces.len());
                for piece in pieces {
                    let Some(part) = piece.slices.first().map(|slice| part_of(slice.node)) else {
                        continue;
                    };
                    if piece.slices.iter().any(|slice| part_of(slice.node) != part) {
                        return Err("A piece of the selection lies in more than one file".to_string());
                    }
                    filed.push(notes::Piece {
                        href: book.href_of(book.chapters[chapter][part]),
                        slices: piece
                            .slices
                            .into_iter()
                            .map(|slice| notes::Slice {
                                node: slice.node - starts[part],
                                ..slice
                            })
                            .collect(),
                        quote: piece.quote,
                    });
                }
                let dir = place::comments_dir(&state.home_of(&book.path), &book.path)?;
                let mut store = notes::load(&book.path, &dir)?;
                notes::add(&mut store, filed, color, text)?;
            }
            annotation_dtos(state)
        })
    })
    .await
}

/// Adds a highlight or a note over boxes on a page of a PDF, given as
/// fractions of the page's width and height.
#[tauri::command]
async fn add_page_annotation(
    app: AppHandle,
    page: usize,
    rects: Vec<[f32; 4]>,
    color: Option<HighlightColor>,
    text: String,
    quote: Option<String>,
) -> Result<Vec<AnnotationDto>, String> {
    blocking(app, move |state| {
        notes::with_lock(|| {
            {
                let guard = state.pdf();
                let open = guard.as_ref().ok_or("No document is open")?;
                let (width, height) = *open
                    .pages
                    .get(page)
                    .ok_or_else(|| format!("The document has no page {}", page + 1))?;
                let rects = rects
                    .iter()
                    .map(|[x0, y0, x1, y1]| bookokrat::comments::PdfSelectionRect {
                        page,
                        topleft_x: (x0 * width).round().max(0.0) as u32,
                        topleft_y: (y0 * height).round().max(0.0) as u32,
                        bottomright_x: (x1 * width).round().max(0.0) as u32,
                        bottomright_y: (y1 * height).round().max(0.0) as u32,
                    })
                    .filter(|r| r.bottomright_x > r.topleft_x && r.bottomright_y > r.topleft_y)
                    .collect();
                let dir = place::comments_dir(&state.home_of(&open.path), &open.path)?;
                let mut store = notes::load(&open.path, &dir)?;
                let name = notes::paged_name(&store)
                    .or_else(|| place::book_key(&state.home_of(&open.path), &open.path))
                    .unwrap_or_else(|| open.path.clone());
                notes::add_paged(&mut store, &name, page, rects, color, text, quote)?;
            }
            annotation_dtos(state)
        })
    })
    .await
}

/// Changes a note's text or a highlight's colour.
#[tauri::command]
async fn edit_annotation(
    app: AppHandle,
    id: String,
    text: Option<String>,
    color: Option<HighlightColor>,
) -> Result<Vec<AnnotationDto>, String> {
    blocking(app, move |state| {
        notes::with_lock(|| {
            {
                let path = state.open_path()?;
                let dir = place::comments_dir(&state.home_of(&path), &path)?;
                let mut store = notes::load(&path, &dir)?;
                if let Some(text) = text {
                    notes::set_text(&mut store, &id, text)?;
                }
                if let Some(color) = color {
                    notes::set_color(&mut store, &id, color)?;
                }
            }
            annotation_dtos(state)
        })
    })
    .await
}

#[tauri::command]
async fn delete_annotation(app: AppHandle, id: String) -> Result<Vec<AnnotationDto>, String> {
    blocking(app, move |state| {
        notes::with_lock(|| {
            {
                let path = state.open_path()?;
                let dir = place::comments_dir(&state.home_of(&path), &path)?;
                let mut store = notes::load(&path, &dir)?;
                notes::delete(&mut store, &id)?;
            }
            annotation_dtos(state)
        })
    })
    .await
}

/// A mark as the reader shows it. One in the open book carries its place
/// there; one in another book only says which book.
#[derive(Serialize)]
struct MarkDto {
    letter: char,
    path: String,
    here: bool,
    chapter: Option<usize>,
    node: Option<usize>,
    offset: Option<usize>,
    snippet: Option<String>,
    chapter_title: Option<String>,
}

fn mark_dtos(state: &AppState) -> Result<Vec<MarkDto>, String> {
    let open_path = state.open_path()?;
    let mut guard = state.book();
    let mut book = guard.as_mut();
    let mut out = Vec::new();
    let local = place::local_marks(&state.home_of(&open_path), &open_path)
        .into_iter()
        .map(|mark| (mark, true));
    let global = place::global_marks().into_iter().map(|mark| (mark, false));
    for ((letter, mark), local) in local.chain(global) {
        let is_here = |path: &str| {
            let named = Path::new(path.strip_prefix("./").unwrap_or(path));
            local || Path::new(&open_path).ends_with(named)
        };
        match mark {
            MarkLocation::Epub {
                path,
                chapter,
                node,
                node_offset,
                snippet,
                chapter_title,
            } => {
                let place = book.as_mut().filter(|_| is_here(&path)).and_then(|book| {
                    book.place_by_chapter(place::Place {
                        chapter,
                        node,
                        offset: 0.0,
                    })
                    .inspect_err(|e| log::error!("Mark {letter} points outside {}: {e}", book.path))
                    .ok()
                });
                out.push(MarkDto {
                    letter,
                    path,
                    here: place.is_some(),
                    chapter: place.map(|p| p.chapter),
                    node: place.map(|p| p.node),
                    offset: node_offset,
                    snippet,
                    chapter_title,
                });
            }
            // In a PDF the "chapter" is the page and the "node" the line on it.
            MarkLocation::Pdf {
                path,
                page,
                snippet,
                line_idx,
                ..
            } => {
                let here = book.is_none() && is_here(&path);
                out.push(MarkDto {
                    letter,
                    path,
                    here,
                    chapter: here.then_some(page),
                    node: line_idx.filter(|_| here),
                    offset: None,
                    snippet,
                    chapter_title: Some(format!("Page {}", page + 1)),
                });
            }
        }
    }
    out.sort_by_key(|mark| (mark.letter.is_ascii_uppercase(), mark.letter));
    Ok(out)
}

/// The open book's marks and the marks shared by all libraries.
#[tauri::command]
async fn marks(app: AppHandle) -> Result<Vec<MarkDto>, String> {
    blocking(app, mark_dtos).await
}

/// Sets a mark at a place in the open book: `a` to `z` belong to the book,
/// `A` to `Z` are shared by every library.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_mark(
    app: AppHandle,
    letter: char,
    place: place::Place,
    offset: Option<usize>,
    snippet: Option<String>,
    chapter_title: Option<String>,
    progress: f32,
) -> Result<Vec<MarkDto>, String> {
    let _ = progress;
    blocking(app, move |state| {
        {
            let mut guard = state.book();
            let book = guard.as_mut().ok_or("No book is open")?;
            let by_file = book.place_by_file(place)?;
            let mark = MarkLocation::Epub {
                path: book.path.clone(),
                chapter: by_file.chapter,
                node: by_file.node,
                node_offset: offset,
                snippet,
                chapter_title,
            };
            if letter.is_ascii_lowercase() {
                let facts = place::BookFacts {
                    path: &book.path,
                    title: &book.title,
                    author: book.author.as_deref(),
                    chapter_count: book.doc.get_num_chapters(),
                };
                let library = state.home_of(&book.path);
                place::set_local_mark(&library, &book.path, Some(&facts), letter, Some(&mark))?;
            } else if letter.is_ascii_uppercase() {
                place::set_global_mark(letter, Some(mark))?;
            } else {
                return Err(format!("{letter} cannot name a mark; use a letter"));
            }
        }
        mark_dtos(state)
    })
    .await
}

/// Sets a mark on a page of the open PDF, at one of its lines if given.
#[tauri::command]
async fn set_page_mark(
    app: AppHandle,
    letter: char,
    page: usize,
    line: Option<usize>,
    snippet: Option<String>,
    offset: f32,
) -> Result<Vec<MarkDto>, String> {
    let _ = offset;
    blocking(app, move |state| {
        {
            let guard = state.pdf();
            let open = guard.as_ref().ok_or("No document is open")?;
            let mark = MarkLocation::Pdf {
                path: open.path.clone(),
                page,
                scroll_offset: 0,
                snippet,
                line_idx: line,
            };
            if letter.is_ascii_lowercase() {
                let facts = place::BookFacts {
                    path: &open.path,
                    title: &open.title,
                    author: open.author.as_deref(),
                    chapter_count: open.pages.len(),
                };
                place::set_local_mark(
                    &state.home_of(&open.path),
                    &open.path,
                    Some(&facts),
                    letter,
                    Some(&mark),
                )?;
            } else if letter.is_ascii_uppercase() {
                place::set_global_mark(letter, Some(mark))?;
            } else {
                return Err(format!("{letter} cannot name a mark; use a letter"));
            }
        }
        mark_dtos(state)
    })
    .await
}

#[tauri::command]
async fn delete_mark(app: AppHandle, letter: char) -> Result<Vec<MarkDto>, String> {
    blocking(app, move |state| {
        {
            let path = state.open_path()?;
            if letter.is_ascii_lowercase() {
                place::set_local_mark(&state.home_of(&path), &path, None, letter, None)?;
            } else {
                place::set_global_mark(letter, None)?;
            }
        }
        mark_dtos(state)
    })
    .await
}

fn remember_page(
    state: &AppState,
    open: &pdf::OpenPdf,
    page: usize,
    offset: f32,
    themed: Option<bool>,
    tint_images: Option<bool>,
) -> Result<(), String> {
    let facts = place::BookFacts {
        path: &open.path,
        title: &open.title,
        author: open.author.as_deref(),
        chapter_count: open.pages.len(),
    };
    let place = place::PagedPlace {
        page,
        offset,
        themed,
        tint_images,
    };
    place::remember_paged(&state.home_of(facts.path), &facts, &place)
}

/// Records the page the open PDF is at and how its pages are coloured.
#[tauri::command]
async fn save_page_place(
    app: AppHandle,
    page: usize,
    offset: f32,
    themed: bool,
    tint_images: bool,
) -> Result<(), String> {
    blocking(app, move |state| {
        let guard = state.pdf();
        let open = guard.as_ref().ok_or("No document is open")?;
        remember_page(state, open, page, offset, Some(themed), Some(tint_images))
    })
    .await
}

fn pdf_handle(state: &AppState) -> Result<pdf::Handle, String> {
    state
        .pdf()
        .as_ref()
        .map(|open| open.handle.clone())
        .ok_or_else(|| "No document is open".to_string())
}

/// The text and links of a page, extracted directly in normalized `0..1`
/// coordinates without forcing a raster render.
#[tauri::command]
async fn pdf_layer(app: AppHandle, page: usize, width: u16) -> Result<pdf::PageLayer, String> {
    let _ = width;
    blocking(app, move |state| pdf_layer_now(state, page)).await
}

fn pdf_layer_now(state: &AppState, page: usize) -> Result<pdf::PageLayer, String> {
    let path = state
        .pdf()
        .as_ref()
        .map(|open| open.path.clone())
        .ok_or_else(|| "No document is open".to_string())?;
    pdf::extract_page_layer(Path::new(&path), page)
}

#[tauri::command(async)]
fn pdf_look(state: State<'_, AppState>, look: pdf::Look) -> Result<(), String> {
    pdf_handle(&state)?.set_look(look);
    Ok(())
}

/// Starts or stops reloading the open PDF whenever its file changes.
#[tauri::command(async)]
fn pdf_watch(state: State<'_, AppState>, on: bool) -> Result<(), String> {
    let guard = state.pdf();
    let open = guard.as_ref().ok_or("No document is open")?;
    if on && open.is_djvu() {
        return Err("Watching is not supported for DjVu files".to_string());
    }
    open.handle.set_watching(on);
    Ok(())
}

/// The pages on which some text occurs, for `/` to step through.
#[tauri::command]
async fn pdf_find_pages(app: AppHandle, query: String) -> Result<Vec<usize>, String> {
    blocking(app, move |state| pdf_find_pages_now(state, query)).await
}

fn pdf_find_pages_now(state: &AppState, query: String) -> Result<Vec<usize>, String> {
    let _index_guard = state.indexing.lock().unwrap_or_else(|e| e.into_inner());
    let source = {
        let guard = state.pdf();
        let open = guard.as_ref().ok_or("No document is open")?;
        if let Some(pages) = open.pages_with(&query) {
            return Ok(pages);
        }
        open.text_source()
    };
    // Read once with the document free, building both `/` text and the search
    // index so whole-document search never has to re-parse the PDF.
    let lines = source.lines();
    let folded = source.folded_from(&lines);
    let index = search::Index::of_pages(lines);
    let mut guard = state.pdf();
    let open = guard.as_mut().ok_or("No document is open")?;
    open.keep_folded(&source, folded);
    open.keep_index(&source, index);
    Ok(open.pages_with(&query).unwrap_or_default())
}

#[tauri::command]
async fn pdf_page_text(app: AppHandle, page: usize) -> Result<String, String> {
    blocking(app, move |state| pdf_page_text_now(state, page)).await
}

fn pdf_page_text_now(state: &AppState, page: usize) -> Result<String, String> {
    let guard = state.pdf();
    guard.as_ref().ok_or("No document is open")?.page_text(page)
}

/// Opens the TeX source for a point in the open PDF, in the editor that
/// `synctex_editor` in config.yaml names. Returns a line for the status bar.
#[tauri::command]
async fn synctex_inverse(app: AppHandle, spot: pdf::Spot) -> Result<String, String> {
    blocking(app, move |state| {
        let (file, line) = {
            let guard = state.pdf();
            let open = guard.as_ref().ok_or("No document is open")?;
            if open.synctex.is_none() {
                return Err("This document has no SyncTeX data beside it".to_string());
            }
            let (file, line) = open
                .inverse(spot)
                .ok_or("SyncTeX found no source for that place")?;
            // The data may name the source as it was on the machine that ran TeX.
            let beside = Path::new(&open.path)
                .parent()
                .zip(Path::new(&file).file_name())
                .map(|(dir, name)| dir.join(name));
            let file = match beside {
                Some(beside) if !Path::new(&file).exists() && beside.exists() => {
                    beside.to_string_lossy().into_owned()
                }
                _ => file,
            };
            (file, line)
        };
        let file = sanitize_synctex_file(&file)?;
        let name = file_name(&file);
        let Some(editor) = prefs::synctex_editor() else {
            return Ok(format!(
                "SyncTeX: {name}:{line} (set synctex_editor in config.yaml to open it)"
            ));
        };
        if state.script.is_some() {
            return Ok(format!("SyncTeX: {name}:{line}"));
        }
        let command = bookokrat::system_command::fill_placeholder(
            &editor
                .replace("{line}", &line.to_string())
                .replace("{column}", "0"),
            "{file}",
            &file,
        );
        let child = bookokrat::system_command::shell_command(&command)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to run {command}: {e}"))?;
        bookokrat::system_command::reap_in_background(child);
        Ok(format!("SyncTeX: {name}:{line}"))
    })
    .await
}

/// Searches the whole of the open book or document.
#[tauri::command]
async fn search_book(app: AppHandle, query: String) -> Result<Vec<search::Hit>, String> {
    blocking(app, move |state| search_book_now(state, query)).await
}

fn search_book_now(state: &AppState, query: String) -> Result<Vec<search::Hit>, String> {
    let _index_guard = state.indexing.lock().unwrap_or_else(|e| e.into_inner());
    let source = match state.pdf().as_ref() {
        Some(open) => match open.search(&query) {
            Some(hits) => return Ok(hits),
            None => Some(open.text_source()),
        },
        None => None,
    };
    if let Some(source) = source {
        // Read once with the document free, building both the search index and
        // the folded text used by `/` so neither parses the PDF a second time.
        let lines = source.lines();
        let folded = source.folded_from(&lines);
        let index = search::Index::of_pages(lines);
        let hits = source.search(&index, &query);
        if let Some(open) = state.pdf().as_mut() {
            open.keep_folded(&source, folded);
            open.keep_index(&source, index);
        }
        return Ok(hits);
    }
    drop(_index_guard);
    read_book_text(state)?;
    let guard = state.book();
    let book = guard.as_ref().ok_or("No book is open")?;
    Ok(book
        .engine
        .as_ref()
        .map(|index| index.run(&query, None))
        .unwrap_or_default())
}

/// Reads the open book's text for search and statistics, the first time
/// either needs it. Single-flight locked so concurrent search/stats requests
/// never parse the entire book in parallel.
fn read_book_text(state: &AppState) -> Result<(), String> {
    let _index_guard = state.indexing.lock().unwrap_or_else(|e| e.into_inner());
    let (path, opening) = {
        let guard = state.book();
        let book = guard.as_ref().ok_or("No book is open")?;
        if book.engine.is_some() && book.words.is_some() {
            return Ok(());
        }
        (book.path.clone(), book.opening.clone())
    };
    let doc = state.manager().load_epub(&path)?;
    let mut twin = {
        let guard = state.book();
        let book = guard
            .as_ref()
            .filter(|book| book.opening == opening)
            .ok_or("The book was closed")?;
        book.twin(doc)
    };
    let text = twin.text_by_chapter()?;
    let words = text
        .iter()
        .map(|(chapter, title, lines)| (*chapter, title.clone(), search::word_count(lines)))
        .collect();
    let engine = search::Index::of_chapters(text);

    let mut guard = state.book();
    if let Some(book) = guard.as_mut().filter(|book| book.opening == opening) {
        book.part_starts.extend(twin.part_starts);
        book.engine = Some(engine);
        book.words = Some(words);
    }
    Ok(())
}

#[derive(Serialize)]
struct StatRow {
    title: String,
    /// The chapter, or for a PDF the page the section starts on.
    chapter: usize,
    count: usize,
}

#[derive(Serialize)]
struct Stats {
    /// What `count` counts: `words` in a book, `pages` in a PDF.
    unit: &'static str,
    rows: Vec<StatRow>,
}

/// How long each chapter of the open book is.
#[tauri::command]
async fn book_stats(app: AppHandle) -> Result<Stats, String> {
    blocking(app, book_stats_now).await
}

fn book_stats_now(state: &AppState) -> Result<Stats, String> {
    if let Some(open) = state.pdf().as_ref() {
        let pages = open.pages.len();
        let mut starts: Vec<(usize, String)> = open
            .toc
            .iter()
            .filter(|entry| entry.level == 0)
            .filter_map(|entry| {
                Some((
                    pdf::toc_page(entry, pages, open.number_offset)?,
                    entry.title.clone(),
                ))
            })
            .collect();
        starts.sort_by_key(|(page, _)| *page);
        starts.dedup_by_key(|(page, _)| *page);
        if starts.first().is_none_or(|(page, _)| *page > 0) {
            let title = if starts.is_empty() {
                &open.title
            } else {
                "Front matter"
            };
            starts.insert(0, (0, title.to_string()));
        }
        let ends: Vec<usize> = starts
            .iter()
            .skip(1)
            .map(|(page, _)| *page)
            .chain([pages])
            .collect();
        return Ok(Stats {
            unit: "pages",
            rows: starts
                .into_iter()
                .zip(ends)
                .map(|((page, title), end)| StatRow {
                    title,
                    chapter: page,
                    count: end - page,
                })
                .collect(),
        });
    }
    read_book_text(state)?;
    let guard = state.book();
    let book = guard.as_ref().ok_or("No book is open")?;
    Ok(Stats {
        unit: "words",
        rows: book
            .words
            .iter()
            .flatten()
            .map(|(chapter, title, count)| StatRow {
                title: title.clone(),
                chapter: *chapter,
                count: *count,
            })
            .collect(),
    })
}

/// The chapter as the book has it: the HTML of each of its files.
#[tauri::command]
async fn chapter_html(app: AppHandle, index: usize) -> Result<String, String> {
    blocking(app, move |state| chapter_html_now(state, index)).await
}

fn chapter_html_now(state: &AppState, index: usize) -> Result<String, String> {
    let mut guard = state.book();
    let book = guard.as_mut().ok_or("No book is open")?;
    let parts = book
        .chapters
        .get(index)
        .cloned()
        .ok_or_else(|| format!("Chapter {index} is out of range"))?;
    let mut out = String::new();
    for part in parts {
        if !book.doc.set_current_chapter(part) {
            return Err(format!("The book has no file {part}"));
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&book.doc.get_current_str().unwrap_or_default().0);
    }
    Ok(out)
}

/// Writes the open book's highlights and notes as Markdown beside the
/// book, the way the terminal app exports them. Returns the file written.
#[tauri::command]
async fn export_notes(app: AppHandle, chapter: usize) -> Result<String, String> {
    blocking(app, move |state| export_notes_now(state, chapter)).await
}

fn export_notes_now(state: &AppState, chapter: usize) -> Result<String, String> {
    use bookokrat::widget::comments_viewer::CommentsViewer;

    let path = state.open_path()?;
    let dir = place::comments_dir(&state.home_of(&path), &path)?;
    let store = notes::load(&path, &dir)?;
    if store.get_all_comments().is_empty() {
        return Err("There are no highlights or notes to export".to_string());
    }
    let store = Arc::new(Mutex::new(store));
    let (title, markdown) = if let Some(open) = state.pdf().as_ref() {
        let name = notes::paged_name(&store.lock().unwrap_or_else(|e| e.into_inner()))
            .unwrap_or_else(|| open.path.clone());
        let viewer = CommentsViewer::new_for_pdf(
            store,
            &name,
            &open.toc,
            open.pages.len(),
            chapter,
            open.title.clone(),
        );
        (
            open.title.clone(),
            viewer.create_exporter().generate_markdown(),
        )
    } else {
        let mut guard = state.book();
        let book = guard.as_mut().ok_or("No book is open")?;
        let toc = TocParser::parse_toc_structure(&mut book.doc);
        let title = book.title.clone();
        let viewer = CommentsViewer::new(store, &mut book.doc, &toc, None, title.clone());
        (title, viewer.create_exporter().generate_markdown())
    };
    let folder = match &state.script {
        Some(script) => script.parent().map(Path::to_path_buf),
        None => Path::new(&path).parent().map(Path::to_path_buf),
    }
    .unwrap_or_else(|| state.home_of(&path));
    // Named as the terminal app names its exports.
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let name = if words.is_empty() {
        "comments.md".to_string()
    } else {
        format!("{}_comments.md", words.join("-"))
    };
    let out = folder.join(name);
    place::write_whole(&out, &markdown)?;
    Ok(out.to_string_lossy().into_owned())
}

/// Opens the book in the system's own viewer, at the chapter on screen.
#[tauri::command]
async fn open_in_viewer(app: AppHandle, chapter: usize) -> Result<(), String> {
    blocking(app, move |state| {
        let (path, spine) = match state.book().as_ref() {
            Some(book) => (
                book.path.clone(),
                book.chapters
                    .get(chapter)
                    .and_then(|parts| parts.first().copied())
                    .unwrap_or(0),
            ),
            None => (state.open_path()?, 0),
        };
        // A viewer opened by an automated check would land on the user's screen.
        if let Some(script) = &state.script {
            let out = script.with_file_name("opened.txt");
            return std::fs::write(&out, format!("{path}\n{spine}\n"))
                .map_err(|e| format!("Failed to write {out:?}: {e}"));
        }
        RealSystemCommandExecutor.open_file_at_chapter(&path, spine)
    })
    .await
}

#[tauri::command]
async fn reading_history(app: AppHandle) -> Result<Vec<history::Entry>, String> {
    blocking(app, |state| Ok(history::list(&state.library))).await
}

#[tauri::command]
async fn forget_history(
    app: AppHandle,
    source: String,
    key: String,
) -> Result<Vec<history::Entry>, String> {
    blocking(app, move |state| {
        history::forget(&source, &key)?;
        Ok(history::list(&state.library))
    })
    .await
}

/// Reads keybindings.toml again. Returns what is wrong with it, if anything.
#[tauri::command]
async fn keymap_problems(app: AppHandle) -> Result<Vec<String>, String> {
    blocking(app, |_| {
        Ok(bookokrat::keybindings::reload_keymap()
            .into_iter()
            .map(|error| error.message)
            .collect())
    })
    .await
}

/// The default bindings with the user's `keybindings.toml` applied on top.
#[tauri::command]
async fn keymap(app: AppHandle) -> Result<HashMap<&'static str, Vec<BindingDto>>, String> {
    blocking(app, |_| {
        for error in bookokrat::keybindings::reload_keymap() {
            log::error!("keybindings.toml: {}", error.message);
        }
        let keymap = bookokrat::keybindings::keymap();
        Ok(KeyContext::ALL
            .iter()
            .filter_map(|ctx| {
                let bindings = keymap
                    .context(*ctx)?
                    .all_bindings()
                    .into_iter()
                    .filter_map(|(binding, action)| {
                        Some(BindingDto {
                            keys: binding.keys().iter().map(key_token).collect(),
                            action: serde_json::to_value(&action).ok()?,
                        })
                    })
                    .collect();
                Some((ctx.config_key(), bindings))
            })
            .collect())
    })
    .await
}

#[tauri::command]
async fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    blocking(app, move |state| {
        let allowed = ["http://", "https://", "mailto:"];
        if !allowed.iter().any(|scheme| url.starts_with(scheme)) {
            return Err(format!("Refusing to open {url}"));
        }
        // A browser opened by an automated check would land on the user's screen.
        if let Some(script) = &state.script {
            let out = script.with_file_name("opened.txt");
            return std::fs::write(&out, format!("{url}\n"))
                .map_err(|e| format!("Failed to write {out:?}: {e}"));
        }
        open::that_detached(&url).map_err(|e| format!("Failed to open {url}: {e}"))
    })
    .await
}

#[tauri::command]
async fn appearance(app: AppHandle) -> Result<prefs::Appearance, String> {
    blocking(app, |_| Ok(prefs::load())).await
}

#[tauri::command]
async fn save_prefs(app: AppHandle, prefs: prefs::ReaderPrefs) -> Result<(), String> {
    blocking(app, move |_| {
        prefs::save(&prefs).inspect_err(|e| log::error!("Failed to save preferences: {e}"))
    })
    .await
}

#[tauri::command]
async fn system_fonts(app: AppHandle) -> Result<Vec<String>, String> {
    blocking(app, |_| Ok(prefs::system_fonts())).await
}

/// Gives the window the size in `BOOKOKRAT_READER_WINDOW` (as `1360x860`)
/// and holds it there. A tiling desktop leaves a window that cannot be
/// resized alone, so several readers under test at once each keep the
/// size they were given, whatever windows open and close around them.
#[cfg(feature = "test-harness")]
fn fix_window_size(app: &AppHandle) {
    let Ok(asked) = std::env::var("BOOKOKRAT_READER_WINDOW") else {
        return;
    };
    let size = asked
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)));
    let (Some((width, height)), Some(window)) = (size, app.get_webview_window("main")) else {
        log::error!("BOOKOKRAT_READER_WINDOW should be a size such as 1360x860, not {asked}");
        return;
    };
    let size = tauri::LogicalSize::new(width, height);
    let fixed = window
        .set_min_size(Some(size))
        .and_then(|()| window.set_max_size(Some(size)))
        .and_then(|()| window.set_size(size))
        .and_then(|()| window.set_resizable(false));
    if let Err(e) = fixed {
        log::error!("Failed to hold the window at {asked}: {e}");
    }
}

/// Captures the screen for a replay script by running the command in
/// `BOOKOKRAT_READER_SHOT_CMD` with the output path, next to the script file.
#[cfg(feature = "test-harness")]
#[tauri::command]
async fn script_shot(app: AppHandle, name: String) -> Result<(), String> {
    blocking(app, move |state| {
        let script = state.script.as_ref().ok_or("No replay script is running")?;
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            return Err(format!("{name} is not a plain file name"));
        }
        let command = std::env::var("BOOKOKRAT_READER_SHOT_CMD")
            .map_err(|_| "BOOKOKRAT_READER_SHOT_CMD is not set")?;
        let out = script.with_file_name(format!("{name}.png"));
        // Give the compositor time to present the frame that was just painted.
        std::thread::sleep(std::time::Duration::from_millis(150));
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{command} \"$0\""))
            .arg(&out)
            .stdout(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("Failed to run {command}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{command} exited with {status}"))
        }
    })
    .await
}

/// Writes a line of text beside the replay script, for a check to read.
#[cfg(feature = "test-harness")]
#[tauri::command]
async fn script_note(app: AppHandle, name: String, text: String) -> Result<(), String> {
    blocking(app, move |state| {
        let script = state.script.as_ref().ok_or("No replay script is running")?;
        if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
            return Err(format!("{name} is not a plain file name"));
        }
        let out = script.with_file_name(format!("{name}.txt"));
        std::fs::write(&out, text).map_err(|e| format!("Failed to write {out:?}: {e}"))
    })
    .await
}

/// Sends a real mouse event to the page for a replay script: `press`,
/// `move` with the button held, or `release`, at a point of the page.
/// `ratio` is the page's device pixel ratio.
#[cfg(feature = "test-harness")]
#[tauri::command(async)]
fn script_mouse(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    kind: String,
    x: f64,
    y: f64,
    ratio: f64,
) -> Result<(), String> {
    if state.script.is_none() {
        return Err("No replay script is running".to_string());
    }
    #[cfg(target_os = "linux")]
    return harness::mouse(&window, kind, x, y, ratio);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, kind, x, y, ratio);
        Err("Real mouse input is only wired up on Linux".to_string())
    }
}

#[tauri::command]
async fn lookup_targets(app: AppHandle) -> Result<lookup::Targets, String> {
    blocking(app, |_| lookup::targets()).await
}

#[tauri::command]
async fn lookup_run(
    app: AppHandle,
    id: u64,
    target: Option<String>,
    text: String,
) -> Result<lookup::Outcome, String> {
    blocking(app, move |state| lookup_run_now(state, id, target, text)).await
}

fn lookup_run_now(
    state: &AppState,
    id: u64,
    target: Option<String>,
    text: String,
) -> Result<lookup::Outcome, String> {
    lookup::run(&state.lookups, id, target.as_deref(), &text)
}

#[tauri::command]
fn lookup_cancel(state: State<'_, AppState>, id: u64) {
    state.lookups.cancel(id);
}

/// Under a replay script the text goes to `clipboard.txt` beside the script,
/// so automated checks can read it and never touch the real clipboard.
#[tauri::command]
async fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    blocking(app, move |state| {
        if let Some(script) = &state.script {
            let out = script.with_file_name("clipboard.txt");
            return std::fs::write(&out, text)
                .map_err(|e| format!("Failed to write {out:?}: {e}"));
        }
        bookokrat::clipboard::copy_to_clipboard(&text)
            .inspect_err(|e| log::error!("Failed to copy to the clipboard: {e}"))
    })
    .await
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

/// A file the reader was asked to open while running, or as it started.
#[tauri::command]
fn take_open_request() -> Option<instance::OpenRequest> {
    instance::take()
}

/// Has the page write down the place in the book and any setting still
/// waiting to be saved, then quit. A page that does not answer is not
/// waited for long.
fn ask_page_to_quit(app: &AppHandle) {
    static QUITTING: AtomicBool = AtomicBool::new(false);
    if QUITTING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Err(e) = app.emit("close-requested", ()) {
        log::error!("Failed to tell the page the reader is closing: {e}");
        app.exit(0);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(CLOSE_GRACE);
        app.exit(0);
    });
}

const QUIT_MENU_ID: &str = "quit";

/// The standard menu, with its Quit replaced by one that saves first: the
/// standard one ends the app at once, with the last place unsaved. Only
/// macOS has a Quit in the menu.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn menu_with_saving_quit(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{Menu, MenuItem, MenuItemKind};
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        if let Some(MenuItemKind::Predefined(standard)) = app_menu.items()?.into_iter().last() {
            app_menu.remove(&standard)?;
        }
        let name = &app.package_info().name;
        app_menu.append(&MenuItem::with_id(
            app,
            QUIT_MENU_ID,
            format!("Quit {name}"),
            true,
            Some("CmdOrCtrl+Q"),
        )?)?;
    }
    Ok(menu)
}

#[cfg(feature = "test-harness")]
#[tauri::command]
async fn perf_report(app: AppHandle, report: serde_json::Value) -> Result<(), String> {
    let exit_app = app.clone();
    blocking(app, move |state| {
        if let Some(out) = &state.perf_out {
            let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
            place::write_whole(out, &json)?;
        }
        Ok(())
    })
    .await?;
    exit_app.exit(0);
    Ok(())
}

/// One key as the frontend names it: modifiers first, then the key, with
/// Shift left out for characters because the character already carries it.
fn key_token(input: &KeyInput) -> String {
    let (name, is_char) = match input.code {
        KeyCode::Char(' ') => ("Space".to_string(), false),
        KeyCode::Char(c) => (c.to_string(), true),
        KeyCode::Enter => ("Enter".to_string(), false),
        KeyCode::Esc => ("Esc".to_string(), false),
        KeyCode::Tab => ("Tab".to_string(), false),
        KeyCode::BackTab => ("S-Tab".to_string(), false),
        KeyCode::F(n) => (format!("F{n}"), false),
        other => (format!("{other:?}"), false),
    };
    let mut token = String::new();
    if input.modifiers.contains(KeyModifiers::CONTROL) {
        token.push_str("C-");
    }
    if input.modifiers.contains(KeyModifiers::ALT) {
        token.push_str("A-");
    }
    if input.modifiers.contains(KeyModifiers::SHIFT) && !is_char {
        token.push_str("S-");
    }
    token + &name
}

/// On NVIDIA's driver under Wayland, WebKitGTK's GPU renderer kills the app
/// with "Error 71 (Protocol error) dispatching to Wayland display" as soon as
/// it presents a frame. Turning off the driver's explicit sync avoids that
/// while keeping GPU rendering. Skipped when the user has set either knob.
#[cfg(target_os = "linux")]
fn work_around_nvidia_wayland_crash() {
    let user_configured = [
        "__NV_DISABLE_EXPLICIT_SYNC",
        "WEBKIT_DISABLE_DMABUF_RENDERER",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some());
    let affected =
        std::env::var_os("WAYLAND_DISPLAY").is_some() && Path::new("/sys/module/nvidia").exists();
    if affected && !user_configured {
        // SAFETY: called first thing in main, before any other thread exists.
        unsafe { std::env::set_var("__NV_DISABLE_EXPLICIT_SYNC", "1") };
    }
}

fn init_logging() {
    let Ok(terminal_log) = bookokrat::library::resolve_log_path() else {
        return;
    };
    let log_path = terminal_log.with_file_name("reader.log");
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        let _ = simplelog::WriteLogger::init(
            simplelog::LevelFilter::Info,
            simplelog::Config::default(),
            file,
        );
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    work_around_nvidia_wayland_crash();
    // A test run is never handed to, or hands its book to, a reader in use.
    #[cfg(feature = "test-harness")]
    let testing = ["BOOKOKRAT_READER_PERF", "BOOKOKRAT_READER_SCRIPT"]
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    #[cfg(not(feature = "test-harness"))]
    let testing = false;
    let instance = if testing {
        None
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let target = std::env::args()
            .skip(1)
            .find(|a| !a.starts_with('-'))
            .map(|t| absolute(&cwd, &t));
        match instance::claim(target.as_deref()) {
            instance::Claim::First(instance) => instance,
            instance::Claim::Second => return,
        }
    };
    init_logging();
    let socket = instance.as_ref().map(|i| i.socket.clone());

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(menu_with_saving_quit)
        .on_menu_event(|app, event| {
            if event.id() == QUIT_MENU_ID {
                ask_page_to_quit(app);
            }
        });
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::from_env())
        .setup(move |app| {
            if let Some(socket) = socket {
                instance::listen(socket, app.handle().clone());
            }
            #[cfg(feature = "test-harness")]
            if testing {
                fix_window_size(app.handle());
            }
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("bookimg", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let response = match book_resource(&app, request.uri().path()) {
                    Some((bytes, mime)) => {
                        let mut builder = tauri::http::Response::builder()
                            .header("Content-Type", mime)
                            .header("X-Content-Type-Options", "nosniff")
                            .header("Cache-Control", "max-age=3600");
                        if mime == "image/svg+xml" {
                            builder = builder.header(
                                "Content-Security-Policy",
                                "default-src 'none'; style-src 'unsafe-inline'; sandbox",
                            );
                        }
                        builder.body(bytes)
                    }
                    None => tauri::http::Response::builder()
                        .status(404)
                        .body(Vec::new()),
                };
                respond_or_500(responder, response, "book resource");
            });
        })
        .register_asynchronous_uri_scheme_protocol("bookcover", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let response = match book_cover(&app, request.uri().path()) {
                    Ok(bytes) => tauri::http::Response::builder()
                        .header("Content-Type", "image/jpeg")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Cache-Control", "max-age=3600")
                        .body(bytes),
                    Err(e) => {
                        log::error!("No cover served for {}: {e}", request.uri().path());
                        tauri::http::Response::builder()
                            .status(404)
                            .body(Vec::new())
                    }
                };
                respond_or_500(responder, response, "book cover");
            });
        })
        .register_asynchronous_uri_scheme_protocol("bookpage", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let response = match page_image(&app, request.uri().path()) {
                    Ok(bytes) => tauri::http::Response::builder()
                        .header("Content-Type", "image/png")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Cache-Control", "max-age=600")
                        .body(bytes),
                    Err(e) => {
                        log::info!("No page served for {}: {e}", request.uri().path());
                        tauri::http::Response::builder()
                            .status(503)
                            .body(Vec::new())
                    }
                };
                respond_or_500(responder, response, "page");
            });
        });

    #[cfg(feature = "test-harness")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        launch_info,
        library,
        add_to_library,
        choose_for_library,
        remove_from_library,
        remove_library_folder,
        book_details,
        book_details_batch,
        open_book,
        load_chapter,
        save_place,
        set_reading,
        annotations,
        add_annotation,
        edit_annotation,
        delete_annotation,
        marks,
        set_mark,
        delete_mark,
        add_page_annotation,
        set_page_mark,
        save_page_place,
        pdf_layer,
        pdf_look,
        pdf_watch,
        pdf_page_text,
        pdf_find_pages,
        synctex_inverse,
        search_book,
        book_stats,
        chapter_html,
        export_notes,
        open_in_viewer,
        reading_history,
        forget_history,
        keymap_problems,
        keymap,
        open_external,
        appearance,
        save_prefs,
        system_fonts,
        script_shot,
        script_note,
        script_mouse,
        lookup_targets,
        lookup_run,
        lookup_cancel,
        copy_text,
        quit,
        take_open_request,
        perf_report
    ]);
    #[cfg(not(feature = "test-harness"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        launch_info,
        library,
        add_to_library,
        choose_for_library,
        remove_from_library,
        remove_library_folder,
        book_details,
        book_details_batch,
        open_book,
        load_chapter,
        save_place,
        set_reading,
        annotations,
        add_annotation,
        edit_annotation,
        delete_annotation,
        marks,
        set_mark,
        delete_mark,
        add_page_annotation,
        set_page_mark,
        save_page_place,
        pdf_layer,
        pdf_look,
        pdf_watch,
        pdf_page_text,
        pdf_find_pages,
        synctex_inverse,
        search_book,
        book_stats,
        chapter_html,
        export_notes,
        open_in_viewer,
        reading_history,
        forget_history,
        keymap_problems,
        keymap,
        open_external,
        appearance,
        save_prefs,
        system_fonts,
        lookup_targets,
        lookup_run,
        lookup_cancel,
        copy_text,
        quit,
        take_open_request
    ]);

    let app = builder
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                ask_page_to_quit(window.app_handle());
            }
            tauri::WindowEvent::Destroyed => {
                window.state::<AppState>().lookups.cancel_all();
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("failed to start the reader");
    app.run(|app, event| {
        if let tauri::RunEvent::Exit = event {
            app.state::<AppState>().lookups.cancel_all();
        }
        // A book opened from the Finder, or dropped on the Dock icon.
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let tauri::RunEvent::Opened { urls } = event {
            for url in urls {
                match url.to_file_path() {
                    Ok(path) => instance::deliver(app, Some(path)),
                    Err(()) => log::error!("Asked to open {url}, which is not a file"),
                }
            }
        }
    });
    drop(instance);
}
