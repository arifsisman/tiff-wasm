// Type check of the public declarations: npx tsc -p tests/js/tsconfig.json
import init, { openTiff, TiffWriter, mergeTiffs, encodeTiff, readTiffInfo, TiffError, type RgbaImage } from '../../js/index.js';

await init();
const reader = openTiff(new Uint8Array());
for (const page of reader) {
	const image: RgbaImage = page.decode();
	const imageData: ImageData = new ImageData(image.data, image.width, image.height);
	console.log(page.info.compression, page.tags.get('ImageWidth'), imageData.width, page.readRaster().palette);
}
const file: Uint8Array = new TiffWriter()
	.addPages(reader, [0])
	.addImage({ width: 1, height: 1, data: new Uint8Array(4) }, { mode: 'bilevel', dpi: 200 })
	.finish();
mergeTiffs([file, { data: file, pages: [0] }]);
encodeTiff([], { compression: 'ccitt-g4' });
console.log(readTiffInfo(file)[0].resolution?.unit);
const error: TiffError = new TiffError('x');
console.log(error.name);

const opened = openTiff(file, { maxPixels: 1 << 24 });
const first = opened.page(0);
const part: RgbaImage = first.decode({ region: { x: 0, y: 0, width: 1, height: 1 }, orientation: 'libtiff' });
const subs = first.subPages.map(s => s.readRaster({ region: { x: 0, y: 0, width: 1, height: 1 } }).sampleFormat);
console.log(part.width, subs, first.info.tileWidth);
new TiffWriter({ bigtiff: true })
	.addRaster({ width: 1, height: 1, data: new Float32Array(3) }, { compression: 'zstd', tileSize: 16 })
	.addRaster({ width: 1, height: 1, data: new Uint8Array(1), palette: [0, 0, 0, 255, 255, 255], bitsPerSample: 1 })
	.addImage({ width: 1, height: 1, data: new Uint8Array(4) }, {
		compression: 'jpeg', quality: 80,
		tags: { ImageDescription: 'x', 65000: { type: 'double', value: [1, 2] }, XPosition: 1.5 },
	})
	.finish();
