// Public API tests. Decoding results are also checked against two independent decoders, used here only as
// references (dev dependencies): LibTIFF compiled to JS (tiff.js) for RGBA, and image-js `tiff` for raw samples
// and tag values.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

import * as referenceSamples from 'tiff';
import {
	TiffError, TiffReader, TiffWriter, Tags, countPages, decodeTiff, encodeTiff, extractPages, isReady, mergeTiffs,
	openTiff, readTiffInfo, splitTiff,
} from '../../js/node.js';

const require = createRequire(import.meta.url);
const LibTiff = require('tiff.js'); // LibTIFF, the reference for RGBA

const dir = new URL('../fixtures/', import.meta.url);
const fixtures = readdirSync(dir).filter(name => name.endsWith('.tif')).sort();
const read = name => readFileSync(new URL(name, dir));

function diff(a, b) {
	let max = 0;
	let sum = 0;
	for (let i = 0; i < a.length; i++) {
		const d = Math.abs(a[i] - b[i]);
		if (d > max) max = d;
		sum += d;
	}
	return { max, mean: sum / a.length };
}

/** RGBA of every page as LibTIFF renders it (alpha made straight again for comparison). */
function libtiffPages(data) {
	const tiff = new LibTiff({ buffer: data });
	const pages = [];
	// tiff.js counts from the current directory: read the count once, before moving.
	const count = tiff.countDirectory();
	for (let i = 0; i < count; i++) {
		tiff.setDirectory(i);
		pages.push({ width: tiff.width(), height: tiff.height(), data: new Uint8Array(tiff.readRGBAImage()) });
	}
	tiff.close();
	return pages;
}

const isLossy = (name, page) => name.includes('jpeg') || (name === 'multipage.tif' && page === 2);

function assertSameRgba(got, want, label, lossy, premultipliedReference) {
	assert.equal(got.width, want.width, `${label}: width`);
	assert.equal(got.height, want.height, `${label}: height`);
	let data = got.data;
	if (premultipliedReference) {
		// LibTIFF premultiplies unassociated alpha; tiff-wasm keeps it straight, as ImageData wants.
		data = data.map((v, i) => (i % 4 === 3 ? v : Math.round((v * data[i - (i % 4) + 3]) / 255)));
	}
	const { max, mean } = diff(data, want.data);
	// JPEG: tiff.js's 2017 libjpeg upsamples chroma differently from zune-jpeg; it shows on sharp colour edges.
	if (lossy) assert.ok(mean < 1.5 && max <= 96, `${label}: JPEG differs too much (max ${max}, mean ${mean})`);
	else assert.ok(max <= (premultipliedReference ? 1 : 0), `${label}: RGBA differs (max ${max}, mean ${mean})`);
}

test('module is loaded by the Node entry', () => {
	assert.equal(isReady(), true);
});

test('decode(): every page of every fixture renders like LibTIFF', () => {
	for (const name of fixtures) {
		const want = libtiffPages(read(name));
		const reader = openTiff(read(name));
		assert.equal(reader.pageCount, want.length, `${name}: pages`);
		for (const page of reader) {
			assert.equal(page.width, want[page.index].width);
			assertSameRgba(page.decode(), want[page.index], `${name} p${page.index}`, isLossy(name, page.index), name.startsWith('rgba8'));
		}
		reader.close();
	}
});

function sameValue(a, b) {
	if (typeof a === 'number' && typeof b === 'number') return a === b || (Number.isNaN(a) && Number.isNaN(b));
	if (ArrayBuffer.isView(a) || Array.isArray(a)) {
		return (ArrayBuffer.isView(b) || Array.isArray(b)) && a.length === b.length && Array.prototype.every.call(a, (v, i) => sameValue(v, b[i]));
	}
	return a === b;
}

test('tags and readRaster(): same values as an independent decoder; more pages decoded', () => {
	const refused = [];
	for (const name of fixtures) {
		const data = read(name);
		const reference = referenceSamples.decode(data, { ignoreImageData: true });
		const reader = openTiff(data);
		for (const page of reader) {
			const want = reference[page.index].fields;
			assert.deepEqual([...page.tags.fields.keys()], [...want.keys()], `${name} p${page.index}: tag list`);
			for (const [tag, value] of want) assert.ok(sameValue(page.tags.get(tag), value), `${name} p${page.index}: tag ${tag}`);
		}

		let samples;
		try {
			samples = referenceSamples.decode(data);
		} catch (error) {
			refused.push(name);
			for (const page of reader) assert.ok(page.readRaster().data.length > 0, `${name}: readRaster`);
			reader.close();
			continue;
		}
		for (const page of reader) {
			const raster = page.readRaster();
			const want = samples[page.index].data;
			assert.equal(raster.data.constructor.name, want.constructor.name, `${name} p${page.index}: array type`);
			assert.equal(raster.data.length, want.length, `${name} p${page.index}: length`);
			assert.equal(raster.samplesPerPixel, page.info.samplesPerPixel, `${name}: samplesPerPixel`);
			// image-js tiff keeps only the first sample of each pixel of multi-sample tiles; LibTIFF agrees with us there.
			if (page.info.tiled && page.info.samplesPerPixel > 1) continue;
			const { max } = diff(raster.data, want);
			assert.ok(name.includes('jpeg') ? max <= 48 : max === 0, `${name} p${page.index}: samples differ by ${max}`);
		}
		reader.close();
	}
	assert.ok(refused.length >= 25, `the reference decoder refuses fax, PackBits, JPEG, CMYK...: ${refused.length}`);
});

test('info, tags by name, readTiffInfo and countPages', () => {
	const data = read('multipage.tif');
	assert.equal(countPages(data), 5);
	const info = readTiffInfo(data);
	assert.deepEqual(info.map(p => p.compression), ['ccitt-g4', 'lzw', 'jpeg', 'lzw', 'ccitt-g3']);
	assert.deepEqual(info.map(p => p.photometric), ['min-is-white', 'min-is-black', 'ycbcr', 'palette', 'min-is-white']);
	assert.equal(info[0].bitsPerSample, 1);
	assert.ok(info[0].tags instanceof Tags);
	assert.equal(info[0].tags.get('ImageWidth'), 203);
	assert.equal(info[0].tags.get(256), 203);
	assert.equal(info[0].tags.nameOf(259), 'Compression');

	const reader = openTiff(data);
	const page = reader.page(3);
	assert.equal(page.info.photometric, 'palette');
	const raster = page.readRaster();
	assert.equal(raster.palette.length, 256 * 3);
	assert.equal(raster.samplesPerPixel, 1);
	const fax = reader.page(0).readRaster();
	assert.equal(fax.photometric, 'min-is-black', 'fax pages are normalised so 0 is black');
	assert.equal(fax.data.length, 203 * 131);
	assert.ok(fax.data.every(v => v === 0 || v === 1));
	assert.equal(JSON.parse(JSON.stringify(page.tags)).ImageWidth, 203);

	const refJson = readTiffInfo(read('rgb8-lzw-predictor.tif'))[0];
	assert.equal(refJson.predictor, 2);
	reader.close();
});

test('errors: TiffError for bad input, closed objects and missing pages', () => {
	assert.throws(() => openTiff(new Uint8Array([1, 2, 3])), TiffError);
	assert.throws(() => openTiff('not bytes'), TiffError);
	assert.throws(() => readTiffInfo(new Uint8Array(16)), TiffError);
	const reader = openTiff(read('gray8-lzw.tif'));
	assert.throws(() => reader.page(1), TiffError);
	assert.throws(() => reader.page(-1), TiffError);
	const page = reader.page(0);
	reader.close();
	reader.close();
	assert.throws(() => page.decode(), /closed/);
	assert.throws(() => reader.pageCount, TiffError);
	assert.throws(() => page.toCanvas(), TiffError, 'no canvas in Node');
});

test('decodeTiff: all or some pages in one call', () => {
	const pages = decodeTiff(read('multipage.tif'), { pages: [4, 1] });
	assert.equal(pages.length, 2);
	assert.ok(pages[0].data instanceof Uint8ClampedArray);
	assert.equal(pages[0].data.length, 203 * 131 * 4);
});

test('mergeTiffs: pages untouched, readable by LibTIFF', () => {
	const sources = fixtures.map(read);
	const merged = mergeTiffs(sources);
	const want = sources.flatMap(libtiffPages);
	const got = libtiffPages(merged);
	assert.equal(got.length, want.length);
	got.forEach((page, i) => assert.ok(diff(page.data, want[i].data).max === 0, `merged page ${i}`));
	assert.equal(countPages(merged), want.length);
	assert.deepEqual(readTiffInfo(merged).map(p => p.pageNumber.index), want.map((_, i) => i));
});

test('extractPages / splitTiff / addPages: pick, reorder, repeat', () => {
	const data = read('multipage.tif');
	const source = libtiffPages(data);
	const picked = libtiffPages(extractPages(data, [4, 0, 0]));
	assert.deepEqual(picked.map(p => p.data), [source[4].data, source[0].data, source[0].data]);
	const parts = splitTiff(data);
	assert.equal(parts.length, 5);
	parts.forEach((part, i) => assert.deepEqual(libtiffPages(part)[0].data, source[i].data));
	assert.throws(() => extractPages(data, [7]), TiffError);

	const reader = openTiff(data);
	const writer = new TiffWriter();
	writer.addPages(reader, [2]).addPages(read('bilevel-g4.tif'));
	assert.equal(writer.pageCount, 2);
	assert.equal(countPages(writer.finish()), 2);
	assert.equal(writer.pageCount, 0, 'finish empties the writer');
	assert.throws(() => writer.finish(), TiffError);
	writer.close();
	reader.close();
});

test('encodeTiff: every mode and compression round-trips through LibTIFF', () => {
	const image = name => openTiff(read(name)).page(0).decode();
	const cases = [
		['bilevel-none.tif', ['bilevel', 'gray', 'rgb', 'rgba', 'auto']],
		['gray8-none.tif', ['gray', 'rgb', 'rgba', 'auto']],
		['rgb8-none.tif', ['rgb', 'rgba', 'auto']],
		['rgba8-lzw.tif', ['rgba', 'auto']],
	];
	for (const [name, modes] of cases) {
		const source = image(name);
		for (const mode of modes) {
			const compressions = mode === 'bilevel' ? ['auto', 'none', 'ccitt-g4', 'lzw', 'deflate', 'packbits'] : ['auto', 'none', 'lzw', 'deflate', 'packbits'];
			for (const compression of compressions) {
				const file = encodeTiff(source, { mode, compression, dpi: 300 });
				const alpha = name.startsWith('rgba8') && (mode === 'rgba' || mode === 'auto');
				const premultiplied = alpha ? { ...source, data: source.data.map((v, i) => (i % 4 === 3 ? v : Math.round((v * source.data[i - (i % 4) + 3]) / 255))) } : source;
				assertSameRgba(libtiffPages(file)[0], premultiplied, `${name} ${mode} ${compression}`, false, false);
				// LibTIFF premultiplies; compare through tiff-wasm too for the RGBA case.
				assert.deepEqual(decodeTiff(file)[0].data, source.data, `${name} ${mode} ${compression} (tiff-wasm)`);
				assert.deepEqual(readTiffInfo(file)[0].resolution, { x: 300, y: 300, unit: 'inch' });
			}
		}
	}
	const auto = encodeTiff(image('bilevel-none.tif'));
	assert.equal(readTiffInfo(auto)[0].compression, 'ccitt-g4');
	assert.equal(readTiffInfo(auto)[0].bitsPerSample, 1);
	assert.throws(() => encodeTiff(image('gray8-none.tif'), { mode: 'gray', compression: 'ccitt-g4' }), TiffError);
	assert.throws(() => encodeTiff({ width: 2, height: 2, data: new Uint8Array(3) }), TiffError);
	assert.throws(() => encodeTiff(image('gray8-none.tif'), { mode: 'cmyk' }), TiffError);
});

test('a scanned-document flow: encode pages, merge with an existing fax, read back', () => {
	const scan = openTiff(read('gray8-none.tif')).page(0).decode();
	const writer = new TiffWriter();
	writer.addImage(scan, { mode: 'bilevel', threshold: 100, dpi: 200 });
	writer.addPages(read('bilevel-g4.tif'));
	writer.addImage(scan, { mode: 'gray', compression: 'deflate' });
	const file = writer.finish();
	writer.close();
	const info = readTiffInfo(file);
	assert.deepEqual(info.map(p => p.compression), ['ccitt-g4', 'ccitt-g4', 'deflate']);
	assert.equal(libtiffPages(file).length, 3);
	const reader = new TiffReader(file);
	assert.equal(reader.pageCount, 3);
	reader[Symbol.dispose]();
	assert.throws(() => reader.pageCount, TiffError);
});
