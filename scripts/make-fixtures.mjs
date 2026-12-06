// Generates the test TIFFs in tests/fixtures: base images are written uncompressed here, then libtiff's tiffcp
// turns them into every compression, and tiff2rgba writes libtiff's RGBA reading of each (what tiff.js shows) as
// the expected result (*.ref.tif).
//
// Needs libtiff's tools on PATH (brew install libtiff). Usage: node scripts/make-fixtures.mjs
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const out = new URL('../tests/fixtures/', import.meta.url).pathname;
const base = join(out, 'base');
rmSync(out, { recursive: true, force: true });
mkdirSync(base, { recursive: true });

// Odd sizes catch row padding and strip edge bugs.
const W = 203, H = 131;

let seed = 12345;
const random = () => ((seed = (seed * 1103515245 + 12345) >>> 0) / 2 ** 32);

/** Little-endian baseline TIFF, one strip, uncompressed. */
function writeTiff(file, { width = W, height = H, bits, samples = 1, photometric, data, colormap, extraSamples }) {
	const entries = [];
	const extra = [];
	let extraOffset = 0;
	const add = (tag, type, values) => entries.push({ tag, type, values });
	add(256, 4, [width]);
	add(257, 4, [height]);
	add(258, 3, Array(samples).fill(bits));
	add(259, 3, [1]);
	add(262, 3, [photometric]);
	add(273, 4, [0]); // patched below
	add(277, 3, [samples]);
	add(278, 4, [height]);
	add(279, 4, [data.byteLength]);
	add(284, 3, [1]);
	if (colormap) add(320, 3, colormap);
	if (extraSamples) add(338, 3, extraSamples);
	entries.sort((a, b) => a.tag - b.tag);

	const size = { 3: 2, 4: 4 };
	const ifdSize = 2 + entries.length * 12 + 4;
	extraOffset = 8 + ifdSize;
	for (const e of entries) {
		const bytes = e.values.length * size[e.type];
		if (bytes > 4) {
			e.offset = extraOffset;
			extraOffset += bytes + (bytes & 1);
		}
	}
	const dataOffset = extraOffset;
	entries.find(e => e.tag === 273).values = [dataOffset];

	const buf = Buffer.alloc(dataOffset + data.byteLength);
	buf.write('II', 0, 'latin1');
	buf.writeUInt16LE(42, 2);
	buf.writeUInt32LE(8, 4);
	buf.writeUInt16LE(entries.length, 8);
	entries.forEach((e, i) => {
		const p = 10 + i * 12;
		buf.writeUInt16LE(e.tag, p);
		buf.writeUInt16LE(e.type, p + 2);
		buf.writeUInt32LE(e.values.length, p + 4);
		const target = e.offset ?? p + 8;
		if (e.offset !== undefined) buf.writeUInt32LE(e.offset, p + 8);
		e.values.forEach((v, j) => (e.type === 3 ? buf.writeUInt16LE(v, target + j * 2) : buf.writeUInt32LE(v, target + j * 4)));
	});
	Buffer.from(data.buffer, data.byteOffset, data.byteLength).copy(buf, dataOffset);
	writeFileSync(file, buf);
}

/** Packs samples of `bits` bits, rows padded to a byte. */
function pack(width, height, bits, sample) {
	const rowBytes = Math.ceil((width * bits) / 8);
	const data = new Uint8Array(rowBytes * height);
	for (let y = 0; y < height; y++) {
		for (let x = 0; x < width; x++) {
			const v = sample(x, y);
			const bit = x * bits;
			data[y * rowBytes + (bit >> 3)] |= v << (8 - bits - (bit & 7));
		}
	}
	return data;
}

// A page of "text": random black blocks of words on lines, a frame and a diagonal.
const words = [];
for (let line = 8; line < H - 10; line += 11) {
	for (let x = 6; x < W - 20; ) {
		const len = 4 + Math.floor(random() * 22);
		words.push([x, line, Math.min(len, W - 8 - x), 6 + Math.floor(random() * 2)]);
		x += len + 3 + Math.floor(random() * 5);
	}
}
const ink = (x, y) =>
	x < 2 || y < 2 || x >= W - 2 || y >= H - 2 || Math.abs(x - y * 1.5) < 1 ||
	words.some(([wx, wy, ww, wh]) => x >= wx && x < wx + ww && y >= wy && y < wy + wh && (x * 7 + y * 3) % 11 !== 0);

const bilevel = pack(W, H, 1, (x, y) => (ink(x, y) ? 1 : 0));
writeTiff(join(base, 'bilevel-miniswhite.tif'), { bits: 1, photometric: 0, data: bilevel });
writeTiff(join(base, 'bilevel-minisblack.tif'), { bits: 1, photometric: 1, data: pack(W, H, 1, (x, y) => (ink(x, y) ? 0 : 1)) });

const gray = (x, y) => Math.min(255, Math.max(0, Math.round((x / W) * 200 + (y / H) * 55 + (random() - 0.5) * 20)));
const gray8 = pack(W, H, 8, gray);
writeTiff(join(base, 'gray8.tif'), { bits: 8, photometric: 1, data: gray8 });
writeTiff(join(base, 'gray8-miniswhite.tif'), { bits: 8, photometric: 0, data: gray8 });
writeTiff(join(base, 'gray4.tif'), { bits: 4, photometric: 1, data: pack(W, H, 4, (x, y) => gray(x, y) >> 4) });
writeTiff(join(base, 'gray2.tif'), { bits: 2, photometric: 1, data: pack(W, H, 2, (x, y) => gray(x, y) >> 6) });

const gray16 = new Uint16Array(W * H);
for (let i = 0; i < gray16.length; i++) gray16[i] = (i * 37 + (i % W) * 300) & 0xffff;
writeTiff(join(base, 'gray16.tif'), { bits: 16, photometric: 1, data: gray16 });

const rgb = (x, y, c) => (c === 0 ? (x * 255) / W : c === 1 ? (y * 255) / H : ((x + y) * 3) % 256) | 0;
const rgb8 = new Uint8Array(W * H * 3);
const rgba8 = new Uint8Array(W * H * 4);
const rgb16 = new Uint16Array(W * H * 3);
const cmyk8 = new Uint8Array(W * H * 4);
for (let y = 0; y < H; y++) {
	for (let x = 0; x < W; x++) {
		const i = y * W + x;
		for (let c = 0; c < 3; c++) {
			rgb8[i * 3 + c] = rgb(x, y, c);
			rgba8[i * 4 + c] = rgb(x, y, c);
			rgb16[i * 3 + c] = rgb(x, y, c) * 257 + (x & 0xff);
			cmyk8[i * 4 + c] = 255 - rgb(x, y, c);
		}
		rgba8[i * 4 + 3] = (x * 2 + y) & 0xff;
		cmyk8[i * 4 + 3] = (y * 40) / H;
	}
}
writeTiff(join(base, 'rgb8.tif'), { bits: 8, samples: 3, photometric: 2, data: rgb8 });
writeTiff(join(base, 'rgba8.tif'), { bits: 8, samples: 4, photometric: 2, data: rgba8, extraSamples: [2] });
writeTiff(join(base, 'rgb16.tif'), { bits: 16, samples: 3, photometric: 2, data: rgb16 });
writeTiff(join(base, 'cmyk8.tif'), { bits: 8, samples: 4, photometric: 5, data: cmyk8 });

const colormap16 = (n) => {
	const map = [];
	for (let c = 0; c < 3; c++) for (let i = 0; i < n; i++) map.push(((i * (c + 3) * 37) % n) * Math.floor(65535 / (n - 1)));
	return map;
};
writeTiff(join(base, 'palette8.tif'), { bits: 8, photometric: 3, data: pack(W, H, 8, (x, y) => (x + y * 3) & 255), colormap: colormap16(256) });
writeTiff(join(base, 'palette4.tif'), { bits: 4, photometric: 3, data: pack(W, H, 4, (x, y) => ((x >> 3) + (y >> 3)) & 15), colormap: colormap16(16) });

const tiffcp = (args, from, to) => execFileSync('tiffcp', [...args, join(base, from), join(out, to)]);
const variants = [
	// [output, source, tiffcp args]
	['bilevel-none.tif', 'bilevel-miniswhite.tif', ['-c', 'none']],
	['bilevel-packbits.tif', 'bilevel-miniswhite.tif', ['-c', 'packbits']],
	['bilevel-lzw.tif', 'bilevel-miniswhite.tif', ['-c', 'lzw']],
	['bilevel-deflate.tif', 'bilevel-miniswhite.tif', ['-c', 'zip']],
	['bilevel-g3-1d.tif', 'bilevel-miniswhite.tif', ['-c', 'g3:1d']],
	['bilevel-g3-1d-fill.tif', 'bilevel-miniswhite.tif', ['-c', 'g3:1d:fill']],
	['bilevel-g3-2d.tif', 'bilevel-miniswhite.tif', ['-c', 'g3:2d']],
	['bilevel-g3-2d-fill.tif', 'bilevel-miniswhite.tif', ['-c', 'g3:2d:fill', '-r', '16']],
	['bilevel-g4.tif', 'bilevel-miniswhite.tif', ['-c', 'g4']],
	['bilevel-g4-strips.tif', 'bilevel-miniswhite.tif', ['-c', 'g4', '-r', '10']],
	['bilevel-g4-minisblack.tif', 'bilevel-minisblack.tif', ['-c', 'g4']],
	['bilevel-g4-lsb2msb.tif', 'bilevel-miniswhite.tif', ['-c', 'g4', '-f', 'lsb2msb']],
	['bilevel-lzw-lsb2msb.tif', 'bilevel-miniswhite.tif', ['-c', 'lzw', '-f', 'lsb2msb']],
	['rgb8-lzw-lsb2msb.tif', 'rgb8.tif', ['-c', 'lzw', '-f', 'lsb2msb']],
	['gray8-deflate-lsb2msb.tif', 'gray8.tif', ['-c', 'zip', '-f', 'lsb2msb']],
	['gray8-none.tif', 'gray8.tif', ['-c', 'none']],
	['gray8-lzw.tif', 'gray8.tif', ['-c', 'lzw']],
	['gray8-lzw-predictor.tif', 'gray8.tif', ['-c', 'lzw:2']],
	['gray8-deflate-predictor.tif', 'gray8.tif', ['-c', 'zip:2', '-r', '7']],
	['gray8-packbits.tif', 'gray8.tif', ['-c', 'packbits']],
	['gray8-jpeg.tif', 'gray8.tif', ['-c', 'jpeg:90', '-r', '16']],
	['gray8-miniswhite-lzw.tif', 'gray8-miniswhite.tif', ['-c', 'lzw']],
	['gray4-none.tif', 'gray4.tif', ['-c', 'none']],
	['gray4-packbits.tif', 'gray4.tif', ['-c', 'packbits']],
	['gray2-lzw.tif', 'gray2.tif', ['-c', 'lzw']],
	['gray16-none.tif', 'gray16.tif', ['-c', 'none']],
	['gray16-deflate-predictor.tif', 'gray16.tif', ['-c', 'zip:2']],
	['rgb8-none.tif', 'rgb8.tif', ['-c', 'none']],
	['rgb8-lzw-predictor.tif', 'rgb8.tif', ['-c', 'lzw:2']],
	['rgb8-deflate.tif', 'rgb8.tif', ['-c', 'zip', '-r', '5']],
	['rgb8-packbits.tif', 'rgb8.tif', ['-c', 'packbits']],
	['rgb8-jpeg-ycbcr.tif', 'rgb8.tif', ['-c', 'jpeg:90', '-r', '16']],
	['rgb8-jpeg-rgb.tif', 'rgb8.tif', ['-c', 'jpeg:r:90', '-r', '32']],
	['rgb8-tiled-lzw.tif', 'rgb8.tif', ['-c', 'lzw', '-t', '-w', '64', '-l', '64']],
	['rgb8-planar-deflate.tif', 'rgb8.tif', ['-c', 'zip', '-p', 'separate']],
	['rgb8-bigendian-lzw.tif', 'rgb8.tif', ['-c', 'lzw', '-B']],
	['rgba8-lzw.tif', 'rgba8.tif', ['-c', 'lzw']],
	['rgb16-deflate.tif', 'rgb16.tif', ['-c', 'zip']],
	['cmyk8-lzw.tif', 'cmyk8.tif', ['-c', 'lzw']],
	['palette8-none.tif', 'palette8.tif', ['-c', 'none']],
	['palette8-lzw.tif', 'palette8.tif', ['-c', 'lzw']],
	['palette8-packbits.tif', 'palette8.tif', ['-c', 'packbits']],
	['palette8-deflate.tif', 'palette8.tif', ['-c', 'zip', '-r', '9']],
	['palette4-packbits.tif', 'palette4.tif', ['-c', 'packbits']],
	['rgb8-zstd-predictor.tif', 'rgb8.tif', ['-c', 'zstd:2']],
	['gray8-lzma.tif', 'gray8.tif', ['-c', 'lzma']],
	['rgb16-bigendian-lzw-predictor.tif', 'rgb16.tif', ['-c', 'lzw:2', '-B']],
	['gray16-bigendian-none.tif', 'gray16.tif', ['-c', 'none', '-B']],
	['rgb8-tiled-jpeg.tif', 'rgb8.tif', ['-c', 'jpeg:90', '-t', '-w', '64', '-l', '64']],
	['bilevel-tiled-g4.tif', 'bilevel-miniswhite.tif', ['-c', 'g4', '-t', '-w', '64', '-l', '64']],
	['palette8-tiled-lzw.tif', 'palette8.tif', ['-c', 'lzw', '-t', '-w', '32', '-l', '48']],
	['rgba8-planar-tiled-zstd.tif', 'rgba8.tif', ['-c', 'zstd', '-p', 'separate', '-t', '-w', '48', '-l', '32']],
];
for (const [to, from, args] of variants) tiffcp(args, from, to);

// Orientation tags (libtiff's RGBA reader flips 2-4; 5-8 are read as their non-transposed pair).
for (const o of [2, 3, 4, 5, 6, 7, 8]) {
	tiffcp(['-c', 'lzw'], 'rgb8.tif', `rgb8-orientation${o}.tif`);
	execFileSync('tiffset', ['-s', '274', String(o), join(out, `rgb8-orientation${o}.tif`)]);
}

// A scanned-document-like multi-page file: fax, gray, colour JPEG and palette pages.
execFileSync('tiffcp', ['bilevel-g4.tif', 'gray8-lzw.tif', 'rgb8-jpeg-ycbcr.tif', 'palette8-lzw.tif', 'bilevel-g3-2d.tif', 'multipage.tif'].map(f => join(out, f)));

// Hand-built files for what tiffcp cannot write (old-style JPEG, CIELab, LogLuv, SubIFDs, WebP...).
await import('./make-fixtures-extra.mjs').then(m => m.extra({ out, base, W, H, rgb8, gray8, bilevel, gray, rgb }));
rmSync(base, { recursive: true });

// Expected RGBA from libtiff (TIFFReadRGBAImage, top-left), every page.
const { readdirSync } = await import('node:fs');
for (const file of readdirSync(out).filter(f => f.endsWith('.tif'))) {
	const ref = join(out, file.replace(/\.tif$/, '.ref.tiff'));
	execFileSync('tiff2rgba', ['-c', 'none', join(out, file), ref + '.tmp']);
	// tiff2rgba keeps an LSB2MSB FillOrder; the reference is rewritten in the usual bit order.
	execFileSync('tiffcp', ['-c', 'zip', '-f', 'msb2lsb', ref + '.tmp', ref]);
	rmSync(ref + '.tmp');
}
console.log(`fixtures written to ${out}`);
