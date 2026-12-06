// Decodes TIFF pages off the main thread and hands them back as transferable ImageBitmaps.
import init, { openTiff, readTiffInfo, mergeTiffs, extractPages, splitTiff, encodeTiff } from '../js/index.js';

const ready = init();
const files = new Map(); // id -> bytes

self.onmessage = async ({ data: message }) => {
	await ready;
	const { id, type } = message;
	try {
		if (type === 'open') {
			files.set(message.fileId, new Uint8Array(message.bytes));
			const started = performance.now();
			const info = readTiffInfo(files.get(message.fileId)).map(({ tags, ...rest }) => ({ ...rest, tags: tags.toJSON() }));
			self.postMessage({ id, info, ms: performance.now() - started });
		} else if (type === 'decode') {
			const reader = openTiff(files.get(message.fileId));
			try {
				const started = performance.now();
				const page = reader.page(message.page);
				const image = page.decode();
				const decodeMs = performance.now() - started;
				const bitmap = await createImageBitmap(new ImageData(image.data, image.width, image.height));
				self.postMessage({ id, bitmap, width: image.width, height: image.height, decodeMs }, [bitmap]);
			} finally {
				reader.close();
			}
		} else if (type === 'merge') {
			const out = mergeTiffs(message.fileIds.map(fileId => files.get(fileId)));
			self.postMessage({ id, bytes: out.buffer }, [out.buffer]);
		} else if (type === 'extract') {
			const out = extractPages(files.get(message.fileId), message.pages);
			self.postMessage({ id, bytes: out.buffer }, [out.buffer]);
		} else if (type === 'split') {
			const parts = splitTiff(files.get(message.fileId));
			self.postMessage({ id, parts: parts.map(p => p.buffer) }, parts.map(p => p.buffer));
		} else if (type === 'encode') {
			const started = performance.now();
			const out = encodeTiff(message.image, message.options);
			self.postMessage({ id, bytes: out.buffer, ms: performance.now() - started }, [out.buffer]);
		}
	} catch (error) {
		self.postMessage({ id, error: error.message });
	}
};
