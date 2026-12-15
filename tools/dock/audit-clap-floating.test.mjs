import { test } from 'node:test';
import assert from 'node:assert/strict';
import { floating } from './audit-clap-floating.mjs';

function model() {
  const rows=[],child=[];
  const add=(sub,metrics,verdict='Pass')=>rows.push({case:'CLAP',sub,metrics,verdict,requirement:'Required'});
  const host=7,pid=12,editor=21,container=30,handle=[3,1];
  const optics=(count,seq,tick)=>{
    const token={generation:1,child:editor,event:count,kind:count?3:0,seq,qpc:tick};
    return {pid,wgc:token,display:{source:'independent-floating-pixels',pid:15,
      token:{...token,seq:seq+1,qpc:tick+1},observed_qpc:tick+2},relay:false};
  };
  add('identity',{abi:'clap',fixture_id:'org.ruviform-test.clap-test-editor',editor_class:'RuviformClapTestEditor',
    host_pid:host,exe_sha256:'d'.repeat(64),fixture_sha256:'2'.repeat(64),runner_sha256:'3'.repeat(64),
    native_dock_pass:false});
  add('floating-start',{...optics(0,1,100),container,editor,size:[704,512],handle});
  for (let i=1;i<=2;i++) {
    const entry={event:i,hwnd:editor,pid,kind:3,root:container,foreground:container,hardware:false,
      origin_id:2,device_type:2,generation:1,msg:i===1?0x0201:0x0202,wp:i===1?1:0,
      lp:330+200*65536,qpc:(i+1)*100-10};
    child.push({...entry});
    add(i===1?'floating-down':'floating-up',{...optics(i,1+i*20,(i+1)*100),child:entry,route:'floating-direct'});
  }
  const audio=Array.from({length:50},(_,i)=>({seq:i,submitted:i*480,frames:480,start_qpc:i*10+1,end_qpc:i*10+5,
    legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  add('wasapi',{owner_pid:pid,owner_handle:[...handle],host_pid:host,backend:'wasapi-shared',rate:48000,channels:2,
    device_xruns:null,underruns:null,samples_file:'audio.jsonl',reason:'cancelled',period_frames:480,warmup:8,sample_count:audio.length},'NotRun');
  add('floating-teardown',{endpoint_returned:true,capture_joined:true,gui_closed:true,dock_created:false});
  add('cleanup',{pid,pid_gone:true,destroyed:true,old_handle_rejected:true,wgc_clean:true});
  return {rows,child,audio,at:k=>rows.find(r=>r.sub===k).metrics};
}

test('real provenance shape binds separate Floating optics, injected events and callbacks, not Docked or xrun',()=>{
  const f=model();
  assert.deepEqual(floating(f.rows,f.child,f.audio),{verdict:'ClapDirectFloatingObserved',operations:2,
    callbacks:50,device_xrun:'NotRun',native_dock_pass:false});
});
for (const [why,edit] of Object.entries({
  'unowned foreground': f=>{f.child[0].foreground=99;f.at('floating-down').child.foreground=99;},
  'physical pointer': f=>{for(const x of [f.child[1],f.at('floating-up').child]) {
    x.hardware=true;x.origin_id=1;
  }},
  'PostMessage pointer has no OS origin': f=>{for(const x of [f.child[1],f.at('floating-up').child]) {
    x.origin_id=0;x.device_type=0;
  }},
  'foreign child root': f=>f.child[1].root++,
  'forwarded key or pointer':f=>f.at('floating-up').relay=true,
  'extra release': f=>f.child.push(f.child[1]),
  'covered cursor sample': f=>{f.child[0].lp=1;f.at('floating-down').child.lp=1;},
  'VST3 attribution':f=>f.at('identity').abi='vst3',
  'stale desktop snapshot': f=>f.at('floating-up').display.token.qpc=50,
  'host reads its own desktop':f=>f.at('floating-down').display.pid=f.at('identity').host_pid,
  'borrowed audio handle':f=>f.at('wasapi').owner_handle=[1,1],
  'substituted audio':f=>f.audio[5].legs[0].status='SubmitDropped',
  'fake xrun count':f=>f.at('wasapi').device_xruns=0,
  'capture not closed':f=>f.at('floating-teardown').capture_joined=false,
  'using a dock':f=>f.at('floating-teardown').dock_created=true,
  'old child survived':f=>f.at('cleanup').pid_gone=false,
})) test('reject '+why,()=>{
  const f=model();edit(f);
  assert.throws(()=>floating(f.rows,f.child,f.audio));
});
