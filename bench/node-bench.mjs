// Compares tiff-wasm with tiff.js (LibTIFF in Emscripten) on bench/samples/*.tif: decode time per page, peak
// memory (max RSS of a fresh process per library and file, from /usr/bin/time) and bundle size.
// Run `node bench/make-samples.mjs` first. Writes bench/results.json and prints Markdown tables.
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { gzipSync, brotliCompressSync } from 'node:zlib';

const here = new URL('.', import.meta.url).pathname;
const samples = readdirSync(here + 'samples').filter(f => f.endsWith('.tif')).sort();
const libs = ['tiff.js', 'tiff-wasm'];
const RUNS = 3;

const median = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const mb = bytes => (bytes / 1024 / 1024).toFixed(1);
const kb = bytes => (bytes / 1024).toFixed(0);

function run(lib, file) {
	// macOS /usr/bin/time -l reports "maximum resident set size" in bytes.
	const out = execFileSync('/usr/bin/time', ['-l', process.execPath, here + 'run-one.mjs', lib, file], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
	return JSON.parse(out.trim().split('\n').pop());
}

function runWithRss(lib, file) {
	const result = execFileSync('sh', ['-c', `/usr/bin/time -l "${process.execPath}" "${here}run-one.mjs" "${lib}" "${file}" 2>&1 1>/dev/null | grep "maximum resident"`], { encoding: 'utf8' });
	return Number(result.trim().split(/\s+/)[0]);
}

const rows = [];
for (const sample of samples) {
	const file = here + 'samples/' + sample;
	for (const lib of libs) {
		const results = Array.from({ length: RUNS }, () => run(lib, file));
		const rss = median(Array.from({ length: RUNS }, () => runWithRss(lib, file)));
		const warm = results.flatMap(r => r.warm.times);
		const firstPage = median(results.map(r => r.cold.times[0]));
		rows.push({
			sample,
			lib,
			pages: results[0].pages,
			loadMs: median(results.map(r => r.loadMs)),
			openMs: median(results.map(r => r.warm.openMs)),
			firstPageMs: firstPage,
			pageMs: median(warm),
			totalMs: median(results.map(r => r.warm.times.reduce((a, b) => a + b, 0))),
			moduleMemory: results[0].moduleMemory,
			maxRss: rss,
		});
		process.stderr.write(`${sample} ${lib} done\n`);
	}
}

// Bundle sizes: what a browser downloads.
const files = {
	'tiff.js': ['../node_modules/tiff.js/tiff.min.js'],
	'tiff-wasm': ['../pkg/tiff_wasm_bg.wasm', '../pkg/tiff_wasm.js', '../js/index.js', '../js/directory.js', '../js/tags.js'],
};
const sizes = Object.fromEntries(
	Object.entries(files).map(([lib, list]) => {
		const contents = list.map(f => readFileSync(new URL(f, import.meta.url)));
		const sum = fn => contents.reduce((total, c) => total + fn(c), 0);
		return [lib, { files: list.map(f => f.split('/').pop()), raw: sum(c => c.length), gzip: sum(c => gzipSync(c, { level: 9 }).length), brotli: sum(c => brotliCompressSync(c).length) }];
	}),
);

writeFileSync(here + 'results.json', JSON.stringify({ date: new Date().toISOString(), node: process.version, rows, sizes }, null, 2));

console.log('| file | pages | library | load module | open | 1st page (cold) | page (warm, median) | all pages (warm) | module memory | peak RSS |');
console.log('|---|---:|---|---:|---:|---:|---:|---:|---:|---:|');
for (const r of rows) {
	console.log(`| ${r.sample} | ${r.pages} | ${r.lib} | ${r.loadMs.toFixed(0)} ms | ${r.openMs.toFixed(1)} ms | ${r.firstPageMs.toFixed(1)} ms | ${r.pageMs.toFixed(1)} ms | ${r.totalMs.toFixed(0)} ms | ${mb(r.moduleMemory)} MB | ${mb(r.maxRss)} MB |`);
}
console.log('\n| library | files | raw | gzip | brotli |');
console.log('|---|---|---:|---:|---:|');
for (const [lib, s] of Object.entries(sizes)) console.log(`| ${lib} | ${s.files.join(', ')} | ${kb(s.raw)} KB | ${kb(s.gzip)} KB | ${kb(s.brotli)} KB |`);
