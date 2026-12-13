//! Disposable files and real loopback servers for web/feature-smoke.cjs. Never use user files.
use std::io::Write as _;

fn main() -> anyhow::Result<()> {
    let directory = std::env::args_os()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("Expected a NEW disposable fixture directory"))?;
    let directory = std::path::PathBuf::from(directory);
    std::fs::create_dir(&directory)?; // Refuse to overwrite an existing fixture.
    let files = directory.join("files");
    let remote = directory.join("remote");
    std::fs::create_dir(&files)?;
    std::fs::create_dir(&remote)?;
    std::fs::create_dir(files.join("Documents"))?;
    std::fs::write(
        files.join("Welcome.txt"),
        "Arke web browser fixture\n日本語のプレビュー",
    )?;
    std::fs::write(files.join("Documents/report2.txt"), "two")?;
    std::fs::write(files.join("Documents/report10.txt"), "search needle")?;
    let features = files.join("Features");
    std::fs::create_dir(&features)?;
    std::fs::write(
        features.join("Document.docx"),
        arke_formats::office::fixtures::docx(
            r#"<w:p><w:pPr><w:pStyle w:val="h1"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Office browser preview</w:t></w:r></w:p><w:p><w:r><w:t>日本語の文書を表示します。</w:t></w:r></w:p>"#,
        ),
    )?;
    std::fs::write(
        features.join("Workbook.xlsx"),
        arke_formats::office::fixtures::xlsx(
            &[
                (
                    "First",
                    r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>First sheet</t></is></c></row></sheetData>"#,
                ),
                (
                    "Second",
                    r#"<sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData>"#,
                ),
            ],
            &[],
            "",
        ),
    )?;
    std::fs::write(
        features.join("Slides.pptx"),
        arke_formats::office::fixtures::pptx(
            &[
                ("First slide", &["Presentation preview"]),
                ("Second slide", &["Next slide works"]),
            ],
            None,
        ),
    )?;
    let mut jpeg = Vec::new();
    let image = image::RgbImage::from_fn(640, 360, |x, y| {
        image::Rgb([
            u8::try_from(x % 255).unwrap_or(0),
            u8::try_from(y % 255).unwrap_or(0),
            140,
        ])
    });
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image)?;
    std::fs::write(
        features.join("Camera.nef"),
        arke_formats::raw::fixtures::tiff_raw(6, &[], &jpeg, &[0; 64]),
    )?;
    std::fs::write(
        remote.join("Remote.docx"),
        std::fs::read(features.join("Document.docx"))?,
    )?;
    std::fs::write(remote.join("Remote.txt"), "SFTP and WebDAV browser fixture")?;
    let dav = arke_remote::testing_dav::serve_dav(remote.clone());
    let ssh = arke_remote::testing::serve_sftp(remote, 91);
    writeln!(
        std::io::stdout(),
        "{}",
        serde_json::json!({"root":files,"dav":format!("http://127.0.0.1:{dav}/"),"sftp":format!("sftp://127.0.0.1:{ssh}/"),"username":arke_remote::testing::USER,"password":arke_remote::testing::PASSWORD})
    )?;
    loop {
        std::thread::park();
    }
}
