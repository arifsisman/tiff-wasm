// Compatibility tests: every fixture is decoded by tiff-wasm and by the two libraries it replaces, tiff.js (LibTIFF
// in Emscripten) and image-js `tiff`, and the results are compared.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { test } from 'node:test';

import * as imageJsTiff from 'tiff';
import { Tiff, TiffDocument, decode, isMultiPage, openTiff, pageCount, tagNames } from '../../js/node.js';

const require = createRequire(import.meta.url);
const TiffJs = require('tiff.js');

const dir = new URL('../fixtures/', import.meta.url);
const fixtures = readdirSync(dir).filter(name => name.endsWith('.tif')).sort();
const read = name => readFileSync(new URL(name, dir));

/** Largest per-channel difference and mean difference of two RGBA buffers. */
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

test('tiff.js: same pages, sizes, integer tags and RGBA', () => {
	const tags = ['IMAGEWIDTH', 'IMAGELENGTH', 'BITSPERSAMPLE', 'COMPRESSION', 'PHOTOMETRIC', 'SAMPLESPERPIXEL', 'ROWSPERSTRIP', 'PLANARCONFIG', 'FILLORDER', 'ORIENTATION'];
	for (const name of fixtures) {
		const buffer = read(name);
		const theirs = new TiffJs({ buffer });
		const ours = new Tiff({ buffer });
		assert.equal(ours.countDirectory(), theirs.countDirectory(), `${name}: countDirectory`);
		for (let page = 0; page < theirs.countDirectory(); page++) {
			assert.equal(ours.setDirectory(page), 1);
			theirs.setDirectory(page);
			assert.equal(ours.currentDirectory(), theirs.currentDirectory(), `${name}: currentDirectory`);
			assert.equal(ours.width(), theirs.width(), `${name} p${page}: width`);
			assert.equal(ours.height(), theirs.height(), `${name} p${page}: height`);
			for (const tag of tags) {
				const want = theirs.getField(TiffJs.Tag[tag]);
				// tiff.js reads absent tags as 0 or as libtiff's default (FillOrder 1, PlanarConfig 1, Orientation 1).
				const got = ours.getField(Tiff.Tag[tag]) || want;
				assert.equal(got, want, `${name} p${page}: getField(${tag})`);
			}

			const want = new Uint8Array(theirs.readRGBAImage());
			let got = new Uint8Array(ours.readRGBAImage());
			if (name.startsWith('rgba8')) {
				// tiff.js gives premultiplied alpha; tiff-wasm keeps it straight for canvas.
				got = got.map((v, i) => (i % 4 === 3 ? v : Math.round((v * got[i - (i % 4) + 3]) / 255)));
			}
			const lossy = name.includes('jpeg') || (name === 'multipage.tif' && page === 2);
			const { max, mean } = diff(got, want);
			// Lossy: tiff.js's 2017 libjpeg upsamples chroma differently from zune-jpeg, which shows on sharp colour edges.
			if (lossy) assert.ok(mean < 1.5 && max <= 96, `${name} p${page}: JPEG differs too much (max ${max}, mean ${mean})`);
			else assert.ok(max <= (name.startsWith('rgba8') ? 1 : 0), `${name} p${page}: RGBA differs (max ${max}, mean ${mean})`);
		}
		theirs.close();
		ours.close();
	}
});

test('tiff.js: the calls VITWEB makes', () => {
	Tiff.initialize({ TOTAL_MEMORY: 1e9 });
	const tiff = new Tiff({ buffer: read('multipage.tif').buffer });
	assert.equal(typeof tiff._filename, 'string');
	assert.equal(tiff.countDirectory(), 5);
	assert.equal(tiff.setDirectory(9), 0, 'a missing page is refused, not thrown');
	assert.equal(tiff.currentDirectory(), 0);
	assert.equal(tiff.setDirectory(3), 1);
	assert.equal(tiff.getField(Tiff.Tag.PHOTOMETRIC), 3);
	assert.equal(new Tiff({ buffer: read('multipage.ref.tiff') }).getField(Tiff.Tag.SOFTWARE).split('\n')[0], 'LIBTIFF, Version 4.7.1', 'ASCII tags are read too (tiff.js gives 0)');
	assert.equal(tiff.readRGBAImage().byteLength, 203 * 131 * 4);
	assert.throws(() => tiff.toCanvas(), /canvas/, 'no canvas in Node');
	tiff.close();
	tiff.close();
	assert.throws(() => tiff.width(), error => error.name === 'Tiff.Exception');
	assert.throws(() => new Tiff({ buffer: new Uint8Array([1, 2, 3]) }), error => error instanceof Tiff.Exception && error.name === 'Tiff.Exception');
});

/** Values equal across typed arrays, arrays and numbers (NaN equal to NaN). */
function sameValue(a, b) {
	if (typeof a === 'number' && typeof b === 'number') return a === b || (Number.isNaN(a) && Number.isNaN(b));
	if (ArrayBuffer.isView(a) || Array.isArray(a)) {
		return (ArrayBuffer.isView(b) || Array.isArray(b)) && a.constructor === b.constructor && a.length === b.length && Array.prototype.every.call(a, (v, i) => sameValue(v, b[i]));
	}
	return a === b;
}

const getters = ['size', 'width', 'height', 'components', 'newSubfileType', 'imageWidth', 'imageLength', 'bitsPerSample', 'alpha', 'associatedAlpha', 'extraSamples', 'compression', 'type', 'fillOrder', 'documentName', 'imageDescription', 'stripOffsets', 'orientation', 'samplesPerPixel', 'rowsPerStrip', 'stripByteCounts', 'minSampleValue', 'maxSampleValue', 'xResolution', 'yResolution', 'planarConfiguration', 'resolutionUnit', 'dateTime', 'predictor', 'sampleFormat', 'sMinSampleValue', 'sMaxSampleValue', 'palette', 'tileWidth', 'tileHeight', 'tileOffsets', 'tileByteCounts', 'tiled'];

test('image-js tiff: same tags, getters and samples; decodes what it cannot', () => {
	const beyond = [];
	const theirBugs = [];
	for (const name of fixtures) {
		const data = read(name);
		const ours = decode(data);
		const tags = decode(data, { ignoreImageData: true });
		assert.equal(pageCount(data), imageJsTiff.pageCount(data), `${name}: pageCount`);
		assert.equal(isMultiPage(data), imageJsTiff.isMultiPage(data), `${name}: isMultiPage`);

		const theirTags = imageJsTiff.decode(data, { ignoreImageData: true });
		assert.equal(tags.length, theirTags.length);
		for (let page = 0; page < tags.length; page++) {
			const [a, b] = [tags[page], theirTags[page]];
			assert.deepEqual([...a.fields.keys()], [...b.fields.keys()], `${name} p${page}: tags`);
			for (const [tag, value] of b.fields) assert.ok(sameValue(a.fields.get(tag), value), `${name} p${page}: tag ${tag}`);
			for (const getter of getters) {
				let want;
				try {
					want = b[getter];
				} catch {
					continue;
				}
				assert.ok(sameValue(a[getter], want) || JSON.stringify(a[getter]) === JSON.stringify(want), `${name} p${page}: ${getter}`);
			}
			assert.deepEqual(Object.keys(a.map), Object.keys(b.map), `${name} p${page}: map`);
		}

		let theirs;
		try {
			theirs = imageJsTiff.decode(data);
		} catch (error) {
			beyond.push(`${name} (${error.message})`);
			continue;
		}
		for (let page = 0; page < theirs.length; page++) {
			const [a, b] = [ours[page].data, theirs[page].data];
			assert.equal(a.constructor.name, b.constructor.name, `${name} p${page}: data type`);
			assert.equal(a.length, b.length, `${name} p${page}: data length`);
			const lossy = name.includes('jpeg');
			const { max } = diff(a, b);
			if (name.includes('tiled') && ours[page].samplesPerPixel > 1) {
				// image-js tiff writes only the first sample of each pixel of a multi-sample tile (readTileData); the
				// tiff-wasm result matches libtiff (tests/fixtures.rs).
				theirBugs.push(name);
				continue;
			}
			assert.ok(lossy ? max <= 48 : max === 0, `${name} p${page}: samples differ by up to ${max}`);
		}
	}
	console.log(`decoded by tiff-wasm, refused by image-js tiff (${beyond.length}):\n  ${beyond.join('\n  ')}`);
	console.log(`wrong in image-js tiff, right in tiff-wasm: ${theirBugs.join(', ')}`);
	assert.ok(beyond.length > 10);
});

test('image-js tiff: pages option and errors', () => {
	const data = read('multipage.tif');
	const pages = decode(data, { pages: [1, 3] });
	assert.equal(pages.length, 2);
	assert.equal(pages[0].type, 1);
	assert.equal(pages[1].type, 3);
	assert.equal(pages[1].data.length, 203 * 131);
	assert.ok(pages[1].palette.length === 256);
	assert.throws(() => decode(data, { pages: [5] }), RangeError);
	assert.throws(() => decode(data, { pages: [-1] }), RangeError);
	assert.throws(() => decode(new Uint8Array(4)), /byte order|not a TIFF/);
	assert.equal(tagNames.standard[256], 'ImageWidth');
	assert.equal(tagNames.exif[0x829a], 'ExposureTime');
	assert.equal(decode(read('bilevel-g4.tif'))[0].data.length, 203 * 131, 'fax pages give one sample per pixel');
});

test('native API: page by page, sizes without decoding, close', () => {
	const doc = openTiff(read('multipage.tif'));
	assert.ok(doc instanceof TiffDocument);
	assert.equal(doc.pageCount, 5);
	assert.deepEqual(doc.pageSize(4), { width: 203, height: 131 });
	const page = doc.decodePage(0);
	assert.ok(page.data instanceof Uint8ClampedArray);
	assert.equal(page.data.length, page.width * page.height * 4);
	assert.equal(doc.directory(3).type, 3);
	assert.throws(() => doc.decodePage(5), /out of range/);
	doc.close();
	assert.throws(() => doc.pageCount, /closed/);
});
