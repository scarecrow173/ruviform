import assert from 'node:assert/strict';
import test from 'node:test';
import {auditInputEdges} from './audit-functional-input-edges.mjs';
const d='e'.repeat(64);
const row=(sub,metrics,verdict='Pass')=>({sub,metrics,case:'VST3',requirement:'Required',verdict});
function evidence() {
  const host=16,child=21,dock=36,aux=44,editor=48,generation=6,route_generation=19;
  const optics=(i,event,kind)=>{
    const wgc={child:editor,generation,seq:i+3,event,kind,qpc:100+100*i};
    return {wgc,display:{source:'independent-screen-pixels',pid:72,dock,qpc:wgc.qpc+3,token:{...wgc}},route_generation};
  };
  const raw=['0x0201','0x0200','0x0202'].map((id,i)=>({msg_id:id,msg:'WM',seq:i,hwnd:editor,
    wp:i===2?'0x00000000':'0x00000001',lp:'0x'+(150*65536+[500,550,550][i]).toString(16).padStart(8,'0'),t_ms:10+i}));
  const negative=(i,decision,capture_loss)=>({dock,aux,editor,hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:2,display_size:[640,480],container_size:[640,480],
    editor_size:[640,480],editor_origin:[0,0],release:capture_loss?null:[666,150],
    down:[500,150],move:[666,150],qpc:[i*100+25,i*100+32,i*100+45],
    capture_loss,capture_gone:true,decision,forwarded:0,child_receipts:[],visible:optics(i,1,1)});
  const rows=[
    row('identity',{abi:'vst3',mode:'input-edges',host_pid:host,exe_sha256:d,fixture_sha256:d,runner_sha256:d,native_dock_pass:false}),
    row('input-edges-start',{pid:child,dock,aux,editor,...optics(0,0,0),focus_pair_qpc:[105,107],hardware:[false,false],input_origin:Array(2).fill('injected-sendinput'),origin_id:[2,2],device_type:[2,2]}),
    row('reserved-d',{reserved:true,relay:false,foreground:dock,vk:0x44,injected_pairs:1,edges:[120,150],hardware:[false,false],input_origin:Array(2).fill('injected-sendinput'),origin_id:[2,2],device_type:[1,1],child_abi:'none',visible:optics(1,0,0)}),
    row('forwarded-d',{reserved:false,relay:true,foreground:dock,vk:0x44,injected_pairs:1,edges:[220,250],hardware:[false,false],input_origin:Array(2).fill('injected-sendinput'),origin_id:[2,2],device_type:[1,1],child_abi:'IPlugView',visible:optics(2,1,1)}),
    row('outside-reject',negative(3,'outside x',null)),
    row('capture-loss',negative(4,'capture lost',[aux,440])),
    row('inside-replay',{...negative(5,'inside',null),move:[550,150],release:[550,150],forwarded:3,child_receipts:raw.map(x=>({...x})),visible:optics(5,4,3)}),
    row('wasapi',{period_frames:480,reason:'cancelled',samples_file:'audio.jsonl',sample_count:30},'NotRun'),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
    row('input-edge-source',{child_rows_sha256:d,aux_destroyed:true,capture_gone:true}),
  ];
  const audio=Array.from({length:30},(_,i)=>({seq:i,submitted:i*480,frames:480,start_qpc:90+i*30,
    end_qpc:98+i*30,deadline_qpc:95+i*30,legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  return [rows,raw,audio];
}
test('scope is fixture shortcut and owned capture only, not timing or native Dock',()=>{
  const actual=auditInputEdges(...evidence());
  assert.equal(actual.verdict,'Vst3InputEdgesObserved');
  assert.equal(actual.inside_replay_edges,3);
  assert.equal(actual.late_callbacks,30);
  assert.equal(actual.native_dock_pass,false);
  assert.equal(actual.plugin_side_capture,'NotRun');
});
for(const [name,alter] of [
  ['global shortcut substituted for local reserved D',([m])=>m[2].metrics.vk=0x78],
  ['reserved D leaked to IPlugView',([m])=>m[2].metrics.child_abi='IPlugView'],
  ['shortcut was forwarded twice',([m])=>m[3].metrics.injected_pairs=2],
  ['mouse focus pair reported as keyboard',([m])=>m[1].metrics.device_type=[1,1]],
  ['keyboard shortcut pair reported as mouse',([m])=>m[2].metrics.device_type=[2,2]],
  ['mouse gesture reported as keyboard',([m])=>m[4].metrics.device_type=1],
  ['drag never left Dock',([m])=>m[4].metrics.move=[510,150]],
  ['capture target was not owned',([m])=>m[5].metrics.capture_loss[0]=221],
  ['capture loss was synthetic',([m])=>m[5].metrics.synthetic=true],
  ['partial gesture forwarded',([m])=>m[5].metrics.forwarded=1],
  ['wrong transfer timing',([m])=>m[5].metrics.capture_loss[1]=431],
  ['stale WGC route',([m])=>m[5].metrics.visible.route_generation=20],
  ['physical inside replay claimed',([m])=>m[6].metrics.hardware=true],
  ['raw child mapped edge missing',([,r])=>r.pop()],
  ['wrong raw child coordinate',([,r])=>r[1].lp='0x00000001'],
  ['matching-but-wrong coordinate',([m,r])=>{r[1].lp='0x00000001';m[6].metrics.child_receipts[1].lp=r[1].lp}],
  ['audio was missing',([,,a])=>a[0].legs[0].status='Missing'],
  ['owned capture retained at end',([m])=>m.at(-1).metrics.capture_gone=false],
])test('rejects '+name,()=>{const f=evidence();alter(f);assert.throws(()=>auditInputEdges(...f))});
