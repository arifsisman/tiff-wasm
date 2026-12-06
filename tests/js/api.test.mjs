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

/** One page, read by a fresh tiff.js instance. */
function libtiffPage(data, index) {
	const tiff = new LibTiff({ buffer: data });
	tiff.setDirectory(index);
	const page = { width: tiff.width(), height: tiff.height(), data: new Uint8Array(tiff.readRGBAImage()) };
	tiff.close();
	return page;
}

const isLossy = (name, page) => name.includes('jpeg') || (name === 'multipage.tif' && page === 2);
// Colour conversions where tiff.js's 2017 LibTIFF rounds differently from LibTIFF 4.7 (the Rust tests compare these
// exactly enough with LibTIFF 4.7's own output).
const isConverted = name => /^(cielab|logluv|ycbcr-subsampled)/.test(name);
// tiff.js was built without LZMA and ZSTD: these fixtures are checked against LibTIFF 4.7 in the Rust tests only.
const libtiffJsReads = name => !readTiffInfo(read(name)).some(p => p.compression === 'lzma' || p.compression === 'zstd');

function assertSameRgba(got, want, label, lossy, premultipliedReference, converted) {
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
	else if (converted) assert.ok(mean < 0.05 && max <= 16, `${label}: colour conversion differs (max ${max}, mean ${mean})`);
	else assert.ok(max <= (premultipliedReference ? 1 : 0), `${label}: RGBA differs (max ${max}, mean ${mean})`);
}

test('module is loaded by the Node entry', () => {
	assert.equal(isReady(), true);
});

test('decode(): every page of every fixture renders like LibTIFF', () => {
	for (const name of fixtures.filter(libtiffJsReads)) {
		const want = libtiffPages(read(name));
		const reader = openTiff(read(name));
		assert.equal(reader.pageCount, want.length, `${name}: pages`);
		for (const page of reader) {
			const lossy = isLossy(name, page.index) || name.startsWith('ojpeg');
			const got = page.decode({ orientation: 'libtiff' });
			assertSameRgba(got, want[page.index], `${name} p${page.index}`, lossy, name.startsWith('rgba8'), isConverted(name));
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
			const want = new Map(reference[page.index].fields);
			want.delete(330); // the reference reads SubIFDs apart
			const keys = [...page.tags.fields.keys()].filter(tag => tag !== 330);
			assert.deepEqual(keys, [...want.keys()], `${name} p${page.index}: tag list`);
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
	const sources = fixtures.filter(libtiffJsReads).map(read);
	const merged = mergeTiffs(sources);
	const want = sources.flatMap(libtiffPages);
	const got = libtiffPages(merged);
	assert.equal(got.length, want.length);
	got.forEach((page, i) => {
		// tiff.js keeps old-style JPEG and YCbCr state from one directory to the next: read again on its own.
		if (diff(page.data, want[i].data).max !== 0) page = libtiffPage(merged, i);
		assert.ok(diff(page.data, want[i].data).max === 0, `merged page ${i}`);
	});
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

test('decode options: regions, orientation, maxPixels', () => {
	const reader = openTiff(read('rgb8-orientation6.tif'));
	const page = reader.page(0);
	const stored = page.info;
	assert.deepEqual([page.width, page.height], [stored.height, stored.width], 'width/height are the displayed size');
	const full = page.decode();
	assert.deepEqual([full.width, full.height], [page.width, page.height]);
	const libtiff = page.decode({ orientation: 'libtiff' });
	assert.deepEqual([libtiff.width, libtiff.height], [stored.width, stored.height]);
	assert.deepEqual(page.decode({ orientation: 'none' }).data.length, full.data.length);
	const region = { x: 7, y: 11, width: 30, height: 20 };
	const part = page.decode({ region });
	assert.deepEqual([part.width, part.height], [30, 20]);
	for (let y = 0; y < 20; y++) {
		const want = full.data.subarray(((region.y + y) * full.width + region.x) * 4, ((region.y + y) * full.width + region.x + 30) * 4);
		assert.deepEqual(part.data.subarray(y * 120, (y + 1) * 120), want);
	}
	assert.throws(() => page.decode({ region: { x: 0, y: 0, width: full.width + 1, height: 1 } }), TiffError);
	assert.throws(() => page.decode({ orientation: 'sideways' }), TiffError);
	reader.close();

	const raster = openTiff(read('gray8-lzw.tif')).page(0);
	const all = raster.readRaster();
	const window = raster.readRaster({ region: { x: 3, y: 4, width: 5, height: 2 } });
	assert.deepEqual([window.width, window.height, window.samplesPerPixel], [5, 2, 1]);
	assert.deepEqual(Array.from(window.data.subarray(0, 5)), Array.from(all.data.subarray(4 * all.width + 3, 4 * all.width + 8)));

	const small = openTiff(read('rgb8-none.tif'), { maxPixels: 1000 });
	assert.throws(() => small.page(0).decode(), /limit/);
	assert.equal(small.page(0).decode({ region: { x: 0, y: 0, width: 10, height: 10 } }).width, 10);
});

test('SubIFD images, Exif and GPS', () => {
	const reader = openTiff(read('subifd.tif'));
	const subs = reader.page(0).subPages;
	assert.equal(subs.length, 2);
	assert.equal(reader.page(1).subPages.length, 0);
	assert.deepEqual([subs[0].width, subs[0].height], [102, 66]);
	assert.equal(subs[0].info.width, 102);
	assert.equal(subs[0].index, -1);
	assert.equal(subs[0].decode().data.length, 102 * 66 * 4);
	assert.equal(reader.page(0).info.subImages, 2);
	reader.close();

	const exif = openTiff(read('exif.tif')).page(0).tags;
	assert.ok(exif.exif && exif.gps, 'Exif and GPS directories are read');
	const merged = openTiff(mergeTiffs([read('exif.tif'), read('subifd.tif')]));
	assert.deepEqual(merged.page(0).tags.exif.toJSON(), exif.exif.toJSON(), 'merging keeps Exif');
	assert.deepEqual(merged.page(0).tags.gps.toJSON(), exif.gps.toJSON(), 'merging keeps GPS');
	assert.equal(merged.page(1).subPages.length, 2, 'merging keeps SubIFDs');
});

test('writer: rasters, tags, tiles, JPEG, ZSTD, BigTIFF', () => {
	const width = 40;
	const height = 24;
	const gray16 = Uint16Array.from({ length: width * height }, (_, i) => i * 67);
	const float = Float32Array.from({ length: width * height * 3 }, (_, i) => Math.sin(i) * 1000);
	const rgba = new Uint8Array(width * height * 4).map((_, i) => { const p = i >> 2; return [(p % width) * 6, ((p / width) | 0) * 10, 128, 255][i % 4]; });
	const writer = new TiffWriter({ bigtiff: true });
	writer.addRaster({ width, height, data: gray16 }, { compression: 'zstd' });
	writer.addRaster({ width, height, data: float }, { compression: 'deflate', tileSize: 16 });
	writer.addRaster({ width, height, data: new Uint8Array(width * height).map((_, i) => i % 4), bitsPerSample: 2, palette: new Uint8Array(12).map((_, i) => i * 20) });
	writer.addImage({ width, height, data: rgba }, {
		mode: 'rgb', compression: 'jpeg', quality: 80,
		tags: { ImageDescription: 'tiff-wasm test', Software: 'tests', 65000: { type: 'double', value: [1.5, -2] }, XPosition: 2.5 },
	});
	const file = writer.finish();
	writer.close();
	assert.deepEqual(Array.from(file.subarray(0, 4)), [0x49, 0x49, 43, 0], 'BigTIFF header');

	const info = readTiffInfo(file);
	assert.deepEqual(info.map(p => p.compression), ['zstd', 'deflate', 'lzw', 'jpeg']);
	assert.equal(info[1].tileWidth, 16);
	assert.equal(info[3].description, 'tiff-wasm test');
	assert.deepEqual(Array.from(info[3].tags.get(65000)), [1.5, -2]);
	assert.equal(info[3].tags.get('XPosition'), 2.5);

	const reader = openTiff(file);
	const a = reader.page(0).readRaster();
	assert.ok(a.data instanceof Uint16Array);
	assert.deepEqual(a.data, gray16);
	const b = reader.page(1).readRaster();
	assert.ok(b.data instanceof Float32Array);
	assert.deepEqual(b.data, float);
	assert.equal(b.sampleFormat, 'float');
	const c = reader.page(2).readRaster();
	assert.equal(c.photometric, 'palette');
	assert.equal(c.palette[3], 60);
	const d = reader.page(3).decode();
	assert.ok(diff(d.data, rgba).mean < 3, 'JPEG page is close to its source');
	reader.close();

	assert.throws(() => encodeTiff({ width: 2, height: 2, data: new Uint8Array(16) }, { tags: { ImageWidth: 5 } }), TiffError);
	assert.throws(() => encodeTiff({ width: 2, height: 2, data: new Uint8Array(16) }, { tags: { NoSuchTag: 5 } }), TiffError);
	assert.throws(() => encodeTiff({ width: 2, height: 2, data: new Uint8Array(16) }, { tileSize: 10 }), TiffError);
});
