//! TIFF writing: lossless merging / splitting of existing TIFF pages, and encoding RGBA pixels as new pages.
//!
//! Output is a little-endian classic TIFF (up to 4 GiB). Page data is appended as pages are added; the directories
//! are written by [`TiffWriter::finish`], which also numbers the pages (PageNumber).

use std::io::Write;

use crate::decode::{err, Result};

/// A directory entry with its value in little-endian bytes.
#[derive(Clone, Debug)]
pub struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    pub data: Vec<u8>,
}

const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const ASCII: u16 = 2;

/// Bytes per value element, and the unit whose byte order is swapped (a RATIONAL is two LONGs).
fn type_size(typ: u16) -> Option<(usize, usize)> {
    Some(match typ {
        1 | 2 | 6 | 7 => (1, 1),
        3 | 8 => (2, 2),
        4 | 9 | 11 | 13 => (4, 4),
        5 | 10 => (8, 4),
        12 | 16 | 17 | 18 => (8, 8),
        _ => return None,
    })
}

impl Entry {
    fn shorts(tag: u16, values: &[u16]) -> Entry {
        Entry { tag, typ: SHORT, count: values.len() as u32, data: values.iter().flat_map(|v| v.to_le_bytes()).collect() }
    }
    fn longs(tag: u16, values: &[u32]) -> Entry {
        Entry { tag, typ: LONG, count: values.len() as u32, data: values.iter().flat_map(|v| v.to_le_bytes()).collect() }
    }
    fn rational(tag: u16, value: f64) -> Entry {
        let (num, den) = ((value * 10000.0).round().clamp(0.0, u32::MAX as f64) as u32, 10000u32);
        Entry { tag, typ: RATIONAL, count: 1, data: [num.to_le_bytes(), den.to_le_bytes()].concat() }
    }
    fn ascii(tag: u16, text: &str) -> Entry {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Entry { tag, typ: ASCII, count: data.len() as u32, data }
    }
    /// Unsigned values of a SHORT / LONG / LONG8 / IFD entry.
    fn unsigned(&self) -> Vec<u64> {
        match self.typ {
            3 => self.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u64).collect(),
            4 | 13 => self.data.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap()) as u64).collect(),
            16 | 18 => self.data.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect(),
            1 => self.data.iter().map(|&b| b as u64).collect(),
            _ => Vec::new(),
        }
    }
}

/// The directories of a TIFF file (classic or BigTIFF, either byte order), values normalised to little-endian.
pub struct SourceFile<'a> {
    pub data: &'a [u8],
    pub pages: Vec<Vec<Entry>>,
}

impl<'a> SourceFile<'a> {
    pub fn read(data: &'a [u8]) -> Result<Self> {
        let little = match data.get(..2) {
            Some(b"II") => true,
            Some(b"MM") => false,
            _ => return Err("not a TIFF file".into()),
        };
        let u16_at = |o: usize| -> Result<u16> {
            let b: [u8; 2] = data.get(o..o + 2).ok_or("truncated TIFF")?.try_into().unwrap();
            Ok(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
        };
        let u32_at = |o: usize| -> Result<u32> {
            let b: [u8; 4] = data.get(o..o + 4).ok_or("truncated TIFF")?.try_into().unwrap();
            Ok(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
        };
        let u64_at = |o: usize| -> Result<u64> {
            let b: [u8; 8] = data.get(o..o + 8).ok_or("truncated TIFF")?.try_into().unwrap();
            Ok(if little { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
        };
        let big = match u16_at(2)? {
            42 => false,
            43 => true,
            _ => return Err("not a TIFF file".into()),
        };
        let mut next = if big { u64_at(8)? } else { u32_at(4)? as u64 };
        let mut seen = std::collections::HashSet::new();
        let mut pages = Vec::new();
        while next != 0 && seen.insert(next) {
            let offset = next as usize;
            let (count, start) = if big { (u64_at(offset)? as usize, offset + 8) } else { (u16_at(offset)? as usize, offset + 2) };
            let entry_size = if big { 20 } else { 12 };
            let inline = if big { 8 } else { 4 };
            let mut entries = Vec::with_capacity(count);
            for i in 0..count {
                let e = start + i * entry_size;
                let tag = u16_at(e)?;
                let typ = u16_at(e + 2)?;
                let n = if big { u64_at(e + 4)? } else { u32_at(e + 4)? as u64 };
                let Some((size, unit)) = type_size(typ) else { continue };
                let len = size.checked_mul(n as usize).ok_or("bad tag count")?;
                let field = e + if big { 12 } else { 8 };
                let at = if len > inline { if big { u64_at(field)? as usize } else { u32_at(field)? as usize } } else { field };
                let Some(raw) = data.get(at..at.saturating_add(len)) else { continue };
                let mut bytes = raw.to_vec();
                if !little && unit > 1 {
                    bytes.chunks_exact_mut(unit).for_each(|c| c.reverse());
                }
                entries.push(Entry { tag, typ, count: n as u32, data: bytes });
            }
            pages.push(entries);
            let next_field = start + count * entry_size;
            next = if big { u64_at(next_field)? } else { u32_at(next_field)? as u64 };
        }
        if pages.is_empty() {
            return Err("the TIFF file has no pages".into());
        }
        Ok(SourceFile { data, pages }.with_order(little))
    }

    fn with_order(self, little: bool) -> Self {
        if little {
            self
        } else {
            // Mark big-endian sources with a private pseudo-entry so `add_pages` can refuse what it cannot copy.
            let mut s = self;
            for page in &mut s.pages {
                page.push(Entry { tag: BIG_ENDIAN_MARK, typ: 1, count: 0, data: Vec::new() });
            }
            s
        }
    }
}

/// Pseudo tag (never written) marking a page read from a big-endian file.
const BIG_ENDIAN_MARK: u16 = 0;

/// Tags that point into the source file and cannot be copied as they are.
const DROPPED_TAGS: &[u16] = &[
    BIG_ENDIAN_MARK,
    288, 289, // FreeOffsets, FreeByteCounts
    297,      // PageNumber, rewritten by finish()
    330,      // SubIFDs
    513, 514, // JPEGInterchangeFormat(Length) of old-style JPEG
    34665, 34853, 40965, // EXIF, GPS, Interoperability directories
];

pub struct TiffWriter {
    out: Vec<u8>,
    pages: Vec<Vec<Entry>>,
}

impl Default for TiffWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl TiffWriter {
    pub fn new() -> Self {
        TiffWriter { out: b"II*\0\0\0\0\0".to_vec(), pages: Vec::new() }
    }

    pub fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    /// Appends chunks (strips or tiles) and returns their offsets.
    fn append_chunks(&mut self, chunks: &[&[u8]]) -> Result<Vec<u32>> {
        let mut offsets = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            if self.out.len() % 2 == 1 {
                self.out.push(0);
            }
            if self.out.len() + chunk.len() > u32::MAX as usize {
                return Err("the merged TIFF would be larger than 4 GiB".into());
            }
            offsets.push(self.out.len() as u32);
            self.out.extend_from_slice(chunk);
        }
        Ok(offsets)
    }

    /// Copies pages of an existing TIFF without decoding them (all pages when `pages` is None).
    pub fn add_pages(&mut self, data: &[u8], pages: Option<&[u32]>) -> Result<u32> {
        let source = SourceFile::read(data)?;
        let all: Vec<u32> = (0..source.pages.len() as u32).collect();
        let wanted = pages.unwrap_or(&all);
        for &index in wanted {
            let entries = source
                .pages
                .get(index as usize)
                .ok_or_else(|| format!("page {index} is out of range (the file has {} pages)", source.pages.len()))?;
            self.copy_page(source.data, entries).map_err(|e| format!("page {index}: {e}"))?;
        }
        Ok(wanted.len() as u32)
    }

    fn copy_page(&mut self, data: &[u8], entries: &[Entry]) -> Result<()> {
        let find = |tag: u16| entries.iter().find(|e| e.tag == tag);
        let big_endian = find(BIG_ENDIAN_MARK).is_some();
        let compression = find(259).map(|e| e.unsigned().first().copied().unwrap_or(1)).unwrap_or(1);
        if compression == 6 {
            return Err("old-style JPEG (compression 6) pages cannot be copied".into());
        }
        let bits = find(258).map(|e| e.unsigned().into_iter().max().unwrap_or(1)).unwrap_or(1);
        if big_endian && bits > 8 && compression != 7 {
            return Err(format!("{bits}-bit samples from a big-endian file cannot be copied without re-encoding"));
        }
        let (offsets_tag, counts_tag) = if find(324).is_some() { (324, 325) } else { (273, 279) };
        let offsets = find(offsets_tag).ok_or("the page has no strip or tile offsets")?.unsigned();
        let counts = find(counts_tag).ok_or("the page has no strip or tile byte counts")?.unsigned();
        if offsets.len() != counts.len() {
            return Err("strip offsets and byte counts differ in number".into());
        }
        let chunks: Vec<&[u8]> = offsets
            .iter()
            .zip(&counts)
            .map(|(&o, &c)| {
                let start = (o as usize).min(data.len());
                &data[start..start.saturating_add(c as usize).min(data.len())]
            })
            .collect();
        // FillOrder 2 is normalised to 1 by reversing the bits of the data (equivalent and lossless): libtiff
        // (and so tiff.js) fails on an LSB-first page that follows another page in the same file.
        let lsb_first = find(266).is_some_and(|e| e.unsigned().first() == Some(&2));
        let reversed: Vec<Vec<u8>>;
        let chunks: Vec<&[u8]> = if lsb_first {
            reversed = chunks.iter().map(|c| c.iter().map(|b| b.reverse_bits()).collect()).collect();
            reversed.iter().map(Vec::as_slice).collect()
        } else {
            chunks
        };
        let new_offsets = self.append_chunks(&chunks)?;

        let mut page = Vec::with_capacity(entries.len());
        for entry in entries {
            if DROPPED_TAGS.contains(&entry.tag) || entry.tag == offsets_tag || (lsb_first && entry.tag == 266) {
                continue;
            }
            if entry.tag == counts_tag {
                let counts: Vec<u32> = chunks.iter().map(|c| c.len() as u32).collect();
                page.push(Entry::longs(counts_tag, &counts));
                continue;
            }
            page.push(narrow(entry)?);
        }
        page.push(Entry::longs(offsets_tag, &new_offsets));
        self.pages.push(page);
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
        let compression = match (options.compression, mode) {
            (0, Mode::Bilevel) => 4,
            (0, _) => 5,
            (c, _) => c,
        };
        if matches!(compression, 3 | 4) && mode != Mode::Bilevel {
            return Err("CCITT compression needs the bilevel mode".into());
        }
        if !matches!(compression, 1 | 4 | 5 | 8 | 32773) {
            return Err(format!("cannot encode compression {compression} (use 1, 4, 5, 8 or 32773)"));
        }

        // Pixels as stored: packed rows of 1-bit (1 = black, WhiteIsZero) or 8-bit samples.
        let (samples, bits, photometric): (usize, u16, u16) = match mode {
            Mode::Bilevel => (1, 1, 0),
            Mode::Gray => (1, 8, 1),
            Mode::Rgb => (3, 8, 2),
            _ => (4, 8, 2),
        };
        let w = width as usize;
        let row_bytes = (w * samples * bits as usize).div_ceil(8);
        let mut raw = vec![0u8; row_bytes * height as usize];
        for (y, row) in raw.chunks_exact_mut(row_bytes).enumerate() {
            let src = &rgba[y * w * 4..(y + 1) * w * 4];
            match mode {
                Mode::Bilevel => {
                    for x in 0..w {
                        if luminance(&src[x * 4..x * 4 + 4]) < options.threshold {
                            row[x / 8] |= 0x80 >> (x % 8);
                        }
                    }
                }
                Mode::Gray => {
                    for x in 0..w {
                        row[x] = luminance(&src[x * 4..x * 4 + 4]);
                    }
                }
                Mode::Rgb => {
                    for x in 0..w {
                        let p = over_white(&src[x * 4..x * 4 + 4]);
                        row[x * 3..x * 3 + 3].copy_from_slice(&p);
                    }
                }
                _ => row.copy_from_slice(src),
            }
        }

        let predictor = matches!(compression, 5 | 8) && bits == 8;
        // A fax page is one strip; others about 64 KiB of raw data per strip.
        let rows_per_strip = if compression == 4 { height } else { ((65536 / row_bytes.max(1)) as u32).clamp(1, height) };
        let mut strips = Vec::new();
        for first in (0..height).step_by(rows_per_strip as usize) {
            let rows = rows_per_strip.min(height - first) as usize;
            let mut strip = raw[first as usize * row_bytes..(first as usize + rows) * row_bytes].to_vec();
            if predictor {
                for line in strip.chunks_exact_mut(row_bytes) {
                    for x in (samples..line.len()).rev() {
                        line[x] = line[x].wrapping_sub(line[x - samples]);
                    }
                }
            }
            strips.push(compress(&strip, compression, width, rows as u32, row_bytes)?);
        }
        let chunks: Vec<&[u8]> = strips.iter().map(Vec::as_slice).collect();
        let offsets = self.append_chunks(&chunks)?;

        let mut page = vec![
            Entry::longs(256, &[width]),
            Entry::longs(257, &[height]),
            Entry::shorts(258, &vec![bits; samples]),
            Entry::shorts(259, &[compression as u16]),
            Entry::shorts(262, &[photometric]),
            Entry::longs(273, &offsets),
            Entry::shorts(277, &[samples as u16]),
            Entry::longs(278, &[rows_per_strip]),
            Entry::longs(279, &strips.iter().map(|s| s.len() as u32).collect::<Vec<_>>()),
            Entry::shorts(284, &[1]),
            Entry::ascii(305, "tiff-wasm"),
        ];
        if options.dpi > 0.0 {
            page.push(Entry::rational(282, options.dpi));
            page.push(Entry::rational(283, options.dpi));
            page.push(Entry::shorts(296, &[2]));
        }
        if predictor {
            page.push(Entry::shorts(317, &[2]));
        }
        if samples == 4 {
            page.push(Entry::shorts(338, &[2])); // unassociated alpha
        }
        self.pages.push(page);
        Ok(())
    }

    /// Writes the directories and returns the file. The writer is empty afterwards.
    pub fn finish(&mut self) -> Result<Vec<u8>> {
        if self.pages.is_empty() {
            return Err("no pages were added".into());
        }
        let total = self.pages.len() as u16;
        let mut out = std::mem::replace(&mut self.out, b"II*\0\0\0\0\0".to_vec());
        let pages = std::mem::take(&mut self.pages);
        let mut link = 4usize; // where the offset of the next directory goes
        for (index, mut entries) in pages.into_iter().enumerate() {
            entries.retain(|e| e.tag != 297);
            entries.push(Entry::shorts(297, &[index as u16, total]));
            entries.sort_by_key(|e| e.tag);
            entries.dedup_by_key(|e| e.tag);

            if out.len() % 2 == 1 {
                out.push(0);
            }
            let ifd = out.len();
            let mut values = ifd + 2 + entries.len() * 12 + 4;
            let mut directory = Vec::with_capacity(values - ifd);
            let mut extra = Vec::new();
            directory.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            for entry in &entries {
                directory.extend_from_slice(&entry.tag.to_le_bytes());
                directory.extend_from_slice(&entry.typ.to_le_bytes());
                directory.extend_from_slice(&entry.count.to_le_bytes());
                if entry.data.len() <= 4 {
                    let mut field = [0u8; 4];
                    field[..entry.data.len()].copy_from_slice(&entry.data);
                    directory.extend_from_slice(&field);
                } else {
                    directory.extend_from_slice(&(values as u32).to_le_bytes());
                    extra.extend_from_slice(&entry.data);
                    if entry.data.len() % 2 == 1 {
                        extra.push(0);
                    }
                    values += entry.data.len() + entry.data.len() % 2;
                }
            }
            directory.extend_from_slice(&[0; 4]);
            if ifd + directory.len() + extra.len() > u32::MAX as usize {
                return Err("the TIFF would be larger than 4 GiB".into());
            }
            out[link..link + 4].copy_from_slice(&(ifd as u32).to_le_bytes());
            link = ifd + directory.len() - 4;
            out.extend_from_slice(&directory);
            out.extend_from_slice(&extra);
        }
        Ok(out)
    }
}

/// BigTIFF value types written to a classic TIFF: LONG8 / SLONG8 / IFD8 become LONG / SLONG / IFD when they fit.
fn narrow(entry: &Entry) -> Result<Entry> {
    let to = match entry.typ {
        16 => 4,
        17 => 9,
        18 => 13,
        _ => return Ok(entry.clone()),
    };
    let mut data = Vec::with_capacity(entry.data.len() / 2);
    for c in entry.data.chunks_exact(8) {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        let fits = if to == 9 { (v as i64) >= i32::MIN as i64 && (v as i64) <= i32::MAX as i64 } else { v <= u32::MAX as u64 };
        if !fits {
            return Err(format!("tag {} does not fit a classic TIFF", entry.tag));
        }
        data.extend_from_slice(&(v as u32).to_le_bytes());
    }
    Ok(Entry { tag: entry.tag, typ: to, count: entry.count, data })
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Bilevel,
    Gray,
    Rgb,
    Rgba,
}

pub struct EncodeOptions {
    pub mode: Mode,
    /// TIFF compression code; 0 picks CCITT G4 for bilevel pages and LZW otherwise.
    pub compression: u32,
    /// Bilevel: pixels darker than this (luminance 0..255) are black.
    pub threshold: u8,
    /// Resolution in dots per inch; 0 leaves it out.
    pub dpi: f64,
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
                let pels = (0..width as usize).map(|x| {
                    if row[x / 8] & (0x80 >> (x % 8)) != 0 { fax::Color::Black } else { fax::Color::White }
                });
                encoder.encode_line(pels, width).map_err(|_| "G4 encoding failed")?;
            }
            encoder.finish().map_err(|_| "G4 encoding failed")?.finish()
        }
        5 => weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(strip).map_err(err)?,
        8 => {
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(strip).map_err(err)?;
            encoder.finish().map_err(err)?
        }
        32773 => strip.chunks_exact(row_bytes).flat_map(packbits).collect(),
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
