// Audit same-Dock fixture shortcut arbitration and Win32 capture-loss negatives.
// Product global hotkeys, plugin-side capture, mixed DPI and IME remain separate.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceType, natural, positive, records } from './native-common.mjs';

const keys=['identity','input-edges-start','reserved-d','forwarded-d','outside-reject',
  'capture-loss','inside-replay','wasapi','cleanup','input-edge-source'];
const clear=x=>x&&typeof x==='object'&&!x.synthetic&&!x.simulated&&!x.mock&&!x.fallback&&!x.native_dock_pass;
const fields=['child','generation','seq','event','kind','qpc'];
const rawFields=['hwnd','seq','msg','msg_id','lp','wp','t_ms'];
const match=(a,b,f)=>f.every(k=>a?.[k]===b?.[k]);
const pair=(x,test)=>Array.isArray(x)&&x.length===2&&x.every(test);
const injectedPair=(r,wm)=>pair(r.hardware,x=>x===false)&&pair(r.input_origin,x=>x==='injected-sendinput')&&
  pair(r.origin_id,x=>x===2)&&pair(r.device_type,x=>x===inputDeviceType(wm));

export function auditInputEdges(rows,raw,audio) {
  check(rows.length===keys.length&&rows.every((x,i)=>clear(x)&&clear(x.metrics)&&x.case==='VST3'&&
    x.requirement==='Required'&&x.sub===keys[i]&&x.verdict===(x.sub==='wasapi'?'NotRun':'Pass')),
  'incomplete injected input-edge manifest');
  const [id,base,reserved,forwarded,outside,loss,inside,dev,clean,source]=rows.map(x=>x.metrics);
  const host=id.host_pid,child=base.pid,dock=base.dock,aux=base.aux,editor=base.editor;
  check(id.abi==='vst3'&&id.mode==='input-edges'&&id.native_dock_pass===false&&
    [id.exe_sha256,id.runner_sha256,id.fixture_sha256].every(digest)&&
    [host,child,dock,aux,editor,base.route_generation].every(positive)&&host!==child&&
    new Set([dock,aux,editor]).size===3,'input experiment source identity missing');
  const state=(r,event,kind)=>{
    const t=r?.wgc,d=r?.display;
    check(clear(r)&&clear(t)&&clear(d)&&clear(d.token)&&d.source==='independent-screen-pixels'&&
      r.route_generation===base.route_generation&&t.child===editor&&positive(t.generation)&&
      positive(t.qpc)&&positive(t.seq)&&t.event===event&&t.kind===kind&&d.dock===dock&&
      match(t,d.token,fields)&&positive(d.pid)&&d.pid!==host&&d.pid!==child&&
      positive(d.qpc)&&d.qpc>=t.qpc,'independent C2 marker missing or wrong route');
    return t;
  };
  let prev=state(base,0,0), after=base.display.qpc;
  const first=prev.qpc, focus=base.focus_pair_qpc;
  check(pair(focus,positive)&&focus[0]>after&&focus[1]>focus[0]&&injectedPair(base,0x201),'no injected focus pair');
  after=focus[1];
  const advance=(r,event,kind,latest)=>{
    const t=state(r,event,kind);
    check(t.seq>prev.seq&&t.qpc>latest&&t.generation===prev.generation,'stale C2 token');
    prev=t; after=r.display.qpc;
  };
  for (const [i,r] of [reserved,forwarded].entries()) {
    const isReserved=i===0, e=r.edges;
    check(r.reserved===isReserved&&r.relay===!isReserved&&r.foreground===dock&&r.vk===0x44&&
      r.injected_pairs===1&&r.child_abi===(isReserved?'none':'IPlugView')&&injectedPair(r,0x100)&&
      pair(e,positive)&&e[0]>after&&e[1]>e[0],'same Dock did not reserve/route the injected D');
    advance(r.visible,i,i,e[1]);
  }
  check(Array.isArray(raw)&&raw.every((r,i)=>clear(r)&&natural(r.seq)&&r.seq>(raw[i-1]?.seq??-1)),
    'ambiguous raw child input');
  const bySeq=new Map(raw.map(r=>[r.seq,r]));
  for (const [i,r] of [outside,loss,inside].entries()) {
    const expected=['outside x','capture lost','inside'][i], e=r.qpc, dim=r.display_size;
    const move=r.move, p=r.down;
    const within=([x,y])=>x>=0&&y>=0&&x<dim[0]&&y<dim[1];
    check(r.dock===dock&&r.aux===aux&&r.editor===editor&&r.hardware===false&&
      r.input_origin==='injected-sendinput'&&r.origin_id===2&&r.device_type===inputDeviceType(0x201)&&
      pair(dim,positive)&&pair(r.container_size,positive)&&pair(r.editor_size,positive)&&
      pair(r.editor_origin,Number.isSafeInteger)&&pair(p,Number.isSafeInteger)&&pair(move,Number.isSafeInteger)&&within(p)&&
      (i===1?r.release===null:pair(r.release,Number.isSafeInteger)&&(i===2?within(r.release):r.release[0]>=dim[0]))&&
      (i===2?within(move)&&move[0]-p[0]>=32:move[0]>=dim[0])&&
      Array.isArray(e)&&e.length===3&&e.every(positive)&&e[0]>after&&e[1]>e[0]&&e[2]>e[1]&&
      r.capture_gone===true&&r.decision===expected&&r.forwarded===(i===2?3:0),
    'wrong or unproved owned-window gesture/control');
    if (i===1) {
      const change=r.capture_loss;
      check(pair(change,positive)&&change[0]===aux&&change[1]>=e[1]&&change[1]<e[2],
        'real capture change did not target the owned auxiliary HWND');
    } else check(r.capture_loss===null,'unexpected capture change');
    const samples=r.child_receipts;
    check(Array.isArray(samples)&&samples.length===(i===2?3:0),'partial gesture leaked or replay missing');
    if (i===2) samples.forEach((s,j)=>{
      const at=[p,move,r.release][j];
      const xy=at.map((coordinate,k)=>Math.floor(coordinate*r.container_size[k]/dim[k])-r.editor_origin[k]);
      const lp='0x'+(xy[0]+xy[1]*65536).toString(16).padStart(8,'0');
      check(xy.every((c,k)=>natural(c)&&c<r.editor_size[k]&&c<=32767)&&s.lp===lp&&
        clear(s)&&s.hwnd===editor&&positive(s.t_ms)&&natural(s.seq)&&
        s.seq>(samples[j-1]?.seq??-1)&&s.msg_id===['0x0201','0x0200','0x0202'][j]&&
        s.wp===(j===2?'0x00000000':'0x00000001')&&/^0x[0-9a-f]{8}$/.test(s.lp)&&
        match(s,bySeq.get(s.seq),rawFields),'missing exact ordered raw inside replay');
    });
    advance(r.visible,i===2?4:1,i===2?3:1,e[2]);
  }
  check(digest(source.child_rows_sha256)&&source.aux_destroyed===true&&source.capture_gone===true&&
    clean.cleanup?.closed_once===true&&clean.cleanup?.destroyed===true&&
    clean.cleanup?.pid_gone===true&&clean.cleanup?.lease_retired===true,'fixture or capture leaked');
  const n=dev.period_frames;
  check(dev.reason==='cancelled'&&dev.samples_file==='audio.jsonl'&&positive(n)&&n>=256&&n<=512&&
    audio.length>8&&audio.length===dev.sample_count,'same-instance callback evidence missing');
  let end=0,late=0;
  for(const [i,r] of audio.entries()) {
    const l=r.legs?.[0];
    check(clear(r)&&clear(l)&&r.seq===i&&r.frames===n&&r.submitted===i*n&&
      positive(r.start_qpc)&&r.start_qpc>end&&positive(r.end_qpc)&&r.end_qpc>=r.start_qpc&&
      positive(r.deadline_qpc)&&r.legs.length===1&&l.status==='Observed'&&
      l.stimulus==='primary'&&l.output==='primary'&&l.stimulus_block===i+8&&l.output_block===i+6,
    'unobserved or cross-routed callback '+i);
    late+=Number(r.end_qpc>r.deadline_qpc); end=r.end_qpc;
  }
  check(audio[0].start_qpc<first&&end>=after,'callbacks did not span C2 controls');
  return {verdict:'Vst3InputEdgesObserved',reserved_shortcut_pairs:1,forwarded_shortcut_pairs:1,
    owned_drag_out_rejected:true,owned_capture_loss_rejected:true,inside_replay_edges:3,
    callbacks:audio.length,late_callbacks:late,plugin_side_capture:'NotRun',
    device_xrun:'NotRun',native_dock_pass:false};
}

async function read(dir,name,max,d) {
  const h=createHash('sha256'), rows=[];
  for await(const r of records(join(dir,name),false,h)) {
    check(rows.length<max,'oversized '+name); rows.push(r);
  }
  if(d!==null)check(digest(d)&&h.digest('hex')===d,'foreign or unhashed '+name);
  return rows;
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-functional-input-edges.mjs OUTPUT_DIRECTORY');
    const dir=process.argv[2], m=await read(dir,'functional.jsonl',keys.length,null);
    const source=m.find(x=>x.sub==='input-edge-source')?.metrics, audio=m.find(x=>x.sub==='wasapi')?.metrics;
    check(source&&audio&&digest(source.child_rows_sha256)&&digest(audio.samples_sha256),'missing artifact hashes');
    console.log(JSON.stringify(auditInputEdges(m,
      await read(dir,'child-input.jsonl',16384,source.child_rows_sha256),
      await read(dir,'audio.jsonl',45188,audio.samples_sha256))));
  } catch (e) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:e.message}));
    process.exitCode=1;
  }
}
