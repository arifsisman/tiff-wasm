// TIFF directory (IFD) reading in JS: the tags of every page, with the value types image-js `tiff` gives them
// (a number for one value, a typed array for several, rationals as numbers, ASCII as a string). Pixel data is
// decoded in Rust (see index.js); this file only reads the structure. Classic TIFF and BigTIFF.
import * as exif from './tags/exif.js';
import * as gps from './tags/gps.js';
import * as standard from './tags/standard.js';

const tagTables = { standard, exif, gps };

/** A directory: `fields` maps tag numbers to values. Compatible with image-js `tiff`'s IFD. */
export class IFD {
	constructor(kind) {
		if (!kind) throw new Error('missing kind');
		this.kind = kind;
		this.data = new Uint8Array();
		this.fields = new Map();
		this.exif = undefined;
		this.gps = undefined;
		this._map = undefined;
	}

	/** Value of a tag, by number or by name (e.g. 'ImageWidth'). */
	get(tag) {
		if (typeof tag === 'number') return this.fields.get(tag);
		if (typeof tag === 'string') return this.fields.get(tagTables[this.kind].tagsByName[tag]);
		throw new Error('expected a number or string');
	}

	/** Known tags by name. */
	get map() {
		if (!this._map) {
			this._map = {};
			const names = tagTables[this.kind].tagsById;
			for (const [tag, value] of this.fields) {
				if (names[tag]) this._map[names[tag]] = value;
			}
		}
		return this._map;
	}
}

const dateTimeRegex = /^(\d{4}):(\d{2}):(\d{2}) (\d{2}):(\d{2}):(\d{2})$/;
const asArray = value => (typeof value === 'number' ? [value] : value);

/** A page's directory with typed getters; `data` holds the samples after `decode`. Compatible with image-js. */
export class TiffIfd extends IFD {
	constructor() {
		super('standard');
	}
	get size() { return this.width * this.height; }
	get width() { return this.imageWidth; }
	get height() { return this.imageLength; }
	get components() { return this.samplesPerPixel; }
	get date() {
		const match = dateTimeRegex.exec(this.dateTime);
		if (match === null) throw new Error(`invalid dateTime: ${this.dateTime}`);
		const date = new Date();
		date.setFullYear(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
		date.setHours(Number(match[4]), Number(match[5]), Number(match[6]));
		return date;
	}
	get newSubfileType() { return this.get('NewSubfileType'); }
	get imageWidth() { return this.get('ImageWidth'); }
	get imageLength() { return this.get('ImageLength'); }
	get bitsPerSample() {
		const bits = this.get('BitsPerSample');
		return bits && typeof bits !== 'number' ? bits[0] : bits;
	}
	get alpha() {
		const extra = this.extraSamples;
		return extra ? extra[0] !== 0 : false;
	}
	get associatedAlpha() {
		const extra = this.extraSamples;
		return extra ? extra[0] === 1 : false;
	}
	get extraSamples() { return asArray(this.get('ExtraSamples')); }
	get compression() { return this.get('Compression') || 1; }
	get type() { return this.get('PhotometricInterpretation'); }
	get fillOrder() { return this.get('FillOrder') || 1; }
	get documentName() { return this.get('DocumentName'); }
	get imageDescription() { return this.get('ImageDescription'); }
	get stripOffsets() { return asArray(this.get('StripOffsets')); }
	get orientation() { return this.get('Orientation'); }
	get samplesPerPixel() { return this.get('SamplesPerPixel') || 1; }
	get rowsPerStrip() { return this.get('RowsPerStrip') || 2 ** 32 - 1; }
	get stripByteCounts() { return asArray(this.get('StripByteCounts')); }
	get minSampleValue() { return this.get('MinSampleValue') || 0; }
	get maxSampleValue() { return this.get('MaxSampleValue') || 2 ** this.bitsPerSample - 1; }
	get xResolution() { return this.get('XResolution'); }
	get yResolution() { return this.get('YResolution'); }
	get planarConfiguration() { return this.get('PlanarConfiguration') || 1; }
	get resolutionUnit() { return this.get('ResolutionUnit') || 2; }
	get dateTime() { return this.get('DateTime'); }
	get predictor() { return this.get('Predictor') || 1; }
	get sampleFormat() { return asArray(this.get('SampleFormat') || 1)[0]; }
	get sMinSampleValue() { return this.get('SMinSampleValue') || this.minSampleValue; }
	get sMaxSampleValue() { return this.get('SMaxSampleValue') || this.maxSampleValue; }
	get palette() {
		const colors = 2 ** this.bitsPerSample;
		const map = this.get('ColorMap');
		if (!map) return undefined;
		if (map.length !== 3 * colors) throw new Error(`ColorMap size must be ${colors}`);
		const palette = [];
		for (let i = 0; i < colors; i++) palette.push([map[i], map[i + colors], map[i + 2 * colors]]);
		return palette;
	}
	get tileWidth() { return this.get('TileWidth'); }
	get tileHeight() { return this.get('TileLength'); }
	get tileOffsets() { return asArray(this.get('TileOffsets')); }
	get tileByteCounts() { return asArray(this.get('TileByteCounts')); }
	get tiled() {
		return this.tileWidth !== undefined && this.tileHeight !== undefined && this.tileOffsets !== undefined && this.tileByteCounts !== undefined;
	}
}

/** Any binary input (ArrayBuffer, typed array, DataView, Node Buffer) as a Uint8Array view, without copying. */
export function toBytes(data) {
	if (data instanceof Uint8Array) return data;
	if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
	if (data instanceof ArrayBuffer || (typeof SharedArrayBuffer !== 'undefined' && data instanceof SharedArrayBuffer)) return new Uint8Array(data);
	if (data && data.buffer instanceof ArrayBuffer) return new Uint8Array(data.buffer, data.byteOffset ?? 0, data.byteLength ?? data.buffer.byteLength);
	throw new TypeError('expected an ArrayBuffer, a typed array, a DataView or a Buffer');
}

// type: [byte size, reader for `count` values at `offset`]
const TYPES = {
	1: [1, (v, o, n) => (n === 1 ? v.getUint8(o) : new Uint8Array(v.buffer.slice(v.byteOffset + o, v.byteOffset + o + n)))],
	2: [1, readAscii],
	3: [2, (v, o, n, le) => many(n, Uint16Array, i => v.getUint16(o + 2 * i, le))],
	4: [4, (v, o, n, le) => many(n, Uint32Array, i => v.getUint32(o + 4 * i, le))],
	5: [8, (v, o, n, le) => many(n, Array, i => v.getUint32(o + 8 * i, le) / v.getUint32(o + 8 * i + 4, le))],
	6: [1, (v, o, n) => many(n, Int8Array, i => v.getInt8(o + i))],
	7: [1, (v, o, n) => (n === 1 ? v.getUint8(o) : new Uint8Array(v.buffer.slice(v.byteOffset + o, v.byteOffset + o + n)))],
	8: [2, (v, o, n, le) => many(n, Int16Array, i => v.getInt16(o + 2 * i, le))],
	9: [4, (v, o, n, le) => many(n, Int32Array, i => v.getInt32(o + 4 * i, le))],
	10: [8, (v, o, n, le) => many(n, Array, i => v.getInt32(o + 8 * i, le) / v.getInt32(o + 8 * i + 4, le))],
	11: [4, (v, o, n, le) => many(n, Float32Array, i => v.getFloat32(o + 4 * i, le))],
	12: [8, (v, o, n, le) => many(n, Float64Array, i => v.getFloat64(o + 8 * i, le))],
	13: [4, (v, o, n, le) => many(n, Uint32Array, i => v.getUint32(o + 4 * i, le))], // IFD
	16: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigUint64(o + 8 * i, le)))], // LONG8 (BigTIFF)
	17: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigInt64(o + 8 * i, le)))], // SLONG8
	18: [8, (v, o, n, le) => many(n, Array, i => Number(v.getBigUint64(o + 8 * i, le)))], // IFD8
};

function many(count, ArrayType, read) {
	if (count === 1) return read(0);
	const out = new ArrayType(count);
	for (let i = 0; i < count; i++) out[i] = read(i);
	return out;
}

/** ASCII values split at NULs: one string, or an array when there are several (as image-js does). */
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
	return strings.length === 1 ? strings[0] : strings;
}

/** Header: byte order, BigTIFF and the first directory offset. Throws when the data is not TIFF. */
export function readHeader(bytes) {
	const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
	if (bytes.byteLength < 8) throw new Error('not a TIFF file');
	const order = view.getUint16(0);
	let little;
	if (order === 0x4949) little = true;
	else if (order === 0x4d4d) little = false;
	else throw new Error(`invalid byte order: 0x${order.toString(16)}`);
	const magic = view.getUint16(2, little);
	if (magic === 42) return { view, little, big: false, first: view.getUint32(4, little) };
	if (magic === 43 && bytes.byteLength >= 16) return { view, little, big: true, first: Number(view.getBigUint64(8, little)) };
	throw new Error('not a TIFF file');
}

/** Reads the directory at `offset`; returns it and the next offset (0 at the end). */
function readIfd(header, offset, ifd, seen) {
	const { view, little, big } = header;
	const entrySize = big ? 20 : 12;
	const inline = big ? 8 : 4;
	const count = big ? Number(view.getBigUint64(offset, little)) : view.getUint16(offset, little);
	const start = offset + (big ? 8 : 2);
	if (start + count * entrySize + inline > view.byteLength) throw new Error(`directory at ${offset} is outside the file`);
	for (let i = 0; i < count; i++) {
		const entry = start + i * entrySize;
		const tag = view.getUint16(entry, little);
		const type = view.getUint16(entry + 2, little);
		const n = big ? Number(view.getBigUint64(entry + 4, little)) : view.getUint32(entry + 4, little);
		const spec = TYPES[type];
		if (!spec || n === 0) continue; // unknown type: skipped, as image-js does
		const byteLength = spec[0] * n;
		const valueField = entry + (big ? 12 : 8);
		const at = byteLength > inline ? (big ? Number(view.getBigUint64(valueField, little)) : view.getUint32(valueField, little)) : valueField;
		if (at + byteLength > view.byteLength) continue; // value outside the file
		const value = spec[1](view, at, n, little);
		ifd.fields.set(tag, value);
		// EXIF and GPS sub-directories.
		if ((tag === 0x8769 || tag === 0x8825) && typeof value === 'number' && !seen.has(value)) {
			seen.add(value);
			const kind = tag === 0x8769 ? 'exif' : 'gps';
			try {
				ifd[kind] = readIfd(header, value, new IFD(kind), seen).ifd;
			} catch {
				// A broken sub-directory leaves the page readable.
			}
		}
	}
	const nextField = start + count * entrySize;
	const next = big ? Number(view.getBigUint64(nextField, little)) : view.getUint32(nextField, little);
	return { ifd, next };
}

/**
 * Directories of every page (or of the first `limit`), in file order. A loop in the directory chain ends it; a
 * broken directory after the first ends the list, as libtiff does.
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
			result = readIfd(header, offset, new TiffIfd(), seen);
		} catch (error) {
			if (pages.length === 0) throw error;
			break;
		}
		pages.push(result.ifd);
		offset = result.next;
	}
	return pages;
}
