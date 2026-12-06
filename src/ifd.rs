//! TIFF structure: header, directories (IFDs) and their entries, for classic TIFF and BigTIFF in either byte order.
//! Entry values are normalised to little-endian bytes; image data is left as stored.

use std::collections::HashSet;

pub type Result<T> = std::result::Result<T, String>;

/// A directory entry with its value in little-endian bytes.
#[derive(Clone, Debug)]
pub struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u64,
    pub data: Vec<u8>,
}

pub const BYTE: u16 = 1;
pub const ASCII: u16 = 2;
pub const SHORT: u16 = 3;
pub const LONG: u16 = 4;
pub const RATIONAL: u16 = 5;
pub const SBYTE: u16 = 6;
pub const UNDEFINED: u16 = 7;
pub const SSHORT: u16 = 8;
pub const SLONG: u16 = 9;
pub const SRATIONAL: u16 = 10;
pub const FLOAT: u16 = 11;
pub const DOUBLE: u16 = 12;
pub const IFD: u16 = 13;
pub const LONG8: u16 = 16;
pub const SLONG8: u16 = 17;
pub const IFD8: u16 = 18;

/// Bytes per value element, and the unit whose byte order is swapped (a RATIONAL is two LONGs).
pub fn type_size(typ: u16) -> Option<(usize, usize)> {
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
    pub fn new(tag: u16, typ: u16, count: u64, data: Vec<u8>) -> Entry {
        Entry { tag, typ, count, data }
    }
    pub fn shorts(tag: u16, values: &[u16]) -> Entry {
        Entry::new(tag, SHORT, values.len() as u64, values.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
    pub fn longs(tag: u16, values: &[u32]) -> Entry {
        Entry::new(tag, LONG, values.len() as u64, values.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
    pub fn long8s(tag: u16, values: &[u64]) -> Entry {
        Entry::new(tag, LONG8, values.len() as u64, values.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
    pub fn rational(tag: u16, value: f64) -> Entry {
        let (num, den) = rational_parts(value);
        Entry::new(tag, RATIONAL, 1, [num.to_le_bytes(), den.to_le_bytes()].concat())
    }
    pub fn ascii(tag: u16, text: &str) -> Entry {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Entry::new(tag, ASCII, data.len() as u64, data)
    }

    /// Unsigned integer values (BYTE, SHORT, LONG, LONG8, IFD, IFD8; signed types as their bits).
    pub fn unsigned(&self) -> Vec<u64> {
        let d = &self.data;
        match self.typ {
            BYTE | UNDEFINED | SBYTE | ASCII => d.iter().map(|&b| b as u64).collect(),
            SHORT | SSHORT => d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u64).collect(),
            LONG | SLONG | IFD => d.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap()) as u64).collect(),
            LONG8 | SLONG8 | IFD8 => d.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect(),
            _ => self.floats().into_iter().map(|v| v.max(0.0) as u64).collect(),
        }
    }

    /// Values as numbers, whatever the type (rationals divided out).
    pub fn floats(&self) -> Vec<f64> {
        let d = &self.data;
        let u32s = |c: &[u8]| u32::from_le_bytes(c.try_into().unwrap());
        match self.typ {
            BYTE | UNDEFINED | ASCII => d.iter().map(|&b| b as f64).collect(),
            SBYTE => d.iter().map(|&b| b as i8 as f64).collect(),
            SHORT => d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as f64).collect(),
            SSHORT => d.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64).collect(),
            LONG | IFD => d.chunks_exact(4).map(|c| u32s(c) as f64).collect(),
            SLONG => d.chunks_exact(4).map(|c| u32s(c) as i32 as f64).collect(),
            RATIONAL => d.chunks_exact(8).map(|c| ratio(u32s(&c[..4]) as f64, u32s(&c[4..]) as f64)).collect(),
            SRATIONAL => d.chunks_exact(8).map(|c| ratio(u32s(&c[..4]) as i32 as f64, u32s(&c[4..]) as i32 as f64)).collect(),
            FLOAT => d.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64).collect(),
            DOUBLE => d.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect(),
            LONG8 | IFD8 => d.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()) as f64).collect(),
            SLONG8 => d.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap()) as f64).collect(),
            _ => Vec::new(),
        }
    }
}

fn ratio(num: f64, den: f64) -> f64 {
    if den == 0.0 { 0.0 } else { num / den }
}

/// A non-negative number as a RATIONAL numerator and denominator.
pub fn rational_parts(value: f64) -> (u32, u32) {
    if !(value.is_finite() && value > 0.0) {
        return (0, 1);
    }
    if value.fract() == 0.0 && value <= u32::MAX as f64 {
        return (value as u32, 1);
    }
    let mut den = 10000u32;
    while den > 1 && value * den as f64 > u32::MAX as f64 {
        den /= 10;
    }
    ((value * den as f64).round() as u32, den)
}

/// One directory.
#[derive(Clone, Debug, Default)]
pub struct Ifd {
    pub offset: u64,
    pub entries: Vec<Entry>,
}

impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tag == tag)
    }
    pub fn uint(&self, tag: u16) -> Option<u64> {
        self.get(tag).and_then(|e| e.unsigned().first().copied())
    }
    pub fn uints(&self, tag: u16) -> Option<Vec<u64>> {
        self.get(tag).map(Entry::unsigned)
    }
    pub fn floats(&self, tag: u16) -> Option<Vec<f64>> {
        self.get(tag).map(Entry::floats)
    }
}

/// The header and the directory reader of a TIFF file.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub little: bool,
    pub big: bool,
    pub first: u64,
}

impl Header {
    pub fn read(data: &[u8]) -> Result<Header> {
        let little = match data.get(..2) {
            Some(b"II") => true,
            Some(b"MM") => false,
            _ => return Err("not a TIFF file".into()),
        };
        let probe = Header { little, big: false, first: 0 };
        let big = match probe.u16_at(data, 2)? {
            42 => false,
            43 => true,
            _ => return Err("not a TIFF file".into()),
        };
        let first = if big { Header { little, big, first: 0 }.u64_at(data, 8)? } else { probe.u32_at(data, 4)? as u64 };
        Ok(Header { little, big, first })
    }

    pub fn u16_at(&self, data: &[u8], o: usize) -> Result<u16> {
        let b: [u8; 2] = data.get(o..o.saturating_add(2)).ok_or("truncated TIFF")?.try_into().unwrap();
        Ok(if self.little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    pub fn u32_at(&self, data: &[u8], o: usize) -> Result<u32> {
        let b: [u8; 4] = data.get(o..o.saturating_add(4)).ok_or("truncated TIFF")?.try_into().unwrap();
        Ok(if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    pub fn u64_at(&self, data: &[u8], o: usize) -> Result<u64> {
        let b: [u8; 8] = data.get(o..o.saturating_add(8)).ok_or("truncated TIFF")?.try_into().unwrap();
        Ok(if self.little { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    }

    /// Reads the directory at `offset`; returns it and the offset of the next one (0 at the end).
    pub fn read_ifd(&self, data: &[u8], offset: u64) -> Result<(Ifd, u64)> {
        let big = self.big;
        let offset = usize::try_from(offset).map_err(|_| "directory offset out of range")?;
        if offset < 8 || offset >= data.len() {
            return Err("directory offset out of range".into());
        }
        let (count, start) = if big { (self.u64_at(data, offset)?, offset + 8) } else { (self.u16_at(data, offset)? as u64, offset + 2) };
        let entry_size = if big { 20 } else { 12 };
        if count == 0 || count > 65535 || start as u64 + count * entry_size as u64 > data.len() as u64 {
            return Err("unreadable directory".into());
        }
        let inline = if big { 8 } else { 4 };
        let mut entries = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let e = start + i * entry_size;
            let tag = self.u16_at(data, e)?;
            let typ = self.u16_at(data, e + 2)?;
            let n = if big { self.u64_at(data, e + 4)? } else { self.u32_at(data, e + 4)? as u64 };
            let Some((size, unit)) = type_size(typ) else { continue };
            let Some(len) = (size as u64).checked_mul(n).filter(|&l| l <= data.len() as u64) else { continue };
            let len = len as usize;
            let field = e + if big { 12 } else { 8 };
            let at = if len > inline { if big { self.u64_at(data, field)? as usize } else { self.u32_at(data, field)? as usize } } else { field };
            let Some(raw) = data.get(at..at.saturating_add(len)) else { continue };
            let mut bytes = raw.to_vec();
            if !self.little && unit > 1 {
                bytes.chunks_exact_mut(unit).for_each(|c| c.reverse());
            }
            entries.push(Entry { tag, typ, count: n, data: bytes });
        }
        let next_field = start + count as usize * entry_size;
        let next = if big { self.u64_at(data, next_field).unwrap_or(0) } else { self.u32_at(data, next_field).unwrap_or(0) as u64 };
        Ok((Ifd { offset: offset as u64, entries }, next))
    }

    /// The chain of directories starting at `offset`, like libtiff's directory counting: it stops at the first
    /// directory that cannot be read, and at a loop.
    pub fn chain(&self, data: &[u8], mut offset: u64) -> Vec<Ifd> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        while offset != 0 && seen.insert(offset) {
            match self.read_ifd(data, offset) {
                Ok((ifd, next)) => {
                    out.push(ifd);
                    offset = next;
                }
                Err(_) => break,
            }
        }
        out
    }
}
