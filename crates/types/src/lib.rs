//! Portable types shared by the native engine, GPUI and the browser protocol.

/// Coarse file category for icons, thumbnails and the type column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FileKind {
    /// Folder, or link to a folder.
    Folder,
    /// Raster or vector image, including camera RAW and PSD.
    Image,
    /// Video container.
    Video,
    /// Audio file.
    Audio,
    /// Compressed archive (not every archive format is extractable).
    Archive,
    /// Source code, markup or config file.
    Code,
    /// Plain or lightly formatted text.
    Text,
    /// PDF document.
    Pdf,
    /// Word processor document.
    Document,
    /// Spreadsheet.
    Spreadsheet,
    /// Slide deck.
    Presentation,
    /// Program, installer or library.
    Executable,
    /// `.lnk` or `.url` shortcut.
    Shortcut,
    /// Font file.
    Font,
    /// Disk or virtual drive image.
    DiskImage,
    /// Unknown extension.
    Other,
}

/// Kind of a highlighted span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HighlightToken {
    /// Line or block comment.
    Comment,
    /// Quoted string or character literal.
    String,
    /// Numeric literal.
    Number,
    /// Language keyword.
    Keyword,
}

/// Shared name-based multi-selection, independent of filesystem or UI.
pub mod selection;

/// Shared Office preview models.
pub mod office;

/// Shared native batch naming rules.
pub mod names;

/// Shared Markdown preview tree.
pub mod markdown;

/// Shared native photo masonry and keyboard navigation.
pub mod photo_layout;
