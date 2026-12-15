import { spawnSync } from 'node:child_process';
import { existsSync, realpathSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const conservativeCommandLenBudget = 24_000;
const compare = (a, b) => a < b ? -1 : a > b ? 1 : 0;

function cargoMetadata(manifestPath) {
  const base = ['metadata', '--no-deps', '--format-version', '1'];
  if (manifestPath) base.push('--manifest-path', manifestPath);
  let failure;
  for (const extra of [['--offline'], []]) {
    const result = spawnSync('cargo', [...base, ...extra], {
      encoding: 'utf8',
      maxBuffer: 32 * 1024 * 1024,
    });
    if (!result.error && result.status === 0) return JSON.parse(result.stdout);
    failure = result.error?.message ?? result.stderr?.trim() ?? `cargo metadata exited ${result.status}`;
  }
  throw new Error(failure);
}

function canonical(path) {
  try {
    return realpathSync.native(path);
  } catch {
    return path;
  }
}

function addTargets(metadata, targets) {
  for (const pkg of metadata.packages ?? []) {
    for (const target of pkg.targets ?? []) {
      const path = canonical(target.src_path);
      if (!targets.has(path)) targets.set(path, { path, edition: target.edition });
    }
  }
}

export function collectTargets(manifestPath, targets = new Map(), visited = new Set()) {
  const metadata = cargoMetadata(manifestPath);
  addTargets(metadata, targets);
  const memberManifests = new Set((metadata.packages ?? []).map(pkg => pkg.manifest_path));
  for (const pkg of metadata.packages ?? []) {
    for (const dependency of pkg.dependencies ?? []) {
      if (!dependency.path || visited.has(dependency.name)) continue;
      const dependencyManifest = join(dependency.path, 'Cargo.toml');
      if (!existsSync(dependencyManifest) || memberManifests.has(dependencyManifest)) continue;
      visited.add(dependency.name);
      collectTargets(dependencyManifest, targets, visited);
    }
  }
  return targets;
}

export function batchFiles(files, budget = conservativeCommandLenBudget) {
  const batches = [];
  let batch = [];
  let length = 0;
  for (const file of files) {
    const cost = Buffer.byteLength(file, 'utf8') + 3;
    if (batch.length && length + cost > budget) {
      batches.push(batch);
      batch = [];
      length = 0;
    }
    batch.push(file);
    length += cost;
  }
  if (batch.length) batches.push(batch);
  return batches;
}

export function plan(targets, check) {
  const byEdition = new Map();
  for (const target of [...targets.values()].sort((a, b) => compare(a.path, b.path))) {
    if (!byEdition.has(target.edition)) byEdition.set(target.edition, []);
    byEdition.get(target.edition).push(target.path);
  }
  return [...byEdition.entries()].sort(([a], [b]) => compare(a, b)).flatMap(([edition, files]) => {
    const fixed = Buffer.byteLength('rustfmt --edition ', 'utf8') + Buffer.byteLength(edition, 'utf8')
      + (check ? Buffer.byteLength(' --check', 'utf8') : 0);
    return batchFiles(files, conservativeCommandLenBudget - fixed).map(batch => ({ edition, files: batch }));
  });
}

function runRustfmt(batch, check) {
  const args = [...batch.files, '--edition', batch.edition];
  if (check) args.push('--check');
  const result = spawnSync(process.env.RUSTFMT ?? 'rustfmt', args, { stdio: 'inherit' });
  if (result.error) throw result.error;
  return result.status ?? 1;
}

export function fmtWorkspace(check) {
  const targets = collectTargets();
  if (!targets.size) throw new Error('Failed to find targets');
  let failures = 0;
  for (const batch of plan(targets, check)) {
    if (runRustfmt(batch, check) !== 0) failures += 1;
  }
  if (failures) {
    console.error(`rustfmt failed in ${failures} batch(es)`);
    return 1;
  }
  return 0;
}

const invoked = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invoked) {
  const args = process.argv.slice(2);
  if (args.length > 1 || (args.length === 1 && args[0] !== '--check')) {
    console.error('usage: node tools/fmt-workspace.mjs [--check]');
    process.exit(2);
  }
  try {
    process.exitCode = fmtWorkspace(args.length === 1);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
