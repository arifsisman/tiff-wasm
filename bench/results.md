| file | pages | library | load module | open | 1st page (cold) | page (warm, median) | all pages (warm) | module memory | peak RSS |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| color-jpeg-a4-200dpi-3p.tif | 3 | tiff.js | 39 ms | 1.7 ms | 153.2 ms | 105.0 ms | 314 ms | 32.0 MB | 160.7 MB |
| color-jpeg-a4-200dpi-3p.tif | 3 | tiff-wasm | 4 ms | 0.1 ms | 85.4 ms | 55.7 ms | 167 ms | 27.6 MB | 151.6 MB |
| color-lzw-a4-200dpi-2p.tif | 2 | tiff.js | 39 ms | 1.6 ms | 93.1 ms | 64.9 ms | 130 ms | 32.0 MB | 136.8 MB |
| color-lzw-a4-200dpi-2p.tif | 2 | tiff-wasm | 4 ms | 0.1 ms | 47.4 ms | 39.1 ms | 77 ms | 28.0 MB | 132.2 MB |
| fax-g4-a4-300dpi-10p.tif | 10 | tiff.js | 40 ms | 1.6 ms | 65.9 ms | 21.1 ms | 209 ms | 64.0 MB | 229.0 MB |
| fax-g4-a4-300dpi-10p.tif | 10 | tiff-wasm | 4 ms | 0.1 ms | 37.2 ms | 17.2 ms | 172 ms | 36.2 MB | 194.6 MB |
| gray-jpeg-a4-200dpi-3p.tif | 3 | tiff.js | 39 ms | 1.8 ms | 83.9 ms | 48.2 ms | 144 ms | 32.0 MB | 159.1 MB |
| gray-jpeg-a4-200dpi-3p.tif | 3 | tiff-wasm | 3 ms | 0.1 ms | 25.5 ms | 11.9 ms | 36 ms | 20.1 MB | 144.1 MB |
| gray-lzw-a4-200dpi-3p.tif | 3 | tiff.js | 39 ms | 1.6 ms | 61.3 ms | 38.1 ms | 114 ms | 32.0 MB | 135.9 MB |
| gray-lzw-a4-200dpi-3p.tif | 3 | tiff-wasm | 4 ms | 0.1 ms | 22.4 ms | 11.5 ms | 35 ms | 19.9 MB | 138.6 MB |

| library | files | raw | gzip | brotli |
|---|---|---:|---:|---:|
| tiff.js | tiff.min.js | 1536 KB | 394 KB | 303 KB |
| tiff-wasm | tiff_wasm_bg.wasm, tiff_wasm.js, index.js, directory.js, tags.js | 487 KB | 176 KB | 143 KB |
