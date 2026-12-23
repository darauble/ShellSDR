//! A synthetic RDS signal for the tests: groups to blocks, differential
//! code, biphase symbols on a 57 kHz carrier locked to the pilot.

use std::f64::consts::TAU;

use super::blocks::{Kind, encode};
use super::charset::byte_of;
use super::demod::BIT_RATE;

/// One group to send: blocks A, B, C (or C' when `c_prime`), D.
#[derive(Debug, Clone, Copy)]
pub struct TxGroup {
    pub blocks: [u16; 4],
    pub c_prime: bool,
}

fn pair(s: &[u8], i: usize) -> u16 {
    (u16::from(s[i]) << 8) | u16::from(s[i + 1])
}

fn bytes(text: &str, len: usize) -> Vec<u8> {
    let mut b: Vec<u8> = text.chars().map(byte_of).collect();
    b.resize(len.max(b.len()), b' ');
    b
}

/// The four 0A groups of a PS name (with a pair of AF codes, TA off).
pub fn ps_groups(pi: u16, pty: u8, ps: &str, af: (u8, u8)) -> Vec<TxGroup> {
    let b = bytes(ps, 8);
    (0..4)
        .map(|seg| TxGroup {
            blocks: [
                pi,
                (u16::from(pty) << 5) | 0x0008 | seg as u16,
                (u16::from(af.0) << 8) | u16::from(af.1),
                pair(&b, seg * 2),
            ],
            c_prime: false,
        })
        .collect()
}

/// The 2A groups of a RadioText (ended by a carriage return when short).
pub fn rt_groups(pi: u16, pty: u8, rt: &str, ab: bool) -> Vec<TxGroup> {
    let mut b = bytes(rt, 0);
    b.truncate(64);
    if b.len() < 64 {
        b.push(0x0D);
    }
    b.resize(b.len().div_ceil(4) * 4, b' ');
    (0..b.len() / 4)
        .map(|seg| TxGroup {
            blocks: [
                pi,
                0x2000 | (u16::from(pty) << 5) | (u16::from(ab) << 4) | seg as u16,
                pair(&b, seg * 4),
                pair(&b, seg * 4 + 2),
            ],
            c_prime: false,
        })
        .collect()
}

/// RadioText Plus: the 3A group announcing it on group 11A, and an 11A
/// group tagging a title and an artist in the RadioText.
pub fn rt_plus_groups(
    pi: u16,
    pty: u8,
    title: (usize, usize),
    artist: (usize, usize),
) -> Vec<TxGroup> {
    let announce = TxGroup {
        blocks: [pi, 0x3000 | (u16::from(pty) << 5) | (11 << 1), 0, 0x4BD7],
        c_prime: false,
    };
    let (t1, s1, l1) = (1u16, title.0 as u16, title.1 as u16 - 1);
    let (t2, s2, l2) = (4u16, artist.0 as u16, artist.1 as u16 - 1);
    let tags = TxGroup {
        blocks: [
            pi,
            0xB000 | (u16::from(pty) << 5) | 0x0008 | (t1 >> 3),
            ((t1 & 0x7) << 13) | (s1 << 7) | (l1 << 1) | (t2 >> 5),
            ((t2 & 0x1F) << 11) | (s2 << 5) | l2,
        ],
        c_prime: false,
    };
    vec![announce, tags]
}

/// The groups' bits, differentially coded.
fn coded_bits(groups: &[TxGroup], n_bits: usize) -> Vec<bool> {
    let mut out = Vec::with_capacity(n_bits);
    let mut prev = false;
    'outer: loop {
        for g in groups {
            let kinds = [
                Kind::A,
                Kind::B,
                if g.c_prime { Kind::Cp } else { Kind::C },
                Kind::D,
            ];
            for (data, kind) in g.blocks.iter().zip(kinds) {
                let block = encode(*data, kind);
                for i in (0..26).rev() {
                    let d = block >> i & 1 == 1;
                    prev ^= d;
                    out.push(prev);
                    if out.len() >= n_bits {
                        break 'outer;
                    }
                }
            }
        }
    }
    out
}

/// The RDS subcarrier at `rate` for `secs`, `level` its amplitude (0.04
/// is a usual injection), on 3 × the pilot phase of
/// [`crate::dsp::stereo::tests::mpx`].
pub fn rds_signal(rate: f64, secs: f64, groups: &[TxGroup], level: f64) -> Vec<f32> {
    let n = (rate * secs) as usize;
    let bits = coded_bits(groups, (secs * BIT_RATE) as usize + 2);
    (0..n)
        .map(|i| {
            let t = i as f64 / rate;
            let x = t * BIT_RATE;
            let k = x as usize;
            let first = x.fract() < 0.5;
            let s = if bits[k.min(bits.len() - 1)] == first {
                1.0
            } else {
                -1.0
            };
            let th = TAU * crate::dsp::stereo::PILOT_HZ * t + 0.7;
            (level * s * (3.0 * th).sin()) as f32
        })
        .collect()
}
