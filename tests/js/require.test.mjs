// tiff-wasm ships ES modules only; Node 20.19+ / 22.12+ load them from require(). This checks that CommonJS code can
// require the package and its lite build by name, through package.json `exports`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

test('require() from CommonJS loads the full and lite builds', () => {
	const script = fileURLToPath(new URL('./fixtures/require.cjs', import.meta.url));
	const out = JSON.parse(execFileSync(process.execPath, ['--no-warnings', script], { encoding: 'utf8' }));
	const expected = [255, 0, 0, 255, 0, 0, 255, 255];
	for (const name of ['full', 'lite']) {
		assert.equal(out[name].pageCount, 1, name);
		assert.deepEqual(out[name].pixels, expected, name);
	}
});
