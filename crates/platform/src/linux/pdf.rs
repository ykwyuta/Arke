//! PDF pages for the preview pane, rendered in pure Rust (`arke_formats::pdf`, hayro): no
//! poppler, nothing to install. CJK fonts a PDF doesn't embed are taken from the system's font
//! folders (`font_dirs`).
//!
//! And PDFs' thumbnails: the desktop's thumbnailer's (`thumbnailer.rs`, shared with the file
//! manager through the thumbnail cache), else, with none installed for PDFs, the first page
//! rendered here.

use std::path::{Path, PathBuf};

use arke_core::thumbs::Thumbnail;
use arke_formats::pdf::{self, PdfError};

use super::thumbnailer::{self, Outcome};
use crate::error::PlatformError;
use crate::types::PdfRender;

/// Largest PDF read whole into memory to render a page of it.
const MAX_FILE: u64 = 1 << 30;

impl From<PdfError> for PlatformError {
    fn from(error: PdfError) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()).into()
    }
}

/// Whether PDFs can be rendered: always, as nothing needs to be installed. Kept for callers
/// that offer PDF previews only where they can be rendered.
pub fn can_render() -> bool {
    true
}

/// The folders fonts are installed in: `fonts` in each XDG data folder (the user's first), and
/// the older `~/.fonts`.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = super::xdg::data_dirs()
        .into_iter()
        .map(|dir| dir.join("fonts"))
        .collect();
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        dirs.push(PathBuf::from(home).join(".fonts"));
    }
    dirs
}

/// Renders page `page` (0-based; past the end, the last) of the PDF at `path` (absolute) to fit
/// within `max` device pixels. Reads the file and renders in this thread: background threads
/// only.
pub fn render_page(path: &Path, page: u32, max: (u32, u32)) -> Result<PdfRender, PlatformError> {
    if !path.is_absolute() {
        return Err(PlatformError::Unsupported);
    }
    if std::fs::metadata(path)?.len() > MAX_FILE {
        return Err(PlatformError::Unsupported);
    }
    let data = std::fs::read(path)?;
    let rendered = pdf::render_page(data, page, max, &font_dirs())?;
    Ok(PdfRender {
        pages: rendered.pages,
        image: Thumbnail {
            width: rendered.width,
            height: rendered.height,
            rgba: rendered.rgba,
        },
    })
}

/// The thumbnail of the PDF at `path`, fitted within `max_side`: the desktop's thumbnailer's for
/// PDFs (Evince's, Papers'...), from the shared cache or made and kept there; with none
/// installed, its first page rendered here. `None` when neither makes one (an encrypted or
/// damaged file). Background threads only.
pub fn thumbnail(path: &Path, max_side: u32) -> Option<Thumbnail> {
    match thumbnailer::thumbnail(path, max_side) {
        Outcome::Picture(picture) => Some(picture),
        Outcome::Nothing => None,
        Outcome::NoThumbnailer => render_page(path, 0, (max_side, max_side))
            .ok()
            .map(|r| r.image),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_missing_files_are_not_rendered() {
        assert!(matches!(
            render_page(Path::new("a.pdf"), 0, (100, 100)),
            Err(PlatformError::Unsupported)
        ));
        assert!(render_page(Path::new("/no/such/file.pdf"), 0, (100, 100)).is_err());
    }

    #[test]
    fn what_isnt_a_pdf_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.pdf");
        std::fs::write(&path, b"not a pdf").unwrap();
        assert!(render_page(&path, 0, (100, 100)).is_err());
    }
}
