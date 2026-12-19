import { spawnSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const consumer = join(root, 'target', 'rf1826-win-sys-consumer');

const manifest = `[package]
name = "rf1826-win-sys-consumer"
version = "0.1.0"
edition = "2024"

[workspace]

[dependencies]
ruviform-audio-test = { path = "../../crates/ruviform-audio-test" }
ruviform-plugin-core = { path = "../../crates/ruviform-plugin-core" }
ruviform-plugin-host = { path = "../../crates/ruviform-plugin-host" }
`;

const main = `use std::ffi::OsString;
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

function writeConsumer() {
  rmSync(consumer, { recursive: true, force: true });
  mkdirSync(join(consumer, 'src'), { recursive: true });
  writeFileSync(join(consumer, 'Cargo.toml'), manifest);
  writeFileSync(join(consumer, 'src', 'main.rs'), main);
}

function cargo(args, logName) {
  const result = spawnSync('cargo', args, {
    cwd: consumer,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  const output = `$ cargo ${args.join(' ')}\n${result.stdout}${result.stderr}`;
  writeFileSync(join(consumer, logName), output);
  return result;
}

function fail(message) {
  console.error(`rf1826 consumer probe: FAIL: ${message}`);
  process.exitCode = 1;
}

writeConsumer();

const metadataResult = cargo(['metadata', '--format-version', '1'], 'cargo-metadata.log');
if (metadataResult.error || metadataResult.status !== 0) {
  fail(`cargo metadata exited ${metadataResult.status ?? 'without a status'}; see target/rf1826-win-sys-consumer/cargo-metadata.log`);
  process.exit();
}

const metadata = JSON.parse(metadataResult.stdout);
const registryWinSys = metadata.packages.filter(pkg => pkg.name === 'win-sys' && pkg.source?.includes('registry'));
const legacyWindows = metadata.packages.filter(pkg => pkg.name === 'windows' && pkg.version.startsWith('0.34.'));
const vendoredWinSys = metadata.packages.filter(pkg => pkg.name === 'win-sys' && pkg.source === null);
const vendoredSharedMemory = metadata.packages.filter(pkg => pkg.name === 'shared_memory' && pkg.source === null);

const winTree = cargo(['tree', '-i', 'win-sys'], 'tree-win-sys.log');
const windowsTree = cargo(['tree', '-i', 'windows'], 'tree-windows.log');
const run = cargo(['run', '--quiet'], 'cargo-run.log');

console.log('rf1826 consumer dependency graph:');
console.log(`  win-sys: ${vendoredWinSys.length ? `vendored path ${vendoredWinSys[0].version}` : 'not present'}`);
console.log(`  shared_memory: ${vendoredSharedMemory.length ? `vendored path ${vendoredSharedMemory[0].version}` : 'not present'}`);
console.log(`  registry win-sys packages: ${registryWinSys.length}`);
console.log(`  windows 0.34 packages: ${legacyWindows.length}`);
console.log('  cargo tree -i win-sys (first lines):');
console.log(winTree.stdout.split(/\r?\n/).slice(0, 7).map(line => `    ${line}`).join('\n'));
console.log('  cargo tree -i windows (first lines):');
console.log((windowsTree.stdout || windowsTree.stderr).split(/\r?\n/).slice(0, 5).map(line => `    ${line}`).join('\n'));

if (registryWinSys.length) fail(`registry win-sys remains: ${registryWinSys.map(pkg => `${pkg.name} ${pkg.version}`).join(', ')}`);
if (legacyWindows.length) fail(`windows 0.34 remains: ${legacyWindows.map(pkg => `${pkg.name} ${pkg.version}`).join(', ')}`);
if (run.error || run.status !== 0 || !run.stdout.includes('probe-ok')) {
  fail(`probe binary exited ${run.status ?? 'without a status'}; expected probe-ok. See target/rf1826-win-sys-consumer/cargo-run.log`);
} else if (!process.exitCode) {
  console.log(`rf1826 consumer probe: Pass (${run.stdout.trim()})`);
}
