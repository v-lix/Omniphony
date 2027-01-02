//! The checksum that closes a file the engine keeps for later sessions: a
//! finished HRIR grid ([`super::grid_cache`]) and a prepared room
//! ([`super::brir::prepare_room`]).
//!
//! Such a file is played from the first block of a session, and its taps are
//! read as they were written: a value a damaged disk changed would reach the
//! headphones at whatever level it took - a flipped exponent bit turns a tap
//! of 0.01 into one of 10^36. The readers refuse values that are not finite,
//! but a damaged value is as likely finite. So the writer closes the file
//! with the checksum of every byte before it, and a reader that finds
//! another refuses the file, which is then made again from its source.
//!
//! The checksum is 64-bit FNV-1a over the bytes as little-endian 64-bit
//! words, the last partial word zero-padded, then their length: the same on
//! every build and platform, a fraction of the file's read time (about a
//! millisecond per MB on a small ARM board), and certain to change with any
//! one damaged word, since each step is a bijection of the running value. It
//! guards against damage, not forgery.

/// Bytes the checksum adds to a file.
pub const BYTES: usize = 8;

/// Close `bytes` with their checksum.
pub fn seal(bytes: &mut Vec<u8>) {
    let sum = of(bytes);
    bytes.extend_from_slice(&sum.to_le_bytes());
}

/// What [`seal`] closed: `bytes` without the checksum, when it matches what
/// is before it; `None` when it does not, or when there is none.
pub fn open(bytes: &[u8]) -> Option<&[u8]> {
    let (body, sum) = bytes.split_at_checked(bytes.len().checked_sub(BYTES)?)?;
    (of(body).to_le_bytes() == sum).then_some(body)
}

/// The checksum of `bytes` (see the module doc).
fn of(bytes: &[u8]) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let (words, tail) = bytes.as_chunks::<8>();
    let mut last = [0u8; 8];
    last[..tail.len()].copy_from_slice(tail);
    words
        .iter()
        .copied()
        .chain((!tail.is_empty()).then_some(last))
        .map(u64::from_le_bytes)
        .chain(std::iter::once(bytes.len() as u64))
        .fold(BASIS, |h, w| (h ^ w).wrapping_mul(PRIME))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is sealed opens to itself, at every length around a word.
    #[test]
    fn a_sealed_file_opens_to_what_was_sealed() {
        for n in 0..20 {
            let body: Vec<u8> = (0..n as u8).map(|b| b.wrapping_mul(37)).collect();
            let mut file = body.clone();
            seal(&mut file);
            assert_eq!(file.len(), n + BYTES);
            assert_eq!(open(&file), Some(body.as_slice()), "{n} bytes");
        }
    }

    /// Any one damaged byte, a byte cut or added, a zero tail or no tail at
    /// all: refused.
    #[test]
    fn a_damaged_file_does_not_open() {
        let mut file: Vec<u8> = (0..=255u8).cycle().take(1001).collect();
        seal(&mut file);
        for i in 0..file.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut damaged = file.clone();
                damaged[i] ^= flip;
                assert_eq!(open(&damaged), None, "byte {i} ^ {flip:#x}");
            }
        }
        assert_eq!(open(&file[..file.len() - 1]), None, "cut");
        assert_eq!(open(&file[1..]), None, "cut at the front");
        let mut longer = file.clone();
        longer.push(0);
        assert_eq!(open(&longer), None, "a byte added");
        let mut zeroed = file.clone();
        let n = zeroed.len();
        zeroed[n - BYTES..].fill(0);
        assert_eq!(open(&zeroed), None, "no checksum");
        assert_eq!(open(&file[..BYTES - 1]), None, "shorter than a checksum");
    }

    /// Trailing zeros are part of what is summed: a body and the same body
    /// with zeros after it differ.
    #[test]
    fn trailing_zeros_change_the_checksum() {
        assert_ne!(of(&[1, 2, 3]), of(&[1, 2, 3, 0]));
        assert_ne!(of(&[]), of(&[0; 8]));
    }

    /// The same on every build: pinned.
    #[test]
    fn the_checksum_is_pinned() {
        assert_eq!(of(b""), 0xaf63_bd4c_8601_b7df);
        assert_eq!(of(b"OMNIGRID"), 0xa9d3_263b_e919_9f62);
        assert_eq!(of(b"OMNIROOM\x03"), 0x8b08_687e_169e_158a);
    }
}
