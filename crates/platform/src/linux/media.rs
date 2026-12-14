//! A video's or audio file's details (frame size, length, bitrate) for the preview's details,
//! read in pure Rust by `arke_formats::media`: no FFmpeg (`ffprobe`), no GStreamer, no process
//! of its own. Only the files' headers and indexes are read, every length checked against the
//! file's, and a demuxer's panic is caught, so a damaged file gives no details rather than
//! stalling or crashing Arke.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arke_core::media_info::MediaDetails;

/// The details of the video or audio file at `path` (absolute); `None` when it can't be read or
/// nothing is known. Reads the file: background threads only.
pub fn media_details(path: &Path) -> Option<MediaDetails> {
    if !path.is_absolute() {
        return None;
    }
    let found = arke_formats::media::probe(path)?;
    let details = MediaDetails::from_raw(
        found.width,
        found.height,
        found.duration_100ns,
        found.bitrate,
    );
    (!details.is_empty()).then_some(details)
}

/// Arke's video host, `arke-video-host` next to the running program, when it is installed
/// there: Quick Look's player and the video thumbnailer of last resort. It runs only where
/// GStreamer is installed (it links it). Looked for once.
pub fn video_host() -> Option<&'static Path> {
    static HOST: OnceLock<Option<PathBuf>> = OnceLock::new();
    HOST.get_or_init(|| {
        let host = std::env::current_exe()
            .ok()?
            .with_file_name("arke-video-host");
        host.is_file().then_some(host)
    })
    .as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_and_missing_files_have_no_details() {
        assert_eq!(media_details(Path::new("clip.mp4")), None);
        assert_eq!(media_details(Path::new("/no/such/clip.mp4")), None);
    }

    #[test]
    fn a_wav_file_gives_its_length_and_bitrate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let rate = 8000_u32;
        let data = vec![0_u8; 8000];
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16_u32.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&8_u16.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend(data);
        std::fs::write(&path, file).unwrap();
        let details = media_details(&path).unwrap();
        assert_eq!(details.resolution(), None);
        assert_eq!(details.duration_ms, Some(1000));
        assert_eq!(details.bitrate, Some(64_000));
    }
}
