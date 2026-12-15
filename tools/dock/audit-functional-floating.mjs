// A direct Windows VST3 positive control, never a composed/Docked result.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, natural, positive, records } from './native-common.mjs';

const steps=['identity','floating-start','floating-down','floating-up','wasapi','cleanup'];
const clean=r=>r && !r.synthetic && !r.mock && !r.simulated && !r.fallback && !r.docked && !r.native_dock_pass;

function view(m,id,base,n) {
  const t=m.wgc,d=m.display, seen=d?.token;
  check(clean(m) && clean(d) && m.pid===base.pid && d.source==='independent-floating-pixels' &&
    positive(d.pid) && d.pid!==id.host_pid && d.pid!==base.pid && positive(d.observed_qpc) &&
    t?.child===base.editor && positive(t.generation) && positive(t.seq) && positive(t.qpc) &&
    t.event===n && t.kind===(n===0?0:3) &&
    ['child','generation','event','kind'].every(k=>seen?.[k]===t[k]) &&
    positive(seen.seq) && seen.seq>=t.seq && positive(seen.qpc) && seen.qpc>=t.qpc &&
    d.observed_qpc>=seen.qpc, 'missing, stale or foreign direct-Floating stimulus on screen');
  return t;
}
function injected(m,base,raw,index) {
  const r=m.event, expected=index===0?'0x0201':'0x0202';
  const e=raw.filter(x=>x.hwnd===base.editor && x.msg_id===expected);
  check(e.length===1 && clean(e[0]) && sendInputMouse(r,base,expected) &&
    ['seq','hwnd','msg_id','qpc','foreground','root','wp','lp','hardware','origin_id','device_type'].every(k=>e[0][k]===r[k]) &&
    r.wp===(index===0?'0x00000001':'0x00000000') &&
    typeof r.lp==='string' && /^0x[0-9a-f]{8}$/.test(r.lp),
  'unqualified injected receipt in the Floating child');
  const xy=Number.parseInt(r.lp,16);
  check((xy&0xffff)<704 && xy>>>16<512, 'Floating coordinates outside the measured editor');
}
function sendInputMouse(r,base,expected) {
  return clean(r) && natural(r.seq) && r.hwnd===base.editor && r.msg_id===expected && positive(r.qpc) &&
    r.foreground===base.container && r.root===base.container && r.hardware===false &&
    r.origin_id===2 && r.device_type===2;
}

export function auditFloating(rows,audio,raw) {
  check(rows.length===steps.length && rows.every((r,i)=>clean(r) && r.case==='VST3' && r.sub===steps[i] &&
    r.requirement==='Required' && r.verdict===(r.sub==='wasapi'?'NotRun':'Pass')),'wrong direct-control ledger');
  const [id,base,down,up,info,cleanup]=rows.map(r=>r.metrics);
  const hashes=[id.fixture_sha256,id.runner_sha256,id.exe_sha256];
  check(id.abi==='vst3' && id.mode==='floating-control' && id.native_dock_pass===false &&
    positive(id.host_pid) && positive(base.pid) && base.pid!==id.host_pid &&
    hashes.every(digest) && new Set(hashes).size===3 &&
    positive(base.container) && positive(base.editor) && base.container!==base.editor &&
    natural(base.session?.slot) && natural(base.session?.generation) &&
    base.editor_size?.[0]===704 && base.editor_size?.[1]===512,'wrong Floating identity');
  const first=view(base,id,base,0);
  let previous=first, stamp=base.display.observed_qpc, seq=-1;
  for(const [i,op] of [down,up].entries()) {
    const t=view(op,id,base,i+1);
    injected(op,base,raw,i);
    check(op.route==='floating-direct' && op.relay===false && t.generation===first.generation &&
      t.seq>previous.seq && t.qpc>=op.event.qpc && op.event.qpc>stamp && op.event.seq>seq,
    'retired attachment or unexpected relay');
    previous=t;
    stamp=op.display.observed_qpc;
    seq=op.event.seq;
  }
  const c=cleanup.cleanup;
  check(c?.closed_once===true && c.destroyed===true && c.pid_gone===true && c.lease_retired===true,
    'direct fixture failed to close');
  const period=info.period_frames;
  check(info.reason==='cancelled' && info.samples_file==='audio.jsonl' && info.sample_count===audio.length &&
    audio.length>8 && natural(period) && period>=256 && period<=512,'no bounded audio trace');
  let end=0;
  for(const [i,r] of audio.entries()) {
    const s=r.legs?.[0];
    check(clean(r) && r.seq===i && r.frames===period && r.submitted===period*i &&
      positive(r.start_qpc) && r.start_qpc>end && positive(r.end_qpc) && r.end_qpc>=r.start_qpc &&
      r.legs?.length===1 && s.status==='Observed' && s.stimulus==='primary' && s.output==='primary' &&
      s.stimulus_block===i+8 && s.output_block===i+6,'missing or cross-routed callback '+i);
    end=r.end_qpc;
  }
  check(audio[0].start_qpc<first.qpc && end>=stamp,'audio does not cover the native click');
  return {verdict:'Vst3FloatingControlsObserved',injected_edges:2,callbacks:audio.length,
    device_xrun:'NotRun',native_dock_pass:false};
}

async function command(dir) {
  const rows=[], audio=[], raw=[], hash=createHash('sha256');
  for await (const r of records(join(dir,'functional.jsonl'))) {
    check(rows.length<steps.length,'surplus direct-control records');
    rows.push(r);
  }
  for await (const r of records(join(dir,'audio.jsonl'),false,hash)) {
    check(audio.length<25000,'unbounded audio evidence');
    audio.push(r);
  }
  for await (const r of records(join(dir,'child-input.jsonl'))) {
    check(raw.length<16384,'unbounded child ledger');
    raw.push(r);
  }
  check(hash.digest('hex')===rows.find(r=>r.sub==='wasapi')?.metrics?.samples_sha256,'foreign WASAPI trace');
  return auditFloating(rows,audio,raw);
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-functional-floating.mjs OUTPUT_DIRECTORY');
    console.log(JSON.stringify(await command(process.argv[2])));
  } catch(error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode=1;
  }
}
