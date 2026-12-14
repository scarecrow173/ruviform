import assert from 'node:assert/strict';
import { test } from 'node:test';
import { checkHost, matrix, runMatrix, verifyRow } from './sdk-ports.mjs';

const fake = names => [
  'running ' + names.length + ' tests',
  ...names.map(name => 'test ' + name + ' ... ok'),
  '',
  'test result: ok. ' + names.length + ' passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s',
].join('\r\n');

test('one row per independent or paired profile, with exact test identities', () => {
  assert.deepEqual(matrix.map(x => x.features), ['ui', 'visualization', 'script', 'script-luau',
    'codec-wav', 'audio-device', 'midi-device', 'plugin-clap', 'plugin-vst3',
    'ui,visualization,script', 'plugin-clap,plugin-vst3']);
  assert.deepEqual(matrix.map(x => x.tests.length), [2,2,2,3,2,2,2,2,2,4,4]);
  assert.ok(matrix.at(-1).tests.includes('no_registration_side_effects'));
  assert.ok(matrix[3].tests.includes('script_is_neutral'));
  for (const row of matrix) {
    assert.equal(verifyRow(row, fake([...row.tests].reverse())), row.tests.length);
    assert.throws(() => verifyRow(row, fake(['package_identity'])));
  }
});

test('reject noise, wrong test, repeated summary, skipped, filtered, zero and forged counts', () => {
  const row = matrix[0];
  const ok = fake(row.tests);
  for (const malformed of ['', fake([]), ok + '\n' + ok, fake(['package_identity','package_identity']),
    fake(['ui_is_unmounted','viz_is_independent']), ok.replace('0 ignored','1 ignored'),
    ok.replace('0 filtered','1 filtered'), ok.replace('2 passed','3 passed'),
    ok.replace('running 2','running 1'), ok.replace(' ... ok',' ... FAILED'), ok + '\nerror',
    ok.replace('0.00s', '...s'), ok.replace('0 failed', '1 failed'), ok.replace('0 measured','1 measured')]) {
    assert.throws(() => verifyRow(row, malformed));
  }
});

test('native Windows requested from Linux blocks before any row; cross targets do not count', () => {
  assert.throws(() => checkHost('linux', 'x86_64-unknown-linux-gnu', true), /Windows/);
  assert.throws(() => checkHost('linux', 'x86_64-pc-windows-msvc', false));
  assert.throws(() => checkHost('win32', 'x86_64-unknown-linux-gnu', true));
  assert.doesNotThrow(() => checkHost('win32', 'aarch64-pc-windows-msvc', true));
  assert.doesNotThrow(() => checkHost('darwin', 'aarch64-apple-darwin', false));
});

test('each profile receives exact check/lint/test argv, fail a broken row without hiding later results', () => {
  const calls = [];
  const reports = runMatrix('x86_64-unknown-linux-gnu', (cmd, argv) => {
    calls.push([cmd, ...argv]);
    const row = matrix.find(r => r.features === argv[5]);
    if (argv[1] === 'lint' && row === matrix[1]) throw Error('lint failed');
    if (argv[1] === 'test') return fake(row === matrix[2] ? [] : row.tests);
    return '';
  });
  assert.equal(reports.length, 11);
  assert.deepEqual(reports.map(r => r.passed), [2,null,null,3,2,2,2,2,2,4,4]);
  assert.equal(reports[1].stage, 'lint');
  assert.equal(reports[2].stage, 'test');
  assert.equal(calls.length, 32);
  assert.deepEqual(calls.slice(-3), ['check', 'lint', 'test'].map(task => ['mise', 'run', task,
    'ruviform', '--no-default-features', '--features', 'plugin-clap,plugin-vst3',
    '--target', 'x86_64-unknown-linux-gnu', ...(task === 'test' ? ['--test', 'feature_ports'] : [])]));
});
