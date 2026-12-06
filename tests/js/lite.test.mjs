// The lite build: same API, fewer codecs.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import * as full from '../../js/node.js';
import * as lite from '../../js/node-lite.js';

const read = name => readFileSync(new URL(`../fixtures/${name}`, import.meta.url));

test('lite decodes and writes like the full build, and refuses the codecs it leaves out', () => {
	assert.equal(lite.isReady(), true);
	for (const name of ['multipage.tif', 'rgb8-tiled-jpeg.tif', 'ojpeg-jif.tif', 'cielab8.tif', 'subifd.tif']) {
		assert.deepEqual(lite.decodeTiff(read(name)), full.decodeTiff(read(name)), name);
	}
	const merged = lite.mergeTiffs([read('multipage.tif'), read('exif.tif')]);
	assert.deepEqual(merged, full.mergeTiffs([read('multipage.tif'), read('exif.tif')]));
	assert.throws(() => lite.decodeTiff(read('rgb8-zstd-predictor.tif')), lite.TiffError);
	assert.throws(() => lite.decodeTiff(read('gray8-lzma.tif')), lite.TiffError);
	const image = { width: 2, height: 2, data: new Uint8Array(16) };
	assert.throws(() => lite.encodeTiff(image, { compression: 'jpeg' }), lite.TiffError);
	assert.throws(() => lite.encodeTiff(image, { compression: 'zstd' }), lite.TiffError);
	assert.equal(lite.countPages(lite.encodeTiff(image, { compression: 'deflate' })), 1);
});
