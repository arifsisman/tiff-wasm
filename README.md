# tiff-wasm

Read, write, merge and split TIFF files in the browser, in Web Workers and in Node.js. The core is Rust compiled to
WebAssembly, with no C code and no Emscripten: scanned documents (CCITT fax, JPEG), photos, scientific and GIS
rasters (16-bit, float, tiled), multi-page files and BigTIFF.

- **Decode** any page to RGBA, ready for `ImageData`, canvas, `ImageBitmap` or a `Blob`. Colour handling follows
  LibTIFF's RGBA interface: every fixture in the test suite matches LibTIFF 4.7's output pixel for pixel (JPEG and
  colour-space conversions within rounding). Orientation is applied (pages show the way they should).
- **Regions**: decode only `{ x, y, width, height }` of a page; only the strips or tiles it touches are read.
- **Raw samples** (`readRaster`) for image processing: 1 to 64-bit, signed, float (16, 24, 32, 64-bit), palette.
- **Tags** of every page, with Exif and GPS, without decoding pixels; **SubIFD** images (reduced resolutions).
- **Merge, split, reorder** pages without re-encoding them: a G4 page stays the same G4 bytes, and Exif, GPS and
  SubIFDs come along.
- **Encode** images or raw samples as pages: CCITT G4, LZW, Deflate, ZSTD, PackBits or JPEG; 1 to 64-bit, float,
  palette, CMYK; strips or tiles; extra tags; classic TIFF or BigTIFF.
- **Safe on hostile files**: bounded decompression, a pixel limit (`maxPixels`), fuzz-tested on damaged files.
- **Isolated**: every reader and writer owns its memory and frees it on `close()`. No global state, no virtual file
  system.

## Install

```sh
npm install tiff-wasm
```

### Module format

tiff-wasm is an ES module only; there is no CommonJS build. Use `import` (or `await import()`) in browsers, bundlers and
Node. `require('tiff-wasm')` also works on Node 20.19+ / 22.12+, which load ES modules from `require()` (the package has
no top-level await), so every supported Node line can use it from CommonJS code. Jest in its default CommonJS mode does
not transform `node_modules`: add `tiff-wasm` to the `transformIgnorePatterns` exceptions, or run Jest in native ESM
mode.

## Use

```js
import init, { openTiff } from 'tiff-wasm';

await init(); // loads tiff_wasm_bg.wasm once (Node: not needed)

const reader = openTiff(await file.arrayBuffer());
for (const page of reader) {
  console.log(page.index, page.width, page.height, page.info.compression); // 'ccitt-g4', 'jpeg', ...
  const image = page.decode(); // { width, height, data: Uint8ClampedArray (RGBA) }
  context.putImageData(new ImageData(image.data, image.width, image.height), 0, 0);
}
reader.close();
```

### Large images, regions, samples

```js
const reader = openTiff(bytes, { maxPixels: 100_000_000 }); // refuse decodes above this many pixels
const page = reader.page(0);

// A 512 x 512 window of a huge tiled image: only the tiles it touches are decoded.
const tile = page.decode({ region: { x: 4096, y: 2048, width: 512, height: 512 } });

// Reduced-resolution images stored as SubIFDs (pyramids, thumbnails).
const preview = page.subPages.at(-1)?.decode();

// Elevation data as Float32Array, without conversion to 8-bit.
const { width, height, data, sampleFormat } = page.readRaster(); // data: Float32Array, sampleFormat: 'float'
```

### In a Web Worker

```js
// worker.js (module worker)
import init, { openTiff } from 'tiff-wasm';
const ready = init();

onmessage = async ({ data: { bytes, page } }) => {
  await ready;
  const reader = openTiff(bytes);
  try {
    const bitmap = await reader.page(page).toImageBitmap();
    postMessage(bitmap, [bitmap]); // transferred, not copied
  } finally {
    reader.close();
  }
};
```

### Merge, split, encode

```js
import { mergeTiffs, extractPages, splitTiff, encodeTiff, TiffWriter } from 'tiff-wasm';

const merged = mergeTiffs([fileA, fileB, { data: fileC, pages: [0, 2] }]); // Uint8Array
const firstTwo = extractPages(merged, [0, 1]);
const singlePages = splitTiff(merged);

// Scanned pages from a canvas: black and white as CCITT G4 at 300 dpi.
const tiff = encodeTiff(canvas, { mode: 'bilevel', dpi: 300 });

// Or build a file step by step.
const writer = new TiffWriter(); // new TiffWriter({ bigtiff: true }) for BigTIFF
writer.addPages(existingTiff).addImage(imageData, { mode: 'gray', compression: 'deflate' });
writer.addImage(photo, { compression: 'jpeg', quality: 85, tags: { ImageDescription: 'Invoice 42', Artist: 'Scanner 3' } });
// Samples as they are: 16-bit, float, palette, CMYK... in strips or tiles.
writer.addRaster({ width, height, data: new Float32Array(width * height) }, { compression: 'zstd', tileSize: 256 });
const blob = writer.toBlob(); // image/tiff
writer.close();
```

### Lite build

`tiff-wasm/lite` has the same API in about half the size (150 KB gzipped against 276 KB). It reads everything except
ZSTD, LZMA and WebP pages (those throw `TiffError`) and cannot encode JPEG. Good for scanned documents:

```js
import init, { openTiff } from 'tiff-wasm/lite';
await init(); // fetches pkg-lite/tiff_wasm_bg.wasm (or init('/assets/tiff_wasm_lite_bg.wasm'))
```

### Loading the WebAssembly file

`init()` fetches `tiff_wasm_bg.wasm` from next to the package's JS (`new URL('tiff_wasm_bg.wasm', import.meta.url)`).
Vite, webpack 5, Rollup and Parcel bundle it that way. If your bundler leaves the file out (some esbuild setups,
including Angular's), copy `node_modules/tiff-wasm/pkg/tiff_wasm_bg.wasm` (lite: `pkg-lite/tiff_wasm_bg.wasm`) to your
assets and pass its URL:

```js
await init('/assets/tiff_wasm_bg.wasm');
```

`initSync(bytesOrModule)` loads it synchronously. In Node.js, `import ... from 'tiff-wasm'` loads it from disk at import
time.

## API

| | |
|---|---|
| `init(input?)`, `initSync(module)`, `isReady()` | Load the WebAssembly module (once). |
| `openTiff(data, { maxPixels? })` / `new TiffReader(data, options)` | Open a file: `pageCount`, `page(i)`, `pages()`, iteration, `close()`, `Symbol.dispose`. |
| `page.width`, `page.height` | Displayed size (Orientation 5-8 swap them). No decoding. |
| `page.info`, `page.tags` | From the directory: compression, photometric, bits, samples, sample format, alpha, tiles, resolution, orientation, page number, texts; all tags with `exif` and `gps`. |
| `page.subPages` | SubIFD images as pages. |
| `page.decode({ region?, orientation? })` | RGBA `{ width, height, data }`. `orientation`: `'apply'` (default), `'libtiff'` (as LibTIFF/tiff.js: 5-8 flipped, not rotated), `'none'`. |
| `page.toImageData()`, `toImageBitmap()`, `toCanvas()`, `toBlob(type?, q?)`, `toDataURL(type?, q?)` | Display helpers (canvas is `OffscreenCanvas` in workers); take the decode options too. |
| `page.readRaster({ region? })` | Samples for processing: `{ width, height, samplesPerPixel, bitsPerSample, sampleFormat, photometric, data, palette }`. |
| `decodeTiff(data, { pages?, orientation?, maxPixels? })` | RGBA of all (or some) pages in one call. |
| `readTiffInfo(data)`, `countPages(data)` | Info and tags of every page. Pure JS, works without `init()`. |
| `new TiffWriter({ bigtiff? })` | `addPages(source, pages?)`, `addImage(image, options)`, `addRaster(raster, options)`, `finish()`, `toBlob()`, `close()`. |
| `mergeTiffs(sources)`, `extractPages(data, pages)`, `splitTiff(data)`, `encodeTiff(images, options)` | One-call writing. |
| `Tags` | `get(numberOrName)`, `has()`, `nameOf()`, iteration, `toJSON()`, `exif`, `gps`. |
| `TiffError` | Thrown for unreadable input, closed objects and wrong arguments. |

Encode options (`addImage`, `addRaster`, `encodeTiff`):

- `mode` (`addImage` only): `'auto'` picks bilevel, gray, RGB or RGBA, whichever holds the pixels exactly; or one of those.
  `threshold`: bilevel cut-off, default 128.
- `compression`: `'auto'` (G4 for bilevel, otherwise LZW), `'none'`, `'ccitt-g4'`, `'lzw'`, `'deflate'`, `'zstd'`,
  `'packbits'`, `'jpeg'` (8-bit gray or RGB; `quality` 1-100, default 90).
- `predictor`: horizontal (floating-point for floats) predictor with LZW, Deflate and ZSTD, default `true`.
- `tileSize`: a multiple of 16, or `{ width, height }`, to write tiles instead of strips.
- `dpi`: resolution to record.
- `tags`: extra tags by name or number: `{ ImageDescription: 'x', Copyright: '(c) me', 65000: { type: 'double', value: [1, 2] } }`.
  Types are inferred (string: ASCII, integers: SHORT/LONG/SLONG, fractions: RATIONAL, typed arrays: their own type).
  Tags that describe the pixel layout are written by the encoder and refused here.

`addRaster(raster)`: `{ width, height, data, samplesPerPixel?, photometric?, bitsPerSample?, palette?, alpha? }`; `data` is
a typed array, chunky, one element per sample (Uint8/16/32, BigUint64, Int8/16/32, BigInt64, Float32/64).

Full types: [`js/index.d.ts`](js/index.d.ts) (TypeScript 5.7+).

## What it reads

| | |
|---|---|
| Compression | none, CCITT RLE / G3 1D/2D / G4, LZW, Deflate (both codes), PackBits, JPEG, old-style JPEG (code 6, all three variants), ZSTD, LZMA, WebP, SGILog / SGILog24... see below |
| Pixels | bilevel; gray, RGB, CMYK and palette from 1 to 64 bits (any bit depth such as 12-bit); signed; float 16/24/32/64-bit; alpha (associated and not); YCbCr with any subsampling; CIELab, ICCLab, LogL, LogLuv |
| Layout | strips and tiles, chunky and planar, predictor 2 and 3 (float), FillOrder 2, both byte orders, all eight orientations, multi-page, SubIFDs, Exif/GPS, BigTIFF |

Not supported: LERC and JPEG XL compression, 12-bit JPEG, SGILog24 (LogLuv 24-bit), CCITT uncompressed mode.

## Performance

Node 22 on an Apple M1 Pro. tiff.js 1.0.0 (LibTIFF compiled with Emscripten) is the comparison. Each
library runs in a fresh process; "page" is the median warm decode of one page to RGBA.

| file | tiff.js page | tiff-wasm page | tiff.js module memory | tiff-wasm module memory |
|---|---:|---:|---:|---:|
| fax G4, A4 300 dpi, 10 pages | 21.3 ms | 11.8 ms | 64 MB | 45 MB |
| colour JPEG, A4 200 dpi | 106 ms | 28 ms | 32 MB | 28 MB |
| gray JPEG, A4 200 dpi | 49 ms | 8.5 ms | 32 MB | 20 MB |
| gray LZW, A4 200 dpi | 38 ms | 8.6 ms | 32 MB | 20 MB |
| colour LZW, A4 200 dpi | 67 ms | 35 ms | 32 MB | 28 MB |

Module load: 5 ms against 41 ms. Download: 752 KB raw / 276 KB gzip / 220 KB brotli (lite: 400 KB / 150 KB / 122 KB), against tiff.js's 1.5 MB / 394 KB /
303 KB. Run it yourself with `node bench/make-samples.mjs && npm run bench`.

## Build from source

Needs Rust with the `wasm32-unknown-unknown` target, [wasm-pack](https://rustwasm.github.io/wasm-pack/) and binaryen's
`wasm-opt`.

```sh
npm run build       # Rust -> pkg/ and pkg-lite/
npm test            # Rust tests, JS tests, type check
npm run fixtures    # regenerate tests/fixtures (needs LibTIFF's tools: tiffcp, tiff2rgba)
```

Cargo features, all on by default, with their gzipped cost: `jpeg` (JPEG and old-style JPEG decoding, 51 KB), `zstd`
(24 KB), `lzma` (12 KB), `webp` (53 KB), `encode` (writing, 34 KB) and `jpeg-encode` (15 KB). `--no-default-features`
builds a decoder of 63 KB gzipped. The Rust crate can be used without WebAssembly too: `TiffFile` and `TiffWriter`.

The tests check decoding against LibTIFF 4.7 (`tiff2rgba`, and tiff.js in the JS tests), raw samples of formats LibTIFF
does not render (floats, 12-bit, signed) against the values they were written from, and tags against an independent
pure-JS decoder. Every written file is checked with LibTIFF's `tiffinfo -D` and `tiff2rgba`. A mutation fuzz test runs
every fixture through random corruption and truncation.

## License

MIT
