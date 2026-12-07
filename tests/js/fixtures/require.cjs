// Loaded by require.test.mjs: CommonJS code requiring the package by name, through its own `exports`.
const full = require('tiff-wasm');
const lite = require('tiff-wasm/lite');
const encode = (m) => m.encodeTiff([{ width: 2, height: 1, data: new Uint8Array([255, 0, 0, 255, 0, 0, 255, 255]) }]);
const out = {};
for (const [name, m] of [['full', full], ['lite', lite]]) {
	const reader = m.openTiff(encode(m));
	out[name] = { pageCount: reader.pageCount, pixels: Array.from(reader.page(0).decode().data) };
	reader.close();
}
process.stdout.write(JSON.stringify(out));
