// tiff-wasm: read, write, merge and split TIFF files in browsers, Web Workers and Node, with a Rust/WebAssembly core.
//
// Load the WebAssembly module once with `await init()` (or `initSync`); the `tiff-wasm` Node entry does it by
// itself. Every reader and writer owns its memory: nothing is shared, there is no file system, and close() (or
// garbage collection) frees it.
import wasmInit, { initSync as wasmInitSync, TiffDecoder, TiffEncoder } from '../pkg/tiff_wasm.js';
import { TiffError, Tags, pageInfo, readDirectories, readDirectoryAt, toBytes } from './directory.js';
import { TAG_IDS, TAG_NAMES } from './tags.js';

export { TiffError, Tags, TAG_IDS, TAG_NAMES };

let ready = false;
let loading;

/**
 * Loads the WebAssembly module (once; later calls wait for the first). `input` is optional: the URL of
 * tiff_wasm_bg.wasm, its bytes, a Response or a WebAssembly.Module. By default the file next to this script is
 * fetched (`new URL('tiff_wasm_bg.wasm', import.meta.url)`).
 */
export default async function init(input) {
	if (ready) return;
	loading ??= wasmInit(input === undefined ? undefined : { module_or_path: input }).then(
		() => {
			ready = true;
		},
		error => {
			loading = undefined;
			throw error;
		},
	);
	await loading;
}
export { init };

/** Loads the WebAssembly module synchronously from its bytes or a WebAssembly.Module. */
export function initSync(module) {
	if (ready) return;
	wasmInitSync({ module });
	ready = true;
}

/** True once the WebAssembly module is loaded. */
export function isReady() {
	return ready;
}

function requireReady() {
	if (!ready) throw new TiffError('tiff-wasm is not loaded yet: call `await init()` (or `initSync`) first');
}

/** Runs a WebAssembly call, turning its errors into TiffError. */
function call(action) {
	try {
		return action();
	} catch (error) {
		if (error instanceof TiffError) throw error;
		throw new TiffError(error?.message ?? String(error), { cause: error });
	}
}

function createCanvas(width, height) {
	if (typeof OffscreenCanvas !== 'undefined' && typeof document === 'undefined') return new OffscreenCanvas(width, height);
	if (typeof document !== 'undefined') {
		const canvas = document.createElement('canvas');
		canvas.width = width;
		canvas.height = height;
		return canvas;
	}
	throw new TiffError('no canvas here (neither document nor OffscreenCanvas)');
}

function imageDataOf(image) {
	if (typeof ImageData === 'undefined') throw new TiffError('ImageData is not available here; use decode()');
	return new ImageData(image.data, image.width, image.height);
}

async function canvasToBlob(canvas, type, quality) {
	if (canvas.convertToBlob) return canvas.convertToBlob({ type, quality });
	return new Promise((resolve, reject) => canvas.toBlob(blob => (blob ? resolve(blob) : reject(new TiffError('canvas encoding failed'))), type, quality));
}

// ---------------------------------------------------------------------------------------------------------------
// Reading

const ORIENTATIONS = { apply: 0, libtiff: 1, none: 2 };

function orientationCode(orientation = 'apply') {
	const code = ORIENTATIONS[orientation];
	if (code === undefined) throw new TiffError(`unknown orientation '${orientation}' (use 'apply', 'libtiff' or 'none')`);
	return code;
}

/** `{ x, y, width, height }` as wasm arguments (width 0: the whole page). */
function regionArgs(region) {
	if (region === undefined) return [0, 0, 0, 0];
	const { x = 0, y = 0, width, height } = region;
	for (const v of [x, y, width, height]) {
		if (!Number.isInteger(v) || v < 0) throw new TiffError('region: x, y, width and height must be non-negative integers');
	}
	if (width === 0 || height === 0) throw new TiffError('region: width and height must be at least 1');
	return [x, y, width, height];
}

/**
 * One page of an open TIFF (or one of its SubIFD images). Size, `info` and `tags` come from the directory alone;
 * the decode* / to* methods decode the pixels (each call decodes again: keep the result if you need it twice).
 */
export class TiffPage {
	/**
	 * @param {TiffReader} reader
	 * @param {number} index 0 based page index, or -1 for a SubIFD image
	 * @param {number} handle the decoder's handle for this image
	 */
	constructor(reader, index, handle = index) {
		this.reader = reader;
		this.index = index;
		this._handle = handle;
		this._tags = undefined;
	}

	/** Displayed width: the stored width, or the height for Orientation 5-8 (rotated pages). */
	get width() {
		return call(() => this.reader._wasm().displaySize(this._handle, 0)[0]);
	}

	/** Displayed height (see width). */
	get height() {
		return call(() => this.reader._wasm().displaySize(this._handle, 0)[1]);
	}

	/** All tags of the page, with `exif` and `gps` when present. */
	get tags() {
		if (this._tags) return this._tags;
		if (this.index >= 0) return (this._tags = this.reader._directories()[this.index] ?? new Tags('tiff'));
		const offset = call(() => this.reader._wasm().directoryOffset(this._handle));
		return (this._tags = readDirectoryAt(this.reader._bytes, offset));
	}

	/** What the page is: compression, photometric, bits, resolution, orientation, page number, texts... */
	get info() {
		return pageInfo(this.tags);
	}

	/** The page's SubIFD images (reduced resolutions, thumbnails...), in file order. */
	get subPages() {
		const handles = call(() => this.reader._wasm().subPages(this._handle));
		return Array.from(handles, handle => new TiffPage(this.reader, -1, handle));
	}

	/**
	 * Pixels as 8-bit RGBA, top row first, straight alpha: `{ width, height, data }` with a Uint8ClampedArray, ready
	 * for `new ImageData(data, width, height)`. Fax, gray, palette, CMYK, YCbCr, CIELab, LogLuv, 16-bit and float
	 * pages all become RGBA. Options:
	 * - region: `{ x, y, width, height }` in displayed coordinates: only the strips/tiles it touches are decoded.
	 * - orientation: 'apply' (default: the page as it should be shown), 'libtiff' (as LibTIFF's RGBA interface and
	 *   tiff.js: Orientation 5-8 are flipped but not rotated) or 'none' (stored order).
	 */
	decode({ region, orientation } = {}) {
		const wasm = this.reader._wasm();
		const code = orientationCode(orientation);
		const args = regionArgs(region);
		const rgba = call(() => wasm.decodeRgba(this._handle, ...args, code));
		const [width, height] = region ? [region.width, region.height] : call(() => wasm.displaySize(this._handle, code));
		return { width, height, data: new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength) };
	}

	/** The page as an ImageData (page or worker). Options as decode(). */
	toImageData(options) {
		return imageDataOf(this.decode(options));
	}

	/** The page as an ImageBitmap: cheap to draw, and transferable from a worker to the page. */
	toImageBitmap(options) {
		return createImageBitmap(this.toImageData(options));
	}

	/** The page on a new canvas: OffscreenCanvas in a worker, HTMLCanvasElement in a page. */
	toCanvas(options) {
		const image = this.decode(options);
		const canvas = createCanvas(image.width, image.height);
		canvas.getContext('2d').putImageData(imageDataOf(image), 0, 0);
		return canvas;
	}

	/** The page encoded by the browser (PNG by default) as a Blob. */
	toBlob(type = 'image/png', quality, options) {
		return canvasToBlob(this.toCanvas(options), type, quality);
	}

	/** The page as a data URL (PNG by default). Needs a DOM canvas: in a worker, use toBlob(). */
	toDataURL(type = 'image/png', quality, options) {
		const canvas = this.toCanvas(options);
		if (!canvas.toDataURL) throw new TiffError('toDataURL needs a DOM canvas; in a worker use toBlob()');
		return canvas.toDataURL(type, quality);
	}

	/**
	 * The page's samples, for processing rather than display: chunky (interleaved), one array element per sample,
	 * rows in stored order (Orientation is not applied). `data` is a Uint8Array for 1 to 8 bits (1, 2, 4 and other
	 * sub-byte samples get a byte each), Uint16Array (9 to 16 bits), Uint32Array, BigUint64Array, the signed
	 * counterparts, Float32Array (16, 24 and 32-bit floats) or Float64Array. Normalised so that 0 is black
	 * (min-is-white pages are inverted), alpha is straight, and YCbCr is RGB. Palette pages give indices into
	 * `palette` (8-bit RGB triplets). `region`: `{ x, y, width, height }` in stored coordinates.
	 */
	readRaster({ region } = {}) {
		const wasm = this.reader._wasm();
		const args = regionArgs(region);
		const data = call(() => wasm.decodeSamples(this._handle, ...args));
		const info = this.info;
		const width = region ? region.width : info.width;
		const height = region ? region.height : info.height;
		const palette = info.photometric === 'palette' ? paletteOf(this.tags.get(320), info.bitsPerSample) : undefined;
		let photometric = info.photometric;
		if (photometric === 'min-is-white' || (photometric === undefined && info.compression.startsWith('ccitt'))) photometric = 'min-is-black';
		if (photometric === 'ycbcr') photometric = 'rgb';
		return {
			width,
			height,
			samplesPerPixel: data.length / (width * height),
			bitsPerSample: info.bitsPerSample,
			sampleFormat: info.sampleFormat,
			photometric: photometric ?? 'min-is-black',
			data,
			palette,
		};
	}
}

/** ColorMap (16-bit R, G, B planes) as 8-bit RGB triplets, scaled the way LibTIFF does. */
function paletteOf(colorMap, bits) {
	if (!colorMap) return undefined;
	const n = 2 ** bits;
	const eightBit = Array.prototype.slice.call(colorMap, 0, 3 * n).every(v => v < 256);
	const out = new Uint8Array(n * 3);
	for (let i = 0; i < n; i++) {
		for (let c = 0; c < 3; c++) {
			const v = colorMap[c * n + i] ?? 0;
			out[i * 3 + c] = eightBit ? v : v >> 8;
		}
	}
	return out;
}

/**
 * An open TIFF file. The bytes are copied into WebAssembly memory, so `data` can be reused or transferred.
 * Close it when done (or `using reader = openTiff(data)`). `maxPixels` caps the pixels of one decode (default
 * 2^28): a guard against files that claim huge sizes.
 */
export class TiffReader {
	constructor(data, { maxPixels = 0 } = {}) {
		requireReady();
		const bytes = toBytes(data);
		this._decoder = call(() => new TiffDecoder(bytes, maxPixels));
		this._bytes = bytes;
		this._tags = undefined;
	}

	/** Number of pages. */
	get pageCount() {
		return this._wasm().pageCount;
	}

	/** A page by 0 based index. */
	page(index) {
		if (!Number.isInteger(index) || index < 0 || index >= this.pageCount) {
			throw new TiffError(`page ${index} is out of range (the file has ${this.pageCount} pages)`);
		}
		return new TiffPage(this, index);
	}

	/** All pages, in order. */
	pages() {
		return Array.from({ length: this.pageCount }, (_, i) => new TiffPage(this, i));
	}

	*[Symbol.iterator]() {
		for (let i = 0; i < this.pageCount; i++) yield new TiffPage(this, i);
	}

	/** Frees the decoder and its copy of the file. Further calls throw. */
	close() {
		this._decoder?.free();
		this._decoder = null;
		this._bytes = null;
		this._tags = undefined;
	}

	[Symbol.dispose]() {
		this.close();
	}

	_wasm() {
		if (!this._decoder) throw new TiffError('the TIFF reader is closed');
		return this._decoder;
	}

	_directories() {
		this._wasm();
		return (this._tags ??= readDirectories(this._bytes));
	}
}

/** Opens a TIFF file for page-by-page reading. Options: `maxPixels`. */
export function openTiff(data, options) {
	return new TiffReader(data, options);
}

/** Decodes pages (all, or the given indices) to RGBA images in one call. Options: pages, orientation, maxPixels. */
export function decodeTiff(data, { pages, orientation, maxPixels } = {}) {
	const reader = new TiffReader(data, { maxPixels });
	try {
		const indices = pages ?? Array.from({ length: reader.pageCount }, (_, i) => i);
		return indices.map(i => reader.page(i).decode({ orientation }));
	} finally {
		reader.close();
	}
}

/** Page information and tags of every page, without decoding any pixels (no WebAssembly needed). */
export function readTiffInfo(data) {
	return readDirectories(toBytes(data)).map((tags, index) => ({ index, ...pageInfo(tags), tags }));
}

/** Number of pages, from the directories alone (no WebAssembly needed). */
export function countPages(data) {
	return readDirectories(toBytes(data)).length;
}

// ---------------------------------------------------------------------------------------------------------------
// Writing

const MODES = { auto: 0, bilevel: 1, gray: 2, rgb: 3, rgba: 4 };
const COMPRESSIONS = { auto: 0, none: 1, 'ccitt-g4': 4, lzw: 5, jpeg: 7, deflate: 8, packbits: 32773, zstd: 50000 };
const PHOTOMETRICS = { 'min-is-white': 0, 'min-is-black': 1, rgb: 2, palette: 3, separated: 5, cmyk: 5 };
const TAG_TYPES = { byte: 1, ascii: 2, short: 3, long: 4, rational: 5, sbyte: 6, undefined: 7, sshort: 8, slong: 9, srational: 10, float: 11, double: 12, long8: 16, slong8: 17 };
const TYPE_SIZES = { 1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 6: 1, 7: 1, 8: 2, 9: 4, 10: 8, 11: 4, 12: 8, 16: 8, 17: 8 };

/** The TIFF type that holds these values, when none is given. */
function inferType(value) {
	if (typeof value === 'string' || (Array.isArray(value) && typeof value[0] === 'string')) return 2;
	if (value instanceof Uint8Array || value instanceof Uint8ClampedArray) return 7;
	if (value instanceof Int8Array) return 6;
	if (value instanceof Uint16Array) return 3;
	if (value instanceof Int16Array) return 8;
	if (value instanceof Uint32Array) return 4;
	if (value instanceof Int32Array) return 9;
	if (value instanceof Float32Array) return 11;
	if (value instanceof Float64Array) return 12;
	if (value instanceof BigUint64Array) return 16;
	if (value instanceof BigInt64Array) return 17;
	const values = typeof value === 'number' ? [value] : Array.from(value);
	if (!values.every(v => typeof v === 'number' && Number.isFinite(v))) throw new TiffError('tag values must be finite numbers or strings');
	if (!values.every(Number.isInteger)) return values.some(v => v < 0) ? 10 : 5;
	if (values.some(v => v < 0)) return 9;
	return values.every(v => v <= 0xffff) ? 3 : 4;
}

function rationalParts(value) {
	if (!Number.isFinite(value) || value === 0) return [0, 1];
	if (Number.isInteger(value) && Math.abs(value) <= 0x7fffffff) return [value, 1];
	let den = 10000;
	while (den > 1 && Math.abs(value * den) > 0x7fffffff) den /= 10;
	return [Math.round(value * den), den];
}

/** Tag values as `[count, little-endian bytes]` for type `type`. */
function tagBytes(type, value) {
	if (type === 2) {
		const text = (Array.isArray(value) ? value : [value]).map(String).join('\0') + '\0';
		const bytes = new TextEncoder().encode(text);
		return [bytes.length, bytes];
	}
	if ((type === 1 || type === 7 || type === 6) && ArrayBuffer.isView(value)) {
		const bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength).slice();
		return [bytes.length, bytes];
	}
	const values = typeof value === 'number' || typeof value === 'bigint' ? [value] : Array.from(value);
	const size = TYPE_SIZES[type];
	const out = new DataView(new ArrayBuffer(values.length * size));
	values.forEach((v, i) => {
		const at = i * size;
		switch (type) {
			case 1: case 7: out.setUint8(at, Number(v)); break;
			case 6: out.setInt8(at, Number(v)); break;
			case 3: out.setUint16(at, Number(v), true); break;
			case 8: out.setInt16(at, Number(v), true); break;
			case 4: out.setUint32(at, Number(v), true); break;
			case 9: out.setInt32(at, Number(v), true); break;
			case 11: out.setFloat32(at, Number(v), true); break;
			case 12: out.setFloat64(at, Number(v), true); break;
			case 16: out.setBigUint64(at, BigInt(v), true); break;
			case 17: out.setBigInt64(at, BigInt(v), true); break;
			default: {
				const [num, den] = rationalParts(Number(v));
				if (type === 5) {
					if (num < 0) throw new TiffError('RATIONAL tags cannot hold negative values (use srational)');
					out.setUint32(at, num, true);
					out.setUint32(at + 4, den, true);
				} else {
					out.setInt32(at, num, true);
					out.setInt32(at + 4, den, true);
				}
			}
		}
	});
	return [values.length, new Uint8Array(out.buffer)];
}

/**
 * Extra tags as the blob the encoder reads: `tag u16, type u16, count u32, length u32, bytes` each, little-endian.
 * `tags`: an object keyed by tag name or number, values as a TiffReader returns them or `{ type, value }`.
 */
function serializeTags(tags) {
	if (!tags) return new Uint8Array(0);
	const parts = [];
	for (const [key, raw] of Object.entries(tags)) {
		const tag = /^\d+$/.test(key) ? Number(key) : TAG_IDS.tiff[key];
		if (!Number.isInteger(tag) || tag < 1 || tag > 0xffff) throw new TiffError(`unknown tag '${key}'`);
		const explicit = raw !== null && typeof raw === 'object' && !ArrayBuffer.isView(raw) && !Array.isArray(raw);
		const value = explicit ? raw.value : raw;
		let type = explicit && raw.type !== undefined ? (typeof raw.type === 'number' ? raw.type : TAG_TYPES[raw.type]) : inferType(value);
		if (!TYPE_SIZES[type]) throw new TiffError(`tag '${key}': unknown type '${raw.type}'`);
		const [count, bytes] = tagBytes(type, value);
		if (count === 0) continue;
		const head = new DataView(new ArrayBuffer(12));
		head.setUint16(0, tag, true);
		head.setUint16(2, type, true);
		head.setUint32(4, count, true);
		head.setUint32(8, bytes.length, true);
		parts.push(new Uint8Array(head.buffer), bytes);
	}
	const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
	let at = 0;
	for (const p of parts) {
		out.set(p, at);
		at += p.length;
	}
	return out;
}

function compressionCode(compression) {
	const code = COMPRESSIONS[compression];
	if (code === undefined) throw new TiffError(`unknown compression '${compression}'`);
	return code;
}

function tileArgs(tileSize) {
	if (tileSize === undefined) return [0, 0];
	const [w, h] = typeof tileSize === 'number' ? [tileSize, tileSize] : [tileSize.width, tileSize.height];
	if (!Number.isInteger(w) || !Number.isInteger(h) || w <= 0 || h <= 0 || w % 16 || h % 16) throw new TiffError('tileSize: width and height must be positive multiples of 16');
	return [w, h];
}

/** Pixels of an ImageData-like object, a canvas, an ImageBitmap or an <img> as `{ width, height, data }`. */
function pixelsOf(image) {
	if (image && typeof image.width === 'number' && image.data && image.data.length !== undefined) return image;
	if (image && typeof image.getContext === 'function') {
		const context = image.getContext('2d');
		return context.getImageData(0, 0, image.width, image.height);
	}
	if (image && typeof image.width === 'number') {
		const width = image.naturalWidth ?? image.width;
		const height = image.naturalHeight ?? image.height;
		const canvas = createCanvas(width, height);
		const context = canvas.getContext('2d');
		context.drawImage(image, 0, 0);
		return context.getImageData(0, 0, width, height);
	}
	throw new TiffError('expected ImageData, { width, height, data }, a canvas, an ImageBitmap or an image');
}

/** Sample format and bits of a typed array. */
function sampleTypeOf(data) {
	if (data instanceof Uint8Array || data instanceof Uint8ClampedArray) return [1, 8];
	if (data instanceof Uint16Array) return [1, 16];
	if (data instanceof Uint32Array) return [1, 32];
	if (data instanceof BigUint64Array) return [1, 64];
	if (data instanceof Int8Array) return [2, 8];
	if (data instanceof Int16Array) return [2, 16];
	if (data instanceof Int32Array) return [2, 32];
	if (data instanceof BigInt64Array) return [2, 64];
	if (data instanceof Float32Array) return [3, 32];
	if (data instanceof Float64Array) return [3, 64];
	throw new TiffError('raster data must be a typed array');
}

const littleEndian = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;

/** The samples as little-endian bytes. */
function leBytes(data) {
	const bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
	if (littleEndian || data.BYTES_PER_ELEMENT === 1) return bytes;
	const size = data.BYTES_PER_ELEMENT;
	const out = new Uint8Array(bytes.length);
	for (let i = 0; i < bytes.length; i += size) for (let j = 0; j < size; j++) out[i + j] = bytes[i + size - 1 - j];
	return out;
}

/** Palette as the ColorMap's three 16-bit planes. `palette`: 8-bit RGB triplets, or 16-bit planes as they are. */
function colorMapOf(palette, bits) {
	if (palette === undefined) return undefined;
	const n = 2 ** bits;
	if (palette instanceof Uint16Array) {
		if (palette.length !== 3 * n) throw new TiffError(`a ${bits}-bit ColorMap has ${3 * n} values`);
		return palette;
	}
	const out = new Uint16Array(3 * n);
	for (let i = 0; i < Math.min(n, palette.length / 3); i++) {
		for (let c = 0; c < 3; c++) out[c * n + i] = palette[i * 3 + c] * 257;
	}
	return out;
}

/**
 * Builds a multi-page TIFF from pages of other TIFFs (copied as they are: no decoding, no quality loss) and from
 * images (encoded). Pages come out in the order they are added. `bigtiff: true` writes a BigTIFF (for files over
 * 4 GB, or readers that want one).
 */
export class TiffWriter {
	constructor({ bigtiff = false } = {}) {
		requireReady();
		this._encoder = new TiffEncoder(Boolean(bigtiff));
	}

	/** Pages added so far. */
	get pageCount() {
		return this._wasm().pageCount;
	}

	/**
	 * Copies pages of a TIFF (bytes or an open TiffReader) without re-encoding: all of them, or the 0 based `pages`
	 * in the given order (repeats allowed). Exif, GPS and SubIFD images are carried over.
	 */
	addPages(source, pages) {
		const bytes = source instanceof TiffReader ? (source._wasm(), source._bytes) : toBytes(source);
		call(() => this._wasm().addTiff(bytes, pages ? Uint32Array.from(pages) : undefined));
		return this;
	}

	/**
	 * Encodes an image as a page. `image`: ImageData, `{ width, height, data }` (RGBA), a canvas, an ImageBitmap or
	 * an <img>. Options:
	 * - mode: 'auto' (default: black-and-white, gray, RGB or RGBA, whichever holds the pixels), 'bilevel', 'gray',
	 *   'rgb' or 'rgba'. Bilevel and gray flatten alpha onto white; bilevel cuts at `threshold` (default 128).
	 * - compression: 'auto' (default: 'ccitt-g4' for bilevel, else 'lzw'), 'none', 'ccitt-g4', 'lzw', 'deflate',
	 *   'zstd', 'packbits' or 'jpeg' (lossy, `quality` 1-100, default 90; gray or RGB).
	 * - predictor: horizontal predictor for LZW, Deflate and ZSTD (default true).
	 * - tileSize: write tiles of this size (a multiple of 16, or `{ width, height }`) instead of strips.
	 * - dpi: resolution to record (e.g. 200 or 300 for scans); left out by default.
	 * - tags: extra tags, `{ ImageDescription: 'scan', Software: 'app', 33432: '(c) me', Make: { type: 'ascii',
	 *   value: 'X' } }`. Tags that describe the pixel layout are written by the encoder and refused here.
	 */
	addImage(image, { mode = 'auto', compression = 'auto', threshold = 128, dpi = 0, quality = 90, predictor = true, tileSize, tags } = {}) {
		if (!(mode in MODES)) throw new TiffError(`unknown mode '${mode}'`);
		const code = compressionCode(compression);
		const { width, height, data } = pixelsOf(image);
		const rgba = data instanceof Uint8Array ? data : new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
		const blob = serializeTags(tags);
		call(() => this._wasm().addRgba(rgba, width, height, MODES[mode], code, threshold, dpi, quality, ...tileArgs(tileSize), predictor, blob));
		return this;
	}

	/**
	 * Encodes samples as they are (no conversion to 8-bit): 16-bit, 32-bit, float, signed, palette, CMYK... `raster`:
	 * `{ width, height, data, samplesPerPixel?, photometric?, bitsPerSample?, palette?, alpha? }` with chunky data in a
	 * typed array (one element per sample; its type gives the sample format). Options as addImage (mode and
	 * threshold do not apply).
	 * - photometric: 'min-is-black' (default for 1-2 samples), 'rgb' (default for 3-4), 'min-is-white', 'palette'
	 *   (`palette`: 8-bit RGB triplets or the 16-bit ColorMap) or 'separated' (CMYK).
	 * - bitsPerSample: for Uint8Array data, 1, 2, 4 or 8 (default 8), each sample in its own byte.
	 * - alpha: what the samples after the colour channels are: 'straight' (default), 'premultiplied' or 'none'.
	 */
	addRaster(raster, { compression = 'auto', dpi = 0, quality = 90, predictor = true, tileSize, tags } = {}) {
		const { width, height, data } = raster;
		const [format, elementBits] = sampleTypeOf(data);
		const bits = raster.bitsPerSample ?? elementBits;
		if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) throw new TiffError('raster: width and height must be positive integers');
		const spp = raster.samplesPerPixel ?? data.length / (width * height);
		if (!Number.isInteger(spp) || spp < 1 || spp * width * height !== data.length) throw new TiffError('raster: data length must be width * height * samplesPerPixel');
		const photometricName = raster.photometric ?? (raster.palette ? 'palette' : spp >= 3 ? 'rgb' : 'min-is-black');
		const photometric = PHOTOMETRICS[photometricName];
		if (photometric === undefined) throw new TiffError(`unknown photometric '${photometricName}'`);
		const colors = photometric === 2 ? 3 : photometric === 5 ? 4 : 1;
		const extraCode = { straight: 2, premultiplied: 1, none: 0 }[raster.alpha ?? 'straight'];
		if (extraCode === undefined) throw new TiffError(`unknown alpha '${raster.alpha}'`);
		const extra = Uint16Array.from({ length: Math.max(0, spp - colors) }, (_, i) => (i === 0 ? extraCode : 0));
		const colormap = photometric === 3 ? colorMapOf(raster.palette, bits) : undefined;
		if (photometric === 3 && !colormap) throw new TiffError('palette rasters need a palette');
		const blob = serializeTags(tags);
		const code = compressionCode(compression);
		call(() => this._wasm().addRaster(leBytes(data), width, height, spp, bits, format, photometric, colormap, extra, code, dpi, quality, ...tileArgs(tileSize), predictor, blob));
		return this;
	}

	/** The TIFF file. The writer is empty afterwards and can build another file. */
	finish() {
		return call(() => this._wasm().finish());
	}

	/** The TIFF file as a Blob (image/tiff). */
	toBlob() {
		return new Blob([this.finish()], { type: 'image/tiff' });
	}

	/** Frees the writer. */
	close() {
		this._encoder?.free();
		this._encoder = null;
	}

	[Symbol.dispose]() {
		this.close();
	}

	_wasm() {
		if (!this._encoder) throw new TiffError('the TIFF writer is closed');
		return this._encoder;
	}
}

function withWriter(build, options) {
	const writer = new TiffWriter(options);
	try {
		build(writer);
		return writer.finish();
	} finally {
		writer.close();
	}
}

/** Merges TIFF files into one, pages in order and untouched. Items: bytes, or `{ data, pages }` to pick pages. */
export function mergeTiffs(sources) {
	return withWriter(writer => {
		for (const source of sources) {
			if (source && !ArrayBuffer.isView(source) && !(source instanceof ArrayBuffer) && 'data' in source) writer.addPages(source.data, source.pages);
			else writer.addPages(source);
		}
	});
}

/** A new TIFF with only the given pages (0 based, in the given order), untouched. */
export function extractPages(data, pages) {
	return withWriter(writer => writer.addPages(data, pages));
}

/** One single-page TIFF per page, untouched. */
export function splitTiff(data) {
	const count = countPages(data);
	return Array.from({ length: count }, (_, i) => extractPages(data, [i]));
}

/** Encodes one image or a list of images as a (multi-page) TIFF. Options as TiffWriter.addImage, plus bigtiff. */
export function encodeTiff(images, options = {}) {
	const list = Array.isArray(images) ? images : [images];
	return withWriter(writer => list.forEach(image => writer.addImage(image, options)), { bigtiff: options.bigtiff });
}
