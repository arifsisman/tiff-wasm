//! tiff-wasm: read, write, merge and split TIFF files, in Rust compiled to WebAssembly.
//!
//! Each [`TiffDecoder`] / [`TiffEncoder`] owns its own memory: no global state and no virtual file system. Freeing
//! one (`free()` in JS) releases the file and every buffer it allocated.

mod ccitt;
mod codec;
mod decode;
pub mod ifd;
#[cfg(feature = "encode")]
mod writer;

pub use decode::{DecodeOptions, Orientation, Page, Raster, Rect, Samples, TiffFile, DEFAULT_MAX_PIXELS};
#[cfg(feature = "encode")]
pub use writer::{parse_tags, EncodeOptions, Mode, RasterInput, TiffWriter};

use wasm_bindgen::prelude::*;

fn js(e: String) -> JsError {
    JsError::new(&e)
}

fn orientation(code: u8) -> Orientation {
    match code {
        1 => Orientation::Libtiff,
        2 => Orientation::Ignore,
        _ => Orientation::Apply,
    }
}

fn region(x: u32, y: u32, width: u32, height: u32) -> Option<Rect> {
    (width > 0 && height > 0).then_some(Rect { x, y, width, height })
}

#[wasm_bindgen]
pub struct TiffDecoder {
    file: TiffFile,
}

#[wasm_bindgen]
impl TiffDecoder {
    /// Opens a TIFF file (the bytes are copied into the decoder). `max_pixels` caps the size of one decode
    /// (0: 2^28 pixels). Throws when the header or first directory is unreadable.
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8], max_pixels: f64) -> Result<TiffDecoder, JsError> {
        let mut file = TiffFile::new(bytes.to_vec()).map_err(js)?;
        if max_pixels > 0.0 {
            file.set_max_pixels(max_pixels as u64);
        }
        Ok(TiffDecoder { file })
    }

    /// Number of pages (main directories).
    #[wasm_bindgen(getter, js_name = pageCount)]
    pub fn page_count(&self) -> u32 {
        self.file.page_count()
    }

    /// Handles of a page's SubIFD images; they work wherever a page index does.
    #[wasm_bindgen(js_name = subPages)]
    pub fn sub_pages(&mut self, page: u32) -> Result<Vec<u32>, JsError> {
        self.file.sub_pages(page).map_err(js)
    }

    /// File offset of a page's directory (main page or SubIFD handle).
    #[wasm_bindgen(js_name = directoryOffset)]
    pub fn directory_offset(&mut self, page: u32) -> Result<f64, JsError> {
        Ok(self.file.ifd(page).map_err(js)?.offset as f64)
    }

    /// Stored width (from the directory only).
    #[wasm_bindgen(js_name = pageWidth)]
    pub fn page_width(&mut self, page: u32) -> Result<u32, JsError> {
        Ok(self.file.page_size(page).map_err(js)?.0)
    }

    /// Stored height (from the directory only).
    #[wasm_bindgen(js_name = pageHeight)]
    pub fn page_height(&mut self, page: u32) -> Result<u32, JsError> {
        Ok(self.file.page_size(page).map_err(js)?.1)
    }

    /// Width and height as rendered with this orientation handling (0 apply, 1 libtiff, 2 ignore).
    #[wasm_bindgen(js_name = displaySize)]
    pub fn display_size(&mut self, page: u32, orientation_code: u8) -> Result<Vec<u32>, JsError> {
        let (w, h) = self.file.display_size(page, orientation(orientation_code)).map_err(js)?;
        Ok(vec![w, h])
    }

    /// RGBA of a page, or of a region in displayed coordinates (`width` 0: the whole page).
    #[wasm_bindgen(js_name = decodeRgba)]
    pub fn decode_rgba(&mut self, page: u32, x: u32, y: u32, width: u32, height: u32, orientation_code: u8) -> Result<Vec<u8>, JsError> {
        let options = DecodeOptions { region: region(x, y, width, height), orientation: orientation(orientation_code) };
        Ok(self.file.decode_with(page, &options).map_err(js)?.rgba)
    }

    /// Samples of a page or of a region in stored coordinates, as a typed array (see `TiffFile::decode_samples`).
    #[wasm_bindgen(js_name = decodeSamples)]
    pub fn decode_samples(&mut self, page: u32, x: u32, y: u32, width: u32, height: u32) -> Result<JsValue, JsError> {
        use js_sys::*;
        let raster = self.file.decode_samples(page, region(x, y, width, height)).map_err(js)?;
        Ok(match raster.data {
            Samples::U8(v) => Uint8Array::from(&v[..]).into(),
            Samples::U16(v) => Uint16Array::from(&v[..]).into(),
            Samples::U32(v) => Uint32Array::from(&v[..]).into(),
            Samples::U64(v) => BigUint64Array::from(&v[..]).into(),
            Samples::I8(v) => Int8Array::from(&v[..]).into(),
            Samples::I16(v) => Int16Array::from(&v[..]).into(),
            Samples::I32(v) => Int32Array::from(&v[..]).into(),
            Samples::I64(v) => BigInt64Array::from(&v[..]).into(),
            Samples::F32(v) => Float32Array::from(&v[..]).into(),
            Samples::F64(v) => Float64Array::from(&v[..]).into(),
        })
    }
}

/// Builds a multi-page TIFF: pages copied losslessly from existing TIFFs (merge, split, reorder) and pages encoded
/// from pixels, in the order they are added.
#[cfg(feature = "encode")]
#[wasm_bindgen]
pub struct TiffEncoder {
    writer: TiffWriter,
}

#[cfg(feature = "encode")]
fn options(compression: u32, dpi: f64, quality: u8, tile_width: u32, tile_height: u32, predictor: bool, tags: &[u8]) -> Result<EncodeOptions, JsError> {
    Ok(EncodeOptions {
        compression,
        dpi,
        quality,
        tile: (tile_width > 0).then_some((tile_width, tile_height)),
        predictor,
        tags: parse_tags(tags).map_err(js)?,
        ..EncodeOptions::default()
    })
}

#[cfg(feature = "encode")]
#[wasm_bindgen]
impl TiffEncoder {
    /// `big`: write a BigTIFF.
    #[wasm_bindgen(constructor)]
    pub fn new(big: bool) -> TiffEncoder {
        TiffEncoder { writer: TiffWriter::with_format(big) }
    }

    /// Pages added so far.
    #[wasm_bindgen(getter, js_name = pageCount)]
    pub fn page_count(&self) -> u32 {
        self.writer.page_count()
    }

    /// Copies pages of a TIFF as they are (no decoding, no re-compression): all of them, or the 0 based `pages` in
    /// the given order. Returns the number of pages added.
    #[wasm_bindgen(js_name = addTiff)]
    pub fn add_tiff(&mut self, bytes: &[u8], pages: Option<Vec<u32>>) -> Result<u32, JsError> {
        self.writer.add_pages(bytes, pages.as_deref()).map_err(js)
    }

    /// Encodes RGBA pixels (`width * height * 4` bytes) as a page. `mode`: 0 auto, 1 bilevel, 2 gray, 3 RGB,
    /// 4 RGBA. `compression`: 0 auto (G4 for bilevel, LZW otherwise) or a TIFF code. `tags`: serialised extra tags.
    #[wasm_bindgen(js_name = addRgba)]
    #[allow(clippy::too_many_arguments)]
    pub fn add_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mode: u8,
        compression: u32,
        threshold: u8,
        dpi: f64,
        quality: u8,
        tile_width: u32,
        tile_height: u32,
        predictor: bool,
        tags: &[u8],
    ) -> Result<(), JsError> {
        let mut o = options(compression, dpi, quality, tile_width, tile_height, predictor, tags)?;
        o.threshold = threshold;
        o.mode = match mode {
            0 => Mode::Auto,
            1 => Mode::Bilevel,
            2 => Mode::Gray,
            3 => Mode::Rgb,
            4 => Mode::Rgba,
            other => return Err(JsError::new(&format!("unknown mode {other}"))),
        };
        self.writer.add_rgba(rgba, width, height, &o).map_err(js)
    }

    /// Encodes samples (chunky, one little-endian element per sample) as a page.
    #[wasm_bindgen(js_name = addRaster)]
    #[allow(clippy::too_many_arguments)]
    pub fn add_raster(
        &mut self,
        data: &[u8],
        width: u32,
        height: u32,
        samples_per_pixel: u32,
        bits: u16,
        format: u16,
        photometric: u16,
        colormap: Option<Vec<u16>>,
        extra: Vec<u16>,
        compression: u32,
        dpi: f64,
        quality: u8,
        tile_width: u32,
        tile_height: u32,
        predictor: bool,
        tags: &[u8],
    ) -> Result<(), JsError> {
        let o = options(compression, dpi, quality, tile_width, tile_height, predictor, tags)?;
        let input = RasterInput { width, height, samples_per_pixel: samples_per_pixel as usize, bits, format, photometric, data, colormap, extra };
        self.writer.add_raster(&input, &o).map_err(js)
    }

    /// The TIFF file. The encoder is empty afterwards and can build another one.
    pub fn finish(&mut self) -> Result<Vec<u8>, JsError> {
        self.writer.finish().map_err(js)
    }
}
