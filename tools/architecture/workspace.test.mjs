import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkIndex, classify, inventory, render, Violation } from './workspace.mjs';

const member = name => ({
  name, layer: 'foundation', role: 'library', summary: 'API ' + name,
  entry: name + '::Type', source: 'crates/' + name + '/src/lib.rs', feature: 'sample',
});
const readme = ['a', 'b'].map(n => '| [`' + n + '`](' + n + '/README.md) |').join('\n');

function fixture(t, reversed = false) {
  const dir = mkdtempSync(join(tmpdir(), 'workspace '));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = (...segments) => join(dir, ...segments);
  const guard = path('tools/architecture/workspace.sha256');
  const data = { packages: [], workspace_members: [] };
  const catalog = { version: 1, packages: [] };
  for (const n of reversed ? ['b', 'a'] : ['a', 'b']) {
    const id = 'opaque ID #' + n;
    const manifest = path('crates', n, 'Cargo.toml');
    mkdirSync(path('crates', n, 'src'), { recursive: true });
    for (const file of [manifest, path('crates', n, 'README.md'), path('crates', n, 'src/lib.rs')]) {
      writeFileSync(file, '');
    }
    const template = { name: 'b', kind: null, optional: false, target: null, rename: null };
    const local = { ...template, path: path('crates', 'b') };
    const edges = [template, { ...local, optional: true, rename: 'alias', target: 'cfg(windows)' },
      { ...local, kind: 'dev' }, { ...local, kind: 'build' }];
    data.workspace_members.push(id);
    data.packages.push({ id, name: n, manifest_path: manifest, features: { sample: [] },
      dependencies: n === 'b' ? [] : reversed ? edges.reverse() : edges });
    catalog.packages.push(member(n));
  }
  mkdirSync(path('tools/architecture'), { recursive: true });
  writeFileSync(path('crates/README.md'), readme);
  writeFileSync(guard, '0'.repeat(64) + '\n');
  return { dir, path, data, catalog, guard, read: () => readFileSync(guard, 'utf8'),
    load: () => classify(dir, inventory(data, dir), catalog) };
}

test('opaque IDs, rename, target/optional, separate kinds, no external name collisions', t => {
  const a = fixture(t), b = fixture(t, true);
  const actual = a.load();
  assert.deepEqual(actual, b.load());
  assert.equal(actual.edges.length, 3);
  assert.equal(render(actual), render(b.load()));
  assert.match(render(actual), /b\? @ cfg\(windows\) as alias/);
  assert.ok(!render(actual).includes(a.dir));
  assert.deepEqual(actual.edges.map(e => e.kind), ['build', 'dev', 'normal']);
});

test('only the index digest changes, stale checks do not write, updates are idempotent', t => {
  const f = fixture(t), before = f.read();
  assert.throws(() => checkIndex(f.dir, f.load()), Violation);
  assert.equal(f.read(), before);
  assert.equal(checkIndex(f.dir, f.load(), true), true);
  const changed = f.read();
  assert.equal(changed, createHash('sha256').update(render(f.load()) + '\n').digest('hex') + '\n');
  assert.equal(checkIndex(f.dir, f.load(), true), false);
  assert.equal(checkIndex(f.dir, f.load()), false);
  f.data.packages[0].dependencies.pop();
  assert.throws(() => checkIndex(f.dir, f.load()), Violation);
  assert.equal(f.read(), changed);
  assert.equal(checkIndex(f.dir, f.load(), true), true);
  assert.notEqual(f.read(), changed);
});

for (const [why, mutate, error] of [
  ['unknown ID', f => f.data.workspace_members.push('missing'), /invalid member/],
  ['duplicate ID', f => f.data.packages.push(f.data.packages[0]), /duplicate Cargo ID/],
  ['unknown kind', f => { f.data.packages[0].dependencies[1].kind = 'bad'; }, /invalid dependency/],
  ['duplicate row', f => f.catalog.packages.push(member('a')), Violation],
  ['missing row', f => f.catalog.packages.pop(), Violation],
  ['extra row', f => f.catalog.packages.push(member('x')), Violation],
  ['unknown feature', f => { f.catalog.packages[0].feature = 'other'; }, Violation],
  ['blank summary', f => { f.catalog.packages[0].summary = ' '; }, Violation],
  ['missing source', f => { f.catalog.packages[0].source = 'crates/a/missing.rs'; }, Violation],
  ['escaping path', f => { f.catalog.packages[0].source = '../outside'; }, /invalid repository path/],
  ['absolute', f => { f.catalog.packages[0].source = f.guard; }, /invalid repository path/],
  ['backslash', f => { f.catalog.packages[0].source = 'crates\\a'; }, /invalid repository path/],
  ['broken README', f => writeFileSync(f.path('crates/README.md'), readme.replace('b/', 'bad/')), Violation],
  ['duplicate README', f => writeFileSync(f.path('crates/README.md'), readme + '\n' + readme), Violation],
  ['empty digest', f => writeFileSync(f.guard, ''), /invalid index digest/],
  ['duplicate digest', f => writeFileSync(f.guard, f.read() + f.read()), /invalid index digest/],
  ['invalid digest', f => writeFileSync(f.guard, 'g'.repeat(64) + '\n'), /invalid index digest/],
]) {
  test(why + ' rejected without rewriting', t => {
    const f = fixture(t);
    mutate(f);
    const before = f.read();
    assert.throws(() => checkIndex(f.dir, f.load(), true), error);
    assert.equal(f.read(), before);
  });
}

test('a linked source does not escape its package', { skip: process.platform === 'win32' }, t => {
  const f = fixture(t);
  symlinkSync(f.guard, f.path('crates/a/src/link.rs'));
  f.catalog.packages[0].source = 'crates/a/src/link.rs';
  assert.throws(() => f.load(), /symlink/);
});
