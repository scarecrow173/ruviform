// #1353: these are executable port contracts. Do not add them to the ten
// production/test dependency profiles, or take their union before running.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const ports = {
  ui: ['ui_is_unmounted'],
  visualization: ['viz_is_independent'],
  script: ['script_is_neutral'],
  'script-luau': ['script_is_neutral', 'luau_implements_ports'],
  'codec-wav': ['wav_is_mux_only'],
  'audio-device': ['audio_device_implements_port'],
  'midi-device': ['midi_device_implements_ports'],
  'plugin-clap': ['clap_types_are_original'],
  'plugin-vst3': ['vst3_types_are_original'],
};

export const matrix = [...Object.keys(ports), 'ui,visualization,script', 'plugin-clap,plugin-vst3']
  .map(features => {
    const tests = ['package_identity', ...features.split(',').flatMap(key => ports[key])];
    if (features === 'plugin-clap,plugin-vst3') tests.push('no_registration_side_effects');
    return { features, tests };
  });

export function verifyRow(row, output) {
  const lines = output.split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  const count = row.tests.length;
  assert.equal(lines.shift(), 'running ' + count + ' tests', 'missing or incorrect test count');
  const summary = lines.pop();
  assert.match(summary, /^test result: ok\. \d+ passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in \d+(?:\.\d+)?s$/);
  assert.equal(Number(summary.split(' ')[3]), count);
  assert.deepEqual(lines.sort(), row.tests.map(name => 'test ' + name + ' ... ok').sort(),
    'port test set incomplete or changed');
  return count;
}

export function checkHost(platform, host, requireWindows) {
  if (requireWindows && platform !== 'win32') throw Error('NotRun: Windows host required');
  const expected = { win32: '-windows-', linux: '-linux-', darwin: '-apple-darwin' }[platform];
  if (!expected || !host?.includes(expected)) throw Error('NotRun: host/OS mismatch');
}

export function runMatrix(host, run) {
  return matrix.map(row => {
    const flags = ['ruviform', '--no-default-features', '--features', row.features, '--target', host];
    let stage;
    try {
      for (stage of ['check', 'lint', 'test']) {
        const test = stage === 'test';
        const out = run('mise', ['run', stage, ...flags, ...(test ? ['--test', 'feature_ports'] : [])]);
        if (test) return { features: row.features, passed: verifyRow(row, out) };
      }
    } catch (error) {
      return { features: row.features, stage, passed: null, error: error.message };
    }
  });
}

function execute(cmd, args) {
  const result = spawnSync(cmd, args, {
    cwd: fileURLToPath(new URL('../../', import.meta.url)),
    stdio: ['ignore', 'pipe', 'inherit'],
    encoding: 'utf8',
    env: { ...process.env, CARGO_TERM_COLOR: 'never' },
  });
  if (result.error) throw result.error;
  if (result.signal || result.status !== 0) throw Error(cmd + ': ' + (result.signal ?? result.status));
  return result.stdout;
}

if (import.meta.main) {
  try {
    const options = process.argv.slice(2);
    if (options.length && (options.length !== 1 || options[0] !== '--windows')) {
      throw Error('usage: mise run test-sdk-ports [--windows]');
    }
    const host = /^host: (\S+)/m.exec(execute('rustc', ['-vV']))?.[1];
    checkHost(process.platform, host, options.length === 1);
    const rows = runMatrix(host, execute);
    console.log(JSON.stringify({ platform: process.platform, host, rows }, null, 2));
    if (rows.some(row => !row.passed)) process.exitCode = 1;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
