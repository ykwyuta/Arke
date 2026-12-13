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
