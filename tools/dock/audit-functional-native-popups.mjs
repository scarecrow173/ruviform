// A native test sidecar is not a product auxiliary compositor. No timing
// threshold or absence of device xrun is inferred from the callback log.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceMatches, inputDeviceType, natural, positive, records } from './native-common.mjs';

const cases = [
  {op:1, cls:'#32768', before:0, outcome:'commit', value:41, edges:[0x204,0x205]},
  {op:1, cls:'#32768', before:41, outcome:'cancel', value:41, edges:[0x204,0x205]},
  {op:2, cls:'ComboLBox', before:0, outcome:'commit', value:1, edges:[0x201,0x202]},
  {op:2, cls:'ComboLBox', before:1, outcome:'cancel', value:1, edges:[0x201,0x202]},
  {op:3, cls:'tooltips_class32', before:0, outcome:'dismiss', value:0, edges:[0x200,0x200]},
];
const keys = [
  'identity','native-popup-start',...cases.map((_,i)=>'native-popup-'+(i+1)),
  'wasapi','cleanup','native-popup-source',
];
const real = v => v && typeof v==='object' && !v.synthetic && !v.mock && !v.simulated &&
  !v.fallback && !v.native_dock_pass && !v.docked;
const same = (a,b,fields) => fields.every(k=>a?.[k]===b?.[k]);
const tokenKeys = ['child','generation','seq','event','kind','qpc'];
const fixtureKeys = ['seq','op','phase','panel','aux','before','value'];
const rawKeys = ['seq','hwnd','msg','msg_id','lp','wp','t_ms'];
const hex = (x,n) => '0x'+x.toString(16).padStart(n,'0');

function display(row, host, child, dock, editor) {
  const t=row.wgc, d=row.display;
  check(real(t) && real(d) && real(d.token) && positive(d.pid) && d.pid!==host && d.pid!==child &&
    d.dock===dock && d.source==='independent-screen-pixels' && t.child===editor &&
    positive(t.seq) && positive(t.qpc) && positive(t.generation) && natural(t.event) && natural(t.kind) &&
    same(t,d.token,tokenKeys) && positive(d.qpc) && d.qpc>=t.qpc,
  'missing independent Dock display token');
  return t;
}

function fixture(row, ledgerRow, next) {
  check(real(row) && real(ledgerRow) && same(row,ledgerRow,fixtureKeys) &&
    same(row,next,fixtureKeys), 'native control source receipt mismatch');
}

export function auditNativePopups(manifest, popup, childInput, audio) {
  check(manifest.length===keys.length && manifest.every((row,i)=>real(row) && row.case==='VST3' &&
    row.requirement==='Required' && row.sub===keys[i] &&
    row.verdict===(row.sub==='wasapi'?'NotRun':'Pass') && real(row.metrics)), 'invalid native-popup manifest');
  const [id,base,...tail]=manifest.map(r=>r.metrics);
  const host=id.host_pid, child=base.pid, dock=base.display?.dock, editor=base.editor, source=base.root;
  check(id.abi==='vst3' && id.mode==='native-popups' && id.native_dock_pass===false &&
    [id.fixture_sha256,id.runner_sha256,id.exe_sha256].every(digest) &&
    [host,child,dock,editor,source].every(positive) && host!==child &&
    new Set([dock,editor,source]).size===3 && positive(base.route_generation) && base.device_xrun==='NotRun',
  'invalid VST3 source identity');
  const first=display(base,host,child,dock,editor);
  check(first.event===0 && first.kind===0, 'noninitial Dock token');
  let prev=first, popupAt=0, childSeq=-1, lastDisplay=base.display.qpc;
  check(Array.isArray(popup) && popup.length===13 && Array.isArray(childInput) &&
    childInput.every((r,i)=>real(r) && natural(r.seq) && r.seq>(childInput[i-1]?.seq??-1)),
  'missing or ambiguous source trace');
  const raw = new Map(childInput.map(r=>[r.seq,r]));
  for (let i=0;i<cases.length;i++) {
    const {op,cls,before,outcome,value,edges}=cases[i];
    const row=tail[i], seq=i+1, seen=row.surface, next=display(row,host,child,dock,editor);
    check(row.op===op && row.seq===seq && row.editor===editor &&
      row.foreground===dock && row.route_generation===base.route_generation && row.destroyed===true && row.popup_composition==='NotRun' &&
      row.native_terminal_input==='injected-os-surface' &&
      next.generation===first.generation && next.seq>prev.seq &&
      next.event===prev.event+(op===2?2:0) && next.kind===(op===2?3:prev.kind),
    'lost Dock route, teardown, observation limit or focus');
    const panel=seen?.panel, aux=seen?.aux, widget=seen?.widget, bounds=seen?.rect;
    check(real(seen) && seen.source==='independent-native-popup-pixels' && seen.child_pid===child &&
      seen.host_pid===host && positive(seen.observer_pid) && seen.observer_pid!==host &&
      seen.observer_pid!==child && seen.root===source && positive(seen.thread_id) &&
      positive(panel) && positive(widget) && seen.class===cls && seen.op===op &&
      seen.ownership_source===['GetGUIThreadInfo:menu-owner','GetComboBoxInfo:list','GetWindow:tooltip-owner'][op-1] &&
      ![dock,editor,source,panel].includes(widget) && ![dock,editor,source].includes(panel) &&
      (op===1 ? aux===0 : positive(aux) && (op===3 ? aux===widget :
        ![dock,editor,source,panel,widget].includes(aux))) &&
      Array.isArray(bounds) && bounds.length===4 && bounds.every(natural) &&
      bounds[0]>=870 && bounds[1]>=108 && bounds[2]<=1206 && bounds[3]<=342 &&
      bounds[2]-bounds[0]>=14 && bounds[3]-bounds[1]>=10 &&
      positive(seen.pixel_count) && seen.pixel_count>=32 &&
      seen.pixel_count<=(bounds[2]-bounds[0])*(bounds[3]-bounds[1]) &&
      positive(seen.outliers) && seen.outliers>=15 && seen.outliers<seen.pixel_count &&
      positive(seen.contrast) && seen.contrast>=45 && seen.contrast<=255 &&
      positive(seen.observed_qpc),'missing, obscured or misattributed native widget pixels');

    const key={op,seq,panel,aux,before};
    fixture(row.ready,popup[popupAt++],{...key,phase:'ready',value:before});
    if (op!==1) fixture(row.open,popup[popupAt++],{...key,phase:'open',value:before});
    else check(row.open===null,'native context menu requires independent menu-owner proof');
    fixture(row.terminal,popup[popupAt++],{...key,phase:outcome,value});

    const inputs=row.opening_and_hover_edges, receipts=row.raw_child;
    check(Array.isArray(inputs) && inputs.length===2 && Array.isArray(receipts) &&
      receipts.length===2,'missing injected Dock/child edge pair');
    let when=lastDisplay;
    for (const [n,e] of inputs.entries()) {
      const r=receipts[n], wp=n===1||op===3?0:op===1?2:1;
      check(real(e) && real(r) && e.hardware===false && e.input_origin==='injected-sendinput' &&
        e.origin_id===2 && inputDeviceMatches(edges[n],e.device_type) && e.wm===edges[n] &&
        positive(e.qpc) && e.qpc>when && natural(e.child_x) && natural(e.child_y) &&
        e.child_x<640 && e.child_y<480 && e.lp===hex(e.child_x+65536*e.child_y,8) &&
        e.wp===hex(wp,8) && natural(r.seq) && r.seq>childSeq && r.hwnd===editor &&
        r.msg_id===hex(e.wm,4) && r.lp===e.lp && r.wp===e.wp && positive(r.t_ms) &&
        real(raw.get(r.seq)) && same(r,raw.get(r.seq),rawKeys),
      'non-injected, stale or unmatched child edge');
      childSeq=r.seq;
      when=e.qpc;
    }
    check(op===3 ? (inputs[0].qpc<seen.observed_qpc && seen.observed_qpc<inputs[1].qpc &&
      inputs[0].child_x>=350 && inputs[1].child_x<=240):seen.observed_qpc>when,
    'native visibility not between the required injected edges');
    const q=row.focus_return_input_qpc;
    check(Array.isArray(q) && q.length===2 && q.every(positive) && q[0]>Math.max(when,seen.observed_qpc) &&
      q[1]>q[0] && Array.isArray(row.focus_return_hardware) && row.focus_return_hardware.length===2 &&
      row.focus_return_hardware.every(x=>x===false) &&
      Array.isArray(row.focus_return_input_origin) && row.focus_return_input_origin.length===2 &&
      row.focus_return_input_origin.every(x=>x==='injected-sendinput') &&
      Array.isArray(row.focus_return_origin_id) && row.focus_return_origin_id.length===2 &&
      row.focus_return_origin_id.every(x=>x===2) &&
      Array.isArray(row.focus_return_device_type) && row.focus_return_device_type.length===2 &&
      row.focus_return_device_type.every(x=>x===inputDeviceType(0x201)) &&
      next.qpc>q[1] && next.qpc>prev.qpc,'stale or missing injected focus return');
    lastDisplay=row.display.qpc; prev=next;
  }
  check(popupAt===popup.length,'surplus fixture evidence');
  const [stream,final,digests]=tail.slice(cases.length);
  check(digest(digests.fixture_rows_sha256) && digest(digests.child_rows_sha256) &&
    final.cleanup?.closed_once===true && final.cleanup?.destroyed===true &&
    final.cleanup?.pid_gone===true && final.cleanup?.lease_retired===true,
  'source hashes or terminal cleanup missing');
  const period=stream.period_frames;
  check(stream.reason==='cancelled' && stream.samples_file==='audio.jsonl' &&
    positive(period) && period>=256 && period<=512 && Array.isArray(audio) &&
    audio.length>8 && audio.length===stream.sample_count,'missing same-instance WASAPI trace');
  let end=0, late=0;
  for (const [i,r] of audio.entries()) {
    const s=r.legs?.[0];
    check(real(r) && real(s) && r.seq===i && r.frames===period && r.submitted===period*i &&
      positive(r.start_qpc) && r.start_qpc>end && positive(r.end_qpc) && r.end_qpc>=r.start_qpc &&
      positive(r.deadline_qpc) &&
      r.legs?.length===1 && s.status==='Observed' && s.stimulus==='primary' &&
      s.output==='primary' && s.stimulus_block===i+8 && s.output_block===i+6,
    'missing or cross-routed callback '+i);
    late+=Number(r.end_qpc>r.deadline_qpc);
    end=r.end_qpc;
  }
  check(audio[0].start_qpc<first.qpc && end>=lastDisplay, 'audio did not cover every popup and focus return');
  return {verdict:'Vst3NativePopupControlsObserved', context_menu:2, dropdown:2, tooltip:1,
    callbacks:audio.length, late_callbacks:late, device_xrun:'NotRun', auxiliary_composition:'NotRun',
    native_terminal_hardware_source:'NotInstrumented', native_dock_pass:false};
}

async function command(dir) {
  async function read(name,max,want) {
    const data=[], h=createHash('sha256');
    for await (const row of records(join(dir,name),false,h)) {
      check(data.length<max,'oversize '+name);
      data.push(row);
    }
    if (want!==undefined) check(digest(want) && h.digest('hex')===want,'foreign '+name+' trace');
    return data;
  }
  const manifest=await read('functional.jsonl',keys.length);
  const source=manifest.find(r=>r.sub==='native-popup-source')?.metrics;
  const wasapi=manifest.find(r=>r.sub==='wasapi')?.metrics;
  check(source && wasapi && digest(wasapi.samples_sha256),'missing artifact digests');
  const ledger=await read('native-popup.jsonl',13,source.fixture_rows_sha256);
  const child=await read('child-input.jsonl',16384,source.child_rows_sha256);
  const audio=await read('audio.jsonl',45188,wasapi.samples_sha256);
  return auditNativePopups(manifest,ledger,child,audio);
}
if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-functional-native-popups.mjs OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await command(process.argv[2])));
  } catch (e) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:e.message}));
    process.exitCode=1;
  }
}
