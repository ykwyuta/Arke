//! Shared native Markdown preview tree and safe inline-image paths.
use crate::HighlightToken as Token;
use std::ops::Range;

/// A parsed Markdown file.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Doc {
    /// Top-level blocks in order.
    pub blocks: Vec<Block>,
}

/// One block of a [`Doc`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Block {
    /// `#` to `######`.
    Heading {
        /// 1 to 6.
        level: u8,
        /// The heading's text.
        text: Inline,
    },
    /// A paragraph (also the text of a tight list item).
    Paragraph(Inline),
    /// `>` quote, with its own blocks.
    Quote(Vec<Self>),
    /// Bulleted (`start` is `None`) or numbered list.
    List {
        /// Number of the first item of a numbered list.
        start: Option<u64>,
        /// The items.
        items: Vec<Item>,
    },
    /// Fenced or indented code.
    Code {
        /// First word of the fence's info string (`rust` in ```` ```rust ````), or empty.
        lang: String,
        /// The code, without the final line break.
        text: String,
        /// Syntax colors, when the language is one the native syntax highlighter knows.
        marks: Vec<(Range<usize>, Token)>,
    },
    /// `---`.
    Rule,
    /// GitHub table.
    Table {
        /// Alignment of each column.
        aligns: Vec<Align>,
        /// Header cells.
        head: Vec<Inline>,
        /// Body rows.
        rows: Vec<Vec<Inline>>,
    },
}

/// A list item.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    /// `[x]` / `[ ]` task box: whether it's checked.
    pub task: Option<bool>,
    /// The item's blocks (its text, nested lists, ...).
    pub blocks: Vec<Block>,
}

/// Column alignment of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Align {
    /// Not given.
    None,
    /// `:--`.
    Left,
    /// `:-:`.
    Center,
    /// `--:`.
    Right,
}

/// Text with styled runs that cover it from start to end.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Inline {
    /// The text as shown: markers removed, soft breaks as spaces, hard breaks as `\n`.
    pub text: String,
    /// Consecutive runs; their lengths (bytes) add up to `text.len()`.
    pub runs: Vec<Run>,
    /// Link targets, indexed by [`Style::link`].
    pub links: Vec<String>,
    /// The images in the text, in order: each one's description (or placeholder) is where it
    /// would be drawn, and the viewer may show the picture in its place (#554).
    pub images: Vec<InlineImage>,
}

/// An image inside an [`Inline`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InlineImage {
    /// Bytes of [`Inline::text`] that hold its description.
    pub range: Range<usize>,
    /// Where it comes from, as written (`img/a.png`, `https://...`).
    pub src: String,
}

/// A run of [`Inline`] text in one style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Run {
    /// Length in bytes.
    pub len: usize,
    /// How it looks.
    pub style: Style,
}

/// Inline style of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent inline styles that combine (bold italic code, ...)"
)]
pub struct Style {
    /// `**bold**`.
    pub strong: bool,
    /// `*italic*`.
    pub emph: bool,
    /// `~~struck~~`.
    pub strike: bool,
    /// `` `code` ``.
    pub code: bool,
    /// An image's alt text (images aren't drawn).
    pub image: bool,
    /// Index into [`Inline::links`].
    pub link: Option<usize>,
}

impl Inline {
    /// Append a styled text run while coalescing adjacent styles.
    pub fn push(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        match self.runs.last_mut() {
            Some(last) if last.style == style => last.len += text.len(),
            _ => self.runs.push(Run {
                len: text.len(),
                style,
            }),
        }
    }

    /// Drops white space at the end, keeping the runs in step with the text.
    pub fn trim_end(&mut self) {
        let mut excess = self.text.len() - self.text.trim_end().len();
        self.text.truncate(self.text.len() - excess);
        let len = self.text.len();
        for image in &mut self.images {
            image.range.end = image.range.end.min(len);
        }
        self.images
            .retain(|image| image.range.start < image.range.end);
        while excess > 0 {
            let Some(last) = self.runs.last_mut() else {
                break;
            };
            if last.len > excess {
                last.len -= excess;
                break;
            }
            excess -= last.len;
            self.runs.pop();
        }
    }

    /// Whether there is nothing but white space.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// The part of the text in `range` (byte offsets on character boundaries), with its runs and
    /// the images inside it.
    #[must_use]
    pub fn slice(&self, range: Range<usize>) -> Self {
        let mut out = Self {
            text: self.text.get(range.clone()).unwrap_or_default().to_owned(),
            links: self.links.clone(),
            ..Self::default()
        };
        let mut at = 0;
        for run in &self.runs {
            let (start, end) = (at.max(range.start), (at + run.len).min(range.end));
            if start < end {
                out.runs.push(Run {
                    len: end - start,
                    style: run.style,
                });
            }
            at += run.len;
        }
        out.images = self
            .images
            .iter()
            .filter(|image| image.range.start >= range.start && image.range.end <= range.end)
            .map(|image| InlineImage {
                range: image.range.start - range.start..image.range.end - range.start,
                src: image.src.clone(),
            })
            .collect();
        out
    }
}

/// Where a picture in a Markdown file may be read from: `src` as a path inside the file's own
/// folder (`img/a.png`, `./a.png`, `a%20b.png`, `img\a.png`), as components to join to that
/// folder. `None` for anything else: web addresses and other schemes (`https:`, `data:`), drive
/// letters and absolute or network paths, any `..`, and names Windows reads as devices (`nul`,
/// `con`...). Pure text work: it doesn't look at the disk.
#[must_use]
pub fn local_image_path(src: &str) -> Option<std::path::PathBuf> {
    // `a.png?raw=true` and `a.png#x` name the file before them.
    let src = src.trim();
    let src = src.split(['?', '#']).next().unwrap_or_default();
    let decoded = percent_decode(src)?;
    let unified = decoded.replace('\\', "/");
    if unified.starts_with('/') {
        return None;
    }
    let mut path = std::path::PathBuf::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ => {
                if part.contains([':', '*', '?', '"', '<', '>', '|'])
                    || part.chars().any(char::is_control)
                    || part.ends_with(['.', ' '])
                    || is_device_name(part)
                {
                    return None;
                }
                path.push(part);
            }
        }
    }
    (path.components().count() > 0).then_some(path)
}

/// `%20` and the like decoded as UTF-8; `None` if what comes out isn't text.
fn percent_decode(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_owned());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A file name Windows opens as a device whatever the extension (`NUL.png`, `com1`).
fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (upper.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
}

impl Doc {
    /// The distinct sources (as written) of the pictures in this document that may be read from
    /// the file's folder, in order of appearance ([`local_image_path`]).
    #[must_use]
    pub fn local_images(&self) -> Vec<String> {
        let mut found = Vec::new();
        for block in &self.blocks {
            collect_images(block, &mut found);
        }
        found
    }
}

fn add_images(text: &Inline, found: &mut Vec<String>) {
    for image in &text.images {
        if local_image_path(&image.src).is_some() && !found.contains(&image.src) {
            found.push(image.src.clone());
        }
    }
}

fn collect_images(block: &Block, found: &mut Vec<String>) {
    match block {
        Block::Heading { text, .. } | Block::Paragraph(text) => add_images(text, found),
        Block::Table { head, rows, .. } => {
            for cell in head.iter().chain(rows.iter().flatten()) {
                add_images(cell, found);
            }
        }
        Block::Quote(blocks) => blocks.iter().for_each(|b| collect_images(b, found)),
        Block::List { items, .. } => {
            for item in items {
                item.blocks.iter().for_each(|b| collect_images(b, found));
            }
        }
        Block::Code { .. } | Block::Rule => {}
    }
}
