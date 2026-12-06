# tiff-wasm

Read, write, merge and split TIFF files in the browser, in Web Workers and in Node.js. The core is Rust compiled to
WebAssembly. It is made for scanned documents: CCITT G3/G4 fax, LZW, Deflate, PackBits, JPEG, palette, and
multi-page files.

- **Decode** any page to RGBA, ready for `ImageData`, canvas, `ImageBitmap` or a `Blob`. Pages render the way
  LibTIFF's RGBA interface does: every fixture in the test suite matches LibTIFF's output pixel for pixel (JPEG within
  rounding).
- **Raw samples** (`readRaster`) for image processing: 1 to 64-bit, integer and float, palette indices.
- **Tags** of every page, with Exif and GPS, without decoding pixels.
- **Merge, split, reorder** pages without re-encoding them: a G4 page stays the same G4 bytes.
- **Encode** images as TIFF pages: CCITT G4 for black and white, gray, RGB or RGBA with LZW, Deflate or PackBits.
- **Small and isolated**: 176 KB gzipped in total. Every reader and writer owns its memory and frees it on `close()`.
  There is no global module state, no virtual file system, and nothing to tune up front.

## Install

```sh
npm install tiff-wasm
```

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
const writer = new TiffWriter();
writer.addPages(existingTiff).addImage(imageData, { mode: 'gray', compression: 'deflate' });
const blob = writer.toBlob(); // image/tiff
writer.close();
```

### Loading the WebAssembly file

`init()` fetches `tiff_wasm_bg.wasm` from next to the package's JS (`new URL('tiff_wasm_bg.wasm', import.meta.url)`).
Vite, webpack 5, Rollup and Parcel bundle it that way. If your bundler leaves the file out (some esbuild setups,
including Angular's), copy `node_modules/tiff-wasm/pkg/tiff_wasm_bg.wasm` to your assets and pass its URL:

```js
await init('/assets/tiff_wasm_bg.wasm');
```

`initSync(bytesOrModule)` loads it synchronously. In Node.js, `import ... from 'tiff-wasm'` loads it from disk at import
time.

## API

| | |
|---|---|
| `init(input?)`, `initSync(module)`, `isReady()` | Load the WebAssembly module (once). |
| `openTiff(data)` / `new TiffReader(data)` | Open a file: `pageCount`, `page(i)`, `pages()`, iteration, `close()`, `Symbol.dispose`. |
| `page.width`, `page.height`, `page.info`, `page.tags` | From the directory, no decoding. `info`: compression, photometric, bits, samples, alpha, resolution, orientation, page number, texts. |
| `page.decode()` | RGBA `{ width, height, data }`. |
| `page.toImageData()`, `toImageBitmap()`, `toCanvas()`, `toBlob(type?, q?)`, `toDataURL(type?, q?)` | Display helpers (canvas is `OffscreenCanvas` in workers). |
| `page.readRaster()` | Samples for processing: `{ width, height, samplesPerPixel, bitsPerSample, photometric, data, palette }`. |
| `decodeTiff(data, { pages? })` | RGBA of all (or some) pages in one call. |
| `readTiffInfo(data)`, `countPages(data)` | Info and tags of every page. Pure JS, works without `init()`. |
| `new TiffWriter()` | `addPages(source, pages?)`, `addImage(image, options)`, `finish()`, `toBlob()`, `close()`. |
| `mergeTiffs(sources)`, `extractPages(data, pages)`, `splitTiff(data)`, `encodeTiff(images, options)` | One-call writing. |
| `Tags` | `get(numberOrName)`, `has()`, `nameOf()`, iteration, `toJSON()`, `exif`, `gps`. |
| `TiffError` | Thrown for unreadable input, closed objects and wrong arguments. |

Encode options: `mode` (`'auto'` picks bilevel, gray, RGB or RGBA, whichever holds the pixels exactly; or one of
those), `compression` (`'auto'` = G4 for bilevel, otherwise LZW; `'none'`, `'ccitt-g4'`, `'lzw'`, `'deflate'`,
`'packbits'`), `threshold` (bilevel cut-off, default 128), `dpi`.

Full types: [`js/index.d.ts`](js/index.d.ts) (TypeScript 5.7+).

## What it reads

| | |
|---|---|
| Compression | none, CCITT RLE (Modified Huffman), CCITT G3 1D/2D, CCITT G4, LZW, Deflate (both codes), PackBits, JPEG (new style, code 7) |
| Pixels | bilevel, gray 1/2/4/8/16/32-bit and float, palette 1/2/4/8-bit, RGB/RGBA 8/16-bit, CMYK, YCbCr (JPEG) |
| Layout | strips and tiles, chunky and planar, predictor 2, FillOrder 2, all orientations (rendered as LibTIFF does), multi-page, BigTIFF |

Not supported: old-style JPEG (compression 6), CCITT uncompressed mode, subsampled YCbCr without JPEG, LogLuv/CIELab.
Writing produces classic (not Big) TIFF up to 4 GiB and does not encode JPEG.

## Performance

Node 22 on an Apple M1 Pro. tiff.js 1.0.0 (LibTIFF compiled with Emscripten) is the comparison. Each
library runs in a fresh process; "page" is the median warm decode of one page to RGBA.

| file | tiff.js page | tiff-wasm page | tiff.js module memory | tiff-wasm module memory |
|---|---:|---:|---:|---:|
| fax G4, A4 300 dpi, 10 pages | 21.1 ms | 17.2 ms | 64 MB | 36 MB |
| colour JPEG, A4 200 dpi | 105 ms | 56 ms | 32 MB | 28 MB |
| gray JPEG, A4 200 dpi | 48 ms | 12 ms | 32 MB | 20 MB |
| gray LZW, A4 200 dpi | 38 ms | 12 ms | 32 MB | 20 MB |
| colour LZW, A4 200 dpi | 65 ms | 39 ms | 32 MB | 28 MB |

Module load: 4 ms against 40 ms. Download: 487 KB raw / 176 KB gzip / 143 KB brotli, against tiff.js's 1.5 MB / 394 KB /
303 KB. Run it yourself with `node bench/make-samples.mjs && npm run bench`.

## Build from source

Needs Rust with the `wasm32-unknown-unknown` target, [wasm-pack](https://rustwasm.github.io/wasm-pack/) and binaryen's
`wasm-opt`.

```sh
npm run build       # Rust -> pkg/
npm test            # Rust tests, JS tests, type check
npm run fixtures    # regenerate tests/fixtures (needs LibTIFF's tools: tiffcp, tiff2rgba)
```

Cargo features: `jpeg` (JPEG decoding, about 49 KB gzipped) and `encode` (writing, about 29 KB) are on by default.
`--no-default-features` builds a decoder of about 87 KB gzipped.

The tests check decoding against LibTIFF (`tiff2rgba`, and tiff.js in the JS tests) and against an independent
pure-JS decoder for raw samples and tag values. Every written file is checked with LibTIFF's `tiffinfo -D` and
`tiff2rgba`.

## License

MIT
