// Reads the TIFF structure (header and directories) in JS: tags of every page without touching pixel data.
// Classic TIFF and BigTIFF, either byte order. Pixel data is decoded in Rust/WebAssembly.
import { COMPRESSION, PHOTOMETRIC, TAG_IDS, TAG_NAMES } from './tags.js';

/** Thrown for unreadable, unsupported or wrongly used input. */
export class TiffError extends Error {
	constructor(message, options) {
		super(message, options);
		this.name = 'TiffError';
	}
}

/**
 * The tags of a directory. Values: a number for one value, a typed array (or an array for rationals and 64-bit
 * values) for several, a string for ASCII (an array of strings when it holds several). Rationals are numbers.
 */
export class Tags {
	/** @param {'tiff' | 'exif' | 'gps'} kind */
	constructor(kind, fields = new Map()) {
		this.kind = kind;
		/** @type {Map<number, any>} */
		this.fields = fields;
		/** @type {Tags | undefined} */
		this.exif = undefined;
		/** @type {Tags | undefined} */
		this.gps = undefined;
	}

	/** Value of a tag by number or name ('ImageWidth'), or undefined. */
	get(tag) {
		return this.fields.get(typeof tag === 'number' ? tag : TAG_IDS[this.kind][tag]);
	}

	has(tag) {
		return this.get(tag) !== undefined;
	}

	/** Name of a tag number in this directory kind, or undefined when unknown. */
	nameOf(tag) {
		return TAG_NAMES[this.kind][tag];
	}

	/** [tag number, value] pairs. */
	[Symbol.iterator]() {
		return this.fields[Symbol.iterator]();
	}

	/** Plain object of the tags by name (unknown tags by number), with `exif` and `gps` nested. */
	toJSON() {
		const out = {};
		for (const [tag, value] of this.fields) {
			out[this.nameOf(tag) ?? String(tag)] = ArrayBuffer.isView(value) ? Array.from(value) : value;
		}
		if (this.exif) out.Exif = this.exif.toJSON();
		if (this.gps) out.GPS = this.gps.toJSON();
		return out;
	}
}

const first = value => (value === undefined ? undefined : typeof value === 'number' || typeof value === 'string' ? value : value[0]);
const list = value => (value === undefined ? [] : typeof value === 'number' ? [value] : Array.from(value));

/**
 * What a page is, read from its tags (no decoding).
 * @param {Tags} tags
 */
export function pageInfo(tags) {
	const width = first(tags.get(256)) ?? 0;
	const height = first(tags.get(257)) ?? 0;
	const compressionCode = first(tags.get(259)) ?? 1;
	const photometricCode = first(tags.get(262));
	const bits = list(tags.get(258));
	const unit = first(tags.get(296)) ?? 2;
	const x = first(tags.get(282));
	const y = first(tags.get(283));
	const pageNumber = tags.get(297);
	const extra = list(tags.get(338));
	return {
		width,
		height,
		compression: COMPRESSION[compressionCode] ?? `unknown-${compressionCode}`,
		compressionCode,
		photometric: photometricCode === undefined ? undefined : PHOTOMETRIC[photometricCode] ?? `unknown-${photometricCode}`,
		photometricCode,
		bitsPerSample: bits.length ? bits[0] : 1,
		samplesPerPixel: first(tags.get(277)) ?? 1,
		sampleFormat: ({ 1: 'uint', 2: 'int', 3: 'float' })[first(tags.get(339)) ?? 1] ?? 'unknown',
		alpha: extra.length === 0 ? 'none' : extra[0] === 1 ? 'premultiplied' : extra[0] === 2 ? 'straight' : 'none',
		planar: (first(tags.get(284)) ?? 1) === 2,
		tiled: tags.has(322) && tags.has(324),
		tileWidth: tags.has(324) ? first(tags.get(322)) : undefined,
		tileHeight: tags.has(324) ? first(tags.get(323)) : undefined,
		subImages: list(tags.get(330)).length,
		orientation: first(tags.get(274)) ?? 1,
		fillOrder: first(tags.get(266)) ?? 1,
		predictor: first(tags.get(317)) ?? 1,
		resolution: x === undefined ? undefined : { x, y: y ?? x, unit: unit === 3 ? 'cm' : unit === 1 ? 'none' : 'inch' },
		pageNumber: pageNumber === undefined ? undefined : { index: list(pageNumber)[0], total: list(pageNumber)[1] },
		subfileType: first(tags.get(254)) ?? 0,
		description: first(tags.get(270)),
		documentName: first(tags.get(269)),
		pageName: first(tags.get(285)),
		software: first(tags.get(305)),
		dateTime: first(tags.get(306)),
		artist: first(tags.get(315)),
		make: first(tags.get(271)),
		model: first(tags.get(272)),
		copyright: first(tags.get(33432)),
	};
}

/** Any binary input (ArrayBuffer, typed array, DataView, Node Buffer) as a Uint8Array view, without copying. */
export function toBytes(data) {
	if (data instanceof Uint8Array) return data;
	if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
	if (data instanceof ArrayBuffer || (typeof SharedArrayBuffer !== 'undefined' && data instanceof SharedArrayBuffer)) return new Uint8Array(data);
	throw new TiffError('expected an ArrayBuffer, a typed array, a DataView or a Buffer');
}

// type: [bytes per value, reader of `count` values at `offset`]
const bytesOf = (v, o, n) => (n === 1 ? v.getUint8(o) : new Uint8Array(v.buffer.slice(v.byteOffset + o, v.byteOffset + o + n)));
const TYPES = {
	1: [1, bytesOf], // BYTE
	2: [1, readAscii], // ASCII
	3: [2, (v, o, n, le) => many(n, Uint16Array, i => v.getUint16(o + 2 * i, le))], // SHORT
	4: [4, (v, o, n, le) => many(n, Uint32Array, i => v.getUint32(o + 4 * i, le))], // LONG
	5: [8, (v, o, n, le) => many(n, Array, i => v.getUint32(o + 8 * i, le) / v.getUint32(o + 8 * i + 4, le))], // RATIONAL
	6: [1, (v, o, n) => many(n, Int8Array, i => v.getInt8(o + i))], // SBYTE
	7: [1, bytesOf], // UNDEFINED
	8: [2, (v, o, n, le) => many(n, Int16Array, i => v.getInt16(o + 2 * i, le))], // SSHORT
	9: [4, (v, o, n, le) => many(n, Int32Array, i => v.getInt32(o + 4 * i, le))], // SLONG
	10: [8, (v, o, n, le) => many(n, Array, i => v.getInt32(o + 8 * i, le) / v.getInt32(o + 8 * i + 4, le))], // SRATIONAL
	11: [4, (v, o, n, le) => many(n, Float32Array, i => v.getFloat32(o + 4 * i, le))], // FLOAT
	12: [8, (v, o, n, le) => many(n, Float64Array, i => v.getFloat64(o + 8 * i, le))], // DOUBLE
	13: [4, (v, o, n, le) => many(n, Uint32Array, i => v.getUint32(o + 4 * i, le))], // IFD
	16: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigUint64(o + 8 * i, le)))], // LONG8
	17: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigInt64(o + 8 * i, le)))], // SLONG8
	18: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigUint64(o + 8 * i, le)))], // IFD8
};

function many(count, ArrayType, read) {
	if (count === 1) return read(0);
	const out = new ArrayType(count);
	for (let i = 0; i < count; i++) out[i] = read(i);
	return out;
}

function readAscii(view, offset, count) {
	const strings = [];
	let current = '';
	for (let i = 0; i < count; i++) {
		const code = view.getUint8(offset + i);
		if (code === 0) {
			strings.push(current);
			current = '';
		} else {
			current += String.fromCharCode(code);
		}
	}
	if (current) strings.push(current); // a value without its terminating NUL
	return strings.length === 1 ? strings[0] : strings;
}

function readHeader(bytes) {
	if (bytes.byteLength < 8) throw new TiffError('not a TIFF file');
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	const order = view.getUint16(0);
	if (order !== 0x4949 && order !== 0x4d4d) throw new TiffError('not a TIFF file');
	const little = order === 0x4949;
	const magic = view.getUint16(2, little);
	if (magic === 42) return { view, little, big: false, first: view.getUint32(4, little) };
	if (magic === 43 && bytes.byteLength >= 16) return { view, little, big: true, first: Number(view.getBigUint64(8, little)) };
	throw new TiffError('not a TIFF file');
}

function readDirectory(header, offset, tags, seen) {
	const { view, little, big } = header;
	const entrySize = big ? 20 : 12;
	const inline = big ? 8 : 4;
	if (offset + (big ? 8 : 2) > view.byteLength) throw new TiffError(`directory at ${offset} is outside the file`);
	const count = big ? Number(view.getBigUint64(offset, little)) : view.getUint16(offset, little);
	const start = offset + (big ? 8 : 2);
	if (start + count * entrySize + inline > view.byteLength) throw new TiffError(`directory at ${offset} is outside the file`);
	for (let i = 0; i < count; i++) {
		const entry = start + i * entrySize;
		const tag = view.getUint16(entry, little);
		const type = view.getUint16(entry + 2, little);
		const n = big ? Number(view.getBigUint64(entry + 4, little)) : view.getUint32(entry + 4, little);
		const spec = TYPES[type];
		if (!spec || n === 0) continue; // unknown type
		const byteLength = spec[0] * n;
		const field = entry + (big ? 12 : 8);
		const at = byteLength > inline ? (big ? Number(view.getBigUint64(field, little)) : view.getUint32(field, little)) : field;
		if (at + byteLength > view.byteLength) continue; // value outside the file
		const value = spec[1](view, at, n, little);
		tags.fields.set(tag, value);
		if ((tag === 34665 || tag === 34853) && typeof value === 'number' && !seen.has(value)) {
			seen.add(value);
			const kind = tag === 34665 ? 'exif' : 'gps';
			try {
				tags[kind] = readDirectory(header, value, new Tags(kind), seen).tags;
			} catch {
				// A broken Exif / GPS directory leaves the page readable.
			}
		}
	}
	const nextField = start + count * entrySize;
	const next = big ? Number(view.getBigUint64(nextField, little)) : view.getUint32(nextField, little);
	return { tags, next };
}

/**
 * Tags of every page (or of the first `limit`), in file order. A loop in the chain ends it; a broken directory
 * after the first ends the list (as libtiff does).
 * @returns {Tags[]}
 */
export function readDirectories(bytes, limit = Infinity) {
	const header = readHeader(bytes);
	const pages = [];
	const seen = new Set();
	let offset = header.first;
	while (offset && pages.length < limit && !seen.has(offset)) {
		seen.add(offset);
		let result;
		try {
			result = readDirectory(header, offset, new Tags('tiff'), seen);
		} catch (error) {
			if (pages.length === 0) throw error;
			break;
		}
		pages.push(result.tags);
		offset = result.next;
	}
	if (pages.length === 0) throw new TiffError('the TIFF file has no pages');
	return pages;
}

/** Tags of the directory at a file offset (a SubIFD image). */
export function readDirectoryAt(bytes, offset) {
	const header = readHeader(bytes);
	return readDirectory(header, offset, new Tags('tiff'), new Set([offset])).tags;
}
