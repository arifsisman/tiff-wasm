// Demo page: all TIFF work runs in demo/worker.js; this file only shows results.
const worker = new Worker(new URL('./worker.js', import.meta.url), { type: 'module' });
let nextId = 0;
const pending = new Map();
worker.onmessage = ({ data }) => {
	const { resolve, reject } = pending.get(data.id);
	pending.delete(data.id);
	data.error ? reject(new Error(data.error)) : resolve(data);
};
const ask = (message, transfer = []) => new Promise((resolve, reject) => {
	const id = nextId++;
	pending.set(id, { resolve, reject });
	worker.postMessage({ ...message, id }, transfer);
});

const $ = id => document.getElementById(id);
const files = []; // { id, name, bytes (main-thread copy for tiff.js), info }
let current = { file: null, page: 0 };

function log(text) {
	$('log').textContent = `${text}\n${$('log').textContent}`.slice(0, 4000);
}

function download(bytes, name) {
	const url = URL.createObjectURL(new Blob([bytes], { type: 'image/tiff' }));
	const a = Object.assign(document.createElement('a'), { href: url, download: name });
	a.click();
	setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function addFile(name, buffer) {
	const id = `f${files.length}`;
	const copy = buffer.slice(0);
	try {
		const { info, ms } = await ask({ type: 'open', fileId: id, bytes: buffer }, [buffer]);
		files.push({ id, name, bytes: copy, info });
		log(`${name}: ${info.length} page(s), directories read in ${ms.toFixed(1)} ms`);
		renderFiles();
		await show(files.at(-1), 0);
	} catch (error) {
		log(`${name}: ${error.message}`);
	}
}

function renderFiles() {
	$('files').replaceChildren(...files.map(file => {
		const box = document.createElement('div');
		box.className = 'file';
		box.innerHTML = `<b>${file.name}</b> <span class="muted">${(file.bytes.byteLength / 1024).toFixed(0)} KB</span>`;
		const pages = document.createElement('div');
		pages.className = 'pages';
		file.info.forEach((page, index) => {
			const button = document.createElement('button');
			button.textContent = `${index + 1} · ${page.compression}`;
			button.className = current.file === file && current.page === index ? 'on' : '';
			button.onclick = () => show(file, index);
			pages.append(button);
		});
		box.append(pages);
		return box;
	}));
}

let tiffJs;
async function loadTiffJs() {
	if (tiffJs) return tiffJs;
	await new Promise((resolve, reject) => {
		const script = Object.assign(document.createElement('script'), { src: '../node_modules/tiff.js/tiff.min.js', onload: resolve, onerror: () => reject(new Error('tiff.js not found: run npm install')) });
		document.head.append(script);
	});
	return (tiffJs = globalThis.Tiff);
}

async function show(file, page) {
	current = { file, page };
	renderFiles();
	const result = await ask({ type: 'decode', fileId: file.id, page });
	const canvas = document.createElement('canvas');
	canvas.width = result.width;
	canvas.height = result.height;
	canvas.getContext('bitmaprenderer').transferFromImageBitmap(result.bitmap);
	$('view').replaceChildren(canvas);
	const times = [`<span>tiff-wasm (worker): <b>${result.decodeMs.toFixed(1)} ms</b></span>`];

	if ($('compare').checked) {
		try {
			const Tiff = await loadTiffJs();
			const started = performance.now();
			const tiff = new Tiff({ buffer: file.bytes });
			tiff.setDirectory(page);
			tiff.readRGBAImage();
			const ms = performance.now() - started;
			tiff.close();
			times.push(`<span>tiff.js (main thread): <b>${ms.toFixed(1)} ms</b></span>`);
		} catch (error) {
			times.push(`<span>tiff.js: ${error.message ?? error}</span>`);
		}
	}
	$('times').innerHTML = times.join(' · ') + ` · <span class="muted">${result.width} × ${result.height}</span>`;

	const { tags, ...info } = file.info[page];
	const rows = [...Object.entries(info), ...Object.entries(tags)].filter(([, v]) => v !== undefined);
	$('tags').replaceChildren(...rows.map(([key, value]) => {
		const tr = document.createElement('tr');
		const text = typeof value === 'object' ? JSON.stringify(value) : String(value);
		tr.innerHTML = '<td></td><td></td>';
		tr.cells[0].textContent = key;
		tr.cells[1].textContent = text.length > 300 ? `${text.slice(0, 300)}…` : text;
		return tr;
	}));
}

$('pick').onchange = async event => {
	for (const file of event.target.files) await addFile(file.name, await file.arrayBuffer());
	event.target.value = '';
};
const drop = $('drop');
drop.ondragover = event => {
	event.preventDefault();
	drop.classList.add('over');
};
drop.ondragleave = () => drop.classList.remove('over');
drop.ondrop = async event => {
	event.preventDefault();
	drop.classList.remove('over');
	for (const file of event.dataTransfer.files) await addFile(file.name, await file.arrayBuffer());
};
document.querySelectorAll('[data-sample]').forEach(button => {
	button.onclick = async () => {
		const response = await fetch(button.dataset.sample);
		if (!response.ok) return log(`${button.dataset.sample}: not found (run node bench/make-samples.mjs)`);
		await addFile(button.dataset.sample.split('/').pop(), await response.arrayBuffer());
	};
});

$('merge').onclick = async () => {
	if (files.length < 1) return log('add files first');
	const { bytes } = await ask({ type: 'merge', fileIds: files.map(f => f.id) });
	log(`merged ${files.length} file(s): ${(bytes.byteLength / 1024).toFixed(0)} KB`);
	await addFile('merged.tif', bytes.slice(0));
	download(bytes, 'merged.tif');
};
$('extract').onclick = async () => {
	if (!current.file) return;
	const { bytes } = await ask({ type: 'extract', fileId: current.file.id, pages: [current.page] });
	download(bytes, `page-${current.page + 1}.tif`);
	log(`page ${current.page + 1} extracted: ${(bytes.byteLength / 1024).toFixed(0)} KB`);
};
$('split').onclick = async () => {
	if (!current.file) return;
	const { parts } = await ask({ type: 'split', fileId: current.file.id });
	log(`split into ${parts.length} file(s): ${parts.map(p => (p.byteLength / 1024).toFixed(0) + ' KB').join(', ')}`);
};
$('encode').onclick = async () => {
	const canvas = $('view').querySelector('canvas');
	if (!canvas) return;
	// Draw the shown page into a 2d canvas to read its pixels (the view canvas is a bitmap renderer).
	const copy = new OffscreenCanvas(canvas.width, canvas.height);
	copy.getContext('2d').drawImage(canvas, 0, 0);
	const image = copy.getContext('2d').getImageData(0, 0, canvas.width, canvas.height);
	const { bytes, ms } = await ask({ type: 'encode', image, options: { mode: 'bilevel', compression: 'ccitt-g4', dpi: 300 } });
	log(`encoded as CCITT G4 in ${ms.toFixed(0)} ms: ${(bytes.byteLength / 1024).toFixed(0)} KB`);
	await addFile(`page-${current.page + 1}-g4.tif`, bytes.slice(0));
	download(bytes, `page-${current.page + 1}-g4.tif`);
};
