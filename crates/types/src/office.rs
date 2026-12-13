//! Portable results of the existing Office preview parsers.

/// A run of text with one formatting.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Span {
    /// The text (line breaks as `\n`, tabs as spaces)
    pub text: String,
    /// Bold
    pub bold: bool,
    /// Italic
    pub italic: bool,
}

/// A block of a document.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Block {
    /// A heading, level 1 (title, Heading 1) and deeper
    Heading {
        /// 1-based level
        level: u8,
        /// The text
        spans: Vec<Span>,
    },
    /// A paragraph; empty for a blank line
    Paragraph(Vec<Span>),
    /// A bulleted or numbered list item (both shown as bullets)
    ListItem {
        /// Nesting depth, 0 for the outermost
        depth: u8,
        /// The text
        spans: Vec<Span>,
    },
    /// A table: rows of cell texts
    Table(Vec<Vec<String>>),
    /// An explicit page break
    PageBreak,
    /// An image or other drawing (not rendered)
    Image,
}

/// What a document preview shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Document {
    /// The blocks in order
    pub blocks: Vec<Block>,
    /// The body was longer than the preview reads
    pub truncated: bool,
}

/// One cell's display text.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cell {
    /// The text, formatted for display (one line)
    pub text: String,
    /// A number (shown right-aligned)
    pub numeric: bool,
}

/// The top-left part of a sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sheet {
    /// Rows from row 1, each with cells from column A, up to the last used row and column
    /// (at most the preview row limit × the preview column limit)
    pub rows: Vec<Vec<Cell>>,
    /// The sheet has rows past the preview row limit
    pub more_rows: bool,
    /// The sheet has columns past the preview column limit
    pub more_cols: bool,
    /// Rows in the sheet per its stored dimension, when known
    pub total_rows: Option<u32>,
    /// A part was larger than the preview reads (cells may be missing)
    pub truncated: bool,
}

impl Sheet {
    /// Columns shown (the widest row).
    pub fn columns(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }
}

/// A workbook's sheet names and one sheet's cells.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Workbook {
    /// Names of the visible sheets, in tab order
    pub names: Vec<String>,
    /// Which of them `sheet` is
    pub index: usize,
    /// The cells of sheet `index`
    pub sheet: Sheet,
}

/// One slide's text.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slide {
    /// The title placeholder's text (empty without one)
    pub title: String,
    /// Other text paragraphs with their indent level (0 outermost)
    pub lines: Vec<(u8, String)>,
}

/// What a presentation preview shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Presentation {
    /// Slides in show order (at most the preview slide limit)
    pub slides: Vec<Slide>,
    /// Slides in the presentation
    pub count: usize,
    /// The embedded thumbnail (usually a JPEG of the first slide)
    pub thumbnail: Option<Vec<u8>>,
    /// Some slides or text weren't read (caps)
    pub truncated: bool,
}
