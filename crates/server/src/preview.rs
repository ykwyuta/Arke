//! Native Office and camera RAW decoders; the browser receives only bounded parsed data.
use arke_core::Fs;
use arke_formats::office::{self, OfficeKind};
use arke_protocol::{Failure, ImagePreview, OfficePreview, Reply, TextPreview};
use base64::Engine as _;
use image::ImageEncoder as _;
use std::path::Path;

const LIMIT: u64 = 1024 * 1024;

pub(crate) fn load(fs: &dyn Fs, path: &Path, index: usize) -> Result<Reply, Failure> {
    let entry = fs.stat(path).map_err(io_error)?;
    if entry.extension().eq_ignore_ascii_case("pdf") {
        return crate::rich_preview::pdf(path, 0);
    }
    if let Some(kind) = arke_core::archive::archive_kind(&entry.name) {
        return crate::rich_preview::archive(path, kind);
    }
    let kind = arke_core::filetype::file_kind(&entry);
    if matches!(
        kind,
        arke_types::FileKind::Video | arke_types::FileKind::Audio
    ) {
        return Ok(Reply::Media(arke_protocol::MediaPreview {
            video: kind == arke_types::FileKind::Video,
            mime: crate::media::mime(entry.extension()).into(),
        }));
    }
    if let Some(kind) = office::office_kind(&entry.name) {
        return office_preview(fs, path, kind, index, entry.size);
    }
    let photo = if arke_formats::raw::is_raw_extension(entry.extension()) {
        Some(arke_core::thumbs::raw_photo(fs, path, 2048).ok_or_else(|| {
            Failure::new(
                "raw_preview",
                "No supported embedded JPEG preview was found in this RAW file",
            )
        })?)
    } else if matches!(
        arke_core::filetype::file_kind(&entry),
        arke_types::FileKind::Image
    ) {
        let bytes = fs.read(path, 64 * 1024 * 1024).map_err(io_error)?;
        Some(
            arke_core::thumbs::decode_photo(&bytes, 2048)
                .map_err(|error| Failure::new("image", error.to_string()))?,
        )
    } else {
        None
    };
    if let Some(photo) = photo {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &photo.image.rgba,
                photo.image.width,
                photo.image.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|error| Failure::new("image", error.to_string()))?;
        let mut metadata = Vec::new();
        if let Some(info) = photo.info {
            for (label, value) in [
                ("Taken", info.taken),
                ("Camera", info.camera),
                ("Lens", info.lens),
                ("Exposure", info.exposure),
            ] {
                if let Some(value) = value {
                    metadata.push((label.into(), value));
                }
            }
        }
        return Ok(Reply::Image(ImagePreview {
            png: base64::engine::general_purpose::STANDARD.encode(png),
            width: photo.width,
            height: photo.height,
            metadata,
        }));
    }
    let bytes = fs.read_head(path, LIMIT).map_err(io_error)?;
    let (text, _) = arke_formats::text::decode_text(&bytes, &|bytes| {
        String::from_utf8_lossy(bytes).into_owned()
    })
    .ok_or_else(|| Failure::new("binary", "This file is not a text document"))?;
    if matches!(entry.extension(), "md" | "markdown" | "mdown") {
        return Ok(Reply::Markdown(arke_formats::markdown::parse(&text)));
    }
    let marks = arke_formats::highlight::lang_for(entry.extension())
        .map_or_else(Vec::new, |language| {
            arke_formats::highlight::highlight(&text, language)
        });
    Ok(Reply::Preview(TextPreview {
        marks,
        text,
        truncated: entry.size > LIMIT,
    }))
}
fn office_preview(
    fs: &dyn Fs,
    path: &Path,
    kind: OfficeKind,
    index: usize,
    size: u64,
) -> Result<Reply, Failure> {
    if size > office::MAX_FILE {
        return Err(Failure::new(
            "too_large",
            "Office preview exceeds the native 50 MiB limit",
        ));
    }
    let reader = fs.open(path).map_err(io_error)?;
    let preview = match kind {
        OfficeKind::Document => {
            OfficePreview::Document(office::read_document(reader).map_err(office_error)?)
        }
        OfficeKind::Workbook => {
            OfficePreview::Workbook(office::read_workbook(reader, index).map_err(office_error)?)
        }
        OfficeKind::Presentation => {
            OfficePreview::Presentation(office::read_presentation(reader).map_err(office_error)?)
        }
    };
    Ok(Reply::Office(preview))
}

fn io_error(error: std::io::Error) -> Failure {
    Failure::new("preview", error.to_string())
}
fn office_error(error: office::OfficeError) -> Failure {
    Failure::new("office", error.to_string())
}
