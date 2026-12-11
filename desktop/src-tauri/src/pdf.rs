//! PDF and DjVu documents. Pages are drawn by the core's render service,
//! the one the terminal app uses, so theming, DjVu and reloading a file
//! that changed on disk behave the same in both. The service thinks in
//! terminal cells; it is given cells one pixel square and a view one pixel
//! high, which makes it fit every page to the width asked for.

use crate::search::{self, Hit};
use bookokrat::pdf::synctex::{SyncTexCommand, SyncTexListener, SyncTexScanner};
use bookokrat::pdf::{PageData, RenderResponse, RenderService, RequestId, TocEntry, TocTarget};
use bookokrat::search_engine::SearchLine;
use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WORKERS: usize = 3;
const CACHED_PAGES: usize = 24;
/// Maximum uncompressed pixel bytes held in the PDF page cache (160 MiB).
const PAGE_CACHE_MAX_BYTES: usize = 160 * 1024 * 1024;
/// Maximum encoded PNG bytes held in the PNG cache (64 MiB).
const PNG_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Pages waiting to be drawn beyond this many are dropped, oldest first:
/// they were asked for on the way past and are no longer on screen.
const QUEUE_LIMIT: usize = 12;

/// How pages are coloured. `paper` and `ink` are the theme's page and text
/// colours as 0xRRGGBB; with `themed` off the document keeps its own.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Look {
    pub themed: bool,
    pub paper: i32,
    pub ink: i32,
    /// Whether pictures take the theme's colours too.
    pub tint_images: bool,
}

impl Look {
    fn colors(&self) -> (i32, i32) {
        if self.themed {
            (self.paper, self.ink)
        } else {
            (-1, -1)
        }
    }
}

type PageReply = mpsc::Sender<Result<Arc<PageData>, String>>;

enum Cmd {
    Page {
        page: usize,
        width: u16,
        reply: PageReply,
    },
    Look(Look),
    Watch(bool),
}

/// A watched file as it is after being read again.
pub struct Reloaded {
    pub pages: Vec<(f32, f32)>,
    pub toc: Vec<TocEntry>,
    pub number_offset: Option<i32>,
}

pub(crate) struct PngCache {
    generation: u64,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    order: VecDeque<(usize, u16)>,
    entries: HashMap<(usize, u16), Arc<Vec<u8>>>,
}

impl PngCache {
    pub(crate) fn new() -> Self {
        Self::with_limits(CACHED_PAGES, PNG_CACHE_MAX_BYTES)
    }

    pub(crate) fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            generation: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
            total_bytes: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    pub(crate) fn get(&mut self, generation: u64, key: (usize, u16)) -> Option<Arc<Vec<u8>>> {
        if self.generation != generation {
            self.clear(generation);
            return None;
        }
        let hit = self.entries.get(&key).cloned()?;
        // True LRU: promote accessed key to most-recently-used position.
        if let Some(pos) = self.order.iter().position(|k| *k == key) {
            self.order.remove(pos);
            self.order.push_back(key);
        }
        Some(hit)
    }

    pub(crate) fn insert(&mut self, generation: u64, key: (usize, u16), bytes: Arc<Vec<u8>>) {
        if self.generation != generation {
            self.clear(generation);
        }
        let added = bytes.len();
        if let Some(prev) = self.entries.insert(key, bytes) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
            if let Some(pos) = self.order.iter().position(|k| *k == key) {
                self.order.remove(pos);
            }
        }
        self.order.push_back(key);
        self.total_bytes += added;
        while (self.order.len() > self.max_entries || self.total_bytes > self.max_bytes)
            && self.order.len() > 1
        {
            if let Some(oldest) = self.order.pop_front()
                && let Some(evicted) = self.entries.remove(&oldest)
            {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
            }
        }
    }

    pub(crate) fn clear(&mut self, generation: u64) {
        self.generation = generation;
        self.total_bytes = 0;
        self.order.clear();
        self.entries.clear();
    }

    #[cfg(test)]
    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// A way to ask the open document for pages from any thread.
#[derive(Clone)]
pub struct Handle {
    tx: flume::Sender<Cmd>,
    generation: Arc<AtomicU64>,
    pngs: Arc<Mutex<PngCache>>,
}

impl Handle {
    /// A page drawn `width` pixels wide. Waits for it to be drawn.
    pub fn page(&self, page: usize, width: u16) -> Result<Arc<PageData>, String> {
        if width == 0 {
            return Err("Invalid page width (0)".to_string());
        }
        let (reply, answer) = mpsc::channel();
        self.tx
            .send(Cmd::Page { page, width, reply })
            .map_err(|_| "The document was closed".to_string())?;
        answer
            .recv_timeout(Duration::from_secs(30))
            .map_err(|_| format!("Page {} took too long to draw", page + 1))?
    }

    /// A page drawn `width` pixels wide as PNG bytes, reusing cached encodings
    /// while the document's look and version stay the same.
    pub fn png(&self, page: usize, width: u16) -> Result<Arc<Vec<u8>>, String> {
        if width == 0 {
            return Err("Invalid page width (0)".to_string());
        }
        let epoch = self.generation.load(Ordering::Acquire);
        if let Some(cached) = self
            .pngs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(epoch, (page, width))
        {
            return Ok(cached);
        }
        let data = self.page(page, width)?;
        let encoded = Arc::new(png(&data)?);
        let now = self.generation.load(Ordering::Acquire);
        if now == epoch {
            self.pngs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(epoch, (page, width), encoded.clone());
        }
        Ok(encoded)
    }

    pub fn set_look(&self, look: Look) {
        let next = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.pngs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear(next);
        let _ = self.tx.send(Cmd::Look(look));
    }

    pub fn set_watching(&self, on: bool) {
        let _ = self.tx.send(Cmd::Watch(on));
    }
}

pub struct OpenPdf {
    pub path: String,
    /// Leads the URLs of this opening's pages.
    pub opening: String,
    pub title: String,
    pub author: Option<String>,
    /// Each page's width and height in the document's own units (points).
    pub pages: Vec<(f32, f32)>,
    pub toc: Vec<TocEntry>,
    /// What the page numbers printed in the document differ from its page
    /// positions by, when that could be told.
    pub number_offset: Option<i32>,
    pub handle: Handle,
    pub synctex: Option<Arc<SyncTexScanner>>,
    _synctex_listener: Option<SyncTexListener>,
    engine: Option<search::Index>,
    /// Each page's text in lower case with its spacing evened out, read
    /// the first time `/` looks for something.
    folded: Option<Vec<String>>,
    /// Counts reloads, so that text read before one is not kept after it.
    text_version: u64,
}

/// What reading a document's text takes, so that it can be read without
/// holding the open document, which pages are drawn from meanwhile.
pub struct TextSource {
    path: String,
    pages: usize,
    heights: Vec<f32>,
    opening: String,
    version: u64,
}

impl TextSource {
    /// Every page's text as lines to search.
    pub fn lines(&self) -> Vec<(usize, Vec<SearchLine>)> {
        let path = Path::new(&self.path);
        if is_djvu(path) {
            let Ok(doc) = rdjvu::Document::open(path)
                .inspect_err(|e| log::error!("Failed to open {path:?} for search: {e}"))
            else {
                return Vec::new();
            };
            return (0..doc.page_count())
                .map(|index| {
                    let text = doc
                        .page(index)
                        .ok()
                        .and_then(|page| page.text_layer().ok().flatten())
                        .map(|layer| layer.text)
                        .unwrap_or_default();
                    let lines = text
                        .lines()
                        .enumerate()
                        .filter(|(_, line)| !line.trim().is_empty())
                        .map(|(node_index, line)| SearchLine {
                            text: line.trim_end().to_string(),
                            node_index,
                            y_bounds: None,
                        })
                        .collect();
                    (index, lines)
                })
                .collect();
        }
        let Ok(doc) = mupdf::Document::open(&self.path)
            .inspect_err(|e| log::error!("Failed to open {path:?} for search: {e}"))
        else {
            return Vec::new();
        };
        (0..self.pages)
            .map(|index| (index, pdf_lines(&doc, index)))
            .collect()
    }

    /// Each page's text the way `/` compares it, built from already-extracted lines.
    pub fn folded_from(&self, extracted: &[(usize, Vec<SearchLine>)]) -> Vec<String> {
        let mut pages = vec![String::new(); self.pages];
        for (index, lines) in extracted {
            let text: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
            if let Some(page) = pages.get_mut(*index) {
                *page = fold(&text.join(" "));
            }
        }
        pages
    }

    /// Runs a search on an index made from this text.
    pub fn search(&self, index: &search::Index, query: &str) -> Vec<Hit> {
        index.run(query, Some(&self.heights))
    }
}

/// Text as `/` compares it: lower case, typographic quotes and dashes as
/// the plain keys, any run of spacing as one space.
fn fold(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|ch| match ch {
            '‘' | '’' => '\'',
            '“' | '”' | '„' => '"',
            '‐' | '‑' | '–' | '—' => '-',
            other => other,
        })
        .collect();
    plain
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_djvu(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "djvu" | "djv"))
}

/// The size of every page, without drawing any.
fn page_sizes(path: &Path) -> Result<Vec<(f32, f32)>, String> {
    if is_djvu(path) {
        let doc =
            rdjvu::Document::open(path).map_err(|e| format!("Failed to open {path:?}: {e}"))?;
        return Ok((0..doc.page_count())
            .map(|index| match doc.page(index) {
                Ok(page) => (page.display_width() as f32, page.display_height() as f32),
                Err(e) => {
                    log::error!("Failed to read page {index} of {path:?}: {e}");
                    (612.0, 792.0)
                }
            })
            .collect());
    }
    let doc = mupdf::Document::open(path.to_string_lossy().as_ref())
        .map_err(|e| format!("Failed to open {path:?}: {e}"))?;
    let count = doc
        .page_count()
        .map_err(|e| format!("Failed to count the pages of {path:?}: {e}"))?;
    Ok((0..count)
        .map(|index| {
            let bounds = doc.load_page(index).and_then(|page| page.bounds());
            match bounds {
                Ok(b) if b.x1 > b.x0 && b.y1 > b.y0 => (b.x1 - b.x0, b.y1 - b.y0),
                Ok(_) => (612.0, 792.0),
                Err(e) => {
                    log::error!("Failed to measure page {index} of {path:?}: {e}");
                    (612.0, 792.0)
                }
            }
        })
        .collect())
}

/// The most common difference between printed page numbers and positions.
fn number_offset(samples: &[(usize, i32)]) -> Option<i32> {
    let mut counts: HashMap<i32, usize> = HashMap::new();
    for (page, printed) in samples {
        *counts.entry(printed - *page as i32).or_default() += 1;
    }
    counts
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .max_by_key(|(_, count)| *count)
        .map(|(offset, _)| offset)
}

struct Waiting {
    page: usize,
    width: u16,
    reply: PageReply,
}

/// Owns the render service: takes requests and hands out finished pages using
/// event-driven `flume::Selector` (zero polling, per-width rendering, no
/// unsolicited page-0 renders).
fn pump(
    path: PathBuf,
    look: Look,
    rx: flume::Receiver<Cmd>,
    ready: mpsc::Sender<Result<bookokrat::pdf::DocumentInfo, String>>,
    generation: Arc<AtomicU64>,
    pngs: Arc<Mutex<PngCache>>,
    on_reload: impl Fn(Reloaded),
) {
    let (black, white) = look.colors();
    let mut service = RenderService::with_desktop_config(
        path.clone(),
        black,
        white,
        look.tint_images,
        WORKERS,
        CACHED_PAGES,
        PAGE_CACHE_MAX_BYTES,
    );
    match service.document_info() {
        Some(info) => {
            let _ = ready.send(Ok(info.clone()));
        }
        None => {
            let _ = ready.send(Err(format!("Failed to open {path:?}")));
            return;
        }
    }

    // Newest last; pages are drawn newest first, since those are the ones
    // on screen now.
    let mut queue: Vec<Waiting> = Vec::new();
    let mut drawing: HashMap<RequestId, (usize, u16)> = HashMap::new();
    let mut waiting: Vec<Waiting> = Vec::new();
    let fail = |list: &mut Vec<Waiting>, why: &str| {
        for item in list.drain(..) {
            let _ = item.reply.send(Err(why.to_string()));
        }
    };

    enum Event {
        Cmd(Result<Cmd, flume::RecvError>),
        Resp(Result<RenderResponse, flume::RecvError>),
    }

    loop {
        while queue.len() > QUEUE_LIMIT {
            let dropped = queue.remove(0);
            let _ = dropped
                .reply
                .send(Err("Skipped: the page is no longer on screen".to_string()));
        }
        while drawing.len() < WORKERS {
            let Some(next) = queue.pop() else { break };
            if next.width == 0 {
                let _ = next.reply.send(Err("Invalid page width (0)".to_string()));
                continue;
            }
            if let Some(data) = service.get_cached_page_at_width(next.page, next.width) {
                let _ = next.reply.send(Ok(data));
                continue;
            }
            let key = (next.page, next.width);
            if !waiting.iter().any(|w| (w.page, w.width) == key) {
                let id = service.request_page_at_width(next.page, next.width);
                drawing.insert(id, key);
            }
            waiting.push(next);
        }

        let event = {
            let resp_rx = service.response_receiver().clone();
            flume::Selector::new()
                .recv(&rx, Event::Cmd)
                .recv(&resp_rx, Event::Resp)
                .wait()
        };

        match event {
            Event::Cmd(Ok(Cmd::Page { page, width, reply })) => {
                queue.push(Waiting { page, width, reply });
            }
            Event::Cmd(Ok(Cmd::Look(next))) => {
                fail(&mut queue, "The page colours changed");
                fail(&mut waiting, "The page colours changed");
                drawing.clear();
                let (black, white) = next.colors();
                service.set_look_passive(black, white, next.tint_images);
            }
            Event::Cmd(Ok(Cmd::Watch(on))) => {
                if on {
                    service.enable_watching();
                } else {
                    service.disable_watching();
                }
            }
            Event::Cmd(Err(_)) | Event::Resp(Err(_)) => break,
            Event::Resp(Ok(raw_response)) => {
                let Some(response) = service.handle_response(raw_response) else {
                    continue;
                };
                match response {
                    RenderResponse::Page { id, data, .. } => {
                        let Some(key) = drawing.remove(&id) else {
                            continue;
                        };
                        waiting.retain(|w| {
                            if (w.page, w.width) == key {
                                let _ = w.reply.send(Ok(data.clone()));
                                false
                            } else {
                                true
                            }
                        });
                    }
                    RenderResponse::Error { id, error } => {
                        let Some(key) = drawing.remove(&id) else {
                            log::error!("The render service reported: {error}");
                            continue;
                        };
                        log::error!("Failed to draw page {} of {path:?}: {error}", key.0);
                        let message = format!("Failed to draw page {}: {error}", key.0 + 1);
                        waiting.retain(|w| {
                            if (w.page, w.width) == key {
                                let _ = w.reply.send(Err(message.clone()));
                                false
                            } else {
                                true
                            }
                        });
                    }
                    RenderResponse::Reloaded { .. } => {
                        let next = generation.fetch_add(1, Ordering::AcqRel) + 1;
                        pngs.lock().unwrap_or_else(|e| e.into_inner()).clear(next);
                        fail(&mut queue, "The document was reloaded");
                        fail(&mut waiting, "The document was reloaded");
                        drawing.clear();
                        let info = service.document_info();
                        match page_sizes(&path) {
                            Ok(pages) => on_reload(Reloaded {
                                pages,
                                toc: info.map(|info| info.toc.clone()).unwrap_or_default(),
                                number_offset: info
                                    .and_then(|info| number_offset(&info.page_number_samples)),
                            }),
                            Err(e) => log::error!("Failed to measure the reloaded document: {e}"),
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

impl OpenPdf {
    /// Opens a document. `on_reload` runs when a watched file changes on
    /// disk; `on_forward` when an editor asks to see a source line.
    pub fn open(
        path: &str,
        opening: String,
        look: Look,
        on_reload: impl Fn(Reloaded) + Send + 'static,
        on_forward: impl Fn(String, u32) + Send + 'static,
    ) -> Result<Self, String> {
        let file = PathBuf::from(path);
        let pages = page_sizes(&file)?;
        if pages.is_empty() {
            return Err(format!("{path} has no pages"));
        }
        let (tx, rx) = flume::unbounded();
        let (ready_tx, ready) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let pngs = Arc::new(Mutex::new(PngCache::new()));
        let pump_path = file.clone();
        let pump_gen = generation.clone();
        let pump_pngs = pngs.clone();
        std::thread::Builder::new()
            .name("pdf-pages".into())
            .spawn(move || pump(pump_path, look, rx, ready_tx, pump_gen, pump_pngs, on_reload))
            .map_err(|e| format!("Failed to start the page renderer: {e}"))?;
        let info = ready
            .recv()
            .map_err(|_| format!("Failed to open {path}"))??;

        let title = info.title.unwrap_or_else(|| {
            file.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string())
        });

        let (synctex, listener) = Self::synctex(&file, on_forward);
        Ok(Self {
            path: path.to_string(),
            opening,
            title,
            author: info.author,
            pages,
            toc: info.toc,
            number_offset: number_offset(&info.page_number_samples),
            handle: Handle {
                tx,
                generation,
                pngs,
            },
            synctex,
            _synctex_listener: listener,
            engine: None,
            folded: None,
            text_version: 0,
        })
    }

    /// Loads the SyncTeX data beside a PDF made by TeX, and listens for
    /// the editor asking to be shown a line (`bookokrat --synctex-forward`).
    fn synctex(
        file: &Path,
        on_forward: impl Fn(String, u32) + Send + 'static,
    ) -> (Option<Arc<SyncTexScanner>>, Option<SyncTexListener>) {
        let Some(sidecar) = SyncTexScanner::find_synctex_file(file) else {
            return (None, None);
        };
        let scanner = match SyncTexScanner::open(&sidecar) {
            Ok(scanner) => Arc::new(scanner),
            Err(e) => {
                log::error!("Failed to load SyncTeX data from {sidecar:?}: {e}");
                return (None, None);
            }
        };
        let (tx, rx) = flume::unbounded();
        let socket = bookokrat::pdf::synctex::synctex_socket_path(file);
        let listener = match SyncTexListener::start(socket.clone(), tx) {
            Ok(listener) => Some(listener),
            Err(e) => {
                log::error!("Failed to listen for SyncTeX on {socket:?}: {e}");
                None
            }
        };
        if listener.is_some() {
            let spawned = std::thread::Builder::new()
                .name("synctex".into())
                .spawn(move || {
                    for SyncTexCommand::Forward { file, line, .. } in rx {
                        on_forward(file, line);
                    }
                });
            if let Err(e) = spawned {
                log::error!("Failed to start the SyncTeX thread: {e}");
            }
        }
        (Some(scanner), listener)
    }

    pub fn is_djvu(&self) -> bool {
        is_djvu(Path::new(&self.path))
    }

    /// Where a line of the TeX source ended up in the document.
    pub fn forward(&self, file: &str, line: u32) -> Option<Spot> {
        let found = self.synctex.as_ref()?.forward_search(file, line, 0)?;
        let page = found.page.checked_sub(1)?;
        let (width, height) = *self.pages.get(page)?;
        let x = (found.h + found.width * 0.5) as f32 / width;
        let y = (found.v - found.height * 0.5).max(0.0) as f32 / height;
        Some(Spot {
            page,
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        })
    }

    /// The source file and line that a point in the document was set from.
    pub fn inverse(&self, spot: Spot) -> Option<(String, u32)> {
        let (width, height) = *self.pages.get(spot.page)?;
        let found = self.synctex.as_ref()?.inverse_search(
            spot.page + 1,
            f64::from(spot.x * width),
            f64::from(spot.y * height),
        )?;
        Some((found.file, found.line))
    }

    /// Takes on what a reloaded file now holds.
    pub fn reloaded(&mut self, now: Reloaded) {
        self.pages = now.pages;
        self.toc = now.toc;
        self.number_offset = now.number_offset;
        self.engine = None;
        self.folded = None;
        self.text_version += 1;
        // Refresh SyncTeX sidecar data after TeX recompiles the PDF.
        self.synctex = SyncTexScanner::find_synctex_file(Path::new(&self.path))
            .and_then(|sidecar| {
                SyncTexScanner::open(&sidecar)
                    .inspect_err(|e| {
                        log::error!("Failed to reload SyncTeX data from {sidecar:?}: {e}")
                    })
                    .ok()
            })
            .map(Arc::new);
    }

    pub fn text_source(&self) -> TextSource {
        TextSource {
            path: self.path.clone(),
            pages: self.pages.len(),
            heights: self.pages.iter().map(|(_, height)| *height).collect(),
            opening: self.opening.clone(),
            version: self.text_version,
        }
    }

    fn holds(&self, source: &TextSource) -> bool {
        source.opening == self.opening && source.version == self.text_version
    }

    /// The pages some text occurs on, or None while the pages' text has
    /// not been read yet.
    pub fn pages_with(&self, query: &str) -> Option<Vec<usize>> {
        let needle = fold(query);
        if needle.is_empty() {
            return Some(Vec::new());
        }
        let folded = self.folded.as_ref()?;
        Some(
            folded
                .iter()
                .enumerate()
                .filter(|(_, text)| text.contains(&needle))
                .map(|(index, _)| index)
                .collect(),
        )
    }

    /// Keeps the pages' text read from `source`, unless the document has
    /// changed since.
    pub fn keep_folded(&mut self, source: &TextSource, folded: Vec<String>) {
        if self.holds(source) {
            self.folded = Some(folded);
        }
    }

    /// The places a search finds, or None while there is no index yet.
    pub fn search(&self, query: &str) -> Option<Vec<Hit>> {
        let heights: Vec<f32> = self.pages.iter().map(|(_, height)| *height).collect();
        Some(self.engine.as_ref()?.run(query, Some(&heights)))
    }

    /// Keeps an index made from `source`, unless the document has changed since.
    pub fn keep_index(&mut self, source: &TextSource, index: search::Index) {
        if self.holds(source) {
            self.engine = Some(index);
        }
    }

    /// The text of one page, line by line.
    pub fn page_text(&self, page: usize) -> Result<String, String> {
        let lines = if self.is_djvu() {
            let doc = rdjvu::Document::open(Path::new(&self.path))
                .map_err(|e| format!("Failed to open {}: {e}", self.path))?;
            return Ok(doc
                .page(page)
                .ok()
                .and_then(|page| page.text_layer().ok().flatten())
                .map(|layer| layer.text)
                .unwrap_or_default());
        } else {
            let doc = mupdf::Document::open(&self.path)
                .map_err(|e| format!("Failed to open {}: {e}", self.path))?;
            pdf_lines(&doc, page)
        };
        Ok(lines
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

fn pdf_lines(doc: &mupdf::Document, page: usize) -> Vec<SearchLine> {
    use mupdf::TextPageFlags;
    use mupdf::text_page::TextBlockType;
    let Ok(text) = doc
        .load_page(page as i32)
        .and_then(|page| page.to_text_page(TextPageFlags::empty()))
    else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let mut index = 0;
    for block in text.blocks() {
        if block.r#type() != TextBlockType::Text {
            continue;
        }
        for line in block.lines() {
            let bounds = line.bounds();
            let text: String = line.chars().filter_map(|ch| ch.char()).collect();
            if !text.trim().is_empty() {
                lines.push(SearchLine {
                    text,
                    node_index: index,
                    y_bounds: Some((bounds.y0, bounds.y1)),
                });
            }
            index += 1;
        }
    }
    lines
}

/// A drawn page as a PNG. Fast compression: the picture travels a few
/// centimetres, and is drawn again whenever the zoom changes.
pub fn png(data: &PageData) -> Result<Vec<u8>, String> {
    let image = &data.img_data;
    let color = match image.channels {
        3 => image::ExtendedColorType::Rgb8,
        4 => image::ExtendedColorType::Rgba8,
        n => return Err(format!("A page came back with {n} colour channels")),
    };
    let mut out = Vec::with_capacity(image.pixels.len() / 8);
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Up)
        .write_image(&image.pixels, image.width_px, image.height_px, color)
        .map_err(|e| format!("Failed to encode page {}: {e}", data.page_num + 1))?;
    Ok(out)
}

#[derive(Serialize)]
pub struct LineDto {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub block: usize,
    pub text: String,
    /// Where each character of `text` starts, left to right.
    pub xs: Vec<f32>,
}

#[derive(Serialize)]
pub struct LinkDto {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// Target vertical fraction (`0..1`) on `page`, when the PDF link specifies one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The text and links of a page. Positions are fractions of the page's width
/// and height, so they hold at any zoom and require no rasterization.
#[derive(Serialize)]
pub struct PageLayer {
    pub page: usize,
    pub lines: Vec<LineDto>,
    pub links: Vec<LinkDto>,
}

/// Extracts text lines and links directly from the document in page-point
/// coordinates (normalized to `0..1`), decoupled from rasterization and zoom.
pub fn extract_page_layer(path: &Path, page_num: usize) -> Result<PageLayer, String> {
    if is_djvu(path) {
        return extract_djvu_page_layer(path, page_num);
    }
    extract_pdf_page_layer(path, page_num)
}

fn extract_pdf_page_layer(path: &Path, page_num: usize) -> Result<PageLayer, String> {
    use mupdf::destination::DestinationKind;
    use mupdf::text_page::TextBlockType;
    use mupdf::TextPageFlags;

    let doc = mupdf::Document::open(path.to_string_lossy().as_ref())
        .map_err(|e| format!("Failed to open {path:?}: {e}"))?;
    let page = doc
        .load_page(page_num as i32)
        .map_err(|e| format!("Failed to load page {}: {e}", page_num + 1))?;
    let bounds = page
        .bounds()
        .map_err(|e| format!("Failed to measure page {}: {e}", page_num + 1))?;
    let origin_x = bounds.x0;
    let origin_y = bounds.y0;
    let width = (bounds.x1 - bounds.x0).max(1.0);
    let height = (bounds.y1 - bounds.y0).max(1.0);

    let mut lines = Vec::new();
    if let Ok(text_page) = page.to_text_page(TextPageFlags::empty()) {
        let mut block_id = 0usize;
        for block in text_page.blocks() {
            if block.r#type() != TextBlockType::Text {
                continue;
            }
            for line in block.lines() {
                let bbox = line.bounds();
                let mut text = String::new();
                let mut xs = Vec::new();
                for ch in line.chars() {
                    if let Some(c) = ch.char() {
                        text.push(c);
                        xs.push((ch.origin().x - origin_x) / width);
                    }
                }
                if !text.is_empty() {
                    lines.push(LineDto {
                        x0: (bbox.x0 - origin_x) / width,
                        y0: (bbox.y0 - origin_y) / height,
                        x1: (bbox.x1 - origin_x) / width,
                        y1: (bbox.y1 - origin_y) / height,
                        block: block_id,
                        text,
                        xs,
                    });
                }
            }
            block_id += 1;
        }
    }

    let mut links = Vec::new();
    if let Ok(page_links) = page.links() {
        for link in page_links {
            let rect = link.bounds;
            if rect.is_empty() {
                continue;
            }
            let (dest_page, dest_y, url) = if let Some(dest) = link.dest {
                let target_page = dest.loc.page_number as usize;
                let top_pt = match dest.kind {
                    DestinationKind::XYZ { top: Some(top), .. }
                    | DestinationKind::FitH { top }
                    | DestinationKind::FitR { top, .. } => Some(top),
                    _ => None,
                };
                let dest_y = top_pt.and_then(|top| {
                    let target_bounds = doc
                        .load_page(target_page as i32)
                        .and_then(|p| p.bounds())
                        .ok()?;
                    let target_h = (target_bounds.y1 - target_bounds.y0).max(1.0);
                    Some(((top - target_bounds.y0) / target_h).clamp(0.0, 1.0))
                });
                (Some(target_page), dest_y, None)
            } else if !link.uri.is_empty() {
                (None, None, Some(link.uri))
            } else {
                continue;
            };
            links.push(LinkDto {
                x0: (rect.x0.min(rect.x1) - origin_x) / width,
                y0: (rect.y0.min(rect.y1) - origin_y) / height,
                x1: (rect.x0.max(rect.x1) - origin_x) / width,
                y1: (rect.y0.max(rect.y1) - origin_y) / height,
                page: dest_page,
                y: dest_y,
                url,
            });
        }
    }

    Ok(PageLayer {
        page: page_num,
        lines,
        links,
    })
}

fn extract_djvu_page_layer(path: &Path, page_num: usize) -> Result<PageLayer, String> {
    use rdjvu::TextZoneKind;

    let doc = rdjvu::Document::open(path).map_err(|e| format!("Failed to open {path:?}: {e}"))?;
    let page = doc
        .page(page_num)
        .map_err(|e| format!("Failed to load page {}: {e}", page_num + 1))?;
    let width = (page.display_width() as f32).max(1.0);
    let height = (page.display_height() as f32).max(1.0);
    let Ok(Some(text_layer)) = page.text_layer() else {
        return Ok(PageLayer {
            page: page_num,
            lines: Vec::new(),
            links: Vec::new(),
        });
    };
    let Some(ref root) = text_layer.root else {
        return Ok(PageLayer {
            page: page_num,
            lines: Vec::new(),
            links: Vec::new(),
        });
    };

    fn collect_lines(
        zone: &rdjvu::TextZone,
        full_text: &str,
        width: f32,
        height: f32,
        block_id: &mut usize,
        out: &mut Vec<LineDto>,
    ) {
        match zone.kind {
            TextZoneKind::Line => {
                let start = zone.text_start.min(full_text.len());
                let end = (zone.text_start + zone.text_len).min(full_text.len());
                let text = full_text
                    .get(start..end)
                    .unwrap_or("")
                    .trim_end_matches(['\r', '\n']);
                if !text.is_empty() {
                    let x0 = (zone.x as f32 / width).clamp(0.0, 1.0);
                    let x1 = ((zone.x + zone.width) as f32 / width).clamp(0.0, 1.0);
                    // DjVu Y is bottom-up; flip to top-down 0..1.
                    let y0 = (1.0 - (zone.y + zone.height) as f32 / height).clamp(0.0, 1.0);
                    let y1 = (1.0 - zone.y as f32 / height).clamp(0.0, 1.0);
                    let chars: Vec<char> = text.chars().collect();
                    let span = (x1 - x0).max(0.0);
                    let n = chars.len().max(1) as f32;
                    let xs = (0..chars.len()).map(|i| x0 + span * (i as f32 / n)).collect();
                    out.push(LineDto {
                        x0,
                        y0,
                        x1,
                        y1,
                        block: *block_id,
                        text: text.to_string(),
                        xs,
                    });
                }
            }
            TextZoneKind::Paragraph | TextZoneKind::Region | TextZoneKind::Column => {
                *block_id += 1;
                for child in &zone.children {
                    collect_lines(child, full_text, width, height, block_id, out);
                }
            }
            _ => {
                for child in &zone.children {
                    collect_lines(child, full_text, width, height, block_id, out);
                }
            }
        }
    }

    let mut lines = Vec::new();
    let mut block_id = 0usize;
    collect_lines(root, &text_layer.text, width, height, &mut block_id, &mut lines);

    Ok(PageLayer {
        page: page_num,
        lines,
        links: Vec::new(),
    })
}

/// Renders the first page of a DjVu document scaled to `max_width` for library covers.
pub fn render_djvu_cover(path: &Path, max_width: u32) -> Result<image::DynamicImage, String> {
    let doc = rdjvu::Document::open(path).map_err(|e| format!("Failed to open {path:?}: {e}"))?;
    let page = doc
        .page(0)
        .map_err(|e| format!("Failed to load page 1 of {path:?}: {e}"))?;
    let native_w = page.display_width().max(1);
    let native_h = page.display_height().max(1);
    let target_w = native_w.min(max_width).max(1);
    let target_h = ((native_h as f64 * target_w as f64 / native_w as f64).round() as u32).max(1);
    let pixmap = if target_w >= native_w && target_h >= native_h {
        page.render()
    } else {
        page.render_aa(target_w, target_h, 0.0)
    }
    .map_err(|e| format!("Failed to render first page of {path:?}: {e}"))?;
    let pixel_count = pixmap.width as usize * pixmap.height as usize;
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for i in 0..pixel_count {
        let base = i * 4;
        rgb.push(pixmap.data[base]);
        rgb.push(pixmap.data[base + 1]);
        rgb.push(pixmap.data[base + 2]);
    }
    image::RgbImage::from_raw(pixmap.width, pixmap.height, rgb)
        .map(image::DynamicImage::ImageRgb8)
        .ok_or_else(|| format!("The first page of {path:?} came out the wrong size"))
}

/// The page a contents entry leads to, if it leads into the document.
pub fn toc_page(entry: &TocEntry, pages: usize, number_offset: Option<i32>) -> Option<usize> {
    let page = match &entry.target {
        TocTarget::InternalPage(page) => *page as i64,
        TocTarget::PrintedPage(printed) => *printed as i64 - i64::from(number_offset.unwrap_or(1)),
        TocTarget::External(_) => return None,
    };
    (page >= 0 && (page as usize) < pages).then_some(page as usize)
}

/// A point on a page, as fractions of its width and height.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Spot {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

/// Where the document was left, kept beside the terminal app's own record.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub page: usize,
    /// How far down the page the view starts, as a fraction of its height.
    pub offset: f32,
}

pub type Shared = Mutex<Option<OpenPdf>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_cache_evicts_lru_and_enforces_byte_budget() {
        let mut cache = PngCache::with_limits(4, 10);
        cache.insert(1, (0, 800), Arc::new(vec![0u8; 4]));
        cache.insert(1, (1, 800), Arc::new(vec![0u8; 4]));
        assert_eq!(cache.total_bytes(), 8);

        // Promote page 0 so page 1 becomes least-recently-used.
        assert!(cache.get(1, (0, 800)).is_some());

        // Inserting 5 bytes exceeds budget (8 + 5 = 13 > 10), evicting page 1 first.
        cache.insert(1, (2, 800), Arc::new(vec![0u8; 5]));
        assert!(cache.get(1, (1, 800)).is_none());
        assert!(cache.get(1, (0, 800)).is_some());
        assert!(cache.get(1, (2, 800)).is_some());
        assert_eq!(cache.total_bytes(), 9);
        assert_eq!(cache.len(), 2);

        // Generation change clears cache.
        assert!(cache.get(2, (0, 800)).is_none());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn fold_normalizes_quotes_dashes_and_whitespace() {
        assert_eq!(
            fold("  “Hello”—‘world’\t\n  again  "),
            "\"hello\"-'world' again"
        );
    }

    #[test]
    fn number_offset_requires_consensus() {
        assert_eq!(number_offset(&[(10, 1)]), None);
        assert_eq!(number_offset(&[(10, 1), (11, 2), (12, 3), (5, 99)]), Some(-9));
    }
}
