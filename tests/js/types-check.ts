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
