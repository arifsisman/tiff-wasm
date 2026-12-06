//! Strip decoding for the pages the `tiff` crate does not handle: CCITT G3/G4, palette colour and FillOrder 2.
//! One sample per pixel, chunky, in strips (tiled pages of these kinds are rare and not supported).

use std::io::{Cursor, Read};

use tiff::decoder::Decoder;
use tiff::tags::Tag;

use crate::ccitt::{self, Scheme};
use crate::decode::{err, gray_to_rgba, Result};

fn tag(decoder: &mut Decoder<Cursor<Vec<u8>>>, tag: Tag) -> Result<Option<u32>> {
    decoder.find_tag_unsigned::<u32>(tag).map_err(err)
}

/// Decompressed samples of a page, packed (rows padded to a byte), before any colour interpretation.
pub struct Packed {
    pub data: Vec<u8>,
    pub bits: u8,
    /// 0 WhiteIsZero, 1 BlackIsZero, 3 palette. CCITT rows hold 1 for black runs, as libtiff writes them.
    pub photometric: u32,
    pub colormap: Option<Vec<u16>>,
}

/// RGBA of a page, like libtiff's RGBA interface.
pub fn decode(
    decoder: &mut Decoder<Cursor<Vec<u8>>>,
    width: u32,
    height: u32,
    compression: u32,
    photometric: Option<u32>,
    fill_order: u32,
) -> Result<Vec<u8>> {
    let packed = read_packed(decoder, width, height, compression, photometric, fill_order)?;
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    match (packed.photometric, &packed.colormap) {
        (0 | 1, _) => gray_to_rgba(&packed.data, width, height, packed.bits, packed.photometric == 0, &mut rgba),
        (3, Some(map)) => palette_to_rgba(&packed.data, width, height, packed.bits, map, &mut rgba)?,
        (other, _) => return Err(format!("unsupported photometric interpretation {other} for this page")),
    }
    Ok(rgba)
}

pub fn read_packed(
    decoder: &mut Decoder<Cursor<Vec<u8>>>,
    width: u32,
    height: u32,
    compression: u32,
    photometric: Option<u32>,
    fill_order: u32,
) -> Result<Packed> {
    let bits = decoder
        .find_tag_unsigned_vec::<u16>(Tag::BitsPerSample)
        .map_err(err)?
        .and_then(|v| v.first().copied())
        .unwrap_or(1);
    let samples = tag(decoder, Tag::SamplesPerPixel)?.unwrap_or(1);
    if samples != 1 || !matches!(bits, 1 | 2 | 4 | 8) {
        return Err(format!("unsupported: {samples} samples of {bits} bits with compression {compression}"));
    }
    let bits = bits as u8;
    if tag(decoder, Tag::TileOffsets)?.is_some() {
        return Err("unsupported: tiled palette / CCITT / FillOrder 2 page".into());
    }
    let ccitt_scheme = match compression {
        2 => Some(Scheme::ModifiedHuffman),
        3 => Some(Scheme::Group3 { options: tag(decoder, Tag::Unknown(292))?.unwrap_or(0) }),
        4 => Some(Scheme::Group4),
        _ => None,
    };
    if ccitt_scheme.is_some() && bits != 1 {
        return Err("unsupported: CCITT page with more than 1 bit per sample".into());
    }
    // libtiff reads a fax page without PhotometricInterpretation as WhiteIsZero.
    let photometric = photometric.unwrap_or(if ccitt_scheme.is_some() { 0 } else { 1 });
    let predictor = tag(decoder, Tag::Predictor)?.unwrap_or(1);
    let rows_per_strip = match tag(decoder, Tag::RowsPerStrip)? {
        Some(0) | None => height,
        Some(rows) => rows.min(height),
    };
    let offsets = decoder.get_tag_u64_vec(Tag::StripOffsets).map_err(err)?;
    let counts = decoder.get_tag_u64_vec(Tag::StripByteCounts).map_err(err)?;
    let colormap = if photometric == 3 { Some(decoder.get_tag_u16_vec(Tag::ColorMap).map_err(err)?) } else { None };

    let row_bytes = (width as usize * bits as usize).div_ceil(8);
    let mut raw = vec![0u8; row_bytes * height as usize];
    let file = decoder.inner().get_ref();

    for (strip, (&offset, &count)) in offsets.iter().zip(&counts).enumerate() {
        let first_row = strip as u64 * rows_per_strip as u64;
        if first_row >= height as u64 {
            break;
        }
        let rows = (height as u64 - first_row).min(rows_per_strip as u64) as u32;
        let start = (offset as usize).min(file.len());
        let end = start.saturating_add(count as usize).min(file.len());
        let reversed: Vec<u8>;
        let mut input = &file[start..end];
        if fill_order == 2 {
            reversed = input.iter().map(|b| b.reverse_bits()).collect();
            input = &reversed;
        }
        let out = &mut raw[first_row as usize * row_bytes..(first_row as usize + rows as usize) * row_bytes];

        match (ccitt_scheme, compression) {
            (Some(scheme), _) => {
                ccitt::decode_strip(scheme, input, width, rows, out);
            }
            (None, 1) => copy_into(out, input),
            (None, 5) => copy_into(out, &lzw(input)),
            (None, 8 | 32946) => {
                let mut data = Vec::with_capacity(out.len());
                // A truncated stream keeps what was decoded, as libtiff does.
                let _ = flate2::read::ZlibDecoder::new(input).read_to_end(&mut data);
                copy_into(out, &data);
            }
            (None, 32773) => packbits(input, out),
            (None, other) => return Err(format!("unsupported compression {other} for this page")),
        }
        if predictor == 2 && bits == 8 {
            for line in out.chunks_exact_mut(row_bytes) {
                for x in 1..line.len() {
                    line[x] = line[x].wrapping_add(line[x - 1]);
                }
            }
        }
    }

    Ok(Packed { data: raw, bits, photometric, colormap })
}

fn copy_into(out: &mut [u8], data: &[u8]) {
    let n = out.len().min(data.len());
    out[..n].copy_from_slice(&data[..n]);
}

fn lzw(input: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut decoder = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
    // Errors (a missing end code, a broken tail) keep the output so far.
    let _ = decoder.into_vec(&mut data).decode(input);
    data
}

fn packbits(mut input: &[u8], out: &mut [u8]) {
    let mut o = 0;
    while o < out.len() && !input.is_empty() {
        let n = input[0] as i8;
        input = &input[1..];
        if n >= 0 {
            let len = (n as usize + 1).min(input.len()).min(out.len() - o);
            out[o..o + len].copy_from_slice(&input[..len]);
            o += len;
            input = &input[(n as usize + 1).min(input.len())..];
        } else if n != -128 {
            let Some(&value) = input.first() else { break };
            let len = ((1 - n as isize) as usize).min(out.len() - o);
            out[o..o + len].fill(value);
            o += len;
            input = &input[1..];
        }
    }
}

fn palette_to_rgba(raw: &[u8], width: u32, height: u32, bits: u8, map: &[u16], rgba: &mut [u8]) -> Result<()> {
    let entries = 1usize << bits;
    if map.len() < entries * 3 {
        return Err("ColorMap is shorter than the bits per sample need".into());
    }
    // Like libtiff's checkcmap: a map whose values all fit in 8 bits is an old 8-bit map.
    let eight_bit = map[..entries * 3].iter().all(|&v| v < 256);
    let to8 = |v: u16| if eight_bit { v as u8 } else { (v >> 8) as u8 };
    let lut: Vec<[u8; 4]> =
        (0..entries).map(|i| [to8(map[i]), to8(map[entries + i]), to8(map[2 * entries + i]), 255]).collect();

    let w = width as usize;
    let row_bytes = (w * bits as usize).div_ceil(8);
    let mask = (1u32 << bits) - 1;
    for y in 0..height as usize {
        let src = &raw[y * row_bytes..(y + 1) * row_bytes];
        let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let bit = x * bits as usize;
            let index = ((src[bit / 8] >> (8 - bits as usize - bit % 8)) as u32) & mask;
            dst[x * 4..x * 4 + 4].copy_from_slice(&lut[index as usize]);
        }
    }
    Ok(())
}
