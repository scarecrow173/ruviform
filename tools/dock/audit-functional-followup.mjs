// Read-only auditor of just the VST3 reopen/resize follow-up, not the old
// nine operations or the C4 performance / device xrun assessment.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceMatches, natural, positive, records } from './native-common.mjs';

const keys = ['identity', 'before-reopen', 'reopened', 'op-1', 'op-2', 'restored-initial',
  'wasapi', 'cleanup'];
const tokenKeys = ['child', 'generation', 'seq', 'event', 'kind', 'qpc'];
const clean = x => x && !x.synthetic && !x.simulated && !x.mock && !x.fallback &&
  !x.docked && !x.native_dock_pass;
const session = s => natural(s?.slot) && natural(s?.generation);
const same = (keys,a,b) => a && b && keys.every(k => a[k] === b[k]);
const injectedInput = (e,wm) => e?.hardware === false && e.input_origin === 'injected-sendinput' &&
  e.origin_id === 2 && inputDeviceMatches(wm,e.device_type);


function visual(m,pid,host) {
  const {wgc:t,display:d}=m;
  check(clean(m) && clean(d) && m.pid===pid && positive(d.pid) && d.pid!==pid && d.pid!==host &&
    d.source==='independent-screen-pixels' && positive(d.dock) && positive(d.qpc) &&
    positive(t?.child) && positive(t.generation) && positive(t.seq) && positive(t.qpc) &&
    d.qpc>=t.qpc && natural(t.event) && natural(t.kind) &&
    same(tokenKeys,t,d.token), 'WGC vs independent screen is missing or different');
  return t;
}

function actualPointer(op, rows, editor, index) {
  const child=op.child_pointer, msg=index===0?'0x0201':'0x0202';
  check(natural(child?.seq) && natural(child.x) && child.x<704 &&
    natural(child.y) && child.y<512 && child.held===(index===0),
  'invalid post-resize child pointer geometry');
  const actual=rows.filter(r=>r.hwnd===editor && r.msg_id===msg);
  check(actual.length===1 && clean(actual[0]) && actual[0].seq===child.seq,
    'missing, duplicate or foreign raw child pointer receipt');
  const xy=(child.y*65536+child.x).toString(16).padStart(8,'0');
  check(actual[0].wp===(index===0?'0x00000001':'0x00000000') &&
    actual[0].lp==='0x'+xy, 'child ledger coordinates or button state disagree');
}

export function auditReopen(rows,audio,childRows) {
  check(rows.length===keys.length && rows.every((r,i)=>clean(r) && r.case==='VST3' && r.sub===keys[i] &&
    r.requirement==='Required' && r.verdict===(r.sub==='wasapi'?'NotRun':'Pass')),
  'wrong follow-up manifest');
  const [id,a,b,down,up,s,info,cleanup]=rows.map(r=>r.metrics);
  const pid=a.pid, host=id.host_pid;
  const hashes=[id.fixture_sha256,id.runner_sha256,id.exe_sha256];
  check(id.abi==='vst3' && id.mode==='reopen' && id.native_dock_pass===false &&
    positive(pid) && positive(host) && pid!==host && hashes.every(digest) && new Set(hashes).size===3 &&
    session(a.handle) && session(a.session) && session(b.session) &&
    !same(['slot','generation'],a.session,b.session), 'wrong fixture, handle or attachment');
  const before=visual(a,pid,host), reopened=visual(b,pid,host);
  check(before.event===0 && before.kind===0 && reopened.event===0 && reopened.kind===0 &&
    reopened.generation>before.generation && reopened.qpc>a.display.qpc &&
    positive(a.wgc_generation) && positive(b.wgc_generation) && b.wgc_generation>a.wgc_generation &&
    b.editor===reopened.child && b.editor_size?.[0]===704 && b.editor_size?.[1]===512 &&
    b.stale_frames_rejected===1 && b.stale_keys_rejected===2, 'retired or unresized attachment');

  const initial=a.initial_sha256, saved=a.saved_nondefault_sha256;
  check(a.state_source==='inert-fixture-parameter' && digest(initial) && digest(saved) &&
    initial!==saved && b.after_close_sha256===saved && b.before_restore_sha256===initial &&
    b.after_restore_sha256===saved && s.after_click_sha256===saved &&
    s.restored_initial_sha256===initial && s.pid===pid, 'non-default state round trip not observed');

  let last=reopened, lastStamp=b.display.qpc, lastWgc=0;
  for (const [i,op] of [down,up].entries()) {
    const token=visual(op,pid,host);
    check(op.operation===i+1 && injectedInput(op,0x201+i) && op.relay===true && op.wm===0x201+i &&
      positive(op.received_qpc) && op.received_qpc>lastStamp &&
      same(['slot','generation'],op.gui_session,b.session) && op.wgc_generation===b.wgc_generation &&
      positive(op.wgc_seq) && op.wgc_seq>lastWgc && op.display.dock===b.display.dock &&
      token.child===reopened.child && token.generation===reopened.generation &&
      token.seq>last.seq && token.qpc>=op.received_qpc && token.qpc>last.qpc &&
      token.event===i+1 && token.kind===3 &&
      [op.client,op.container_client].every(p=>Array.isArray(p) && p.length===2 && p.every(natural)),
    'stale, synthetic or ambiguous post-resize click');
    actualPointer(op,childRows,b.editor,i);
    last=token;
    lastStamp=op.received_qpc;
    lastWgc=op.wgc_seq;
  }
  check(up.child_pointer.seq>down.child_pointer.seq && s.last_child_qpc===last.qpc &&
     positive(s.qpc) && s.qpc>=up.display.qpc, 'state and input observation are not ordered');

  const c=cleanup.cleanup;
  check(c?.closed_once===true && c.destroyed===true && c.pid_gone===true &&
    c.lease_retired===true, 'unsafe teardown');
  check(info.reason==='cancelled' && info.samples_file==='audio.jsonl' &&
    info.sample_count===audio.length && audio.length>8 &&
    natural(info.period_frames) && info.period_frames>=256 && info.period_frames<=512, 'no bounded WASAPI trace');
  let end=0;
  for (const [i,r] of audio.entries()) {
    const leg=r.legs?.[0];
    check(clean(r) && r.seq===i && r.frames===info.period_frames &&
      r.submitted===i*info.period_frames && positive(r.start_qpc) && r.start_qpc>end &&
      positive(r.end_qpc) && r.end_qpc>=r.start_qpc && r.legs?.length===1 &&
      leg.status==='Observed' && leg.stimulus==='primary' && leg.output==='primary' &&
      leg.stimulus_block===i+8 && leg.output_block===i+6, 'missing or cross-routed callback '+i);
    end=r.end_qpc;
  }
  check(audio[0].start_qpc<before.qpc && end>=s.qpc, 'audio does not cover non-default reopen and input');
  return {verdict:'Vst3ReopenControlsObserved',operations:2,callbacks:audio.length,
    device_xrun:'NotRun',native_dock_pass:false};
}

async function command(dir) {
  const rows=[], audio=[], child=[], hash=createHash('sha256');
  for await (const row of records(join(dir,'functional.jsonl'))) {
    check(rows.length<keys.length,'surplus follow-up records');
    rows.push(row);
  }
  for await (const row of records(join(dir,'audio.jsonl'),false,hash)) {
    check(audio.length<25000,'audio trace exceeded limit');
    audio.push(row);
  }
  for await (const row of records(join(dir,'child-input.jsonl'))) {
    check(child.length<16384,'child trace exceeded limit');
    child.push(row);
  }
  check(hash.digest('hex')===rows.find(r=>r.sub==='wasapi')?.metrics?.samples_sha256,
    'foreign WASAPI trace');
  return auditReopen(rows,audio,child);
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-functional-followup.mjs OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await command(process.argv[2])));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode=1;
  }
}
