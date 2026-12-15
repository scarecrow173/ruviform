// Separate C3.13 replacement control. Never promote synthetic wire keys
// to operator input or a submitted callback to a physical endpoint result.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, natural, positive, records } from './native-common.mjs';

const sequence = [
  'identity', 'A0', 'B0', 'A', 'B', 'a-audio', 'exit-A', 'retire-A',
  'surviving-B', 'new-A', 'reject', 'new-A-clean', 'B-clean',
  'new-A-key', 'B-key', 'new-A-audio', 'new-A-final', 'retire-new-A',
  'B-final', 'wasapi', 'retire-B', 'end',
];
const exposures = [
  ['A0','A',null,0], ['B0','B',null,0], ['A','A',65,1], ['B','B',66,1],
  ['surviving-B','B',67,2], ['new-A','N',null,0], ['new-A-clean','N',null,0],
  ['B-clean','B',null,2], ['new-A-key','N',68,1], ['B-key','B',69,3],
  ['new-A-final','N',null,1], ['B-final','B',70,4],
];

function real(o) {
  return o && !o.mock && !o.simulated && !o.synthetic && !o.fallback &&
    !o.native_dock_pass && !o.docked && !o.hardware_input;
}

function sameHandle(a,b) {
  return Array.isArray(a) && a.length === 2 && a.every((v,i) => natural(v) && v === b[i]);
}

function identity(m) {
  return [m.pid,m.container,m.editor,m.route,m.display.dock,m.handle[0],m.handle[1],
    m.session.slot,m.session.generation,m.wgc.generation].join('/');
}

function verifyPixels(m,host) {
  let last = 0;
  const seen = new Map();
  for (const [step,owner,key,count] of exposures) {
    const v = m[step], t = v.wgc, o = v.display, prior = seen.get(owner);
    check(real(o) && positive(v.pid) && v.pid !== host && positive(v.container) &&
      positive(v.editor) && v.editor !== v.container && positive(v.route) && positive(v.captured) &&
      sameHandle(v.handle,v.handle) && natural(v.session?.slot) && natural(v.session.generation) &&
      positive(v.start) && v.start > last && v.wire === key &&
      positive(t?.generation) && t.child === v.editor && t.event === count && t.kind === (count ? 1 : 0) &&
      positive(t.seq) && positive(t.qpc) && t.qpc >= v.start &&
      o.source === 'independent-screen-pixels' && positive(o.pid) && o.pid !== host && o.pid !== v.pid &&
      positive(o.qpc) && o.qpc >= t.qpc && positive(o.dock) &&
      Object.keys(t).every(k => t[k] === o.token?.[k]), 'invalid screen, event or routing: ' + step);
    if (prior) check(identity(v) === identity(prior) && v.captured > prior.captured &&
      t.seq > prior.wgc.seq, 'changed owner or stale generation: ' + step);
    seen.set(owner,v);
    last = o.qpc;
  }
  const [a,b,n] = ['A','B','N'].map(k => seen.get(k));
  for (const v of [a,n]) {
    check(new Set([v.container,v.editor,v.display.dock,b.container,b.editor,b.display.dock]).size === 6,
      'overlapping window identities');
  }
  check([a,b,n].every(v => v.pid !== host) && new Set([a.pid,b.pid,n.pid]).size === 3 &&
    new Set([a.route,b.route,n.route]).size === 3 && n.route > a.route &&
    !sameHandle(a.handle,b.handle) && !sameHandle(n.handle,b.handle) && !sameHandle(a.handle,n.handle),
  'A, B and replacement not independent');
}

function verifyAudio(m,audio) {
  const info = m.wasapi;
  const n = info.period_frames;
  check(info.owner_pid === m.B.pid && info.host_pid === m.identity.host &&
    info.backend === 'wasapi-shared' && info.rate === 48000 && info.channels === 2 &&
    info.device_xruns === null && info.underruns === null && positive(info.qpc_hz) &&
    positive(n) && n >= 256 && n <= 512 && info.warmup === 8 && info.reason === 'cancelled' &&
    info.samples_file === 'audio.jsonl' && info.sample_count === audio.length && audio.length > 8 &&
    digest(info.samples_sha256), 'unbound WASAPI B');
  let prior = 0;
  for (const [i,s] of audio.entries()) {
    const leg = s.legs?.[0];
    check(real(s) && real(leg) && s.legs.length === 1 && s.seq === i && s.submitted === n*i &&
      s.frames === n && positive(s.start_qpc) && s.start_qpc > prior &&
      positive(s.end_qpc) && s.end_qpc >= s.start_qpc &&
      leg.status === 'Observed' && leg.stimulus === 'primary' && leg.output === 'primary' &&
      leg.stimulus_block === i+8 && leg.output_block === i+6, 'B discontinuity or wrong audio: ' + i);
    prior = s.end_qpc;
  }
  check(audio[0].start_qpc < m.A0.wgc.qpc && prior > m['B-final'].display.qpc,
    'B does not span the trial');
  for (const [src,before,after] of [['a-audio','B','exit-A'],['new-A-audio','B-key','new-A-final']]) {
    const v = m[src], h = src === 'a-audio' ? m.A.handle : m['new-A'].handle;
    check(sameHandle(v.handle,h) && v.left === (src === 'a-audio' ? 0.5 : -0.125) &&
      v.prefill === 2 && v.blocks === 8 && v.matched_exact === 8 &&
      positive(v.start) && positive(v.end) && v.start > m[before].display.qpc &&
      v.end > v.start && v.end < m[after].start && audio.some(s => s.start_qpc >= v.start && s.end_qpc <= v.end),
    'no simultaneous distinct A signal: ' + src);
  }
  check(audio.some(s => s.start_qpc >= m['exit-A'].start && s.end_qpc <= m['exit-A'].end) &&
    audio.some(s => s.start_qpc >= m['surviving-B'].display.qpc && s.end_qpc <= m['new-A'].display.qpc),
  'no B samples during controlled exit or replacement');
}

export function pair(rows,audio) {
  return checkPair(rows,audio,'vst3');
}

// ABI is selected by the entrypoint, never by an evidence-supplied field.
function checkPair(rows,audio,abi) {
  const caseName=abi==='clap'?'CLAP-pair':'VST3-pair';
  check(rows.length === sequence.length && rows.every((r,i) => real(r) && real(r.metrics) &&
    r.case === caseName && r.requirement === 'Required' && r.sub === sequence[i] &&
    r.verdict === (r.sub === 'wasapi' ? 'NotRun' : 'Pass')), 'missing, reordered or failed pair rows');
  const m = Object.fromEntries(rows.map(r => [r.sub,r.metrics]));
  const id = m.identity;
  check(positive(id.host) && id.abi === abi && id.native_dock_pass === false && id.hardware_input === false &&
    [id.exe,id.runner,id.fixture].every(digest) && new Set([id.exe,id.runner,id.fixture]).size === 3,
  'unbound test fixture');
  verifyPixels(m,id.host);
  const loss = m['exit-A'], x = loss.exit, cleared = loss.lost, denied = m.reject;
  check(loss.pid === m.A.pid && x?.expected === 42 && x.observed === 42 && x.failed === true &&
    x.unrelated === 0 && positive(loss.start) && positive(loss.end) && loss.end > loss.start &&
    loss.end < m['surviving-B'].start && cleared?.stale_rejected === true &&
    Number.isFinite(cleared.slate) && cleared.slate > 0.95 && cleared.slate <= 1 &&
    Number.isFinite(cleared.green) && cleared.green >= 0 && cleared.green < 0.01,
  'A exit, attribution or stale display');
  check(denied.old_pid === m.A.pid && denied.targets?.length === 2 &&
    denied.targets[0] === m['new-A'].pid && denied.targets[1] === m.B.pid &&
    denied.rejected_each?.frames === 1 && denied.rejected_each.keys === 2,
  'stale input or frame rejection');
  for (const owner of ['A','new-A','B']) {
    const row = m['retire-'+owner], c = row.cleanup;
    check(row.pid === m[owner].pid && row.capture_gone === true && row.registration_gone === true &&
      row.dock_closed === true && c?.closed_once === true && c.destroyed === true &&
      c.pid_gone === true && c.lease_retired === true, 'incomplete cleanup: ' + owner);
  }
  check(m.end.host === id.host && m.end.registered === 3 && m.end.released === 3 &&
    m.end.no_runners === true && m.end.error === null, 'unbalanced registry or lingering runner');
  verifyAudio(m,audio);
  return {verdict:'PairReplacementObserved',callbacks:audio.length,wire_keys:6,
    hardware_input:'NotRun',device_xrun:'NotRun',native_dock_pass:false};
}

export function clapPair(rows,audio,childByPid) {
  const result=checkPair(rows,audio,'clap');
  const by=Object.fromEntries(rows.map(r=>[r.sub,r.metrics]));
  check(by.identity.fixture_id==='org.ruviform-test.clap-test-editor' &&
    by.identity.editor_class==='RuviformClapTestEditor' &&
    by.wasapi.endpoint_returned===true && sameHandle(by.wasapi.owner_handle,by.B.handle) &&
    Number.isFinite(by['exit-A'].lost.blue) && by['exit-A'].lost.blue>=0 && by['exit-A'].lost.blue<0.01,
  'incorrect fixture, B return or blue pixels survived A cleanup');
  const childNext=new Map();
  for (const [step,,key,event] of exposures) {
    if (key===null) continue;
    const v=by[step], journal=childByPid.get(v.pid), index=childNext.get(v.pid)??0;
    const raw=journal?.[index];
    const value=n=>n.toString(16).padStart(4,'0');
    const pattern=value(key+32)+':'+value(key)+':0000';
    check(real(raw) && raw.pid===v.pid && raw.hwnd===v.editor && raw.generation===v.wgc.generation &&
      raw.event===event && raw.kind===1 && raw.msg===0 && raw.wp===0 && raw.lp===0 &&
      positive(raw.qpc) && raw.qpc>=v.start && raw.qpc<=v.wgc.qpc &&
      typeof v.editor_title==='string' && v.editor_title.includes('kd:'+pattern+',ku:'+pattern),
    'raw CLAP child key, epoch or title disagreement: '+step);
    childNext.set(v.pid,index+1);
  }
  check(childByPid.size===3 && childNext.size===3 &&
    [...childNext].every(([pid,count])=>childByPid.get(pid).length===count),'extra or missing CLAP child event');
  return {...result,verdict:'ClapPairReplacementObserved'};
}

export async function auditClapPair(dir) {
  return (await auditedClapPair(dir)).result;
}

// Share the same validated snapshots with the independent dual WASAPI
// audit, rather than reopening and potentially binding different owners.
export async function auditedClapPair(dir) {
  const {rows,audio}=await loadPair(dir,'clap-pair.jsonl');
  const by=new Map();
  for (const name of ['A','B','new-A']) {
    const pid=rows.find(r=>r.sub===name)?.metrics?.pid;
    check(positive(pid) && !by.has(pid),'missing or duplicate child PID');
    const log=[];
    for await (const entry of records(join(dir,'child-'+pid+'.jsonl'))) {
      check(log.length<8,'unexpected CLAP child event');
      log.push(entry);
    }
    by.set(pid,log);
  }
  return {rows,audio,result:clapPair(rows,audio,by)};
}

export async function auditPair(dir) {
  const {rows,audio}=await loadPair(dir,'pair.jsonl');
  return pair(rows,audio);
}

async function loadPair(dir, filename) {
  const rows = [], audio = [], hash = createHash('sha256');
  for await (const row of records(join(dir,filename))) {
    check(rows.length < sequence.length, 'additional pair row');
    rows.push(row);
  }
  for await (const sample of records(join(dir,'audio.jsonl'),false,hash)) {
    check(audio.length < 25000, 'unbounded pair audio input');
    audio.push(sample);
  }
  check(hash.digest('hex') === rows.find(r => r.sub==='wasapi')?.metrics?.samples_sha256,
    'wrong B audio digest');
  return {rows,audio};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length === 3,'usage: node tools/dock/audit-pair.mjs NEW_OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await auditPair(process.argv[2])));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode = 1;
  }
}
