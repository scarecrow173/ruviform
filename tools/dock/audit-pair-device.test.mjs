import test from 'node:test';
import assert from 'node:assert/strict';
import { verifyDual } from './audit-pair-device.mjs';

function setup() {
  const endpoint_hash='c'.repeat(64), period_frames=480, qpc_hz=1000, host_pid=5;
  const base={endpoint_hash,period_frames,qpc_hz,host_pid};
  const b=Array.from({length:430}, (_,i)=>({start_qpc:10*i+1,end_qpc:10*i+2}));
  const A={pid:100,handle:[1,2]}, B={pid:101,handle:[0,3]}, N={pid:105,handle:[1,3]};
  const guid=i=>`00000000-1111-2222-3333-00000000000${i}`;
  const pair={A,B,'new-A':N,'a-audio':{end:100},'exit-A':{start:1450},
    'new-A-audio':{end:2300},'new-A-final':{start:3700},
    wasapi:{...base,owner_pid:B.pid,owner_handle:B.handle,endpoint_returned:true,session_guid:guid(1),sample_count:b.length}};
  const sides=[], reports=[];
  for (const [i,[role,owner,offset,start]] of [
    ['A-original', A, 48000, 180], ['A-replacement', N, 96000, 2500]
  ].entries()) {
    const samples=Array.from({length:100},(_,j)=>{
      const x=start+10*j+1;
      return {seq:j,frames:480,submitted:j*480,start_qpc:x,end_qpc:x+1,position:480*j,position_qpc:x,
        legs:[{status:'Observed',stimulus:'isolation',output:'isolation',
          stimulus_block:offset+8+j,output_block:offset+6+j}]};
    });
    sides.push(samples);
    reports.push({role,owner_pid:owner.pid,owner_handle:owner.handle,start,end:start+1005,
      endpoint_returned:true,hardware_output:'NotRun',device_xrun:'NotRun',native_dock_pass:false,
      wasapi:{...base,reason:'cancelled',rate:48000,channels:2,backend:'wasapi-shared',
        session_guid:guid(i+2),requested_frames:480,device_xruns:null,underruns:null,warmup:8,
        signal_offset:offset,samples_file:role+'.jsonl',samples_sha256:'7'.repeat(64),
        sample_count:samples.length}});
  }
  return [pair,b,sides,reports];
}

test('two independently attributed streams across the B survivor (model)',()=>{
  assert.equal(verifyDual(...setup()).verdict,'DualWasapiPairObserved');
});
for (const [name,m] of Object.entries({
  'duplicate B session': ([p,b,s,r])=>r[0].wasapi.session_guid=p.wasapi.session_guid,
  'reopened A shares old A session': ([p,b,s,r])=>r[1].wasapi.session_guid=r[0].wasapi.session_guid,
  'changed endpoint': ([p,b,s,r])=>r[1].wasapi.endpoint_hash='f'.repeat(64),
  'same signal ordinal': ([p,b,s,r])=>r[1].wasapi.signal_offset=r[0].wasapi.signal_offset,
  'substituted callback': ([p,b,s])=>s[0][40].legs[0].status='SubmitDropped',
  'missing callback': ([p,b,s])=>s[0][40].legs[0].status='Missing',
  'cross-routed observed output': ([p,b,s])=>s[0][40].legs[0].output='primary',
  'stale sample from prior owner': ([p,b,s])=>s[1][40].legs[0].output_block=s[0][40].legs[0].output_block,
  'retaining A endpoint': ([p,b,s,r])=>r[0].endpoint_returned=false,
  'retaining B endpoint': ([p])=>p.wasapi.endpoint_returned=false,
  'A from unrelated owner': ([p,b,s,r])=>r[0].owner_pid=999,
  'same handle recycled without new generation': ([p,b,s,r])=>{
    p['new-A'].handle=p.A.handle;r[1].owner_handle=p.A.handle;},
  'too early termination': ([p,b,s,r])=>r[0].wasapi.reason='WASAPI submit error',
  'callback outside A bracket': ([p,b,s,r])=>s[0][0].start_qpc=r[0].start-1,
  'B omitted during the first simultaneous period': ([p,b])=>{
    b.splice(18,100);p.wasapi.sample_count=b.length;},
  'fake physical output': ([p,b,s,r])=>r[1].hardware_output='Pass',
})) test(name,()=>{
  const input=setup();
  m(input);
  assert.throws(()=>verifyDual(...input));
});
