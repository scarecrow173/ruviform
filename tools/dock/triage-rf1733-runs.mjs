// RF#1733 triage series runner. It alternates ABI acquisitions, preserves
// every run in a fresh directory, and treats a measured Fail as evidence
// rather than as an orchestration failure.
import { spawn, spawnSync } from 'node:child_process';
import { createWriteStream, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const DEFAULT_TIMEOUT_MS = 15 * 60 * 1000;

function parse(args) {
  const out = {root:null, pairs:null, label:'series', timeout:DEFAULT_TIMEOUT_MS};
  for (let i = 0; i < args.length; ++i) {
    const value = () => args[++i];
    if (args[i] === '--root') out.root = value();
    else if (args[i] === '--pairs') out.pairs = Number(value());
    else if (args[i] === '--label') out.label = value();
    else if (args[i] === '--timeout-ms') out.timeout = Number(value());
    else throw Error('unknown argument ' + args[i]);
  }
  if (!out.root?.trim() || !Number.isSafeInteger(out.pairs) || out.pairs < 1 ||
    !/^[a-z0-9-]+$/i.test(out.label) || !Number.isSafeInteger(out.timeout) || out.timeout < 60_000)
    throw Error('usage: node tools/dock/triage-rf1733-runs.mjs --root DIR --pairs N [--label NAME] [--timeout-ms MS]');
  return out;
}

function stamp(date = new Date()) {
  return date.toISOString().replace(/[-:]/g,'').replace(/\..*$/,'').replace('T','-');
}

function readJson(file, optional = false) {
  try { return JSON.parse(readFileSync(file,'utf8')); }
  catch (error) { if (optional && error.code === 'ENOENT') return null; throw error; }
}

function runOne({abi,out,log,timeout}) {
  return new Promise(resolvePromise => {
    const stream = createWriteStream(log);
    const child = spawn(process.execPath,[join(root,'tools','dock','run-rf1733.mjs'),'--abi',abi,out],{
      cwd:root,
      env:process.env,
      stdio:['ignore','pipe','pipe'],
    });
    child.stdout.pipe(stream,{end:false});
    child.stderr.pipe(stream,{end:false});
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      if (child.pid) spawnSync('taskkill',['/PID',String(child.pid),'/T','/F'],{stdio:'ignore'});
    },timeout);
    child.once('error',error => {
      clearTimeout(timer);
      stream.end();
      resolvePromise({exit:1,timedOut,error:error.message});
    });
    child.once('close',(code,signal) => {
      clearTimeout(timer);
      stream.end();
      resolvePromise({exit:code ?? 1,signal,timedOut});
    });
  });
}

function auditState(out) {
  const audit = readJson(join(out,'audit.json'),true);
  const lab = readJson(join(out,'lab.json'),true);
  if (!audit || !lab) return {complete:false,reason:'missing audit.json or lab.json'};
  const residual = lab.residual_processes?.processes?.length ?? 1;
  return {
    complete:lab.runner_exit === 0 && lab.observer_exit === 0 && residual === 0 &&
      Number.isSafeInteger(lab.audit_exit),
    reason:lab.runner_exit !== 0 ? 'runner failed' :
      lab.observer_exit !== 0 ? 'observer failed' :
      residual !== 0 ? 'residual processes remain' :
      audit.verdict === 'Invalid' ? 'auditor rejected raw evidence' : null,
    audit,lab,
  };
}

async function runSeries(options) {
  const series = resolve(join(options.root,`${options.label}-${stamp()}`));
  if (existsSync(series)) throw Error('series output exists: ' + series);
  mkdirSync(series,{recursive:true});
  const manifest = {
    schema:'rf1733-triage-series-v1',root:series,pairs:options.pairs,
    timeout_ms:options.timeout,machine:process.env.RVF_C4_MACHINE ?? null,
    started:new Date().toISOString(),runs:[],complete:false,
  };
  const manifestPath = join(series,'series-manifest.json');
  const save = () => writeFileSync(manifestPath,JSON.stringify(manifest,null,2) + '\n');
  save();
  let stopped = null;
  for (let pair = 0; pair < options.pairs && !stopped; ++pair) {
    for (const abi of ['vst3','clap']) {
      const index = pair * 2 + (abi === 'clap' ? 1 : 0);
      const out = join(series,`run-${String(index + 1).padStart(2,'0')}-${abi}`);
      const log = out + '.console.log';
      const started = new Date().toISOString();
      console.log(`rf1733 triage ${index + 1}/${options.pairs * 2}: ${abi} -> ${out}`);
      const result = await runOne({abi,out,log,timeout:options.timeout});
      const state = auditState(out);
      const item = {
        index,abi,out,console_log:log,started,ended:new Date().toISOString(),
        exit:result.exit,signal:result.signal ?? null,timed_out:result.timedOut,
        audit_verdict:state.audit?.verdict ?? null,audit_failures:state.audit?.failures ?? [],
        complete:state.complete === true,stop_reason:state.reason ?? null,
      };
      manifest.runs.push(item);
      save();
      console.log(`  exit=${item.exit} verdict=${item.audit_verdict ?? 'missing'} complete=${item.complete}`);
      if (result.timedOut) stopped = `run timed out after ${options.timeout} ms`;
      else if (!state.complete) stopped = state.reason ?? 'incomplete acquisition';
      else if (!existsSync(join(out,abi,'run.jsonl'))) stopped = 'raw run.jsonl missing';
      if (stopped) {
        manifest.stop_reason = stopped;
        save();
        break;
      }
    }
  }
  manifest.ended = new Date().toISOString();
  manifest.complete = !stopped && manifest.runs.length === options.pairs * 2;
  save();
  console.log((manifest.complete ? 'series complete: ' : 'series stopped: ' + stopped + ': ') + series);
  process.exitCode = manifest.complete ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try { await runSeries(parse(process.argv.slice(2))); }
  catch (error) { console.error(error.message); process.exitCode = 1; }
}

export { parse, auditState };
