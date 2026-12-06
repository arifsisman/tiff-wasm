//! Page-by-page TIFF decoding to 8-bit RGBA, matching libtiff's `TIFFReadRGBAImageOriented(..., ORIENTATION_TOPLEFT, 0)`
//! (what tiff.js `toCanvas` / `readRGBAImage` return).
//!
//! The `tiff` crate (image-rs) reads the directories and decodes most pages. Pages it does not handle go through
//! [`crate::raw`]: CCITT G3/G4 (bi-level fax), palette colour and FillOrder 2.

use std::io::Cursor;

use tiff::decoder::{Decoder, DecodingResult, Limits};
use tiff::tags::Tag;
use tiff::ColorType;

pub type Result<T> = std::result::Result<T, String>;

pub(crate) fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// A decoded page: `width * height * 4` bytes, rows top to bottom, straight (not premultiplied) alpha.
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// An open TIFF file. It owns a copy of the bytes; dropping it frees everything.
pub struct TiffFile {
    decoder: Decoder<Cursor<Vec<u8>>>,
    page_count: u32,
    current: u32,
    sizes: Vec<Option<(u32, u32)>>,
}

impl TiffFile {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        let mut decoder = Decoder::new(Cursor::new(data)).map_err(err)?.with_limits(Limits::unlimited());
        // Like libtiff's countDirectory: count directories until one cannot be read.
        let mut page_count = 1u32;
        while decoder.more_images() && decoder.next_image().is_ok() {
            page_count += 1;
        }
        decoder.seek_to_image(0).map_err(err)?;
        Ok(TiffFile { decoder, page_count, current: 0, sizes: vec![None; page_count as usize] })
    }

    pub fn page_count(&self) -> u32 {
        self.page_count
    }

    fn select(&mut self, page: u32) -> Result<()> {
        if page >= self.page_count {
            return Err(format!("page {page} is out of range (the file has {} pages)", self.page_count));
        }
        if page != self.current {
            // A failed seek leaves the decoder on an unknown directory.
            self.current = u32::MAX;
            self.decoder.seek_to_image(page as usize).map_err(err)?;
            self.current = page;
        }
        Ok(())
    }

    /// Page size from the directory only (nothing is decoded).
    pub fn page_size(&mut self, page: u32) -> Result<(u32, u32)> {
        if let Some(Some(size)) = self.sizes.get(page as usize) {
            return Ok(*size);
        }
        self.select(page)?;
        let size = self.decoder.dimensions().map_err(err)?;
        self.sizes[page as usize] = Some(size);
        Ok(size)
    }

    /// Reads an unsigned tag of the current page.
    pub(crate) fn tag(&mut self, tag: Tag) -> Result<Option<u32>> {
        self.decoder.find_tag_unsigned::<u32>(tag).map_err(err)
    }

    pub fn decode(&mut self, page: u32) -> Result<Page> {
        self.select(page)?;
        let (width, height) = self.page_size(page)?;
        let compression = self.tag(Tag::Compression)?.unwrap_or(1);
        let photometric = self.tag(Tag::PhotometricInterpretation)?;
        let fill_order = self.tag(Tag::FillOrder)?.unwrap_or(1);
        let orientation = self.tag(Tag::Orientation)?.unwrap_or(1);

        let mut rgba = if matches!(compression, 2..=4) || photometric == Some(3) {
            crate::raw::decode(&mut self.decoder, width, height, compression, photometric, fill_order)?
        } else {
            let (color, image) = self.read_generic(page, fill_order)?;
            to_rgba(color, image, width, height)?
        };
        orient(&mut rgba, width, height, orientation);
        Ok(Page { width, height, rgba })
    }

    /// Samples of a page the way image-js `tiff` returns them in `ifd.data`: chunky, one element per sample, in
    /// stored row order (Orientation is not applied). 1, 2 and 4-bit samples get a byte each; WhiteIsZero is
    /// inverted (0 is black); palette pages give indices; associated alpha is divided out; JPEG YCbCr is given as RGB.
    pub fn decode_samples(&mut self, page: u32) -> Result<Samples> {
        self.select(page)?;
        let (width, height) = self.page_size(page)?;
        let compression = self.tag(Tag::Compression)?.unwrap_or(1);
        let photometric = self.tag(Tag::PhotometricInterpretation)?;
        let fill_order = self.tag(Tag::FillOrder)?.unwrap_or(1);

        if matches!(compression, 2..=4) || photometric == Some(3) {
            let packed = crate::raw::read_packed(&mut self.decoder, width, height, compression, photometric, fill_order)?;
            return Ok(Samples::U8(unpack(&packed.data, width, height, 1, packed.bits, packed.photometric == 0)));
        }

        let (color, image) = self.read_generic(page, fill_order)?;
        let associated_alpha = self
            .decoder
            .find_tag_unsigned_vec::<u16>(Tag::ExtraSamples)
            .map_err(err)?
            .is_some_and(|v| v.first() == Some(&1));
        let channels = color.num_samples() as usize;
        Ok(match (color, image) {
            // The tiff crate has already inverted WhiteIsZero.
            (ColorType::Gray(bits @ (1 | 2 | 4)) | ColorType::GrayA(bits @ (1 | 2 | 4)), DecodingResult::U8(d)) => {
                Samples::U8(unpack(&d, width, height, channels, bits, false))
            }
            (ColorType::YCbCr(8), DecodingResult::U8(d)) => {
                let mut rgb = Vec::with_capacity(d.len());
                for p in d.chunks_exact(3) {
                    rgb.extend_from_slice(&ycbcr_to_rgb(p)[..3]);
                }
                Samples::U8(rgb)
            }
            (_, DecodingResult::U8(mut d)) => {
                if associated_alpha {
                    unassociate(&mut d, channels, 255.0);
                }
                Samples::U8(d)
            }
            (_, DecodingResult::U16(mut d)) => {
                if associated_alpha {
                    unassociate(&mut d, channels, 65535.0);
                }
                Samples::U16(d)
            }
            (_, DecodingResult::U32(d)) => Samples::U32(d),
            (_, DecodingResult::F32(d)) => Samples::F32(d),
            (_, DecodingResult::F64(d)) => Samples::F64(d),
            (_, DecodingResult::I8(d)) => Samples::I8(d),
            (_, DecodingResult::I16(d)) => Samples::I16(d),
            (_, DecodingResult::I32(d)) => Samples::I32(d),
            (_, DecodingResult::U64(d)) => Samples::F64(d.into_iter().map(|v| v as f64).collect()),
            (_, DecodingResult::I64(d)) => Samples::F64(d.into_iter().map(|v| v as f64).collect()),
            (color, _) => return Err(format!("unsupported pixel format {color:?}")),
        })
    }

    /// Reads the current page through the tiff crate, all planes, chunky.
    fn read_generic(&mut self, page: u32, fill_order: u32) -> Result<(ColorType, DecodingResult)> {
        if fill_order == 2 {
            return self.read_bit_reversed(page);
        }
        let color = self.decoder.colortype().map_err(err)?;
        let planar = self.tag(Tag::PlanarConfiguration)?.unwrap_or(1) == 2;
        let image = read_all_planes(&mut self.decoder)?;
        Ok((color, interleave(image, planar, color)))
    }
}

/// Typed samples of a page (see [`TiffFile::decode_samples`]).
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    F32(Vec<f32>),
    F64(Vec<f64>),
    I8(Vec<i8>),
    I16(Vec<i16>),
    I32(Vec<i32>),
}

/// image-js `convertAlpha`: colour = round(colour * max / alpha).
fn unassociate<T: Copy + Into<f64> + TryFrom<u32>>(data: &mut [T], channels: usize, max: f64) {
    if channels < 2 {
        return;
    }
    for px in data.chunks_exact_mut(channels) {
        let alpha: f64 = px[channels - 1].into();
        for c in &mut px[..channels - 1] {
            let v = if alpha == 0.0 { 0.0 } else { ((*c).into() * max / alpha).round().min(max) };
            if let Ok(v) = T::try_from(v as u32) {
                *c = v;
            }
        }
    }
}

/// Unpacks rows of `bits`-bit samples (padded to a byte) to one byte per sample; `invert` maps v to max - v.
fn unpack(packed: &[u8], width: u32, height: u32, channels: usize, bits: u8, invert: bool) -> Vec<u8> {
    let per_row = width as usize * channels;
    if bits == 8 {
        let mut out = packed[..(per_row * height as usize).min(packed.len())].to_vec();
        if invert {
            out.iter_mut().for_each(|v| *v = 255 - *v);
        }
        return out;
    }
    let row_bytes = (per_row * bits as usize).div_ceil(8);
    let max = ((1u16 << bits) - 1) as u8;
    let mut out = Vec::with_capacity(per_row * height as usize);
    for y in 0..height as usize {
        let src = &packed[y * row_bytes..(y + 1) * row_bytes];
        for i in 0..per_row {
            let bit = i * bits as usize;
            let v = (src[bit / 8] >> (8 - bits as usize - bit % 8)) & max;
            out.push(if invert { max - v } else { v });
        }
    }
    out
}

impl TiffFile {
    /// FillOrder 2 (LSB first) on a page the tiff crate reads: it ignores the tag, so the page is read from a copy of
    /// the file whose strips (or tiles) have their bits reversed, as libtiff does before decompressing.
    fn read_bit_reversed(&mut self, page: u32) -> Result<(ColorType, DecodingResult)> {
        let tiled = self.decoder.find_tag(Tag::TileOffsets).map_err(err)?.is_some();
        let (offsets, counts) = if tiled { (Tag::TileOffsets, Tag::TileByteCounts) } else { (Tag::StripOffsets, Tag::StripByteCounts) };
        let offsets = self.decoder.get_tag_u64_vec(offsets).map_err(err)?;
        let counts = self.decoder.get_tag_u64_vec(counts).map_err(err)?;
        let mut data = self.decoder.inner().get_ref().clone();
        for (&offset, &count) in offsets.iter().zip(&counts) {
            let start = (offset as usize).min(data.len());
            let end = start.saturating_add(count as usize).min(data.len());
            data[start..end].iter_mut().for_each(|b| *b = b.reverse_bits());
        }
        let mut copy = Decoder::new(Cursor::new(data)).map_err(err)?.with_limits(Limits::unlimited());
        copy.seek_to_image(page as usize).map_err(err)?;
        let color = copy.colortype().map_err(err)?;
        let planar = copy.find_tag_unsigned::<u32>(Tag::PlanarConfiguration).map_err(err)?.unwrap_or(1) == 2;
        let image = read_all_planes(&mut copy)?;
        Ok((color, interleave(image, planar, color)))
    }
}

/// libtiff's RGBA interface with ORIENTATION_TOPLEFT only flips: the transposed orientations (5 to 8) are read as
/// their non-transposed pair, and width and height stay as the directory gives them.
fn orient(rgba: &mut [u8], width: u32, height: u32, orientation: u32) {
    let (flip_h, flip_v) = match orientation {
        2 | 6 => (true, false),
        3 | 7 => (true, true),
        4 | 8 => (false, true),
        _ => (false, false),
    };
    let row = width as usize * 4;
    if flip_h {
        for line in rgba.chunks_exact_mut(row) {
            let pixels = line.len() / 4;
            for x in 0..pixels / 2 {
                let (a, b) = (x * 4, (pixels - 1 - x) * 4);
                for c in 0..4 {
                    line.swap(a + c, b + c);
                }
            }
        }
    }
    if flip_v {
        let h = height as usize;
        for y in 0..h / 2 {
            let (top, bottom) = rgba.split_at_mut((h - 1 - y) * row);
            top[y * row..(y + 1) * row].swap_with_slice(&mut bottom[..row]);
        }
    }
}

/// Scales an n-bit sample to 8 bits.
#[inline]
pub(crate) fn scale(value: u32, bits: u8) -> u8 {
    match bits {
        8 => value as u8,
        1 => if value != 0 { 255 } else { 0 },
        _ => (value * 255 / ((1u32 << bits) - 1)) as u8,
    }
}

/// Unpacks gray samples of 1, 2, 4 or 8 bits (rows padded to a byte) into RGBA; `invert` for WhiteIsZero.
pub(crate) fn gray_to_rgba(packed: &[u8], width: u32, height: u32, bits: u8, invert: bool, rgba: &mut [u8]) {
    let w = width as usize;
    let row_bytes = (w * bits as usize).div_ceil(8);
    let max = (1u32 << bits) - 1;
    // One lookup per possible sample value.
    let lut: Vec<u8> = (0..=max).map(|v| scale(if invert { max - v } else { v }, bits)).collect();
    for y in 0..height as usize {
        let Some(src) = packed.get(y * row_bytes..(y + 1) * row_bytes) else { break };
        let dst = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let bit = x * bits as usize;
            let v = ((src[bit / 8] >> (8 - bits as usize - bit % 8)) as u32) & max;
            let g = lut[v as usize];
            dst[x * 4..x * 4 + 4].copy_from_slice(&[g, g, g, 255]);
        }
    }
}

/// ITU-R BT.601, full range (TIFF's default ReferenceBlackWhite).
fn ycbcr_to_rgb(p: &[u8]) -> [u8; 4] {
    let (y, cb, cr) = (p[0] as f32, p[1] as f32 - 128.0, p[2] as f32 - 128.0);
    let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [c(y + 1.402 * cr), c(y - 0.344_136 * cb - 0.714_136 * cr), c(y + 1.772 * cb), 255]
}

/// `read_image` stops after the first plane; `read_image_to_buffer` sizes the buffer for all of them.
fn read_all_planes(decoder: &mut Decoder<Cursor<Vec<u8>>>) -> Result<DecodingResult> {
    let mut image = DecodingResult::U8(Vec::new());
    decoder.read_image_to_buffer(&mut image).map_err(err)?;
    Ok(image)
}

/// PlanarConfiguration 2: the tiff crate returns the planes one after the other; RGBA conversion wants them chunky.
fn interleave(image: DecodingResult, planar: bool, color: ColorType) -> DecodingResult {
    let channels = color.num_samples() as usize;
    if !planar || channels < 2 {
        return image;
    }
    fn mix<T: Copy + Default>(planes: Vec<T>, channels: usize) -> Vec<T> {
        let n = planes.len() / channels;
        let mut out = vec![T::default(); n * channels];
        for c in 0..channels {
            for (i, &v) in planes[c * n..(c + 1) * n].iter().enumerate() {
                out[i * channels + c] = v;
            }
        }
        out
    }
    match image {
        DecodingResult::U8(v) => DecodingResult::U8(mix(v, channels)),
        DecodingResult::U16(v) => DecodingResult::U16(mix(v, channels)),
        DecodingResult::U32(v) => DecodingResult::U32(mix(v, channels)),
        DecodingResult::F32(v) => DecodingResult::F32(mix(v, channels)),
        other => other,
    }
}

fn to_rgba(color: ColorType, image: DecodingResult, width: u32, height: u32) -> Result<Vec<u8>> {
    let pixels = width as usize * height as usize;
    let mut rgba = vec![0u8; pixels * 4];
    let unsupported = || Err(format!("unsupported pixel format {color:?}"));

    // libtiff: 16-bit gray keeps the high byte, 16-bit colour is rounded (Bitdepth16To8).
    let round16 = |v: u16| ((v as u32 * 255 + 32767) / 65535) as u8;
    fn copy<T: Copy>(src: &[T], channels: usize, rgba: &mut [u8], to8: impl Fn(T) -> u8, map: impl Fn(&[u8]) -> [u8; 4]) {
        let mut tmp = [0u8; 5];
        for (dst, px) in rgba.chunks_exact_mut(4).zip(src.chunks_exact(channels)) {
            for (t, &s) in tmp.iter_mut().zip(px) {
                *t = to8(s);
            }
            dst.copy_from_slice(&map(&tmp[..channels]));
        }
    }
    let gray = |p: &[u8]| [p[0], p[0], p[0], 255];
    let gray_alpha = |p: &[u8]| [p[0], p[0], p[0], p[1]];
    let rgb = |p: &[u8]| [p[0], p[1], p[2], 255];
    let rgba_px = |p: &[u8]| [p[0], p[1], p[2], p[3]];
    let cmyk = |p: &[u8]| {
        let k = 255 - p[3] as u32;
        let c = |v: u8| ((k * (255 - v as u32)) / 255) as u8;
        [c(p[0]), c(p[1]), c(p[2]), 255]
    };
    let ycbcr = ycbcr_to_rgb;

    match (color, image) {
        (ColorType::Gray(bits @ (1 | 2 | 4 | 8)), DecodingResult::U8(data)) => {
            // WhiteIsZero is already inverted by the tiff crate.
            gray_to_rgba(&data, width, height, bits, false, &mut rgba);
        }
        (ColorType::Gray(16), DecodingResult::U16(d)) => copy(&d, 1, &mut rgba, |v| (v >> 8) as u8, gray),
        (ColorType::Gray(32), DecodingResult::U32(d)) => copy(&d, 1, &mut rgba, |v| (v >> 24) as u8, gray),
        (ColorType::Gray(32), DecodingResult::F32(d)) => copy(&d, 1, &mut rgba, |v| (v.clamp(0.0, 1.0) * 255.0).round() as u8, gray),
        (ColorType::GrayA(8), DecodingResult::U8(d)) => copy(&d, 2, &mut rgba, |v| v, gray_alpha),
        (ColorType::GrayA(16), DecodingResult::U16(d)) => copy(&d, 2, &mut rgba, round16, gray_alpha),
        (ColorType::RGB(8), DecodingResult::U8(d)) => copy(&d, 3, &mut rgba, |v| v, rgb),
        (ColorType::RGB(16), DecodingResult::U16(d)) => copy(&d, 3, &mut rgba, round16, rgb),
        (ColorType::RGBA(8), DecodingResult::U8(d)) => copy(&d, 4, &mut rgba, |v| v, rgba_px),
        (ColorType::RGBA(16), DecodingResult::U16(d)) => copy(&d, 4, &mut rgba, round16, rgba_px),
        (ColorType::CMYK(8), DecodingResult::U8(d)) => copy(&d, 4, &mut rgba, |v| v, cmyk),
        (ColorType::CMYKA(8), DecodingResult::U8(d)) => copy(&d, 5, &mut rgba, |v| v, cmyk),
        (ColorType::YCbCr(8), DecodingResult::U8(d)) => copy(&d, 3, &mut rgba, |v| v, ycbcr),
        _ => return unsupported(),
    }
    Ok(rgba)
}
