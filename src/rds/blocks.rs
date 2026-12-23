//! RDS blocks and groups (IEC 62106): 26-bit blocks, 16 data bits and a
//! 10-bit check word with the block's offset word added; four blocks (A,
//! B, C or C', D) make a group.
//!
//! The check is the remainder of the block by g(x) = x¹⁰ + x⁸ + x⁷ + x⁵ +
//! x⁴ + x³ + 1, which is the offset word for an error-free block. Before
//! sync every bit position is tried; two good blocks 26 bits apart in the
//! right order give sync. In sync, a block that is one bit off is mended;
//! sync is lost after too many bad blocks.

/// The generator polynomial (x¹⁰ … 1).
const POLY: u32 = 0b101_1011_1001;
/// Offset words of blocks A, B, C, C', D.
const OFFSET: [u32; 5] = [0x0FC, 0x198, 0x168, 0x350, 0x1B4];

/// Which block of a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    A,
    B,
    C,
    Cp,
    D,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::A, Kind::B, Kind::C, Kind::Cp, Kind::D];

    /// Position in the group, 0..=3.
    fn slot(self) -> usize {
        match self {
            Kind::A => 0,
            Kind::B => 1,
            Kind::C | Kind::Cp => 2,
            Kind::D => 3,
        }
    }

    fn offset(self) -> u32 {
        OFFSET[Kind::ALL.iter().position(|k| *k == self).unwrap_or(0)]
    }
}

/// The remainder of a 26-bit block by the generator.
fn remainder(block: u32) -> u32 {
    let mut r = block & 0x3FF_FFFF;
    for bit in (10..26).rev() {
        if r & (1 << bit) != 0 {
            r ^= POLY << (bit - 10);
        }
    }
    r
}

/// The 26-bit block of `data` as block `kind` (tests, the synthetic
/// signal).
pub fn encode(data: u16, kind: Kind) -> u32 {
    let m = u32::from(data) << 10;
    m | (remainder(m) ^ kind.offset())
}

/// The block kind whose offset `r` is, if any.
fn kind_of(r: u32) -> Option<Kind> {
    Kind::ALL.into_iter().find(|k| k.offset() == r)
}

/// `block` as block `want`, mending one wrong bit; its data.
fn check(block: u32, want: Kind) -> Option<(u16, bool)> {
    let r = remainder(block);
    if r == want.offset() {
        return Some(((block >> 10) as u16, false));
    }
    for bit in 0..26 {
        let b = block ^ (1 << bit);
        if remainder(b) == want.offset() {
            return Some(((b >> 10) as u16, true));
        }
    }
    None
}

/// A group: its four blocks (None when bad); C' sets `c_prime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Group {
    pub blocks: [Option<u16>; 4],
    pub c_prime: bool,
}

/// Counters of the blocks in sync, for the reception quality.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BlockStats {
    pub good: u64,
    pub mended: u64,
    pub bad: u64,
}

/// Finds the blocks in the bit stream and groups them.
#[derive(Debug, Default)]
pub struct BlockSync {
    reg: u32,
    /// Bits since the start.
    n: u64,
    /// Before sync: the last good block's kind and bit count.
    seen: Option<(Kind, u64)>,
    /// In sync: the bit count where the next block ends and its slot.
    next: Option<(u64, usize)>,
    group: Group,
    /// Recent block results (true = bad), for losing sync.
    recent: u64,
    pub stats: BlockStats,
}

/// Bad blocks of the last 50 that lose sync.
const LOSE_AT: u32 = 20;

impl BlockSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether blocks are being read.
    pub fn synced(&self) -> bool {
        self.next.is_some()
    }

    /// One bit; a group when its last block came.
    pub fn push(&mut self, bit: bool) -> Option<Group> {
        self.reg = ((self.reg << 1) | u32::from(bit)) & 0x3FF_FFFF;
        self.n += 1;
        if self.n < 26 {
            return None;
        }
        let Some((at, slot)) = self.next else {
            self.search();
            return None;
        };
        if self.n != at {
            return None;
        }
        let want = match slot {
            0 => Kind::A,
            1 => Kind::B,
            2 => {
                // C or C': whichever checks
                if remainder(self.reg) == Kind::Cp.offset() {
                    Kind::Cp
                } else {
                    Kind::C
                }
            }
            _ => Kind::D,
        };
        let got = check(self.reg, want);
        self.recent = (self.recent << 1) | u64::from(got.is_none());
        self.recent &= (1 << 50) - 1;
        match got {
            Some((d, mended)) => {
                if mended {
                    self.stats.mended += 1;
                } else {
                    self.stats.good += 1;
                }
                self.group.blocks[slot] = Some(d);
                if slot == 2 {
                    self.group.c_prime = want == Kind::Cp;
                }
            }
            None => {
                self.stats.bad += 1;
                self.group.blocks[slot] = None;
            }
        }
        if self.recent.count_ones() >= LOSE_AT {
            self.next = None;
            self.seen = None;
            self.recent = 0;
            self.group = Group::default();
            return None;
        }
        self.next = Some((at + 26, (slot + 1) % 4));
        if slot == 3 {
            let g = std::mem::take(&mut self.group);
            return g.blocks.iter().any(Option::is_some).then_some(g);
        }
        None
    }

    /// Before sync: a good block here, and one 26·k bits before in the
    /// matching place, give sync.
    fn search(&mut self) {
        let Some(kind) = kind_of(remainder(self.reg)) else {
            return;
        };
        if let Some((prev, at)) = self.seen {
            let gap = self.n - at;
            if gap.is_multiple_of(26) && gap <= 26 * 8 {
                let blocks = (gap / 26) as usize;
                if (prev.slot() + blocks) % 4 == kind.slot() {
                    // in sync from this block on
                    self.group = Group::default();
                    self.group.blocks[kind.slot()] = Some((self.reg >> 10) as u16);
                    if kind == Kind::Cp {
                        self.group.c_prime = true;
                    }
                    self.stats.good += 1;
                    if kind.slot() == 3 {
                        self.group = Group::default();
                    }
                    self.next = Some((self.n + 26, (kind.slot() + 1) % 4));
                    return;
                }
            }
        }
        self.seen = Some((kind, self.n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits_of(block: u32) -> impl Iterator<Item = bool> {
        (0..26).rev().map(move |i| block >> i & 1 == 1)
    }

    #[test]
    fn a_block_checks_against_its_own_offset_only() {
        let b = encode(0x5201, Kind::A);
        assert_eq!(check(b, Kind::A), Some((0x5201, false)));
        assert_eq!(check(b, Kind::B), None);
        // one bit off is mended
        assert_eq!(check(b ^ (1 << 17), Kind::A), Some((0x5201, true)));
    }

    #[test]
    fn groups_come_after_sync_with_a_bad_block_marked() {
        let mut s = BlockSync::new();
        let mut got = Vec::new();
        // some noise first
        for i in 0..37 {
            s.push(i % 3 == 0);
        }
        for g in 0..4u16 {
            let mut blocks = [
                encode(0x5201, Kind::A),
                encode(0x0400 | g, Kind::B),
                encode(0xE0CD, Kind::C),
                encode(0x4C52, Kind::D),
            ];
            if g == 2 {
                blocks[2] ^= 0b111; // three bits: not mended
            }
            for b in blocks {
                for bit in bits_of(b) {
                    if let Some(gr) = s.push(bit) {
                        got.push(gr);
                    }
                }
            }
        }
        assert!(s.synced());
        // sync comes with the second block of the first group
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(got[0].blocks[..2], [None, Some(0x0400)]);
        assert_eq!(got[2].blocks[2], None, "the bad C");
        assert_eq!(got[2].blocks[3], Some(0x4C52));
        assert_eq!(
            got[3].blocks,
            [Some(0x5201), Some(0x0403), Some(0xE0CD), Some(0x4C52)]
        );
    }
}
