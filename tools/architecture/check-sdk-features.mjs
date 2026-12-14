import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const sdk = 'ruviform';
const testing = 'ruviform-test';
const rf = names => names.map(name => 'ruviform-' + name);
const baseBans = ['gpui', 'wry', 'cpal', ...rf([
  'plugin-dock-test', 'plugin-test-*', 'plugin-vst3', 'plugin-clap', 'ui-gpui', 'ui-webview',
])];
const productBans = rf(['test', 'audio-test', 'ui-test', 'ui', 'ui-theme', 'audio-device', 'midi-device', 'io-wav']);

function profile(root, features, required = [], forbidden = [], exact = false) {
  return {
    root, features, exact, required: [root, ...rf(required)],
    forbidden: [...baseBans, ...(root === sdk ? productBans : [sdk]), ...rf(forbidden)],
  };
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
];

export function parseTree(stdout, root) {
  const names = new Set();
  for (const raw of stdout.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line === '[build-dependencies]') continue;
    const match = /^([\w-]+) v\d+\.\d+\.\d+(?:-[\w.-]+)?(?:\+[\w.-]+)?(?:\s+.*)?$/.exec(line);
    if (!match) throw new Error('malformed line: ' + line);
    if (!names.size && match[1] !== root) throw new Error('wrong root: ' + match[1]);
    names.add(match[1]);
  }
  if (!names.size) throw new Error('empty cargo tree');
  return names;
}

export function inspect(row, cwd, run = spawnSync) {
  const { root, features, exact, required, forbidden } = row;
  const argv = ['tree', '--locked', '-p', root, '--edges', 'normal,build',
    '--prefix', 'none', '--format', '{p}', '--color', 'never'];
  if (features !== null) argv.push('--no-default-features');
  if (features) argv.push('--features', features);
  const result = run('cargo', argv, { cwd, encoding: 'utf8' });
  if (result.error) throw result.error;
  if (result.status !== 0 || result.signal) {
    throw new Error('cargo tree failed (' + (result.signal ?? result.status) + '): ' + result.stderr);
  }
  const names = parseTree(result.stdout, root);
  const errors = required.filter(name => !names.has(name)).map(name => 'missing ' + name);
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
