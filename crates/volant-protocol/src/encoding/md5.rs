// SPDX-License-Identifier: GPL-3.0-or-later
//! MD5, which `fetch` and the sums of `copy` and `stat` report.

use std::fmt::Write as _;

/// MD5 (RFC 1321), for `md5sum`: no crate of the workspace has it, and `fetch` and the agent both
/// report one.
pub struct Md5 {
    state: [u32; 4],
    block: [u8; 64],
    filled: usize,
    len: u64,
}

/// `floor(abs(sin(i + 1)) * 2^32)`.
const MD5_K: [u32; 64] = [
    0xd76a_a478,
    0xe8c7_b756,
    0x2420_70db,
    0xc1bd_ceee,
    0xf57c_0faf,
    0x4787_c62a,
    0xa830_4613,
    0xfd46_9501,
    0x6980_98d8,
    0x8b44_f7af,
    0xffff_5bb1,
    0x895c_d7be,
    0x6b90_1122,
    0xfd98_7193,
    0xa679_438e,
    0x49b4_0821,
    0xf61e_2562,
    0xc040_b340,
    0x265e_5a51,
    0xe9b6_c7aa,
    0xd62f_105d,
    0x0244_1453,
    0xd8a1_e681,
    0xe7d3_fbc8,
    0x21e1_cde6,
    0xc337_07d6,
    0xf4d5_0d87,
    0x455a_14ed,
    0xa9e3_e905,
    0xfcef_a3f8,
    0x676f_02d9,
    0x8d2a_4c8a,
    0xfffa_3942,
    0x8771_f681,
    0x6d9d_6122,
    0xfde5_380c,
    0xa4be_ea44,
    0x4bde_cfa9,
    0xf6bb_4b60,
    0xbebf_bc70,
    0x289b_7ec6,
    0xeaa1_27fa,
    0xd4ef_3085,
    0x0488_1d05,
    0xd9d4_d039,
    0xe6db_99e5,
    0x1fa2_7cf8,
    0xc4ac_5665,
    0xf429_2244,
    0x432a_ff97,
    0xab94_23a7,
    0xfc93_a039,
    0x655b_59c3,
    0x8f0c_cc92,
    0xffef_f47d,
    0x8584_5dd1,
    0x6fa8_7e4f,
    0xfe2c_e6e0,
    0xa301_4314,
    0x4e08_11a1,
    0xf753_7e82,
    0xbd3a_f235,
    0x2ad7_d2bb,
    0xeb86_d391,
];

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5 {
    pub fn new() -> Self {
        Md5 {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            block: [0; 64],
            filled: 0,
            len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let take = (64 - self.filled).min(data.len());
            self.block[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            compress(&mut self.state, &self.block);
            self.filled = 0;
        }
        // Whole blocks are read where they are.
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            compress(&mut self.state, block);
        }
        self.block[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    /// The digest of everything given to `update`, as lowercase hex.
    pub fn hex(mut self) -> String {
        let bits = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.filled != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = String::with_capacity(32);
        for byte in self.state.iter().flat_map(|word| word.to_le_bytes()) {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

/// One block into `state`. The sixty-four steps are written out, so none of them picks its
/// function, word or rotation at run time: the loop that did ran at a third of this speed.
#[allow(clippy::many_single_char_names)]
fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
    let mut m = [0_u32; 16];
    for (word, bytes) in m.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*bytes);
    }
    let [mut a, mut b, mut c, mut d] = *state;
    macro_rules! step {
        ($f:expr, $a:ident, $b:ident, $g:expr, $i:expr, $s:expr) => {
            let turned = $a
                .wrapping_add($f)
                .wrapping_add(MD5_K[$i])
                .wrapping_add(m[$g])
                .rotate_left($s);
            $a = $b.wrapping_add(turned);
        };
    }
    // Four steps of a round, the words in the order given and the rotations the round's own.
    macro_rules! quad {
        ($f:ident, $i:expr, $g:expr, $s:expr) => {
            step!($f!(b, c, d), a, b, $g[0], $i, $s[0]);
            step!($f!(a, b, c), d, a, $g[1], $i + 1, $s[1]);
            step!($f!(d, a, b), c, d, $g[2], $i + 2, $s[2]);
            step!($f!(c, d, a), b, c, $g[3], $i + 3, $s[3]);
        };
    }
    macro_rules! f {
        ($x:ident, $y:ident, $z:ident) => {
            $z ^ ($x & ($y ^ $z))
        };
    }
    macro_rules! g {
        ($x:ident, $y:ident, $z:ident) => {
            $y ^ ($z & ($x ^ $y))
        };
    }
    macro_rules! h {
        ($x:ident, $y:ident, $z:ident) => {
            $x ^ $y ^ $z
        };
    }
    macro_rules! i {
        ($x:ident, $y:ident, $z:ident) => {
            $y ^ ($x | !$z)
        };
    }
    quad!(f, 0, [0, 1, 2, 3], [7, 12, 17, 22]);
    quad!(f, 4, [4, 5, 6, 7], [7, 12, 17, 22]);
    quad!(f, 8, [8, 9, 10, 11], [7, 12, 17, 22]);
    quad!(f, 12, [12, 13, 14, 15], [7, 12, 17, 22]);
    quad!(g, 16, [1, 6, 11, 0], [5, 9, 14, 20]);
    quad!(g, 20, [5, 10, 15, 4], [5, 9, 14, 20]);
    quad!(g, 24, [9, 14, 3, 8], [5, 9, 14, 20]);
    quad!(g, 28, [13, 2, 7, 12], [5, 9, 14, 20]);
    quad!(h, 32, [5, 8, 11, 14], [4, 11, 16, 23]);
    quad!(h, 36, [1, 4, 7, 10], [4, 11, 16, 23]);
    quad!(h, 40, [13, 0, 3, 6], [4, 11, 16, 23]);
    quad!(h, 44, [9, 12, 15, 2], [4, 11, 16, 23]);
    quad!(i, 48, [0, 7, 14, 5], [6, 10, 15, 21]);
    quad!(i, 52, [12, 3, 10, 1], [6, 10, 15, 21]);
    quad!(i, 56, [8, 15, 6, 13], [6, 10, 15, 21]);
    quad!(i, 60, [4, 11, 2, 9], [6, 10, 15, 21]);
    for (word, add) in state.iter_mut().zip([a, b, c, d]) {
        *word = word.wrapping_add(add);
    }
}
