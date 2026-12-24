import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { test } from 'node:test';

const mise = readFileSync(new URL('../../../mise.toml', import.meta.url), 'utf8');
const lanes = [
  'test-midi-real-device',
  'test-midi-virtual-endpoint',
  'test-os-endpoint-wiring',
  'test-os-endpoint-midi-e2e',
  'test-audio-real-input',
  'test-audio-virtual-endpoint',
];

test('manual endpoint lanes expose per-test verdict output instead of treating libtest ok as Pass', () => {
  for (const lane of lanes) {
    const task = mise.split(`[tasks.${lane}]\n`)[1]?.split(/\n\[tasks\./)[0];
    assert.ok(task, lane);
    const commands = task.split('\n').filter((line) => line.startsWith('cargo test '));
    assert.equal(commands.length, 1, lane);
    assert.match(commands[0], /-- --ignored --test-threads=1 --nocapture$/, lane);
    assert.match(task, /libtest ok means harness returned; read verdict \/ evidence/, lane);
  }
});
