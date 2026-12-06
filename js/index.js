// tiff-wasm: TIFF decoding in Rust/WebAssembly with three faces:
//
// - `openTiff` / `TiffDocument`: page-by-page RGBA (ImageData-ready), the native API.
// - `Tiff`: a drop-in for tiff.js (`new Tiff({ buffer })`, countDirectory, setDirectory, width, height, getField,
//   readRGBAImage, toCanvas, toDataURL, close).
// - `decode`, `pageCount`, `isMultiPage`, `tagNames`, `TiffIfd`, `IFD`: a drop-in for image-js `tiff`.
//
// The WebAssembly module must be loaded once before decoding: `await init()` (fetches tiff_wasm_bg.wasm next to
// this package) or `initSync({ module })`. The `tiff-wasm/node` entry does that by itself.
// Every decoder owns its own copy of the file in WebAssembly memory and frees it on close()/free(); a forgotten
// one is freed when it is garbage collected. Nothing is shared between decoders and there is no file system.
import wasmInit, { initSync as wasmInitSync, TiffDecoder } from '../pkg/tiff_wasm.js';
import { IFD, TiffIfd, readDirectories, toBytes } from './ifd.js';
import * as exifTags from './tags/exif.js';
import * as gpsTags from './tags/gps.js';
import * as standardTags from './tags/standard.js';
import { TiffTag } from './tags/tiffjs.js';

let ready = false;
let loading;

/**
 * Loads the WebAssembly module (once). `input` is optional: a URL or path of tiff_wasm_bg.wasm, its bytes, a
 * Response or a compiled WebAssembly.Module. Without it the file next to this script is fetched.
 */
export async function init(input) {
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

/** Loads the WebAssembly module synchronously from its bytes or a compiled WebAssembly.Module. */
export function initSync(module) {
	if (ready) return;
	wasmInitSync({ module });
	ready = true;
}

/** True once init()/initSync() has loaded the module. */
export function isReady() {
	return ready;
}

function requireReady() {
	if (!ready) throw new Error('tiff-wasm is not initialised: call `await init()` (or `initSync`) first');
}

/** Creates a canvas in a page (HTMLCanvasElement) or a worker (OffscreenCanvas). */
function createCanvas(width, height) {
	if (typeof document !== 'undefined') {
		const canvas = document.createElement('canvas');
		canvas.width = width;
		canvas.height = height;
		return canvas;
	}
	if (typeof OffscreenCanvas !== 'undefined') return new OffscreenCanvas(width, height);
	throw new Error('no canvas available (neither document nor OffscreenCanvas)');
}

function toImageData(page) {
	if (typeof ImageData === 'undefined') throw new Error('ImageData is not available here; use decodePage()');
	return new ImageData(page.data, page.width, page.height);
}

function drawToCanvas(page) {
	const canvas = createCanvas(page.width, page.height);
	canvas.getContext('2d').putImageData(toImageData(page), 0, 0);
	return canvas;
}

async function canvasToBlob(canvas, type, quality) {
	if (canvas.convertToBlob) return canvas.convertToBlob({ type, quality });
	return new Promise((resolve, reject) => canvas.toBlob(blob => (blob ? resolve(blob) : reject(new Error('toBlob failed'))), type, quality));
}

// ---------------------------------------------------------------------------------------------------------------
// Native API

/**
 * An open TIFF file, decoded page by page. `data` is an ArrayBuffer, typed array, DataView or Buffer; it is copied,
 * so the caller may drop or reuse it. Call close() when done (or use `using` with Symbol.dispose).
 */
export class TiffDocument {
	constructor(data) {
		requireReady();
		this._decoder = new TiffDecoder(toBytes(data));
		this._bytes = toBytes(data);
		this._directories = undefined;
	}

	/** Number of pages. */
	get pageCount() {
		return this._open().pageCount;
	}

	/** Page size from its directory, without decoding (0 based index). */
	pageSize(index) {
		const decoder = this._open();
		return { width: decoder.pageWidth(index), height: decoder.pageHeight(index) };
	}

	/** Decodes a page to `{ width, height, data }`, `data` an RGBA Uint8ClampedArray ready for ImageData. */
	decodePage(index) {
		const decoder = this._open();
		const rgba = decoder.decodeRgba(index);
		return {
			width: decoder.pageWidth(index),
			height: decoder.pageHeight(index),
			data: new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength),
		};
	}

	/** Decodes a page to an ImageData (in a page or a worker). */
	toImageData(index) {
		return toImageData(this.decodePage(index));
	}

	/** Decodes a page onto a new canvas (HTMLCanvasElement in a page, OffscreenCanvas in a worker). */
	toCanvas(index) {
		return drawToCanvas(this.decodePage(index));
	}

	/** Decodes a page and encodes it (PNG by default) as a Blob. Works in a worker. */
	toBlob(index, type = 'image/png', quality) {
		return canvasToBlob(this.toCanvas(index), type, quality);
	}

	/** A page's samples as image-js `tiff` gives them (see `decode`). */
	decodeSamples(index) {
		return this._open().decodeSamples(index);
	}

	/** A page's directory (tags), as a TiffIfd without samples. */
	directory(index) {
		this._directories ??= readDirectories(this._bytes);
		return this._directories[index];
	}

	/** Frees the decoder and its copy of the file. */
	close() {
		this._decoder?.free();
		this._decoder = null;
		this._bytes = null;
		this._directories = undefined;
	}

	[Symbol.dispose]() {
		this.close();
	}

	_open() {
		if (!this._decoder) throw new Error('the TIFF document is closed');
		return this._decoder;
	}
}

/** Opens a TIFF file for page-by-page decoding. */
export function openTiff(data) {
	return new TiffDocument(data);
}

// ---------------------------------------------------------------------------------------------------------------
// tiff.js compatible API

class TiffException {
	constructor(message) {
		this.message = message;
		this.name = 'Tiff.Exception';
	}
}

/**
 * Drop-in for tiff.js's `Tiff`. Differences: the module must be initialised first (`await init()`), `initialize`
 * does nothing (memory grows per decoder and is freed on close), there is no `Tiff.Module` file system, and
 * `readRGBAImage`/`toCanvas` give straight (not premultiplied) alpha, which is what canvas expects.
 */
export class Tiff {
	constructor(params) {
		requireReady();
		this._bytes = toBytes(params.buffer);
		try {
			this._decoder = new TiffDecoder(this._bytes);
		} catch (error) {
			const exception = new TiffException('The function TIFFOpen returns NULL');
			exception.cause = error;
			throw exception;
		}
		this._current = 0;
		this._directories = undefined;
		// tiff.js wrote the file to its virtual file system under this name; there is none here.
		this._filename = '';
	}

	/** Accepted for compatibility; nothing to set up (no shared module, no TOTAL_MEMORY). */
	static initialize(_options) {}

	width() {
		return this._open().pageWidth(this._current);
	}

	height() {
		return this._open().pageHeight(this._current);
	}

	currentDirectory() {
		return this._current;
	}

	countDirectory() {
		return this._open().pageCount;
	}

	/** Selects a page (0 based). Returns 1, or 0 when there is no such page (as libtiff does). */
	setDirectory(index) {
		if (!Number.isInteger(index) || index < 0 || index >= this._open().pageCount) return 0;
		this._current = index;
		return 1;
	}

	/**
	 * A tag of the current page (Tiff.Tag.* or the tag number). Numeric tags give their (first) value, ASCII tags
	 * their text; a missing tag gives 0, as tiff.js does.
	 */
	getField(tag) {
		this._directories ??= readDirectories(this._bytes);
		const value = this._directories[this._current]?.fields.get(tag);
		if (value === undefined) return 0;
		if (typeof value === 'number' || typeof value === 'string') return value;
		return value.length ? value[0] : 0;
	}

	/** RGBA of the current page (top row first) as an ArrayBuffer. */
	readRGBAImage() {
		const rgba = this._open().decodeRgba(this._current);
		return rgba.byteOffset === 0 && rgba.byteLength === rgba.buffer.byteLength ? rgba.buffer : rgba.slice().buffer;
	}

	/** Current page on a new canvas: an HTMLCanvasElement in a page, an OffscreenCanvas in a worker. */
	toCanvas() {
		return drawToCanvas(this._page());
	}

	/** Current page as a data URL (PNG by default). Needs a DOM canvas; in a worker use toBlob(). */
	toDataURL(type, quality) {
		const canvas = this.toCanvas();
		if (!canvas.toDataURL) throw new Error('toDataURL needs a DOM canvas; in a worker use toBlob()');
		return canvas.toDataURL(type, quality);
	}

	/** Current page as an encoded Blob (PNG by default). Not in tiff.js; works in a worker. */
	toBlob(type = 'image/png', quality) {
		return canvasToBlob(this.toCanvas(), type, quality);
	}

	/** Current page as an ImageData. Not in tiff.js. */
	toImageData() {
		return toImageData(this._page());
	}

	/** Frees the decoder. */
	close() {
		this._decoder?.free();
		this._decoder = null;
		this._bytes = null;
		this._directories = undefined;
	}

	_page() {
		const decoder = this._open();
		const rgba = decoder.decodeRgba(this._current);
		return {
			width: decoder.pageWidth(this._current),
			height: decoder.pageHeight(this._current),
			data: new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength),
		};
	}

	_open() {
		if (!this._decoder) throw new TiffException('the TIFF file is closed');
		return this._decoder;
	}
}
Tiff.Tag = TiffTag;
Tiff.Exception = TiffException;
/** tiff.js exposed its Emscripten module here; kept (always null) for code that reads or swaps it. */
Tiff.Module = null;
Tiff.uniqueIdForFileName = 0;

// ---------------------------------------------------------------------------------------------------------------
// image-js `tiff` compatible API

/**
 * Decodes a TIFF the way image-js `tiff` does: one TiffIfd per page with its tags and, unless `ignoreImageData`,
 * its samples in `data`. `pages` limits it to some page indices.
 */
export function decode(data, options = {}) {
	const { pages, ignoreImageData = false } = options;
	if (pages) {
		for (const page of pages) {
			if (page < 0 || !Number.isInteger(page)) throw new RangeError(`Index ${page} is invalid. Must be a positive integer.`);
		}
	}
	const bytes = toBytes(data);
	const directories = readDirectories(bytes);
	if (pages) {
		const max = Math.max(...pages);
		if (max >= directories.length) {
			throw new RangeError(`Index ${max} is out of bounds. The stack only contains ${directories.length} images.`);
		}
	}
	const wanted = pages ? directories.filter((_, index) => pages.includes(index)) : directories;
	if (ignoreImageData) return wanted;

	requireReady();
	const decoder = new TiffDecoder(bytes);
	try {
		for (const ifd of wanted) ifd.data = decoder.decodeSamples(directories.indexOf(ifd));
	} finally {
		decoder.free();
	}
	return wanted;
}

/** Number of pages. Throws when the file has none. */
export function pageCount(data) {
	const count = readDirectories(toBytes(data)).length;
	if (count === 0) throw new Error('Unsupported ifdCount: 0');
	return count;
}

/** True when the file has more than one page. */
export function isMultiPage(data) {
	return readDirectories(toBytes(data), 2).length > 1;
}

/** Tag names by number, for the standard, EXIF and GPS directories. */
export const tagNames = {
	standard: standardTags.tagsById,
	exif: exifTags.tagsById,
	gps: gpsTags.tagsById,
};

export { IFD, TiffIfd, TiffDecoder };
export default init;
