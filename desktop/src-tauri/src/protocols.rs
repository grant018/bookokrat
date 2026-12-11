//! Custom Tauri URI scheme protocol handlers (`bookimg://`, `bookcover://`, `bookpage://`)
//! and library cover caching/rendering.

use crate::epub::cover_id;
use crate::state::{AppState, is_paged};
use crate::{dto, pdf, place};
use bookokrat::book_manager::{BookFormat, BookManager};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// The library shows covers small, so each is scaled down once and kept.
/// These bounds leave room for a high-density screen.
pub(crate) const COVER_MAX_WIDTH: u32 = 480;
pub(crate) const COVER_MAX_HEIGHT: u32 = 720;
const COVER_JPEG_QUALITY: u8 = 88;

/// Allowlisted image MIME types served over `bookimg://`. Rejects active
/// document types (HTML, JS, XHTML) from untrusted EPUB manifests.
pub(crate) fn safe_image_mime(raw: &str) -> Option<&'static str> {
    let base = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match base.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/avif" => Some("image/avif"),
        "image/bmp" => Some("image/bmp"),
        "image/tiff" => Some("image/tiff"),
        "image/svg+xml" => Some("image/svg+xml"),
        _ => None,
    }
}

/// A file inside the open book, from a URL of the form `/<opening>/<path>`.
pub(crate) fn book_resource(app: &AppHandle, uri_path: &str) -> Option<(Vec<u8>, &'static str)> {
    let decoded = dto::percent_decode(uri_path.trim_start_matches('/'));
    let (opening, path) = decoded.split_once('/')?;
    let state = app.state::<AppState>();
    let mut guard = state.book();
    let book = guard.as_mut().filter(|book| book.opening == opening)?;
    let raw_mime = book.doc.get_resource_mime_by_path(path)?;
    let mime = safe_image_mime(&raw_mime)?;
    let bytes = book.doc.get_resource_by_path(path)?;
    Some((bytes, mime))
}

/// Where a book's scaled-down cover is kept. The name follows the file's
/// size and date as well as its path, so a replaced book gets a fresh cover.
fn cover_cache_path(app: &AppHandle, book: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(book).map_err(|e| format!("Failed to read {book:?}: {e}"))?;
    let mut hasher = DefaultHasher::new();
    book.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok().hash(&mut hasher);
    (COVER_MAX_WIDTH, COVER_MAX_HEIGHT).hash(&mut hasher);
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("Could not determine the cache directory: {e}"))?;
    Ok(dir
        .join("covers")
        .join(format!("{:016x}.jpg", hasher.finish())))
}

fn store_cover(path: &Path, bytes: &[u8]) -> Result<(), String> {
    place::write_whole_bytes(path, bytes)
}

/// A PDF or DjVu document's first page, drawn as wide as a cover is shown.
fn first_page(book: &str) -> Result<image::DynamicImage, String> {
    if BookManager::detect_format(book) == Some(BookFormat::Djvu) {
        return pdf::render_djvu_cover(Path::new(book), COVER_MAX_WIDTH);
    }
    let failed = |e: mupdf::Error| format!("Failed to draw the first page of {book}: {e}");
    let doc = mupdf::Document::open(book).map_err(failed)?;
    let page = doc.load_page(0).map_err(failed)?;
    let bounds = page.bounds().map_err(failed)?;
    let scale = COVER_MAX_WIDTH as f32 / (bounds.x1 - bounds.x0).max(1.0);
    let pixmap = page
        .to_pixmap(
            &mupdf::Matrix::new_scale(scale, scale),
            &mupdf::Colorspace::device_rgb(),
            false,
            false,
        )
        .map_err(failed)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let row = width as usize * 3;
    let stride = pixmap.stride() as usize;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in pixmap.samples().chunks(stride).take(height as usize) {
        pixels.extend_from_slice(&line[..row]);
    }
    image::RgbImage::from_raw(width, height, pixels)
        .map(image::DynamicImage::ImageRgb8)
        .ok_or_else(|| format!("The first page of {book} came out the wrong size"))
}

/// A page of the open PDF as a PNG, from a URL of the form
/// `/<opening>/<stamp>/<page>/<width in pixels>`. The stamp only keeps one
/// look of the page apart from another in the web view's cache.
pub(crate) fn page_image(app: &AppHandle, uri_path: &str) -> Result<Vec<u8>, String> {
    let path = dto::percent_decode(uri_path.trim_start_matches('/'));
    let mut parts = path.split('/');
    let opening = parts.next().unwrap_or_default();
    let mut parts = parts.skip(1);
    let mut number = || parts.next().and_then(|part| part.parse::<usize>().ok());
    let (Some(page), Some(width)) = (number(), number()) else {
        return Err(format!("{uri_path} does not name a page"));
    };
    let handle = app
        .state::<AppState>()
        .pdf()
        .as_ref()
        .filter(|open| open.opening == opening)
        .map(|open| open.handle.clone())
        .ok_or_else(|| format!("{uri_path} is not a page of the open document"))?;
    let width = u16::try_from(width).map_err(|_| format!("{width} pixels is too wide"))?;
    Ok((*handle.png(page, width)?).clone())
}

/// The cover image inside a book, as a JPEG small enough for the library.
/// Scoped to books on the shelf, currently open, or in the details cache,
/// and concurrency-bounded so scrolling a large shelf cannot starve IPC.
pub(crate) fn book_cover(app: &AppHandle, uri_path: &str) -> Result<Vec<u8>, String> {
    let book = dto::percent_decode(uri_path.trim_start_matches('/'));
    let state = app.state::<AppState>();
    if !state.is_allowed_book(&book) {
        return Err(format!("Refusing to serve cover outside library: {book}"));
    }
    let cached = cover_cache_path(app, Path::new(&book))?;
    if let Ok(bytes) = std::fs::read(&cached) {
        return Ok(bytes);
    }

    let _permit = state.cover_permits.acquire();
    // Re-check cache after acquiring permit in case another task just wrote it.
    if let Ok(bytes) = std::fs::read(&cached) {
        return Ok(bytes);
    }

    let image = if is_paged(&book) {
        first_page(&book)?
    } else {
        let mut doc = state.manager().load_epub(&book)?;
        let (data, _mime) = cover_id(&doc)
            .and_then(|id| doc.get_resource(&id))
            .ok_or_else(|| format!("{book} has no cover image"))?;
        image::load_from_memory(&data)
            .map_err(|e| format!("Failed to decode the cover of {book}: {e}"))?
    };
    let image = if image.width() > COVER_MAX_WIDTH || image.height() > COVER_MAX_HEIGHT {
        image.resize(COVER_MAX_WIDTH, COVER_MAX_HEIGHT, FilterType::Lanczos3)
    } else {
        image
    };
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, COVER_JPEG_QUALITY)
        .encode_image(&image.to_rgb8())
        .map_err(|e| format!("Failed to encode the cover of {book}: {e}"))?;

    if let Err(e) = store_cover(&cached, &bytes) {
        log::error!("Failed to keep the cover of {book} at {cached:?}: {e}");
    }
    Ok(bytes)
}

pub(crate) fn respond_or_500(
    responder: tauri::UriSchemeResponder,
    response: Result<tauri::http::Response<Vec<u8>>, tauri::http::Error>,
    label: &str,
) {
    match response {
        Ok(response) => responder.respond(response),
        Err(e) => {
            log::error!("Failed to build {label} response: {e}");
            let fallback = tauri::http::Response::builder()
                .status(500)
                .body(Vec::new())
                .expect("static 500 response is always valid");
            responder.respond(fallback);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_image_mime_allowlists_only_images() {
        assert_eq!(safe_image_mime("image/png"), Some("image/png"));
        assert_eq!(safe_image_mime("IMAGE/JPEG; charset=utf-8"), Some("image/jpeg"));
        assert_eq!(safe_image_mime("image/jpg"), Some("image/jpeg"));
        assert_eq!(safe_image_mime("image/svg+xml"), Some("image/svg+xml"));
        assert_eq!(safe_image_mime("image/webp"), Some("image/webp"));

        assert_eq!(safe_image_mime("text/html"), None);
        assert_eq!(safe_image_mime("application/xhtml+xml"), None);
        assert_eq!(safe_image_mime("text/javascript"), None);
        assert_eq!(safe_image_mime("application/octet-stream"), None);
        assert_eq!(safe_image_mime("image/png\r\nX-Injected: 1"), None);
    }
}
