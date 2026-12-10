//! The extended Golay (24, 12) code of MIL-STD-188-141B A.5.2.2.2: twelve
//! data bits and twelve check bits, any three bit errors corrected and four
//! detected. A code word is `data << 12 | check`, data first as sent.

use std::sync::OnceLock;

/// The parity part P of the generator matrix (figure A-6), one row per data
/// bit from W1 (the MSB) to W12.
const P: [u16; 12] = [
    0b101_011_100_011,
    0b111_110_010_010,
    0b110_100_101_011,
    0b110_001_110_110,
    0b110_011_011_001,
    0b011_001_101_101,
    0b001_100_110_111,
    0b101_101_111_000,
    0b010_110_111_100,
    0b001_011_011_110,
    0b101_110_001_101,
    0b010_111_000_111,
];

/// The twelve check bits of `data` (its low twelve bits).
pub fn check_bits(data: u16) -> u16 {
    (0..12)
        .filter(|i| data >> (11 - i) & 1 == 1)
        .fold(0, |c, i| c ^ P[i])
}

/// The 24-bit code word of `data` (its low twelve bits).
pub fn encode(data: u16) -> u32 {
    let data = data & 0xFFF;
    (u32::from(data) << 12) | u32::from(check_bits(data))
}

/// Error patterns of up to three bits by their syndrome; 0 = none known
/// (four or more errors).
fn syndromes() -> &'static [u32; 4096] {
    static TABLE: OnceLock<Box<[u32; 4096]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = Box::new([0u32; 4096]);
        let mut put = |e: u32| {
            let s = syndrome(e);
            t[s as usize] = e;
        };
        for a in 0..24 {
            put(1 << a);
            for b in a + 1..24 {
                put(1 << a | 1 << b);
                for c in b + 1..24 {
                    put(1 << a | 1 << b | 1 << c);
                }
            }
        }
        t
    })
}

/// The syndrome of a received word: its check bits against those of its
/// data bits.
fn syndrome(code: u32) -> u16 {
    let data = (code >> 12) as u16 & 0xFFF;
    (code as u16 & 0xFFF) ^ check_bits(data)
}

/// The data of a received 24-bit word and the bits corrected (0 to 3), or
/// `None` when the errors are too many to correct.
pub fn decode(code: u32) -> Option<(u16, u8)> {
    let code = code & 0xFF_FFFF;
    let s = syndrome(code);
    if s == 0 {
        return Some(((code >> 12) as u16, 0));
    }
    let e = syndromes()[s as usize];
    if e == 0 {
        return None;
    }
    let fixed = code ^ e;
    Some(((fixed >> 12) as u16, e.count_ones() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standards_example_encodes() {
        // Figure A-8: bits 1, 2, 4, 8, 10 and 12 set sum rows 1, 2, 4, 8,
        // 10 and 12 of G.
        assert_eq!(check_bits(0b110_100_010_101), 0b010_101_100_110);
        assert_eq!(encode(0b100_000_000_000) & 0xFFF, u32::from(P[0]));
        assert_eq!(encode(1) & 0xFFF, u32::from(P[11]));
    }

    #[test]
    fn code_words_are_eight_bits_apart() {
        let min = (1..4096u16).map(|d| encode(d).count_ones()).min().unwrap();
        assert_eq!(min, 8, "the extended Golay code's distance");
    }

    #[test]
    fn up_to_three_errors_are_corrected_and_four_detected() {
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for _ in 0..2000 {
            let data = (next() & 0xFFF) as u16;
            let code = encode(data);
            assert_eq!(decode(code), Some((data, 0)));
            let mut bits: Vec<u32> = Vec::new();
            while bits.len() < 4 {
                let b = next() % 24;
                if !bits.contains(&b) {
                    bits.push(b);
                }
            }
            for n in 1..=3 {
                let e = bits[..n].iter().fold(0, |e, b| e | 1 << b);
                assert_eq!(decode(code ^ e), Some((data, n as u8)), "{n} errors");
            }
            let e4 = bits.iter().fold(0, |e, b| e | 1 << b);
            assert_eq!(decode(code ^ e4), None, "four errors are detected");
        }
    }
}
