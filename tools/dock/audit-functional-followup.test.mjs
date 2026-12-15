import { test } from 'node:test';
import assert from 'node:assert/strict';
import { auditReopen } from './audit-functional-followup.mjs';

function fixture() {
  const pid=35, host=8, editor=80;
  const before={slot:0,generation:4}, after={slot:0,generation:5};
  const initial='e'.repeat(64), saved='d'.repeat(64);
  const row=(sub,metrics,verdict='Pass')=>({case:'VST3',requirement:'Required',sub,metrics,verdict});
  const token=(seq,event,qpc,generation=2,child=editor)=>({child,generation,seq,event,kind:event?3:0,qpc});
  const image=(t,dock=20)=>({pid,wgc:t,display:{pid:49,dock,source:'independent-screen-pixels',token:{...t},qpc:t.qpc+4}});
  const click=(i,qpc)=>row('op-'+i,{
    ...image(token(i+2,i,qpc)),operation:i,hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:2,relay:true,wm:0x200+i,
    received_qpc:qpc-4,gui_session:after,wgc_generation:3,wgc_seq:20+i,
    client:[531,183],container_client:[522,150],
    child_pointer:{seq:i+13,x:520,y:149,held:i===1},
  });
  const rows=[
    row('identity',{abi:'vst3',mode:'reopen',host_pid:host,fixture_sha256:'a'.repeat(64),
      runner_sha256:'b'.repeat(64),exe_sha256:'c'.repeat(64),native_dock_pass:false}),
    row('before-reopen',{...image(token(100,0,50,1,76),18),handle:{slot:0,generation:7},
      session:before,wgc_generation:2,state_source:'inert-fixture-parameter',
      initial_sha256:initial,saved_nondefault_sha256:saved}),
    row('reopened',{...image(token(2,0,68)),session:after,editor,editor_size:[704,512],
      wgc_generation:3,after_close_sha256:saved,before_restore_sha256:initial,
      after_restore_sha256:saved,stale_frames_rejected:1,stale_keys_rejected:2}),
    click(1,82),click(2,94),
    row('restored-initial',{pid,qpc:108,last_child_qpc:94,after_click_sha256:saved,restored_initial_sha256:initial}),
    row('wasapi',{period_frames:480,sample_count:12,samples_file:'audio.jsonl',reason:'cancelled'},'NotRun'),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
  ];
  const audio=Array.from({length:12},(_,i)=>({seq:i,frames:480,submitted:480*i,
    start_qpc:10+10*i,end_qpc:13+10*i,
    legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  const child=[{hwnd:editor,seq:14,msg_id:'0x0201',wp:'0x00000001',lp:'0x00950208'},
    {hwnd:editor,seq:15,msg_id:'0x0202',wp:'0x00000000',lp:'0x00950208'}];
  return [rows,audio,child];
}
test('conducts a distinct non-default restore with a real post-resize observation, not a Dock pass',()=>{
  assert.deepEqual(auditReopen(...fixture()),{verdict:'Vst3ReopenControlsObserved',operations:2,callbacks:12,
    device_xrun:'NotRun',native_dock_pass:false});
});
for(const [name,mutation] of [
  ['no mutation',r=>r[1].metrics.saved_nondefault_sha256=r[1].metrics.initial_sha256],
  ['wrong restored state',r=>r[2].metrics.after_restore_sha256='f'.repeat(64)],
  ['wrong unmutated control',r=>r[2].metrics.before_restore_sha256=r[2].metrics.after_restore_sha256],
  ['same session after reopen',r=>r[2].metrics.session=r[1].metrics.session],
  ['stale frame rejection missing',r=>r[2].metrics.stale_frames_rejected=0],
  ['different ROI token',r=>r[3].metrics.display.token.seq++],
  ['wrong raw coordinates',(_,__,c)=>c[0].lp='0x00000000'],
  ['synthetic input',r=>r[3].metrics.synthetic=true],
  ['mouse input reported as keyboard',r=>r[3].metrics.device_type=1],
  ['duplicate raw event',(_,__,c)=>c.push(c[0])],
  ['stale editor raw event',(_,__,c)=>c[0].hwnd=76],
  ['wrong resize dimensions',r=>r[2].metrics.editor_size=[640,480]],
  ['audio missed during click',(_,a)=>a[9].legs[0].status='Missing'],
  ['audio ended before the final snapshot',r=>r[5].metrics.qpc=1200],
  ['promoted runtime',r=>r[2].metrics.native_dock_pass=true],
  ['leaked PID',r=>r.at(-1).metrics.cleanup.pid_gone=false],
]) test('rejects '+name,()=>{
  const [r,a,c]=fixture(); mutation(r,a,c);
  assert.throws(()=>auditReopen(r,a,c));
});
