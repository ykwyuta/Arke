//! A video's or audio file's details (frame size, length, bitrate), read in pure Rust: no
//! FFmpeg, no GStreamer, no other program. The containers that carry pictures are parsed here
//! (ISO base media: MP4, MOV, M4A, 3GP; Matroska and WebM; AVI; ASF: WMV and WMA; MPEG transport
//! streams), and audio-only formats (MP3, FLAC, Ogg, WAV, AIFF, ADTS AAC) through Symphonia's
//! demuxers. Only headers and indexes are read, never a frame decoded. A transport stream records
//! no frame size: its video's sequence header (H.264 or HEVC SPS, MPEG-2) gives it (`sps.rs`).
//!
//! The values are those `ffprobe` gave for the preview's details before: the first video
//! track's coded size (not a song's cover art), the length, and the bitrate as Windows gives
//! it: a video's total (the file's bits over its length), an audio file's audio stream's.
//!
//! Damaged files: every length read is checked against the file's, loops are bounded, and a
//! panic in a demuxer is caught, so a bad file gives `None` rather than a hang or a crash.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// What is known of a video or audio file; 0 is unknown. The raw values Arke's `MediaDetails`
/// are made from (`MediaDetails::from_raw`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaProbe {
    /// Coded picture width in pixels (videos).
    pub width: u32,
    /// Coded picture height in pixels (videos).
    pub height: u32,
    /// Length in 100-nanosecond units.
    pub duration_100ns: u64,
    /// Bits per second.
    pub bitrate: u32,
}

impl MediaProbe {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The details of the file at `path`; `None` when it can't be read or nothing is known.
pub fn probe(path: &Path) -> Option<MediaProbe> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    probe_source(file, len, extension.as_deref())
}

/// The details of the `len` bytes of `source`; `extension` (lowercase, without the dot) helps
/// the audio demuxers guess.
pub fn probe_source<R: Read + Seek + Send + Sync + 'static>(
    source: R,
    len: u64,
    extension: Option<&str>,
) -> Option<MediaProbe> {
    let extension = extension.map(str::to_owned);
    // A demuxer's bug must not take the caller down with it.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut src = Src { inner: source, len };
        let mut head = [0_u8; 16];
        let got = src.read_at(0, &mut head).ok()?;
        let head = &head[..got];
        let found = if is_iso_bmff(head) {
            iso::probe(&mut src)
        } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            ebml::probe(&mut src)
        } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"AVI " {
            avi::probe(&mut src)
        } else if head.starts_with(&asf::HEADER) {
            asf::probe(&mut src)
        } else if ts::packet_size(&mut src).is_some() {
            ts::probe(&mut src)
        } else {
            audio::probe(src.inner, len, extension.as_deref())
        };
        found.filter(|p| !p.is_empty())
    }))
    .ok()
    .flatten()
}

/// ISO base media files start with a box whose type is one of these.
fn is_iso_bmff(head: &[u8]) -> bool {
    head.len() >= 8
        && matches!(
            &head[4..8],
            b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot"
        )
}

/// A file read at offsets, never past its length.
struct Src<R> {
    inner: R,
    len: u64,
}

impl<R: Read + Seek> Src<R> {
    /// Reads up to `buf.len()` bytes at `offset`: fewer at the end of the file.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let want = buf
            .len()
            .min(usize::try_from(self.len - offset).unwrap_or(usize::MAX));
        self.inner.seek(SeekFrom::Start(offset))?;
        let mut done = 0;
        while done < want {
            match self.inner.read(&mut buf[done..want])? {
                0 => break,
                n => done += n,
            }
        }
        Ok(done)
    }

    /// Exactly `n` bytes at `offset` (at most 1 MiB), or `None`.
    fn bytes(&mut self, offset: u64, n: u64) -> Option<Vec<u8>> {
        if n > 1 << 20 || offset.checked_add(n)? > self.len {
            return None;
        }
        let mut buf = vec![0; n as usize];
        (self.read_at(offset, &mut buf).ok()? == buf.len()).then_some(buf)
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}
fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// `units` of `1 / scale` seconds in 100-nanosecond units.
fn to_100ns(units: u64, scale: u64) -> u64 {
    if scale == 0 {
        return 0;
    }
    u64::try_from(u128::from(units) * 10_000_000 / u128::from(scale)).unwrap_or(u64::MAX)
}

/// `bytes` over `duration_100ns`, in bits per second.
fn bits_per_second(bytes: u64, duration_100ns: u64) -> u32 {
    if duration_100ns == 0 {
        return 0;
    }
    let bps = u128::from(bytes) * 8 * 10_000_000 / u128::from(duration_100ns);
    u32::try_from(bps).unwrap_or(u32::MAX)
}

/// MP4, MOV, M4A, 3GP: boxes, of which `moov` holds the length (`mvhd`) and the tracks (`trak`).
mod iso {
    use super::{MediaProbe, Read, Seek, Src, be16, be32, be64, bits_per_second, to_100ns};

    /// Most boxes looked at in one container: a damaged file can't make the walk endless.
    const MAX_BOXES: usize = 4096;

    #[derive(Default)]
    struct Track {
        id: u32,
        /// Units per second of its sample durations (`mdhd`).
        timescale: u32,
        handler: [u8; 4],
        width: u32,
        height: u32,
        duration_100ns: u64,
        /// Bytes of all its samples (`stsz`).
        bytes: u64,
        /// `esds`' or `btrt`'s average bitrate.
        avg_bitrate: u32,
    }

    /// The boxes in `start..end`: `(type, body start, body end)`.
    fn boxes<R: Read + Seek>(src: &mut Src<R>, start: u64, end: u64) -> Vec<([u8; 4], u64, u64)> {
        let mut found = Vec::new();
        let mut at = start;
        while at + 8 <= end && found.len() < MAX_BOXES {
            let Some(head) = src.bytes(at, 8) else { break };
            let mut size = u64::from(be32(&head, 0).unwrap_or(0));
            let kind: [u8; 4] = head[4..8].try_into().unwrap_or_default();
            let mut body = at + 8;
            if size == 1 {
                let Some(large) = src.bytes(at + 8, 8).and_then(|b| be64(&b, 0)) else {
                    break;
                };
                size = large;
                body += 8;
            } else if size == 0 {
                size = end - at;
            }
            if size < body - at {
                break;
            }
            let box_end = at.saturating_add(size).min(end);
            found.push((kind, body, box_end));
            at = at.saturating_add(size);
        }
        found
    }

    fn child<R: Read + Seek>(
        src: &mut Src<R>,
        start: u64,
        end: u64,
        kind: &[u8; 4],
    ) -> Option<(u64, u64)> {
        boxes(src, start, end)
            .into_iter()
            .find(|(k, ..)| k == kind)
            .map(|(_, s, e)| (s, e))
    }

    /// A box's body, up to `max` bytes of it.
    fn body<R: Read + Seek>(
        src: &mut Src<R>,
        (start, end): (u64, u64),
        max: u64,
    ) -> Option<Vec<u8>> {
        src.bytes(start, (end - start).min(max))
    }

    pub(super) fn probe<R: Read + Seek>(src: &mut Src<R>) -> Option<MediaProbe> {
        let len = src.len;
        let moov = child(src, 0, len, b"moov")?;
        let mut duration_100ns = 0;
        if let Some(mvhd) = child(src, moov.0, moov.1, b"mvhd").and_then(|b| body(src, b, 32)) {
            let (scale, units) = if mvhd.first() == Some(&1) {
                (be32(&mvhd, 20), be64(&mvhd, 24))
            } else {
                (be32(&mvhd, 12), be32(&mvhd, 16).map(u64::from))
            };
            if let (Some(scale), Some(units)) = (scale, units)
                && units != u64::MAX
                && units != u64::from(u32::MAX)
            {
                duration_100ns = to_100ns(units, u64::from(scale));
            }
        }
        // Fragmented files: the length is in the movie extends header.
        if duration_100ns == 0
            && let Some(mehd) = child(src, moov.0, moov.1, b"mvex")
                .and_then(|mvex| child(src, mvex.0, mvex.1, b"mehd"))
                .and_then(|b| body(src, b, 12))
            && let Some(mvhd_scale) = child(src, moov.0, moov.1, b"mvhd")
                .and_then(|b| body(src, b, 24))
                .and_then(|m| {
                    if m.first() == Some(&1) {
                        be32(&m, 20)
                    } else {
                        be32(&m, 12)
                    }
                })
        {
            let units = if mehd.first() == Some(&1) {
                be64(&mehd, 4)
            } else {
                be32(&mehd, 4).map(u64::from)
            };
            duration_100ns = to_100ns(units.unwrap_or(0), u64::from(mvhd_scale));
        }
        let tracks: Vec<Track> = boxes(src, moov.0, moov.1)
            .into_iter()
            .filter(|(k, ..)| k == b"trak")
            .map(|(_, s, e)| track(src, s, e))
            .collect();
        let video = tracks
            .iter()
            .find(|t| t.handler == *b"vide" && t.width > 0 && t.height > 0);
        let audio = tracks.iter().find(|t| t.handler == *b"soun");
        if duration_100ns == 0 {
            duration_100ns = video.or(audio).map_or(0, |t| t.duration_100ns);
        }
        // Fragmented files that don't say their length (live and browser recordings): the
        // fragments' sample durations added up.
        if duration_100ns == 0
            && let Some(track) = video.or(audio).filter(|t| t.timescale > 0)
        {
            let trex = child(src, moov.0, moov.1, b"mvex")
                .map_or_default(|mvex| boxes(src, mvex.0, mvex.1))
                .into_iter()
                .filter(|(k, ..)| k == b"trex")
                .filter_map(|(_, s, e)| body(src, (s, e), 24))
                .find(|b| be32(b, 4) == Some(track.id))
                .and_then(|b| be32(&b, 12))
                .unwrap_or(0);
            let units = fragments(src, track.id, trex);
            duration_100ns = to_100ns(units, u64::from(track.timescale));
        }
        let bitrate = match (video, audio) {
            (None, Some(audio)) => {
                let length = if audio.duration_100ns > 0 {
                    audio.duration_100ns
                } else {
                    duration_100ns
                };
                match bits_per_second(audio.bytes, length) {
                    0 => audio.avg_bitrate,
                    known => known,
                }
            }
            _ => bits_per_second(len, duration_100ns),
        };
        Some(MediaProbe {
            width: video.map_or(0, |v| v.width),
            height: video.map_or(0, |v| v.height),
            duration_100ns,
            bitrate,
        })
    }

    /// Most fragments added up.
    const MAX_FRAGMENTS: usize = 1_000_000;

    /// The length of track `id` in the file's movie fragments, in its own time units: the last
    /// fragment's decode time plus its samples' durations (`default` each where they don't say).
    fn fragments<R: Read + Seek>(src: &mut Src<R>, id: u32, default: u32) -> u64 {
        let mut end_time = 0_u64;
        let mut running = 0_u64;
        let mut at = 0_u64;
        for _ in 0..MAX_FRAGMENTS {
            let Some(head) = src.bytes(at, 8) else { break };
            let size = u64::from(be32(&head, 0).unwrap_or(0));
            let size = match size {
                1 => src.bytes(at + 8, 8).and_then(|b| be64(&b, 0)).unwrap_or(0),
                0 => src.len - at,
                n => n,
            };
            if size < 8 {
                break;
            }
            if &head[4..8] == b"moof" {
                for (kind, s, e) in boxes(src, at + 8, (at + size).min(src.len)) {
                    if kind != *b"traf" {
                        continue;
                    }
                    if let Some((base, length)) = traf(src, s, e, id, default) {
                        let start = base.unwrap_or(running);
                        running = start + length;
                        end_time = end_time.max(running);
                    }
                }
            }
            at = at.saturating_add(size);
        }
        end_time
    }

    /// A track fragment of track `id`: its decode time (`tfdt`), when it has one, and its
    /// samples' durations added up.
    fn traf<R: Read + Seek>(
        src: &mut Src<R>,
        start: u64,
        end: u64,
        id: u32,
        default: u32,
    ) -> Option<(Option<u64>, u64)> {
        let children = boxes(src, start, end);
        let tfhd = children.iter().find(|(k, ..)| k == b"tfhd")?;
        let tfhd = body(src, (tfhd.1, tfhd.2), 40)?;
        if be32(&tfhd, 4)? != id {
            return None;
        }
        let flags = be32(&tfhd, 0)? & 0xFF_FFFF;
        let mut at = 8;
        if flags & 0x01 != 0 {
            at += 8;
        }
        if flags & 0x02 != 0 {
            at += 4;
        }
        let default = if flags & 0x08 != 0 {
            be32(&tfhd, at)?
        } else {
            default
        };
        let base = children
            .iter()
            .find(|(k, ..)| k == b"tfdt")
            .and_then(|&(_, s, e)| body(src, (s, e), 12))
            .and_then(|b| {
                if b.first() == Some(&1) {
                    be64(&b, 4)
                } else {
                    be32(&b, 4).map(u64::from)
                }
            });
        let mut length = 0_u64;
        for &(kind, s, e) in &children {
            if kind != *b"trun" {
                continue;
            }
            let Some(head) = src.bytes(s, 8) else {
                continue;
            };
            let flags = be32(&head, 0)? & 0xFF_FFFF;
            let count = u64::from(be32(&head, 4)?);
            if flags & 0x100 == 0 {
                length += count * u64::from(default);
                continue;
            }
            let mut first = s + 8;
            if flags & 0x01 != 0 {
                first += 4;
            }
            if flags & 0x04 != 0 {
                first += 4;
            }
            let per_sample = [0x100, 0x200, 0x400, 0x800]
                .iter()
                .filter(|&&f| flags & f != 0)
                .count() as u64
                * 4;
            let table = src.bytes(first, (count * per_sample).min(e.saturating_sub(first)))?;
            length += table
                .chunks_exact(per_sample as usize)
                .filter_map(|c| be32(c, 0))
                .map(u64::from)
                .sum::<u64>();
        }
        Some((base, length))
    }

    fn track<R: Read + Seek>(src: &mut Src<R>, start: u64, end: u64) -> Track {
        let mut track = Track::default();
        // The display size, when the sample description has none.
        if let Some(tkhd) = child(src, start, end, b"tkhd").and_then(|b| body(src, b, 96)) {
            track.id = be32(&tkhd, if tkhd.first() == Some(&1) { 20 } else { 12 }).unwrap_or(0);
            let at = if tkhd.first() == Some(&1) { 88 } else { 76 };
            if let (Some(w), Some(h)) = (be32(&tkhd, at), be32(&tkhd, at + 4)) {
                (track.width, track.height) = (w >> 16, h >> 16);
            }
        }
        let Some(mdia) = child(src, start, end, b"mdia") else {
            return track;
        };
        if let Some(hdlr) = child(src, mdia.0, mdia.1, b"hdlr").and_then(|b| body(src, b, 12)) {
            track.handler = hdlr
                .get(8..12)
                .and_then(|h| h.try_into().ok())
                .unwrap_or_default();
        }
        if let Some(mdhd) = child(src, mdia.0, mdia.1, b"mdhd").and_then(|b| body(src, b, 32)) {
            let (scale, units) = if mdhd.first() == Some(&1) {
                (be32(&mdhd, 20), be64(&mdhd, 24))
            } else {
                (be32(&mdhd, 12), be32(&mdhd, 16).map(u64::from))
            };
            track.timescale = scale.unwrap_or(0);
            if let (Some(scale), Some(units)) = (scale, units)
                && units != u64::MAX
                && units != u64::from(u32::MAX)
            {
                track.duration_100ns = to_100ns(units, u64::from(scale));
            }
        }
        let Some(stbl) = child(src, mdia.0, mdia.1, b"minf")
            .and_then(|minf| child(src, minf.0, minf.1, b"stbl"))
        else {
            return track;
        };
        if let Some(stsd) = child(src, stbl.0, stbl.1, b"stsd") {
            // Version and flags, the entry count, then the first entry's own box.
            let entries = boxes(src, stsd.0 + 8, stsd.1);
            if let Some(&(_, entry_start, entry_end)) = entries.first() {
                if track.handler == *b"vide"
                    && let Some(entry) = src.bytes(entry_start, 28.min(entry_end - entry_start))
                    && let (Some(w), Some(h)) = (be16(&entry, 24), be16(&entry, 26))
                    && w > 0
                    && h > 0
                {
                    (track.width, track.height) = (u32::from(w), u32::from(h));
                }
                if track.handler == *b"soun" {
                    track.avg_bitrate = sample_entry_bitrate(src, entry_start, entry_end);
                }
            }
        }
        if let Some(stsz) = child(src, stbl.0, stbl.1, b"stsz") {
            track.bytes = sample_bytes(src, stsz).unwrap_or(0);
        }
        track
    }

    /// An audio sample entry's average bitrate: its `btrt` box's, else its `esds`' decoder
    /// configuration's.
    fn sample_entry_bitrate<R: Read + Seek>(src: &mut Src<R>, start: u64, end: u64) -> u32 {
        // An AudioSampleEntry's fields take 28 bytes before its boxes (version 0).
        for (kind, s, e) in boxes(src, start + 28, end) {
            let Some(b) = body(src, (s, e), 256) else {
                continue;
            };
            if kind == *b"btrt" {
                if let Some(avg) = be32(&b, 8) {
                    return avg;
                }
            } else if kind == *b"esds" {
                // Find the DecoderConfigDescriptor (tag 4): object type, stream type, buffer
                // size (3), max bitrate, average bitrate.
                if let Some(i) = b.iter().skip(4).position(|&t| t == 4) {
                    let mut at = 4 + i + 1;
                    // Its size: up to four bytes, each with the top bit set but the last.
                    while b.get(at).is_some_and(|v| v & 0x80 != 0) && at < 4 + i + 5 {
                        at += 1;
                    }
                    if let Some(avg) = be32(&b, at + 1 + 1 + 1 + 3 + 4) {
                        return avg;
                    }
                }
            }
        }
        0
    }

    /// The bytes of all the samples a `stsz` box sizes.
    fn sample_bytes<R: Read + Seek>(src: &mut Src<R>, (start, end): (u64, u64)) -> Option<u64> {
        let head = src.bytes(start, 12)?;
        let size = u64::from(be32(&head, 4)?);
        let count = u64::from(be32(&head, 8)?);
        if size > 0 {
            return Some(size * count);
        }
        let table = (end - start - 12).min(count * 4);
        let mut total = 0_u64;
        let mut at = start + 12;
        let stop = at + table;
        let mut chunk = vec![0_u8; 1 << 16];
        while at < stop {
            let n = (stop - at).min(chunk.len() as u64) as usize & !3;
            if n == 0 {
                break;
            }
            let got = src.read_at(at, &mut chunk[..n]).ok()?;
            if got < n {
                return None;
            }
            total += chunk[..n]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]])))
                .sum::<u64>();
            at += n as u64;
        }
        Some(total)
    }
}

/// Matroska and WebM: EBML elements, of which the segment's `Info` holds the length and
/// `Tracks` the tracks.
mod ebml {
    use super::{MediaProbe, Read, Seek, Src, bits_per_second};

    const SEGMENT: u64 = 0x1853_8067;
    const INFO: u64 = 0x1549_A966;
    const TIMESTAMP_SCALE: u64 = 0x2A_D7B1;
    const DURATION: u64 = 0x4489;
    const TRACKS: u64 = 0x1654_AE6B;
    const TRACK_ENTRY: u64 = 0xAE;
    const TRACK_TYPE: u64 = 0x83;
    const VIDEO: u64 = 0xE0;
    const PIXEL_WIDTH: u64 = 0xB0;
    const PIXEL_HEIGHT: u64 = 0xBA;
    const CLUSTER: u64 = 0x1F43_B675;
    /// Most elements looked at in one parent.
    const MAX_ELEMENTS: usize = 100_000;

    /// A variable-length number at `at`: `(value, its length)`; with `id`, the marker bit kept
    /// (an element ID), else dropped (a size, all ones meaning unknown: `u64::MAX`).
    fn vint<R: Read + Seek>(src: &mut Src<R>, at: u64, id: bool) -> Option<(u64, u64)> {
        let first = *src.bytes(at, 1)?.first()?;
        let len = u64::from(first.leading_zeros()) + 1;
        if len > 8 || (id && len > 4) {
            return None;
        }
        let bytes = src.bytes(at, len)?;
        let mut value = if id {
            u64::from(first)
        } else {
            u64::from(first) & ((1 << (8 - len)) - 1)
        };
        for &b in &bytes[1..] {
            value = (value << 8) | u64::from(b);
        }
        let all_ones = (1_u64 << (7 * len)) - 1;
        if !id && value == all_ones {
            value = u64::MAX;
        }
        Some((value, len))
    }

    /// The elements in `start..end`: `(id, body start, body end)`; an element of unknown size
    /// ends the list, last, running to `end`.
    fn elements<R: Read + Seek>(src: &mut Src<R>, start: u64, end: u64) -> Vec<(u64, u64, u64)> {
        let mut found = Vec::new();
        let mut at = start;
        while at < end && found.len() < MAX_ELEMENTS {
            let Some((id, id_len)) = vint(src, at, true) else {
                break;
            };
            let Some((size, size_len)) = vint(src, at + id_len, false) else {
                break;
            };
            let body = at + id_len + size_len;
            if size == u64::MAX {
                found.push((id, body, end));
                break;
            }
            let body_end = body.saturating_add(size);
            found.push((id, body, body_end.min(end)));
            at = body_end;
        }
        found
    }

    fn uint<R: Read + Seek>(src: &mut Src<R>, (start, end): (u64, u64)) -> Option<u64> {
        let n = end.checked_sub(start)?;
        if n == 0 || n > 8 {
            return None;
        }
        Some(
            src.bytes(start, n)?
                .iter()
                .fold(0, |v, &b| (v << 8) | u64::from(b)),
        )
    }

    fn float<R: Read + Seek>(src: &mut Src<R>, (start, end): (u64, u64)) -> Option<f64> {
        let b = src.bytes(start, end.checked_sub(start)?)?;
        match b.len() {
            4 => Some(f64::from(f32::from_be_bytes(b.try_into().ok()?))),
            8 => Some(f64::from_be_bytes(b.try_into().ok()?)),
            _ => None,
        }
    }

    pub(super) fn probe<R: Read + Seek>(src: &mut Src<R>) -> Option<MediaProbe> {
        let len = src.len;
        let top = elements(src, 0, len);
        let &(_, seg_start, seg_end) = top.iter().find(|(id, ..)| *id == SEGMENT)?;
        let mut scale = 1_000_000_u64;
        let mut duration = None;
        let mut size = None;
        let (mut info_seen, mut tracks_seen) = (false, false);
        let mut at = seg_start;
        // The segment's children, walked one at a time, so a cluster of unknown size (a live
        // recording) stops the walk instead of being read through.
        for _ in 0..MAX_ELEMENTS {
            if at >= seg_end || (info_seen && tracks_seen) {
                break;
            }
            let Some((id, id_len)) = vint(src, at, true) else {
                break;
            };
            let Some((n, n_len)) = vint(src, at + id_len, false) else {
                break;
            };
            let body = at + id_len + n_len;
            let body_end = if n == u64::MAX {
                seg_end
            } else {
                body.saturating_add(n).min(seg_end)
            };
            match id {
                INFO => {
                    info_seen = true;
                    for (id, s, e) in elements(src, body, body_end) {
                        match id {
                            TIMESTAMP_SCALE => {
                                scale = uint(src, (s, e)).filter(|&v| v > 0).unwrap_or(scale);
                            }
                            DURATION => duration = float(src, (s, e)),
                            _ => {}
                        }
                    }
                }
                TRACKS => {
                    tracks_seen = true;
                    size = video_size(src, body, body_end);
                }
                CLUSTER if n == u64::MAX => break,
                _ => {}
            }
            if n == u64::MAX {
                break;
            }
            at = body_end;
        }
        // The length in timestamp units of `scale` nanoseconds.
        let duration_100ns = duration
            .filter(|d| d.is_finite() && *d > 0.)
            .map_or(0, |d| (d * scale as f64 / 100.).round() as u64);
        let (width, height) = size.unwrap_or((0, 0));
        Some(MediaProbe {
            width,
            height,
            duration_100ns,
            bitrate: bits_per_second(len, duration_100ns),
        })
    }

    /// The first video track's pixel size.
    fn video_size<R: Read + Seek>(src: &mut Src<R>, start: u64, end: u64) -> Option<(u32, u32)> {
        for (id, s, e) in elements(src, start, end) {
            if id != TRACK_ENTRY {
                continue;
            }
            let entry = elements(src, s, e);
            let is_video = entry
                .iter()
                .find(|(id, ..)| *id == TRACK_TYPE)
                .and_then(|&(_, s, e)| uint(src, (s, e)))
                == Some(1);
            if !is_video {
                continue;
            }
            let Some(&(_, vs, ve)) = entry.iter().find(|(id, ..)| *id == VIDEO) else {
                continue;
            };
            let video = elements(src, vs, ve);
            let mut get = |want| {
                video
                    .iter()
                    .find(|(id, ..)| *id == want)
                    .and_then(|&(_, s, e)| uint(src, (s, e)))
                    .and_then(|v| u32::try_from(v).ok())
            };
            if let (Some(w), Some(h)) = (get(PIXEL_WIDTH), get(PIXEL_HEIGHT))
                && w > 0
                && h > 0
            {
                return Some((w, h));
            }
        }
        None
    }
}

/// AVI: RIFF chunks; `hdrl` holds the main header (`avih`) and each stream's (`strh`, `strf`).
mod avi {
    use super::{MediaProbe, Read, Seek, Src, bits_per_second, le32, to_100ns};

    pub(super) fn probe<R: Read + Seek>(src: &mut Src<R>) -> Option<MediaProbe> {
        let len = src.len;
        // `hdrl` is the first list; its size bounds what is read.
        let list = src.bytes(12, 12)?;
        if &list[0..4] != b"LIST" || &list[8..12] != b"hdrl" {
            return None;
        }
        let hdrl_size = u64::from(le32(&list, 4)?).min(1 << 20);
        let hdrl = src.bytes(20, hdrl_size.min(len.saturating_sub(20)))?;
        let mut width = 0;
        let mut height = 0;
        let mut main_duration = 0;
        let mut stream_duration = 0;
        let mut total_frames = None;
        walk(&hdrl[4..], &mut |id, body| match id {
            b"avih" => {
                let us_per_frame = le32(body, 0).unwrap_or(0);
                let frames = le32(body, 16).unwrap_or(0);
                width = le32(body, 32).unwrap_or(0);
                height = le32(body, 36).unwrap_or(0);
                main_duration = u64::from(us_per_frame) * u64::from(frames) * 10;
            }
            b"strh" if body.get(0..4) == Some(b"vids") && stream_duration == 0 => {
                let scale = le32(body, 20).unwrap_or(0);
                let rate = le32(body, 24).unwrap_or(0);
                let length = le32(body, 32).unwrap_or(0);
                if rate > 0 {
                    stream_duration =
                        to_100ns(u64::from(length) * u64::from(scale), u64::from(rate));
                }
            }
            // OpenDML: the real frame count of files past 1 GB.
            b"dmlh" => total_frames = le32(body, 0),
            _ => {}
        });
        let mut duration_100ns = if stream_duration > 0 {
            stream_duration
        } else {
            main_duration
        };
        if let Some(frames) = total_frames
            && main_duration > 0
        {
            let us_per_frame = le32(&hdrl, 4 + 8).unwrap_or(0);
            let open_dml = u64::from(us_per_frame) * u64::from(frames) * 10;
            duration_100ns = duration_100ns.max(open_dml);
        }
        Some(MediaProbe {
            width,
            height,
            duration_100ns,
            bitrate: bits_per_second(len, duration_100ns),
        })
    }

    /// Calls `each` with every chunk in `data`, going into lists.
    fn walk(data: &[u8], each: &mut dyn FnMut(&[u8; 4], &[u8])) {
        let mut at = 0;
        let mut guard = 0;
        while at + 8 <= data.len() && guard < 10_000 {
            guard += 1;
            let id: [u8; 4] = data[at..at + 4].try_into().unwrap_or_default();
            let size = le32(data, at + 4).unwrap_or(0) as usize;
            let body = &data[at + 8..(at + 8).saturating_add(size).min(data.len())];
            if &id == b"LIST" && body.len() >= 4 {
                walk(&body[4..], each);
            } else {
                each(&id, body);
            }
            at = at + 8 + size + (size & 1);
        }
    }
}

/// ASF (WMV, WMA): the header object's file properties and stream properties.
mod asf {
    use super::{MediaProbe, Read, Seek, Src, bits_per_second, le16, le32, le64};

    /// 75B22630-668E-11CF-A6D9-00AA0062CE6C
    pub(super) const HEADER: [u8; 16] = [
        0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE,
        0x6C,
    ];
    /// 8CABDCA1-A947-11CF-8EE4-00C00C205365
    const FILE_PROPERTIES: [u8; 16] = [
        0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53,
        0x65,
    ];
    /// B7DC0791-A9B7-11CF-8EE6-00C00C205365
    const STREAM_PROPERTIES: [u8; 16] = [
        0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53,
        0x65,
    ];
    /// BC19EFC0-5B4D-11CF-A8FD-00805F5C442B
    const VIDEO_MEDIA: [u8; 16] = [
        0xC0, 0xEF, 0x19, 0xBC, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44,
        0x2B,
    ];
    /// F8699E40-5B4D-11CF-A8FD-00805F5C442B
    const AUDIO_MEDIA: [u8; 16] = [
        0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44,
        0x2B,
    ];

    pub(super) fn probe<R: Read + Seek>(src: &mut Src<R>) -> Option<MediaProbe> {
        let len = src.len;
        let head = src.bytes(0, 30)?;
        let size = le64(&head, 16)?.min(1 << 20).min(len);
        let header = src.bytes(0, size)?;
        let count = le32(&header, 24)?;
        let mut at = 30;
        let mut duration_100ns = 0;
        let (mut width, mut height) = (0, 0);
        let mut audio_bitrate = None;
        for _ in 0..count.min(1000) {
            let Some(id) = header.get(at..at + 16) else {
                break;
            };
            let Some(object_size) = le64(&header, at + 16).map(|s| s as usize) else {
                break;
            };
            if object_size < 24 {
                break;
            }
            let body = header
                .get(at + 24..(at + object_size).min(header.len()))
                .unwrap_or(&[]);
            if id == FILE_PROPERTIES {
                let play = le64(body, 40).unwrap_or(0);
                let preroll_ms = le64(body, 56).unwrap_or(0);
                duration_100ns = play.saturating_sub(preroll_ms * 10_000);
            } else if id == STREAM_PROPERTIES {
                let kind = body.get(0..16);
                let specific = body.get(54..).unwrap_or(&[]);
                if kind == Some(&VIDEO_MEDIA[..]) && width == 0 {
                    width = le32(specific, 0).unwrap_or(0);
                    height = le32(specific, 4).unwrap_or(0);
                } else if kind == Some(&AUDIO_MEDIA[..]) && audio_bitrate.is_none() {
                    // WAVEFORMATEX: format, channels, rate, then average bytes per second.
                    let _format = le16(specific, 0);
                    audio_bitrate = le32(specific, 8).map(|b| b.saturating_mul(8));
                }
            }
            at += object_size;
        }
        let bitrate = match (width, audio_bitrate) {
            (0, Some(audio)) if audio > 0 => audio,
            _ => bits_per_second(len, duration_100ns),
        };
        Some(MediaProbe {
            width,
            height,
            duration_100ns,
            bitrate,
        })
    }
}

/// MPEG transport streams (`.ts`, `.m2ts`, `.mts`): the length between the first and the last
/// program clock reference. No picture size: that is in the video stream itself.
mod sps;

mod ts {
    use super::sps::{Codec, picture_size};
    use super::{MediaProbe, Read, Seek, Src, bits_per_second};

    /// How much of the file's start is read for its video's sequence header.
    const HEAD: u64 = 1 << 20;
    /// Most video payload gathered for a sequence header.
    const ES_LIMIT: usize = 512 << 10;

    /// How far from each end clock references are looked for.
    const WINDOW: u64 = 2 << 20;
    /// The clock wraps after 2^33 ticks of 90 kHz (times 300 for 27 MHz).
    const WRAP: u64 = (1 << 33) * 300;

    /// 188 bytes for plain streams, 192 for Blu-ray's (a 4-byte time code before each packet):
    /// the sync byte must repeat at that distance.
    pub(super) fn packet_size<R: Read + Seek>(src: &mut Src<R>) -> Option<(u64, u64)> {
        let head = src
            .bytes(0, 192 * 5.min(src.len / 192).max(1))
            .or_else(|| src.bytes(0, 188 * 3))?;
        for (size, offset) in [(188_u64, 0_u64), (192, 4)] {
            let packets = (head.len() as u64 - offset) / size;
            if packets >= 3
                && (0..packets).all(|i| head.get((offset + i * size) as usize) == Some(&0x47))
            {
                return Some((size, offset));
            }
        }
        None
    }

    /// A packet's PID and program clock reference, in 27 MHz ticks.
    fn pcr(packet: &[u8]) -> Option<(u16, u64)> {
        if packet.first() != Some(&0x47) || packet.len() < 12 {
            return None;
        }
        let pid = (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2]);
        let has_adaptation = packet[3] & 0x20 != 0;
        if !has_adaptation || packet[4] < 7 || packet[5] & 0x10 == 0 {
            return None;
        }
        let b = &packet[6..12];
        let base = (u64::from(b[0]) << 25)
            | (u64::from(b[1]) << 17)
            | (u64::from(b[2]) << 9)
            | (u64::from(b[3]) << 1)
            | (u64::from(b[4]) >> 7);
        let ext = (u64::from(b[4] & 1) << 8) | u64::from(b[5]);
        Some((pid, base * 300 + ext))
    }

    fn scan<R: Read + Seek>(
        src: &mut Src<R>,
        from: u64,
        size: u64,
        offset: u64,
    ) -> Vec<(u16, u64)> {
        let n = WINDOW.min(src.len - from);
        let mut buf = vec![0; n as usize];
        let Ok(got) = src.read_at(from, &mut buf) else {
            return Vec::new();
        };
        buf.truncate(got);
        // Find the packet grid within the window.
        let start = (0..size as usize)
            .find(|&s| {
                (0..3).all(|i| buf.get(s + offset as usize + i * size as usize) == Some(&0x47))
            })
            .unwrap_or(0);
        buf[start..]
            .chunks_exact(size as usize)
            .filter_map(|p| pcr(&p[offset as usize..]))
            .collect()
    }

    pub(super) fn probe<R: Read + Seek>(src: &mut Src<R>) -> Option<MediaProbe> {
        let (size, offset) = packet_size(src)?;
        let first = scan(src, 0, size, offset);
        let &(pid, start) = first.first()?;
        let tail_from = src.len.saturating_sub(WINDOW);
        let last = scan(src, tail_from, size, offset);
        let end = last
            .iter()
            .rev()
            .find(|(p, _)| *p == pid)
            .map(|&(_, c)| c)?;
        let ticks = if end >= start {
            end - start
        } else {
            end + WRAP - start
        };
        // 27 MHz ticks to 100 ns units.
        let duration_100ns = ticks * 10 / 27;
        let (width, height) = video_size(src, size, offset).unwrap_or_default();
        Some(MediaProbe {
            width,
            height,
            duration_100ns,
            bitrate: bits_per_second(src.len, duration_100ns),
        })
    }

    /// A packet's PID, whether a payload unit starts in it, and its payload.
    fn payload(packet: &[u8]) -> Option<(u16, bool, &[u8])> {
        if packet.first() != Some(&0x47) || packet.len() < 188 {
            return None;
        }
        let pid = (u16::from(packet[1] & 0x1F) << 8) | u16::from(packet[2]);
        let start = packet[1] & 0x40 != 0;
        let control = (packet[3] >> 4) & 3;
        let from = match control {
            1 => 4,
            3 => 5 + usize::from(packet[4]),
            _ => return None,
        };
        Some((pid, start, packet.get(from..188)?))
    }

    /// A PSI section starting in `payload` (after its pointer field): its table id and body,
    /// cut at its length (less the CRC). Sections longer than the packet are cut there.
    fn section(payload: &[u8]) -> Option<(u8, &[u8])> {
        let section = payload.get(1 + usize::from(*payload.first()?)..)?;
        let len = (usize::from(*section.get(1)? & 0x0F) << 8) | usize::from(*section.get(2)?);
        let end = (3 + len).saturating_sub(4).min(section.len());
        Some((section[0], section.get(..end)?))
    }

    /// The first program's video stream in the file's first megabyte, and the picture size its
    /// first sequence header gives.
    fn video_size<R: Read + Seek>(src: &mut Src<R>, size: u64, offset: u64) -> Option<(u32, u32)> {
        let head = src.bytes(0, HEAD.min(src.len))?;
        let packets = || {
            head.chunks_exact(size as usize)
                .filter_map(|p| payload(p.get(offset as usize..)?))
        };
        // The program association table: the first program's map.
        let pmt = packets()
            .filter(|(pid, start, _)| *pid == 0 && *start)
            .find_map(|(_, _, data)| {
                let (0, body) = section(data)? else {
                    return None;
                };
                body.get(8..)?.as_chunks::<4>().0.iter().find_map(|entry| {
                    let program = u16::from_be_bytes([entry[0], entry[1]]);
                    (program != 0).then(|| (u16::from(entry[2] & 0x1F) << 8) | u16::from(entry[3]))
                })
            })?;
        // Its map: the first video stream the size can be read from.
        let (video, codec) = packets()
            .filter(|(pid, start, _)| *pid == pmt && *start)
            .find_map(|(_, _, data)| {
                let (2, body) = section(data)? else {
                    return None;
                };
                let info = (usize::from(*body.get(10)? & 0x0F) << 8) | usize::from(*body.get(11)?);
                let mut streams = body.get(12 + info..)?;
                while streams.len() >= 5 {
                    let pid = (u16::from(streams[1] & 0x1F) << 8) | u16::from(streams[2]);
                    let es_info = (usize::from(streams[3] & 0x0F) << 8) | usize::from(streams[4]);
                    if let Some(codec) = Codec::of_stream_type(streams[0]) {
                        return Some((pid, codec));
                    }
                    streams = streams.get(5 + es_info..)?;
                }
                None
            })?;
        let mut es = Vec::new();
        for (_, _, data) in packets().filter(|(pid, _, _)| *pid == video) {
            es.extend_from_slice(data);
            if es.len() >= ES_LIMIT {
                break;
            }
        }
        picture_size(codec, &es)
    }
}

/// Audio-only files, through Symphonia's demuxers (headers only, nothing decoded).
mod audio {
    use symphonia::core::codecs::CODEC_TYPE_NULL;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    use super::vorbis::nominal_bitrate as vorbis_nominal_bitrate;
    use super::{MediaProbe, Read, Seek, SeekFrom, bits_per_second};

    /// Symphonia's source: a seekable file of known length.
    struct Source<R> {
        inner: R,
        len: u64,
    }

    impl<R: Read> Read for Source<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl<R: Seek> Seek for Source<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    impl<R: Read + Seek + Send + Sync> symphonia::core::io::MediaSource for Source<R> {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.len)
        }
    }

    pub(super) fn probe<R: Read + Seek + Send + Sync + 'static>(
        mut inner: R,
        len: u64,
        extension: Option<&str>,
    ) -> Option<MediaProbe> {
        inner.seek(SeekFrom::Start(0)).ok()?;
        // The tags around the audio, which its bitrate leaves out: ID3v2 at the start, ID3v1 at
        // the end.
        let mut tag_bytes = 0_u64;
        let mut head = [0_u8; 10];
        if inner.read_exact(&mut head).is_ok() && &head[..3] == b"ID3" {
            let size = head[6..10]
                .iter()
                .fold(0_u64, |v, &b| (v << 7) | u64::from(b & 0x7F));
            tag_bytes += 10 + size + if head[5] & 0x10 != 0 { 10 } else { 0 };
        }
        if len >= 128 && inner.seek(SeekFrom::Start(len - 128)).is_ok() {
            let mut tag = [0_u8; 3];
            if inner.read_exact(&mut tag).is_ok() && &tag == b"TAG" {
                tag_bytes += 128;
            }
        }
        inner.seek(SeekFrom::Start(0)).ok()?;
        let nominal = vorbis_nominal_bitrate(&mut inner);
        inner.seek(SeekFrom::Start(0)).ok()?;
        let stream = MediaSourceStream::new(
            Box::new(Source { inner, len }),
            MediaSourceStreamOptions::default(),
        );
        let mut hint = Hint::new();
        if let Some(extension) = extension {
            hint.with_extension(extension);
        }
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                stream,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .ok()?;
        let track = probed
            .format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
        let params = &track.codec_params;
        let rate = params.sample_rate.filter(|&r| r > 0)?;
        let duration_100ns = match (params.n_frames, params.time_base) {
            (Some(frames), Some(base)) if base.denom > 0 => {
                let t = base.calc_time(frames);
                t.seconds * 10_000_000 + (t.frac * 10_000_000.).round() as u64
            }
            (Some(frames), _) => super::to_100ns(frames, u64::from(rate)),
            _ => 0,
        };
        // Uncompressed audio's bitrate is its sample format's.
        let pcm = symphonia::default::get_codecs()
            .get_codec(params.codec)
            .is_some_and(|codec| codec.short_name.starts_with("pcm"));
        let bitrate = match (pcm, params.bits_per_sample, params.channels) {
            _ if nominal > 0 => nominal,
            (true, Some(bits), Some(channels)) => rate
                .saturating_mul(bits)
                .saturating_mul(channels.count() as u32),
            _ => bits_per_second(len.saturating_sub(tag_bytes), duration_100ns),
        };
        Some(MediaProbe {
            duration_100ns,
            bitrate,
            ..MediaProbe::default()
        })
    }
}

/// Ogg Vorbis files say their bitrate in their identification header, as `ffprobe` gives it.
mod vorbis {
    use super::{Read, le32};

    /// The nominal bitrate in the Vorbis identification header the first Ogg page holds; 0 when
    /// the file isn't Ogg Vorbis or doesn't say.
    pub(super) fn nominal_bitrate(source: &mut impl Read) -> u32 {
        let mut page = [0_u8; 27 + 255 + 30];
        let mut got = 0;
        while got < page.len() {
            match source.read(&mut page[got..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => got += n,
            }
        }
        let page = &page[..got];
        if !page.starts_with(b"OggS") || page.len() < 27 {
            return 0;
        }
        let packet = 27 + usize::from(page[26]);
        match page.get(packet..packet + 7) {
            Some(b"\x01vorbis") => {
                // Version, channels, rate, maximum, then nominal bitrate.
                le32(page, packet + 7 + 4 + 1 + 4 + 4)
                    .and_then(|b| i32::try_from(b).ok())
                    .filter(|&b| b > 0)
                    .map_or(0, i32::cast_unsigned)
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn run(bytes: Vec<u8>, extension: &str) -> Option<MediaProbe> {
        let len = bytes.len() as u64;
        probe_source(Cursor::new(bytes), len, Some(extension))
    }

    /// A 188-byte TS packet on `pid`: `pcr` (27 MHz) in an adaptation field, then `payload`,
    /// padded with stuffing.
    fn ts_packet(pid: u16, start: bool, pcr: Option<u64>, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![
            0x47,
            (u8::from(start) << 6) | (pid >> 8) as u8,
            pid as u8,
            0x30,
        ];
        let room = 184 - payload.len();
        let mut field = vec![0_u8; room - 1];
        let mut stuffing = 1;
        if let (Some(pcr), true) = (pcr, room >= 8) {
            stuffing = 7;
            let (base, ext) = (pcr / 300, pcr % 300);
            field[0] = 0x10;
            field[1..7].copy_from_slice(&[
                (base >> 25) as u8,
                (base >> 17) as u8,
                (base >> 9) as u8,
                (base >> 1) as u8,
                ((base & 1) << 7) as u8 | 0x7E | (ext >> 8) as u8,
                ext as u8,
            ]);
        }
        let len = field.len();
        field[stuffing.min(len)..].fill(0xFF);
        p.push((room - 1) as u8);
        p.extend(field);
        p.extend_from_slice(payload);
        p
    }

    #[test]
    fn ts_gives_its_video_size_from_the_sps() {
        // PAT: program 1 on PID 0x100. PMT: an H.264 stream on PID 0x101. CRCs aren't checked.
        let pat = [
            0, 0x00, 0xB0, 13, 0, 1, 0xC1, 0, 0, 0, 1, 0xE1, 0x00, 0, 0, 0, 0,
        ];
        let pmt = [
            0, 0x02, 0xB0, 18, 0, 1, 0xC1, 0, 0, 0xE1, 0x01, 0xF0, 0, 0x1B, 0xE1, 0x01, 0xF0, 0, 0,
            0, 0, 0,
        ];
        let mut sps = vec![0, 0, 1, 0xE0, 0, 0, 0x80, 0, 0, 0, 0, 0, 1];
        let hex = "6764001facd9405005bb011000000300100000030320f1831960";
        sps.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
        let mut ts = ts_packet(0, true, None, &pat);
        ts.extend(ts_packet(0x100, true, None, &pmt));
        ts.extend(ts_packet(0x101, true, Some(0), &sps));
        ts.extend(ts_packet(0x101, false, Some(27_000_000), &[]));
        let probe = run(ts, "ts").unwrap();
        assert_eq!((probe.width, probe.height), (1280, 720));
        assert_eq!(probe.duration_100ns, 10_000_000);
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(body);
        b
    }

    fn full(version: u8, rest: &[u8]) -> Vec<u8> {
        let mut b = vec![version, 0, 0, 0];
        b.extend_from_slice(rest);
        b
    }

    fn mvhd(scale: u32, duration: u32) -> Vec<u8> {
        let mut body = vec![0; 8];
        body.extend_from_slice(&scale.to_be_bytes());
        body.extend_from_slice(&duration.to_be_bytes());
        body.resize(96, 0);
        mp4_box(b"mvhd", &full(0, &body))
    }

    fn trak(handler: &[u8; 4], entry: Vec<u8>, stsz: Vec<u8>) -> Vec<u8> {
        let mut hdlr = vec![0; 4];
        hdlr.extend_from_slice(handler);
        hdlr.resize(20, 0);
        let mut descriptions = 1_u32.to_be_bytes().to_vec();
        descriptions.extend(entry);
        let stbl = [
            mp4_box(b"stsd", &full(0, &descriptions)),
            mp4_box(b"stsz", &full(0, &stsz)),
        ]
        .concat();
        let minf = mp4_box(b"minf", &mp4_box(b"stbl", &stbl));
        let mdia = mp4_box(b"mdia", &[mp4_box(b"hdlr", &full(0, &hdlr)), minf].concat());
        mp4_box(b"trak", &mdia)
    }

    fn visual_entry(w: u16, h: u16) -> Vec<u8> {
        let mut body = vec![0; 24];
        body.extend_from_slice(&w.to_be_bytes());
        body.extend_from_slice(&h.to_be_bytes());
        body.resize(70, 0);
        mp4_box(b"avc1", &body)
    }

    #[test]
    fn mp4_videos_give_their_coded_size_length_and_total_bitrate() {
        let ftyp = mp4_box(b"ftyp", b"isom\0\0\0\0isom");
        let video = trak(
            b"vide",
            visual_entry(1920, 1080),
            [0, 0, 0, 0, 0, 0, 0, 0].to_vec(),
        );
        let moov = mp4_box(b"moov", &[mvhd(1000, 12_500), video].concat());
        let mdat = mp4_box(b"mdat", &vec![0; 50_000]);
        let file = [ftyp, moov, mdat].concat();
        let len = file.len() as u64;
        let found = run(file, "mp4").unwrap();
        assert_eq!((found.width, found.height), (1920, 1080));
        assert_eq!(found.duration_100ns, 125_000_000);
        assert_eq!(found.bitrate, (len * 8 * 1000 / 12_500) as u32);
    }

    #[test]
    fn m4a_songs_give_their_audio_bitrate_from_the_sample_sizes() {
        let ftyp = mp4_box(b"ftyp", b"M4A \0\0\0\0M4A ");
        let mut stsz = 0_u32.to_be_bytes().to_vec();
        stsz.extend_from_slice(&4_u32.to_be_bytes());
        for _ in 0..4 {
            stsz.extend_from_slice(&10_000_u32.to_be_bytes());
        }
        let audio = trak(b"soun", mp4_box(b"mp4a", &[0; 28]), stsz);
        let moov = mp4_box(b"moov", &[mvhd(44_100, 44_100 * 2), audio].concat());
        // A big cover in the metadata doesn't count toward the bitrate.
        let free = mp4_box(b"free", &vec![0; 300_000]);
        let found = run([ftyp, moov, free].concat(), "m4a").unwrap();
        assert_eq!((found.width, found.height), (0, 0));
        assert_eq!(found.duration_100ns, 20_000_000);
        assert_eq!(found.bitrate, 40_000 * 8 / 2);
    }

    fn element(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut b = id.to_vec();
        // An 8-byte size: the marker 0x01, then 7 bytes.
        b.push(0x01);
        b.extend_from_slice(&(body.len() as u64).to_be_bytes()[1..]);
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn matroska_gives_the_video_size_and_length() {
        let header = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm"));
        let info = element(
            &[0x15, 0x49, 0xA9, 0x66],
            &[
                element(&[0x2A, 0xD7, 0xB1], &1_000_000_u32.to_be_bytes()),
                element(&[0x44, 0x89], &3000.0_f64.to_be_bytes()),
            ]
            .concat(),
        );
        let audio = element(&[0xAE], &element(&[0x83], &[2]));
        let video = element(
            &[0xAE],
            &[
                element(&[0x83], &[1]),
                element(
                    &[0xE0],
                    &[
                        element(&[0xB0], &[0x02, 0x80]),
                        element(&[0xBA], &[0x01, 0xE0]),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        );
        let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &[audio, video].concat());
        // A cluster of unknown size after them.
        let mut cluster = vec![
            0x1F, 0x43, 0xB6, 0x75, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        ];
        cluster.extend(vec![0; 1000]);
        let segment = element(&[0x18, 0x53, 0x80, 0x67], &[info, tracks, cluster].concat());
        let found = run([header, segment].concat(), "webm").unwrap();
        assert_eq!((found.width, found.height), (640, 480));
        assert_eq!(found.duration_100ns, 30_000_000);
        assert!(found.bitrate > 0);
    }

    #[test]
    fn avi_gives_the_size_and_the_video_stream_length() {
        let mut avih = vec![0; 56];
        avih[0..4].copy_from_slice(&40_000_u32.to_le_bytes());
        avih[16..20].copy_from_slice(&250_u32.to_le_bytes());
        avih[32..36].copy_from_slice(&320_u32.to_le_bytes());
        avih[36..40].copy_from_slice(&240_u32.to_le_bytes());
        let mut strh = vec![0; 56];
        strh[0..4].copy_from_slice(b"vids");
        strh[20..24].copy_from_slice(&1_u32.to_le_bytes());
        strh[24..28].copy_from_slice(&25_u32.to_le_bytes());
        strh[32..36].copy_from_slice(&250_u32.to_le_bytes());
        let chunk = |id: &[u8; 4], body: &[u8]| {
            let mut c = id.to_vec();
            c.extend_from_slice(&(body.len() as u32).to_le_bytes());
            c.extend_from_slice(body);
            c
        };
        let stream_list = chunk(b"LIST", &[b"strl".to_vec(), chunk(b"strh", &strh)].concat());
        let hdrl = chunk(
            b"LIST",
            &[b"hdrl".to_vec(), chunk(b"avih", &avih), stream_list].concat(),
        );
        let mut file = b"RIFF\0\0\0\0AVI ".to_vec();
        file.extend(hdrl);
        file.extend(vec![0; 10_000]);
        let found = run(file, "avi").unwrap();
        assert_eq!((found.width, found.height), (320, 240));
        assert_eq!(found.duration_100ns, 100_000_000);
    }

    #[test]
    fn wav_gives_its_length_and_pcm_bitrate() {
        let rate = 8000_u32;
        let data = vec![0_u8; 16_000];
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16_u32.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&1_u16.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&(rate * 2).to_le_bytes());
        file.extend_from_slice(&2_u16.to_le_bytes());
        file.extend_from_slice(&16_u16.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend(data);
        let found = run(file, "wav").unwrap();
        assert_eq!(found.duration_100ns, 10_000_000);
        assert_eq!(found.bitrate, 128_000);
    }

    #[test]
    fn transport_streams_give_the_clock_length() {
        let packet = |pcr_90k: u64| {
            let mut p = vec![0xFF_u8; 188];
            p[0] = 0x47;
            p[1] = 0x01;
            p[2] = 0x00;
            p[3] = 0x20;
            p[4] = 7;
            p[5] = 0x10;
            p[6] = (pcr_90k >> 25) as u8;
            p[7] = (pcr_90k >> 17) as u8;
            p[8] = (pcr_90k >> 9) as u8;
            p[9] = (pcr_90k >> 1) as u8;
            p[10] = ((pcr_90k & 1) << 7) as u8;
            p[11] = 0;
            p
        };
        let mut file = Vec::new();
        for i in 0..20 {
            file.extend(packet(90_000 + i * 9_000));
        }
        // 19 steps of 0.1 s.
        let found = run(file, "ts").unwrap();
        assert_eq!(found.duration_100ns, 19_000_000);
    }

    #[test]
    fn nothing_known_is_none() {
        assert_eq!(run(b"not media at all".to_vec(), "mp4"), None);
        assert_eq!(run(Vec::new(), "mkv"), None);
        // A truncated MP4 header.
        assert_eq!(run(mp4_box(b"ftyp", b"isom")[..10].to_vec(), "mp4"), None);
    }
}
