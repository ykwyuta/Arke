//! PDF and archive previews: PDFs rendered with hayro, archives listed by the desktop's engine.
use arke_protocol::{ArchiveItem, ArchivePreview, Failure, ImagePreview, PdfPreview, Reply};
use base64::Engine as _;
use image::ImageEncoder as _;
use std::path::Path;

pub(crate) fn image(image: &arke_core::thumbs::Thumbnail) -> Result<ImagePreview, Failure> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &image.rgba,
            image.width,
            image.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(error)?;
    Ok(ImagePreview {
        png: base64::engine::general_purpose::STANDARD.encode(png),
        width: image.width,
        height: image.height,
        metadata: vec![],
    })
}
fn error(error: impl std::fmt::Display) -> Failure {
    Failure::new("preview", error.to_string())
}

/// Largest PDF read whole into memory to render a page of it.
const MAX_PDF: u64 = 1 << 30;

/// Renders page `page` (0-based; past the end, the last) of the PDF at `path` to fit within `max`
/// pixels: `(pages, picture)`. hayro, in pure Rust, on every system (not Windows.Data.Pdf, as
/// the desktop app on Windows uses); CJK fonts a PDF doesn't embed come from the system's.
pub(crate) fn render_pdf(
    path: &Path,
    page: u32,
    max: (u32, u32),
) -> Result<(u32, arke_core::thumbs::Thumbnail), Failure> {
    let pdf_error = |e: &dyn std::fmt::Display| Failure::new("pdf", e.to_string());
    let len = std::fs::metadata(path).map_err(|e| pdf_error(&e))?.len();
    if len > MAX_PDF {
        return Err(Failure::new("pdf", "The PDF is too large to preview"));
    }
    let data = std::fs::read(path).map_err(|e| pdf_error(&e))?;
    let rendered =
        arke_formats::pdf::render_page(data, page, max, &font_dirs()).map_err(|e| pdf_error(&e))?;
    Ok((
        rendered.pages,
        arke_core::thumbs::Thumbnail {
            width: rendered.width,
            height: rendered.height,
            rgba: rendered.rgba,
        },
    ))
}

/// The folders installed fonts are in.
fn font_dirs() -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let mut dirs = Vec::new();
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        dirs.push(std::path::PathBuf::from(windir).join("Fonts"));
        // Fonts installed for the user alone.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(std::path::PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
        dirs
    }
    #[cfg(not(windows))]
    {
        arke_platform::linux::pdf::font_dirs()
    }
}

pub(crate) fn pdf(path: &Path, page: u32) -> Result<Reply, Failure> {
    let (pages, picture) = render_pdf(path, page, (1800, 1800))?;
    Ok(Reply::Pdf(PdfPreview {
        page: page.min(pages.saturating_sub(1)),
        pages,
        image: image(&picture)?,
    }))
}
pub(crate) fn archive(
    path: &Path,
    kind: arke_core::archive::ArchiveKind,
) -> Result<Reply, Failure> {
    let listing = arke_core::archive::list_path(kind, path, 2000, &|bytes| {
        String::from_utf8_lossy(bytes).into_owned()
    })
    .map_err(error)?
    .into_tree_order();
    Ok(Reply::Archive(ArchivePreview {
        items: listing
            .items
            .into_iter()
            .map(|entry| ArchiveItem {
                path: entry.path,
                size: entry.size,
                directory: entry.is_dir,
            })
            .collect(),
        files: listing.files,
        directories: listing.dirs,
        size: listing.size,
        complete: listing.complete,
    }))
}
