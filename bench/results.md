| file | pages | library | load module | open | 1st page (cold) | page (warm, median) | all pages (warm) | module memory | peak RSS |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| color-jpeg-a4-200dpi-3p.tif | 3 | tiff.js | 41 ms | 1.8 ms | 155.5 ms | 106.2 ms | 319 ms | 32.0 MB | 145.4 MB |
| color-jpeg-a4-200dpi-3p.tif | 3 | tiff-wasm | 5 ms | 0.0 ms | 45.6 ms | 27.6 ms | 83 ms | 27.7 MB | 196.5 MB |
| color-lzw-a4-200dpi-2p.tif | 2 | tiff.js | 41 ms | 1.5 ms | 92.8 ms | 66.5 ms | 132 ms | 32.0 MB | 136.1 MB |
| color-lzw-a4-200dpi-2p.tif | 2 | tiff-wasm | 5 ms | 0.1 ms | 50.2 ms | 34.8 ms | 70 ms | 28.1 MB | 151.9 MB |
| fax-g4-a4-300dpi-10p.tif | 10 | tiff.js | 41 ms | 1.7 ms | 65.4 ms | 21.3 ms | 215 ms | 64.0 MB | 230.9 MB |
| fax-g4-a4-300dpi-10p.tif | 10 | tiff-wasm | 4 ms | 0.1 ms | 40.3 ms | 11.8 ms | 118 ms | 44.6 MB | 238.6 MB |
| gray-jpeg-a4-200dpi-3p.tif | 3 | tiff.js | 40 ms | 1.9 ms | 86.4 ms | 49.4 ms | 148 ms | 32.0 MB | 159.7 MB |
| gray-jpeg-a4-200dpi-3p.tif | 3 | tiff-wasm | 4 ms | 0.0 ms | 24.8 ms | 8.5 ms | 26 ms | 20.2 MB | 174.5 MB |
| gray-lzw-a4-200dpi-3p.tif | 3 | tiff.js | 40 ms | 1.6 ms | 62.2 ms | 37.9 ms | 114 ms | 32.0 MB | 134.8 MB |
| gray-lzw-a4-200dpi-3p.tif | 3 | tiff-wasm | 4 ms | 0.0 ms | 22.4 ms | 8.6 ms | 26 ms | 19.9 MB | 159.1 MB |
| library | files | raw | gzip | brotli |
|---|---|---:|---:|---:|
| tiff.js | tiff.min.js | 1536 KB | 394 KB | 303 KB |
| tiff-wasm | tiff_wasm_bg.wasm, tiff_wasm.js, index.js, directory.js, tags.js | 800 KB | 290 KB | 232 KB |
