//! tiff-wasm: a TIFF decoder for the browser, in Rust compiled to WebAssembly.
//!
//! Each [`TiffDecoder`] owns its own copy of the file: no global state and no virtual file system. Freeing the
//! decoder (`free()` in JS) releases the file and every buffer it allocated.

mod ccitt;
mod decode;
mod raw;

pub use decode::{Page, TiffFile};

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

    /// Decodes a page to RGBA (`pageWidth * pageHeight * 4` bytes, top row first), ready for `ImageData`.
    #[wasm_bindgen(js_name = decodeRgba)]
    pub fn decode_rgba(&mut self, page: u32) -> Result<Vec<u8>, JsError> {
        Ok(self.file.decode(page).map_err(|e| JsError::new(&e))?.rgba)
    }
}
