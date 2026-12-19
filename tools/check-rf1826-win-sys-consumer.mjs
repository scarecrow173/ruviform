import { spawnSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const base = join(root, 'target', 'rf1826-win-sys-consumer');
const graphConsumer = join(base, 'graph');
const runtimeConsumer = join(base, 'runtime');

function dependencyPath(consumer, crate) {
  return relative(consumer, join(root, 'crates', crate)).replaceAll('\\', '/');
}

function graphManifest() {
  const dep = crate => dependencyPath(graphConsumer, crate);
  return `[package]
name = "rf1826-win-sys-graph-consumer"
version = "0.1.0"
edition = "2024"

[workspace]

[dependencies]
ruviform-audio-test = { path = "${dep('ruviform-audio-test')}" }
ruviform-plugin-export = { path = "${dep('ruviform-plugin-export')}" }
ruviform-plugin-dock-test = { path = "${dep('ruviform-plugin-dock-test')}", features = ["b0-poc"] }
`;
}

function runtimeManifest() {
  const dep = crate => dependencyPath(runtimeConsumer, crate);
  return `[package]
name = "rf1826-win-sys-runtime-consumer"
version = "0.1.0"
edition = "2024"

[workspace]

[dependencies]
ruviform-audio-test = { path = "${dep('ruviform-audio-test')}" }
ruviform-plugin-core = { path = "${dep('ruviform-plugin-core')}" }
ruviform-plugin-host = { path = "${dep('ruviform-plugin-host')}" }
`;
}

const runtimeMain = `use std::ffi::OsString;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use ruviform_audio_test::clock::{JitterSpec, VirtualClock, VirtualClockConfig};
use ruviform_plugin_core::PluginDescriptor;
use ruviform_plugin_host::{HostCommand, OutOfProcessSpec, PluginHost};

const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

fn main() {
    let config = VirtualClockConfig {
        sample_rate: 48_000,
        epoch: 0,
        offset_ticks: 0,
        drift_ppm: 0,
        jitter: JitterSpec::DISABLED,
    };
    let clock = VirtualClock::new(config).expect("virtual clock");

    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(
        WORKER_DESCRIPTOR,
        OsString::from("definitely-missing-rf1826-runner"),
    );
    spec.spawn_timeout = Duration::from_millis(250);
    host.register_out_of_process(spec).expect("register L1 route");
    let _ = host.execute(HostCommand::Instantiate {
        plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
    });

    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let other = Arc::clone(&pair);
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        *other.0.lock().expect("lock") = true;
        other.1.notify_one();
    });
    let (lock, cvar) = &*pair;
    let mut ready = lock.lock().expect("lock");
    while !*ready {
        ready = cvar.wait(ready).expect("wait");
    }
    thread.join().expect("join");

    println!("probe-ok tick={}", clock.tick());
}
`;

function writeConsumer(consumer, manifest, main) {
  rmSync(join(consumer, 'src'), { recursive: true, force: true });
  rmSync(join(consumer, 'Cargo.lock'), { force: true });
  mkdirSync(join(consumer, 'src'), { recursive: true });
  writeFileSync(join(consumer, 'Cargo.toml'), manifest);
  writeFileSync(join(consumer, 'src', 'main.rs'), main);
}

function cargo(cwd, args, logName) {
  const result = spawnSync('cargo', args, {
    cwd,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  const output = `$ cargo ${args.join(' ')}\n${result.stdout ?? ''}${result.stderr ?? ''}`;
  writeFileSync(join(cwd, logName), output);
  return result;
}

function fail(message) {
  console.error(`rf1826 consumer probe: FAIL: ${message}`);
  process.exitCode = 1;
}

function normalizedPath(path) {
  return path.replaceAll('\\', '/');
}

function isVendored(pkg, crateDir) {
  return pkg.source === null && normalizedPath(pkg.manifest_path).endsWith(`/vendor/${crateDir}/Cargo.toml`);
}

function summarize(packages) {
  return packages.map(pkg => `${pkg.version}:${pkg.source ?? 'path'}`).join(', ') || 'none';
}

function printTree(label, result, lineCount) {
  const text = result.stdout.trim() ? result.stdout : result.stderr;
  console.log(`  ${label} (first lines):`);
  console.log(text.split(/\r?\n/).slice(0, lineCount).map(line => `    ${line}`).join('\n'));
}

writeConsumer(graphConsumer, graphManifest(), 'fn main() {}\n');
writeConsumer(runtimeConsumer, runtimeManifest(), runtimeMain);

const metadataResult = cargo(graphConsumer, ['metadata', '--format-version', '1'], 'cargo-metadata.log');
if (metadataResult.error || metadataResult.status !== 0) {
  fail(`cargo metadata exited ${metadataResult.status ?? 'without a status'}; see target/rf1826-win-sys-consumer/graph/cargo-metadata.log`);
  process.exit();
}

const metadata = JSON.parse(metadataResult.stdout);
const sharedMemory = metadata.packages.filter(pkg => pkg.name === 'shared_memory');
const winSys = metadata.packages.filter(pkg => pkg.name === 'win-sys');
const windows = metadata.packages.filter(pkg => pkg.name === 'windows');
const registrySharedMemory = sharedMemory.filter(pkg => pkg.source?.includes('registry'));
const registryWinSys = winSys.filter(pkg => pkg.source?.includes('registry'));
const legacyWindows = windows.filter(pkg => pkg.version.startsWith('0.34.'));

const sharedTree = cargo(graphConsumer, ['tree', '-i', 'shared_memory'], 'tree-shared-memory.log');
const winTree = cargo(graphConsumer, ['tree', '-i', 'win-sys'], 'tree-win-sys.log');
const legacyWindowsTree = cargo(graphConsumer, ['tree', '-i', 'windows@0.34.0'], 'tree-windows-0-34.log');

console.log('rf1826 consumer dependency graph:');
console.log(`  platform: ${process.platform}`);
console.log('  graph dependencies: ruviform-audio-test, ruviform-plugin-export, ruviform-plugin-dock-test/b0-poc');
console.log(`  shared_memory packages: ${sharedMemory.length} (${summarize(sharedMemory)})`);
console.log(`  registry shared_memory packages: ${registrySharedMemory.length}`);
console.log(`  duplicate shared_memory packages: ${sharedMemory.length > 1 ? 'yes' : 'no'}`);
console.log(`  win-sys packages: ${winSys.length} (${summarize(winSys)})`);
console.log(`  registry win-sys packages: ${registryWinSys.length}`);
console.log(`  windows packages: ${windows.length} (${summarize(windows)})`);
console.log(`  windows 0.34 packages: ${legacyWindows.length}`);
printTree('cargo tree -i shared_memory', sharedTree, 12);
printTree('cargo tree -i win-sys', winTree, 10);
printTree('cargo tree -i windows@0.34.0', legacyWindowsTree, 5);

if (registrySharedMemory.length) fail(`registry shared_memory remains: ${summarize(registrySharedMemory)}`);
if (sharedMemory.length !== 1 || !isVendored(sharedMemory[0], 'shared_memory-0.12.4')) {
  fail(`shared_memory must be exactly one vendored path package: ${summarize(sharedMemory)}`);
}
if (registryWinSys.length) fail(`registry win-sys remains: ${summarize(registryWinSys)}`);
if (winSys.length !== 1 || !isVendored(winSys[0], 'win-sys-0.3.1')) {
  fail(`win-sys must be exactly one vendored path package: ${summarize(winSys)}`);
}
if (legacyWindows.length) fail(`windows 0.34 remains: ${summarize(legacyWindows)}`);

if (process.platform !== 'win32') {
  console.log('rf1826 consumer runtime probe: NotApplicable (0xc0000005 is a Windows loader failure; runtime probe not run)');
  if (!process.exitCode) {
    console.log('rf1826 consumer probe: NotApplicable (graph checks passed; runtime probe requires Windows)');
  }
} else {
  const run = cargo(runtimeConsumer, ['run', '--quiet'], 'cargo-run.log');
  if (run.error || run.status !== 0 || !run.stdout.includes('probe-ok')) {
    fail(`Windows runtime probe binary exited ${run.status ?? 'without a status'}; expected probe-ok. See target/rf1826-win-sys-consumer/runtime/cargo-run.log`);
  } else if (!process.exitCode) {
    console.log(`rf1826 consumer probe: Pass (Windows runtime probe: ${run.stdout.trim()})`);
  }
}
