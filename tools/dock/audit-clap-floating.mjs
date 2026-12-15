// Direct Floating positive control; do not use it as a Native Dock pass.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check,digest,natural,positive,records } from './native-common.mjs';

const order=['identity','floating-start','floating-down','floating-up','wasapi','floating-teardown','cleanup'];
const real=o=>o && !o.mock && !o.simulated && !o.synthetic && !o.native_dock_pass && !o.docked && !o.fallback;
const same=(a,b)=>a && b && Object.keys(a).length===Object.keys(b).length && Object.entries(a).every(([k,v])=>b[k]===v);
const validHandle=h=>Array.isArray(h) && h.length===2 && h.every(natural);

export function floating(rows,child,audio) {
  check(rows.length===order.length && rows.every((r,i)=>real(r) && real(r.metrics)
    && r.case==='CLAP' && r.requirement==='Required' && r.sub===order[i]
    && r.verdict===(r.sub==='wasapi'?'NotRun':'Pass')), 'not a complete real CLAP Floating record');
  const [id,base,down,up,info,release,cleanup]=rows.map(r=>r.metrics);
  const hashes=[id.exe_sha256,id.fixture_sha256,id.runner_sha256];
  check(id.abi==='clap' && id.fixture_id==='org.ruviform-test.clap-test-editor'
    && id.editor_class==='RuviformClapTestEditor' && id.native_dock_pass===false
    && hashes.every(digest) && new Set(hashes).size===3 && positive(id.host_pid)
    && positive(base.pid) && base.pid!==id.host_pid && positive(base.editor) && positive(base.container)
    && base.editor!==base.container && base.size?.join(',')==='704,512' && validHandle(base.handle),
  'wrong owner, size or artifact');
  const ticks=[];
  for (const [i,m] of [base,down,up].entries()) {
    const t=m.wgc, seen=m.display, st=seen?.token, prior=ticks.at(-1);
    check(real(m) && real(t) && real(seen) && real(st) && m.pid===base.pid && m.relay===false
      && t.child===base.editor && positive(t.generation) && positive(t.seq) && positive(t.qpc)
      && t.event===i && t.kind===(i===0?0:3)
      && seen.source==='independent-floating-pixels' && positive(seen.pid)
      && seen.pid!==base.pid && seen.pid!==id.host_pid && positive(seen.observed_qpc)
      && ['generation','child','event','kind'].every(k=>st[k]===t[k]) && positive(st.seq) && st.seq>=t.seq
      && positive(st.qpc) && st.qpc>=t.qpc && seen.observed_qpc>=st.qpc
      && (!prior || (t.seq>prior.wgc.seq && t.generation===prior.wgc.generation
        && t.qpc>prior.wgc.qpc && seen.observed_qpc>prior.display.observed_qpc)),
    'stale, relayed or non-independent Floating pixels '+i);
    if (i) {
      const c=m.child, x=c?.lp&0xffff, y=c?.lp>>>16;
      check(child.length===2 && same(c,child[i-1]) && real(c) && c.hardware===false && c.origin_id===2 &&
        c.device_type===2 && m.route==='floating-direct'
        && c.msg===(i===1?0x0201:0x0202) && c.wp===(i===1?1:0) && c.event===i && c.kind===3
        && c.pid===base.pid && c.hwnd===base.editor && c.root===base.container && c.foreground===base.container
        && c.generation===t.generation && natural(c.lp) && c.lp<=0xffffffff &&
        x>=192 && x<704 && y>=96 && y<512 && positive(c.qpc) && c.qpc<=t.qpc
        && c.qpc>prior.display.observed_qpc,
      'missing injected origin, owned child or coordinates '+i);
    }
    ticks.push(m);
  }
  check(release.endpoint_returned===true && release.capture_joined===true && release.gui_closed===true
    && release.dock_created===false && cleanup.pid===base.pid && cleanup.pid_gone===true
    && cleanup.destroyed===true && cleanup.old_handle_rejected===true && cleanup.wgc_clean===true,
  'incomplete Floating resource recovery');
  const n=info.period_frames;
  check(info.owner_pid===base.pid && validHandle(info.owner_handle) && info.owner_handle.every((x,i)=>x===base.handle[i])
    && info.host_pid===id.host_pid && info.backend==='wasapi-shared' && info.rate===48000 && info.channels===2
    && n>=256 && n<=512 && natural(n) && info.device_xruns===null && info.underruns===null
    && info.samples_file==='audio.jsonl' && info.reason==='cancelled' && info.warmup===8 && info.sample_count===audio.length && audio.length>8,
  'unbound or incomplete real WASAPI callback trace');
  let prev=0;
  for (const [i,r] of audio.entries()) {
    const leg=r.legs?.[0];
    check(real(r) && real(leg) && r.legs.length===1 && r.seq===i && r.submitted===n*i && r.frames===n
      && positive(r.start_qpc) && r.start_qpc>prev && positive(r.end_qpc) && r.end_qpc>=r.start_qpc
      && leg.status==='Observed' && leg.stimulus==='primary' && leg.output==='primary'
      && leg.stimulus_block===i+8 && leg.output_block===i+6, 'missing or borrowed callback '+i);
    prev=r.end_qpc;
  }
  check(audio[0].start_qpc<base.wgc.qpc && prev>up.display.observed_qpc,'WASAPI does not bracket both events');
  return {verdict:'ClapDirectFloatingObserved',operations:2,callbacks:audio.length,device_xrun:'NotRun',native_dock_pass:false};
}

async function bounded(file,max,hash) {
  const xs=[];
  for await (const row of records(file,false,hash)) {
    check(xs.length<max,'unexpected extra evidence file data');
    xs.push(row);
  }
  return xs;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-clap-floating.mjs NEW_OUTPUT_DIRECTORY');
    const dir=process.argv[2], h=createHash('sha256');
    const rows=await bounded(join(dir,'floating-clap.jsonl'),order.length);
    const raw=await bounded(join(dir,'child-input.jsonl'),2);
    const audio=await bounded(join(dir,'audio.jsonl'),25000,h);
    check(h.digest('hex')===rows.find(r=>r.sub==='wasapi')?.metrics?.samples_sha256,'wrong raw WASAPI digest');
    console.log(JSON.stringify(floating(rows,raw,audio)));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode=1;
  }
}
