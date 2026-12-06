// Benchmark inputs shaped like scanned documents (A4). Written to bench/samples/ (not committed).
// Needs libtiff's tiffcp for the JPEG files.
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { encodeTiff } from '../js/node.js';

const out = new URL('./samples/', import.meta.url).pathname;
mkdirSync(out, { recursive: true });

let seed = 7;
const random = () => ((seed = (seed * 1103515245 + 12345) >>> 0) / 2 ** 32);

/** A text page: white paper, lines of black "words", a little speckle noise like a scanner gives. */
function textPage(width, height, gray = false) {
	const data = new Uint8ClampedArray(width * height * 4).fill(255);
	const lineHeight = Math.round(height / 70);
	const margin = Math.round(width / 12);
	for (let top = margin; top < height - margin; top += lineHeight * 1.6) {
		for (let x = margin; x < width - margin; ) {
			const w = Math.round(lineHeight * (1 + random() * 5));
			const ink = gray ? 20 + Math.floor(random() * 60) : 0;
			for (let y = top; y < top + lineHeight && y < height; y++) {
				for (let i = x; i < Math.min(x + w, width - margin); i++) {
					if ((i - x) % Math.round(lineHeight * 0.55) < 2) continue; // gaps between glyphs
					const p = (y * width + i) * 4;
					data[p] = data[p + 1] = data[p + 2] = ink;
				}
			}
			x += w + Math.round(lineHeight * 0.6);
		}
	}
	for (let n = 0; n < (width * height) / 40000; n++) {
		const p = Math.floor(random() * width * height) * 4;
		data[p] = data[p + 1] = data[p + 2] = gray ? 120 : 0;
	}
	return { width, height, data };
}

/** A colour page: text over a soft tinted background with a photo-like block. */
function colourPage(width, height) {
	const page = textPage(width, height, true);
	const d = page.data;
	for (let y = 0; y < height; y++) {
		for (let x = 0; x < width; x++) {
			const p = (y * width + x) * 4;
			if (d[p] === 255) {
				d[p] = 250 - (y * 20) / height;
				d[p + 1] = 245;
				d[p + 2] = 235 + (x * 15) / width;
			}
			if (x > width * 0.55 && x < width * 0.9 && y > height * 0.1 && y < height * 0.3) {
				d[p] = (Math.sin(x / 40) * 60 + 150) | 0;
				d[p + 1] = (Math.cos(y / 30) * 50 + 120) | 0;
				d[p + 2] = ((x + y) / 20) % 255 | 0;
			}
		}
	}
	return page;
}

const a4_300 = [2480, 3508];
const a4_200 = [1654, 2339];
const write = (name, bytes) => writeFileSync(out + name, bytes);

write('fax-g4-a4-300dpi-10p.tif', encodeTiff(Array.from({ length: 10 }, () => textPage(...a4_300)), { mode: 'bilevel', dpi: 300 }));
write('gray-lzw-a4-200dpi-3p.tif', encodeTiff(Array.from({ length: 3 }, () => textPage(...a4_200, true)), { mode: 'gray', dpi: 200 }));
write('color-lzw-a4-200dpi-2p.tif', encodeTiff(Array.from({ length: 2 }, () => colourPage(...a4_200)), { mode: 'rgb', dpi: 200 }));

// JPEG pages through LibTIFF (tiff-wasm does not encode JPEG).
const tmp = out + 'tmp.tif';
write('tmp.tif', encodeTiff(Array.from({ length: 3 }, () => textPage(...a4_200, true)), { mode: 'gray', compression: 'none', dpi: 200 }));
execFileSync('tiffcp', ['-c', 'jpeg:75', '-r', '16', tmp, out + 'gray-jpeg-a4-200dpi-3p.tif']);
write('tmp.tif', encodeTiff(Array.from({ length: 3 }, () => colourPage(...a4_200)), { mode: 'rgb', compression: 'none', dpi: 200 }));
execFileSync('tiffcp', ['-c', 'jpeg:75', '-r', '16', tmp, out + 'color-jpeg-a4-200dpi-3p.tif']);
rmSync(tmp);
console.log(execFileSync('ls', ['-la', out]).toString());
