# Changelog

## Unreleased

- tiff-wasm stays an ES module package (no CommonJS build). `engines.node` is now `>=20.19`: Node 20.19+ / 22.12+
  load it with `require()` too, and Node 18 is past end of life. The README has a "Module format" note (Jest:
  add `tiff-wasm` to the `transformIgnorePatterns` exceptions, or use native ESM mode), and a test requires both
  builds from a `.cjs` file.

## 0.2.0

Breaking:

- `page.decode()` applies Orientation 5-8 (rotates the page), and `page.width` / `page.height` are the displayed
  size. `decode({ orientation: 'libtiff' })` gives 0.1's output (LibTIFF's RGBA interface: flipped, not rotated);
  `info.width` / `info.height` are still the stored size.
- `readRaster()` gives RGB for every YCbCr page (not only JPEG ones).

New:

- Decoding: old-style JPEG (compression 6), ZSTD, LZMA, WebP, SGILog (LogLuv, LogL), CIELab / ICCLab / ITULab,
  YCbCr with any subsampling, any bit depth from 1 to 64 (12-bit...), floats 16/24/32/64-bit, floating-point
  predictor, both byte orders for every sample size.
- `decode({ region })` and `readRaster({ region })`: only the strips or tiles a rectangle touches are decoded.
- `page.subPages`: SubIFD images (reduced resolutions, thumbnails).
- `openTiff(data, { maxPixels })`: a limit on decode size; every decompressor is bounded. Fuzz-tested.
- Writing: `addRaster()` for 16, 32, 64-bit, signed, float, palette and CMYK samples; JPEG and ZSTD compression;
  tiles (`tileSize`); extra tags (`tags`); BigTIFF (`new TiffWriter({ bigtiff: true })`). Copied pages keep their
  Exif, GPS and SubIFDs.
- `tiff-wasm/lite`: the same API without ZSTD, LZMA, WebP and JPEG encoding, at about half the size.
- Faster: 1.1 to 2x faster page decoding than 0.1 (colour JPEG 2x).

## 0.1.0

First release: decoding (CCITT, LZW, Deflate, PackBits, JPEG), tags, raw samples, lossless merge / split, encoding
to G4, LZW, Deflate and PackBits.
