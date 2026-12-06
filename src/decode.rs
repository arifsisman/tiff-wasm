//! Page decoding: any page (or a region of it) to 8-bit RGBA, or to its samples for processing.
//!
//! The RGBA rendering follows libtiff's `TIFFReadRGBAImage` (what tiff.js shows), except that Orientation is applied
//! properly by default (libtiff only flips: [`Orientation::Libtiff`] keeps its behaviour) and alpha stays straight.

use std::borrow::Cow;

use crate::ccitt::{self, Scheme};
use crate::codec;
use crate::ifd::{Header, Ifd};

pub use crate::ifd::Result;

pub(crate) fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Debug)]
/// A decoded page or region: `width * height * 4` bytes, rows top to bottom, straight (not premultiplied) alpha.
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How the Orientation tag is honoured when rendering RGBA.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum Orientation {
    /// Rotated and mirrored as the tag says (5 to 8 swap width and height).
    #[default]
    Apply,
    /// Like libtiff's RGBA interface: 2 to 4 flip, 5 to 8 are read as their non-transposed pair.
    Libtiff,
    /// Stored order.
    Ignore,
}

/// A rectangle of the page: in displayed coordinates for RGBA (after Orientation), stored ones for samples.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Copy, Clone, Debug, Default)]
pub struct DecodeOptions {
    pub region: Option<Rect>,
    pub orientation: Orientation,
}

/// Typed samples of a page (see [`TiffFile::decode_samples`]).
#[derive(Debug, Clone)]
pub enum Samples {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
    U64(Vec<u64>),
    I8(Vec<i8>),
    I16(Vec<i16>),
    I32(Vec<i32>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Samples::U8(v) => v.len(),
            Samples::U16(v) => v.len(),
            Samples::U32(v) => v.len(),
            Samples::U64(v) => v.len(),
            Samples::I8(v) => v.len(),
            Samples::I16(v) => v.len(),
            Samples::I32(v) => v.len(),
            Samples::I64(v) => v.len(),
            Samples::F32(v) => v.len(),
            Samples::F64(v) => v.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Samples of a region.
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub samples_per_pixel: usize,
    pub data: Samples,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Elem {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Alpha {
    None,
    Associated,
    Unassociated,
}

/// What a page is, from its directory.
#[derive(Clone, Debug)]
struct Layout {
    width: u32,
    height: u32,
    spp: usize,
    bits: u16,
    format: u16,
    photometric: u16,
    compression: u16,
    planar: bool,
    predictor: u16,
    lsb_first: bool,
    orientation: u16,
    tiled: bool,
    chunk_w: u32,
    chunk_h: u32,
    offsets: Vec<u64>,
    counts: Vec<u64>,
    colormap: Option<Vec<u16>>,
    /// Colour channels before the extra samples.
    colors: usize,
    alpha: Alpha,
    subsampling: (u32, u32),
    coefficients: [f64; 3],
    reference: [f64; 6],
    white_point: [f64; 2],
    jpeg_tables: Option<Vec<u8>>,
    t4_options: u32,
}

impl Layout {
    fn read(ifd: &Ifd) -> Result<Layout> {
        let width = ifd.uint(256).ok_or("the page has no ImageWidth")? as u32;
        let height = ifd.uint(257).ok_or("the page has no ImageLength")? as u32;
        if width == 0 || height == 0 {
            return Err("the page is empty (0 pixels wide or high)".into());
        }
        let compression = ifd.uint(259).unwrap_or(1) as u16;
        let spp = ifd.uint(277).unwrap_or(1).clamp(1, 64) as usize;
        let bits = ifd.uints(258).and_then(|v| v.into_iter().max()).unwrap_or(1) as u16;
        if bits == 0 || bits > 64 {
            return Err(format!("unsupported: {bits} bits per sample"));
        }
        let format = match ifd.uint(339).unwrap_or(1) {
            2 => 2,
            3 => 3,
            _ => 1,
        };
        let ccitt = matches!(compression, 2..=4);
        let photometric = match ifd.uint(262) {
            Some(p) => p as u16,
            // libtiff reads a fax page without PhotometricInterpretation as WhiteIsZero.
            None if ccitt => 0,
            None if spp >= 3 => 2,
            None => 1,
        };
        let colors = match photometric {
            2 | 6 | 8 | 9 | 10 | 32845 => 3,
            5 => ifd.uint(334).map(|n| n as usize).unwrap_or(4),
            _ => 1,
        }
        .min(spp);
        let extra = ifd.uints(338).unwrap_or_default();
        let mut alpha = match extra.first() {
            _ if spp <= colors => Alpha::None,
            Some(1) => Alpha::Associated,
            Some(2) => Alpha::Unassociated,
            _ => Alpha::None,
        };
        // libtiff: RGB with four samples and no ExtraSamples has (associated) alpha.
        if extra.is_empty() && photometric == 2 && spp == 4 {
            alpha = Alpha::Associated;
        }
        let tiled = ifd.get(324).is_some() || ifd.get(322).is_some();
        let (chunk_w, chunk_h, offsets, counts) = if tiled {
            let tw = ifd.uint(322).ok_or("tiled page without TileWidth")? as u32;
            let th = ifd.uint(323).ok_or("tiled page without TileLength")? as u32;
            if tw == 0 || th == 0 {
                return Err("tile size is 0".into());
            }
            (tw, th, ifd.uints(324).unwrap_or_default(), ifd.uints(325).unwrap_or_default())
        } else {
            let rows = match ifd.uint(278) {
                Some(0) | None => height,
                Some(r) => r.min(height as u64) as u32,
            };
            (width, rows, ifd.uints(273).unwrap_or_default(), ifd.uints(279).unwrap_or_default())
        };
        if offsets.is_empty() {
            return Err("the page has no strip or tile offsets".into());
        }
        let colormap = if photometric == 3 { ifd.uints(320).map(|v| v.into_iter().map(|x| x as u16).collect()) } else { None };
        let sub = ifd.uints(530).unwrap_or_default();
        let subsampling = if photometric == 6 && !matches!(compression, 6 | 7) {
            (sub.first().copied().unwrap_or(2).clamp(1, 4) as u32, sub.get(1).copied().unwrap_or(2).clamp(1, 4) as u32)
        } else {
            (1, 1)
        };
        let coefficients = match ifd.floats(529) {
            Some(v) if v.len() >= 3 && v[1] != 0.0 => [v[0], v[1], v[2]],
            _ => [0.299, 0.587, 0.114],
        };
        let reference = match ifd.floats(532) {
            Some(v) if v.len() >= 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
            _ if photometric == 6 => [0.0, 255.0, 128.0, 255.0, 128.0, 255.0],
            _ => [0.0, 255.0, 0.0, 255.0, 0.0, 255.0],
        };
        let white_point = match ifd.floats(318) {
            Some(v) if v.len() >= 2 && v[1] > 0.0 => [v[0], v[1]],
            _ => [0.3457, 0.3585], // D50
        };
        Ok(Layout {
            width,
            height,
            spp,
            bits,
            format,
            photometric,
            compression,
            planar: ifd.uint(284) == Some(2) && spp > 1,
            predictor: ifd.uint(317).unwrap_or(1) as u16,
            lsb_first: ifd.uint(266) == Some(2),
            orientation: ifd.uint(274).unwrap_or(1).clamp(1, 8) as u16,
            tiled,
            chunk_w,
            chunk_h,
            offsets,
            counts,
            colormap,
            colors,
            alpha,
            subsampling,
            coefficients,
            reference,
            white_point,
            jpeg_tables: ifd.get(347).map(|e| e.data.clone()),
            t4_options: ifd.uint(292).unwrap_or(0) as u32,
        })
    }

    /// The pixels come out of a JPEG decoder (new- or old-style): YCbCr is converted with JPEG's fixed formula.
    fn jpeg(&self) -> bool {
        matches!(self.compression, 6 | 7)
    }

    fn elem(&self) -> Elem {
        if matches!(self.compression, 6 | 7 | 50001) || (self.photometric == 6 && self.subsampling != (1, 1)) {
            return Elem::U8;
        }
        if self.compression == 34676 {
            return Elem::F32;
        }
        match (self.format, self.bits) {
            (3, 64) => Elem::F64,
            (3, _) => Elem::F32,
            (2, 0..=8) => Elem::I8,
            (2, 9..=16) => Elem::I16,
            (2, 17..=32) => Elem::I32,
            (2, _) => Elem::I64,
            (_, 0..=8) => Elem::U8,
            (_, 9..=16) => Elem::U16,
            (_, 17..=32) => Elem::U32,
            _ => Elem::U64,
        }
    }

    /// Samples per pixel of the decoded samples (LogLuv becomes XYZ, LogL Y).
    fn spp_out(&self) -> usize {
        match (self.compression, self.photometric) {
            (34676, 32845) => 3,
            (34676, _) => 1,
            _ => self.spp,
        }
    }

    fn chunks_across(&self) -> u32 {
        if self.tiled { self.width.div_ceil(self.chunk_w) } else { 1 }
    }
    fn chunks_down(&self) -> u32 {
        self.height.div_ceil(self.chunk_h)
    }
}

/// Decoded bytes of one strip or tile, and how they are stored.
struct Chunk {
    bytes: Vec<u8>,
    /// Pixels per row, and rows.
    width: u32,
    rows: u32,
    bits: u16,
    spp: usize,
    float: bool,
    little: bool,
}

impl Chunk {
    fn row_bytes(&self) -> usize {
        (self.width as usize * self.spp * self.bits as usize).div_ceil(8)
    }
    fn pixels(bytes: Vec<u8>, width: u32, rows: u32, spp: usize) -> Chunk {
        Chunk { bytes, width, rows, bits: 8, spp, float: false, little: true }
    }
}

/// An open TIFF file. It owns a copy of the bytes; dropping it frees everything.
pub struct TiffFile {
    data: Vec<u8>,
    header: Header,
    /// Main pages first, then SubIFDs as they are asked for. Indices into this list are page handles.
    ifds: Vec<Ifd>,
    page_count: u32,
    layouts: Vec<Option<Layout>>,
    subs: Vec<Option<Vec<u32>>>,
    max_pixels: u64,
}

/// Default for [`TiffFile::set_max_pixels`]: 2^28 pixels (a 1 GiB RGBA buffer).
pub const DEFAULT_MAX_PIXELS: u64 = 1 << 28;

impl TiffFile {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        let header = Header::read(&data)?;
        let ifds = header.chain(&data, header.first);
        if ifds.is_empty() {
            return Err("the TIFF file has no readable directory".into());
        }
        let n = ifds.len();
        Ok(TiffFile {
            data,
            header,
            ifds,
            page_count: n as u32,
            layouts: vec![None; n],
            subs: vec![None; n],
            max_pixels: DEFAULT_MAX_PIXELS,
        })
    }

    /// Largest region (in pixels) a decode may produce; larger ones fail instead of allocating.
    pub fn set_max_pixels(&mut self, max: u64) {
        self.max_pixels = max.max(1);
    }

    pub fn page_count(&self) -> u32 {
        self.page_count
    }

    /// The directory of a page handle.
    pub fn ifd(&self, page: u32) -> Result<&Ifd> {
        self.ifds.get(page as usize).ok_or_else(|| format!("page {page} is out of range (the file has {} pages)", self.page_count))
    }

    /// Handles of the SubIFD images of a page (reduced resolutions, thumbnails...), in order.
    pub fn sub_pages(&mut self, page: u32) -> Result<Vec<u32>> {
        let index = page as usize;
        self.ifd(page)?;
        if let Some(subs) = &self.subs[index] {
            return Ok(subs.clone());
        }
        let offsets = self.ifds[index].uints(330).unwrap_or_default();
        let mut handles = Vec::new();
        for offset in offsets {
            for ifd in self.header.chain(&self.data, offset) {
                if let Some(existing) = self.ifds.iter().position(|i| i.offset == ifd.offset) {
                    if !handles.contains(&(existing as u32)) && existing != index {
                        handles.push(existing as u32);
                    }
                    continue;
                }
                self.ifds.push(ifd);
                self.layouts.push(None);
                self.subs.push(None);
                handles.push(self.ifds.len() as u32 - 1);
            }
        }
        self.subs[index] = Some(handles.clone());
        Ok(handles)
    }

    fn layout(&mut self, page: u32) -> Result<&Layout> {
        let index = page as usize;
        if index >= self.layouts.len() {
            return Err(format!("page {page} is out of range (the file has {} pages)", self.page_count));
        }
        if self.layouts[index].is_none() {
            self.layouts[index] = Some(Layout::read(&self.ifds[index])?);
        }
        Ok(self.layouts[index].as_ref().unwrap())
    }

    /// Stored page size from the directory (nothing is decoded).
    pub fn page_size(&mut self, page: u32) -> Result<(u32, u32)> {
        let l = self.layout(page)?;
        Ok((l.width, l.height))
    }

    /// Page size as `decode_with` renders it with this orientation handling.
    pub fn display_size(&mut self, page: u32, orientation: Orientation) -> Result<(u32, u32)> {
        let l = self.layout(page)?;
        Ok(if orientation == Orientation::Apply && l.orientation >= 5 { (l.height, l.width) } else { (l.width, l.height) })
    }

    /// The whole page as RGBA, Orientation applied.
    pub fn decode(&mut self, page: u32) -> Result<Page> {
        self.decode_with(page, &DecodeOptions::default())
    }

    /// RGBA of a page or of a region of it (in displayed coordinates).
    pub fn decode_with(&mut self, page: u32, options: &DecodeOptions) -> Result<Page> {
        let layout = self.layout(page)?.clone();
        let orientation = match options.orientation {
            Orientation::Apply => layout.orientation,
            Orientation::Libtiff => match layout.orientation {
                5 => 1,
                6 => 2,
                7 => 3,
                8 => 4,
                o => o,
            },
            Orientation::Ignore => 1,
        };
        let (dw, dh) = if orientation >= 5 { (layout.height, layout.width) } else { (layout.width, layout.height) };
        let shown = options.region.unwrap_or(Rect { x: 0, y: 0, width: dw, height: dh });
        check_region(&shown, dw, dh)?;
        let stored = stored_rect(&shown, orientation, layout.width, layout.height);
        let (samples, spp) = self.read_region(&layout, &stored)?;
        let rgba = to_rgba(&layout, &samples, spp, stored.width, stored.height)?;
        let (rgba, width, height) = orient(rgba, stored.width, stored.height, orientation);
        Ok(Page { width, height, rgba })
    }

    /// Samples of a page (or a region, in stored coordinates) for processing: chunky, one element per sample, stored
    /// row order (Orientation is not applied). 1 to 7-bit samples get a byte each; WhiteIsZero is inverted (0 is
    /// black); palette pages give indices; associated alpha is divided out; YCbCr (JPEG or not) is given as RGB;
    /// LogLuv as CIE XYZ floats and LogL as Y.
    pub fn decode_samples(&mut self, page: u32, region: Option<Rect>) -> Result<Raster> {
        let layout = self.layout(page)?.clone();
        let rect = region.unwrap_or(Rect { x: 0, y: 0, width: layout.width, height: layout.height });
        check_region(&rect, layout.width, layout.height)?;
        let (mut samples, spp) = self.read_region(&layout, &rect)?;
        if layout.photometric == 0 {
            invert(&mut samples, layout.bits, spp, layout.colors);
        }
        if layout.photometric == 6 {
            if let Samples::U8(d) = &mut samples {
                if spp >= 3 && layout.jpeg() {
                    let t = libjpeg_tables();
                    for p in d.chunks_exact_mut(spp) {
                        let rgb = t.rgb(p);
                        p[..3].copy_from_slice(&rgb);
                    }
                } else if spp >= 3 {
                    for p in d.chunks_exact_mut(spp) {
                        let rgb = ycbcr(&layout, p);
                        p[..3].copy_from_slice(&rgb);
                    }
                }
            }
        }
        if layout.alpha == Alpha::Associated {
            unassociate(&mut samples, spp, layout.colors);
        }
        Ok(Raster { width: rect.width, height: rect.height, samples_per_pixel: spp, data: samples })
    }

    /// Samples of a stored-coordinates rectangle, chunky.
    fn read_region(&self, l: &Layout, rect: &Rect) -> Result<(Samples, usize)> {
        let pixels = rect.width as u64 * rect.height as u64;
        if pixels > self.max_pixels {
            return Err(format!(
                "the region has {pixels} pixels, more than the limit of {} (decode a smaller region)",
                self.max_pixels
            ));
        }
        let spp = l.spp_out();
        let mut out = new_samples(l.elem(), pixels as usize * spp);

        if l.compression == 6 {
            let chunk = self.old_jpeg(l)?;
            put(&mut out, spp, rect, &chunk, 0, 0, None);
            return Ok((out, spp));
        }

        let planes = if l.planar { l.spp } else { 1 };
        let across = l.chunks_across();
        let down = l.chunks_down();
        let (first_col, last_col) = if l.tiled { (rect.x / l.chunk_w, (rect.x + rect.width - 1) / l.chunk_w) } else { (0, 0) };
        let (first_row, last_row) = (rect.y / l.chunk_h, (rect.y + rect.height - 1) / l.chunk_h);
        for plane in 0..planes {
            for cy in first_row..=last_row.min(down - 1) {
                for cx in first_col..=last_col.min(across - 1) {
                    let index = plane as u64 * across as u64 * down as u64 + cy as u64 * across as u64 + cx as u64;
                    let x0 = cx * l.chunk_w;
                    let y0 = cy * l.chunk_h;
                    let rows = if l.tiled { l.chunk_h } else { l.chunk_h.min(l.height - y0) };
                    let Some(chunk) = self.chunk(l, index as usize, l.chunk_w, rows)? else { continue };
                    put(&mut out, spp, rect, &chunk, x0, y0, l.planar.then_some(plane));
                }
            }
        }
        Ok((out, spp))
    }

    /// Decodes one strip or tile (`None` when the file has no data for it).
    fn chunk(&self, l: &Layout, index: usize, width: u32, rows: u32) -> Result<Option<Chunk>> {
        let (Some(&offset), Some(&count)) = (l.offsets.get(index), l.counts.get(index)) else { return Ok(None) };
        let start = (offset as usize).min(self.data.len());
        let end = start.saturating_add(count as usize).min(self.data.len());
        if end <= start {
            return Ok(None);
        }
        let mut input = Cow::Borrowed(&self.data[start..end]);
        if l.lsb_first {
            input = Cow::Owned(input.iter().map(|b| b.reverse_bits()).collect());
        }
        let spp = if l.planar { 1 } else { l.spp };
        let mut chunk = Chunk { bytes: Vec::new(), width, rows, bits: l.bits, spp, float: l.format == 3, little: self.header.little };
        let (sh, sv) = l.subsampling;
        let subsampled = l.photometric == 6 && (sh, sv) != (1, 1) && !l.planar;
        let expected = if subsampled {
            width.div_ceil(sh) as usize * rows.div_ceil(sv) as usize * (sh * sv + 2) as usize
        } else {
            chunk.row_bytes().checked_mul(rows as usize).ok_or("chunk too large")?
        };
        if expected > 1 << 31 {
            return Err("a strip or tile is larger than 2 GiB".into());
        }

        chunk.bytes = match l.compression {
            1 => {
                let mut v = input.into_owned();
                v.truncate(expected);
                v
            }
            2..=4 => {
                if l.bits != 1 || spp != 1 {
                    return Err("unsupported: CCITT page with more than 1 bit per pixel".into());
                }
                let scheme = match l.compression {
                    2 => Scheme::ModifiedHuffman,
                    3 => Scheme::Group3 { options: l.t4_options },
                    _ => Scheme::Group4,
                };
                let mut out = vec![0u8; expected];
                ccitt::decode_strip(scheme, &input, width, rows, &mut out);
                out
            }
            5 => codec::lzw(&input, expected),
            8 | 32946 => codec::deflate(&input, expected),
            32773 => codec::packbits(&input, expected),
            #[cfg(feature = "zstd")]
            50000 => codec::zstd(&input, expected)?,
            #[cfg(feature = "lzma")]
            34925 => codec::lzma(&input, expected),
            #[cfg(feature = "jpeg")]
            7 => {
                let limit = (width as usize * rows as usize * 4).max(expected) + 4096;
                let (pixels, comps, w, h) = codec::jpeg_chunk(&input, l.jpeg_tables.as_deref(), limit)?;
                return Ok(Some(Chunk::pixels(pixels, w, h, comps)));
            }
            #[cfg(feature = "webp")]
            50001 => {
                let (pixels, channels, w) = codec::webp(&input, width as usize * rows as usize * 4)?;
                let h = (pixels.len() / (w as usize * channels).max(1)) as u32;
                return Ok(Some(Chunk::pixels(pixels, w, h, channels)));
            }
            34676 => {
                let log_l = l.photometric != 32845;
                let values = codec::sgilog(&input, width as usize, rows as usize, if log_l { 2 } else { 4 });
                let mut bytes = Vec::with_capacity(values.len() * if log_l { 4 } else { 12 });
                for v in values {
                    if log_l {
                        bytes.extend_from_slice(&codec::log_l16(v).to_le_bytes());
                    } else {
                        codec::log_luv32(v).iter().for_each(|c| bytes.extend_from_slice(&c.to_le_bytes()));
                    }
                }
                let spp = if log_l { 1 } else { 3 };
                return Ok(Some(Chunk { bytes, width, rows, bits: 32, spp, float: true, little: true }));
            }
            other => return Err(format!("unsupported compression: {}", compression_name(other))),
        };

        if subsampled {
            chunk.bytes = upsample_ycbcr(&chunk.bytes, width, rows, sh, sv);
            chunk.spp = 3;
            chunk.bits = 8;
            return Ok(Some(chunk));
        }
        if chunk.bytes.len() < expected {
            chunk.bytes.resize(expected, 0);
        }
        match l.predictor {
            2 => undo_horizontal(&mut chunk),
            3 => undo_float(&mut chunk)?,
            _ => {}
        }
        Ok(Some(chunk))
    }

    /// An old-style JPEG page (compression 6), decoded whole.
    #[cfg(feature = "jpeg")]
    fn old_jpeg(&self, l: &Layout) -> Result<Chunk> {
        let ifd = self.ifds.iter().find(|i| i.uints(273).unwrap_or_default() == l.offsets).ok_or("page not found")?;
        let data = &self.data;
        let slice = |o: u64, n: usize| -> &[u8] {
            let s = (o as usize).min(data.len());
            &data[s..s.saturating_add(n).min(data.len())]
        };
        let strips: Vec<u8> = l.offsets.iter().zip(&l.counts).flat_map(|(&o, &c)| slice(o, c as usize).iter().copied()).collect();
        let limit = l.width as usize * l.height as usize * 4 + 4096;
        let stream = match ifd.uint(513) {
            Some(at) if (at as usize) < data.len() && at > 0 => {
                let len = ifd.uint(514).map(|n| n as usize).unwrap_or(data.len() - at as usize);
                let jif = slice(at, len);
                if codec::has_scan(jif) {
                    jif.to_vec()
                } else {
                    let head = jif.strip_suffix(&[0xFF, 0xD9]).unwrap_or(jif);
                    [head, &strips, &[0xFF, 0xD9]].concat()
                }
            }
            _ => {
                let tables = |tag: u16, max: usize| -> Vec<&[u8]> {
                    ifd.uints(tag).unwrap_or_default().into_iter().map(|o| slice(o, max)).collect()
                };
                let sub = ifd.uints(530).unwrap_or_default();
                let header = codec::old_jpeg_header(&codec::OldJpeg {
                    width: l.width,
                    height: l.height,
                    components: l.spp.min(4),
                    sampling: if l.photometric == 6 {
                        (sub.first().copied().unwrap_or(2) as u8, sub.get(1).copied().unwrap_or(2) as u8)
                    } else {
                        (1, 1)
                    },
                    restart: ifd.uint(515).unwrap_or(0) as u16,
                    qtables: tables(519, 64),
                    dctables: tables(520, 16 + 256),
                    actables: tables(521, 16 + 256),
                })?;
                [header.as_slice(), &strips, &[0xFF, 0xD9]].concat()
            }
        };
        let (pixels, comps, w, h) = codec::jpeg(stream, limit)?;
        Ok(Chunk::pixels(pixels, w, h, comps))
    }

    #[cfg(not(feature = "jpeg"))]
    fn old_jpeg(&self, _: &Layout) -> Result<Chunk> {
        Err("unsupported compression: old-style JPEG (this build has no JPEG support)".into())
    }
}

fn check_region(r: &Rect, width: u32, height: u32) -> Result<()> {
    if r.width == 0 || r.height == 0 || r.x as u64 + r.width as u64 > width as u64 || r.y as u64 + r.height as u64 > height as u64 {
        return Err(format!("region {}x{} at ({}, {}) is outside the {width}x{height} page", r.width, r.height, r.x, r.y));
    }
    Ok(())
}

pub fn compression_name(code: u16) -> String {
    match code {
        6 => "old-style JPEG".into(),
        7 => "JPEG (this build has no JPEG support)".into(),
        34677 => "SGILog24".into(),
        34887 => "LERC".into(),
        34925 => "LZMA (not in this build)".into(),
        50000 => "ZSTD (not in this build)".into(),
        50001 => "WebP (not in this build)".into(),
        50002 | 52546 => "JPEG XL".into(),
        _ => format!("code {code}"),
    }
}

fn new_samples(elem: Elem, n: usize) -> Samples {
    match elem {
        Elem::U8 => Samples::U8(vec![0; n]),
        Elem::U16 => Samples::U16(vec![0; n]),
        Elem::U32 => Samples::U32(vec![0; n]),
        Elem::U64 => Samples::U64(vec![0; n]),
        Elem::I8 => Samples::I8(vec![0; n]),
        Elem::I16 => Samples::I16(vec![0; n]),
        Elem::I32 => Samples::I32(vec![0; n]),
        Elem::I64 => Samples::I64(vec![0; n]),
        Elem::F32 => Samples::F32(vec![0.0; n]),
        Elem::F64 => Samples::F64(vec![0.0; n]),
    }
}

/// Raw bits of sample `k` of a row.
#[inline]
fn sample_bits(row: &[u8], k: usize, bits: u16, little: bool) -> u64 {
    match bits {
        8 => row.get(k).copied().unwrap_or(0) as u64,
        16 | 24 | 32 | 64 => {
            let n = bits as usize / 8;
            let Some(b) = row.get(k * n..k * n + n) else { return 0 };
            let mut v = 0u64;
            if little {
                for &x in b.iter().rev() {
                    v = (v << 8) | x as u64;
                }
            } else {
                for &x in b {
                    v = (v << 8) | x as u64;
                }
            }
            v
        }
        _ => {
            // Packed MSB first (any bit depth up to 64).
            let start = k * bits as usize;
            let mut v = 0u64;
            for i in 0..bits as usize {
                let bit = start + i;
                let byte = row.get(bit / 8).copied().unwrap_or(0);
                v = (v << 1) | ((byte >> (7 - bit % 8)) & 1) as u64;
            }
            v
        }
    }
}

fn half_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x3ff) as u32;
    let bits = match exp {
        0 if mant == 0 => sign,
        0 => {
            let mut e: u32 = 127 - 15 + 1;
            let mut m = mant;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((m & 0x3ff) << 13)
        }
        31 => sign | 0x7f80_0000 | (mant << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (mant << 13),
    };
    f32::from_bits(bits)
}

/// libtiff's 24-bit float: sign, 7-bit exponent (bias 63), 16-bit mantissa.
fn fp24_to_f32(v: u32) -> f32 {
    let sign = (v >> 23) & 1;
    let exp = (v >> 16) & 0x7f;
    let mant = v & 0xffff;
    if exp == 0 && mant == 0 {
        return if sign == 1 { -0.0 } else { 0.0 };
    }
    let value = (1.0 + mant as f64 / 65536.0) * 2f64.powi(exp as i32 - 63);
    (if sign == 1 { -value } else { value }) as f32
}

fn to_float(raw: u64, bits: u16) -> f64 {
    match bits {
        16 => half_to_f32(raw as u16) as f64,
        24 => fp24_to_f32(raw as u32) as f64,
        64 => f64::from_bits(raw),
        _ => f32::from_bits(raw as u32) as f64,
    }
}

fn sign_extend(raw: u64, bits: u16) -> i64 {
    if bits >= 64 {
        raw as i64
    } else {
        let shift = 64 - bits as u32;
        ((raw << shift) as i64) >> shift
    }
}

/// Copies the part of a chunk inside `rect` into the region's samples. `plane`: the sample a planar chunk holds.
fn put(out: &mut Samples, spp: usize, rect: &Rect, c: &Chunk, x0: u32, y0: u32, plane: Option<usize>) {
    if plane.is_some_and(|p| p >= spp) {
        return;
    }
    let row_bytes = c.row_bytes();
    let (rx0, ry0) = (rect.x as i64, rect.y as i64);
    let x_from = (x0 as i64).max(rx0);
    let x_to = (x0 as i64 + c.width as i64).min(rx0 + rect.width as i64);
    let y_from = (y0 as i64).max(ry0);
    let y_to = (y0 as i64 + c.rows as i64).min(ry0 + rect.height as i64);
    if x_from >= x_to || y_from >= y_to || row_bytes == 0 {
        return;
    }
    let samples = if plane.is_some() { 1 } else { c.spp.min(spp) };
    let width = rect.width as usize;
    let bits = c.bits;
    let float = c.float;

    macro_rules! fill {
        ($v:expr, $conv:expr) => {{
            for y in y_from..y_to {
                let start = (y - y0 as i64) as usize * row_bytes;
                let Some(row) = c.bytes.get(start..start + row_bytes) else { break };
                let dst_row = (y - ry0) as usize * width;
                for x in x_from..x_to {
                    let px = (x - x0 as i64) as usize;
                    let dst = (dst_row + (x - rx0) as usize) * spp;
                    for s in 0..samples {
                        let raw = sample_bits(row, px * c.spp + s, bits, c.little);
                        $v[dst + plane.unwrap_or(s)] = $conv(raw);
                    }
                }
            }
        }};
    }

    match out {
        Samples::U8(v) if bits == 8 && plane.is_none() && c.spp == spp => {
            // Fast path: whole pixel runs are copied.
            for y in y_from..y_to {
                let start = (y - y0 as i64) as usize * row_bytes;
                let Some(row) = c.bytes.get(start..start + row_bytes) else { break };
                let src = (x_from - x0 as i64) as usize * spp..(x_to - x0 as i64) as usize * spp;
                let dst = ((y - ry0) as usize * width + (x_from - rx0) as usize) * spp;
                v[dst..dst + src.len()].copy_from_slice(&row[src]);
            }
        }
        Samples::U8(v) if matches!(bits, 1 | 2 | 4) && plane.is_none() && c.spp == spp => {
            // Fast path: packed samples, unpacked a byte at a time.
            let log = bits.trailing_zeros() as usize; // 0, 1, 2
            let per_byte_log = 3 - log;
            let mask = (1u8 << bits) - 1;
            let first = (x_from - x0 as i64) as usize * spp;
            let count = (x_to - x_from) as usize * spp;
            for y in y_from..y_to {
                let start = (y - y0 as i64) as usize * row_bytes;
                let Some(row) = c.bytes.get(start..start + row_bytes) else { break };
                let dst = ((y - ry0) as usize * width + (x_from - rx0) as usize) * spp;
                let out = &mut v[dst..dst + count];
                if bits == 1 && first % 8 == 0 {
                    // Whole bytes to eight samples each.
                    let (whole, tail) = out.split_at_mut(count & !7);
                    for (eight, &b) in whole.chunks_exact_mut(8).zip(&row[first / 8..]) {
                        for (j, o) in eight.iter_mut().enumerate() {
                            *o = (b >> (7 - j)) & 1;
                        }
                    }
                    let base = first + (count & !7);
                    for (i, o) in tail.iter_mut().enumerate() {
                        let k = base + i;
                        *o = (row[k >> 3] >> (7 - (k & 7))) & 1;
                    }
                    continue;
                }
                for (i, o) in out.iter_mut().enumerate() {
                    let k = first + i;
                    let shift = 8 - (bits as usize) * ((k & ((1 << per_byte_log) - 1)) + 1);
                    *o = (row[k >> per_byte_log] >> shift) & mask;
                }
            }
        }
        Samples::U8(v) => fill!(v, |r: u64| r as u8),
        Samples::U16(v) => fill!(v, |r: u64| r as u16),
        Samples::U32(v) => fill!(v, |r: u64| r as u32),
        Samples::U64(v) => fill!(v, |r: u64| r),
        Samples::I8(v) => fill!(v, |r: u64| sign_extend(r, bits) as i8),
        Samples::I16(v) => fill!(v, |r: u64| sign_extend(r, bits) as i16),
        Samples::I32(v) => fill!(v, |r: u64| sign_extend(r, bits) as i32),
        Samples::I64(v) => fill!(v, |r: u64| sign_extend(r, bits)),
        Samples::F32(v) => fill!(v, |r: u64| if float { to_float(r, bits) as f32 } else { r as f32 }),
        Samples::F64(v) => fill!(v, |r: u64| if float { to_float(r, bits) } else { r as f64 }),
    }
}

/// Predictor 2: horizontal differencing, per row, for 8, 16, 32 and 64-bit samples.
fn undo_horizontal(c: &mut Chunk) {
    let row_bytes = c.row_bytes();
    let spp = c.spp;
    let little = c.little;
    /// Running sums of `N` interleaved byte samples, without bounds checks in the loop.
    fn bytes<const N: usize>(row: &mut [u8]) {
        let Some((head, rest)) = row.split_first_chunk_mut::<N>() else { return };
        let mut acc = *head;
        for px in rest.chunks_exact_mut(N) {
            for s in 0..N {
                acc[s] = acc[s].wrapping_add(px[s]);
                px[s] = acc[s];
            }
        }
    }
    match c.bits {
        8 => {
            for row in c.bytes.chunks_exact_mut(row_bytes) {
                match spp {
                    1 => bytes::<1>(row),
                    2 => bytes::<2>(row),
                    3 => bytes::<3>(row),
                    4 => bytes::<4>(row),
                    _ => {
                        for i in spp..row.len() {
                            row[i] = row[i].wrapping_add(row[i - spp]);
                        }
                    }
                }
            }
        }
        16 => {
            let get = |b: &[u8]| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) };
            let set = |b: &mut [u8], v: u16| b.copy_from_slice(&if little { v.to_le_bytes() } else { v.to_be_bytes() });
            for row in c.bytes.chunks_exact_mut(row_bytes) {
                let stride = 2 * spp;
                for i in (stride..row.len() - row.len() % 2).step_by(2) {
                    let v = get(&row[i..i + 2]).wrapping_add(get(&row[i - stride..i - stride + 2]));
                    set(&mut row[i..i + 2], v);
                }
            }
        }
        32 | 64 => {
            let n = c.bits as usize / 8;
            let mask = if c.bits == 64 { u64::MAX } else { (1u64 << c.bits) - 1 };
            for row in c.bytes.chunks_exact_mut(row_bytes) {
                let count = row.len() / n;
                for k in spp..count {
                    let prev = sample_bits(row, k - spp, c.bits, little);
                    let cur = sample_bits(row, k, c.bits, little);
                    let v = cur.wrapping_add(prev) & mask;
                    for (i, b) in row[k * n..k * n + n].iter_mut().enumerate() {
                        let shift = if little { 8 * i } else { 8 * (n - 1 - i) };
                        *b = (v >> shift) as u8;
                    }
                }
            }
        }
        _ => {}
    }
}

/// Predictor 3 (floating point): byte planes, most significant first, horizontally differenced. The result is
/// little-endian whatever the file's byte order.
fn undo_float(c: &mut Chunk) -> Result<()> {
    if !c.float || c.bits % 8 != 0 {
        return Err("floating point predictor on non-float samples".into());
    }
    let bps = c.bits as usize / 8;
    let wc = c.width as usize * c.spp;
    let row_bytes = wc * bps;
    let spp = c.spp;
    let mut tmp = vec![0u8; row_bytes];
    for row in c.bytes.chunks_exact_mut(row_bytes) {
        for i in spp..row.len() {
            row[i] = row[i].wrapping_add(row[i - spp]);
        }
        tmp.copy_from_slice(row);
        for k in 0..wc {
            for b in 0..bps {
                row[k * bps + b] = tmp[(bps - 1 - b) * wc + k];
            }
        }
    }
    c.little = true;
    Ok(())
}

/// YCbCr data units (h x v luma samples, then Cb and Cr) to one Y, Cb, Cr triple per pixel.
fn upsample_ycbcr(input: &[u8], width: u32, rows: u32, h: u32, v: u32) -> Vec<u8> {
    let (w, r) = (width as usize, rows as usize);
    let (h, v) = (h as usize, v as usize);
    let unit = h * v + 2;
    let across = w.div_ceil(h);
    let mut out = vec![0u8; w * r * 3];
    for uy in 0..r.div_ceil(v) {
        for ux in 0..across {
            let Some(u) = input.get((uy * across + ux) * unit..(uy * across + ux + 1) * unit) else { return out };
            let (cb, cr) = (u[h * v], u[h * v + 1]);
            for j in 0..v {
                for i in 0..h {
                    let (x, y) = (ux * h + i, uy * v + j);
                    if x < w && y < r {
                        out[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[u[j * h + i], cb, cr]);
                    }
                }
            }
        }
    }
    out
}

/// WhiteIsZero samples to BlackIsZero (colour channels only).
fn invert(s: &mut Samples, bits: u16, spp: usize, colors: usize) {
    let max = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 };
    macro_rules! inv {
        ($v:expr, $f:expr) => {
            if colors >= spp {
                $v.iter_mut().for_each(|x| *x = $f(*x));
            } else {
                for px in $v.chunks_exact_mut(spp) {
                    px[..colors].iter_mut().for_each(|x| *x = $f(*x));
                }
            }
        };
    }
    match s {
        Samples::U8(v) => inv!(v, |x: u8| (max as u8).wrapping_sub(x)),
        Samples::U16(v) => inv!(v, |x: u16| (max as u16).wrapping_sub(x)),
        Samples::U32(v) => inv!(v, |x: u32| (max as u32).wrapping_sub(x)),
        Samples::U64(v) => inv!(v, |x: u64| max.wrapping_sub(x)),
        Samples::F32(v) => inv!(v, |x: f32| 1.0 - x),
        Samples::F64(v) => inv!(v, |x: f64| 1.0 - x),
        _ => {}
    }
}

/// Associated (premultiplied) alpha divided out of the colour channels: colour = round(colour * max / alpha).
fn unassociate(s: &mut Samples, spp: usize, colors: usize) {
    if spp <= colors {
        return;
    }
    macro_rules! un {
        ($v:expr, $max:expr, $t:ty) => {
            for px in $v.chunks_exact_mut(spp) {
                let a = px[colors] as f64;
                for c in &mut px[..colors] {
                    *c = if a == 0.0 { 0 } else { ((*c as f64) * $max / a).round().min($max) as $t };
                }
            }
        };
    }
    match s {
        Samples::U8(v) => un!(v, 255.0, u8),
        Samples::U16(v) => un!(v, 65535.0, u16),
        _ => {}
    }
}

/// libtiff's YCbCr to RGB (TIFFYCbCrToRGB with the page's coefficients and ReferenceBlackWhite), or JPEG's fixed
/// full-range BT.601 for JPEG data.
/// libjpeg's fixed-point YCbCr -> RGB tables (jdcolor.c): how LibTIFF's JPEG codec converts.
struct LibjpegTables {
    cr_r: [i32; 256],
    cb_b: [i32; 256],
    cr_g: [i32; 256],
    cb_g: [i32; 256],
}

impl LibjpegTables {
    #[inline]
    fn rgb(&self, p: &[u8]) -> [u8; 3] {
        let (y, cb, cr) = (p[0] as i32, p[1] as usize, p[2] as usize);
        let clamp = |v: i32| v.clamp(0, 255) as u8;
        [clamp(y + self.cr_r[cr]), clamp(y + ((self.cb_g[cb] + self.cr_g[cr]) >> 16)), clamp(y + self.cb_b[cb])]
    }
}

fn libjpeg_tables() -> &'static LibjpegTables {
    static TABLES: std::sync::OnceLock<LibjpegTables> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        const ONE_HALF: i32 = 1 << 15;
        let fix = |x: f64| (x * 65536.0 + 0.5) as i32;
        let mut t = LibjpegTables { cr_r: [0; 256], cb_b: [0; 256], cr_g: [0; 256], cb_g: [0; 256] };
        for i in 0..256 {
            let x = i as i32 - 128;
            t.cr_r[i] = (fix(1.40200) * x + ONE_HALF) >> 16;
            t.cb_b[i] = (fix(1.77200) * x + ONE_HALF) >> 16;
            t.cr_g[i] = -fix(0.71414) * x;
            t.cb_g[i] = -fix(0.34414) * x + ONE_HALF;
        }
        t
    })
}

fn ycbcr(l: &Layout, p: &[u8]) -> [u8; 3] {
    if l.jpeg() {
        return libjpeg_tables().rgb(p);
    }
    let clamp = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    let rb = &l.reference;
    let code = |v: f64, black: f64, white: f64, range: f64| (v - black) * range / if white - black != 0.0 { white - black } else { 1.0 };
    let y = code(p[0] as f64, rb[0], rb[1], 255.0);
    let cb = code(p[1] as f64, rb[2], rb[3], 127.0);
    let cr = code(p[2] as f64, rb[4], rb[5], 127.0);
    let [lr, lg, lb] = l.coefficients;
    let r = y + (2.0 - 2.0 * lr) * cr;
    let b = y + (2.0 - 2.0 * lb) * cb;
    let g = y - (lb * (2.0 - 2.0 * lb) * cb + lr * (2.0 - 2.0 * lr) * cr) / lg;
    [clamp(r), clamp(g), clamp(b)]
}

/// Scales an n-bit sample to 8 bits.
#[inline]
pub(crate) fn scale(value: u32, bits: u8) -> u8 {
    match bits {
        8 => value as u8,
        1 => {
            if value != 0 {
                255
            } else {
                0
            }
        }
        _ => (value * 255 / ((1u32 << bits) - 1)) as u8,
    }
}

/// Every sample as 8 bits, the way libtiff's RGBA reading reduces it. `gray16`: 16-bit gray keeps the high byte
/// where colour (and gray with alpha) is rounded.
fn to_u8(s: &Samples, bits: u16, gray16: bool) -> Cow<'_, [u8]> {
    let round16 = |v: u16| ((v as u32 * 255 + 32767) / 65535) as u8;
    let scale_n = |v: u64, bits: u16| -> u8 {
        let max = if bits >= 64 { u64::MAX } else { (1u64 << bits) - 1 };
        ((v.min(max) as u128 * 255) / max as u128) as u8
    };
    let signed = |v: i64, bits: u16| -> u8 {
        let half = 1i128 << (bits.clamp(1, 64) - 1);
        (((v as i128 + half) * 255) / (2 * half - 1)).clamp(0, 255) as u8
    };
    let float = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match s {
        Samples::U8(v) if bits >= 8 => Cow::Borrowed(v),
        Samples::U8(v) => {
            let lut: Vec<u8> = (0..256u32).map(|x| if x < (1 << bits) { scale(x, bits as u8) } else { 255 }).collect();
            Cow::Owned(v.iter().map(|&x| lut[x as usize]).collect())
        }
        Samples::U16(v) if bits == 16 => Cow::Owned(v.iter().map(|&x| if gray16 { (x >> 8) as u8 } else { round16(x) }).collect()),
        Samples::U16(v) => Cow::Owned(v.iter().map(|&x| scale_n(x as u64, bits)).collect()),
        Samples::U32(v) if bits == 32 => Cow::Owned(v.iter().map(|&x| (x >> 24) as u8).collect()),
        Samples::U32(v) => Cow::Owned(v.iter().map(|&x| scale_n(x as u64, bits)).collect()),
        Samples::U64(v) => Cow::Owned(v.iter().map(|&x| scale_n(x, bits)).collect()),
        Samples::I8(v) => Cow::Owned(v.iter().map(|&x| signed(x as i64, bits)).collect()),
        Samples::I16(v) => Cow::Owned(v.iter().map(|&x| signed(x as i64, bits)).collect()),
        Samples::I32(v) => Cow::Owned(v.iter().map(|&x| signed(x as i64, bits)).collect()),
        Samples::I64(v) => Cow::Owned(v.iter().map(|&x| signed(x, bits)).collect()),
        Samples::F32(v) => Cow::Owned(v.iter().map(|&x| float(x as f64)).collect()),
        Samples::F64(v) => Cow::Owned(v.iter().map(|&x| float(x)).collect()),
    }
}

fn to_rgba(l: &Layout, s: &Samples, spp: usize, width: u32, height: u32) -> Result<Vec<u8>> {
    let pixels = width as usize * height as usize;
    let mut rgba = vec![0u8; pixels * 4];
    let alpha_at = (l.alpha != Alpha::None && spp > l.colors).then_some(l.colors);

    match l.photometric {
        3 => {
            let map = l.colormap.as_ref().ok_or("palette page without ColorMap")?;
            let bits = l.bits.min(16);
            let entries = 1usize << bits;
            if map.len() < entries * 3 {
                return Err("ColorMap is shorter than the bits per sample need".into());
            }
            // Like libtiff's checkcmap: a map whose values all fit in 8 bits is an old 8-bit map.
            let eight_bit = map[..entries * 3].iter().all(|&v| v < 256);
            let to8 = |v: u16| if eight_bit { v as u8 } else { (v >> 8) as u8 };
            let lut: Vec<[u8; 4]> = (0..entries).map(|i| [to8(map[i]), to8(map[entries + i]), to8(map[2 * entries + i]), 255]).collect();
            let index = |i: usize| -> usize {
                match s {
                    Samples::U8(v) => v[i * spp] as usize,
                    Samples::U16(v) => v[i * spp] as usize,
                    _ => 0,
                }
            };
            for (i, dst) in rgba.chunks_exact_mut(4).enumerate() {
                dst.copy_from_slice(&lut[index(i).min(entries - 1)]);
            }
            return Ok(rgba);
        }
        8..=10 => {
            lab_to_rgba(l, s, spp, &mut rgba);
            return Ok(rgba);
        }
        32844 | 32845 => {
            let Samples::F32(v) = s else { return Err("unsupported LogLuv data (only SGILog compression is)".into()) };
            let tone = |x: f64| if x <= 0.0 { 0 } else if x >= 1.0 { 255 } else { ((256.0 * x.sqrt()) as u32).min(255) as u8 };
            for (dst, p) in rgba.chunks_exact_mut(4).zip(v.chunks_exact(spp)) {
                let c = if spp >= 3 {
                    let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
                    [
                        tone(2.690 * x - 1.276 * y - 0.414 * z),
                        tone(-1.022 * x + 1.978 * y + 0.044 * z),
                        tone(0.061 * x - 0.224 * y + 1.163 * z),
                    ]
                } else {
                    let g = tone(p[0] as f64);
                    [g, g, g]
                };
                dst.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
            return Ok(rgba);
        }
        _ => {}
    }

    // Fast paths for the common 8-bit-or-less cases.
    if let Samples::U8(v) = s {
        if matches!(l.photometric, 0 | 1) && spp == 1 && l.bits <= 8 {
            let lut: Vec<[u8; 4]> = (0..256u32)
                .map(|x| {
                    let g = if l.bits >= 8 { x as u8 } else if x < (1 << l.bits) { scale(x, l.bits as u8) } else { 255 };
                    let g = if l.photometric == 0 { 255 - g } else { g };
                    [g, g, g, 255]
                })
                .collect();
            for (dst, &x) in rgba.chunks_exact_mut(4).zip(v.iter()) {
                dst.copy_from_slice(&lut[x as usize]);
            }
            return Ok(rgba);
        }
        if l.photometric == 6 && l.jpeg() && spp == 3 {
            let t = libjpeg_tables();
            for (dst, p) in rgba.chunks_exact_mut(4).zip(v.chunks_exact(3)) {
                let [r, g, b] = t.rgb(p);
                dst.copy_from_slice(&[r, g, b, 255]);
            }
            return Ok(rgba);
        }
        if l.photometric == 2 && l.bits == 8 && spp == 3 {
            for (dst, p) in rgba.chunks_exact_mut(4).zip(v.chunks_exact(3)) {
                dst.copy_from_slice(&[p[0], p[1], p[2], 255]);
            }
            return Ok(rgba);
        }
        if l.photometric == 2 && l.bits == 8 && spp == 4 && alpha_at == Some(3) && l.alpha != Alpha::Associated {
            rgba.copy_from_slice(&v[..pixels * 4]);
            return Ok(rgba);
        }
    }

    let gray16 = matches!(l.photometric, 0 | 1 | 4) && alpha_at.is_none();
    let mut eight = to_u8(s, l.bits, gray16);
    if l.photometric == 0 {
        for (i, v) in eight.to_mut().iter_mut().enumerate() {
            if i % spp < l.colors {
                *v = 255 - *v;
            }
        }
    }
    let alpha = |p: &[u8]| alpha_at.map_or(255, |a| p[a]);
    for (dst, p) in rgba.chunks_exact_mut(4).zip(eight.chunks_exact(spp)) {
        let px = match l.photometric {
            2 if spp >= 3 => [p[0], p[1], p[2], alpha(p)],
            6 if spp >= 3 => {
                let c = ycbcr(l, p);
                [c[0], c[1], c[2], alpha(p)]
            }
            5 if l.colors >= 4 => {
                let k = 255 - p[3] as u32;
                let c = |v: u8| ((k * (255 - v as u32)) / 255) as u8;
                [c(p[0]), c(p[1]), c(p[2]), alpha(p)]
            }
            5 => [255 - p[0], 255 - p[0], 255 - p[0], alpha(p)],
            _ => [p[0], p[0], p[0], alpha(p)],
        };
        dst.copy_from_slice(&px);
    }
    if l.alpha == Alpha::Associated && alpha_at.is_some() {
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            for c in &mut px[..3] {
                *c = if a == 0 { 0 } else { ((*c as u32 * 255 + a / 2) / a).min(255) as u8 };
            }
        }
    }
    Ok(rgba)
}

/// CIE L*a*b* (CIELab, ICCLab, ITULab) to RGB the way libtiff's TIFFCIELabToRGB does it (sRGB display).
fn lab_to_rgba(l: &Layout, s: &Samples, spp: usize, rgba: &mut [u8]) {
    let (wx, wy) = (l.white_point[0], l.white_point[1]);
    let y0 = 100.0f32;
    let x0 = (wx / wy * 100.0) as f32;
    let z0 = ((1.0 - wx - wy) / wy * 100.0) as f32;
    let range = 1500usize;
    let table: Vec<f32> = (0..=range).map(|i| 255.0 * ((i as f64 / range as f64).powf(1.0 / 2.4)) as f32).collect();
    let rstep = (100.0f32 - 1.0) / range as f32;
    let m = [[3.2410f32, -1.5374, -0.4986], [-0.9692, 1.8760, 0.0416], [0.0556, -0.2040, 1.0570]];
    let icc = l.photometric != 8;
    let get = |i: usize| -> (f32, f32, f32) {
        match s {
            Samples::U8(v) => {
                let p = &v[i * spp..i * spp + 3];
                let lv = p[0] as f32 * 100.0 / 255.0;
                if icc { (lv, p[1] as f32 - 128.0, p[2] as f32 - 128.0) } else { (lv, p[1] as i8 as f32, p[2] as i8 as f32) }
            }
            Samples::U16(v) => {
                let p = &v[i * spp..i * spp + 3];
                let lv = p[0] as f32 * 100.0 / 65535.0;
                if icc {
                    (lv, p[1] as f32 / 256.0 - 128.0, p[2] as f32 / 256.0 - 128.0)
                } else {
                    (lv, p[1] as i16 as f32 / 256.0, p[2] as i16 as f32 / 256.0)
                }
            }
            Samples::I8(v) => {
                let p = &v[i * spp..i * spp + 3];
                (p[0] as u8 as f32 * 100.0 / 255.0, p[1] as f32, p[2] as f32)
            }
            Samples::I16(v) => {
                let p = &v[i * spp..i * spp + 3];
                (p[0] as u16 as f32 * 100.0 / 65535.0, p[1] as f32 / 256.0, p[2] as f32 / 256.0)
            }
            Samples::F32(v) => {
                let p = &v[i * spp..i * spp + 3];
                (p[0], p[1], p[2])
            }
            _ => (0.0, 0.0, 0.0),
        }
    };
    for (i, dst) in rgba.chunks_exact_mut(4).enumerate() {
        if spp < 3 {
            break;
        }
        let (lv, a, b) = get(i);
        let (y, ft) = if lv < 8.856 {
            let y = lv * y0 / 903.292;
            (y, 7.787 * (y / y0) + 16.0 / 116.0)
        } else {
            let ft = (lv + 16.0) / 116.0;
            (y0 * ft * ft * ft, ft)
        };
        let t = a / 500.0 + ft;
        let x = if t < 0.2069 { x0 * (t - 0.13793) / 7.787 } else { x0 * t * t * t };
        let t = ft - b / 200.0;
        let z = if t < 0.2069 { z0 * (t - 0.13793) / 7.787 } else { z0 * t * t * t };
        let mut out = [0u8; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let v = (m[c][0] * x + m[c][1] * y + m[c][2] * z).clamp(1.0, 100.0);
            let i = (((v - 1.0) / rstep) as usize).min(range);
            *o = table[i].round() as u8;
        }
        dst.copy_from_slice(&[out[0], out[1], out[2], 255]);
    }
}

/// The stored rectangle that a displayed rectangle comes from.
fn stored_rect(r: &Rect, orientation: u16, width: u32, height: u32) -> Rect {
    let (x1, y1) = (r.x + r.width - 1, r.y + r.height - 1);
    let map = |x: u32, y: u32| -> (u32, u32) {
        match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (y, height - 1 - x),
            7 => (width - 1 - y, height - 1 - x),
            8 => (width - 1 - y, x),
            _ => (x, y),
        }
    };
    let (ax, ay) = map(r.x, r.y);
    let (bx, by) = map(x1, y1);
    Rect { x: ax.min(bx), y: ay.min(by), width: ax.abs_diff(bx) + 1, height: ay.abs_diff(by) + 1 }
}

/// Stored-order RGBA to displayed order. Returns the pixels and the displayed size.
fn orient(rgba: Vec<u8>, width: u32, height: u32, orientation: u16) -> (Vec<u8>, u32, u32) {
    if orientation <= 1 || orientation > 8 {
        return (rgba, width, height);
    }
    let (w, h) = (width as usize, height as usize);
    let (dw, dh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; rgba.len()];
    for y in 0..dh {
        for x in 0..dw {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let s = (sy * w + sx) * 4;
            let d = (y * dw + x) * 4;
            out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
    (out, dw as u32, dh as u32)
}
