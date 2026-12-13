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
    parity_files(&files)?;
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

fn parity_files(files: &std::path::Path) -> anyhow::Result<()> {
    use std::fmt::Write as _;
    let folder = files.join("Parity");
    std::fs::create_dir(&folder)?;
    std::fs::create_dir(folder.join("Destination"))?;
    std::fs::write(folder.join("source.txt"), "Browser file operation fixture")?;
    std::fs::write(
        folder.join("Destination/source.txt"),
        "Existing destination",
    )?;
    std::fs::write(folder.join(".hidden.txt"), "hidden")?;
    image::RgbImage::from_pixel(320, 180, image::Rgb([40, 140, 220]))
        .save(folder.join("Picture.png"))?;
    image::RgbImage::from_pixel(180, 320, image::Rgb([220, 100, 60]))
        .save(folder.join("Portrait.png"))?;
    image::RgbImage::from_pixel(480, 180, image::Rgb([80, 180, 100]))
        .save(folder.join("Wide.png"))?;
    std::fs::write(
        folder.join("Document.md"),
        "# Browser Markdown\n\n**Bold** *italic* ~~strike~~ `code` [link](https://example.com/)\n\n![picture](Picture.png)\n\n- [x] Shared parser\n- [ ] Pending item\n\n| Name | State |\n| ---- | ----- |\n| Web | Ready |\n\n```rust\nfn main() { println!(\"Rust/WASM\"); }\n```\n",
    )?;
    std::fs::write(
        folder.join("example.rs"),
        "fn main() { println!(\"Rust/WASM\"); }",
    )?;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&32036_u32.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    for field in [1_u16, 1_u16] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    wav.extend_from_slice(&8000_u32.to_le_bytes());
    wav.extend_from_slice(&16000_u32.to_le_bytes());
    for field in [2_u16, 16_u16] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&32000_u32.to_le_bytes());
    wav.resize(32044, 0);
    std::fs::write(folder.join("Audio.wav"), wav)?;
    arke_core::archive::compress(
        &[folder.join("source.txt")],
        &folder.join("Archive.zip"),
        &arke_core::archive::CompressOptions {
            cancel: &std::sync::atomic::AtomicBool::new(false),
            progress: &|_| {},
            local_time: &|_| None,
        },
    )?;
    let first = "BT /F1 24 Tf 10 100 Td (Page one) Tj ET";
    let second = first.replace("one", "two");
    let objects = ["<< /Type /Catalog /Pages 2 0 R >>".into(), "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".into(), "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 7 0 R >> >> /Contents 4 0 R >>".into(), format!("<< /Length {} >>\nstream\n{first}\nendstream", first.len()), "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".into(), format!("<< /Length {} >>\nstream\n{second}\nendstream", second.len()), "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into()];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1)?;
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 8\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ")?;
    }
    writeln!(
        pdf,
        "trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    std::fs::write(folder.join("Pages.pdf"), pdf)?;
    Ok(())
}
