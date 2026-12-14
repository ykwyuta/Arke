//! PDF pages rendered in pure Rust, with hayro: no poppler, no other program. The page's crop
//! box is fitted within the size asked for and drawn on white, as a printed page.
//!
//! Fonts a PDF doesn't embed: the 14 standard ones are hayro's own, built in. Japanese, Chinese
//! and Korean text in fonts that aren't embedded (common in documents made on Windows, which
//! name MS Mincho or SimSun and leave them out) is drawn with a CJK font installed on the system,
//! found by its file name in the font folders the caller names ([`render_page`]'s `font_dirs`).
//!
//! The interpreter is Rust without `unsafe`; a panic in it is caught, so a damaged file gives an
//! error rather than a crash. Pages are capped at [`MAX_SIDE`] pixels a side.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontData, FontQuery};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};

/// Largest side rendered, whatever the caller asks for.
pub const MAX_SIDE: u32 = 4096;

/// A rendered page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedPage {
    /// Pages in the document.
    pub pages: u32,
    /// The page's width in pixels.
    pub width: u32,
    /// The page's height in pixels.
    pub height: u32,
    /// Straight (not premultiplied) RGBA, row after row.
    pub rgba: Vec<u8>,
}

/// Why a page couldn't be rendered.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PdfError {
    /// The file is protected by a password.
    #[error("the PDF is protected by a password")]
    Encrypted,
    /// The file isn't a PDF, is damaged, or has no pages.
    #[error("the PDF can't be read")]
    Unreadable,
}

/// Pixel size that fits a `page_w` × `page_h` page (any unit) inside `max`, keeping its aspect
/// ratio. Never 0, never past [`MAX_SIDE`].
pub fn fit_page(page_w: f32, page_h: f32, max: (u32, u32)) -> (u32, u32) {
    let (mw, mh) = (
        max.0.clamp(1, MAX_SIDE) as f32,
        max.1.clamp(1, MAX_SIDE) as f32,
    );
    let (pw, ph) = (page_w.max(1.), page_h.max(1.));
    let scale = (mw / pw).min(mh / ph);
    let side = |v: f32| ((v * scale).round() as u32).clamp(1, MAX_SIDE);
    (side(pw), side(ph))
}

/// The number of pages of the PDF in `data`.
pub fn page_count(data: Vec<u8>) -> Result<u32, PdfError> {
    let pdf = open(data)?;
    u32::try_from(pdf.pages().len()).map_err(|_too_many| PdfError::Unreadable)
}

fn open(data: Vec<u8>) -> Result<Pdf, PdfError> {
    match Pdf::new(data) {
        Ok(pdf) if !pdf.pages().is_empty() => Ok(pdf),
        Err(hayro::hayro_syntax::LoadPdfError::Decryption(_)) => Err(PdfError::Encrypted),
        // No pages, or not a PDF.
        Ok(_) | Err(_) => Err(PdfError::Unreadable),
    }
}

/// Renders page `page` (0-based; past the end, the last) of the PDF in `data` to fit within
/// `max` pixels. `font_dirs` are the folders whose fonts stand in for CJK fonts the PDF doesn't
/// embed (searched once per process, the first call's folders). Background threads only: a big
/// page takes a moment.
pub fn render_page(
    data: Vec<u8>,
    page: u32,
    max: (u32, u32),
    font_dirs: &[PathBuf],
) -> Result<RenderedPage, PdfError> {
    let fonts = SystemFonts::get(font_dirs);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        render(data, page, max, fonts)
    }))
    .unwrap_or(Err(PdfError::Unreadable))
}

fn render(
    data: Vec<u8>,
    page: u32,
    max: (u32, u32),
    fonts: &'static SystemFonts,
) -> Result<RenderedPage, PdfError> {
    let pdf = open(data)?;
    let pages = pdf.pages();
    let count = u32::try_from(pages.len()).map_err(|_too_many| PdfError::Unreadable)?;
    let index = page.min(count - 1) as usize;
    let page = pages.get(index).ok_or(PdfError::Unreadable)?;
    let (page_w, page_h) = page.render_dimensions();
    let (width, height) = fit_page(page_w, page_h, max);
    let settings = InterpreterSettings {
        font_resolver: Arc::new(move |query| fonts.resolve(query)),
        ..InterpreterSettings::default()
    };
    let cache = RenderCache::new();
    let pixmap = hayro::render(
        page,
        &cache,
        &settings,
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: width as f32 / page_w.max(1.),
            y_scale: height as f32 / page_h.max(1.),
            bg_color: WHITE,
        },
    );
    let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    if width == 0 || height == 0 {
        return Err(PdfError::Unreadable);
    }
    // On white the page is opaque: premultiplied and straight alpha are the same.
    let mut rgba = pixmap.data_as_u8_slice().to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a != 255 && a != 0 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            }
        }
    }
    Ok(RenderedPage {
        pages: count,
        width,
        height,
        rgba,
    })
}

/// CJK fonts installed on the system, by the script they are for.
#[derive(Default)]
struct SystemFonts {
    japanese: Option<Font>,
    simplified: Option<Font>,
    traditional: Option<Font>,
    korean: Option<Font>,
}

/// A font file and the face in it, read when first needed.
struct Font {
    path: PathBuf,
    index: u32,
    data: OnceLock<Option<FontData>>,
}

impl Font {
    fn load(&self) -> Option<(FontData, u32)> {
        self.data
            .get_or_init(|| {
                std::fs::read(&self.path)
                    .ok()
                    .map(|bytes| -> FontData { Arc::new(bytes) })
            })
            .clone()
            .map(|data| (data, self.index))
    }
}

/// Font files that hold each script, best first: `(file name, faces in it for Japanese,
/// Simplified Chinese, Traditional Chinese, Korean)`. Noto's and Source Han's collections hold
/// the four in this order.
const CANDIDATES: &[(&str, [Option<u32>; 4])] = &[
    (
        "NotoSansCJK-Regular.ttc",
        [Some(0), Some(2), Some(3), Some(1)],
    ),
    ("NotoSansCJKjp-Regular.otf", [Some(0), None, None, None]),
    ("NotoSansCJKsc-Regular.otf", [None, Some(0), None, None]),
    ("NotoSansCJKtc-Regular.otf", [None, None, Some(0), None]),
    ("NotoSansCJKkr-Regular.otf", [None, None, None, Some(0)]),
    (
        "NotoSerifCJK-Regular.ttc",
        [Some(0), Some(2), Some(3), Some(1)],
    ),
    (
        "SourceHanSans-Regular.ttc",
        [Some(0), Some(2), Some(3), Some(1)],
    ),
    ("ipaexg.ttf", [Some(0), None, None, None]),
    ("ipag.ttf", [Some(0), None, None, None]),
    ("TakaoPGothic.ttf", [Some(0), None, None, None]),
    ("VL-Gothic-Regular.ttf", [Some(0), None, None, None]),
    ("wqy-microhei.ttc", [None, Some(0), Some(0), None]),
    ("wqy-zenhei.ttc", [None, Some(0), Some(0), None]),
    ("NanumGothic.ttf", [None, None, None, Some(0)]),
    ("UnDotum.ttf", [None, None, None, Some(0)]),
    // Windows' own (`%WINDIR%\Fonts`): Yu Gothic and MS Gothic, Microsoft YaHei and SimSun,
    // Microsoft JhengHei and MingLiU, Malgun Gothic and Gulim.
    ("YuGothR.ttc", [Some(0), None, None, None]),
    ("msgothic.ttc", [Some(0), None, None, None]),
    ("msyh.ttc", [None, Some(0), None, None]),
    ("simsun.ttc", [None, Some(0), None, None]),
    ("msjh.ttc", [None, None, Some(0), None]),
    ("mingliu.ttc", [None, None, Some(0), None]),
    ("malgun.ttf", [None, None, None, Some(0)]),
    ("gulim.ttc", [None, None, None, Some(0)]),
    // Covers all four, if roughly.
    (
        "DroidSansFallbackFull.ttf",
        [Some(0), Some(0), Some(0), Some(0)],
    ),
    (
        "DroidSansFallback.ttf",
        [Some(0), Some(0), Some(0), Some(0)],
    ),
];

/// Folders looked into below each font folder.
const MAX_DEPTH: usize = 5;
/// Entries looked at in all, so a huge font folder can't hold up the first page.
const MAX_ENTRIES: usize = 50_000;

impl SystemFonts {
    fn get(dirs: &[PathBuf]) -> &'static Self {
        static FONTS: OnceLock<SystemFonts> = OnceLock::new();
        FONTS.get_or_init(|| Self::find(dirs))
    }

    fn find(dirs: &[PathBuf]) -> Self {
        let mut found: Vec<(usize, PathBuf)> = Vec::new();
        let mut seen = 0;
        for dir in dirs {
            walk(dir, 0, &mut seen, &mut |path| {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if let Some(rank) = CANDIDATES
                    .iter()
                    .position(|(file, _)| file.eq_ignore_ascii_case(name))
                {
                    found.push((rank, path.to_path_buf()));
                }
            });
        }
        found.sort();
        let pick = |script: usize| {
            found.iter().find_map(|(rank, path)| {
                CANDIDATES[*rank].1[script].map(|index| Font {
                    path: path.clone(),
                    index,
                    data: OnceLock::new(),
                })
            })
        };
        Self {
            japanese: pick(0),
            simplified: pick(1),
            traditional: pick(2),
            korean: pick(3),
        }
    }

    fn resolve(&self, query: &FontQuery) -> Option<(FontData, u32)> {
        match query {
            FontQuery::Standard(font) => Some(font.get_font_data()),
            FontQuery::Fallback(fallback) => {
                let cjk = match fallback.character_collection.as_ref().map(|c| &c.family) {
                    Some(CidFamily::AdobeJapan1) => self.japanese.as_ref(),
                    Some(CidFamily::AdobeGB1) => self.simplified.as_ref(),
                    Some(CidFamily::AdobeCNS1) => self.traditional.as_ref(),
                    Some(CidFamily::AdobeKorea1) => self.korean.as_ref(),
                    _ => None,
                };
                cjk.and_then(Font::load)
                    .or_else(|| Some(fallback.pick_standard_font().get_font_data()))
            }
        }
    }
}

fn walk(dir: &Path, depth: usize, seen: &mut usize, each: &mut dyn FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        *seen += 1;
        if *seen > MAX_ENTRIES {
            return;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth < MAX_DEPTH => walk(&path, depth + 1, seen, each),
            Ok(kind) if kind.is_file() || kind.is_symlink() => each(&path),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-page PDF of `w` × `h` points with a black square at its lower left.
    fn pdf(w: u32, h: u32, rotate: u32) -> Vec<u8> {
        let content = "0 0 0 rg 0 0 50 50 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Rotate {rotate} /Contents 4 0 R >>"
            ),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        out
    }

    #[test]
    fn pages_fit_the_box() {
        assert_eq!(fit_page(595., 842., (1000, 500)), (353, 500));
        assert_eq!(fit_page(842., 595., (400, 1000)), (400, 283));
        assert_eq!(fit_page(0., 0., (0, 0)), (1, 1));
        assert_eq!(fit_page(10., 20., (100_000, 100_000)), (2048, MAX_SIDE));
    }

    #[test]
    fn a_page_is_drawn_on_white_within_the_box() {
        let page = render_page(pdf(200, 100, 0), 0, (400, 400), &[]).unwrap();
        assert_eq!(page.pages, 1);
        assert_eq!((page.width, page.height), (400, 200));
        assert_eq!(page.rgba.len(), 400 * 200 * 4);
        let at = |x: u32, y: u32| {
            let i = ((y * page.width + x) * 4) as usize;
            page.rgba[i..i + 4].to_vec()
        };
        // White top right, the black square at the bottom left.
        assert_eq!(at(390, 10), [255, 255, 255, 255]);
        assert_eq!(at(10, 190), [0, 0, 0, 255]);
    }

    #[test]
    fn turned_pages_are_drawn_turned_and_pages_past_the_end_are_the_last() {
        let page = render_page(pdf(200, 100, 90), 5, (400, 400), &[]).unwrap();
        assert_eq!((page.width, page.height), (200, 400));
        assert_eq!(page_count(pdf(200, 100, 0)), Ok(1));
    }

    #[test]
    fn what_isnt_a_pdf_is_unreadable() {
        assert_eq!(
            render_page(b"not a pdf".to_vec(), 0, (100, 100), &[]),
            Err(PdfError::Unreadable)
        );
        let mut cut = pdf(200, 100, 0);
        cut.truncate(40);
        assert!(render_page(cut, 0, (100, 100), &[]).is_err());
    }
}
