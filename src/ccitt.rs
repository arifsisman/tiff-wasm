//! CCITT bi-level decoding for TIFF strips: Modified Huffman (compression 2), T.4 / Group 3 1D and 2D
//! (compression 3) and T.6 / Group 4 (compression 4).
//!
//! Output rows are packed 1 bit per pixel, MSB first, each row padded to a byte. As in libtiff, a black run
//! is written as 1 bits and a white run as 0 bits; the page's PhotometricInterpretation then says what 0 and 1
//! mean (WhiteIsZero, the usual fax value, shows them as written).
//!
//! Decoding is lenient like libtiff's `TIFFReadRGBAImage` with `stoponerr = 0`: a broken row ends the strip and
//! the rows decoded so far are kept (the rest stay white).

use fax::maps::{black, mode, white, Mode};
use fax::{BitReader, Color};

/// T4Options bit 0: rows may be 2D (MR) coded.
pub const T4_2D: u32 = 1;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Compression 2: 1D Modified Huffman, no EOLs, every row starts on a byte boundary.
    ModifiedHuffman,
    /// Compression 3 with its T4Options.
    Group3 { options: u32 },
    /// Compression 4.
    Group4,
}

/// Decodes one strip of `rows` rows of `width` pixels into `out` (`rows * ceil(width / 8)` bytes, zeroed).
/// Returns the number of rows decoded.
pub fn decode_strip(scheme: Scheme, data: &[u8], width: u32, rows: u32, out: &mut [u8]) -> u32 {
    let row_bytes = (width as usize).div_ceil(8);
    // Zero padding lets the table lookups peek past the last code.
    let mut padded = Vec::with_capacity(data.len() + 8);
    padded.extend_from_slice(data);
    padded.extend_from_slice(&[0; 8]);

    match scheme {
        Scheme::Group4 => {
            let mut row = 0u32;
            fax::decoder::decode_g4(padded.iter().copied(), width, Some(rows), |transitions| {
                if row < rows {
                    let start = row as usize * row_bytes;
                    fill_row(&mut out[start..start + row_bytes], transitions, width);
                }
                row += 1;
            });
            row.min(rows)
        }
        Scheme::ModifiedHuffman | Scheme::Group3 { .. } => decode_g3(scheme, &padded, width, rows, out, row_bytes),
    }
}

fn decode_g3(scheme: Scheme, data: &[u8], width: u32, rows: u32, out: &mut [u8], row_bytes: usize) -> u32 {
    let mut reader = fax::slice_reader(data);
    let (eols, two_d) = match scheme {
        Scheme::Group3 { options } => (true, options & T4_2D != 0),
        _ => (false, false),
    };

    let mut reference: Vec<u32> = Vec::new();
    let mut current: Vec<u32> = Vec::new();
    for row in 0..rows {
        if eols {
            skip_eol(&mut reader);
        } else {
            // Modified Huffman: rows start on a byte boundary.
            let pad = reader.bits_to_byte_boundary();
            if pad != 0 && reader.consume(pad).is_err() {
                return row;
            }
        }

        let one_d = if two_d {
            match reader.peek(1) {
                Some(bit) => {
                    let _ = reader.consume(1);
                    bit == 1
                }
                None => return row,
            }
        } else {
            true
        };

        current.clear();
        let ok = if one_d {
            decode_1d_row(&mut reader, width, &mut current)
        } else {
            decode_2d_row(&mut reader, width, &reference, &mut current)
        };
        if !ok {
            return row;
        }

        let start = row as usize * row_bytes;
        fill_row(&mut out[start..start + row_bytes], &current, width);
        std::mem::swap(&mut reference, &mut current);
    }
    rows
}

/// Skips fill bits and an EOL (000000000001) when one comes next; rows without an EOL are read as they are.
fn skip_eol<R: BitReader>(reader: &mut R) {
    loop {
        match reader.peek(12) {
            Some(1) => {
                let _ = reader.consume(12);
                return;
            }
            // Fill bits before the EOL.
            Some(0) => {
                if reader.consume(1).is_err() {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// One run: make-up codes (64 and more) followed by a terminating code (below 64).
fn run<R: BitReader>(reader: &mut R, color: Color) -> Option<u32> {
    let mut sum = 0u32;
    loop {
        let n = match color {
            Color::White => white::decode(reader)?,
            Color::Black => black::decode(reader)?,
        };
        sum = sum.checked_add(n as u32)?;
        if n < 64 {
            return Some(sum);
        }
    }
}

fn decode_1d_row<R: BitReader>(reader: &mut R, width: u32, line: &mut Vec<u32>) -> bool {
    let mut a0 = 0u32;
    let mut color = Color::White;
    while a0 < width {
        let Some(length) = run(reader, color) else { return false };
        a0 = a0.saturating_add(length).min(width);
        line.push(a0);
        color = !color;
    }
    true
}

/// Two-dimensional (MR) row against the reference row; both are lists of changing elements starting with white.
fn decode_2d_row<R: BitReader>(reader: &mut R, width: u32, reference: &[u32], line: &mut Vec<u32>) -> bool {
    // a0 starts on an imaginary white pixel before the row.
    let mut a0: i64 = -1;
    let mut color = Color::White;
    while a0 < width as i64 {
        // b1: next changing element on the reference row after a0 that changes to the opposite of `color`.
        // Changing element i turns the row black when i is even, white when i is odd.
        let parity = if color == Color::White { 0 } else { 1 };
        let mut i = 0;
        while i < reference.len() && (reference[i] as i64 <= a0 || i % 2 != parity) {
            i += 1;
        }
        let b1 = reference.get(i).copied().unwrap_or(width);
        let b2 = reference.get(i + 1).copied().unwrap_or(width);

        match mode::decode(reader) {
            Some(Mode::Pass) => {
                a0 = b2 as i64;
            }
            Some(Mode::Horizontal) => {
                let start = a0.max(0) as u32;
                let (Some(r1), Some(r2)) = (run(reader, color), run(reader, !color)) else { return false };
                let a1 = start.saturating_add(r1).min(width);
                let a2 = a1.saturating_add(r2).min(width);
                line.push(a1);
                line.push(a2);
                a0 = a2 as i64;
            }
            Some(Mode::Vertical(delta)) => {
                let a1 = b1 as i64 + delta as i64;
                if a1 < a0.max(0) || a1 > width as i64 {
                    return false;
                }
                line.push(a1 as u32);
                a0 = a1;
                color = !color;
            }
            // Extension (uncompressed mode) and EOL inside a row are not supported.
            _ => return false,
        }
    }
    true
}

/// Writes 1 bits for the black runs of a row given its changing elements (starting with white).
pub fn fill_row(row: &mut [u8], transitions: &[u32], width: u32) {
    let mut i = 0;
    while i < transitions.len() {
        let start = transitions[i].min(width);
        let end = transitions.get(i + 1).copied().unwrap_or(width).min(width);
        set_bits(row, start, end);
        i += 2;
    }
}

fn set_bits(row: &mut [u8], start: u32, end: u32) {
    let (mut s, e) = (start as usize, end as usize);
    while s < e && s % 8 != 0 {
        row[s / 8] |= 0x80 >> (s % 8);
        s += 1;
    }
    while s + 8 <= e {
        row[s / 8] = 0xff;
        s += 8;
    }
    while s < e {
        row[s / 8] |= 0x80 >> (s % 8);
        s += 1;
    }
}
