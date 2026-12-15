// Read-only VST3 focus and fixture-popup controls. Not a modal/dialog or
// cross-platform Dock verdict. No samples are compared against a latency budget.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceMatches, inputDeviceType, natural, positive, records } from './native-common.mjs';

const keys=['identity','focus-start','host-focus','op-1','op-2','op-3','op-4',
  'dock-focus','popup-controls','wasapi','cleanup'];
const allowed=x=>x && !x.synthetic && !x.mock && !x.simulated && !x.fallback &&
  !x.native_dock_pass && !x.docked;
const fields=['child','generation','seq','event','kind','qpc'];
const inputWms=[0x201,0x202,0x100,0x101];
const injectedInput = (e,wm) => e?.hardware === false && e.input_origin === 'injected-sendinput' &&
  e.origin_id === 2 && inputDeviceMatches(wm,e.device_type);


function sample(m, host, child, dock) {
  const {wgc:t,display:d}=m;
  check(allowed(m) && allowed(d) && d.source==='independent-screen-pixels' &&
    positive(d.pid) && d.pid!==host && d.pid!==child && d.dock===dock && positive(d.qpc) &&
    fields.every(k=>t?.[k]===d.token?.[k]) && positive(t?.child) && positive(t.generation) &&
    positive(t.qpc) && positive(t.seq) && natural(t.event) && natural(t.kind) && d.qpc>=t.qpc &&
    m.pid===child, 'no independent display receipt');
  return t;
}

export function auditFocus(rows,audio) {
  check(rows.length===keys.length && rows.every((r,i)=>allowed(r) && r.case==='VST3' &&
    r.sub===keys[i] && r.requirement==='Required' && r.verdict===(r.sub==='wasapi'?'NotRun':'Pass')),
  'invalid focus manifest');
  const [id,base,control,click,release,kd,ku,focus,pop,info,last]=rows.map(x=>x.metrics);
  const host=id.host_pid, child=base.pid, dock=base.display?.dock;
  check(id.abi==='vst3' && id.mode==='focus' && id.native_dock_pass===false &&
    [host,child,dock,control.host_hwnd].every(positive) && host!==child &&
    control.host_hwnd!==dock && [id.exe_sha256,id.runner_sha256,id.fixture_sha256].every(digest) &&
    natural(base.session?.slot) && natural(base.session?.generation),'invalid focus route');
  const first=sample(base,host,child,dock);
  const ctrl=sample(control,host,child,dock);
  const h=control.input_qpc;
  check(Array.isArray(h) && h.length===4 &&
    h.every((q,i)=>positive(q) && q>(i?h[i-1]:first.qpc)) &&
    Array.isArray(control.hardware) && control.hardware.length===4 && control.hardware.every(x=>x===false) &&
    Array.isArray(control.input_origin) && control.input_origin.length===4 &&
    control.input_origin.every(x=>x==='injected-sendinput') &&
    Array.isArray(control.origin_id) && control.origin_id.length===4 && control.origin_id.every(x=>x===2) &&
    Array.isArray(control.device_type) && control.device_type.length===4 &&
    control.device_type.every((x,i)=>x===inputDeviceType(inputWms[i])) && ctrl.qpc>h[3] &&
    ctrl.child===first.child && ctrl.generation===first.generation && ctrl.seq>first.seq &&
    ctrl.event===0 && ctrl.kind===0 && first.event===0 && first.kind===0 &&
    control.foreground===control.host_hwnd && control.focus===control.host_hwnd &&
    control.child_focus_off===true && control.child_key_absent===true,
  'host control was not focused, or the host-only D leaked');

  let prev=ctrl, when=h[3], sequence=0, generation;
  for (const [i,op] of [click,release,kd,ku].entries()) {
    const t=sample(op,host,child,dock);
    const isKey=i>=2;
    generation??=op.wgc_generation;
    check(op.operation===i+1 && injectedInput(op,inputWms[i]) && op.relay===isKey &&
      op.wm===inputWms[i] && op.child_pointer===null &&
      op.gui_session?.slot===base.session.slot && op.gui_session?.generation===base.session.generation &&
      op.wgc_generation===generation && positive(generation) && positive(op.wgc_seq) &&
      op.wgc_seq>sequence && t.child===first.child && t.generation===first.generation &&
      t.seq>prev.seq && t.qpc>prev.qpc && positive(op.received_qpc) && op.received_qpc>when &&
      t.qpc>=op.received_qpc && t.event===(isKey?1:0) && t.kind===(isKey?1:0),
    'focus-return input is stale, unexpected or from the wrong route');
    prev=t;
    when=op.received_qpc;
    sequence=op.wgc_seq;
  }
  check(focus.pid===child && focus.dock===dock && focus.foreground===dock &&
    focus.editor===first.child && focus.child_focus===first.child && focus.aux_gone===true,
  'Dock win32 or child-thread focus did not return');
  const after=sample(pop,host,child,dock), p=pop.popups;
  check(after.child===first.child && after.generation===first.generation &&
    after.event===1 && after.kind===1 && after.qpc>prev.qpc && after.seq>prev.seq &&
    pop.trigger==='explicit-fixture-command' && pop.editor===first.child && positive(pop.container) &&
    Array.isArray(p) && p.length===2 && p.every(x=>allowed(x) && positive(x.hwnd) &&
      x.observed_pid===child && x.destroyed===true) && p[0].kind==='dialog' && p[1].kind==='child-window' &&
    p[0].owner===pop.container && p[0].center_hit===true &&
    Number.isFinite(p[0].screen_green) && p[0].screen_green>0.4 && p[0].screen_green<=1 &&
    p[1].screen_green===null && p[1].owner===pop.editor &&
    p[1].center_hit===false && p.every(x=>![dock,pop.editor,pop.container].includes(x.hwnd)),
  'missing or orphan popup');
  check(last.cleanup?.closed_once===true && last.cleanup.destroyed===true &&
    last.cleanup.pid_gone===true && last.cleanup.lease_retired===true,'teardown incomplete');

  const period=info.period_frames;
  check(info.reason==='cancelled' && info.samples_file==='audio.jsonl' && info.sample_count===audio.length &&
    audio.length>8 && positive(period) && period>=256 && period<=512,'missing bounded WASAPI trace');
  let end=0;
  for (const [i,r] of audio.entries()) {
    const s=r.legs?.[0];
    check(allowed(r) && r.seq===i && r.frames===period && r.submitted===period*i &&
      positive(r.start_qpc) && r.start_qpc>end && positive(r.end_qpc) && r.end_qpc>=r.start_qpc &&
      r.legs?.length===1 && s.status==='Observed' && s.stimulus==='primary' &&
      s.output==='primary' && s.stimulus_block===i+8 && s.output_block===i+6,
    'missing, substituted or cross-routed callback '+i);
    end=r.end_qpc;
  }
  check(audio[0].start_qpc<first.qpc && end>=pop.display.qpc,'audio does not cover the focus/popup observations');
  return {verdict:'Vst3FocusControlsObserved',input_dock_edges:4,popup_controls:2,
    callbacks:audio.length,popup_real_gesture:'NotRun',device_xrun:'NotRun',native_dock_pass:false};
}

async function command(dir) {
  const rows=[], audio=[], hash=createHash('sha256');
  for await (const r of records(join(dir,'functional.jsonl'))) {
    check(rows.length<keys.length,'surplus records');
    rows.push(r);
  }
  for await (const r of records(join(dir,'audio.jsonl'),false,hash)) {
    check(audio.length<25000,'unbounded audio evidence');
    audio.push(r);
  }
  check(hash.digest('hex')===rows.find(r=>r.sub==='wasapi')?.metrics?.samples_sha256,'foreign WASAPI trace');
  return auditFocus(rows,audio);
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-functional-focus.mjs OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await command(process.argv[2])));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode=1;
  }
}
