import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { mkdtempInTestTmp } from '../test-tmp.mjs';
import test from 'node:test';
import { inspect, parseTree, profiles } from './check-sdk-features.mjs';

const root = 'ruviform';
const minimal = profiles[1];
const tree = entries => entries.filter(n => !n.includes('/')).map(name => {
  const flags = entries.filter(f => f.startsWith(name + '/')).map(f => f.split('/')[1]);
  return name + ' v0.1.0|' + flags.join(',');
}).join('\r\n');
const mock = (row, names) => inspect(row, '.', () => ({ status: 0, stdout: tree(names) }));

test('one invocation per row; defaults are not the same argv as no defaults', () => {
  assert.equal(profiles.length, 23);
  const calls = [];
  for (const row of profiles) {
    inspect(row, '.', (bin, argv) => {
      assert.equal(bin, 'cargo');
      assert.deepEqual(argv.slice(0, 12), ['tree', '--locked', '-p', row.root,
        '--edges', 'normal,build', '--prefix', 'none', '--format', '{p}|{f}', '--color', 'never']);
      calls.push(argv.slice(12));
      return { status: 0, stdout: tree(row.required) };
    });
  }
  assert.equal(calls.length, profiles.length);
  assert.deepEqual(calls[0], []);
  assert.deepEqual(calls[1], ['--no-default-features']);
  assert.deepEqual(calls[8], ['--no-default-features', '--features', 'ui']);
});

test('CRLF, build heading, spaces, prereleases and duplicate package names', () => {
  const stdout = 'ruviform v0.1.0 (/my sdk)|\r\n[build-dependencies]\r\nx v1.0.0-beta.1+metadata|a,b\r\nx v0.1.0|c (*)\r\n';
  const { names, flags } = parseTree(stdout, root);
  assert.deepEqual([...names], ['ruviform', 'x']);
  assert.deepEqual([...flags], ['x/a', 'x/b', 'x/c']);
});

test('empty input, unknown text, wrong first line and tool failures are not success', () => {
  for (const bad of ['', '[build-dependencies]', 'bad', 'bad v0.1.0|', 'ruviform v0.1.0',
    'ruviform v0.1.0|a,,b', 'ruviform v0.1.0|a|b', tree([root]) + '\n?']) {
    assert.throws(() => parseTree(bad, root));
  }
  for (const bad of [{ status: 1 }, { signal: 'SIGTERM', status: null }, { error: Error('missing') }]) {
    assert.throws(() => inspect(minimal, '.', () => ({ stdout: tree([root]), ...bad })));
  }
});

for (const [id, leak] of [[3, 'ruviform-plugin-host'], [8, 'ruviform-audio-test'],
  [7, 'ruviform-plugin-test-clap'], [4, 'ruviform-io-wav'], [9, 'ruviform'],
  [2, 'other'], [3, 'cpal'], [4, 'ruviform-test'], [7, 'ruviform-plugin-vst3']]) {
  const row = profiles[id];
  test(row.root + ':' + row.features + ' rejects ' + leak, () => {
    assert.throws(() => mock(row, [...row.required, leak]), new RegExp('(forbidden|unexpected) ' + leak));
  });
}

test('missing required names fail; the audio fixture may include the host', () => {
  assert.throws(() => mock(profiles[4], [root]), /missing ruviform-graph/);
  mock(profiles[7], [...profiles[7].required, 'ruviform-audio-plugin-bridge', 'ruviform-plugin-host']);
});

for (const optional of [false, true]) {
  test(optional ? 'real tree: disabled optional and enabled leak' : 'real tree: dev-only dependency', () => {
    const dir = mkdtempInTestTmp('sdk fixture ');
    try {
      writeFileSync(join(dir, 'Cargo.toml'), '[workspace]\nresolver="2"\nmembers=["ruviform","ruviform-test"]\n');
      for (const pkg of ['ruviform', 'ruviform-test']) {
        mkdirSync(join(dir, pkg, 'src'), { recursive: true });
        writeFileSync(join(dir, pkg, 'src/lib.rs'), '');
        let manifest = '[package]\nname="' + pkg + '"\nversion="0.1.0"\nedition="2021"\n';
        if (pkg === root) {
          manifest += optional
            ? '[dependencies]\nruviform-test={path="../ruviform-test",optional=true}\n[features]\nleak=["dep:ruviform-test"]\n'
            : '[dev-dependencies]\nruviform-test={path="../ruviform-test"}\n';
        }
        writeFileSync(join(dir, pkg, 'Cargo.toml'), manifest);
      }
      execFileSync('cargo', ['generate-lockfile', '--offline'], { cwd: dir });
      assert.deepEqual([...inspect(minimal, dir)], [root]);
      if (optional) {
        assert.throws(() => inspect({ ...minimal, features: 'leak' }, dir), /forbidden ruviform-test/);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}

for (const [feature, leak] of [
  ['audio-analysis', 'ruviform-audio'], ['media-reader', 'ruviform-io-symphonia'],
  ['media-reader', 'symphonia'], ['plugin-host', 'ruviform-plugin-vst3'],
  ['ui', 'gpui'], ['ui', 'gpui_platform'], ['ui', 'gpui_renderer_d3d11'], ['ui', 'gpui-macros'],
  ['visualization', 'ruviform-ui'], ['script', 'mlua'],
  ['audio-device-port', 'ruviform-audio-device'], ['midi-device-port', 'ruviform-midi-device'],
  ['codec-symphonia', 'symphonia/isomp4'], ['codec-mp4', 'ruviform-io-symphonia/aac'],
  ['codec-mp4', 'symphonia-codec-aac'], ['codec-aac', 'opusic-sys'],
  ['codec-opus', 'symphonia-format-isomp4'], ['gpui', 'ruviform-ui-test'], ['gpui', 'gpui/test-support'],
]) {
  test(feature + ' rejects ' + leak, () => {
    const row = profiles.find(p => p.root !== 'ruviform-test' && p.features === feature);
    assert.throws(() => mock(row, [...row.required, leak]), new RegExp('forbidden ' + leak));
  });
}

test('require demux, decoder and owner flags separately', () => {
  for (const [feature, missing] of [['codec-mp4', 'symphonia-format-isomp4'],
    ['codec-aac', 'ruviform-io-symphonia/mp4'], ['codec-aac', 'symphonia-codec-aac'],
    ['codec-opus', 'opusic-sys'], ['gpui', 'ruviform-ui-gpui/gpui'],
    ['gpui', 'gpui_platform'], ['gpui', 'gpui_platform/native-child-windows']]) {
    const row = profiles.find(p => p.features === feature);
    assert.throws(() => mock(row, row.required.filter(n => n !== missing)), new RegExp('missing ' + missing));
  }
});

test('real tree: unification adds a forbidden feature without adding another package', () => {
  const cwd = mkdtempInTestTmp('sdk flag fixture ');
  try {
    mkdirSync(join(cwd, 'src'));
    writeFileSync(join(cwd, 'src/lib.rs'), '');
    writeFileSync(join(cwd, 'Cargo.toml'), [
      '[package]', 'name="fixture"', 'version="0.1.0"', 'edition="2021"',
      '[workspace]',
      '[features]', 'neutral=[]', 'leak=["neutral","test-support"]', 'test-support=[]',
    ].join('\n'));
    execFileSync('cargo', ['generate-lockfile', '--offline'], { cwd });
    const row = {
      root: 'fixture', features: 'neutral', required: ['fixture', 'fixture/neutral'],
      forbidden: ['fixture/test-support'],
    };
    assert.deepEqual([...inspect(row, cwd)], ['fixture']);
    assert.throws(() => inspect({ ...row, features: 'leak' }, cwd), /forbidden fixture\/test-support/);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});
