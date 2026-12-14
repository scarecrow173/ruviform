import assert from 'node:assert/strict';
import test from 'node:test';
import { audit, rules } from './layers.mjs';

const name = n => n === 'sdk' ? 'ruviform' : 'ruviform-' + n;
const row = (n, layer, role = 'library') => ({ name: name(n), layer, role,
  manifest: 'crates/' + name(n) + '/Cargo.toml' });
const rows = [
  row('rt', 'foundation'), row('math', 'foundation'), row('audio-core', 'domain'), row('graph', 'domain'),
  row('audio', 'processing'), row('video', 'processing'), row('plugin-host', 'services'),
  row('audio-plugin-bridge', 'services'), row('ui', 'services'), row('ui-gpui', 'adapters'),
  row('ui-webview', 'adapters', 'legacy'), row('ui-test', 'testing', 'test'),
  row('test', 'testing', 'test-facade'), row('sdk', 'services', 'production-facade'),
];
const edge = (a, b, attrs = {}) => ({ from: name(a), to: name(b), kind: 'normal',
  optional: false, target: null, rename: null, ...attrs });
const optional = { optional: true };
const go = (...edges) => audit({ rows, edges });
const ok = (...edges) => assert.deepEqual(go(...edges).errors, []);
const rejects = (expected, ...edges) => assert.match(go(...edges).errors.join('\n'), expected);

test('bridge joins both runtimes; dev is separate and cannot complete a production cycle', () => {
  const dev = edge('plugin-host', 'audio', { kind: 'dev' });
  ok(dev, edge('audio-plugin-bridge', 'audio'), edge('audio-plugin-bridge', 'plugin-host'));
  assert.equal(go(dev).dev.length, 1);
  rejects(/FORBIDDEN_PATH/, edge('plugin-host', 'audio'));
  rejects(/FORBIDDEN_PATH/, edge('audio', 'plugin-host', { kind: 'build' }));
  ok(edge('graph', 'audio-core'));
  rejects(/GRAPH_DIRECT/, edge('graph', 'rt'));
  rejects(/LAYER/, edge('rt', 'ui-gpui'));
  for (const [from, to] of [['ui', 'plugin-host'], ['ui-webview', 'plugin-host'],
    ['plugin-host', 'ui'], ['video', 'ui-gpui'], ['audio', 'ui']]) {
    rejects(/FORBIDDEN_PATH/, edge(from, to, { ...optional, target: 'cfg(windows)', rename: 'adapter' }));
  }
});

test('shortest forbidden path through a bridge is reported deterministically', () => {
  const edges = [edge('audio', 'audio-plugin-bridge'), edge('audio-plugin-bridge', 'plugin-host'),
    edge('audio', 'math'), edge('math', 'rt'), edge('rt', 'plugin-host')];
  rejects(/FORBIDDEN_PATH ruviform-audio -> ruviform-audio-plugin-bridge -> ruviform-plugin-host/, ...edges);
  assert.deepEqual(go(...edges), audit({ rows: rows.toReversed(), edges: edges.toReversed() }));
});

test('facades are optional leaves with independent allowlists, not mandatory members', () => {
  ok(edge('sdk', 'ui', optional), edge('test', 'ui-test', optional));
  const before = rows.filter(p => !p.role.endsWith('facade'));
  assert.deepEqual(audit({ rows: before, edges: [] }).errors, []);
  for (const from of ['test', 'sdk']) {
    for (const attrs of [{}, optional, { kind: 'dev' }, { kind: 'build' }, { target: 'cfg(windows)' }, { rename: 'alias' }]) {
      rejects(/FACADE_IN/, edge('ui', from, attrs));
    }
    rejects(/FACADE_OUT/, edge(from, 'audio-core'));
    rejects(/FACADE_OUT/, edge(from, 'audio-core', { kind: 'dev', ...optional }));
  }
  rejects(/FACADE_OUT/, edge('sdk', 'ui-gpui', optional));
  rejects(/FACADE_OUT/, edge('test', 'ui', optional));
  rejects(/FACADE_IN/, edge('sdk', 'test', optional));
});

test('exception is the exact optional tuple, never widened or generated', () => {
  const allowed = edge('ui-gpui', 'ui-test', optional);
  const dev = edge('ui-gpui', 'ui-test', { kind: 'dev' });
  ok(allowed, dev);
  assert.equal(go(allowed).accepted.length, 1);
  assert.equal(go(dev).stale.length, 1);
  for (const change of [{ optional: false }, { rename: 'alias' }, { target: 'cfg(unix)' }, { kind: 'build' }]) {
    rejects(/LAYER/, { ...allowed, ...change });
  }
  assert.match(audit({ rows, edges: [allowed] }, { ...rules, exceptions: [] }).errors[0], /LAYER/);
});

test('declared SCCs include optional, conditional and self edges but not dev', () => {
  const a = edge('math', 'rt', { ...optional, target: 'cfg(unix)' });
  const b = edge('rt', 'math', { kind: 'build', target: 'cfg(windows)' });
  rejects(/CYCLE 宣言上の循環 ruviform-math -> ruviform-rt -> ruviform-math/, a, b);
  assert.equal(go(a, b).errors.length, 1);
  rejects(/CYCLE/, edge('math', 'math'));
  ok(a, { ...b, kind: 'dev' });
});

test('invalid input is not equivalent to a clean workspace', () => {
  assert.throws(() => audit({ rows: [], edges: [] }));
  assert.throws(() => go(edge('a', 'rt')));
  assert.throws(() => go(edge('math', 'rt', { kind: 'unknown' })));
  assert.throws(() => go(edge('math', 'rt', { optional: null })));
  assert.throws(() => audit({ rows, edges: [] }, { ...rules, exceptions: [{ ...rules.exceptions[0], reason: '' }] }));
});
