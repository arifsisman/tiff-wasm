//! TIFF writing: lossless merging / splitting of existing TIFF pages, and encoding pixels as new pages.
//!
//! Output is little-endian, classic TIFF (up to 4 GiB) or BigTIFF. Page data is appended as pages are added; the
//! directories are written by [`TiffWriter::finish`], which also numbers the pages (PageNumber).

use std::io::Write;

use crate::codec;
use crate::decode::{err, Result};
use crate::ifd::{self, Entry, Header, Ifd};

/// A directory to write, with the directories it points to (SubIFDs, Exif, GPS, Interoperability).
#[derive(Default)]
struct Node {
    entries: Vec<Entry>,
    children: Vec<(u16, Vec<Node>)>,
}

/// Tags whose value points into the source file: they are rebuilt, not copied.
const POINTER_TAGS: &[u16] = &[273, 279, 288, 289, 324, 325, 330, 513, 514, 519, 520, 521, 34665, 34853, 40965];
/// Tags an encoded page sets itself; options cannot override them.
const STRUCTURAL_TAGS: &[u16] = &[
    256, 257, 258, 259, 262, 266, 273, 277, 278, 279, 284, 292, 293, 317, 320, 322, 323, 324, 325, 330, 338, 339, 347,
    513, 514, 529, 530, 532, 34665, 34853, 40965,
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Bilevel,
    Gray,
    Rgb,
    Rgba,
}

/// How a new page is stored.
#[derive(Clone, Debug)]
pub struct EncodeOptions {
    pub mode: Mode,
    /// TIFF compression code; 0 picks CCITT G4 for bilevel pages and LZW otherwise. 1 none, 4 CCITT G4, 5 LZW,
    /// 7 JPEG, 8 Deflate, 32773 PackBits, 50000 ZSTD.
    pub compression: u32,
    /// Bilevel: pixels darker than this (luminance 0..255) are black.
    pub threshold: u8,
    /// Resolution in dots per inch; 0 leaves it out.
    pub dpi: f64,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    /// Tile size (multiples of 16); `None` writes strips.
    pub tile: Option<(u32, u32)>,
    /// Use a predictor with LZW, Deflate and ZSTD (horizontal for integers, floating point for floats).
    pub predictor: bool,
    /// Extra tags (not the ones that describe the pixels).
    pub tags: Vec<Entry>,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions { mode: Mode::Auto, compression: 0, threshold: 128, dpi: 0.0, quality: 90, tile: None, predictor: true, tags: Vec::new() }
    }
}

/// Samples to encode: chunky, one element per sample, little-endian, `bits` <= 8 in a byte each.
pub struct RasterInput<'a> {
    pub width: u32,
    pub height: u32,
    pub samples_per_pixel: usize,
    pub bits: u16,
    /// 1 unsigned, 2 signed, 3 float.
    pub format: u16,
    /// 0 WhiteIsZero, 1 BlackIsZero, 2 RGB, 3 palette, 5 CMYK.
    pub photometric: u16,
    pub data: &'a [u8],
    /// Palette: 3 * 2^bits 16-bit values (all reds, then greens, then blues).
    pub colormap: Option<Vec<u16>>,
    /// ExtraSamples of the samples after the colour channels: 1 associated alpha, 2 unassociated, 0 other.
    pub extra: Vec<u16>,
}

pub struct TiffWriter {
    out: Vec<u8>,
    pages: Vec<Node>,
    big: bool,
}

impl Default for TiffWriter {
    fn default() -> Self {
        Self::new()
    }
}

fn header(big: bool) -> Vec<u8> {
    if big { b"II+\0\x08\0\0\0\0\0\0\0\0\0\0\0".to_vec() } else { b"II*\0\0\0\0\0".to_vec() }
}

impl TiffWriter {
    pub fn new() -> Self {
        Self::with_format(false)
    }

    /// `big`: write a BigTIFF (no 4 GiB limit; read by libtiff 4 and most current software).
    pub fn with_format(big: bool) -> Self {
        TiffWriter { out: header(big), pages: Vec::new(), big }
    }

    pub fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    /// Appends chunks (strips or tiles) and returns the offsets entry and the byte counts entry.
    fn append_chunks(&mut self, chunks: &[Vec<u8>], offsets_tag: u16, counts_tag: u16) -> Result<[Entry; 2]> {
        let mut offsets = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            if self.out.len() % 2 == 1 {
                self.out.push(0);
            }
            if !self.big && self.out.len() + chunk.len() > u32::MAX as usize {
                return Err("the TIFF would be larger than 4 GiB: write a BigTIFF".into());
            }
            offsets.push(self.out.len() as u64);
            self.out.extend_from_slice(chunk);
        }
        let counts: Vec<u64> = chunks.iter().map(|c| c.len() as u64).collect();
        Ok(if self.big {
            [Entry::long8s(offsets_tag, &offsets), Entry::long8s(counts_tag, &counts)]
        } else {
            let n = |v: &[u64]| v.iter().map(|&x| x as u32).collect::<Vec<_>>();
            [Entry::longs(offsets_tag, &n(&offsets)), Entry::longs(counts_tag, &n(&counts))]
        })
    }

    /// Copies pages of an existing TIFF without re-encoding them (all pages when `pages` is None), with their
    /// SubIFDs (reduced resolutions) and their Exif, GPS and Interoperability directories.
    pub fn add_pages(&mut self, data: &[u8], pages: Option<&[u32]>) -> Result<u32> {
        let header = Header::read(data)?;
        let chain = header.chain(data, header.first);
        if chain.is_empty() {
            return Err("the TIFF file has no pages".into());
        }
        let all: Vec<u32> = (0..chain.len() as u32).collect();
        let wanted = pages.unwrap_or(&all);
        let source = Source { data, header };
        for &index in wanted {
            let ifd = chain.get(index as usize).ok_or_else(|| format!("page {index} is out of range (the file has {} pages)", chain.len()))?;
            let node = self.copy_image(&source, ifd, 0).map_err(|e| format!("page {index}: {e}"))?;
            self.pages.push(node);
        }
        Ok(wanted.len() as u32)
    }

    fn copy_image(&mut self, src: &Source, ifd: &Ifd, depth: u32) -> Result<Node> {
        if depth > 4 {
            return Err("SubIFDs nest too deep".into());
        }
        let compression = ifd.uint(259).unwrap_or(1);
        let tiled = ifd.get(324).is_some();
        let (offsets_tag, counts_tag) = if tiled { (324, 325) } else { (273, 279) };
        let offsets = ifd.uints(offsets_tag).ok_or("the page has no strip or tile offsets")?;
        let counts = ifd.uints(counts_tag).ok_or("the page has no strip or tile byte counts")?;
        if offsets.len() != counts.len() {
            return Err("strip offsets and byte counts differ in number".into());
        }
        let data = src.data;
        let mut chunks: Vec<Vec<u8>> = offsets
            .iter()
            .zip(&counts)
            .map(|(&o, &c)| {
                let start = (o as usize).min(data.len());
                data[start..start.saturating_add(c as usize).min(data.len())].to_vec()
            })
            .collect();
        // FillOrder 2 is normalised to 1 by reversing the bits of the data (equivalent and lossless): libtiff
        // (and so tiff.js) fails on an LSB-first page that follows another page in the same file.
        let lsb_first = ifd.uint(266) == Some(2);
        if lsb_first {
            chunks.iter_mut().for_each(|c| c.iter_mut().for_each(|b| *b = b.reverse_bits()));
        }
        let bits = ifd.uints(258).and_then(|v| v.into_iter().max()).unwrap_or(1);
        let mut predictor_rewritten = None;
        if !src.header.little && bits > 8 && !matches!(compression, 7 | 34676 | 34677 | 50001) {
            predictor_rewritten = Some(swap_chunks(ifd, &mut chunks, bits as u16, tiled)?);
        }
        let [offsets_entry, counts_entry] = self.append_chunks(&chunks, offsets_tag, counts_tag)?;

        let mut node = Node::default();
        for entry in &ifd.entries {
            if POINTER_TAGS.contains(&entry.tag) || entry.tag == 297 || (lsb_first && entry.tag == 266) {
                continue;
            }
            if entry.tag == 259 {
                if let Some(c) = predictor_rewritten {
                    node.entries.push(Entry::shorts(259, &[c]));
                    continue;
                }
            }
            node.entries.push(entry.clone());
        }
        node.entries.push(offsets_entry);
        node.entries.push(counts_entry);
        if compression == 6 {
            self.copy_old_jpeg(src, ifd, &mut node)?;
        }
        self.copy_children(src, ifd, &mut node, depth)?;
        Ok(node)
    }

    /// Old-style JPEG keeps its JPEG stream (JPEGInterchangeFormat) and tables outside the strips: they are copied
    /// too and their offsets rewritten.
    fn copy_old_jpeg(&mut self, src: &Source, ifd: &Ifd, node: &mut Node) -> Result<()> {
        let data = src.data;
        let slice = |o: u64, n: usize| -> Vec<u8> {
            let s = (o as usize).min(data.len());
            data[s..s.saturating_add(n).min(data.len())].to_vec()
        };
        let place = |writer: &mut Self, node: &mut Node, tag: u16, blobs: Vec<Vec<u8>>| -> Result<()> {
            let [offsets, _] = writer.append_chunks(&blobs, tag, 0)?;
            node.entries.push(offsets);
            Ok(())
        };
        if let Some(at) = ifd.uint(513).filter(|&a| a > 0 && (a as usize) < data.len()) {
            let len = ifd.uint(514).map(|n| n as usize).unwrap_or(data.len() - at as usize).min(data.len() - at as usize);
            // Usually the stream is the strip itself: point at the copied strip instead of storing it twice.
            let (offsets_tag, counts_tag) = if ifd.get(324).is_some() { (324, 325) } else { (273, 279) };
            let source_offsets = ifd.uints(offsets_tag).unwrap_or_default();
            let source_counts = ifd.uints(counts_tag).unwrap_or_default();
            let shared = source_offsets.iter().position(|&o| o == at).filter(|&i| source_counts.get(i).is_some_and(|&c| len as u64 <= c));
            let copied = shared.and_then(|i| node.entries.iter().find(|e| e.tag == offsets_tag).and_then(|e| e.unsigned().get(i).copied()));
            if let Some(offset) = copied {
                node.entries.push(if self.big { Entry::long8s(513, &[offset]) } else { Entry::longs(513, &[offset as u32]) });
                node.entries.push(Entry::longs(514, &[len as u32]));
            } else {
                let blob = slice(at, len);
                let n = blob.len() as u32;
                place(self, node, 513, vec![blob])?;
                node.entries.push(Entry::longs(514, &[n]));
            }
        }
        let huffman = |o: u64| {
            let counts = slice(o, 16);
            let n: usize = counts.iter().map(|&c| c as usize).sum();
            slice(o, 16 + n)
        };
        if let Some(q) = ifd.uints(519) {
            place(self, node, 519, q.into_iter().map(|o| slice(o, 64)).collect())?;
        }
        for tag in [520u16, 521] {
            if let Some(t) = ifd.uints(tag) {
                place(self, node, tag, t.into_iter().map(huffman).collect())?;
            }
        }
        Ok(())
    }

    /// SubIFD images, and the Exif / GPS directories (with Exif's Interoperability directory).
    fn copy_children(&mut self, src: &Source, ifd: &Ifd, node: &mut Node, depth: u32) -> Result<()> {
        if let Some(offsets) = ifd.uints(330) {
            let mut subs = Vec::new();
            for offset in offsets {
                if let Ok((sub, _)) = src.header.read_ifd(src.data, offset) {
                    subs.push(self.copy_image(src, &sub, depth + 1)?);
                }
            }
            if !subs.is_empty() {
                node.children.push((330, subs));
            }
        }
        for tag in [34665u16, 34853, 40965] {
            let Some(offset) = ifd.uint(tag) else { continue };
            let Ok((dir, _)) = src.header.read_ifd(src.data, offset) else { continue };
            let mut child = Node { entries: dir.entries.iter().filter(|e| e.tag != 40965).cloned().collect(), children: Vec::new() };
            if tag == 34665 && depth < 8 {
                self.copy_children(src, &Ifd { offset: 0, entries: dir.entries.iter().filter(|e| e.tag == 40965).cloned().collect() }, &mut child, depth + 1)?;
            }
            node.children.push((tag, vec![child]));
        }
        Ok(())
    }

    /// Encodes RGBA pixels as a new page.
    pub fn add_rgba(&mut self, rgba: &[u8], width: u32, height: u32, options: &EncodeOptions) -> Result<()> {
        let pixels = width as usize * height as usize;
        if width == 0 || height == 0 || rgba.len() != pixels * 4 {
            return Err(format!("expected {width} x {height} x 4 = {} bytes of RGBA, got {}", pixels * 4, rgba.len()));
        }
        let mode = match options.mode {
            Mode::Auto => detect_mode(rgba),
            mode => mode,
        };
        let (data, spp, bits, photometric): (Vec<u8>, usize, u16, u16) = match mode {
            Mode::Bilevel => (rgba.chunks_exact(4).map(|p| (luminance(p) < options.threshold) as u8).collect(), 1, 1, 0),
            Mode::Gray => (rgba.chunks_exact(4).map(luminance).collect(), 1, 8, 1),
            Mode::Rgb => (rgba.chunks_exact(4).flat_map(over_white).collect(), 3, 8, 2),
            _ => (rgba.to_vec(), 4, 8, 2),
        };
        let input = RasterInput {
            width,
            height,
            samples_per_pixel: spp,
            bits,
            format: 1,
            photometric,
            data: &data,
            colormap: None,
            extra: if spp == 4 { vec![2] } else { Vec::new() },
        };
        self.add_raster(&input, options)
    }

    /// Encodes samples as a new page.
    pub fn add_raster(&mut self, r: &RasterInput, options: &EncodeOptions) -> Result<()> {
        let (w, h, spp, bits) = (r.width as usize, r.height as usize, r.samples_per_pixel, r.bits);
        if w == 0 || h == 0 || spp == 0 || spp > 16 {
            return Err("empty image or bad samples per pixel".into());
        }
        let element = match bits {
            1..=8 => 1,
            9..=16 => 2,
            17..=32 => 4,
            33..=64 => 8,
            _ => return Err(format!("cannot write {bits} bits per sample")),
        };
        if r.format == 3 && !matches!(bits, 32 | 64) {
            return Err("float samples must be 32 or 64 bits".into());
        }
        if r.data.len() != w * h * spp * element {
            return Err(format!("expected {} bytes of samples ({w} x {h} x {spp} x {element}), got {}", w * h * spp * element, r.data.len()));
        }
        if r.photometric == 3 {
            let n = 3usize << bits;
            if spp != 1 || bits > 16 || r.colormap.as_ref().is_none_or(|m| m.len() != n) {
                return Err(format!("a palette page needs 1 sample of up to 16 bits and a colour map of {n} values"));
            }
        }
        let compression = match options.compression {
            0 if bits == 1 && spp == 1 => 4,
            0 => 5,
            c => c,
        };
        if matches!(compression, 3 | 4) && (bits != 1 || spp != 1) {
            return Err("CCITT compression needs bilevel (1-bit) pages".into());
        }
        let jpeg = compression == 7;
        if jpeg && !(bits == 8 && r.format == 1 && ((spp == 1 && r.photometric <= 1) || (spp == 3 && r.photometric == 2))) {
            return Err("JPEG needs 8-bit gray or RGB pages without alpha".into());
        }
        match compression {
            1 | 4 | 5 | 8 | 32773 => {}
            #[cfg(feature = "zstd")]
            50000 => {}
            #[cfg(feature = "jpeg-encode")]
            7 => {}
            other => return Err(format!("cannot encode compression {other} (use 1, 4, 5, 7, 8, 32773 or 50000)")),
        }

        // Chunk geometry.
        let (tiled, cw, ch) = match options.tile {
            Some((tw, th)) => {
                if tw == 0 || th == 0 || tw % 16 != 0 || th % 16 != 0 {
                    return Err("tile width and height must be multiples of 16".into());
                }
                (true, tw as usize, th as usize)
            }
            None => {
                let row_bytes = (w * spp * bits as usize).div_ceil(8);
                let rows = if compression == 4 {
                    h
                } else if jpeg {
                    ((65536 / row_bytes.max(1)) / 16 * 16).max(16)
                } else {
                    (65536 / row_bytes.max(1)).max(1)
                };
                (false, w, rows.min(h).max(1))
            }
        };
        let predictor = if options.predictor && matches!(compression, 5 | 8 | 50000) {
            match (r.format, bits) {
                (3, _) => 3,
                (_, 8 | 16 | 32 | 64) => 2,
                _ => 1,
            }
        } else {
            1
        };

        let mut chunks = Vec::new();
        let across = w.div_ceil(cw);
        let down = h.div_ceil(ch);
        for cy in 0..down {
            for cx in 0..across {
                let rows = if tiled { ch } else { ch.min(h - cy * ch) };
                // Samples of the chunk (tiles padded with their edge pixels), still one element per sample.
                let mut samples = Vec::with_capacity(cw * rows * spp * element);
                for y in 0..rows {
                    let sy = (cy * ch + y).min(h - 1);
                    for x in 0..cw {
                        let sx = (cx * cw + x).min(w - 1);
                        let at = (sy * w + sx) * spp * element;
                        samples.extend_from_slice(&r.data[at..at + spp * element]);
                    }
                }
                let encoded = if jpeg {
                    encode_jpeg(&samples, cw as u32, rows as u32, spp, options.quality)?
                } else {
                    let mut packed = pack(&samples, cw, rows, spp, bits, element);
                    let row_bytes = (cw * spp * bits as usize).div_ceil(8);
                    match predictor {
                        2 => apply_horizontal(&mut packed, row_bytes, spp, element),
                        3 => apply_float(&mut packed, cw * spp, element, spp),
                        _ => {}
                    }
                    compress(&packed, compression, cw as u32, rows as u32, row_bytes)?
                };
                chunks.push(encoded);
            }
        }
        let (offsets_tag, counts_tag) = if tiled { (324, 325) } else { (273, 279) };
        let [offsets, counts] = self.append_chunks(&chunks, offsets_tag, counts_tag)?;

        let photometric = if jpeg && spp == 3 { 6 } else { r.photometric };
        let mut entries = vec![
            Entry::longs(256, &[r.width]),
            Entry::longs(257, &[r.height]),
            Entry::shorts(258, &vec![bits; spp]),
            Entry::shorts(259, &[compression as u16]),
            Entry::shorts(262, &[photometric]),
            Entry::shorts(277, &[spp as u16]),
            Entry::shorts(284, &[1]),
            Entry::ascii(305, "tiff-wasm"),
            offsets,
            counts,
        ];
        if tiled {
            entries.push(Entry::longs(322, &[cw as u32]));
            entries.push(Entry::longs(323, &[ch as u32]));
        } else {
            entries.push(Entry::longs(278, &[ch as u32]));
        }
        if r.format != 1 {
            entries.push(Entry::shorts(339, &vec![r.format; spp]));
        }
        if predictor != 1 {
            entries.push(Entry::shorts(317, &[predictor]));
        }
        let colors = match r.photometric {
            2 => 3,
            5 => 4,
            _ => 1,
        };
        if spp > colors {
            let mut extra = r.extra.clone();
            extra.resize(spp - colors, 0);
            entries.push(Entry::shorts(338, &extra));
        }
        if let Some(map) = &r.colormap {
            entries.push(Entry::shorts(320, map));
        }
        if photometric == 6 {
            entries.push(Entry::shorts(530, &[2, 2]));
            let rb = [0u32, 1, 255, 1, 128, 1, 255, 1, 128, 1, 255, 1];
            entries.push(Entry::new(532, ifd::RATIONAL, 6, rb.iter().flat_map(|v| v.to_le_bytes()).collect()));
        }
        if options.dpi > 0.0 {
            entries.push(Entry::rational(282, options.dpi));
            entries.push(Entry::rational(283, options.dpi));
            entries.push(Entry::shorts(296, &[2]));
        }
        for tag in &options.tags {
            if STRUCTURAL_TAGS.contains(&tag.tag) || tag.tag == 297 {
                return Err(format!("tag {} describes the pixels and is written by tiff-wasm itself", tag.tag));
            }
            entries.retain(|e| e.tag != tag.tag);
            entries.push(tag.clone());
        }
        self.pages.push(Node { entries, children: Vec::new() });
        Ok(())
    }

    /// Writes the directories and returns the file. The writer is empty afterwards.
    pub fn finish(&mut self) -> Result<Vec<u8>> {
        if self.pages.is_empty() {
            return Err("no pages were added".into());
        }
        let total = self.pages.len().min(u16::MAX as usize) as u16;
        let mut out = std::mem::replace(&mut self.out, header(self.big));
        let pages = std::mem::take(&mut self.pages);
        let big = self.big;
        let mut link = if big { 8 } else { 4 }; // where the offset of the next directory goes
        for (index, mut page) in pages.into_iter().enumerate() {
            page.entries.retain(|e| e.tag != 297);
            page.entries.push(Entry::shorts(297, &[index.min(u16::MAX as usize) as u16, total]));
            let (ifd, next_field) = write_node(&mut out, page, big)?;
            put_offset(&mut out, link, ifd, big);
            link = next_field;
        }
        Ok(out)
    }
}

struct Source<'a> {
    data: &'a [u8],
    header: Header,
}

fn put_offset(out: &mut [u8], at: usize, value: u64, big: bool) {
    if big {
        out[at..at + 8].copy_from_slice(&value.to_le_bytes());
    } else {
        out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
}

/// Writes a directory after its children; returns its offset and where its next-directory offset goes.
fn write_node(out: &mut Vec<u8>, mut node: Node, big: bool) -> Result<(u64, usize)> {
    for (tag, children) in std::mem::take(&mut node.children) {
        let mut offsets = Vec::new();
        for child in children {
            offsets.push(write_node(out, child, big)?.0);
        }
        let typ = if tag == 330 { if big { ifd::IFD8 } else { ifd::IFD } } else if big { ifd::LONG8 } else { ifd::LONG };
        let data: Vec<u8> = if big {
            offsets.iter().flat_map(|v| v.to_le_bytes()).collect()
        } else {
            offsets.iter().flat_map(|&v| (v as u32).to_le_bytes()).collect()
        };
        node.entries.push(Entry::new(tag, typ, offsets.len() as u64, data));
    }
    let mut entries: Vec<Entry> = node.entries.into_iter().map(|e| if big { Ok(e) } else { narrow(e) }).collect::<Result<_>>()?;
    entries.sort_by_key(|e| e.tag);
    entries.dedup_by_key(|e| e.tag);

    if out.len() % 2 == 1 {
        out.push(0);
    }
    let (count_size, entry_size, inline, link_size) = if big { (8, 20, 8, 8) } else { (2, 12, 4, 4) };
    let ifd = out.len();
    let mut values = ifd + count_size + entries.len() * entry_size + link_size;
    let mut directory = Vec::with_capacity(values - ifd);
    let mut extra = Vec::new();
    if big {
        directory.extend_from_slice(&(entries.len() as u64).to_le_bytes());
    } else {
        directory.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    }
    for entry in &entries {
        directory.extend_from_slice(&entry.tag.to_le_bytes());
        directory.extend_from_slice(&entry.typ.to_le_bytes());
        if big {
            directory.extend_from_slice(&entry.count.to_le_bytes());
        } else {
            directory.extend_from_slice(&(entry.count as u32).to_le_bytes());
        }
        if entry.data.len() <= inline {
            let mut field = vec![0u8; inline];
            field[..entry.data.len()].copy_from_slice(&entry.data);
            directory.extend_from_slice(&field);
        } else {
            if big {
                directory.extend_from_slice(&(values as u64).to_le_bytes());
            } else {
                directory.extend_from_slice(&(values as u32).to_le_bytes());
            }
            extra.extend_from_slice(&entry.data);
            if entry.data.len() % 2 == 1 {
                extra.push(0);
            }
            values += entry.data.len() + entry.data.len() % 2;
        }
    }
    directory.extend_from_slice(&vec![0; link_size]);
    if !big && ifd + directory.len() + extra.len() > u32::MAX as usize {
        return Err("the TIFF would be larger than 4 GiB: write a BigTIFF".into());
    }
    let next_field = ifd + directory.len() - link_size;
    out.extend_from_slice(&directory);
    out.extend_from_slice(&extra);
    Ok((ifd as u64, next_field))
}

/// BigTIFF value types written to a classic TIFF: LONG8 / SLONG8 / IFD8 become LONG / SLONG / IFD when they fit.
fn narrow(entry: Entry) -> Result<Entry> {
    let to = match entry.typ {
        ifd::LONG8 => ifd::LONG,
        ifd::SLONG8 => ifd::SLONG,
        ifd::IFD8 => ifd::IFD,
        _ => {
            if entry.count > u32::MAX as u64 {
                return Err(format!("tag {} is too long for a classic TIFF", entry.tag));
            }
            return Ok(entry);
        }
    };
    let mut data = Vec::with_capacity(entry.data.len() / 2);
    for c in entry.data.chunks_exact(8) {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        let fits = if to == ifd::SLONG { (v as i64) >= i32::MIN as i64 && (v as i64) <= i32::MAX as i64 } else { v <= u32::MAX as u64 };
        if !fits {
            return Err(format!("tag {} does not fit a classic TIFF: write a BigTIFF", entry.tag));
        }
        data.extend_from_slice(&(v as u32).to_le_bytes());
    }
    Ok(Entry::new(entry.tag, to, entry.count, data))
}

/// Big-endian samples of more than 8 bits, for a little-endian output: each chunk is decompressed, its samples
/// swapped (the predictor undone and redone around it) and compressed again the same way. Returns the compression
/// written (LZMA pages come back as Deflate, which tiff-wasm can write).
fn swap_chunks(ifd: &Ifd, chunks: &mut [Vec<u8>], bits: u16, tiled: bool) -> Result<u16> {
    if !matches!(bits, 16 | 32 | 64) {
        return Err(format!("{bits}-bit samples from a big-endian file cannot be copied"));
    }
    let compression = ifd.uint(259).unwrap_or(1) as u16;
    let predictor = ifd.uint(317).unwrap_or(1);
    let width = ifd.uint(256).unwrap_or(0) as usize;
    let height = ifd.uint(257).unwrap_or(0) as usize;
    let spp = ifd.uint(277).unwrap_or(1) as usize;
    let planar = ifd.uint(284) == Some(2);
    let spp_c = if planar { 1 } else { spp };
    let (cw, ch) = if tiled {
        (ifd.uint(322).unwrap_or(0) as usize, ifd.uint(323).unwrap_or(0) as usize)
    } else {
        (width, ifd.uint(278).map(|r| (r as usize).min(height)).filter(|&r| r > 0).unwrap_or(height))
    };
    let n = bits as usize / 8;
    let row_bytes = cw * spp_c * n;
    let out_compression = if compression == 34925 { 8 } else { compression };
    let per_plane = if tiled { width.div_ceil(cw.max(1)) * height.div_ceil(ch.max(1)) } else { height.div_ceil(ch.max(1)) };
    for (i, chunk) in chunks.iter_mut().enumerate() {
        let rows = if tiled { ch } else { ch.min(height.saturating_sub((i % per_plane.max(1)) * ch)) };
        let limit = row_bytes * rows;
        let mut raw = match compression {
            1 => chunk.clone(),
            5 => codec::lzw(chunk, limit),
            8 | 32946 => codec::deflate(chunk, limit),
            32773 => codec::packbits(chunk, limit),
            #[cfg(feature = "zstd")]
            50000 => codec::zstd(chunk, limit)?,
            #[cfg(feature = "lzma")]
            34925 => codec::lzma(chunk, limit),
            other => return Err(format!("big-endian {bits}-bit samples with compression {other} cannot be copied")),
        };
        raw.resize(limit, 0);
        if predictor == 3 {
            // Floating point predictor bytes do not depend on the byte order.
        } else {
            if predictor == 2 {
                undo_horizontal_be(&mut raw, row_bytes, spp_c, n);
            }
            raw.chunks_exact_mut(n).for_each(|s| s.reverse());
            if predictor == 2 {
                apply_horizontal(&mut raw, row_bytes, spp_c, n);
            }
        }
        *chunk = compress(&raw, out_compression as u32, cw as u32, rows as u32, row_bytes)?;
    }
    Ok(out_compression)
}

fn undo_horizontal_be(raw: &mut [u8], row_bytes: usize, spp: usize, n: usize) {
    for row in raw.chunks_exact_mut(row_bytes) {
        for k in spp..row.len() / n {
            let get = |r: &[u8], k: usize| r[k * n..k * n + n].iter().fold(0u64, |v, &b| (v << 8) | b as u64);
            let v = get(row, k).wrapping_add(get(row, k - spp));
            for (i, b) in row[k * n..k * n + n].iter_mut().enumerate() {
                *b = (v >> (8 * (n - 1 - i))) as u8;
            }
        }
    }
}

/// Packs one-element-per-sample little-endian data into TIFF rows (bits below 8 packed MSB first; other depths
/// that are not whole bytes packed as a bit stream).
fn pack(samples: &[u8], width: usize, rows: usize, spp: usize, bits: u16, element: usize) -> Vec<u8> {
    let per_row = width * spp;
    if bits as usize == element * 8 {
        return samples.to_vec();
    }
    let row_bytes = (per_row * bits as usize).div_ceil(8);
    let mut out = vec![0u8; row_bytes * rows];
    for (y, row) in out.chunks_exact_mut(row_bytes).enumerate() {
        let mut bit = 0usize;
        for k in 0..per_row {
            let at = (y * per_row + k) * element;
            let mut v = 0u64;
            for (i, &b) in samples[at..at + element].iter().enumerate() {
                v |= (b as u64) << (8 * i);
            }
            for i in (0..bits as usize).rev() {
                if (v >> i) & 1 == 1 {
                    row[bit / 8] |= 0x80 >> (bit % 8);
                }
                bit += 1;
            }
        }
    }
    out
}

/// Predictor 2 on little-endian samples of `n` bytes.
fn apply_horizontal(raw: &mut [u8], row_bytes: usize, spp: usize, n: usize) {
    for row in raw.chunks_exact_mut(row_bytes) {
        let count = row.len() / n;
        for k in (spp..count).rev() {
            if n == 1 {
                row[k] = row[k].wrapping_sub(row[k - spp]);
                continue;
            }
            let get = |r: &[u8], k: usize| r[k * n..k * n + n].iter().rev().fold(0u64, |v, &b| (v << 8) | b as u64);
            let v = get(row, k).wrapping_sub(get(row, k - spp));
            for (i, b) in row[k * n..k * n + n].iter_mut().enumerate() {
                *b = (v >> (8 * i)) as u8;
            }
        }
    }
}

/// Predictor 3: each row's floats split into byte planes (most significant first), then differenced.
fn apply_float(raw: &mut [u8], wc: usize, n: usize, spp: usize) {
    let row_bytes = wc * n;
    let mut tmp = vec![0u8; row_bytes];
    for row in raw.chunks_exact_mut(row_bytes) {
        for k in 0..wc {
            for b in 0..n {
                tmp[(n - 1 - b) * wc + k] = row[k * n + b];
            }
        }
        for i in (spp..row_bytes).rev() {
            row[i] = tmp[i].wrapping_sub(tmp[i - spp]);
        }
        row[..spp.min(row_bytes)].copy_from_slice(&tmp[..spp.min(row_bytes)]);
    }
}

#[cfg(feature = "jpeg-encode")]
fn encode_jpeg(samples: &[u8], width: u32, rows: u32, spp: usize, quality: u8) -> Result<Vec<u8>> {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, quality.clamp(1, 100));
    let color = if spp == 1 {
        ColorType::Luma
    } else {
        encoder.set_sampling_factor(SamplingFactor::F_2_2);
        ColorType::Rgb
    };
    encoder.encode(samples, width as u16, rows as u16, color).map_err(err)?;
    Ok(out)
}

#[cfg(not(feature = "jpeg-encode"))]
fn encode_jpeg(_: &[u8], _: u32, _: u32, _: usize, _: u8) -> Result<Vec<u8>> {
    Err("this build cannot encode JPEG".into())
}

/// Alpha composited over white.
fn over_white(p: &[u8]) -> [u8; 3] {
    let a = p[3] as u32;
    let c = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
    [c(p[0]), c(p[1]), c(p[2])]
}

/// Rec. 601 luma of a pixel composited over white.
fn luminance(p: &[u8]) -> u8 {
    let [r, g, b] = over_white(p);
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114 + 500) / 1000) as u8
}

/// Bilevel when every pixel is opaque black or white, gray when opaque and neutral, RGBA when any alpha, else RGB.
fn detect_mode(rgba: &[u8]) -> Mode {
    let (mut gray, mut bilevel) = (true, true);
    for p in rgba.chunks_exact(4) {
        if p[3] != 255 {
            return Mode::Rgba;
        }
        if p[0] != p[1] || p[1] != p[2] {
            gray = false;
            bilevel = false;
        } else if p[0] != 0 && p[0] != 255 {
            bilevel = false;
        }
    }
    if bilevel {
        Mode::Bilevel
    } else if gray {
        Mode::Gray
    } else {
        Mode::Rgb
    }
}

fn compress(strip: &[u8], compression: u32, width: u32, rows: u32, row_bytes: usize) -> Result<Vec<u8>> {
    Ok(match compression {
        1 => strip.to_vec(),
        4 => {
            let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
            for row in strip.chunks_exact(row_bytes).take(rows as usize) {
                let pels = (0..width as usize).map(|x| if row[x / 8] & (0x80 >> (x % 8)) != 0 { fax::Color::Black } else { fax::Color::White });
                encoder.encode_line(pels, width).map_err(|_| "G4 encoding failed")?;
            }
            encoder.finish().map_err(|_| "G4 encoding failed")?.finish()
        }
        5 => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(strip).map_err(err)?,
        8 | 32946 => {
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(strip).map_err(err)?;
            encoder.finish().map_err(err)?
        }
        32773 => strip.chunks(row_bytes.max(1)).flat_map(packbits).collect(),
        #[cfg(feature = "zstd")]
        50000 => ruzstd::encoding::compress_to_vec(strip, ruzstd::encoding::CompressionLevel::Fastest),
        other => return Err(format!("cannot encode compression {other}")),
    })
}

/// PackBits of one row (TIFF packs every row on its own).
fn packbits(row: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len() + row.len() / 128 + 1);
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((1i16 - run as i16) as i8 as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        // Literals until a run of 3 starts.
        let start = i;
        while i < row.len() && i - start < 128 {
            if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                break;
            }
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
    out
}

/// Parses tags serialised by the JS layer: repeated `tag u16, type u16, count u32, length u32, value bytes` (all
/// little-endian).
pub fn parse_tags(mut blob: &[u8]) -> Result<Vec<Entry>> {
    let mut tags = Vec::new();
    while !blob.is_empty() {
        let head = blob.get(..12).ok_or("bad tag data")?;
        let tag = u16::from_le_bytes([head[0], head[1]]);
        let typ = u16::from_le_bytes([head[2], head[3]]);
        let count = u32::from_le_bytes(head[4..8].try_into().unwrap()) as u64;
        let len = u32::from_le_bytes(head[8..12].try_into().unwrap()) as usize;
        let data = blob.get(12..12 + len).ok_or("bad tag data")?.to_vec();
        let (size, _) = ifd::type_size(typ).ok_or_else(|| format!("tag {tag}: unknown type {typ}"))?;
        if size as u64 * count != len as u64 {
            return Err(format!("tag {tag}: {count} values of type {typ} need {} bytes, got {len}", size as u64 * count));
        }
        tags.push(Entry::new(tag, typ, count, data));
        blob = &blob[12 + len..];
    }
    Ok(tags)
}
