import { execFileSync } from 'node:child_process';
import { readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = fileURLToPath(new URL('../../', import.meta.url));
const overview = 'docs/knowledge/architecture-overview.md';
const start = '<!-- rvf:workspace:start -->';
const end = '<!-- rvf:workspace:end -->';
const layers = ['foundation', 'domain', 'processing', 'io', 'services',
  'adapters', 'observability', 'testing', 'examples'];
const roles = ['library', 'production-facade', 'test-facade', 'test', 'example', 'experiment', 'legacy'];
const compare = (a, b) => a < b ? -1 : a > b ? 1 : 0;
const text = value => typeof value === 'string' && value.trim() !== '' && !/[\r\n]/.test(value);
const assert = (condition, message) => { if (!condition) throw new Error(message); };

export class Violation extends Error {}

function requireContent(condition, message) {
  if (!condition) throw new Violation(message);
}

function local(rootDir, abs) {
  const path = relative(rootDir, abs).split(sep).join('/');
  assert(path && !isAbsolute(path) && !path.split('/').includes('..'), 'path escapes repository');
  return path;
}

function file(rootDir, path) {
  assert(text(path) && !/[:\\?#]/.test(path) && !isAbsolute(path)
    && !path.split('/').some(s => ['', '.', '..'].includes(s)), 'invalid repository path: ' + path);
  const abs = resolve(rootDir, path);
  requireContent(statSync(abs, { throwIfNoEntry: false })?.isFile(), 'missing file: ' + path);
  assert(local(rootDir, realpathSync(abs)) === path, 'symlink in tracked path: ' + path);
  return abs;
}

function checkedSet(values, context) {
  const out = new Set(values);
  requireContent(out.size === values.length, 'duplicate ' + context);
  return out;
}

export const edgeKey = e => JSON.stringify([e.from, e.to, e.kind, e.optional, e.target, e.rename]);

// Only path dependencies that point to the actual member directory are internal.
export function inventory(data, rootDir) {
  const { packages, workspace_members: ids } = data;
  assert(Array.isArray(packages) && Array.isArray(ids) && ids.length, 'empty or malformed metadata');
  const packagesById = new Map(packages.map(p => [p.id, p]));
  assert(packagesById.size === packages.length && new Set(ids).size === ids.length, 'duplicate Cargo ID');
  const dirs = new Map();
  const members = ids.map(id => {
    const p = packagesById.get(id);
    assert(text(id) && p && text(p.name) && text(p.manifest_path) && isAbsolute(p.manifest_path)
      && Array.isArray(p.dependencies) && p.features && typeof p.features === 'object'
      && !Array.isArray(p.features), 'invalid member ID, manifest or metadata');
    const manifest = local(rootDir, resolve(p.manifest_path));
    assert(manifest.endsWith('/Cargo.toml'), 'invalid manifest: ' + manifest);
    const dir = dirname(resolve(p.manifest_path));
    assert(!dirs.has(dir), 'duplicate member directory');
    dirs.set(dir, p.name);
    return { name: p.name, manifest, features: Object.keys(p.features).sort(), dependencies: p.dependencies };
  }).sort((a, b) => compare(a.name, b.name));
  checkedSet(members.map(p => p.name), 'package name');
  const edges = [];
  for (const p of members) {
    for (const dep of p.dependencies) {
      const { kind, optional, target, rename } = dep;
      assert([null, 'normal', 'dev', 'build'].includes(kind) && typeof optional === 'boolean'
        && (target === null || text(target)) && (rename === null || text(rename)), 'invalid dependency: ' + p.name);
      if (dep.path == null) continue;
      assert(text(dep.path) && isAbsolute(dep.path), 'invalid dependency path');
      const to = dirs.get(resolve(dep.path));
      if (to) edges.push({ from: p.name, to, kind: kind ?? 'normal', optional, target, rename });
    }
    delete p.dependencies;
  }
  edges.sort((a, b) => compare(edgeKey(a), edgeKey(b)));
  return { members, edges };
}

function oneToOne(actual, expected, context) {
  const got = checkedSet(actual, context);
  const want = new Set(expected);
  for (const name of want) requireContent(got.has(name), 'missing ' + context + ': ' + name);
  for (const name of got) requireContent(want.has(name), 'unexpected ' + context + ': ' + name);
}

export function classify(rootDir, { members, edges }, catalog) {
  assert(catalog.version === 1 && Array.isArray(catalog.packages), 'invalid catalog');
  const byName = new Map(catalog.packages.map(p => [p.name, p]));
  oneToOne(catalog.packages.map(p => p.name), members.map(p => p.name), 'catalog package');
  const rows = members.map(({ name, manifest, features }) => {
    file(rootDir, manifest);
    const row = byName.get(name);
    const { layer, role, summary, source, entry, feature } = row;
    requireContent(layers.includes(layer) && roles.includes(role) && text(summary), 'invalid classification: ' + name);
    requireContent(feature === null || (text(feature) && features.includes(feature)), 'unknown feature: ' + name);
    requireContent(entry === null ? ['test', 'experiment', 'example'].includes(role)
      : text(entry) && /^[\w]+(?:::[\w]+)+$/.test(entry), 'invalid entry: ' + name);
    file(rootDir, source);
    requireContent(source.startsWith(manifest.slice(0, -'Cargo.toml'.length)), 'wrong source owner: ' + name);
    return { ...row, manifest };
  });
  return { rows, edges };
}

export function loadWorkspace(rootDir = root) {
  const data = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--no-deps', '--format-version', '1'],
    { cwd: rootDir, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 }));
  const catalog = JSON.parse(readFileSync(file(rootDir, 'tools/architecture/catalog.json'), 'utf8'));
  return classify(rootDir, inventory(data, rootDir), catalog);
}

const cell = text => text.replaceAll('|', '&#124;');
const code = value => value == null ? '—' : '`' + cell(value) + '`';

export function render({ rows, edges }) {
  const underCrates = rows.filter(r => r.manifest.startsWith('crates/')).length;
  const out = ['## ワークスペース索引', '',
    rows.length + ' members（crates/ 配下 ' + underCrates + '、その他 ' + (rows.length - underCrates) + '）。',
    '以下は内部 path 依存の宣言。? は optional、@ は target、as は別名。feature の実解決や実行順ではない。', ''];
  for (const layer of layers) {
    const group = rows.filter(r => r.layer === layer);
    if (!group.length) continue;
    out.push('### ' + layer + ' (' + group.length + ')', '',
      '| package | role | 責務 | 入口 / 成果物 | feature |',
      '| --- | --- | --- | --- | --- |');
    for (const p of group) {
      out.push('| [' + code(p.name) + '](../../' + p.manifest + ') | ' + p.role + ' | ' + cell(p.summary)
        + ' | [' + (p.entry ? code(p.entry) : 'source') + '](../../' + p.source + ') | ' + code(p.feature) + ' |');
    }
    out.push('');
  }
  const kinds = ['normal', 'build', 'dev'];
  const counts = kinds.map(k => k + ': ' + edges.filter(e => e.kind === k).length);
  out.push('### 内部宣言辺（' + counts.join(' / ') + '）', '',
    '| from | normal | build | dev |', '| --- | --- | --- | --- |');
  for (const { name } of rows) {
    const own = edges.filter(e => e.from === name);
    const cells = kinds.map(k => own.filter(e => e.kind === k).map(e =>
      code(e.to + (e.optional ? '?' : '') + (e.target ? ' @ ' + e.target : '')
        + (e.rename ? ' as ' + e.rename : ''))).join(', ') || '—');
    out.push('| ' + [code(name), ...cells].join(' | ') + ' |');
  }
  return out.join('\n');
}

export function checkIndex(rootDir, workspace, update = false) {
  const md = readFileSync(file(rootDir, 'crates/README.md'), 'utf8');
  const links = [...md.matchAll(/^\|\s*\[`([^`]+)`\]\(([^)]+)\)/gm)].map(([, name, target]) => {
    file(rootDir, 'crates/' + target);
    return name + ':' + target;
  });
  oneToOne(links, workspace.rows.filter(p => p.manifest.startsWith('crates/'))
    .map(p => p.name + ':' + p.manifest.slice('crates/'.length, -'Cargo.toml'.length) + 'README.md'), 'README link');

  const path = file(rootDir, overview);
  const original = readFileSync(path, 'utf8');
  const a = original.indexOf(start);
  const b = original.indexOf(end);
  assert(a >= 0 && b > a && a === original.lastIndexOf(start) && b === original.lastIndexOf(end)
    && (a === 0 || original[a - 1] === '\n') && original[a + start.length] === '\n'
    && original[b - 1] === '\n' && (!original[b + end.length] || original[b + end.length] === '\n'),
  'invalid workspace markers');
  const expected = original.slice(0, a + start.length) + '\n\n' + render(workspace)
    + '\n\n' + original.slice(b);
  if (expected === original) return false;
  requireContent(update, 'workspace index is stale: mise run update-workspace-index');
  writeFileSync(path, expected);
  return true;
}

export function cli(run) {
  try { run(); } catch (error) {
    console.error(error.message);
    process.exitCode = error instanceof Violation ? 1 : 2;
  }
}

if (import.meta.main) cli(() => {
  const args = process.argv.slice(2);
  assert(!args.length || (args.length === 1 && args[0] === '--update'), 'usage: workspace.mjs [--update]');
  const workspace = loadWorkspace();
  const changed = checkIndex(root, workspace, args[0] === '--update');
  console.log(changed ? 'updated:' : 'verified:', workspace.rows.length, 'members,', workspace.edges.length, 'declared edges');
});
