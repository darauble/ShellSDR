//! The RDS character set (IEC 62106 Annex E, the basic table): ASCII from
//! 0x20 to 0x7D, the European letters and signs from 0x80.

const HIGH: [&str; 8] = [
    "áàéèíìóòúùÑÇŞß¡Ĳ",
    "âäêëîïôöûüñçşğıĳ",
    "ªα©‰Ğěňőπ€£$←↑→↓",
    "º¹²³±İńűµ¿÷°¼½¾§",
    "ÁÀÉÈÍÌÓÒÚÙŘČŠŽÐĿ",
    "ÂÄÊËÎÏÔÖÛÜřčšžđŀ",
    "ÃÅÆŒŷÝÕØÞŊŔĆŚŹŦð",
    "ãåæœŵýõøþŋŕćśźŧ ",
];

/// One RDS character.
pub fn char_of(b: u8) -> char {
    match b {
        0x20..=0x7D => b as char,
        0x80..=0xFF => HIGH[usize::from((b - 0x80) >> 4)]
            .chars()
            .nth(usize::from(b & 0x0F))
            .unwrap_or(' '),
        _ => ' ',
    }
}

/// RDS bytes as text.
pub fn text_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char_of(*b)).collect()
}

/// The RDS byte of a character (tests, the synthetic signal).
#[cfg(test)]
pub fn byte_of(c: char) -> u8 {
    (0x20u8..=0xFF).find(|b| char_of(*b) == c).unwrap_or(b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_map_by_the_table() {
        assert_eq!(char_of(b'A'), 'A');
        assert_eq!(char_of(0x80), 'á');
        assert_eq!(char_of(0xA9), '€');
        assert_eq!(char_of(0xAF), '↓');
        assert!(HIGH.iter().all(|r| r.chars().count() == 16));
        assert_eq!(char_of(0xCB), 'Č');
        assert_eq!(char_of(0xCC), 'Š');
        assert_eq!(char_of(0xDD), 'ž');
        assert_eq!(char_of(0x0D), ' ');
        assert_eq!(text_of(b"LRT \xccIAU"), "LRT ŠIAU");
        assert_eq!(byte_of('ž'), 0xDD);
    }
}
