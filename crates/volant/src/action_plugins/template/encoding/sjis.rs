// SPDX-License-Identifier: GPL-3.0-or-later
//! Python's `shift_jis` codec: JIS X 0201 and JIS X 0208 only.
//!
//! The bytes come from `encoding_rs`, whose Shift_JIS is Windows-31J, a superset. What Python's
//! codec holds and the superset spells another way is listed in [`PYTHON_ONLY`], and what only the
//! superset holds is refused: its NEC and IBM extension rows, the byte `0x80`, and the six
//! characters it maps over the JIS ones (`FF5E` for the wave dash and so on).

use encoding_rs::SHIFT_JIS;

/// Characters Python's `shift_jis` encodes with the bytes of the character Windows-31J puts there.
const PYTHON_ONLY: [(char, [u8; 2]); 5] = [
    ('\u{a2}', [0x81, 0x91]),
    ('\u{a3}', [0x81, 0x92]),
    ('\u{ac}', [0x81, 0xca]),
    ('\u{2016}', [0x81, 0x61]),
    ('\u{301c}', [0x81, 0x60]),
];

/// Characters Windows-31J encodes onto a JIS position that Python's codec gives to another one.
const SUPERSET_ONLY: [char; 6] = [
    '\u{2225}', '\u{ff0d}', '\u{ff5e}', '\u{ffe0}', '\u{ffe1}', '\u{ffe2}',
];

/// The bytes of one character, or `None` when `shift_jis` has none.
fn bytes_of(c: char, out: &mut Vec<u8>) -> Option<()> {
    if c.is_ascii() {
        out.push(c as u8);
        return Some(());
    }
    if let Some((_, pair)) = PYTHON_ONLY.iter().find(|(only, _)| *only == c) {
        out.extend_from_slice(pair);
        return Some(());
    }
    if SUPERSET_ONLY.contains(&c) {
        return None;
    }
    let mut buffer = [0; 4];
    let (bytes, _, unmappable) = SHIFT_JIS.encode(c.encode_utf8(&mut buffer));
    let extension = match bytes[..] {
        [0x80] => true,
        [lead, _] => matches!(lead, 0x87 | 0xed | 0xee | 0xfa..=0xfc),
        _ => false,
    };
    if unmappable || extension {
        return None;
    }
    out.extend_from_slice(&bytes);
    Some(())
}

/// `text.encode('shift_jis')`, Python's error for a character it cannot hold included.
pub(super) fn encode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len());
    for (at, c) in text.chars().enumerate() {
        if bytes_of(c, &mut out).is_none() {
            let chars: Vec<char> = text.chars().collect();
            return Err(super::refused(
                &chars,
                at,
                "shift_jis",
                "illegal multibyte sequence",
                |c| bytes_of(c, &mut Vec::new()).is_some(),
            ));
        }
    }
    Ok(out)
}
