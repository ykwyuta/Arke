//! The HTTP-facing service uses the same Office and embedded-RAW parsers as the desktop.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "disposable test fixtures"
)]
use arke_formats::office::fixtures;
use arke_protocol::{Command, OfficePreview, Reply, Request, VERSION};
use arke_server::Service;
use base64::Engine as _;

fn preview(service: &Service, path: &str, index: usize) -> Reply {
    service
        .dispatch(Request {
            version: VERSION,
            id: 1,
            command: Command::PreviewSheet {
                path: path.into(),
                index,
            },
        })
        .result
        .unwrap()
}

#[test]
fn office_models_keep_structure_sheet_selection_and_slide_order() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("document.docx"), fixtures::docx(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>報告書</w:t></w:r></w:p><w:p><w:r><w:t>本文</w:t></w:r></w:p>"#)).unwrap();
    std::fs::write(root.path().join("book.xlsx"),fixtures::xlsx(&[("First",r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>first</t></is></c></row></sheetData>"#),("Second",r#"<sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData>"#)],&[],"")).unwrap();
    std::fs::write(
        root.path().join("slides.pptx"),
        fixtures::pptx(&[("One", &["alpha"]), ("Two", &["beta"])], None),
    )
    .unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::Office(OfficePreview::Document(document)) = preview(&service, "/document.docx", 0)
    else {
        panic!("document")
    };
    assert_eq!(document.blocks.len(), 2);
    assert!(format!("{:?}", document.blocks).contains("報告書"));
    let Reply::Office(OfficePreview::Workbook(book)) = preview(&service, "/book.xlsx", 1) else {
        panic!("workbook")
    };
    assert_eq!(book.names, ["First", "Second"]);
    assert_eq!(book.index, 1);
    assert_eq!(book.sheet.rows[0][0].text, "42");
    assert!(book.sheet.rows[0][0].numeric);
    let Reply::Office(OfficePreview::Presentation(slides)) = preview(&service, "/slides.pptx", 0)
    else {
        panic!("presentation")
    };
    assert_eq!(slides.count, 2);
    assert_eq!(slides.slides[1].title, "Two");
    assert_eq!(slides.slides[1].lines[0].1, "beta");
}

#[test]
fn raw_preview_uses_embedded_jpeg_and_native_orientation() {
    let root = tempfile::tempdir().unwrap();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&[180; 8 * 4 * 3], 8, 4, image::ExtendedColorType::Rgb8)
        .unwrap();
    let raw = arke_formats::raw::fixtures::tiff_raw(6, &[], &jpeg, &[0; 64]);
    std::fs::write(root.path().join("camera.nef"), raw).unwrap();
    std::fs::write(root.path().join("broken.nef"), "not a raw").unwrap();
    let service = Service::new(root.path()).unwrap();
    let Reply::Image(photo) = preview(&service, "/camera.nef", 0) else {
        panic!("RAW image")
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(photo.png)
        .unwrap();
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (4, 8));
    assert!(
        service
            .dispatch(Request {
                version: VERSION,
                id: 2,
                command: Command::Preview {
                    path: "/broken.nef".into()
                }
            })
            .result
            .is_err()
    );
}
