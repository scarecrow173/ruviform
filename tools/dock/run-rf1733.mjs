// Manual RF#1733 Windows lab only. Builds the exact release artifacts,
// starts the independent observer before acquisition, writes a fresh
// evidence directory, and never promotes observer/audio gaps to Pass.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { AUDIO_GLITCH_KEYWORD, AUDIO_PROVIDER, D3D11_PROVIDER, D3D11_RESOURCES_KEYWORD, exportXml, parseXmlEvents, sha256File, startTrace, stopTrace, writeJson, writeJsonl } from './etw.mjs';
import { AUDIO_CORRELATION_PROVIDER_SPECS, writeAudioCorrelationArtifacts } from './audio-correlation.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const target = 'x86_64-pc-windows-msvc';
const dock = 'ruviform-plugin-dock-test';

export const PRODUCTION_ORDERS = ['forward','reverse','closed-prod-floating','floating-closed-prod','floating-prod-closed','prod-closed-floating'];

export function plan(args, env, platform, arch) {
  if (platform !== 'win32' || arch !== 'x64') throw Error('NotRun: interactive Windows x64 required');
  if (args[0] !== '--abi' || !['vst3','clap'].includes(args[1]) || ![3,7].includes(args.length) || !args[2]?.trim())
    throw Error('usage: node tools/dock/run-rf1733.mjs --abi vst3|clap NEW_OUTPUT_ROOT [--suite separation|production|production-soak --order ORDER]');
  let suite = 'canonical', order = 'forward';
  if (args.length === 7) {
    if (args[3] !== '--suite' || !['separation','production','production-soak'].includes(args[4]) || args[5] !== '--order')
      throw Error('only --suite separation|production|production-soak --order ORDER is supported');
    suite = args[4];
    order = args[6];
    const valid = suite === 'separation' ? ['forward','reverse'] :
      suite === 'production' ? PRODUCTION_ORDERS : ['forward'];
    if (!valid.includes(order)) throw Error(`order ${order} is not predeclared for suite ${suite}`);
  }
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
  if (suite === 'production' || suite === 'production-soak') {
    builds.push([...build,'-p',productionRunnerPackage(abi),'--features','host',
      '--bin',productionRunnerStem(abi)]);
  }
  return {out, builds, abi, suite, order, bin:join(root,'target','dock-lab',target,'release')};
}

export function productionRunnerStem(abi) {
  return `ruviform-plugin-${abi}-artifact-runner`;
}

function productionRunnerPackage(abi) {
  return `ruviform-plugin-${abi}`;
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

function readJsonl(file) {
  return readFileSync(file,'utf8').split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line));
}

function exportD3dTrace(trace, data) {
  const xml = trace.etl.replace(/\.etl$/i,'.xml');
  exportXml(trace,xml);
  const events = parseXmlEvents(xml);
  const runFile = join(data,'run.jsonl');
  const arms = existsSync(runFile) ? readJsonl(runFile).filter(row => row.kind === 'arm') : [];
  const pids = new Set();
  for (const arm of arms) {
    pids.add(arm.pid);
    pids.add(arm.host_pid);
  }
  const rows = [];
  for (const event of events) {
    if (event.provider !== D3D11_PROVIDER.toUpperCase() || ![12,13,14,18].includes(event.event_id) ||
      !pids.has(event.pid)) continue;
    rows.push({
      schema:'rf1733-d3d11-resource-event-v1',
      qpc:event.qpc,pid:event.pid,tid:event.tid,event_id:event.event_id,opcode:event.opcode,task:event.task,
      object:event.data.pID3D11Resource,surface:event.data.pIDXGISurface,device:event.data.pID3D11Device,
      width:event.data.Width,height:event.data.Height,format:event.data.Format,usage:event.data.Usage,
      bind_flags:event.data.BindFlags,misc_flags:event.data.MiscFlags,
    });
  }
  const rowsFile = join(data,'d3d11-resource-events.jsonl');
  writeJsonl(rowsFile,rows);
  const header = events.find(event => event.data.EventsLost != null || event.data.BuffersLost != null);
  const meta = {
    schema:'rf1733-d3d11-resource-etw-v1',
    provider:D3D11_PROVIDER,
    keyword:D3D11_RESOURCES_KEYWORD,
    session:trace.name,
    qpc_clock:'perf',
    etl_file:trace.etl,
    etl_sha256:sha256File(trace.etl),
    xml_sha256:sha256File(xml),
    events_file:'d3d11-resource-events.jsonl',
    events_sha256:sha256File(rowsFile),
    event_rows:rows.length,
    events_lost:header?.data.EventsLost ?? null,
    buffers_lost:header?.data.BuffersLost ?? null,
    tracerpt_xml_deleted:true,
    filter:'Texture2D Start/Stop/DCStart/Rotate events for the measured host and child process IDs only; unfiltered ETL remains beside this evidence root',
    stop_status:trace.stop?.status ?? null,
  };
  writeJson(join(data,'d3d11-resource-etw.json'),meta);
  rmSync(xml,{force:true});
  return meta;
}

function writeAudioControl(data, control) {
  writeFileSync(join(data,'audio-glitch-control.stdout.txt'),control.stdout ?? '',{flag:'wx'});
  writeFileSync(join(data,'audio-glitch-control.stderr.txt'),control.stderr ?? '',{flag:'wx'});
  try {
    writeJson(join(data,'audio-glitch-control.json'),JSON.parse(control.stdout));
  } catch {
    writeJson(join(data,'audio-glitch-control.json'),{parse_error:true});
  }
}

function exportAudioTrace(trace, data, control, executable) {
  const xml = trace.etl.replace(/\.etl$/i,'.xml');
  exportXml(trace,xml);
  const events = parseXmlEvents(xml);
  const rows = events.filter(event => event.provider === AUDIO_PROVIDER.toUpperCase()).map(event => ({
    schema:'rf1733-audio-glitch-event-v1',
    qpc:event.qpc,pid:event.pid,tid:event.tid,event_id:event.event_id,version:event.version,
    opcode:event.opcode,task:event.task,keywords:event.keywords,data:event.data,
  }));
  const rowsFile = join(data,'audio-glitch-events.jsonl');
  writeJsonl(rowsFile,rows);
  const header = events.find(event => event.data.EventsLost != null || event.data.BuffersLost != null);
  writeJson(join(data,'audio-glitch-etw.json'),{
    schema:'rf1733-audio-glitch-etw-v1',
    provider:AUDIO_PROVIDER,
    keyword:AUDIO_GLITCH_KEYWORD,
    session:trace.name,
    qpc_clock:'perf',
    etl_file:trace.etl,
    etl_sha256:sha256File(trace.etl),
    xml_sha256:sha256File(xml),
    events_file:'audio-glitch-events.jsonl',
    events_sha256:sha256File(rowsFile),
    event_rows:rows.length,
    events_lost:header?.data.EventsLost ?? null,
    buffers_lost:header?.data.BuffersLost ?? null,
    tracerpt_xml_deleted:true,
    stop_status:trace.stop?.status ?? null,
    control:{
      executable_sha256:sha256File(executable),
      pid:control?.pid ?? null,
      status:control?.status ?? null,
      signal:control?.signal ?? null,
      timed_out:control?.error?.code === 'ETIMEDOUT',
      stdout_sha256:createHash('sha256').update(control?.stdout ?? '').digest('hex'),
      stderr_sha256:createHash('sha256').update(control?.stderr ?? '').digest('hex'),
    },
    scope:'all Microsoft-Windows-Audio GlitchKeyword events during acquisition plus the bounded private-stream post-acquisition control; no machine-wide input or priority manipulation',
  });
  rmSync(xml,{force:true});
}

async function run() {
  const {out, builds, bin, abi, suite, order} = plan(process.argv.slice(2), process.env, process.platform, process.arch);
  const sha = revision();
  const started = new Date().toISOString();
  for (const args of builds) execute('cargo', args);
  if (sha !== revision()) throw Error('checkout changed during build');
  const fixtureName = abi === 'vst3' ? 'ruviform_plugin_test_vst3.dll' : 'ruviform_plugin_test_clap.dll';
  const names = ['plugin-dock-b0-perf-rf1733.exe','plugin-dock-b0-l1-runner.exe',fixtureName,'plugin-dock-observer.exe'];
  if (suite === 'production' || suite === 'production-soak') names.push(productionRunnerStem(abi) + '.exe');
  const sha256 = Object.fromEntries(names.map(name =>
    [name, createHash('sha256').update(readFileSync(join(bin,name))).digest('hex')]));
  mkdirSync(out,{recursive:true});
  const thresholdSource = suite === 'separation' ?
    'rf1733-separation-pre-measurement.md' : suite === 'production' ?
    'rf1735-production-pre-measurement.md' : suite === 'production-soak' ?
    'rf1795-tail-soak-pre-measurement.md' : 'rf1733-thresholds-pre-measurement.md';
  copyFileSync(join(root,'tools','dock',thresholdSource),join(out,'thresholds-pre-measurement.md'));
  copyFileSync(join(root,'tools','dock','rf1733-workload-keys.json'),join(out,'workload-keys.json'));
  const data = join(out,abi);
  const summary = {abi, suite, order, sha, sha256, target, builds, started,
    rustc:read('rustc',['+1.100.0','--version','--verbose']),
    sdk:process.env.WindowsSDKVersion || null, machine:process.env.RVF_C4_MACHINE,
    thresholds_sha256:createHash('sha256').update(readFileSync(join(out,'thresholds-pre-measurement.md'))).digest('hex'),
    workload_sha256:createHash('sha256').update(readFileSync(join(out,'workload-keys.json'))).digest('hex'),
    capture_started:new Date().toISOString(), native_dock_pass:false};
  const save = () => writeFileSync(join(out,'lab.json'),JSON.stringify(summary,null,2) + '\n');
  save();
  let failed = false;
  let graphicsTrace = null;
  let audioTrace = null;
  let audioCorrelationTraces = [];
  if (!['canonical','production-soak'].includes(suite)) {
    const unique = `${process.pid}-${Date.now().toString(36)}`;
    if (suite === 'separation') {
      try {
        graphicsTrace = startTrace({
          name:`rf1733-d3d-${unique}`,
          provider:D3D11_PROVIDER,
          keyword:D3D11_RESOURCES_KEYWORD,
          etl:join(out,'d3d11-resources.etl'),
        });
        summary.d3d11_etw_session = graphicsTrace.name;
      } catch (e) {
        summary.d3d11_etw_start_error = e.message;
      }
    }
    try {
      audioTrace = startTrace({
        name:`rf1733-audio-${unique}`,
        provider:AUDIO_PROVIDER,
        keyword:AUDIO_GLITCH_KEYWORD,
        etl:join(out,'audio-glitch.etl'),
      });
      summary.audio_etw_session = audioTrace.name;
    } catch (e) {
      summary.audio_etw_start_error = e.message;
    }
    const correlationStartErrors = {};
    for (const spec of AUDIO_CORRELATION_PROVIDER_SPECS) {
      try {
        audioCorrelationTraces.push({
          ...spec,
          ...startTrace({
            name:`rf1733-ac-${spec.label}-${unique}`,
            provider:spec.provider,
            keyword:spec.keyword,
            etl:join(out,`audio-correlation-${spec.label}.etl`),
          }),
        });
      } catch (e) {
        correlationStartErrors[spec.label] = e.message;
      }
    }
    summary.audio_correlation_sessions = audioCorrelationTraces.map(trace => trace.name);
    if (Object.keys(correlationStartErrors).length)
      summary.audio_correlation_start_errors = correlationStartErrors;
    save();
  }
  try {
    const acquire = () => {
      const args = ['--out',data,'--abi',abi,'--workload',join(out,'workload-keys.json')];
      if (suite !== 'canonical') args.push('--suite',suite,'--order',order);
      summary.runner_exit = execute(join(bin,names[0]),args,[0,1]);
      if (summary.runner_exit) failed = true;
    };
    const sidecar = spawn(join(bin,names[3]),[data],{cwd:root,stdio:'inherit'});
    try { await observe(sidecar,acquire); }
    finally { summary.observer_exit = sidecar.exitCode; }
  } catch (e) {
    console.error('acquisition:', e.message);
    failed = true;
  } finally {
    let audioControl = null;
    if (audioTrace && summary.runner_exit === 0 && existsSync(data)) {
      audioControl = spawnSync(join(bin,names[0]),['--audio-glitch-control'],{encoding:'utf8',timeout:10_000});
      try { writeAudioControl(data,audioControl); }
      catch (e) { summary.audio_control_write_error = e.message; }
    }
    if (audioCorrelationTraces.length) {
      audioCorrelationTraces = audioCorrelationTraces.map(trace => {
        try {
          return stopTrace(trace);
        } catch (e) {
          summary.audio_correlation_stop_error = e.message;
          return trace;
        }
      });
      try {
        if (existsSync(data) && audioControl)
          writeAudioCorrelationArtifacts(data,audioCorrelationTraces,audioControl,join(bin,names[0]),
            suite + ' acquisition plus bounded private-stream control; exact session attribution chain evidence, with physical output xrun coverage still out of scope');
      } catch (e) {
        summary.audio_correlation_etw_error = e.message;
      }
    }
    if (audioTrace) {
      try {
        audioTrace = stopTrace(audioTrace);
        if (existsSync(data) && audioControl) exportAudioTrace(audioTrace,data,audioControl,join(bin,names[0]));
      } catch (e) {
        summary.audio_etw_error = e.message;
      }
    }
    if (graphicsTrace) {
      try {
        graphicsTrace = stopTrace(graphicsTrace);
        if (existsSync(data)) exportD3dTrace(graphicsTrace,data);
      } catch (e) {
        summary.d3d11_etw_error = e.message;
      }
    }
    summary.capture_ended = new Date().toISOString();
    summary.residual_processes = residualProcesses(names.filter(name => name.endsWith('.exe')));
    if (summary.residual_processes.processes?.length) failed = true;
    save();
  }
  if ((suite === 'production' || suite === 'production-soak') && existsSync(join(data,'audio-correlation-etw.json'))) {
    const xrunAudit = spawnSync(process.execPath,[join(root,'tools','dock','audit-rf1735-device-xruns.mjs'),data],
      {cwd:root,encoding:'utf8',maxBuffer:4*1024*1024});
    summary.device_xrun_oracle_exit = xrunAudit.status;
    writeFileSync(join(data,'device-xrun-oracle.stdout.txt'),xrunAudit.stdout ?? '',{flag:'wx'});
    writeFileSync(join(data,'device-xrun-oracle.stderr.txt'),xrunAudit.stderr ?? '',{flag:'wx'});
  }
  if (existsSync(join(data,'audio-glitch-etw.json'))) {
    const audioAudit = spawnSync(process.execPath,[join(root,'tools','dock','audit-rf1733-audio-etw.mjs'),data],
      {cwd:root,encoding:'utf8',maxBuffer:4*1024*1024});
    summary.audio_oracle_exit = audioAudit.status;
    writeFileSync(join(data,'audio-glitch-oracle.stdout.txt'),audioAudit.stdout ?? '',{flag:'wx'});
    writeFileSync(join(data,'audio-glitch-oracle.stderr.txt'),audioAudit.stderr ?? '',{flag:'wx'});
  }
  if (existsSync(join(data,'audio-correlation-etw.json'))) {
    const correlationAudit = spawnSync(process.execPath,[join(root,'tools','dock','audit-rf1733-audio-correlation.mjs'),data],
      {cwd:root,encoding:'utf8',maxBuffer:4*1024*1024});
    summary.audio_correlation_oracle_exit = correlationAudit.status;
    writeFileSync(join(data,'audio-correlation-oracle.stdout.txt'),correlationAudit.stdout ?? '',{flag:'wx'});
    writeFileSync(join(data,'audio-correlation-oracle.stderr.txt'),correlationAudit.stderr ?? '',{flag:'wx'});
  }
  const auditScript = suite === 'production-soak' ? 'audit-rf1795-soak.mjs' : 'audit-rf1733.mjs';
  const result = spawnSync(process.execPath,[join(root,'tools','dock',auditScript),data],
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
