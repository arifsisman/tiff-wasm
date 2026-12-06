//! Decompression of one strip or tile. Every decoder is bounded by the size the chunk can hold, so a hostile file
//! cannot make it allocate more, and lenient like libtiff with `stoponerr = 0`: a broken stream keeps what was
//! decoded before the error.

use std::io::{self, Read, Write};

use crate::ifd::Result;

/// A writer that keeps at most `limit` bytes and then reports an error, stopping the decoder.
pub struct Bounded {
    pub out: Vec<u8>,
    limit: usize,
}

impl Bounded {
    pub fn new(limit: usize) -> Self {
        Bounded { out: Vec::with_capacity(limit.min(1 << 24)), limit }
    }
}

impl Write for Bounded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let room = self.limit - self.out.len();
        if room == 0 {
            return Err(io::Error::other("chunk is larger than its size"));
        }
        let n = buf.len().min(room);
        self.out.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn lzw(mut input: &[u8], limit: usize) -> Vec<u8> {
    // Straight into the chunk's buffer. Errors (a missing end code, a broken tail) keep the output so far.
    let mut out = vec![0u8; limit];
    let mut written = 0;
    let mut decoder = weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8);
    while written < limit {
        let result = decoder.decode_bytes(input, &mut out[written..]);
        input = &input[result.consumed_in..];
        written += result.consumed_out;
        match result.status {
            Ok(weezl::LzwStatus::Ok) if result.consumed_in + result.consumed_out > 0 => {}
            _ => break,
        }
    }
    out.truncate(written);
    out
}

pub fn deflate(input: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(limit.min(1 << 24));
    let _ = flate2::read::ZlibDecoder::new(input).take(limit as u64).read_to_end(&mut out);
    out
}

pub fn packbits(mut input: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(limit.min(1 << 24));
    while out.len() < limit && !input.is_empty() {
        let n = input[0] as i8;
        input = &input[1..];
        if n >= 0 {
            let len = (n as usize + 1).min(input.len()).min(limit - out.len());
            out.extend_from_slice(&input[..len]);
            input = &input[(n as usize + 1).min(input.len())..];
        } else if n != -128 {
            let Some(&value) = input.first() else { break };
            let len = ((1 - n as isize) as usize).min(limit - out.len());
            out.resize(out.len() + len, value);
            input = &input[1..];
        }
    }
    out
}

#[cfg(feature = "zstd")]
pub fn zstd(input: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut source = input;
    let decoder = ruzstd::decoding::StreamingDecoder::new(&mut source).map_err(|e| format!("ZSTD: {e}"))?;
    let mut out = Vec::with_capacity(limit.min(1 << 24));
    let _ = decoder.take(limit as u64).read_to_end(&mut out);
    Ok(out)
}

/// LZMA (compression 34925): an .xz stream as libtiff writes it, LZMA2 behind an optional delta filter (which
/// lzma-rs does not know, so the container is read here).
#[cfg(feature = "lzma")]
pub fn lzma(input: &[u8], limit: usize) -> Vec<u8> {
    xz(input, limit).unwrap_or_default()
}

#[cfg(feature = "lzma")]
fn xz(input: &[u8], limit: usize) -> Option<Vec<u8>> {
    fn vli(data: &[u8], at: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..9 {
            let b = *data.get(*at)?;
            *at += 1;
            v |= ((b & 0x7f) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    if input.get(..6)? != b"\xfd7zXZ\0" {
        return None;
    }
    let block = input.get(12..)?;
    let header_size = (*block.first()? as usize + 1) * 4;
    let header = block.get(..header_size)?;
    let flags = header[1];
    let mut at = 2;
    if flags & 0x40 != 0 {
        vli(header, &mut at)?;
    }
    if flags & 0x80 != 0 {
        vli(header, &mut at)?;
    }
    let mut delta = None;
    for _ in 0..=(flags & 3) {
        let id = vli(header, &mut at)?;
        let size = vli(header, &mut at)? as usize;
        let props = header.get(at..at + size)?;
        at += size;
        match id {
            0x03 => delta = Some(*props.first()? as usize + 1),
            0x21 => {}
            _ => return None,
        }
    }
    let mut out = Bounded::new(limit);
    let _ = lzma_rs::lzma2_decompress(&mut io::BufReader::new(&block[header_size..]), &mut out);
    let mut data = out.out;
    if let Some(dist) = delta {
        for i in dist..data.len() {
            data[i] = data[i].wrapping_add(data[i - dist]);
        }
    }
    Some(data)
}

/// A WebP chunk: RGB or RGBA pixels, and the number of channels.
#[cfg(feature = "webp")]
pub fn webp(input: &[u8], limit: usize) -> Result<(Vec<u8>, usize, u32)> {
    let mut decoder = image_webp::WebPDecoder::new(io::Cursor::new(input)).map_err(|e| format!("WebP: {e}"))?;
    let (w, _) = decoder.dimensions();
    let size = decoder.output_buffer_size().ok_or("WebP: image too large")?;
    if size > limit {
        return Err("WebP chunk is larger than its tile".into());
    }
    let mut out = vec![0; size];
    decoder.read_image(&mut out).map_err(|e| format!("WebP: {e}"))?;
    Ok((out, if decoder.has_alpha() { 4 } else { 3 }, w))
}

/// A JPEG stream decoded without colour conversion: the components as stored, interleaved (YCbCr stays YCbCr),
/// with the width and the number of components.
#[cfg(feature = "jpeg")]
pub fn jpeg(stream: Vec<u8>, limit: usize) -> Result<(Vec<u8>, usize, u32, u32)> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let mut decoder = zune_jpeg::JpegDecoder::new(ZCursor::new(stream));
    decoder.decode_headers().map_err(|e| format!("JPEG: {e:?}"))?;
    let mut options = DecoderOptions::default().set_max_width(1 << 16).set_max_height(1 << 16).set_strict_mode(false);
    if let Some(colorspace) = decoder.input_colorspace() {
        options = options.jpeg_set_out_colorspace(colorspace);
    }
    decoder.set_options(options);
    let size = decoder.output_buffer_size().ok_or("JPEG: no image")?;
    if size > limit {
        return Err("JPEG image is larger than its chunk".into());
    }
    let info = decoder.info().ok_or("JPEG: no image")?;
    let pixels = decoder.decode().map_err(|e| format!("JPEG: {e:?}"))?;
    let components = info.components as usize;
    Ok((pixels, components.max(1), info.width as u32, info.height as u32))
}

/// A new-style JPEG chunk (compression 7): the page's JPEGTables (SOI, tables, EOI) go in front of the chunk's
/// stream (SOI dropped from the chunk, EOI from the tables).
#[cfg(feature = "jpeg")]
pub fn jpeg_chunk(input: &[u8], tables: Option<&[u8]>, limit: usize) -> Result<(Vec<u8>, usize, u32, u32)> {
    let stream = match tables {
        Some(t) if t.len() > 4 && input.len() >= 2 => {
            let mut s = Vec::with_capacity(t.len() + input.len());
            s.extend_from_slice(&t[..t.len() - 2]);
            s.extend_from_slice(&input[2..]);
            s
        }
        _ => input.to_vec(),
    };
    jpeg(stream, limit)
}

/// Whether a JPEG stream holds a scan (start-of-scan marker).
pub fn has_scan(stream: &[u8]) -> bool {
    let mut i = 2;
    while i + 4 <= stream.len() {
        if stream[i] != 0xFF {
            return false;
        }
        let marker = stream[i + 1];
        if marker == 0xDA {
            return true;
        }
        if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) || marker == 0xFF {
            i += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        let len = u16::from_be_bytes([stream[i + 2], stream[i + 3]]) as usize;
        i += 2 + len;
    }
    false
}

/// Old-style JPEG (compression 6) tables, as TIFF 6.0 section 22 stores them.
pub struct OldJpeg<'a> {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    /// YCbCrSubsampling of the luma component; (1, 1) for gray / RGB.
    pub sampling: (u8, u8),
    pub restart: u16,
    pub qtables: Vec<&'a [u8]>,
    pub dctables: Vec<&'a [u8]>,
    pub actables: Vec<&'a [u8]>,
}

/// A JPEG header (SOI, DQT, DHT, SOF0, DRI, SOS) built from old-style JPEG tables; the scan data follows it.
pub fn old_jpeg_header(t: &OldJpeg) -> Result<Vec<u8>> {
    let mut out = vec![0xFF, 0xD8];
    let segment = |out: &mut Vec<u8>, marker: u8, body: &[u8]| {
        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(body);
    };
    for (i, q) in t.qtables.iter().enumerate() {
        let mut body = vec![i as u8];
        body.extend_from_slice(q.get(..64).ok_or("old-style JPEG: short quantisation table")?);
        segment(&mut out, 0xDB, &body);
    }
    let huffman = |table: &[u8]| -> Result<Vec<u8>> {
        let counts = table.get(..16).ok_or("old-style JPEG: short Huffman table")?;
        let n: usize = counts.iter().map(|&c| c as usize).sum();
        Ok(table.get(..16 + n).ok_or("old-style JPEG: short Huffman table")?.to_vec())
    };
    for (i, d) in t.dctables.iter().enumerate() {
        let mut body = vec![i as u8];
        body.extend(huffman(d)?);
        segment(&mut out, 0xC4, &body);
    }
    for (i, a) in t.actables.iter().enumerate() {
        let mut body = vec![0x10 | i as u8];
        body.extend(huffman(a)?);
        segment(&mut out, 0xC4, &body);
    }
    let mut sof = vec![8];
    sof.extend_from_slice(&(t.height as u16).to_be_bytes());
    sof.extend_from_slice(&(t.width as u16).to_be_bytes());
    sof.push(t.components as u8);
    for c in 0..t.components {
        let sampling = if c == 0 { (t.sampling.0 << 4) | t.sampling.1 } else { 0x11 };
        let q = c.min(t.qtables.len().saturating_sub(1)) as u8;
        sof.extend_from_slice(&[c as u8 + 1, sampling, q]);
    }
    segment(&mut out, 0xC0, &sof);
    if t.restart > 0 {
        segment(&mut out, 0xDD, &t.restart.to_be_bytes());
    }
    let mut sos = vec![t.components as u8];
    for c in 0..t.components {
        let dc = c.min(t.dctables.len().saturating_sub(1)) as u8;
        let ac = c.min(t.actables.len().saturating_sub(1)) as u8;
        sos.extend_from_slice(&[c as u8 + 1, (dc << 4) | ac]);
    }
    sos.extend_from_slice(&[0, 63, 0]);
    segment(&mut out, 0xDA, &sos);
    Ok(out)
}

/// SGILOG (compression 34676) rows: byte planes, most significant first, each run-length coded. `bytes` is 2 for
/// LogL (16-bit values) and 4 for LogLuv (32-bit). Returns the values of `pixels * rows` pixels.
pub fn sgilog(input: &[u8], pixels: usize, rows: usize, bytes: usize) -> Vec<u32> {
    let mut out = vec![0u32; pixels * rows];
    let mut p = 0usize;
    'rows: for row in out.chunks_exact_mut(pixels) {
        for plane in 0..bytes {
            let shift = 8 * (bytes - 1 - plane);
            let mut i = 0;
            while i < pixels {
                let Some(&code) = input.get(p) else { break 'rows };
                p += 1;
                if code >= 128 {
                    let Some(&b) = input.get(p) else { break 'rows };
                    p += 1;
                    for _ in 0..(code as usize + 2 - 128) {
                        if i == pixels {
                            break;
                        }
                        row[i] |= (b as u32) << shift;
                        i += 1;
                    }
                } else {
                    for _ in 0..code {
                        if i == pixels {
                            break;
                        }
                        let Some(&b) = input.get(p) else { break 'rows };
                        p += 1;
                        row[i] |= (b as u32) << shift;
                        i += 1;
                    }
                }
            }
        }
    }
    out
}

/// LogL16 luminance.
pub fn log_l16(p: u32) -> f32 {
    let le = p & 0x7fff;
    if le == 0 {
        return 0.0;
    }
    let y = (std::f64::consts::LN_2 / 256.0 * (le as f64 + 0.5) - std::f64::consts::LN_2 * 64.0).exp();
    (if p & 0x8000 != 0 { -y } else { y }) as f32
}

/// LogLuv32 to CIE XYZ.
pub fn log_luv32(p: u32) -> [f32; 3] {
    let l = log_l16(p >> 16);
    if l <= 0.0 {
        return [0.0; 3];
    }
    let u = (1.0 / 410.0) * (((p >> 8) & 0xff) as f64 + 0.5);
    let v = (1.0 / 410.0) * ((p & 0xff) as f64 + 0.5);
    let s = 1.0 / (6.0 * u - 16.0 * v + 12.0);
    let (x, y) = (9.0 * u * s, 4.0 * v * s);
    let l = l as f64;
    [(x / y * l) as f32, l as f32, ((1.0 - x - y) / y * l) as f32]
}
