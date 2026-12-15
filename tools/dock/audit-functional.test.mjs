import { test } from 'node:test';
import assert from 'node:assert/strict';
import { functional } from './audit-functional.mjs';

const h = 'a'.repeat(64);
function fixture() {
  const row = (sub,metrics,verdict='Pass')=>({case:'VST3',sub,requirement:'Required',verdict,metrics});
  const session={slot:2,generation:3};
  const pose=(seq,event,kind,generation=1,child=88)=> {
    const wgc={child,seq,event,kind,generation,qpc:400+seq*10};
    return {pid:51,wgc,display:{source:'independent-screen-pixels',pid:300+seq,dock:71,qpc:wgc.qpc+5,token:{...wgc}}};
  };
  const rows=[
    row('identity',{abi:'vst3',host_pid:50,fixture_sha256:h,runner_sha256:h.replaceAll("a","b"),exe_sha256:h.replaceAll("a","c"),native_dock_pass:false}),
    row('baseline',{...pose(1,0,0),editor:88,container:90,session,handle:{slot:1,generation:3}}),
    ...[[513,false,0,0],[514,false,0,0],[513,true,1,3],[514,true,2,3],
      [513,true,3,3],[512,true,4,3],[514,true,5,3],[256,true,6,1],[257,true,6,1]].map(([wm,relay,e,k],i)=>{
        const m=pose(i+2,e,k);
        return row('op-'+(i+1),{...m,operation:i+1,wm,relay,hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:wm>=0x200?2:1,gui_session:session,
          received_qpc:m.wgc.qpc-4,wgc_generation:1,wgc_seq:1+i,client:[i*32,64],container_client:[i*32,64],
          child_pointer:relay&&wm>=512?{seq:i,x:i*32,y:64,held:wm!==514}:null});
      }),
    row('reopen',{...pose(11,0,0,2,91),new_session:{slot:2,generation:4},editor_size:[704,512],
      stale_frames_rejected:1,stale_keys_rejected:2,baseline_sha256:h,reopened_sha256:h}),
    row('wasapi',{samples_file:'audio.jsonl',reason:'cancelled',sample_count:12,period_frames:480},'NotRun'),
    row('function-end',{end_qpc:555}),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
  ];
  const audio=Array.from({length:12},(_,i)=>({seq:i,frames:480,submitted:480*i,start_qpc:400+12*i,
    end_qpc:405+12*i,legs:[{status:'Observed',stimulus:'primary',output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  return [rows,audio];
}
test('valid bounded controls do not declare Dock or xrun accepted',()=>{
  assert.deepEqual(functional(...fixture()),{verdict:'FunctionalControlsObserved',operations:9,
    callbacks:12,device_xrun:'NotRun',native_dock_pass:false});
});
for (const [name,mutate] of [
  ['synthetic row', r=>r[2].synthetic=true],
  ['physical input claimed', r=>r[2].metrics.hardware=true],
  ['mouse input reported as keyboard', r=>r[2].metrics.device_type=1],
  ['key input reported as mouse', r=>r[9].metrics.device_type=2],
  ['floating fallback', r=>r[2].metrics.fallback=true],
  ['same-process screen observation', r=>r[3].metrics.display.pid=50],
  ['ambiguously bound visible frame', r=>r[3].metrics.display.token.seq++],
  ['mixed editor generations', r=>r[3].metrics.wgc_generation=3],
  ['stale token', r=>r[3].metrics.wgc.seq=r[3].metrics.display.token.seq=2],
  ['unexpected control egress', r=>r[2].metrics.wgc.event=r[2].metrics.display.token.event=1],
  ['not enough drag', r=>r[7].metrics.client[0]=0],
  ['duplicate or missing operation', r=>r.splice(6,1,r[5])],
  ['missed audio', (_,a)=>a[4].legs[0].status='Missing'],
  ['cross-routed audio', (_,a)=>a[4].legs[0].output='sibling'],
  ['missing cleanup', r=>r.at(-1).metrics.cleanup.pid_gone=false],
]) test('rejects '+name,()=>{
  const [r,a]=fixture();
  mutate(r,a);
  assert.throws(()=>functional(r,a));
});
