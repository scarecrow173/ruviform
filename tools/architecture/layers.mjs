import { readFileSync } from 'node:fs';
import { cli, edgeKey, loadWorkspace, Violation } from './workspace.mjs';

export const rules = JSON.parse(readFileSync(new URL('./layers.json', import.meta.url), 'utf8'));
const product = 'ruviform';
const testing = 'ruviform-test';
const graph = 'ruviform-graph';
const plugin = n => n.startsWith('ruviform-plugin-');
const ui = n => n === 'ruviform-ui' || n.startsWith('ruviform-ui-');
const engine = n => n === 'ruviform-audio' || n === 'ruviform-video';

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function validateEdge(e) {
  assert(typeof e.from === 'string' && typeof e.to === 'string'
    && ['normal', 'build', 'dev'].includes(e.kind) && typeof e.optional === 'boolean'
    && [e.target, e.rename].every(v => v === null || (typeof v === 'string' && v.trim())),
  'invalid declaration: ' + edgeKey(e));
}

// BFS with sorted neighbors: shortest paths and a stable tie-breaker.
// Do not seed the origin: a path back to itself must traverse a real edge.
function pathsFrom(from, neighbors) {
  const paths = new Map();
  const queue = [[from]];
  for (const path of queue) {
    for (const to of neighbors.get(path.at(-1))) {
      if (paths.has(to)) continue;
      const next = [...path, to];
      paths.set(to, next);
      if (to !== from) queue.push(next);
    }
  }
  return paths;
}

export function audit({ rows, edges }, policy = rules) {
  const { allow, facades, exceptions } = policy;
  assert(policy.version === 1 && rows.length && Array.isArray(exceptions) && Array.isArray(edges),
    'invalid or empty workspace/policy');
  for (const level of Object.values(allow)) {
    assert(Array.isArray(level) && level.every(l => Object.hasOwn(allow, l)), 'invalid layer allowlist');
  }
  for (const name of [product, testing]) {
    assert(Array.isArray(facades[name]) && facades[name].every(n => /^ruviform-[\w-]+$/.test(n)),
      'invalid facade rules');
  }
  const byName = new Map(rows.map(p => [p.name, p]));
  assert(byName.size === rows.length, 'duplicate member');
  for (const p of rows) {
    assert(Object.hasOwn(allow, p.layer) && p.manifest && p.role, 'unclassified ' + p.name);
    if (p.name === product || p.name === testing) {
      assert(p.name === product ? p.role === 'production-facade' && p.layer === 'services'
        : p.role === 'test-facade' && p.layer === 'testing', 'incorrect facade role: ' + p.name);
    }
  }
  const pending = new Set();
  for (const e of exceptions) {
    validateEdge(e);
    assert(e.kind !== 'dev' && e.reason?.trim() && e.evidence?.trim() && !pending.has(edgeKey(e)),
      'duplicate or undocumented exception');
    pending.add(edgeKey(e));
  }
  const accepted = [];
  const errors = [];
  const dev = [];
  const names = [...byName.keys()].sort();
  const neighbors = new Map(names.map(n => [n, new Set()]));
  const location = n => byName.get(n).manifest;

  for (const e of edges) {
    validateEdge(e);
    const { from, to, kind } = e;
    assert(byName.has(from) && byName.has(to), 'unknown endpoint: ' + edgeKey(e));
    const key = edgeKey(e);
    const report = id => errors.push(id + ' ' + key + ' ' + location(from) + ' -> ' + location(to));
    if (to === product || to === testing) report('FACADE_IN');
    const facade = from === product || from === testing;
    if (facade && (kind !== 'normal' || !e.optional || !facades[from].includes(to))) report('FACADE_OUT');
    if (kind === 'dev') {
      dev.push(key);
      continue;
    }
    neighbors.get(from).add(to);
    if (from === graph && to !== 'ruviform-audio-core') report('GRAPH_DIRECT');
    if (!facade && !allow[byName.get(from).layer].includes(byName.get(to).layer)) {
      if (pending.delete(key)) accepted.push(key);
      else report('LAYER');
    }
  }

  for (const [n, targets] of neighbors) neighbors.set(n, [...targets].sort());
  const paths = new Map(names.map(n => [n, pathsFrom(n, neighbors)]));
  const reported = new Set();
  for (const from of names) {
    const reachable = paths.get(from);
    // Mutual reachability partitions the graph into strongly connected components.
    if (reachable.has(from) && !reported.has(from)) {
      const component = names.filter(n => reachable.has(n) && paths.get(n).has(from));
      for (const member of component) reported.add(member);
      errors.push('CYCLE 宣言上の循環 ' + reachable.get(from).join(' -> ') + ' SCC: '
        + component.map(location).join(', '));
    }
    if (!['library', 'legacy'].includes(byName.get(from).role) || from === 'ruviform-audio-plugin-bridge') continue;
    for (const [to, path] of reachable) {
      if ((engine(from) && (plugin(to) || ui(to)))
        || (from === 'ruviform-plugin-host' && to === 'ruviform-audio')
        || (plugin(from) && ui(to)) || (ui(from) && plugin(to))) {
        errors.push('FORBIDDEN_PATH ' + path.join(' -> ') + ' ' + location(from) + ' -> ' + location(to));
      }
    }
  }
  return { errors: errors.sort(), accepted: accepted.sort(), stale: [...pending].sort(), dev: dev.sort(),
    production: edges.length - dev.length };
}

if (import.meta.main) cli(() => {
  const result = audit(loadWorkspace());
  console.log('production declarations:', result.production, 'dev (reported separately):', result.dev.length);
  for (const key of result.accepted) console.log('EXCEPTION', key);
  for (const key of result.stale) console.warn('STALE_EXCEPTION remove:', key);
  if (result.errors.length) throw new Violation(result.errors.join('\n'));
});
