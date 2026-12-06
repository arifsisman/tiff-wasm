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
	tileWidth: number | undefined;
	tileHeight: number | undefined;
	/** Number of SubIFD images (reduced resolutions, thumbnails...). */
	subImages: number;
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
	| Uint8Array<ArrayBuffer> | Uint16Array<ArrayBuffer> | Uint32Array<ArrayBuffer> | BigUint64Array<ArrayBuffer>
	| Int8Array<ArrayBuffer> | Int16Array<ArrayBuffer> | Int32Array<ArrayBuffer> | BigInt64Array<ArrayBuffer>
	| Float32Array<ArrayBuffer> | Float64Array<ArrayBuffer>;

/** A rectangle in pixels. */
export interface Region {
	x: number;
	y: number;
	width: number;
	height: number;
}

/**
 * How Orientation is handled: 'apply' (default) shows the page as it should be seen; 'libtiff' renders like
 * LibTIFF's RGBA interface and tiff.js (Orientation 5-8 flipped but not rotated); 'none' keeps the stored order.
 */
export type OrientationMode = 'apply' | 'libtiff' | 'none';

export interface DecodeOptions {
	/** Only this part, in displayed coordinates; only the strips/tiles it touches are decoded. */
	region?: Region;
	orientation?: OrientationMode;
}

/**
 * Samples for processing: chunky, one element per sample, stored row order (Orientation not applied).
 * Sub-byte samples get a byte each, 16/24-bit floats become Float32Array. Normalised: 0 is black (min-is-white is
 * inverted), alpha is straight, YCbCr is RGB. Palette pages give indices into `palette`.
 */
export interface Raster {
	width: number;
	height: number;
	samplesPerPixel: number;
	/** Bits per sample as stored in the file. */
	bitsPerSample: number;
	sampleFormat: 'uint' | 'int' | 'float' | 'unknown';
	photometric: Photometric;
	data: SampleArray;
	/** Palette pages: 8-bit RGB triplets (3 bytes per entry). */
	palette: Uint8Array<ArrayBuffer> | undefined;
}

/** One page of an open TIFF. Size, info and tags need no decoding; every decode*()/to*() call decodes. */
export class TiffPage {
	readonly reader: TiffReader;
	/** 0 based; -1 for a SubIFD image. */
	readonly index: number;
	/** Displayed width (the stored height for Orientation 5-8). */
	readonly width: number;
	/** Displayed height. */
	readonly height: number;
	readonly tags: Tags;
	/** From the directory: `info.width` / `info.height` are the stored size. */
	readonly info: PageInfo;
	/** SubIFD images (reduced resolutions, thumbnails...), in file order. */
	readonly subPages: TiffPage[];
	/** RGBA rendering: fax, gray, palette, CMYK, YCbCr, CIELab, LogLuv, 16-bit, float... all become RGBA. */
	decode(options?: DecodeOptions): RgbaImage;
	toImageData(options?: DecodeOptions): ImageData;
	/** Cheap to draw and transferable from a worker to the page. */
	toImageBitmap(options?: DecodeOptions): Promise<ImageBitmap>;
	/** OffscreenCanvas in a worker, HTMLCanvasElement in a page. */
	toCanvas(options?: DecodeOptions): HTMLCanvasElement | OffscreenCanvas;
	toBlob(type?: string, quality?: number, options?: DecodeOptions): Promise<Blob>;
	/** Needs a DOM canvas; in a worker use toBlob(). */
	toDataURL(type?: string, quality?: number, options?: DecodeOptions): string;
	/** `region` in stored coordinates. */
	readRaster(options?: { region?: Region }): Raster;
}

export interface OpenOptions {
	/** Largest decode in pixels (default 2^28): a guard against files that claim huge sizes. */
	maxPixels?: number;
}

/** An open TIFF file. The bytes are copied; close() frees everything (also `using`). */
export class TiffReader implements Iterable<TiffPage> {
	constructor(data: BinaryInput, options?: OpenOptions);
	readonly pageCount: number;
	page(index: number): TiffPage;
	pages(): TiffPage[];
	[Symbol.iterator](): Iterator<TiffPage>;
	close(): void;
	[Symbol.dispose](): void;
}

export function openTiff(data: BinaryInput, options?: OpenOptions): TiffReader;
/** Decodes all pages, or the given 0 based indices, to RGBA. */
export function decodeTiff(data: BinaryInput, options?: OpenOptions & { pages?: number[]; orientation?: OrientationMode }): RgbaImage[];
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

export type TagTypeName =
	| 'byte' | 'ascii' | 'short' | 'long' | 'rational' | 'sbyte' | 'undefined' | 'sshort' | 'slong' | 'srational'
	| 'float' | 'double' | 'long8' | 'slong8';

/**
 * Extra tags, keyed by name ('ImageDescription') or number. Values: a string (ASCII), numbers (SHORT, LONG, SLONG or
 * RATIONAL, whichever holds them), a typed array (its own type; Uint8Array is UNDEFINED), or `{ type, value }`.
 */
export type TagInput = Record<string, string | string[] | number | number[] | ArrayBufferView | { type: TagTypeName | number; value: string | string[] | number | number[] | bigint[] | ArrayBufferView }>;

export type CompressionName = 'none' | 'ccitt-g4' | 'lzw' | 'deflate' | 'zstd' | 'packbits' | 'jpeg';

interface CommonEncodeOptions {
	/** 'jpeg' is lossy (gray and RGB only). LZW, Deflate and ZSTD use the predictor by default. */
	compression?: 'auto' | CompressionName;
	/** JPEG quality, 1-100. Default 90. */
	quality?: number;
	/** Horizontal (or floating-point) predictor for LZW, Deflate and ZSTD. Default true. */
	predictor?: boolean;
	/** Write tiles of this size (multiples of 16) instead of strips. */
	tileSize?: number | { width: number; height: number };
	/** Resolution to record, e.g. 200 or 300 for scans. Left out by default. */
	dpi?: number;
	/** Extra tags; tags that describe the pixel layout are refused. */
	tags?: TagInput;
}

export interface EncodeOptions extends CommonEncodeOptions {
	/** 'auto' (default) picks bilevel, gray, rgb or rgba, whichever holds the pixels exactly. */
	mode?: 'auto' | 'bilevel' | 'gray' | 'rgb' | 'rgba';
	/** Bilevel: luminance below this is black. Default 128. */
	threshold?: number;
}

/** Samples to encode as they are: chunky, one typed-array element per sample (its type gives the format). */
export interface RasterInput {
	width: number;
	height: number;
	data: SampleArray | Uint8ClampedArray;
	/** Default: data.length / (width * height). */
	samplesPerPixel?: number;
	/** Default 'min-is-black' for 1-2 samples, 'rgb' for 3-4, 'palette' when a palette is given. */
	photometric?: 'min-is-black' | 'min-is-white' | 'rgb' | 'palette' | 'separated' | 'cmyk';
	/** Uint8Array data only: 1, 2, 4 or 8 (default), each sample in its own byte. */
	bitsPerSample?: number;
	/** Palette pages: 8-bit RGB triplets, or the 16-bit ColorMap planes as a Uint16Array. */
	palette?: Uint8Array | number[] | Uint16Array;
	/** The samples after the colour channels. Default 'straight'. */
	alpha?: 'straight' | 'premultiplied' | 'none';
}

/** Builds a multi-page TIFF from copied pages (lossless) and encoded images, in the order added. */
export class TiffWriter {
	/** `bigtiff`: write a BigTIFF (64-bit offsets). */
	constructor(options?: { bigtiff?: boolean });
	readonly pageCount: number;
	/** Copies pages without re-encoding (Exif, GPS and SubIFDs kept): all, or the given indices in that order. */
	addPages(source: BinaryInput | TiffReader, pages?: number[]): this;
	addImage(image: ImageInput, options?: EncodeOptions): this;
	/** 16-bit, 32-bit, float, signed, palette, CMYK... samples, written without conversion. */
	addRaster(raster: RasterInput, options?: CommonEncodeOptions): this;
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
export function encodeTiff(images: ImageInput | ImageInput[], options?: EncodeOptions & { bigtiff?: boolean }): Uint8Array<ArrayBuffer>;
