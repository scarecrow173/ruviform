import { test } from 'node:test';
import assert from 'node:assert/strict';
import { functional } from './audit-clap-functional.mjs';

function fixture() {
  const id = {abi:'clap',fixture_id:'org.ruviform-test.clap-test-editor',editor_class:'RuviformClapTestEditor',
    host_pid:70,fixture_sha256:'1'.repeat(64),runner_sha256:'a'.repeat(64),exe_sha256:'e'.repeat(64),
    native_dock_pass:false};
  const rows=[], child=[], audio=[];
  const add=(sub,metrics,verdict='Pass')=>rows.push({case:'CLAP',sub,metrics,verdict,requirement:'Required'});
  add('identity',id);
  let tick=10, seq=0, event=0, kind=0, generation=1, container=8, editor=9, dock=37, focus=0, pop=0;
  const pid=12, hs={handle_slot:0,handle_generation:1};
  const optics=()=>{
    const t={child:editor,generation,seq:++seq,event,kind,qpc:tick+3};
    return {pid,editor,container,wgc_route:generation+200,wgc_seq:seq,wgc:t,
      display:{source:'independent-screen-pixels',pid:71,dock,token:{...t},qpc:tick+4}};
  };
  const initial='5243453100000000ffffffff', marked='5243453110325476efcdab89';
  add('baseline',{...hs,...optics(),gui:'old',wire:17,initial});
  const plan=[
    ['control-down',513],['control-up',514],['focus',null,2,7],
    ['click-down',513,3],['click-up',514,3],['drag-down',513,3],
    ['drag-move',512,3],['drag-up',514,3],['key-down',256,1,0,68],['key-up',257,0,0,68],
    ['popup-key-down',256,1,0,80],['popup-key-up',257,0,0,80],
    ['popup-open',null,2],['popup-close',null,2],['bookmark',null,2],['reopen'],
    ['resized-down',513,3],['resized-up',514,3],['restore',null,2]
  ];
  for (const [name,wm,k=0,msg=0,vk=0] of plan) {
    tick+=20;
    if (name==='reopen') {
      seq=0;event=0;kind=0;generation++;container=18;editor=19;dock=47;
      add(name,{...optics(),gui:'new',size:[704,512],saved:marked,stale_wgc:1,stale_keys:2});
      continue;
    }
    const stimulus={};
    if (wm!==null) {
      Object.assign(stimulus,{hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:wm>=512?2:1,relay:!name.startsWith('control-'),wm,vk,qpc:tick});
      if (wm>=512) {
        const x=name.startsWith('resized-')?671:(wm===512?95:22);
        Object.assign(stimulus,{client:[x,40],container_client:[x,40],editor_client:[x,40]});
        if (stimulus.relay) stimulus.child_lparam=x+65536*40;
      }
      if (vk) {
        const key=vk===68 ? '0064:0044:0000' : '0070:0050:0000';
        stimulus.child_title='rvf-test-editor-attach-1|kd:'+key+(wm===257 ? ',ku:'+key : '');
      }
    }
    if (name==='focus') { focus=tick-1;stimulus.click_qpc=focus; }
    if (name==='click-down') stimulus.qpc=focus;
    if (name==='popup-key-down') pop=tick;
    if (name==='popup-open') Object.assign(stimulus,{key_qpc:pop,hwnd:32,size:[200,100]});
    if (name==='popup-close') Object.assign(stimulus,{hwnd:32,gone:true});
    if (name==='bookmark') stimulus.saved=marked;
    if (name==='restore') stimulus.saved=initial;
    let raw=null;
    if (k) {
      kind=k;event++;
      raw={pid,hwnd:editor,generation,event,kind,qpc:tick+2,msg:wm>=512?wm:msg,
        lp:stimulus.child_lparam??0,wp:Number(wm>=512 && wm!==514)};
      child.push({...raw});
    }
    const m={...hs,...optics(),stimulus,child:raw};
    if (name==='popup-open' || name==='popup-close')
      Object.assign(m.display,{popup:name==='popup-open'?'open':'closed',popup_point:[320,170]});
    add(name,m);
  }
  for (let i=0;i<500;i++) audio.push({
    seq:i,frames:480,submitted:480*i,start_qpc:i+1,end_qpc:i+1,
    legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]
  });
  add('wasapi',{pid,...hs,period_frames:480,samples_file:'audio.jsonl',sample_count:audio.length,reason:'cancelled'},'NotRun');
  add('teardown',{endpoint_returned:true,wgc_stopped:true,windows_gone:true,registered:2,released:2});
  add('cleanup',{pid,destroyed:true,pid_gone:true,old_handle_rejected:true,wgc_clean:true});
  return {rows,audio,child,at:name=>rows.find(r=>r.sub===name).metrics};
}

test('joined CLAP injected operations pass without xrun or product-adoption claims',()=>{
  const {rows,audio,child}=fixture();
  assert.deepEqual(functional(rows,audio,child),{
    verdict:'ClapFunctionalControlsObserved',injected_operations:13,callbacks:500,device_xrun:'NotRun',native_dock_pass:false
  });
});

test('wrong ABI, untouched native state, stale frame and observer are rejected',()=>{
  for (const change of [
    f=>f.rows[1].case='VST3', f=>f.at('identity').fixture_id='test_editor',
    f=>f.at('key-up').stimulus.child_title='unrelated',
    f=>f.at('drag-down').stimulus.device_type=1,
    f=>f.at('key-down').stimulus.device_type=2,
    f=>f.at('drag-up').display.pid=12, f=>f.at('drag-up').display.token.qpc--,
    f=>f.at('reopen').stale_wgc=0,
    f=>f.at('resized-down').wgc_route=201,
    f=>f.at('restore').stimulus.saved='5243453110325476efcdab89',
    f=>f.at('popup-open').display.popup='closed'
  ]) {
    const f=fixture();change(f);
    assert.throws(()=>functional(f.rows,f.audio,f.child));
  }
});

test('coordinates, physical input claims and cross-episode callbacks cannot pass',()=>{
  for (const change of [
    f=>f.child[1].lp=1, f=>f.child.splice(0,1), f=>f.child.push({...f.child[0]}),
    f=>f.at('drag-down').stimulus.hardware=true, f=>f.at('resized-down').stimulus.editor_client[0]=638,
    f=>f.at('cleanup').pid_gone=false, f=>f.at('wasapi').handle_generation=99, f=>f.at('teardown').endpoint_returned=false,
    f=>f.audio[2].legs[0].status='Missing',
    f=>f.audio[9].legs[0].output_block=9,
    f=>{f.audio.splice(330);f.at('wasapi').sample_count=330;}
  ]) {
    const f=fixture();change(f);
    assert.throws(()=>functional(f.rows,f.audio,f.child));
  }
});
