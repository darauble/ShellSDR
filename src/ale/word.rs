//! The ALE word and its forward error correction (MIL-STD-188-141B
//! A.5.2.2, A.5.2.3): 24 bits, a 3-bit preamble and three 7-bit characters;
//! each 12-bit half Golay coded, the second half's check bits inverted, the
//! two interleaved bit by bit with a 49th stuff bit, and the 49 bits sent
//! three times.

use super::golay;

/// The word types (table A-VIII), by their preamble bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preamble {
    Data = 0,
    Thru = 1,
    To = 2,
    Twas = 3,
    From = 4,
    Tis = 5,
    Cmd = 6,
    Rep = 7,
}

impl Preamble {
    pub fn from_bits(b: u8) -> Preamble {
        match b & 7 {
            0 => Preamble::Data,
            1 => Preamble::Thru,
            2 => Preamble::To,
            3 => Preamble::Twas,
            4 => Preamble::From,
            5 => Preamble::Tis,
            6 => Preamble::Cmd,
            _ => Preamble::Rep,
        }
    }

    /// The name as receivers print it.
    pub fn name(self) -> &'static str {
        match self {
            Preamble::Data => "DATA",
            Preamble::Thru => "THRU",
            Preamble::To => "TO",
            Preamble::Twas => "TWAS",
            Preamble::From => "FROM",
            Preamble::Tis => "TIS",
            Preamble::Cmd => "CMD",
            Preamble::Rep => "REP",
        }
    }
}

/// One ALE word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Word {
    pub preamble: Preamble,
    /// Three 7-bit characters (ASCII), first sent first.
    pub chars: [u8; 3],
}

/// Bits of a word as sent, before the triple redundancy.
pub const WORD_BITS: usize = 49;
/// Bits of a word with its three copies: 49 symbols of 3 bits.
pub const TRIPLE_BITS: usize = 3 * WORD_BITS;

/// Whether `c` is in the Basic 38 subset (figure A-13): addresses.
pub fn is_basic38(c: u8) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'@' || c == b'?'
}

/// Whether `c` is in the Expanded 64 subset (figure A-46): AMD text, the
/// characters 0x20 to 0x5F.
pub fn is_expanded64(c: u8) -> bool {
    (0x20..=0x5F).contains(&c)
}

impl Word {
    pub fn new(preamble: Preamble, chars: [u8; 3]) -> Word {
        Word {
            preamble,
            chars: chars.map(|c| c & 0x7F),
        }
    }

    /// A word from text: three characters (shorter is padded with `pad`).
    pub fn text(preamble: Preamble, s: &str, pad: u8) -> Word {
        let mut chars = [pad; 3];
        for (slot, b) in chars.iter_mut().zip(s.bytes()) {
            *slot = b;
        }
        Word::new(preamble, chars)
    }

    /// W1 (the MSB) to W24.
    pub fn bits(&self) -> u32 {
        let [a, b, c] = self.chars;
        (self.preamble as u32) << 21
            | u32::from(a & 0x7F) << 14
            | u32::from(b & 0x7F) << 7
            | u32::from(c & 0x7F)
    }

    pub fn from_bits(w: u32) -> Word {
        Word {
            preamble: Preamble::from_bits((w >> 21) as u8),
            chars: [
                (w >> 14) as u8 & 0x7F,
                (w >> 7) as u8 & 0x7F,
                w as u8 & 0x7F,
            ],
        }
    }

    /// The characters as text.
    pub fn chars_text(&self) -> String {
        self.chars.iter().map(|&c| c as char).collect()
    }

    /// The 49 bits sent for the word (A1, B1, A2, B2, ..., A24, B24, S49).
    pub fn fec_bits(&self) -> [u8; WORD_BITS] {
        let w = self.bits();
        let a = golay::encode((w >> 12) as u16);
        let b = golay::encode(w as u16 & 0xFFF) ^ 0xFFF;
        let mut out = [0u8; WORD_BITS];
        for k in 0..24 {
            out[2 * k] = (a >> (23 - k) & 1) as u8;
            out[2 * k + 1] = (b >> (23 - k) & 1) as u8;
        }
        out
    }
}

/// What the FEC made of 48 received (majority) bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    pub word: Word,
    /// Bits the Golay decoder corrected in the worse half (0 to 3).
    pub corrected: u8,
}

/// Deinterleave and Golay decode the first 48 bits of a majority word;
/// `None` when either half has more errors than the code corrects.
pub fn decode_fec(bits: &[u8]) -> Option<Decoded> {
    let (mut a, mut b) = (0u32, 0u32);
    for k in 0..24 {
        a = a << 1 | u32::from(bits[2 * k] & 1);
        b = b << 1 | u32::from(bits[2 * k + 1] & 1);
    }
    let (wa, ea) = golay::decode(a)?;
    let (wb, eb) = golay::decode(b ^ 0xFFF)?;
    Some(Decoded {
        word: Word::from_bits(u32::from(wa) << 12 | u32::from(wb)),
        corrected: ea.max(eb),
    })
}

/// The 2-of-3 vote over three copies of a word (`bits` holds 147 bits, the
/// copies one after another): the 48 majority bits and the unanimous votes.
pub fn majority(bits: &[u8]) -> ([u8; 48], u8) {
    let mut out = [0u8; 48];
    let mut unanimous = 0u8;
    for (i, o) in out.iter_mut().enumerate() {
        let s = bits[i] + bits[i + WORD_BITS] + bits[i + 2 * WORD_BITS];
        *o = u8::from(s >= 2);
        if s == 0 || s == 3 {
            unanimous += 1;
        }
    }
    (out, unanimous)
}

/// The words of an address after its first preamble: the first three
/// characters with `first`, the rest in DATA and REP words alternately,
/// the last stuffed with `@` (A.5.2.4.3). Up to 15 characters.
pub fn address_words(first: Preamble, address: &str) -> Vec<Word> {
    let bytes: Vec<u8> = address.bytes().take(15).collect();
    let mut out = Vec::new();
    for (i, part) in bytes.chunks(3).enumerate() {
        let p = match i {
            0 => first,
            i if i % 2 == 1 => Preamble::Data,
            _ => Preamble::Rep,
        };
        let s = std::str::from_utf8(part).unwrap_or("@@@");
        out.push(Word::text(p, s, b'@'));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_survives_the_fec_and_three_bit_errors_a_half() {
        let w = Word::text(Preamble::Twas, "K1A", b'@');
        let mut sent = w.fec_bits().to_vec();
        assert_eq!(sent[48], 0, "the stuff bit is 0");
        assert_eq!(decode_fec(&sent).map(|d| d.word), Some(w));
        // A bits are the even ones, B the odd ones: three errors in each.
        for i in [0, 10, 40, 1, 21, 47] {
            sent[i] ^= 1;
        }
        let d = decode_fec(&sent).expect("corrected");
        assert_eq!((d.word, d.corrected), (w, 3));
    }

    #[test]
    fn the_second_halfs_check_bits_go_inverted() {
        // An all-zero word: A is all zeros, B's twelve check bits are ones.
        let bits = Word::from_bits(0).fec_bits();
        let b: Vec<u8> = (0..24).map(|k| bits[2 * k + 1]).collect();
        assert!(b[..12].iter().all(|&x| x == 0));
        assert!(b[12..].iter().all(|&x| x == 1));
        assert!((0..24).all(|k| bits[2 * k] == 0));
    }

    #[test]
    fn the_vote_takes_two_of_three() {
        let w = Word::text(Preamble::To, "ABC", b'@');
        let one = w.fec_bits();
        let mut three: Vec<u8> = [one, one, one].concat();
        three[5] ^= 1; // first copy
        three[WORD_BITS + 7] ^= 1; // second copy
        let (m, unanimous) = majority(&three);
        assert_eq!(decode_fec(&m).map(|d| (d.word, d.corrected)), Some((w, 0)));
        assert_eq!(unanimous, 46);
    }

    #[test]
    fn addresses_split_into_to_data_rep_and_stuff() {
        let w = address_words(Preamble::To, "MIAMI");
        assert_eq!(w.len(), 2);
        assert_eq!(
            (w[0].preamble, w[0].chars_text().as_str()),
            (Preamble::To, "MIA")
        );
        assert_eq!(
            (w[1].preamble, w[1].chars_text().as_str()),
            (Preamble::Data, "MI@")
        );
        let long = address_words(Preamble::Tis, "ABCDEFGHIJKLMNOPQ");
        let kinds: Vec<_> = long.iter().map(|w| w.preamble).collect();
        assert_eq!(
            kinds,
            [
                Preamble::Tis,
                Preamble::Data,
                Preamble::Rep,
                Preamble::Data,
                Preamble::Rep
            ]
        );
    }

    #[test]
    fn character_sets() {
        assert!("AZ09@?".bytes().all(is_basic38));
        assert!(!"a-/ ".bytes().any(is_basic38));
        assert!(" !AZ_^?@".bytes().all(is_expanded64));
        assert!(!"a`\r".bytes().any(is_expanded64));
    }
}
