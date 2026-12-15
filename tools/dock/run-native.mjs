// Manual RF#1242 Windows lab only. New output directories; no WPR,
// elevation, downloads of plugins, or implicit full-acceptance promotion.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const target = 'x86_64-pc-windows-msvc';
const dock = 'ruviform-plugin-dock-test';

export function plan(args, env, platform, arch) {
  if (platform !== 'win32' || arch !== 'x64') throw Error('NotRun: interactive Windows x64 required');
  const clap = args[0] === '--clap';
  if (clap) args = args.slice(1);
  if (args.length !== 1 || !args[0].trim()) throw Error('usage: node tools/dock/run-native.mjs [--clap] NEW_OUTPUT_ROOT');
  if (!env.RVF_C4_MACHINE?.trim() || /mock|synthetic|^<.*>$/i.test(env.RVF_C4_MACHINE))
    throw Error('set RVF_C4_MACHINE: actual OS, CPU, GPU, driver and display; no personal identifiers');
  if (env.RUVIFORM_L1_REAL_PLUGIN_DIR !== undefined) throw Error('unset RUVIFORM_L1_REAL_PLUGIN_DIR');
  if (!['60','1800'].includes(env.RVF_C4_SECONDS ?? '60')) throw Error('RVF_C4_SECONDS: 60 or 1800 per arm');
  if (!['0','1'].includes(env.RVF_C4_ETW_CONTROL ?? '0')) throw Error('RVF_C4_ETW_CONTROL: 0 or 1');
  if (!['0','1'].includes(env.RVF_C4_RESIZE_P99_CONTINUE ?? '0')) throw Error('RVF_C4_RESIZE_P99_CONTINUE: 0 or 1');
  const out = resolve(args[0]);
  if (existsSync(out)) throw Error('new output root required; refusing to overwrite');
  const build = ['+1.100.0','build','--release','--locked','--target',target,
    '--target-dir',join(root,'target','dock-lab')];
  const builds = (clap ? [
    ['-p','ruviform-plugin-test-clap','--features','c5-fixture'],
    ['-p',dock,'--features','c5-clap','--bin','plugin-dock-c5-clap']
  ] : [
    ['-p','ruviform-plugin-test-vst3','--features','c3-fixture'],
    ['-p',dock,'--features','c4-device','--bin','plugin-dock-c4-device'],
    ['--manifest-path','tools/dock/observer/Cargo.toml']
  ]).map(extra => [...build, ...extra]);
  return {out, builds, clap, bin:join(root,'target','dock-lab',target,'release')};
}

function execute(command, args, allowed = [0]) {
  const r = spawnSync(command, args, {cwd:root, stdio:'inherit'});
  if (r.error) throw r.error;
  if (!allowed.includes(r.status)) throw Error(command + ' failed: ' + (r.signal || r.status));
  return r.status;
}

// Observe before acquisition; let the runner finish its own bounded cleanup
// even when the sidecar fails. Never kill an unrelated PID.
export async function observe(sidecar, record, grace = 15000) {
  const stopped = new Promise(resolve => {
    sidecar.once('error', e => resolve(e));
    sidecar.once('exit', code => resolve(code === 0 ? null : Error('observer exit: ' + code)));
  });
  let timer;
  try {
    await record();
    const problem = await Promise.race([stopped,
      new Promise(resolve => { timer = setTimeout(() => resolve(Error('observer shutdown timeout')), grace); })]);
    if (problem) throw problem;
  } finally {
    clearTimeout(timer);
    if (sidecar.pid && sidecar.exitCode === null && sidecar.signalCode === null) sidecar.kill();
  }
}

function read(command, args, options = {}) {
  const r = spawnSync(command,args,{cwd:root, encoding:'utf8', ...options});
  if (r.error || r.status !== 0) throw Error(command + ' preflight failed');
  return r.stdout.trim();
}

function revision() {
  if (read('git',['status','--porcelain','--untracked-files=normal'])) throw Error('clean checkout required');
  return read('git',['rev-parse','HEAD']);
}

async function run() {
  const {out, builds, bin, clap} = plan(process.argv.slice(2), process.env, process.platform, process.arch);
  const sha = revision();
  const started = new Date().toISOString();
  for (const args of builds) execute('cargo', args);
  if (sha !== revision()) throw Error('checkout changed during build');
  const names = clap
    ? ['plugin-dock-c5-clap.exe','ruviform-plugin-test-clap-l1-runner.exe','ruviform_plugin_test_clap.dll']
    : ['plugin-dock-c4-device.exe','ruviform-plugin-test-vst3-l1-runner.exe',
      'ruviform_plugin_test_vst3.dll','plugin-dock-observer.exe'];
  const sha256 = Object.fromEntries(names.map(name =>
    [name, createHash('sha256').update(readFileSync(join(bin,name))).digest('hex')]));
  const data = join(out,clap ? 'clap.jsonl' : 'vst3');
  const audit = join(root,'tools','dock','audit-native.mjs');
  const summary = {abi:clap ? 'clap' : 'vst3', sha, sha256, target, builds, started,
    rustc:read('rustc',['+1.100.0','--version','--verbose']),
    sdk:process.env.WindowsSDKVersion || null, machine:process.env.RVF_C4_MACHINE,
    control_requested:!clap && process.env.RVF_C4_ETW_CONTROL === '1',
    resize_p99_continue_requested:!clap && process.env.RVF_C4_RESIZE_P99_CONTINUE === '1',
    capture_started:new Date().toISOString(), native_dock_pass:false};
  mkdirSync(out);
  const save = () => writeFileSync(join(out,'lab.json'),JSON.stringify(summary,null,2) + '\n');
  save();
  let failed = false;
  try {
    const acquire = () => {
      // Preserve a well-formed stop at the first breached audio gate for the
      // auditor even if acquisition intentionally did not attempt later arms.
      summary.runner_exit = execute(join(bin,names[0]),[data],[0,1]);
      if (summary.runner_exit) failed = true;
    };
    if (clap) acquire();
    else {
      const sidecar = spawn(join(bin,names[3]),[data],{cwd:root,stdio:'inherit'});
      try { await observe(sidecar,acquire); }
      finally { summary.observer_exit = sidecar.exitCode; }
    }
  } catch (e) {
    console.error('acquisition:', e.message);
    failed = true;
  } finally {
    summary.capture_ended = new Date().toISOString();
    save();
  }
  const result = spawnSync(process.execPath,[audit,...(clap ? ['--clap'] : []),data],
    {cwd:root,encoding:'utf8',maxBuffer:16*1024*1024});
  summary.audit_exit = result.status;
  summary.ended = new Date().toISOString();
  summary.exit = failed || ![0,2].includes(result.status) ? 1 : result.status;
  save();
  if (result.error) throw result.error;
  writeFileSync(join(out,'audit.json'),result.stdout,{flag:'wx'});
  process.stdout.write(result.stdout);
  process.stderr.write(result.stderr);
  process.exitCode = summary.exit;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  run().catch(e => { console.error(e.message); process.exitCode = e.message.startsWith('NotRun:') ? 2 : 1; });
