import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const sdk = 'ruviform';
const testing = 'ruviform-test';
const rf = names => names.map(name => 'ruviform-' + name);
const baseBans = ['gpui', 'gpui_*', 'gpui-*', 'wry', 'cpal', 'alsa', 'alsa-sys', 'clap-sys', 'vst3', 'mlua', 'mlua-sys', 'luau0-src', ...rf([
  'script-luau', 'plugin-vst3', 'plugin-clap', 'ui-gpui', 'ui-webview',
])];
const pluginFixtures = rf(['plugin-dock-test', 'plugin-test-*']);
const testOnly = rf(['test', 'audio-test', 'ui-test']);
const productBans = [...testOnly, ...rf(['ui-theme', 'audio-device', 'midi-device', 'io-wav'])];

function profile(root, features, required = [], forbidden = [], exact = false) {
  return {
    root, features, exact, required: [root, ...rf(required)],
    forbidden: [...baseBans, ...pluginFixtures, ...(root === sdk ? productBans : [sdk]), ...rf(forbidden),
      ...(root === sdk && features !== 'ui' ? ['ruviform-ui'] : []),
      ...(root === sdk && features === 'media-reader' ? ['symphonia*', 'opus', 'opusic-sys'] : [])],
  };
}

// A package can be present with the wrong feature set. Check the owner flags
// as well as the separate MP4 demuxer, AAC decoder and native Opus closure.
function codecProfile(feature, ...selected) {
  const row = profile(sdk, feature, ['io-symphonia']);
  const additions = {
    mp4: ['ruviform-io-symphonia/mp4', 'symphonia/isomp4', 'symphonia-format-isomp4'],
    aac: ['ruviform-io-symphonia/aac', 'symphonia/aac', 'symphonia-codec-aac'],
    opus: ['ruviform-io-symphonia/opus-decode', 'opus', 'opusic-sys'],
  };
  row.required.push('symphonia');
  for (const [key, entries] of Object.entries(additions)) {
    (selected.includes(key) ? row.required : row.forbidden).push(...entries);
  }
  return row;
}

// null = Cargo defaults, '' = explicit no-default-features. Never combine rows.
export const profiles = [
  profile(sdk, null, [], [], true),
  profile(sdk, '', [], [], true),
  profile(sdk, 'numeric', ['numeric'], [], true),
  profile(sdk, 'audio-analysis,numeric,media-reader,codec-symphonia,codec-avi',
    ['audio-analysis', 'numeric', 'media-reader', 'io-symphonia', 'io-avi'],
    ['audio', 'graph', 'audio-plugin-bridge', 'plugin-*']),
  profile(sdk, 'audio-engine,music,plugin-host,media-reader,media-writer',
    ['audio', 'graph', 'plugin-host', 'media-reader', 'media-io']),
  profile(testing, null, [], [], true),
  profile(testing, '', [], [], true),
  profile(testing, 'audio', ['audio-test', 'audio-core'], ['ui-test']),
  profile(testing, 'ui', ['ui-test', 'ui'], ['audio-test', 'plugin-host']),
  profile(testing, 'audio,ui', ['audio-test', 'ui-test']),
  profile(sdk, 'audio-analysis', ['audio-analysis'], ['audio', 'graph', 'audio-plugin-bridge', 'plugin-*']),
  profile(sdk, 'media-reader', ['media-reader'], ['io-avi', 'io-symphonia']),
  profile(sdk, 'plugin-host', ['plugin-host'], ['plugin-ofx']),
  profile(sdk, 'ui', ['ui']),
  profile(sdk, 'visualization', ['viz']),
  profile(sdk, 'script', ['script']),
  profile(sdk, 'audio-device-port', ['audio-core'], ['audio', 'plugin-*']),
  profile(sdk, 'midi-device-port', ['audio-core'], ['audio', 'plugin-*']),
  codecProfile('codec-symphonia'),
  codecProfile('codec-mp4', 'mp4'),
  codecProfile('codec-aac', 'mp4', 'aac'),
  codecProfile('codec-opus', 'opus'),
  {
    root: 'ruviform-ui-gpui', features: 'gpui',
    required: ['ruviform-ui-gpui', 'ruviform-ui-gpui/gpui', 'ruviform-ui', 'ruviform-ui-theme',
      'gpui', 'gpui_platform', 'gpui_platform/native-child-windows'],
    forbidden: [...testOnly, ...pluginFixtures, 'gpui/test-support', 'ruviform-ui-gpui/gpui-test',
      'ruviform-ui-gpui/real-scenario', 'ruviform-ui-gpui/uitest'],
  },
];

export function parseTree(stdout, root) {
  const names = new Set();
  const flags = new Set();
  for (const raw of stdout.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line === '[build-dependencies]') continue;
    const match = /^([\w-]+) v\d+\.\d+\.\d+(?:-[\w.-]+)?(?:\+[\w.-]+)?(?:\s+\(.*\))?\|([^\s|]*)(?: \(\*\))?$/.exec(line);
    if (!match) throw new Error('malformed line: ' + line);
    if (!names.size && match[1] !== root) throw new Error('wrong root: ' + match[1]);
    names.add(match[1]);
    if (match[2]) {
      for (const flag of match[2].split(',')) {
        if (!flag) throw new Error('malformed features: ' + line);
        flags.add(match[1] + '/' + flag);
      }
    }
  }
  if (!names.size) throw new Error('empty cargo tree');
  return { names, flags };
}

export function inspect(row, cwd, run = spawnSync) {
  const { root, features, exact, required, forbidden } = row;
  const argv = ['tree', '--locked', '-p', root, '--edges', 'normal,build',
    '--prefix', 'none', '--format', '{p}|{f}', '--color', 'never'];
  if (features !== null) argv.push('--no-default-features');
  if (features) argv.push('--features', features);
  const result = run('cargo', argv, { cwd, encoding: 'utf8' });
  if (result.error) throw result.error;
  if (result.status !== 0 || result.signal) {
    throw new Error('cargo tree failed (' + (result.signal ?? result.status) + '): ' + result.stderr);
  }
  const { names, flags } = parseTree(result.stdout, root);
  const errors = required.filter(name => !names.has(name) && !flags.has(name)).map(name => 'missing ' + name);
  for (const flag of flags) {
    if (forbidden.includes(flag)) errors.push('forbidden ' + flag);
  }
  for (const name of names) {
    const banned = forbidden.some(rule => rule.endsWith('*') ? name.startsWith(rule.slice(0, -1)) : name === rule);
    if (banned) errors.push('forbidden ' + name);
    else if (exact && !required.includes(name)) errors.push('unexpected ' + name);
  }
  if (errors.length) throw new Error(errors.sort().join('; '));
  return names;
}

if (import.meta.main) {
  const root = fileURLToPath(new URL('../../', import.meta.url));
  let passed = 0;
  for (const row of profiles) {
    const name = row.root + ':' + (row.features === null ? 'default' : row.features || 'no-default');
    try {
      const names = inspect(row, root);
      console.log('PASS', name, names.size, 'packages');
      passed++;
    } catch (err) {
      console.error('FAIL', name, err.message);
    }
  }
  console.log('SDK profiles: ' + passed + '/' + profiles.length);
  if (passed !== profiles.length) process.exitCode = 1;
}
