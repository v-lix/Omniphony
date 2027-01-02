//! The `OPCM` stream header: what the host declares before it sends PCM.
//!
//! A WAV header cannot say which speaker a channel belongs to without going
//! through `WAVE_FORMAT_EXTENSIBLE`'s `dwChannelMask`, and a mask is a lossy
//! round trip: its bit order is the interleave order, so the host has to sort
//! its own layout into mask order and the bridge has to translate every bit
//! back into a label. Positions with no mask bit (and `TOP_BACK_CENTER`, which
//! has no [`RChannelLabel`]) cannot survive it at all.
//!
//! So this header carries the labels themselves, one byte each, in the order
//! the samples are interleaved. There is nothing to translate and nothing to
//! sort: what the host decoded is what the renderer places.
//!
//! ```text
//! offset  size  field
//! 0       4     magic "OPCM"
//! 4       2     version, currently 1                        (u16 LE)
//! 6       2     channel count N, 1..=MAX_CHANNELS           (u16 LE)
//! 8       4     sample rate in Hz, within SAMPLE_RATES      (u32 LE)
//! 12      1     sample encoding, see `SampleFormat`
//! 13      1     reserved, must be zero
//! 14      N     one RChannelLabel per channel, interleave order
//! ```
//!
//! Total header length is `14 + N`. No length field follows: the stream runs
//! until the host resets the bridge, which returns it here to await a fresh
//! header. That is the whole of the framing — a host that has to describe a new
//! format resets and sends another header.
//!
//! # The sample rate is the host's promise, not this bridge's check
//!
//! The rate field must equal the rate the session was opened at. The
//! renderer's DSP follows the rate of the frames it is given
//! (`render::follow_stream_rate`), but `orender_process` timestamps its output
//! by dividing the running sample position by `Engine::sample_rate()`, the
//! session's rate rather than the frame's, and the host plays what comes back
//! at the rate it opened its output at. A header declaring a different rate
//! would therefore be timed, and played, at the wrong speed.
//!
//! This bridge is not given the session rate, so it refuses a header rate no
//! PCM has and otherwise trusts it. The host must open the renderer at the
//! rate it sends. `input_codec` configuration selects the original source's
//! placement family; it does not change this sample-rate contract.
//!
//! Changing rate mid-stream is not supported by any amount of resetting:
//! `Engine::reset` rebuilds the segment state, not the session's rate.

use bridge_api::{RChannelLabel, RProbe};

/// Full-scale magnitude of the renderer's 24-bit-in-`i32` PCM convention.
/// `orender_engine::render::fill_pcm_f32_drc` divides decoded PCM by this same
/// constant, 2^23, to obtain `f32`, so this is what `1.0` has to become.
const PCM_FULL_SCALE: f32 = bridge_api::I32_PCM_FULL_SCALE as f32;

/// Bytes before the label array.
pub(crate) const FIXED_HEADER_LEN: usize = 14;

/// Magic identifying an `OPCM` stream.
pub(crate) const MAGIC: &[u8; 4] = b"OPCM";

/// The only header version this bridge understands.
pub(crate) const VERSION: u16 = 1;

/// Upper bound on the declared channel count. Well above any layout the
/// renderer places, and low enough that a corrupt header cannot make the
/// header parser wait for a payload that will never arrive.
pub(crate) const MAX_CHANNELS: u16 = 64;

/// The sample rates a header may declare, Hz: every rate PCM comes in, and
/// none so high that a corrupt header has the renderer, which follows it, run
/// out of memory on its filters.
pub(crate) const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 1_000..=768_000;

/// How the host encoded its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampleFormat {
    /// Signed 24-bit scaled into an `i32`, which is the renderer's own
    /// convention: the bridge passes these straight through.
    I32Scaled24 = 0,
    /// 32-bit float, nominally -1.0..=1.0. What lies past that is kept rather
    /// than clipped; see `decode_sample`.
    F32 = 1,
}

impl SampleFormat {
    fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(SampleFormat::I32Scaled24),
            1 => Some(SampleFormat::F32),
            _ => None,
        }
    }

    /// Bytes occupied by one sample. Both encodings are four.
    pub(crate) fn bytes_per_sample(self) -> usize {
        4
    }

    /// Convert one little-endian sample to the renderer's 24-bit-scaled `i32`.
    #[inline]
    pub(crate) fn decode_sample(self, bytes: &[u8]) -> i32 {
        let raw = [bytes[0], bytes[1], bytes[2], bytes[3]];
        match self {
            // Already in the renderer's convention.
            SampleFormat::I32Scaled24 => i32::from_le_bytes(raw),
            // Scaled, and not clamped. Unity sits at 2^23 inside an `i32`, which
            // leaves eight bits above full scale, and `fill_pcm_f32_drc` divides
            // back without a clamp of its own - so a decoder's overshoot, which a
            // lossy decode of a loud master produces routinely, reaches the
            // level the host sets and the render behind it intact. Clipped here
            // it would be distorted ahead of a level that usually attenuates.
            // Past that headroom the cast saturates rather than wrapping; an
            // infinity, or what is no number at all, is silence.
            SampleFormat::F32 => {
                let v = f32::from_le_bytes(raw);
                if !v.is_finite() {
                    0
                } else {
                    (v * PCM_FULL_SCALE).round() as i32
                }
            }
        }
    }
}

/// Stream geometry parsed from an `OPCM` header.
#[derive(Debug, Clone)]
pub(crate) struct PcmFormat {
    pub(crate) channels: u16,
    pub(crate) sample_rate: u32,
    pub(crate) sample_format: SampleFormat,
    pub(crate) labels: Vec<RChannelLabel>,
}

impl PcmFormat {
    /// Bytes occupied by one interleaved sample-frame (all channels).
    pub(crate) fn bytes_per_frame(&self) -> usize {
        self.sample_format.bytes_per_sample() * self.channels as usize
    }
}

/// Outcome of a header-parse attempt over the accumulated buffer.
pub(crate) enum HeaderParse {
    /// Not enough bytes buffered yet.
    NeedMore,
    /// Header parsed; PCM begins at `consumed`.
    Found { format: PcmFormat, consumed: usize },
    /// The buffer does not begin with a header this bridge can use.
    Invalid(&'static str),
}

/// Map one header byte to a channel label.
///
/// Only the fixed speaker positions are accepted. `Object` (24) and `Unknown`
/// (255) are both refused, for the same reason: the renderer has nowhere to put
/// them. `orender_engine::virtual_bed` gives neither a pose nor a direct route,
/// so their audio would not be placed badly but left out without a word, and a
/// bed of nothing else would render as silence. Refusing the header instead
/// sends the stream back to the host's ordinary decoder, where every channel is
/// at least audible.
fn label_from_byte(b: u8) -> Option<RChannelLabel> {
    use RChannelLabel::*;
    Some(match b {
        0 => L,
        1 => R,
        2 => C,
        3 => LFE,
        4 => Ls,
        5 => Rs,
        6 => Tfl,
        7 => Tfr,
        8 => Tsl,
        9 => Tsr,
        10 => Tbl,
        11 => Tbr,
        12 => Lsc,
        13 => Rsc,
        14 => Lb,
        15 => Rb,
        16 => Cb,
        17 => Tc,
        18 => Lsd,
        19 => Rsd,
        20 => Lw,
        21 => Rw,
        22 => Tfc,
        23 => LFE2,
        25 => Lh,
        26 => Rh,
        27 => Ch,
        28 => Lhs,
        29 => Rhs,
        _ => return None,
    })
}

fn read_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// Attempt to parse an `OPCM` header from the front of `buf`.
pub(crate) fn parse_header(buf: &[u8]) -> HeaderParse {
    if buf.len() < FIXED_HEADER_LEN {
        // Only reject early on bytes we already have: a header arriving one
        // byte at a time must not be judged on its first byte alone.
        let known = buf.len().min(MAGIC.len());
        if buf[..known] != MAGIC[..known] {
            return HeaderParse::Invalid("missing OPCM magic");
        }
        return HeaderParse::NeedMore;
    }
    if &buf[0..4] != MAGIC {
        return HeaderParse::Invalid("missing OPCM magic");
    }

    let version = read_u16(buf, 4);
    if version != VERSION {
        return HeaderParse::Invalid("unsupported OPCM header version");
    }

    let channels = read_u16(buf, 6);
    if channels == 0 {
        return HeaderParse::Invalid("zero channels");
    }
    if channels > MAX_CHANNELS {
        return HeaderParse::Invalid("channel count above the supported maximum");
    }

    let sample_rate = read_u32(buf, 8);
    if !SAMPLE_RATES.contains(&sample_rate) {
        return HeaderParse::Invalid("sample rate outside 1 to 768 kHz");
    }

    let Some(sample_format) = SampleFormat::from_byte(buf[12]) else {
        return HeaderParse::Invalid("unsupported sample encoding");
    };
    if buf[13] != 0 {
        return HeaderParse::Invalid("reserved header byte is not zero");
    }

    let consumed = FIXED_HEADER_LEN + channels as usize;
    if buf.len() < consumed {
        return HeaderParse::NeedMore;
    }

    let mut labels = Vec::with_capacity(channels as usize);
    for &b in &buf[FIXED_HEADER_LEN..consumed] {
        match label_from_byte(b) {
            Some(label) => labels.push(label),
            None => return HeaderParse::Invalid("unrecognised channel label"),
        }
    }

    HeaderParse::Found {
        format: PcmFormat {
            channels,
            sample_rate,
            sample_format,
            labels,
        },
        consumed,
    }
}

/// Where, if anywhere, an `OPCM` stream starts in `data`, for the root
/// module's `probe`: the earliest offset at which [`parse_header`] does not
/// rule a header out. A whole header there is claimed - the parser's checks
/// (magic, version, channel count, rate, encoding, reserved byte, every label)
/// are this bridge's validation, so what it claims it then decodes. One that
/// `data` ends inside is pending, for the fixed part until the channel count
/// is known and for the labels after.
pub(crate) fn probe_opcm(data: &[u8]) -> RProbe {
    for start in 0..data.len() {
        let rest = &data[start..];
        match parse_header(rest) {
            HeaderParse::Found { .. } => return RProbe::claim(start as u32),
            HeaderParse::NeedMore => {
                let needed = if rest.len() < FIXED_HEADER_LEN {
                    FIXED_HEADER_LEN
                } else {
                    FIXED_HEADER_LEN + read_u16(rest, 6) as usize
                };
                return RProbe::pending(start as u32, needed as u32);
            }
            HeaderParse::Invalid(_) => {}
        }
    }
    RProbe::none(data.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_height_labels_keep_their_wire_values() {
        use RChannelLabel::*;
        let bytes = header(&[25, 26, 27, 28, 29], 48_000, 0);
        let HeaderParse::Found { format, .. } = parse_header(&bytes) else {
            panic!("height-tier header rejected");
        };
        assert_eq!(format.labels, vec![Lh, Rh, Ch, Lhs, Rhs]);
        for label in format.labels {
            assert_eq!(label_from_byte(label as u8), Some(label));
        }
        assert!(label_from_byte(24).is_none());
        assert!(label_from_byte(30).is_none());
        assert!(label_from_byte(255).is_none());
    }

    /// Build a header for `labels`, so tests read as the layout they describe.
    pub(crate) fn header(labels: &[u8], sample_rate: u32, fmt: u8) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&VERSION.to_le_bytes());
        buf.extend_from_slice(&(labels.len() as u16).to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.push(fmt);
        buf.push(0);
        buf.extend_from_slice(labels);
        buf
    }

    #[test]
    fn parses_a_5_1_side_header() {
        use RChannelLabel::*;
        let buf = header(&[0, 1, 2, 3, 4, 5], 48_000, 1);
        match parse_header(&buf) {
            HeaderParse::Found { format, consumed } => {
                assert_eq!(consumed, buf.len());
                assert_eq!(format.channels, 6);
                assert_eq!(format.sample_rate, 48_000);
                assert_eq!(format.sample_format, SampleFormat::F32);
                assert_eq!(format.labels, vec![L, R, C, LFE, Ls, Rs]);
                assert_eq!(format.bytes_per_frame(), 24);
            }
            _ => panic!("expected Found"),
        }
    }

    /// The distinction a WAV channel count cannot express: 5.1 with side
    /// surrounds and 5.1 with back surrounds are both six channels.
    #[test]
    fn side_and_back_5_1_are_distinguishable() {
        use RChannelLabel::*;
        let side = header(&[0, 1, 2, 3, 4, 5], 48_000, 0);
        let back = header(&[0, 1, 2, 3, 14, 15], 48_000, 0);
        let labels = |b: &[u8]| match parse_header(b) {
            HeaderParse::Found { format, .. } => format.labels,
            _ => panic!("expected Found"),
        };
        assert_eq!(labels(&side), vec![L, R, C, LFE, Ls, Rs]);
        assert_eq!(labels(&back), vec![L, R, C, LFE, Lb, Rb]);
        assert_ne!(labels(&side), labels(&back));
    }

    /// Whatever order the host interleaves in is the order the renderer gets.
    /// A WAVE mask would have re-sorted this into ascending bit order.
    #[test]
    fn label_order_is_preserved_verbatim() {
        use RChannelLabel::*;
        // 7.1.4 as FFmpeg lays it out: back pair before side pair.
        let buf = header(&[0, 1, 2, 3, 14, 15, 4, 5, 6, 7, 10, 11], 48_000, 1);
        match parse_header(&buf) {
            HeaderParse::Found { format, .. } => assert_eq!(
                format.labels,
                vec![L, R, C, LFE, Lb, Rb, Ls, Rs, Tfl, Tfr, Tbl, Tbr]
            ),
            _ => panic!("expected Found"),
        }
    }

    #[test]
    fn needs_more_while_the_header_is_incomplete() {
        let buf = header(&[0, 1], 48_000, 1);
        for n in 0..buf.len() {
            assert!(
                matches!(parse_header(&buf[..n]), HeaderParse::NeedMore),
                "a {n}-byte prefix should ask for more, not fail"
            );
        }
        assert!(matches!(parse_header(&buf), HeaderParse::Found { .. }));
    }

    #[test]
    fn rejects_bad_headers() {
        let bad = |b: Vec<u8>| matches!(parse_header(&b), HeaderParse::Invalid(_));

        assert!(bad(b"RIFF____WAVEfmt ".to_vec()), "wrong magic");

        let mut wrong_version = header(&[0, 1], 48_000, 1);
        wrong_version[4] = 2;
        assert!(bad(wrong_version), "version 2");

        assert!(bad(header(&[], 48_000, 1)), "zero channels");
        for rate in [0, 999, 768_001, u32::MAX] {
            assert!(bad(header(&[0, 1], rate, 1)), "{rate} Hz");
        }
        for rate in [1_000, 768_000] {
            assert!(!bad(header(&[0, 1], rate, 1)), "{rate} Hz");
        }
        assert!(bad(header(&[0, 1], 48_000, 7)), "unknown encoding");
        assert!(bad(header(&[0, 24], 48_000, 1)), "Object label");
        assert!(bad(header(&[0, 99], 48_000, 1)), "undefined label");

        let mut reserved_set = header(&[0, 1], 48_000, 1);
        reserved_set[13] = 1;
        assert!(bad(reserved_set), "reserved byte set");

        let mut too_many = header(&[0, 1], 48_000, 1);
        too_many[6..8].copy_from_slice(&(MAX_CHANNELS + 1).to_le_bytes());
        assert!(bad(too_many), "channel count over the maximum");
    }

    #[test]
    fn i32_samples_pass_through_and_f32_is_scaled() {
        assert_eq!(
            SampleFormat::I32Scaled24.decode_sample(&8_388_607i32.to_le_bytes()),
            8_388_607
        );
        assert_eq!(
            SampleFormat::I32Scaled24.decode_sample(&(-1234i32).to_le_bytes()),
            -1234
        );

        assert_eq!(
            SampleFormat::F32.decode_sample(&1.0f32.to_le_bytes()),
            8_388_608
        );
        assert_eq!(
            SampleFormat::F32.decode_sample(&(-1.0f32).to_le_bytes()),
            -8_388_608
        );
        assert_eq!(SampleFormat::F32.decode_sample(&0.0f32.to_le_bytes()), 0);
        // To the nearest step, not towards silence.
        for (steps, nearest) in [(0.6, 1), (0.4, 0), (-0.6, -1), (1000.75, 1001)] {
            let sample: f32 = steps / 8_388_608.0;
            assert_eq!(
                SampleFormat::F32.decode_sample(&sample.to_le_bytes()),
                nearest
            );
        }
        // Past full scale is kept, not clipped: the i32 has the headroom.
        assert_eq!(
            SampleFormat::F32.decode_sample(&2.0f32.to_le_bytes()),
            16_777_216
        );
        assert_eq!(
            SampleFormat::F32.decode_sample(&(-1.5f32).to_le_bytes()),
            -12_582_912
        );
        // Beyond the headroom it saturates instead of wrapping into the
        // opposite sign, and what is not a number at all is silence.
        assert_eq!(
            SampleFormat::F32.decode_sample(&1.0e30f32.to_le_bytes()),
            i32::MAX
        );
        assert_eq!(
            SampleFormat::F32.decode_sample(&(-1.0e30f32).to_le_bytes()),
            i32::MIN
        );
        assert_eq!(SampleFormat::F32.decode_sample(&f32::NAN.to_le_bytes()), 0);
        assert_eq!(
            SampleFormat::F32.decode_sample(&f32::INFINITY.to_le_bytes()),
            0
        );
    }

    #[test]
    fn a_whole_header_is_claimed_where_it_starts() {
        let opcm = header(&[0, 1], 48_000, 1);
        assert_eq!(probe_opcm(&opcm), RProbe::claim(0));
        let mut late = b"\0\0junk".to_vec();
        late.extend_from_slice(&opcm);
        late.extend_from_slice(&[0; 32]);
        assert_eq!(probe_opcm(&late), RProbe::claim(6));
    }

    #[test]
    fn a_header_cut_anywhere_is_pending_never_lost() {
        let opcm = header(&[0, 1, 2, 3, 4, 5], 48_000, 0);
        for cut in 1..opcm.len() {
            let needed = if cut < FIXED_HEADER_LEN {
                FIXED_HEADER_LEN
            } else {
                opcm.len()
            };
            assert_eq!(
                probe_opcm(&opcm[..cut]),
                RProbe::pending(0, needed as u32),
                "cut after {cut} bytes"
            );
        }
    }

    #[test]
    fn what_the_parser_refuses_is_ruled_out() {
        use bridge_api::RProbeVerdict;
        assert_eq!(
            probe_opcm(b"\x0b\x77 an E-AC-3 sync word, then junk").verdict,
            RProbeVerdict::None
        );
        let mut unknown_label = header(&[0, 255], 48_000, 0);
        unknown_label.extend_from_slice(&[0; 8]);
        assert_eq!(probe_opcm(&unknown_label).verdict, RProbeVerdict::None);
        assert_eq!(probe_opcm(&[]), RProbe::none(0));
        // Every byte is ruled out, so the offset is the window's end.
        assert_eq!(probe_opcm(b"junk"), RProbe::none(4));
    }

    #[test]
    fn the_earliest_possible_start_is_the_answer() {
        // A magic cut short after junk is pending where it starts.
        assert_eq!(probe_opcm(b"\0\0junkOP"), RProbe::pending(6, 14));
        // Magic that fails the parser is passed over for a valid header.
        let mut stream = b"OPCMOPCM".to_vec();
        stream.extend_from_slice(&header(&[0, 1], 48_000, 0));
        assert_eq!(probe_opcm(&stream), RProbe::claim(8));
        // Of two candidates the earlier wins, whole or not.
        let mut two = header(&[0, 1], 48_000, 0);
        two.extend_from_slice(b"OP");
        assert_eq!(probe_opcm(&two), RProbe::claim(0));
    }
}
