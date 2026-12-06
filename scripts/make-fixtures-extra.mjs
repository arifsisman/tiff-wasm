// Hand-built fixtures, called by make-fixtures.mjs. Files LibTIFF can render go to tests/fixtures (they get a
// tiff2rgba reference there); the others go to tests/fixtures/extra with the exact samples tiff-wasm must return
// (`<name>.raw`, little-endian, what TiffFile::decode_samples gives for the first page).
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * A little-endian TIFF from pages: `{ tags: { tag: [type, values] }, chunks: [Uint8Array], tiled, sub: [page] }`.
 * Strip / tile offsets and byte counts are filled in. A value `{ blob }` (or `{ blobs }`) is stored in the file and
 * replaced by its offset (offsets).
 */
export function buildTiff(pages) {
	const parts = [];
	let pos = 0;
	const append = bytes => {
		if (pos & 1) {
			parts.push(Buffer.alloc(1));
			pos++;
		}
		const at = pos;
		const buf = Buffer.from(bytes.buffer ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength) : bytes);
		parts.push(buf);
		pos += buf.length;
		return { at, buf };
	};
	append(Buffer.alloc(8));
	const encode = (type, values) => {
		if (type === 2) return Buffer.from(values + '\0', 'latin1');
		const size = { 1: 1, 3: 2, 4: 4, 5: 8, 7: 1, 8: 2, 9: 4, 11: 4, 12: 8, 13: 4 }[type];
		const b = Buffer.alloc(values.length * size);
		values.forEach((v, i) => {
			const o = i * size;
			if (type === 1 || type === 7) b.writeUInt8(v, o);
			else if (type === 3) b.writeUInt16LE(v, o);
			else if (type === 4 || type === 13) b.writeUInt32LE(v, o);
			else if (type === 8) b.writeInt16LE(v, o);
			else if (type === 9) b.writeInt32LE(v, o);
			else if (type === 11) b.writeFloatLE(v, o);
			else if (type === 12) b.writeDoubleLE(v, o);
			else if (type === 5) {
				b.writeUInt32LE(Math.round(v * 1000), o);
				b.writeUInt32LE(1000, o + 4);
			}
		});
		return b;
	};
	const ifds = [];
	const writeIfd = page => {
		const tags = new Map(Object.entries(page.tags).map(([k, v]) => [Number(k), v]));
		if (!page.plain) {
			const offsets = page.chunks.map(c => append(c).at);
			tags.set(page.tiled ? 324 : 273, [4, offsets]);
			tags.set(page.tiled ? 325 : 279, [4, page.chunks.map(c => c.byteLength ?? c.length)]);
		}
		if (page.sub) tags.set(330, [13, page.sub.map(writeIfd)]);
		// Plain directories (Exif, GPS): { tag: { tags } }.
		for (const [tag, dir] of Object.entries(page.dirs ?? {})) tags.set(Number(tag), [4, [writeIfd({ chunks: [], ...dir, plain: true })]]);
		for (const [tag, [type, values]] of tags) {
			if (values.blob) tags.set(tag, [4, [append(values.blob).at]]);
			if (values.blobs) tags.set(tag, [4, values.blobs.map(b => append(b).at)]);
		}
		const entries = [...tags].sort((a, b) => a[0] - b[0]).map(([tag, [type, values]]) => {
			const bytes = encode(type, values);
			const count = type === 2 ? bytes.length : values.length;
			return { tag, type, count, bytes, offset: bytes.length > 4 ? append(bytes).at : undefined };
		});
		const ifd = Buffer.alloc(2 + entries.length * 12 + 4);
		ifd.writeUInt16LE(entries.length, 0);
		entries.forEach((e, i) => {
			const p = 2 + i * 12;
			ifd.writeUInt16LE(e.tag, p);
			ifd.writeUInt16LE(e.type, p + 2);
			ifd.writeUInt32LE(e.count, p + 4);
			if (e.offset !== undefined) ifd.writeUInt32LE(e.offset, p + 8);
			else e.bytes.copy(ifd, p + 8);
		});
		const { at, buf } = append(ifd);
		ifds.push({ at, buf });
		return at;
	};
	const main = pages.map(page => {
		const at = writeIfd(page);
		return ifds.find(i => i.at === at);
	});
	main.forEach((ifd, i) => {
		if (main[i + 1]) ifd.buf.writeUInt32LE(main[i + 1].at, ifd.buf.length - 4);
	});
	const file = Buffer.concat(parts);
	file.write('II', 0, 'latin1');
	file.writeUInt16LE(42, 2);
	file.writeUInt32LE(main[0].at, 4);
	return file;
}

const image = (w, h, bits, spp, photometric, extra = {}) => ({
	256: [4, [w]],
	257: [4, [h]],
	258: [3, Array(spp).fill(bits)],
	259: [3, [1]],
	262: [3, [photometric]],
	277: [3, [spp]],
	278: [4, [h]],
	284: [3, [1]],
	...extra,
});

const bytesOf = a => new Uint8Array(a.buffer, a.byteOffset, a.byteLength);

export async function extra({ out, base, W, H, rgb8, gray8 }) {
	const extraDir = join(out, 'extra');
	mkdirSync(extraDir, { recursive: true });
	const save = (name, pages) => writeFileSync(join(out, name), buildTiff(pages));
	const saveExtra = (name, pages, raw) => {
		writeFileSync(join(extraDir, name), buildTiff(pages));
		writeFileSync(join(extraDir, name.replace(/\.tif$/, '.raw')), bytesOf(raw));
	};

	// CIE L*a*b*, 8-bit (a and b signed).
	const lab = new Uint8Array(W * H * 3);
	for (let y = 0; y < H; y++) {
		for (let x = 0; x < W; x++) {
			const i = (y * W + x) * 3;
			lab[i] = Math.round(((20 + (x / W) * 75) * 255) / 100);
			lab[i + 1] = Math.round((y / H) * 120 - 60) & 255;
			lab[i + 2] = (((x + y) % 80) - 40) & 255;
		}
	}
	save('cielab8.tif', [{ tags: image(W, H, 8, 3, 8), chunks: [lab] }]);
	// ICCLab (a and b offset by 128): LibTIFF's RGBA reader does not take it.
	const icc = lab.map((v, i) => (i % 3 === 0 ? v : (v + 128) & 255));
	saveExtra('icclab8.tif', [{ tags: image(W, H, 8, 3, 9), chunks: [icc] }], icc);

	// LogLuv (SGILog, 32-bit), run-length coded as literals.
	const logluv = [];
	for (let y = 0; y < H; y++) {
		const row = new Uint32Array(W);
		for (let x = 0; x < W; x++) {
			const Y = 0.05 + 0.9 * (x / W);
			const le = Math.floor(256 * (Math.log2(Y) + 64));
			const ue = Math.floor(410 * (0.18 + 0.06 * (y / H)));
			const ve = Math.floor(410 * (0.45 + 0.04 * (((x + y) % 50) / 50)));
			row[x] = ((le << 16) | (ue << 8) | ve) >>> 0;
		}
		for (const shift of [24, 16, 8, 0]) {
			for (let x = 0; x < W; x += 127) {
				const n = Math.min(127, W - x);
				logluv.push(n);
				for (let i = 0; i < n; i++) logluv.push((row[x + i] >>> shift) & 255);
			}
		}
	}
	save('logluv.tif', [{ tags: image(W, H, 16, 3, 32845, { 259: [3, [34676]] }), chunks: [Uint8Array.from(logluv)] }]);

	// Old-style JPEG (compression 6) from a baseline JPEG: with JPEGInterchangeFormat, and with the tables only.
	const ppm = Buffer.concat([Buffer.from(`P6\n${W} ${H}\n255\n`), Buffer.from(rgb8)]);
	writeFileSync(join(base, 'rgb.ppm'), ppm);
	const jpeg = execFileSync('cjpeg', ['-quality', '90', '-baseline', join(base, 'rgb.ppm')]);
	const ojpeg = (extraTags, chunk) => ({
		tags: image(W, H, 8, 3, 6, { 259: [3, [6]], 512: [3, [1]], 530: [3, [2, 2]], ...extraTags }),
		chunks: [chunk],
	});
	// Strip and JPEGInterchangeFormat hold the same whole stream, as most writers of these files did.
	const jif = buildTiff([ojpeg({}, jpeg)]);
	{
		// Point 513 at the strip: rebuild with the strip offset known (the first chunk is written at offset 8).
		const file = buildTiff([ojpeg({ 513: [4, [8]], 514: [4, [jpeg.length]] }, jpeg)]);
		writeFileSync(join(out, 'ojpeg-jif.tif'), file);
	}
	void jif;
	const segments = parseJpeg(jpeg);
	const q = id => segments.dqt.get(id);
	const dc = id => segments.dht.get(`0-${id}`);
	const ac = id => segments.dht.get(`1-${id}`);
	const comps = segments.components;
	save('ojpeg-tables.tif', [
		ojpeg(
			{
				519: [4, { blobs: comps.map(c => q(c.q)) }],
				520: [4, { blobs: comps.map(c => dc(c.dc)) }],
				521: [4, { blobs: comps.map(c => ac(c.ac)) }],
			},
			segments.scan,
		),
	]);

	// YCbCr 4:2:0 without compression (data units), as LibTIFF reads them.
	const ycc = [];
	const toYcc = (r, g, b) => [
		0.299 * r + 0.587 * g + 0.114 * b,
		128 - 0.168736 * r - 0.331264 * g + 0.5 * b,
		128 + 0.5 * r - 0.418688 * g - 0.081312 * b,
	];
	for (let uy = 0; uy < Math.ceil(H / 2); uy++) {
		for (let ux = 0; ux < Math.ceil(W / 2); ux++) {
			let cb = 0;
			let cr = 0;
			const lumas = [];
			for (let j = 0; j < 2; j++) {
				for (let i = 0; i < 2; i++) {
					const x = Math.min(ux * 2 + i, W - 1);
					const y = Math.min(uy * 2 + j, H - 1);
					const p = (y * W + x) * 3;
					const [Y, Cb, Cr] = toYcc(rgb8[p], rgb8[p + 1], rgb8[p + 2]);
					lumas.push(Math.round(Y));
					cb += Cb / 4;
					cr += Cr / 4;
				}
			}
			ycc.push(...lumas, Math.round(cb), Math.round(cr));
		}
	}
	save('ycbcr-subsampled.tif', [
		{
			tags: image(W, H, 8, 3, 6, { 530: [3, [2, 2]], 531: [3, [1]], 532: [5, [0, 255, 128, 255, 128, 255]] }),
			chunks: [Uint8Array.from(ycc)],
		},
	]);

	// SubIFDs: a page with a half-size gray preview and a quarter-size bilevel one, then a second page.
	const half = new Uint8Array(Math.ceil(W / 2) * Math.ceil(H / 2));
	for (let y = 0; y < Math.ceil(H / 2); y++) for (let x = 0; x < Math.ceil(W / 2); x++) half[y * Math.ceil(W / 2) + x] = gray8[y * 2 * W + x * 2];
	const qw = Math.ceil(W / 4);
	const qh = Math.ceil(H / 4);
	const quarter = new Uint8Array(Math.ceil(qw / 8) * qh);
	for (let y = 0; y < qh; y++) for (let x = 0; x < qw; x++) if ((x + y) % 3 === 0) quarter[y * Math.ceil(qw / 8) + (x >> 3)] |= 0x80 >> (x & 7);
	const subPages = [
		{ tags: image(Math.ceil(W / 2), Math.ceil(H / 2), 8, 1, 1, { 254: [4, [1]] }), chunks: [half] },
		{ tags: image(qw, qh, 1, 1, 0, { 254: [4, [1]] }), chunks: [quarter] },
	];
	save('subifd.tif', [
		{ tags: image(W, H, 8, 3, 2), chunks: [rgb8], sub: subPages },
		{ tags: image(W, H, 8, 1, 1), chunks: [gray8] },
	]);
	writeFileSync(join(extraDir, 'subifd.sub0.raw'), half);
	writeFileSync(join(extraDir, 'subifd.sub1.raw'), unpackBits(quarter, qw, qh).map(v => 1 - v));

	// Exif and GPS directories, and text tags.
	save('exif.tif', [
		{
			tags: image(W, H, 8, 1, 1, { 270: [2, 'A scanned page'], 271: [2, 'ScanCo'], 306: [2, '2024:05:06 07:08:09'] }),
			chunks: [gray8],
			dirs: {
				34665: { tags: { 36867: [2, '2024:05:06 07:08:09'], 37386: [5, [35]], 41728: [7, [3]] } },
				34853: { tags: { 0: [1, [2, 3, 0, 0]], 1: [2, 'N'], 2: [5, [41, 1, 30.5]] } },
			},
		},
	]);

	// Floats, with the floating point predictor (little- and big-endian), and without.
	const floats = new Float32Array(W * H);
	for (let i = 0; i < floats.length; i++) floats[i] = ((i % W) / W) * 0.9 + (Math.floor(i / W) / H) * 0.1 + (i % 7) * 1e-4;
	writeFileSync(join(base, 'float32.tif'), buildTiff([{ tags: image(W, H, 32, 1, 1, { 339: [3, [3]] }), chunks: [floats] }]));
	for (const [name, args] of [
		['float32-deflate-predictor.tif', ['-c', 'zip:3']],
		['float32-bigendian-lzw-predictor.tif', ['-c', 'lzw:3', '-B']],
		['float32-bigendian-none.tif', ['-c', 'none', '-B']],
	]) {
		execFileSync('tiffcp', [...args, join(base, 'float32.tif'), join(extraDir, name)]);
		writeFileSync(join(extraDir, name.replace(/\.tif$/, '.raw')), bytesOf(floats));
	}

	// Signed 16-bit gray, 12-bit gray (packed), and planar 16-bit RGB tiles from a big-endian file.
	const int16 = new Int16Array(W * H);
	for (let i = 0; i < int16.length; i++) int16[i] = ((i * 97) % 60000) - 30000;
	saveExtra('int16.tif', [{ tags: image(W, H, 16, 1, 1, { 339: [3, [2]] }), chunks: [int16] }], int16);
	const gray12 = new Uint16Array(W * H);
	for (let i = 0; i < gray12.length; i++) gray12[i] = (i * 13) & 0xfff;
	const rowBytes = Math.ceil((W * 12) / 8);
	const packed12 = new Uint8Array(rowBytes * H);
	for (let y = 0; y < H; y++) {
		for (let x = 0; x < W; x++) {
			const v = gray12[y * W + x];
			for (let b = 0; b < 12; b++) {
				const bit = x * 12 + b;
				if ((v >> (11 - b)) & 1) packed12[y * rowBytes + (bit >> 3)] |= 0x80 >> (bit & 7);
			}
		}
	}
	saveExtra('gray12.tif', [{ tags: image(W, H, 12, 1, 1), chunks: [packed12] }], gray12);

	// WebP (lossless) strip.
	const webp = execFileSync('cwebp', ['-quiet', '-lossless', join(base, 'rgb.ppm'), '-o', '-']);
	saveExtra('webp-lossless.tif', [{ tags: image(W, H, 8, 3, 2, { 259: [3, [50001]] }), chunks: [webp] }], rgb8);
}

function unpackBits(packed, w, h) {
	const row = Math.ceil(w / 8);
	const out = new Uint8Array(w * h);
	for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) out[y * w + x] = (packed[y * row + (x >> 3)] >> (7 - (x & 7))) & 1;
	return out;
}

/** Tables and scan of a baseline JPEG. */
function parseJpeg(data) {
	const dqt = new Map();
	const dht = new Map();
	let components = [];
	let scan;
	let i = 2;
	while (i < data.length) {
		const marker = data[i + 1];
		const len = data.readUInt16BE(i + 2);
		const body = data.subarray(i + 4, i + 2 + len);
		if (marker === 0xdb) {
			for (let p = 0; p < body.length; p += 65) dqt.set(body[p] & 15, body.subarray(p + 1, p + 65));
		} else if (marker === 0xc4) {
			for (let p = 0; p < body.length; ) {
				const counts = body.subarray(p + 1, p + 17);
				const n = counts.reduce((a, b) => a + b, 0);
				dht.set(`${body[p] >> 4}-${body[p] & 15}`, body.subarray(p + 1, p + 17 + n));
				p += 17 + n;
			}
		} else if (marker === 0xc0) {
			components = [];
			for (let c = 0; c < body[5]; c++) components.push({ id: body[6 + c * 3], q: body[8 + c * 3] });
		} else if (marker === 0xda) {
			for (let c = 0; c < body[0]; c++) {
				const comp = components.find(x => x.id === body[1 + c * 2]);
				comp.dc = body[2 + c * 2] >> 4;
				comp.ac = body[2 + c * 2] & 15;
			}
			scan = data.subarray(i + 2 + len, data.length - 2);
			break;
		}
		i += 2 + len;
	}
	return { dqt, dht, components, scan };
}
