//! PDF and archive previews delegate to the desktop engines.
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

pub(crate) fn pdf(path: &Path, page: u32) -> Result<Reply, Failure> {
    #[cfg(windows)]
    let rendered =
        arke_platform::windows::pdf::render_page(path, page, (1800, 1800)).map_err(error)?;
    #[cfg(target_os = "linux")]
    let rendered =
        arke_platform::linux::pdf::render_page(path, page, (1800, 1800)).map_err(error)?;
    Ok(Reply::Pdf(PdfPreview {
        page: page.min(rendered.pages.saturating_sub(1)),
        pages: rendered.pages,
        image: image(&rendered.image)?,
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
