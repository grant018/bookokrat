//! EPUB book model, chapter grouping, TOC/landmark heuristics, and styling.

use crate::{dto, place, search};
use bookokrat::markdown::{Block, Document};
use bookokrat::parsing::book_styles::{self, StyleSheet};
use bookokrat::parsing::html_to_markdown::HtmlToMarkdownConverter;
use bookokrat::table_of_contents::TocItem;
use epub::doc::EpubDoc;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) type Epub = EpubDoc<BufReader<File>>;

#[derive(Clone, Serialize)]
pub(crate) struct TocDto {
    pub(crate) title: String,
    pub(crate) chapter: Option<usize>,
    pub(crate) anchor: Option<String>,
    /// For an entry made from a heading: the chapter block it is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) node: Option<usize>,
    pub(crate) children: Vec<TocDto>,
}

/// A book is a run of files (its spine), and publishers often split one
/// chapter over several: the text up to a full-page map, the map, the text
/// after it. The reader shows each chapter whole, so its chapters are groups
/// of files. The terminal app and the bookmarks it shares count by file, so
/// places are translated on the way in and out.
pub(crate) struct OpenBook {
    pub(crate) path: String,
    pub(crate) opening: String,
    pub(crate) title: String,
    pub(crate) author: Option<String>,
    pub(crate) doc: Epub,
    /// The files of each chapter, as spine positions.
    pub(crate) chapters: Vec<Vec<usize>>,
    /// For each spine position, its chapter and where it comes in it.
    pub(crate) chapter_of: Vec<(usize, usize)>,
    pub(crate) chapter_titles: HashMap<usize, String>,
    pub(crate) chapter_paths: HashMap<PathBuf, (usize, usize)>,
    /// The block each file of a chapter starts at, once counted.
    pub(crate) part_starts: HashMap<usize, Vec<usize>>,
    /// The book's style sheets as read so far, by the files and the CSS
    /// written in place that a chapter draws them from.
    pub(crate) styles: HashMap<String, Arc<StyleSheet>>,
    /// The whole book's text, read the first time it is searched.
    pub(crate) engine: Option<search::Index>,
    /// Each chapter's title and number of words, counted along with `engine`.
    pub(crate) words: Option<Vec<(usize, String, usize)>>,
}

impl OpenBook {
    /// A copy of the book that reads from `doc`, a second opening of the
    /// same file, so that long reading can go on outside the lock.
    pub(crate) fn twin(&self, doc: Epub) -> OpenBook {
        OpenBook {
            path: self.path.clone(),
            opening: self.opening.clone(),
            title: self.title.clone(),
            author: self.author.clone(),
            doc,
            chapters: self.chapters.clone(),
            chapter_of: self.chapter_of.clone(),
            chapter_titles: self.chapter_titles.clone(),
            chapter_paths: self.chapter_paths.clone(),
            part_starts: self.part_starts.clone(),
            styles: self.styles.clone(),
            engine: None,
            words: None,
        }
    }

    pub(crate) fn document(
        &mut self,
        spine_index: usize,
    ) -> Result<(Option<PathBuf>, Document), String> {
        if !self.doc.set_current_chapter(spine_index) {
            return Err(format!("The book has no file {spine_index}"));
        }
        let path = self.doc.get_current_path();
        let (html, _mime) = self.doc.get_current_str().unwrap_or_default();
        Ok((
            path,
            HtmlToMarkdownConverter::keeping_scripts().convert(&html),
        ))
    }

    /// The file as the page shows it: the blocks of `document`, with what
    /// the book's style sheets say about the text kept.
    pub(crate) fn styled_document(
        &mut self,
        spine_index: usize,
    ) -> Result<(Option<PathBuf>, Document), String> {
        if !self.doc.set_current_chapter(spine_index) {
            return Err(format!("The book has no file {spine_index}"));
        }
        let path = self.doc.get_current_path();
        let (html, _mime) = self.doc.get_current_str().unwrap_or_default();
        let styles = self.styles_of(path.as_deref(), &html);
        Ok((
            path,
            HtmlToMarkdownConverter::keeping_scripts()
                .styled_by(styles)
                .convert(&html),
        ))
    }

    fn styles_of(&mut self, chapter_path: Option<&Path>, html: &str) -> Arc<StyleSheet> {
        let sources = book_styles::sources(html);
        let folder = chapter_path
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new(""));
        let files: Vec<PathBuf> = sources
            .linked
            .iter()
            .map(|href| {
                let href = href.split(['#', '?']).next().unwrap_or(href);
                dto::normalize(&folder.join(dto::percent_decode(href)))
            })
            .collect();
        let mut key = String::new();
        for file in &files {
            key.push_str(&file.to_string_lossy());
            key.push('\n');
        }
        for css in &sources.embedded {
            key.push('\n');
            key.push_str(css);
        }
        if let Some(known) = self.styles.get(&key) {
            return known.clone();
        }
        let mut sheet = StyleSheet::default();
        for file in &files {
            match self.doc.get_resource_str_by_path(file) {
                Some(css) => sheet.add(&css),
                None => log::warn!("Failed to read the style sheet {file:?} from the book"),
            }
        }
        for css in &sources.embedded {
            sheet.add(css);
        }
        let sheet = Arc::new(sheet);
        self.styles.insert(key, sheet.clone());
        sheet
    }

    pub(crate) fn part_starts(&mut self, chapter: usize) -> Result<Vec<usize>, String> {
        if let Some(starts) = self.part_starts.get(&chapter) {
            return Ok(starts.clone());
        }
        let parts = self
            .chapters
            .get(chapter)
            .cloned()
            .ok_or_else(|| format!("Chapter {chapter} is out of range"))?;
        let mut starts = Vec::with_capacity(parts.len());
        let mut blocks = 0;
        for part in parts {
            starts.push(blocks);
            blocks += self.document(part)?.1.blocks.len();
        }
        self.part_starts.insert(chapter, starts.clone());
        Ok(starts)
    }

    /// A place counted by the reader's chapters, as the file and block the
    /// terminal app would record.
    pub(crate) fn place_by_file(&mut self, place: place::Place) -> Result<place::Place, String> {
        let starts = self.part_starts(place.chapter)?;
        let part = starts
            .iter()
            .rposition(|start| *start <= place.node)
            .unwrap_or(0);
        Ok(place::Place {
            chapter: self.chapters[place.chapter][part],
            node: place.node - starts[part],
            offset: place.offset,
        })
    }

    /// The spine position of one of the book's files, from its path in the book.
    pub(crate) fn file_of(&self, href: &str) -> Option<usize> {
        self.doc
            .spine
            .iter()
            .position(|item| {
                self.doc
                    .resources
                    .get(&item.idref)
                    .is_some_and(|r| r.path.to_string_lossy() == href)
            })
            .or_else(|| {
                self.doc.spine.iter().position(|item| {
                    self.doc.resources.get(&item.idref).is_some_and(|resource| {
                        place::path_matches_href(&resource.path.to_string_lossy(), href)
                    })
                })
            })
    }

    pub(crate) fn href_of(&self, spine_index: usize) -> String {
        self.doc
            .spine
            .get(spine_index)
            .and_then(|item| self.doc.resources.get(&item.idref))
            .map(|resource| resource.path.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("chapter_{spine_index}"))
    }

    /// Each chapter's title and its text as lines to search, with the
    /// chapter block each line is in. Parses every spine file once, filling
    /// `part_starts`, search lines, and fallback heading titles in a single pass.
    pub(crate) fn text_by_chapter(
        &mut self,
    ) -> Result<Vec<(usize, String, Vec<bookokrat::search_engine::SearchLine>)>, String> {
        let mut out = Vec::with_capacity(self.chapters.len());
        for chapter in 0..self.chapters.len() {
            let parts = self.chapters[chapter].clone();
            let mut starts = Vec::with_capacity(parts.len());
            let mut lines = Vec::new();
            let mut blocks = 0;
            let mut heading = None;
            for part in parts {
                starts.push(blocks);
                let (_, doc) = self.document(part)?;
                if heading.is_none() {
                    heading = first_heading(&doc);
                }
                lines.extend(search::lines_of(&doc, blocks));
                blocks += doc.blocks.len();
            }
            self.part_starts.insert(chapter, starts);
            let title = self
                .chapter_titles
                .get(&chapter)
                .cloned()
                .or(heading)
                .unwrap_or_else(|| format!("Chapter {}", chapter + 1));
            out.push((chapter, title, lines));
        }
        Ok(out)
    }

    /// A contents list made of the book's headings: every heading at the
    /// most important level used more than once, and any above it, in
    /// reading order. Calibre's catalogue page and pages kept out of the
    /// reading order are left out.
    pub(crate) fn heading_contents(&mut self) -> Result<Vec<TocDto>, String> {
        let mut found: Vec<(u8, usize, usize, String)> = Vec::new();
        for chapter in 0..self.chapters.len() {
            let parts = self.chapters[chapter].clone();
            // Fast path: for a single-file chapter with no heading tag at all,
            // skip the full HTML-to-Markdown parse completely.
            if parts.len() == 1 {
                let spine_index = parts[0];
                if !self.doc.set_current_chapter(spine_index) {
                    return Err(format!("The book has no file {spine_index}"));
                }
                let linear = self
                    .doc
                    .spine
                    .get(spine_index)
                    .is_none_or(|item| item.linear);
                if !linear {
                    continue;
                }
                let (html, _mime) = self.doc.get_current_str().unwrap_or_default();
                if is_jacket(&html) || !has_heading_tag(&html) {
                    continue;
                }
                let document = HtmlToMarkdownConverter::keeping_scripts().convert(&html);
                for (index, node) in document.blocks.iter().enumerate() {
                    headings_in(node, &mut |level, title| {
                        found.push((level, chapter, index, title));
                    });
                }
                self.part_starts.insert(chapter, vec![0]);
                continue;
            }
            let mut starts = Vec::with_capacity(parts.len());
            let mut blocks = 0;
            for spine_index in parts {
                starts.push(blocks);
                if !self.doc.set_current_chapter(spine_index) {
                    return Err(format!("The book has no file {spine_index}"));
                }
                let (html, _mime) = self.doc.get_current_str().unwrap_or_default();
                let document = HtmlToMarkdownConverter::keeping_scripts().convert(&html);
                let linear = self
                    .doc
                    .spine
                    .get(spine_index)
                    .is_none_or(|item| item.linear);
                if linear && !is_jacket(&html) {
                    for (index, node) in document.blocks.iter().enumerate() {
                        headings_in(node, &mut |level, title| {
                            found.push((level, chapter, blocks + index, title));
                        });
                    }
                }
                blocks += document.blocks.len();
            }
            self.part_starts.insert(chapter, starts);
        }
        let mut uses: HashMap<u8, usize> = HashMap::new();
        for (level, ..) in &found {
            *uses.entry(*level).or_default() += 1;
        }
        let Some(deepest) = (1..=6).find(|level| uses.get(level).is_some_and(|n| *n >= 2)) else {
            return Ok(Vec::new());
        };
        Ok(found
            .into_iter()
            .filter(|(level, ..)| *level <= deepest)
            .map(|(_, chapter, node, title)| TocDto {
                title,
                chapter: Some(chapter),
                anchor: None,
                node: Some(node),
                children: Vec::new(),
            })
            .collect())
    }

    pub(crate) fn place_by_chapter(
        &mut self,
        place: place::Place,
    ) -> Result<place::Place, String> {
        let (chapter, part) = *self
            .chapter_of
            .get(place.chapter)
            .ok_or_else(|| format!("The book has no file {}", place.chapter))?;
        let base = if part == 0 {
            0
        } else {
            self.part_starts(chapter)?[part]
        };
        Ok(place::Place {
            chapter,
            node: base + place.node,
            offset: place.offset,
        })
    }
}

/// An entry of the contents list, by the file it leads to.
pub(crate) struct TocEntry {
    pub(crate) file: usize,
    pub(crate) title: String,
    pub(crate) anchor: Option<String>,
}

pub(crate) fn toc_dto(items: &[TocItem], doc: &Epub, entries: &mut Vec<TocEntry>) -> Vec<TocDto> {
    items
        .iter()
        .map(|item| {
            let (title, href, anchor, children) = match item {
                TocItem::Chapter {
                    title,
                    href,
                    anchor,
                } => (title, Some(href.as_str()), anchor, &[][..]),
                TocItem::Section {
                    title,
                    href,
                    anchor,
                    children,
                    ..
                } => (title, href.as_deref(), anchor, children.as_slice()),
            };
            let chapter = href.and_then(|h| chapter_for_href(h, doc));
            if let Some(file) = chapter {
                entries.push(TocEntry {
                    file,
                    title: title.clone(),
                    anchor: anchor.clone(),
                });
            }
            TocDto {
                title: title.clone(),
                chapter,
                anchor: anchor.clone(),
                node: None,
                children: toc_dto(children, doc, entries),
            }
        })
        .collect()
}

/// The names the contents list gives files: that of the first entry leading
/// to the file itself, or to an anchor with nothing to read ahead of it. An
/// entry pointing further in names what is there, such as one of a book's
/// endnotes, not the file; such a file is named by its first heading.
pub(crate) fn chapter_names(doc: &mut Epub, entries: &[TocEntry]) -> HashMap<usize, String> {
    let mut names = HashMap::new();
    let mut pages: HashMap<usize, Option<String>> = HashMap::new();
    for entry in entries {
        if names.contains_key(&entry.file) {
            continue;
        }
        let opens = match &entry.anchor {
            None => true,
            Some(anchor) => pages
                .entry(entry.file)
                .or_insert_with(|| {
                    doc.set_current_chapter(entry.file)
                        .then(|| doc.get_current_str().map(|(html, _)| html))
                        .flatten()
                })
                .as_deref()
                .is_none_or(|html| anchor_opens_page(html, anchor)),
        };
        if opens {
            names.insert(entry.file, entry.title.clone());
        }
    }
    names
}

/// Whether an anchor sits at the start of a page: no text comes before the
/// element that carries it. An anchor the page lacks counts as its start,
/// since a link to it lands there.
pub(crate) fn anchor_opens_page(html: &str, anchor: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let body_start = lower.find("<body").unwrap_or(0);
    let body = &html[body_start..];
    let Some(at) = ["id", "name"]
        .iter()
        .flat_map(|attr| ['"', '\''].map(|quote| format!("{attr}={quote}{anchor}{quote}")))
        .filter_map(|needle| body.find(&needle))
        .min()
    else {
        return true;
    };
    let before = &body[..body[..at].rfind('<').unwrap_or(0)];
    let mut text = String::new();
    let mut in_tag = false;
    for ch in before.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let text = text
        .to_ascii_lowercase()
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&#xa0;", " ");
    text.trim().is_empty()
}

/// Points the contents list at the reader's chapters instead of the book's files.
pub(crate) fn retarget(items: &mut [TocDto], chapter_of: &[(usize, usize)]) {
    for item in items {
        item.chapter = item
            .chapter
            .and_then(|spine_index| chapter_of.get(spine_index))
            .map(|(chapter, _)| *chapter);
        retarget(&mut item.children, chapter_of);
    }
}

/// Sorts the book's files into chapters. A file starts a chapter if the
/// contents list names it or it opens with a heading; any other file carries
/// on the chapter before it. Files ahead of the first chapter (a cover, a
/// dedication) stay on their own, and so does everything in a book whose
/// contents list names too little to go by.
pub(crate) fn group_chapters(doc: &mut Epub, listed: &HashSet<usize>) -> Vec<Vec<usize>> {
    let count = doc.get_num_chapters();
    if listed.len() < 2 {
        return (0..count).map(|index| vec![index]).collect();
    }
    let mut chapters: Vec<Vec<usize>> = Vec::new();
    let mut in_chapter = false;
    for index in 0..count {
        let starts_chapter = listed.contains(&index)
            || (doc.set_current_chapter(index)
                && doc
                    .get_current_str()
                    .is_some_and(|(html, _)| opens_with_heading(&html)));
        match chapters.last_mut() {
            Some(parts) if in_chapter && !starts_chapter => parts.push(index),
            _ => {
                chapters.push(vec![index]);
                in_chapter = starts_chapter;
            }
        }
    }
    chapters
}

/// Whether the first thing in a page's body, inside any wrapping elements,
/// is a heading.
pub(crate) fn opens_with_heading(html: &str) -> bool {
    const WRAPPERS: [&str; 8] = [
        "div", "section", "article", "header", "hgroup", "main", "span", "a",
    ];
    let lower = html.to_ascii_lowercase();
    let Some(body) = lower.find("<body").and_then(|at| {
        let rest = &html[at..];
        rest.find('>').map(|end| &rest[end + 1..])
    }) else {
        return false;
    };
    let mut rest = body.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<!--") {
            match after.find("-->") {
                Some(end) => rest = after[end + 3..].trim_start(),
                None => return false,
            }
            continue;
        }
        let Some(tag) = rest.strip_prefix('<') else {
            return false;
        };
        // An empty anchor ahead of the heading closes before it.
        if tag.starts_with('/') {
            match tag.find('>') {
                Some(end) => rest = tag[end + 1..].trim_start(),
                None => return false,
            }
            continue;
        }
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if matches!(name.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
            return true;
        }
        if !WRAPPERS.contains(&name.as_str()) {
            return false;
        }
        match tag.find('>') {
            Some(end) => rest = tag[end + 1..].trim_start(),
            None => return false,
        }
    }
}

/// TOC hrefs are stored relative to the book root already; the join is a
/// fallback for books whose NCX stores them relative to the OPF instead.
fn chapter_for_href(href: &str, doc: &Epub) -> Option<usize> {
    let base = doc.root_file.parent().unwrap_or_else(|| Path::new(""));
    let path = Path::new(href);
    let resolved = if path.is_absolute() || path.starts_with(base) {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    doc.resource_uri_to_chapter(&dto::normalize(&resolved))
}

/// The file a book opens at the first time: where it says its text begins,
/// or else the first page past its cover.
pub(crate) fn reading_start(doc: &mut Epub) -> usize {
    let count = doc.get_num_chapters();
    let declared = DeclaredPages::read(doc);
    let has_text = |doc: &mut Epub, index: usize| page_look(doc, index).is_some_and(|p| p.text);
    if let Some(start) = declared
        .start
        .filter(|start| *start < count && !declared.covers.contains(start))
    {
        // Publishers often point the start at a splash, such as their logo,
        // just ahead of the title page.
        if !has_text(doc, start) && start + 1 < count && has_text(doc, start + 1) {
            return start + 1;
        }
        return start;
    }
    let mut passed_cover = false;
    for index in 0..count {
        let Some(page) = page_look(doc, index) else {
            return index;
        };
        let linear = doc.spine.get(index).is_none_or(|item| item.linear);
        // A page that is one picture and nothing else is the cover, the
        // first time; after that it is the book itself, as in a comic.
        let cover =
            declared.covers.contains(&index) || (!page.text && page.pictures == 1 && !passed_cover);
        let blank = !page.text && page.pictures == 0;
        if linear && !page.jacket && !cover && !blank {
            return index;
        }
        passed_cover |= page.pictures > 0;
    }
    0
}

struct PageLook {
    text: bool,
    pictures: usize,
    /// The page Calibre writes ahead of a book with its catalogue entry.
    jacket: bool,
}

fn page_look(doc: &mut Epub, index: usize) -> Option<PageLook> {
    if !doc.set_current_chapter(index) {
        return None;
    }
    let (html, _mime) = doc.get_current_str()?;
    let lower = html.to_ascii_lowercase();
    let body = &lower[lower.find("<body").unwrap_or(0)..];
    let pictures = ["<img", "<image", "<svg:image"]
        .iter()
        .map(|tag| body.matches(tag).count())
        .sum();
    let document = HtmlToMarkdownConverter::new().convert(&html);
    Some(PageLook {
        text: search::lines_of(&document, 0)
            .iter()
            .any(|line| !line.text.trim().is_empty()),
        pictures,
        jacket: is_jacket(&html),
    })
}

/// What a book says about its own pages: where the text begins and which
/// page is the cover, from the EPUB 3 landmarks or the older OPF guide.
#[derive(Default)]
struct DeclaredPages {
    start: Option<usize>,
    covers: HashSet<usize>,
}

impl DeclaredPages {
    fn read(doc: &mut Epub) -> Self {
        let mut pages = Self::default();
        if let Some(nav) = doc
            .get_nav_id()
            .and_then(|id| doc.resources.get(&id))
            .map(|resource| resource.path.clone())
        {
            pages.take(doc, &nav, "a", "landmarks");
        }
        let opf = doc.root_file.clone();
        pages.take(doc, &opf, "reference", "");
        pages
    }

    fn take(&mut self, doc: &mut Epub, path: &Path, tag: &str, within: &str) {
        let Some(xml) = doc.get_resource_str_by_path(path) else {
            log::error!("Failed to read {path:?} from the book");
            return;
        };
        let parsed = match roxmltree::Document::parse(&xml) {
            Ok(parsed) => parsed,
            Err(e) => {
                log::warn!("Failed to parse {path:?} for the book's landmarks: {e}");
                return;
            }
        };
        let kind = |node: roxmltree::Node| {
            node.attributes()
                .find(|attr| attr.name() == "type")
                .map(|attr| attr.value().to_ascii_lowercase())
                .unwrap_or_default()
        };
        let dir = path.parent().unwrap_or_else(|| Path::new(""));
        let mut start = None;
        for node in parsed.descendants() {
            if !node.is_element() || node.tag_name().name() != tag {
                continue;
            }
            if !within.is_empty()
                && !node.ancestors().any(|up| {
                    up.tag_name().name() == "nav"
                        && kind(up).split_whitespace().any(|k| k == within)
                })
            {
                continue;
            }
            let Some(href) = node.attributes().find(|attr| attr.name() == "href") else {
                continue;
            };
            let file = href.value().split('#').next().unwrap_or_default();
            let full = dto::normalize(&dir.join(dto::percent_decode(file)));
            let Some(index) = doc.resource_uri_to_chapter(&full) else {
                continue;
            };
            let kinds = kind(node);
            for k in kinds.split_whitespace() {
                match k {
                    "cover" => {
                        self.covers.insert(index);
                    }
                    "bodymatter" | "text" | "start" => {
                        start.get_or_insert(index);
                    }
                    _ => {}
                }
            }
        }
        if self.start.is_none() {
            self.start = start;
        }
    }
}

/// Calls `found` with the level and text of each heading in a block,
/// looking inside the wrappers a book sets around its sections.
pub(crate) fn headings_in(node: &bookokrat::markdown::Node, found: &mut impl FnMut(u8, String)) {
    match &node.block {
        Block::Heading { level, content } => {
            let text = search::plain_text(content);
            let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !title.is_empty() {
                found(level.as_u8(), title);
            }
        }
        Block::EpubBlock { content, .. } => {
            for inner in content {
                headings_in(inner, found);
            }
        }
        _ => {}
    }
}

/// Quick case-insensitive scan for any `<h1>`–`<h6>` tag before running a full
/// HTML-to-Markdown parse.
fn has_heading_tag(html: &str) -> bool {
    let bytes = html.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i] == b'<'
            && matches!(bytes[i + 1], b'h' | b'H')
            && matches!(bytes[i + 2], b'1'..=b'6')
            && bytes
                .get(i + 3)
                .is_none_or(|b| !b.is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

/// Whether a page is the one Calibre writes ahead of a book with its
/// catalogue entry.
pub(crate) fn is_jacket(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let head = lower
        .find("<body")
        .map_or(lower.as_str(), |at| &lower[..at]);
    head.contains("calibre-content") && head.contains("\"jacket\"")
}

pub(crate) fn first_heading(document: &Document) -> Option<String> {
    document.blocks.iter().find_map(|node| match &node.block {
        Block::Heading { content, .. } => {
            let text = search::plain_text(content);
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    })
}

/// The id of a book's cover image. The epub crate looks only for the EPUB 3
/// marking in an EPUB 3 book, but many name their cover the EPUB 2 way,
/// with `<meta name="cover">`, as readers accept.
pub(crate) fn cover_id<R: std::io::Read + std::io::Seek>(doc: &EpubDoc<R>) -> Option<String> {
    doc.get_cover_id().or_else(|| {
        let id = doc.mdata("cover")?.value.clone();
        let resource = doc.resources.get(&id)?;
        resource.mime.starts_with("image/").then_some(id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_with_heading_handles_wrappers_comments_and_case() {
        assert!(opens_with_heading("<html><body><h1>Chapter 1</h1></body></html>"));
        assert!(opens_with_heading("<html><BODY><!-- intro --><div class=\"ch\"><section><h2>Title</h2></section></div></BODY></html>"));
        assert!(opens_with_heading("<html><body><a id=\"top\"></a><h3>Part</h3></body></html>"));
        assert!(!opens_with_heading("<html><body><p>Body text first</p><h1>Later</h1></body></html>"));
        assert!(!opens_with_heading("<html><body>Plain text<h1>Heading</h1></body></html>"));
    }

    #[test]
    fn anchor_opens_page_detects_leading_vs_midpage_anchors() {
        assert!(anchor_opens_page("<html><body><div id=\"ch1\"><h1>One</h1></div></body></html>", "ch1"));
        assert!(anchor_opens_page("<html><BODY>  &nbsp; <a name='top'></a><p>Hi</p></BODY></html>", "top"));
        assert!(!anchor_opens_page("<html><body><p>Intro text</p><p id=\"fn1\">Footnote</p></body></html>", "fn1"));
        assert!(anchor_opens_page("<html><body><p>No such id</p></body></html>", "missing"));
    }

    #[test]
    fn is_jacket_detects_calibre_metadata_page() {
        assert!(is_jacket(r#"<html><head><meta name="calibre-content" content="jacket"/></head><body></body></html>"#));
        assert!(!is_jacket("<html><head><title>Chapter 1</title></head><body><p>jacket</p></body></html>"));
    }
}
