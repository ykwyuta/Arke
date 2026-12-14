//! Picture sizes from video bitstreams, for containers that don't record them (MPEG-TS): the
//! sequence parameter set of H.264 (ITU-T H.264 7.3.2.1.1) and HEVC (ITU-T H.265 7.3.2.2), and
//! MPEG-1/2 video's sequence header. Nothing is decoded.

/// The video codecs an MPEG-TS program map names (its `stream_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Mpeg2,
    H264,
    Hevc,
}

impl Codec {
    pub(super) fn of_stream_type(stream_type: u8) -> Option<Self> {
        match stream_type {
            0x01 | 0x02 => Some(Self::Mpeg2),
            0x1B => Some(Self::H264),
            0x24 => Some(Self::Hevc),
            _ => None,
        }
    }
}

/// The displayed width and height of the first sequence header in `es`, an elementary stream (or
/// TS payloads, which hold it), if one is whole in it.
pub(super) fn picture_size(codec: Codec, es: &[u8]) -> Option<(u32, u32)> {
    start_codes(es)
        .find_map(|unit| match codec {
            Codec::Mpeg2 => (unit.first() == Some(&0xB3) && unit.len() >= 4).then(|| {
                let w = (u32::from(unit[1]) << 4) | u32::from(unit[2] >> 4);
                let h = (u32::from(unit[2] & 0x0F) << 8) | u32::from(unit[3]);
                (w, h)
            }),
            Codec::H264 => (unit.first().map(|b| b & 0x1F) == Some(7))
                .then(|| h264(&unescape(&unit[1..])))
                .flatten(),
            Codec::Hevc => (unit.first().map(|b| (b >> 1) & 0x3F) == Some(33) && unit.len() > 2)
                .then(|| hevc(&unescape(&unit[2..])))
                .flatten(),
        })
        .filter(|&(w, h)| w > 0 && h > 0)
}

/// What follows each `00 00 01` start code in `es`, up to the next one or the end.
fn start_codes(es: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = es
        .windows(3)
        .enumerate()
        .filter(|(_, w)| *w == [0, 0, 1])
        .map(|(i, _)| i + 3)
        .collect();
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&s| s - 3)
        .chain([es.len()])
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .map(move |(s, e)| &es[s..e.max(s)])
}

/// A NAL unit's payload without its emulation prevention bytes (`00 00 03` → `00 00`).
fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// A big-endian bit reader with Exp-Golomb codes; reading past the end fails.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some((v << 1) | self.bit()?))
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.at += n;
        (self.at <= self.data.len() * 8).then_some(())
    }

    /// `ue(v)`; values past 32 bits fail.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1_u64 << zeros) - 1 + u64::from(self.bits(zeros)?)) as u32)
    }

    /// `se(v)`, only skipped here.
    fn se(&mut self) -> Option<()> {
        self.ue().map(drop)
    }
}

/// An H.264 SPS (after the NAL header byte): its cropped picture size.
fn h264(rbsp: &[u8]) -> Option<(u32, u32)> {
    let mut r = Bits { data: rbsp, at: 0 };
    let profile = r.bits(8)?;
    r.skip(16)?; // constraint flags, level
    r.ue()?; // seq_parameter_set_id
    let mut chroma_format = 1;
    let mut separate_planes = false;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format = r.ue()?;
        if chroma_format == 3 {
            separate_planes = r.bit()? == 1;
        }
        r.ue()?; // bit_depth_luma_minus8
        r.ue()?; // bit_depth_chroma_minus8
        r.skip(1)?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? == 1 {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for i in 0..lists {
                if r.bit()? == 1 {
                    scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    r.ue()?; // log2_max_frame_num_minus4
    match r.ue()? {
        0 => {
            r.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.skip(1)?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()?.min(255) {
                r.se()?;
            }
        }
        _ => {}
    }
    r.ue()?; // max_num_ref_frames
    r.skip(1)?; // gaps_in_frame_num_value_allowed_flag
    let width_mbs = r.ue()?.checked_add(1)?;
    let height_units = r.ue()?.checked_add(1)?;
    let frame_mbs_only = r.bit()?;
    if frame_mbs_only == 0 {
        r.skip(1)?; // mb_adaptive_frame_field_flag
    }
    r.skip(1)?; // direct_8x8_inference_flag
    let fields = 2 - frame_mbs_only;
    let width = width_mbs.checked_mul(16)?;
    let height = height_units.checked_mul(16 * fields)?;
    if r.bit()? == 0 {
        return Some((width, height));
    }
    let (left, right, top, bottom) = (r.ue()?, r.ue()?, r.ue()?, r.ue()?);
    let (unit_x, unit_y) = if chroma_format == 0 || separate_planes {
        (1, fields)
    } else {
        let sub_height = if chroma_format == 1 { 2 } else { 1 };
        (if chroma_format == 3 { 1 } else { 2 }, sub_height * fields)
    };
    Some((
        width.checked_sub(unit_x * left.checked_add(right)?)?,
        height.checked_sub(unit_y * top.checked_add(bottom)?)?,
    ))
}

/// Skips an H.264 `scaling_list` of `size` entries.
fn scaling_list(r: &mut Bits, size: usize) -> Option<()> {
    let (mut last, mut next) = (8_i64, 8_i64);
    for _ in 0..size {
        if next != 0 {
            let code = i64::from(r.ue()?);
            let delta = if code % 2 == 1 {
                (code + 1) / 2
            } else {
                -code / 2
            };
            next = (last + delta + 256) % 256;
        }
        last = if next == 0 { last } else { next };
    }
    Some(())
}

/// An HEVC SPS (after the two NAL header bytes): its picture size inside the conformance window.
fn hevc(rbsp: &[u8]) -> Option<(u32, u32)> {
    let mut r = Bits { data: rbsp, at: 0 };
    r.skip(4)?; // sps_video_parameter_set_id
    let sub_layers = r.bits(3)?;
    r.skip(1)?; // sps_temporal_id_nesting_flag
    // profile_tier_level: the general profile (88 bits) and level (8).
    r.skip(96)?;
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((r.bit()?, r.bit()?));
    }
    if sub_layers > 0 {
        r.skip(2 * (8 - sub_layers as usize))?;
    }
    for (profile, level) in present {
        r.skip(88 * profile as usize + 8 * level as usize)?;
    }
    r.ue()?; // sps_seq_parameter_set_id
    let chroma_format = r.ue()?;
    let mut separate_planes = false;
    if chroma_format == 3 {
        separate_planes = r.bit()? == 1;
    }
    let width = r.ue()?;
    let height = r.ue()?;
    if r.bit()? == 0 {
        return Some((width, height));
    }
    let (left, right, top, bottom) = (r.ue()?, r.ue()?, r.ue()?, r.ue()?);
    let (sub_width, sub_height) = match chroma_format {
        _ if separate_planes => (1, 1),
        1 => (2, 2),
        2 => (2, 1),
        _ => (1, 1),
    };
    Some((
        width.checked_sub(sub_width * left.checked_add(right)?)?,
        height.checked_sub(sub_height * top.checked_add(bottom)?)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NAL unit as an elementary stream has it: after a start code.
    fn es(hex: &str) -> Vec<u8> {
        let mut es = vec![0, 0, 0, 1];
        es.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
        es
    }

    // The SPS of files x264, x265 and FFmpeg's MPEG-2 encoder made; the sizes are ffprobe's.

    #[test]
    fn h264_interlaced() {
        let sps = es("6764001eacd940b424d8088000000300800000190f8a14cb");
        assert_eq!(picture_size(Codec::H264, &sps), Some((720, 576)));
    }

    #[test]
    fn h264_cropped_with_scaling_matrices() {
        let sps = es("6764001facd9405005bb011000000300100000030320f1831960");
        assert_eq!(picture_size(Codec::H264, &sps), Some((1280, 720)));
    }

    #[test]
    fn h264_444_cropped_to_an_odd_size() {
        let sps = es("67f4001e919b281485fc7cf808800000030080000019078b16cb");
        assert_eq!(picture_size(Codec::H264, &sps), Some((642, 362)));
    }

    #[test]
    fn hevc_conformance_window() {
        let sps = es(concat!(
            "42010101600000030090000003000003003ca00a880c1c9265959a4932bc05a020",
            "00000300200000030321"
        ));
        assert_eq!(picture_size(Codec::Hevc, &sps), Some((330, 186)));
    }

    #[test]
    fn mpeg2_sequence_header() {
        assert_eq!(
            picture_size(Codec::Mpeg2, &[0, 0, 1, 0xB3, 0x2D, 0x01, 0xE0, 0x24]),
            Some((720, 480))
        );
    }

    #[test]
    fn cut_or_wrong_units_give_nothing() {
        let sps = es("6764001eacd940b424d8088000000300800000190f8a14cb");
        assert_eq!(picture_size(Codec::H264, &sps[..10]), None);
        assert_eq!(picture_size(Codec::Hevc, &sps), None);
        assert_eq!(picture_size(Codec::H264, &[0, 0, 1]), None);
        assert_eq!(picture_size(Codec::H264, &[]), None);
    }

    #[test]
    fn emulation_prevention_bytes_go() {
        assert_eq!(
            unescape(&[1, 0, 0, 3, 1, 0, 0, 3, 0, 3]),
            [1, 0, 0, 1, 0, 0, 0, 3]
        );
    }
}
