// RF#1795 Windows lab series driver. Runs the predeclared full-order matrix
// and interleaved reverse repetitions sequentially; measurement failures are
// recorded and do not rewrite raw evidence.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));

export const SERIES_SCHEDULE = Object.freeze([
  {index:1, id:'01-reverse-matrix', order:'reverse', matrix:true, repetition:'R0'},
  {index:2, id:'02-forward-matrix', order:'forward', matrix:true, repetition:null},
  {index:3, id:'03-reverse-repeat-1', order:'reverse', matrix:false, repetition:'R1'},
  {index:4, id:'04-closed-prod-floating-matrix', order:'closed-prod-floating', matrix:true, repetition:null},
  {index:5, id:'05-reverse-repeat-2', order:'reverse', matrix:false, repetition:'R2'},
  {index:6, id:'06-floating-closed-prod-matrix', order:'floating-closed-prod', matrix:true, repetition:null},
  {index:7, id:'07-reverse-repeat-3', order:'reverse', matrix:false, repetition:'R3'},
  {index:8, id:'08-floating-prod-closed-matrix', order:'floating-prod-closed', matrix:true, repetition:null},
  {index:9, id:'09-reverse-repeat-4', order:'reverse', matrix:false, repetition:'R4'},
  {index:10, id:'10-prod-closed-floating-matrix', order:'prod-closed-floating', matrix:true, repetition:null},
  {index:11, id:'11-reverse-repeat-5', order:'reverse', matrix:false, repetition:'R5'},
]);

function sha256File(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

export function planSeries(args, env, platform = process.platform, arch = process.arch) {
  if (platform !== 'win32' || arch !== 'x64') throw Error('NotRun: interactive Windows x64 required');
  if (args[0] !== '--abi' || args[1] !== 'vst3' || args.length !== 3 || !args[2]?.trim())
    throw Error('usage: node tools/dock/run-rf1795-series.mjs --abi vst3 NEW_SERIES_ROOT');
  if (!env.RVF_C4_MACHINE?.trim() || /mock|synthetic|^<.*>$/i.test(env.RVF_C4_MACHINE))
    throw Error('set RVF_C4_MACHINE: actual OS, CPU, GPU, driver and display; no personal identifiers');
  const out = resolve(args[2]);
  if (existsSync(out)) throw Error('new series output root required; refusing to overwrite');
  return {abi:'vst3', out, schedule:SERIES_SCHEDULE, machine:env.RVF_C4_MACHINE};
}

export function writeSeriesPlan(plan) {
  mkdirSync(plan.out,{recursive:true});
  const threshold = join(root,'tools','dock','rf1795-tail-soak-pre-measurement.md');
  copyFileSync(threshold,join(plan.out,'rf1795-tail-soak-pre-measurement.md'));
  const value = {
    schema:'rf1795-series-plan-v1',
    abi:plan.abi,
    created_utc:new Date().toISOString(),
    thresholds_file:'rf1795-tail-soak-pre-measurement.md',
    thresholds_sha256:sha256File(join(plan.out,'rf1795-tail-soak-pre-measurement.md')),
    machine:plan.machine,
    schedule:plan.schedule,
    note:'schedule fixed before acquisition; reverse repetitions R1-R5 are excluded from full-order position statistics',
  };
  writeFileSync(join(plan.out,'series-plan.json'),JSON.stringify(value,null,2) + '\n');
  return value;
}

function runOne(plan, item) {
  const out = join(plan.out,item.id);
  const args = [join(root,'tools','dock','run-rf1733.mjs'),'--abi',plan.abi,out,
    '--suite','production','--order',item.order];
  const started = new Date().toISOString();
  const result = spawnSync(process.execPath,args,{cwd:root,stdio:'inherit'});
  return {...item, out, started, ended:new Date().toISOString(),
    status:result.status, signal:result.signal, error:result.error?.message ?? null,
    data_dir:join(out,plan.abi), audit_json:join(out,'audit.json'), lab_json:join(out,'lab.json')};
}

async function reduce(plan) {
  const args = [join(root,'tools','dock','audit-rf1795-production-matrix.mjs'),plan.out,
    join(plan.out,'matrix-report.json')];
  const result = spawnSync(process.execPath,args,{cwd:root,encoding:'utf8',maxBuffer:32*1024*1024});
  writeFileSync(join(plan.out,'matrix-reducer.stdout.txt'),result.stdout ?? '');
  writeFileSync(join(plan.out,'matrix-reducer.stderr.txt'),result.stderr ?? '');
  return {status:result.status,signal:result.signal,error:result.error?.message ?? null};
}

async function run() {
  const plan = planSeries(process.argv.slice(2),process.env);
  const seriesPlan = writeSeriesPlan(plan);
  const state = {schema:'rf1795-series-driver-v1', plan:seriesPlan, started:new Date().toISOString(),
    runs:[], reducer:null, ended:null};
  const save = () => writeFileSync(join(plan.out,'series-driver.json'),JSON.stringify(state,null,2) + '\n');
  save();
  for (const item of plan.schedule) {
    state.runs.push(runOne(plan,item));
    save();
  }
  state.reducer = await reduce(plan);
  state.ended = new Date().toISOString();
  save();
  process.exitCode = state.reducer.status === 0 ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  run().catch(e => { console.error(e.message); process.exitCode = e.message.startsWith('NotRun:') ? 2 : 1; });
