//! Structured previews are interpreted as data, never executable HTML.
use arke_types::office::{Document, Presentation, Workbook};
use serde::{Deserialize, Serialize};

/// Parsed Office preview from the original native decoder.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "format", content = "data", rename_all = "snake_case")]
pub enum OfficePreview {
    /// Word document blocks, formatting and tables.
    Document(Document),
    /// Visible worksheets and the chosen sheet's cells.
    Workbook(Workbook),
    /// Slides in show order.
    Presentation(Presentation),
}

/// A bounded photo preview, decoded and oriented on the native host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImagePreview {
    /// PNG bytes encoded as base64 for the JSON transport.
    pub png: String,
    /// Original image width after orientation.
    pub width: u32,
    /// Original image height after orientation.
    pub height: u32,
    /// Capture metadata; GPS is intentionally not included by the native decoder.
    pub metadata: Vec<(String, String)>,
}

/// One native PDF page rendered on the host.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PdfPreview {
    /// Encoded upright page image.
    pub image: ImagePreview,
    /// Zero-based requested page.
    pub page: u32,
    /// Total pages.
    pub pages: u32,
}
/// One member of an archive directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveItem {
    /// Safe archive-relative path.
    pub path: String,
    /// Uncompressed length.
    pub size: u64,
    /// A folder.
    pub directory: bool,
}
/// Native archive listing; no member is extracted for preview.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivePreview {
    /// Members in tree order.
    pub items: Vec<ArchiveItem>,
    /// Total files seen.
    pub files: usize,
    /// Total folders seen.
    pub directories: usize,
    /// Uncompressed bytes seen.
    pub size: u64,
    /// All members were read within the native limit.
    pub complete: bool,
}
/// A stream played by the browser's media controls.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaPreview {
    /// Whether this stream contains video.
    pub video: bool,
    /// Media MIME type supplied by the native host.
    pub mime: String,
}
