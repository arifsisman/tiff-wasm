// One benchmark run in a fresh process: node bench/run-one.mjs <tiff-wasm|tiff.js> <file>
// Prints JSON: load time, open time, per-page decode times (cold first pass and warm second pass), module memory.
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const [lib, file] = process.argv.slice(2);
const bytes = readFileSync(file);
const now = () => performance.now();
const result = { lib, file: file.split('/').pop(), rssStart: process.memoryUsage().rss };

let t = now();
let open, decodePage, close, moduleMemory;
if (lib === 'tiff-wasm') {
	const wasmBytes = readFileSync(new URL('../pkg/tiff_wasm_bg.wasm', import.meta.url));
	const glue = await import('../pkg/tiff_wasm.js');
	const exports = glue.initSync({ module: wasmBytes });
	const api = await import('../js/index.js');
	api.initSync(wasmBytes);
	moduleMemory = () => exports.memory.buffer.byteLength;
	let reader;
	open = () => {
		reader = api.openTiff(bytes);
		return reader.pageCount;
	};
	decodePage = i => reader.page(i).decode().data.length;
	close = () => reader.close();
} else {
	const Tiff = createRequire(import.meta.url)('tiff.js');
	Tiff.initialize({});
	moduleMemory = () => Tiff.Module.HEAPU8.length;
	let tiff;
	open = () => {
		tiff = new Tiff({ buffer: bytes });
		return tiff.countDirectory();
	};
	decodePage = i => {
		tiff.setDirectory(i);
		return tiff.readRGBAImage().byteLength;
	};
	close = () => tiff.close();
}
result.loadMs = now() - t;

let peakRss = 0;
const sample = () => (peakRss = Math.max(peakRss, process.memoryUsage().rss));
const passes = [];
for (let pass = 0; pass < 2; pass++) {
	t = now();
	const pages = open();
	const openMs = now() - t;
	const times = [];
	for (let i = 0; i < pages; i++) {
		t = now();
		const length = decodePage(i);
		times.push(now() - t);
		if (!length) throw new Error(`page ${i} decoded to nothing`);
		sample();
	}
	close();
	passes.push({ openMs, times });
	result.pages = pages;
}
result.cold = passes[0];
result.warm = passes[1];
result.moduleMemory = moduleMemory();
result.peakRssSampled = peakRss;
console.log(JSON.stringify(result));
