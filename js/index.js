// tiff-wasm: read, write, merge and split TIFF files in browsers, Web Workers and Node, with a Rust/WebAssembly core.
//
// Load the WebAssembly module once with `await init()` (or `initSync`); the `tiff-wasm` Node entry does it by
// itself. Every reader and writer owns its memory: nothing is shared, there is no file system, and close() (or
// garbage collection) frees it.
import wasmInit, { initSync as wasmInitSync, TiffDecoder, TiffEncoder } from '../pkg/tiff_wasm.js';
import { TiffError, Tags, pageInfo, readDirectories, toBytes } from './directory.js';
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

/**
 * One page of an open TIFF. Size, `info` and `tags` come from the directory alone; the decode* / to* methods
 * decode the pixels (each call decodes again: keep the result if you need it twice).
 */
export class TiffPage {
	/** @param {TiffReader} reader */
	constructor(reader, index) {
		this.reader = reader;
		this.index = index;
		this._tags = undefined;
	}

	get width() {
		return call(() => this.reader._wasm().pageWidth(this.index));
	}

	get height() {
		return call(() => this.reader._wasm().pageHeight(this.index));
	}

	/** All tags of the page, with `exif` and `gps` when present. */
	get tags() {
		return (this._tags ??= this.reader._directories()[this.index] ?? new Tags('tiff'));
	}

	/** What the page is: compression, photometric, bits, resolution, orientation, page number, texts... */
	get info() {
		return pageInfo(this.tags);
	}

	/**
	 * Pixels as 8-bit RGBA, top row first, straight alpha: `{ width, height, data }` with a Uint8ClampedArray, ready
	 * for `new ImageData(data, width, height)`. Rendered like LibTIFF's RGBA interface: fax, gray, palette, CMYK,
	 * YCbCr and 16-bit pages become RGBA; Orientation 2-4 flips the image.
	 */
	decode() {
		const wasm = this.reader._wasm();
		const rgba = call(() => wasm.decodeRgba(this.index));
		return {
			width: wasm.pageWidth(this.index),
			height: wasm.pageHeight(this.index),
			data: new Uint8ClampedArray(rgba.buffer, rgba.byteOffset, rgba.byteLength),
		};
	}

	/** The page as an ImageData (page or worker). */
	toImageData() {
		return imageDataOf(this.decode());
	}

	/** The page as an ImageBitmap: cheap to draw, and transferable from a worker to the page. */
	toImageBitmap() {
		return createImageBitmap(this.toImageData());
	}

	/** The page on a new canvas: OffscreenCanvas in a worker, HTMLCanvasElement in a page. */
	toCanvas() {
		const image = this.decode();
		const canvas = createCanvas(image.width, image.height);
		canvas.getContext('2d').putImageData(imageDataOf(image), 0, 0);
		return canvas;
	}

	/** The page encoded by the browser (PNG by default) as a Blob. */
	toBlob(type = 'image/png', quality) {
		return canvasToBlob(this.toCanvas(), type, quality);
	}

	/** The page as a data URL (PNG by default). Needs a DOM canvas: in a worker, use toBlob(). */
	toDataURL(type = 'image/png', quality) {
		const canvas = this.toCanvas();
		if (!canvas.toDataURL) throw new TiffError('toDataURL needs a DOM canvas; in a worker use toBlob()');
		return canvas.toDataURL(type, quality);
	}

	/**
	 * The page's samples, for processing rather than display: chunky (interleaved), one array element per sample,
	 * rows in stored order (Orientation is not applied). `data` is a Uint8Array for 1 to 8 bits (1, 2 and 4-bit
	 * samples get a byte each), Uint16Array, Uint32Array, Int8/16/32Array, Float32Array or Float64Array.
	 * Normalised so that 0 is black (min-is-white pages are inverted), alpha is straight, and JPEG YCbCr is RGB.
	 * Palette pages give indices into `palette` (8-bit RGB triplets).
	 */
	readRaster() {
		const wasm = this.reader._wasm();
		const data = call(() => wasm.decodeSamples(this.index));
		const info = this.info;
		const palette = info.photometric === 'palette' ? paletteOf(this.tags.get(320), info.bitsPerSample) : undefined;
		let photometric = info.photometric;
		if (photometric === 'min-is-white' || (photometric === undefined && info.compression.startsWith('ccitt'))) photometric = 'min-is-black';
		if (photometric === 'ycbcr' && info.compression === 'jpeg') photometric = 'rgb';
		return {
			width: wasm.pageWidth(this.index),
			height: wasm.pageHeight(this.index),
			samplesPerPixel: data.length / (wasm.pageWidth(this.index) * wasm.pageHeight(this.index)),
			bitsPerSample: info.bitsPerSample,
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
 * Close it when done (or `using reader = openTiff(data)`).
 */
export class TiffReader {
	constructor(data) {
		requireReady();
		const bytes = toBytes(data);
		this._decoder = call(() => new TiffDecoder(bytes));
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

/** Opens a TIFF file for page-by-page reading. */
export function openTiff(data) {
	return new TiffReader(data);
}

/** Decodes pages (all, or the given indices) to RGBA images in one call. */
export function decodeTiff(data, { pages } = {}) {
	const reader = new TiffReader(data);
	try {
		const indices = pages ?? Array.from({ length: reader.pageCount }, (_, i) => i);
		return indices.map(i => reader.page(i).decode());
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
const COMPRESSIONS = { auto: 0, none: 1, 'ccitt-g4': 4, lzw: 5, deflate: 8, packbits: 32773 };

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

/**
 * Builds a multi-page TIFF from pages of other TIFFs (copied as they are: no decoding, no quality loss) and from
 * images (encoded). Pages come out in the order they are added.
 */
export class TiffWriter {
	constructor() {
		requireReady();
		this._encoder = new TiffEncoder();
	}

	/** Pages added so far. */
	get pageCount() {
		return this._wasm().pageCount;
	}

	/**
	 * Copies pages of a TIFF (bytes or an open TiffReader) without re-encoding: all of them, or the 0 based `pages`
	 * in the given order (repeats allowed). EXIF/GPS/SubIFD links are not carried over.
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
	 *   'packbits'. LZW and Deflate use the horizontal predictor.
	 * - dpi: resolution to record (e.g. 200 or 300 for scans); left out by default.
	 */
	addImage(image, { mode = 'auto', compression = 'auto', threshold = 128, dpi = 0 } = {}) {
		if (!(mode in MODES)) throw new TiffError(`unknown mode '${mode}'`);
		if (!(compression in COMPRESSIONS)) throw new TiffError(`unknown compression '${compression}'`);
		const { width, height, data } = pixelsOf(image);
		const rgba = data instanceof Uint8Array ? data : new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
		call(() => this._wasm().addRgba(rgba, width, height, MODES[mode], COMPRESSIONS[compression], threshold, dpi));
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

function withWriter(build) {
	const writer = new TiffWriter();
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

/** Encodes one image or a list of images as a (multi-page) TIFF. Options as TiffWriter.addImage. */
export function encodeTiff(images, options) {
	const list = Array.isArray(images) ? images : [images];
	return withWriter(writer => list.forEach(image => writer.addImage(image, options)));
}
