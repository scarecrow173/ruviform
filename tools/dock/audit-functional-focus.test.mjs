import { test } from 'node:test';
import assert from 'node:assert/strict';
import { auditFocus } from './audit-functional-focus.mjs';

function sample() {
  const pid=2,dock=3,editor=4,aux=9,session={slot:2,generation:3};
  const row=(sub,metrics,verdict='Pass')=>({case:'VST3',requirement:'Required',sub,metrics,verdict});
  const pose=(seq,qpc,event=0)=>{
    const wgc={child:editor,generation:1,seq,event,kind:event,qpc};
    return {pid,wgc,display:{pid:8,dock,source:'independent-screen-pixels',token:{...wgc},qpc:qpc+1}};
  };
  const op=(i,q,wm,relay=false)=>row('op-'+i,{...pose(i+2,q,Number(relay)),operation:i,
    hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:wm>=0x200?2:1,relay,wm,child_pointer:null,gui_session:session,wgc_generation:1,wgc_seq:i,received_qpc:q-1});
  const records=[
    row('identity',{abi:'vst3',mode:'focus',host_pid:1,native_dock_pass:false,
      exe_sha256:'0'.repeat(64),fixture_sha256:'1'.repeat(64),runner_sha256:'2'.repeat(64)}),
    row('focus-start',{...pose(1,30),session}),
    row('host-focus',{...pose(2,40),input_qpc:[33,34,35,36],hardware:[false,false,false,false],
      input_origin:Array(4).fill('injected-sendinput'),origin_id:[2,2,2,2],device_type:[2,2,1,1],foreground:aux,
      focus:aux,host_hwnd:aux,child_focus_off:true,child_key_absent:true}),
    op(1,50,0x201),op(2,60,0x202),op(3,70,0x100,true),op(4,80,0x101,true),
    row('dock-focus',{pid,dock,editor,foreground:dock,child_focus:editor,aux_gone:true}),
    row('popup-controls',{...pose(7,100,1),editor,container:13,trigger:'explicit-fixture-command',
      popups:[{kind:'dialog',hwnd:91,owner:13,observed_pid:pid,center_hit:true,screen_green:0.96,destroyed:true},
        {kind:'child-window',hwnd:92,owner:editor,observed_pid:pid,center_hit:false,screen_green:null,destroyed:true}]}),
    row('wasapi',{period_frames:480,sample_count:12,samples_file:'audio.jsonl',reason:'cancelled'},'NotRun'),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
  ];
  const audio=Array.from({length:12},(_,i)=>({seq:i,frames:480,submitted:480*i,
    start_qpc:20+10*i,end_qpc:24+10*i,
    legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  return [records,audio];
}

test('distinguishes an injected focus round trip from synthetic popup controls and Dock acceptance',()=>{
  assert.deepEqual(auditFocus(...sample()),{verdict:'Vst3FocusControlsObserved',input_dock_edges:4,
    popup_controls:2,callbacks:12,popup_real_gesture:'NotRun',device_xrun:'NotRun',native_dock_pass:false});
});
for(const [name,edit] of [
  ['host key leak',r=>r[2].metrics.child_key_absent=false],
  ['not foreground',r=>r[2].metrics.foreground=123],
  ['false child focus',r=>r[7].metrics.child_focus=123],
  ['focus-click spuriously delivered',r=>r[3].metrics.relay=true],
  ['physical key claimed',r=>r[5].metrics.hardware=true],
  ['mouse input reported as keyboard',r=>r[3].metrics.device_type=1],
  ['key input reported as mouse',r=>r[5].metrics.device_type=2],
  ['host input origin rows missing',r=>r[2].metrics.input_origin=[]],
  ['host origin rows missing',r=>r[2].metrics.origin_id=[]],
  ['host device rows missing',r=>r[2].metrics.device_type=[]],
  ['host control device order wrong',r=>r[2].metrics.device_type=[1,1,2,2]],
  ['retired visual frame',r=>r[6].metrics.wgc.generation++],
  ['popup belongs to wrong process',r=>r[8].metrics.popups[1].observed_pid=97],
  ['orphan popup',r=>r[8].metrics.popups[0].destroyed=false],
  ['popup occluded',r=>r[8].metrics.popups[0].center_hit=false],
  ['popup HWND but no visible pixels',r=>r[8].metrics.popups[0].screen_green=0],
  ['separate popup type missing',r=>r[8].metrics.popups.pop()],
  ['incorrectly labels popup as input initiated',r=>r[8].metrics.trigger='input'],
  ['foreign audio',(_,a)=>a[9].legs[0].output='sibling'],
]) test('rejects '+name,()=>{
  const [r,a]=sample();edit(r,a);
  assert.throws(()=>auditFocus(r,a));
});
