// Node.js entry: loads the WebAssembly module synchronously from disk, so the API is usable at once.
import { readFileSync } from 'node:fs';
import { initSync } from './index.js';

initSync(readFileSync(new URL('../pkg/tiff_wasm_bg.wasm', import.meta.url)));

export * from './index.js';
export { default } from './index.js';
