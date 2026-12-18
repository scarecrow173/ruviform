// Manual RF#1733 Windows lab only. Builds the exact release artifacts,
// starts the independent observer before acquisition, writes a fresh
// evidence directory, and never promotes observer/audio gaps to Pass.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const target = 'x86_64-pc-windows-msvc';
const dock = 'ruviform-plugin-dock-test';

export function plan(args, env, platform, arch) {
  if (platform !== 'win32' || arch !== 'x64') throw Error('NotRun: interactive Windows x64 required');
  if (args[0] !== '--abi' || !['vst3','clap'].includes(args[1]) || args.length !== 3 || !args[2]?.trim())
    throw Error('usage: node tools/dock/run-rf1733.mjs --abi vst3|clap NEW_OUTPUT_ROOT');
  if (!env.RVF_C4_MACHINE?.trim() || /mock|synthetic|^<.*>$/i.test(env.RVF_C4_MACHINE))
    throw Error('set RVF_C4_MACHINE: actual OS, CPU, GPU, driver and display; no personal identifiers');
  if (env.RUVIFORM_L1_REAL_PLUGIN_DIR !== undefined) throw Error('unset RUVIFORM_L1_REAL_PLUGIN_DIR');
  if (env.RUVIFORM_PLUGIN_DOCK_TEST_VST3 !== undefined || env.RUVIFORM_PLUGIN_DOCK_TEST_CLAP !== undefined)
    throw Error('unset explicit fixture-path overrides; the locked build artifact is the comparison input');
  const abi = args[1];
  const out = resolve(args[2]);
  if (existsSync(out)) throw Error('new output root required; refusing to overwrite');
  const build = ['+1.100.0','build','--release','--locked','--target',target,
    '--target-dir',join(root,'target','dock-lab')];
  const fixture = abi === 'vst3'
    ? ['-p','ruviform-plugin-test-vst3','--features','c3-fixture']
    : ['-p','ruviform-plugin-test-clap','--features','c5-fixture'];
  const builds = [
    [...build,...fixture],
    [...build,'-p',dock,'--features','b0-poc,c4-device',
      '--bin','plugin-dock-b0-perf-rf1733','--bin','plugin-dock-b0-l1-runner'],
    [...build,'--manifest-path','tools/dock/observer/Cargo.toml'],
  ];
  return {out, builds, abi, bin:join(root,'target','dock-lab',target,'release')};
}

function execute(command, args, allowed = [0]) {
  const r = spawnSync(command, args, {cwd:root, stdio:'inherit'});
  if (r.error) throw r.error;
  if (!allowed.includes(r.status)) throw Error(command + ' failed: ' + (r.signal || r.status));
  return r.status;
}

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

function residualProcesses(names) {
  const wanted = new Set(names.map(name => name.toLowerCase()));
  const r = spawnSync('tasklist',['/FO','CSV','/NH'],{encoding:'utf8'});
  if (r.error || r.status !== 0) return {error:'tasklist failed', processes:[]};
  const processes = [];
  for (const line of r.stdout.split(/\r?\n/)) {
    const match = /^"([^"]+)","(\d+)"/.exec(line);
    if (match && wanted.has(match[1].toLowerCase())) processes.push({image:match[1], pid:Number(match[2])});
  }
  return {processes};
}

async function run() {
  const {out, builds, bin, abi} = plan(process.argv.slice(2), process.env, process.platform, process.arch);
  const sha = revision();
  const started = new Date().toISOString();
  for (const args of builds) execute('cargo', args);
  if (sha !== revision()) throw Error('checkout changed during build');
  const fixtureName = abi === 'vst3' ? 'ruviform_plugin_test_vst3.dll' : 'ruviform_plugin_test_clap.dll';
  const names = ['plugin-dock-b0-perf-rf1733.exe','plugin-dock-b0-l1-runner.exe',fixtureName,'plugin-dock-observer.exe'];
  const sha256 = Object.fromEntries(names.map(name =>
    [name, createHash('sha256').update(readFileSync(join(bin,name))).digest('hex')]));
  mkdirSync(out);
  copyFileSync(join(root,'evidence','rf1733','thresholds-pre-measurement.md'),join(out,'thresholds-pre-measurement.md'));
  copyFileSync(join(root,'evidence','rf1733','workload-keys.json'),join(out,'workload-keys.json'));
  const data = join(out,abi);
  const summary = {abi, sha, sha256, target, builds, started,
    rustc:read('rustc',['+1.100.0','--version','--verbose']),
    sdk:process.env.WindowsSDKVersion || null, machine:process.env.RVF_C4_MACHINE,
    thresholds_sha256:createHash('sha256').update(readFileSync(join(out,'thresholds-pre-measurement.md'))).digest('hex'),
    workload_sha256:createHash('sha256').update(readFileSync(join(out,'workload-keys.json'))).digest('hex'),
    capture_started:new Date().toISOString(), native_dock_pass:false};
  const save = () => writeFileSync(join(out,'lab.json'),JSON.stringify(summary,null,2) + '\n');
  save();
  let failed = false;
  try {
    const acquire = () => {
      summary.runner_exit = execute(join(bin,names[0]),[
        '--out',data,'--abi',abi,'--workload',join(out,'workload-keys.json')],[0,1]);
      if (summary.runner_exit) failed = true;
    };
    const sidecar = spawn(join(bin,names[3]),[data],{cwd:root,stdio:'inherit'});
    try { await observe(sidecar,acquire); }
    finally { summary.observer_exit = sidecar.exitCode; }
  } catch (e) {
    console.error('acquisition:', e.message);
    failed = true;
  } finally {
    summary.capture_ended = new Date().toISOString();
    summary.residual_processes = residualProcesses([names[0],names[1],names[3]]);
    if (summary.residual_processes.processes?.length) failed = true;
    save();
  }
  const result = spawnSync(process.execPath,[join(root,'tools','dock','audit-rf1733.mjs'),data],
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
