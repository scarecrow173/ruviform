import { test } from 'node:test';
import assert from 'node:assert/strict';
import { auditFloating } from './audit-functional-floating.mjs';

function sample() {
  const host_pid=3,pid=4,editor=5,container=6;
  const row=(sub,metrics,verdict='Pass')=>({case:'VST3',requirement:'Required',sub,metrics,verdict});
  const view=(n,qpc)=>{
    const t={child:editor,generation:1,event:n,kind:n===0?0:3,seq:n*3+1,qpc};
    return {pid,wgc:t,display:{source:'independent-floating-pixels',pid:7,observed_qpc:qpc+2,
      token:{...t,seq:t.seq+1,qpc:qpc+1}}};
  };
  const edge=(i)=>({seq:i,hwnd:editor,msg_id:i===1?'0x0201':'0x0202',hardware:false,
    origin_id:2,device_type:2,qpc:30+i*12,foreground:container,root:container,lp:'0x00700200',
    wp:i===1?'0x00000001':'0x00000000'});
  const rows=[
    row('identity',{abi:'vst3',mode:'floating-control',native_dock_pass:false,host_pid,
      fixture_sha256:'a'.repeat(64),runner_sha256:'b'.repeat(64),exe_sha256:'c'.repeat(64)}),
    row('floating-start',{...view(0,32),editor,container,editor_size:[704,512],session:{slot:4,generation:6}}),
    row('floating-down',{...view(1,44),event:edge(1),relay:false,route:'floating-direct'}),
    row('floating-up',{...view(2,56),event:edge(2),relay:false,route:'floating-direct'}),
    row('wasapi',{period_frames:480,sample_count:12,samples_file:'audio.jsonl',reason:'cancelled'},'NotRun'),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
  ];
  const audio=Array.from({length:12},(_,i)=>({seq:i,frames:480,submitted:480*i,
    start_qpc:20+10*i,end_qpc:24+10*i,legs:[{status:'Observed',stimulus:'primary',output:'primary',
      stimulus_block:i+8,output_block:i+6}]}));
  return [rows,audio,[edge(1),edge(2)]];
}
test('later independent screen marker can identify the same directly delivered event',()=>{
  assert.deepEqual(auditFloating(...sample()),{verdict:'Vst3FloatingControlsObserved',injected_edges:2,
    callbacks:12,device_xrun:'NotRun',native_dock_pass:false});
});
for(const [name, fn] of [
  ['physical origin claimed',(r,_,raw)=>{for(const x of [r[2].metrics.event,raw[0]]) {
    x.hardware=true;x.origin_id=1;
  }}],
  ['PostMessage input has no OS origin',(r,_,raw)=>{for(const x of [r[2].metrics.event,raw[0]]) {
    x.origin_id=0;x.device_type=0;
  }}],
  ['record detached from raw ledger',(_,__,raw)=>raw[0].qpc--],
  ['old screen paint',r=>r[3].metrics.display.token.seq=1],
  ['distinct input event',r=>r[3].metrics.display.token.event=1],
  ['another fixture window',r=>r[3].metrics.display.token.child=97],
  ['replayed host input',r=>r[2].metrics.relay=true],
  ['duplicate mouse button',(_,__,raw)=>raw.push(raw[0])],
  ['bad position',r=>r[2].metrics.event.lp='0xffffffff'],
  ['audio ran after but not before the first view',r=>r[1].metrics.wgc.qpc=1],
]) test('rejects '+name,()=>{
  const [r,a,c]=sample(); fn(r,a,c);
  assert.throws(()=>auditFloating(r,a,c));
});
