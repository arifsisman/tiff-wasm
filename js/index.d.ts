// Typed arrays use TypeScript 5.7+ generics (Uint8Array<ArrayBuffer>).

/** Binary input: copied into WebAssembly memory where needed, never modified. */
export type BinaryInput = ArrayBuffer | SharedArrayBuffer | ArrayBufferView;

/** What `init()` accepts: the URL of tiff_wasm_bg.wasm, its bytes, a Response or a compiled module. */
export type WasmInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

/**
 * Loads the WebAssembly module once (later calls wait for the first). Without `input`, tiff_wasm_bg.wasm next to
 * this script is fetched. Not needed with the Node entry, which loads it synchronously.
 */
export default function init(input?: WasmInput | Promise<WasmInput>): Promise<void>;
export function init(input?: WasmInput | Promise<WasmInput>): Promise<void>;
/** Loads the WebAssembly module synchronously from its bytes or a compiled module. */
export function initSync(module: BufferSource | WebAssembly.Module): void;
/** True once the WebAssembly module is loaded. */
export function isReady(): boolean;

/** Thrown for unreadable or unsupported input, closed objects and wrong arguments. */
export class TiffError extends Error {
	name: 'TiffError';
}

/**
 * A tag value: a number for one value, a typed array (or a number array for rationals and 64-bit values) for
 * several, a string for ASCII (a string array when it holds several). Rationals are numbers.
 */
export type TagValue = number | string | string[] | number[] | Uint8Array | Int8Array | Uint16Array | Int16Array | Uint32Array | Int32Array | Float32Array | Float64Array;

/** The tags of a directory (a page, or its Exif / GPS directory). */
export class Tags implements Iterable<[number, TagValue]> {
	readonly kind: 'tiff' | 'exif' | 'gps';
	readonly fields: Map<number, TagValue>;
	readonly exif: Tags | undefined;
	readonly gps: Tags | undefined;
	/** Value by tag number or name ('ImageWidth', 'DateTimeOriginal', 'GPSLatitude'...). */
	get(tag: number | string): TagValue | undefined;
	has(tag: number | string): boolean;
	nameOf(tag: number): string | undefined;
	[Symbol.iterator](): Iterator<[number, TagValue]>;
	/** Tags by name (unknown ones by number), Exif and GPS nested. */
	toJSON(): Record<string, unknown>;
}

/** Tag numbers by name, per directory kind. */
export const TAG_IDS: { tiff: Record<string, number>; exif: Record<string, number>; gps: Record<string, number> };
/** Tag names by number, per directory kind. */
export const TAG_NAMES: { tiff: Record<number, string>; exif: Record<number, string>; gps: Record<number, string> };

export type Compression =
	| 'none' | 'ccitt-rle' | 'ccitt-g3' | 'ccitt-g4' | 'lzw' | 'ojpeg' | 'jpeg' | 'deflate' | 'packbits'
	| 'lerc' | 'lzma' | 'zstd' | 'webp' | 'jpegxl' | `unknown-${number}`;

export type Photometric =
	| 'min-is-white' | 'min-is-black' | 'rgb' | 'palette' | 'mask' | 'separated' | 'ycbcr' | 'cielab' | 'icclab'
	| 'itulab' | 'logl' | 'logluv' | `unknown-${number}`;

/** A page described from its directory (nothing decoded). */
export interface PageInfo {
	width: number;
	height: number;
	compression: Compression;
	compressionCode: number;
	/** Undefined when the tag is missing (fax pages are then read as min-is-white). */
	photometric: Photometric | undefined;
	photometricCode: number | undefined;
	bitsPerSample: number;
	samplesPerPixel: number;
	sampleFormat: 'uint' | 'int' | 'float' | 'unknown';
	alpha: 'none' | 'premultiplied' | 'straight';
	planar: boolean;
	tiled: boolean;
	/** TIFF Orientation, 1 (top-left) to 8. */
	orientation: number;
	fillOrder: number;
	predictor: number;
	resolution: { x: number; y: number; unit: 'inch' | 'cm' | 'none' } | undefined;
	pageNumber: { index: number; total: number } | undefined;
	subfileType: number;
	description: string | undefined;
	documentName: string | undefined;
	pageName: string | undefined;
	software: string | undefined;
	dateTime: string | undefined;
	artist: string | undefined;
	make: string | undefined;
	model: string | undefined;
	copyright: string | undefined;
}

/** 8-bit RGBA pixels, top row first, straight alpha; `new ImageData(data, width, height)` takes it as is. */
export interface RgbaImage {
	width: number;
	height: number;
	data: Uint8ClampedArray<ArrayBuffer>;
}

export type SampleArray =
	| Uint8Array<ArrayBuffer> | Uint16Array<ArrayBuffer> | Uint32Array<ArrayBuffer> | Int8Array<ArrayBuffer>
	| Int16Array<ArrayBuffer> | Int32Array<ArrayBuffer> | Float32Array<ArrayBuffer> | Float64Array<ArrayBuffer>;

/**
 * Samples for processing: chunky, one element per sample, stored row order (Orientation not applied).
 * 1, 2 and 4-bit samples get a byte each. Normalised: 0 is black (min-is-white is inverted), alpha is straight,
 * JPEG YCbCr is RGB. Palette pages give indices into `palette`.
 */
export interface Raster {
	width: number;
	height: number;
	samplesPerPixel: number;
	/** Bits per sample as stored in the file. */
	bitsPerSample: number;
	photometric: Photometric;
	data: SampleArray;
	/** Palette pages: 8-bit RGB triplets (3 bytes per entry). */
	palette: Uint8Array<ArrayBuffer> | undefined;
}

/** One page of an open TIFF. Size, info and tags need no decoding; every decode*()/to*() call decodes. */
export class TiffPage {
	readonly reader: TiffReader;
	/** 0 based. */
	readonly index: number;
	readonly width: number;
	readonly height: number;
	readonly tags: Tags;
	readonly info: PageInfo;
	/** RGBA rendering (as LibTIFF's RGBA interface renders it: fax, gray, palette, CMYK, 16-bit... all become RGBA). */
	decode(): RgbaImage;
	toImageData(): ImageData;
	/** Cheap to draw and transferable from a worker to the page. */
	toImageBitmap(): Promise<ImageBitmap>;
	/** OffscreenCanvas in a worker, HTMLCanvasElement in a page. */
	toCanvas(): HTMLCanvasElement | OffscreenCanvas;
	toBlob(type?: string, quality?: number): Promise<Blob>;
	/** Needs a DOM canvas; in a worker use toBlob(). */
	toDataURL(type?: string, quality?: number): string;
	readRaster(): Raster;
}

/** An open TIFF file. The bytes are copied; close() frees everything (also `using`). */
export class TiffReader implements Iterable<TiffPage> {
	constructor(data: BinaryInput);
	readonly pageCount: number;
	page(index: number): TiffPage;
	pages(): TiffPage[];
	[Symbol.iterator](): Iterator<TiffPage>;
	close(): void;
	[Symbol.dispose](): void;
}

export function openTiff(data: BinaryInput): TiffReader;
/** Decodes all pages, or the given 0 based indices, to RGBA. */
export function decodeTiff(data: BinaryInput, options?: { pages?: number[] }): RgbaImage[];
/** Info and tags of every page; no pixels decoded, no WebAssembly needed. */
export function readTiffInfo(data: BinaryInput): Array<PageInfo & { index: number; tags: Tags }>;
/** Number of pages; no WebAssembly needed. */
export function countPages(data: BinaryInput): number;

/** Anything with pixels: ImageData, `{ width, height, data }` (RGBA), a canvas, an ImageBitmap or an image. */
export type ImageInput =
	| { width: number; height: number; data: Uint8Array | Uint8ClampedArray }
	| ImageData
	| HTMLCanvasElement
	| OffscreenCanvas
	| ImageBitmap
	| HTMLImageElement;

export interface EncodeOptions {
	/** 'auto' (default) picks bilevel, gray, rgb or rgba, whichever holds the pixels exactly. */
	mode?: 'auto' | 'bilevel' | 'gray' | 'rgb' | 'rgba';
	/** 'auto' (default): 'ccitt-g4' for bilevel pages, 'lzw' otherwise. LZW and Deflate use the predictor. */
	compression?: 'auto' | 'none' | 'ccitt-g4' | 'lzw' | 'deflate' | 'packbits';
	/** Bilevel: luminance below this is black. Default 128. */
	threshold?: number;
	/** Resolution to record, e.g. 200 or 300 for scans. Left out by default. */
	dpi?: number;
}

/** Builds a multi-page TIFF from copied pages (lossless) and encoded images, in the order added. */
export class TiffWriter {
	constructor();
	readonly pageCount: number;
	/** Copies pages without re-encoding: all, or the given 0 based indices in that order (repeats allowed). */
	addPages(source: BinaryInput | TiffReader, pages?: number[]): this;
	addImage(image: ImageInput, options?: EncodeOptions): this;
	/** The file; the writer is empty afterwards. */
	finish(): Uint8Array<ArrayBuffer>;
	/** The file as an image/tiff Blob. */
	toBlob(): Blob;
	close(): void;
	[Symbol.dispose](): void;
}

/** Merges files (or picked pages of them) into one, pages untouched. */
export function mergeTiffs(sources: Array<BinaryInput | { data: BinaryInput; pages?: number[] }>): Uint8Array<ArrayBuffer>;
/** A new file with the given pages (in that order), untouched. */
export function extractPages(data: BinaryInput, pages: number[]): Uint8Array<ArrayBuffer>;
/** One single-page file per page, untouched. */
export function splitTiff(data: BinaryInput): Array<Uint8Array<ArrayBuffer>>;
/** Encodes one or more images as a (multi-page) TIFF. */
export function encodeTiff(images: ImageInput | ImageInput[], options?: EncodeOptions): Uint8Array<ArrayBuffer>;
