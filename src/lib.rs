//! tiff-wasm: a TIFF decoder for the browser, in Rust compiled to WebAssembly.
//!
//! Each [`TiffDecoder`] owns its own copy of the file: no global state and no virtual file system. Freeing the
//! decoder (`free()` in JS) releases the file and every buffer it allocated.

mod ccitt;
mod decode;
mod raw;
#[cfg(feature = "encode")]
mod writer;

pub use decode::{Page, Samples, TiffFile};
#[cfg(feature = "encode")]
pub use writer::{EncodeOptions, Mode, TiffWriter};

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct TiffDecoder {
    file: TiffFile,
}

#[wasm_bindgen]
impl TiffDecoder {
    /// Opens a TIFF file (the bytes are copied into the decoder). Throws when the header or first directory is
    /// unreadable.
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8]) -> Result<TiffDecoder, JsError> {
        Ok(TiffDecoder { file: TiffFile::new(bytes.to_vec()).map_err(|e| JsError::new(&e))? })
    }

    /// Number of pages (directories).
    #[wasm_bindgen(getter, js_name = pageCount)]
    pub fn page_count(&self) -> u32 {
        self.file.page_count()
    }

    /// Page width from the directory only (0 based page index).
    #[wasm_bindgen(js_name = pageWidth)]
    pub fn page_width(&mut self, page: u32) -> Result<u32, JsError> {
        Ok(self.file.page_size(page).map_err(|e| JsError::new(&e))?.0)
    }

    /// Page height from the directory only (0 based page index).
    #[wasm_bindgen(js_name = pageHeight)]
    pub fn page_height(&mut self, page: u32) -> Result<u32, JsError> {
        Ok(self.file.page_size(page).map_err(|e| JsError::new(&e))?.1)
    }

    /// Decodes a page to its samples as image-js `tiff` gives them in `ifd.data` (a Uint8Array, Uint16Array,
    /// Uint32Array, Int8/16/32Array, Float32Array or Float64Array): chunky, one element per sample, stored row order.
    #[wasm_bindgen(js_name = decodeSamples)]
    pub fn decode_samples(&mut self, page: u32) -> Result<JsValue, JsError> {
        use js_sys::*;
        Ok(match self.file.decode_samples(page).map_err(|e| JsError::new(&e))? {
            Samples::U8(v) => Uint8Array::from(&v[..]).into(),
            Samples::U16(v) => Uint16Array::from(&v[..]).into(),
            Samples::U32(v) => Uint32Array::from(&v[..]).into(),
            Samples::F32(v) => Float32Array::from(&v[..]).into(),
            Samples::F64(v) => Float64Array::from(&v[..]).into(),
            Samples::I8(v) => Int8Array::from(&v[..]).into(),
            Samples::I16(v) => Int16Array::from(&v[..]).into(),
            Samples::I32(v) => Int32Array::from(&v[..]).into(),
        })
    }

    /// Decodes a page to RGBA (`pageWidth * pageHeight * 4` bytes, top row first), ready for `ImageData`.
    #[wasm_bindgen(js_name = decodeRgba)]
    pub fn decode_rgba(&mut self, page: u32) -> Result<Vec<u8>, JsError> {
        Ok(self.file.decode(page).map_err(|e| JsError::new(&e))?.rgba)
    }
}

#[cfg(feature = "encode")]
/// Builds a multi-page TIFF: pages copied losslessly from existing TIFFs (merge, split, reorder) and pages encoded
/// from RGBA pixels, in the order they are added.
#[cfg(feature = "encode")]
#[wasm_bindgen]
pub struct TiffEncoder {
    writer: TiffWriter,
}

#[cfg(feature = "encode")]
#[wasm_bindgen]
impl TiffEncoder {
    #[wasm_bindgen(constructor)]
    pub fn new() -> TiffEncoder {
        TiffEncoder { writer: TiffWriter::new() }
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
        self.writer.add_pages(bytes, pages.as_deref()).map_err(|e| JsError::new(&e))
    }

    /// Encodes RGBA pixels (`width * height * 4` bytes) as a page.
    /// `mode`: 0 auto, 1 bilevel, 2 gray, 3 RGB, 4 RGBA. `compression`: 0 auto (G4 for bilevel, LZW otherwise),
    /// 1 none, 4 CCITT G4, 5 LZW, 8 Deflate, 32773 PackBits. `threshold`: bilevel cut-off (luminance).
    /// `dpi`: resolution, 0 to leave it out.
    #[wasm_bindgen(js_name = addRgba)]
    pub fn add_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        mode: u8,
        compression: u32,
        threshold: u8,
        dpi: f64,
    ) -> Result<(), JsError> {
        let mode = match mode {
            0 => Mode::Auto,
            1 => Mode::Bilevel,
            2 => Mode::Gray,
            3 => Mode::Rgb,
            4 => Mode::Rgba,
            other => return Err(JsError::new(&format!("unknown mode {other}"))),
        };
        let options = EncodeOptions { mode, compression, threshold, dpi };
        self.writer.add_rgba(rgba, width, height, &options).map_err(|e| JsError::new(&e))
    }

    /// The TIFF file. The encoder is empty afterwards and can build another one.
    pub fn finish(&mut self) -> Result<Vec<u8>, JsError> {
        self.writer.finish().map_err(|e| JsError::new(&e))
    }
}

#[cfg(feature = "encode")]
impl Default for TiffEncoder {
    fn default() -> Self {
        Self::new()
    }
}
