// Fabricated records exercise the auditor, never the Windows acceptance criteria.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pair } from './audit-pair.mjs';

const jsonl = rows => rows.map(r => JSON.stringify(r)+'\n').join('');

function fixture() {
  const rows = [];
  let time = 100;
  const record = (sub,metrics) => rows.push({case:'VST3-pair',sub,requirement:'Required',
    verdict: sub==='wasapi' ? 'NotRun' : 'Pass',metrics});
  const pixels = (step,owner,key,count) => {
    const pid = 1000+owner, start = time;
    time += 100;
    const wgc = {child:100+owner,generation:1,seq:time,event:count,kind:count ? 1 : 0,qpc:start+10};
    record(step,{pid,editor:wgc.child,container:200+owner,route:owner,captured:time,
      handle:[owner,1],session:{slot:0,generation:1},start,wire:key,wgc,
      display:{source:'independent-screen-pixels',pid:9000+time,dock:300+owner,
        token:{...wgc},qpc:start+20}});
  };
  const probe = (name,owner) => {
    record(name,{handle:[owner,1],prefill:2,left:owner===2 ? 0.5 : -0.125,blocks:8,matched_exact:8,start:time,end:time+50});
    time+=100;
  };
  const finish=(key,owner) => record(key,{pid:1000+owner,capture_gone:true,
    registration_gone:true,dock_closed:true,cleanup:{closed_once:true,destroyed:true,
      pid_gone:true,lease_retired:true}});
  record('identity',{host:19,abi:'vst3',native_dock_pass:false,hardware_input:false,
    exe:'1'.repeat(64),runner:'2'.repeat(64),fixture:'3'.repeat(64)});
  pixels('A0',2,null,0); pixels('B0',1,null,0);
  pixels('A',2,65,1); pixels('B',1,66,1);
  probe('a-audio',2);
  record('exit-A',{pid:1002,start:time,end:time+50,
    exit:{expected:42,observed:42,failed:true,unrelated:0},
    lost:{slate:0.99,green:0,stale_rejected:true}});
  time+=100;
  finish('retire-A',2);
  pixels('surviving-B',1,67,2); pixels('new-A',3,null,0);
  record('reject',{old_pid:1002,targets:[1003,1001],rejected_each:{frames:1,keys:2}});
  pixels('new-A-clean',3,null,0); pixels('B-clean',1,null,2);
  pixels('new-A-key',3,68,1); pixels('B-key',1,69,3);
  probe('new-A-audio',3);
  pixels('new-A-final',3,null,1);
  finish('retire-new-A',3); pixels('B-final',1,70,4);
  const audio=Array.from({length:time/10},(_,i)=>({seq:i,frames:480,submitted:i*480,
    start_qpc:i*10+1,end_qpc:i*10+4,
    legs:[{stimulus:'primary',output:'primary',status:'Observed',stimulus_block:i+8,output_block:i+6}]}));
  record('wasapi',{owner_pid:1001,host_pid:19,backend:'wasapi-shared',rate:48000,channels:2,
    device_xruns:null,underruns:null,qpc_hz:1000,period_frames:480,warmup:8,
    reason:'cancelled',samples_file:'audio.jsonl',sample_count:audio.length,
    samples_sha256:createHash('sha256').update(jsonl(audio)).digest('hex')});
  finish('retire-B',1);
  record('end',{host:19,registered:3,released:3,no_runners:true,error:null});
  return {rows,audio,m:Object.fromEntries(rows.map(r=>[r.sub,r.metrics]))};
}

test('bounded controls only; not real operator input, endpoint xruns or product acceptance', () => {
  const {rows,audio}=fixture();
  assert.deepEqual(pair(rows,audio),{verdict:'PairReplacementObserved',callbacks:audio.length,
    wire_keys:6,hardware_input:'NotRun',device_xrun:'NotRun',native_dock_pass:false});
});

for (const [name,alter] of Object.entries({
  'missing final release':({rows})=>rows.pop(),
  'duplicate row':({rows})=>rows.push(rows.at(-1)),
  'mock receipt':({m})=>m['new-A'].display.mock=true,
  'wrong desktop':({m})=>m['B-clean'].display.token.event++,
  'retired input reached B':({m})=>m['B-clean'].wgc.event++,
  'retired input reached new A':({m})=>m['new-A-clean'].wgc.event++,
  'changed survivor PID':({m})=>m['surviving-B'].pid++,
  'changed survivor session':({m})=>m['B-final'].session.generation++,
  'changed survivor route':({m})=>m['B-final'].route++,
  'old B frame':({m})=>m['B-clean'].captured=1,
  'stale A identity':({m})=>m['new-A'].handle=m.A.handle,
  'wrong exit status':({m})=>m['exit-A'].exit.observed=0,
  'unexpected sibling failure':({m})=>m['exit-A'].exit.unrelated=1,
  'stale display':({m})=>m['exit-A'].lost.green=0.2,
  'one missing rejection':({m})=>m.reject.rejected_each.keys=1,
  'cross-patched callback':({audio})=>audio[90].legs[0].output='sibling',
  'stale callback':({audio})=>audio[80].legs[0].output_block--,
  'missing callback':({audio})=>audio[80].legs[0].status='Missing',
  'unbound B audio':({m})=>m.wasapi.owner_pid=1003,
  'new A using retired stimulus':({m})=>m['new-A-audio'].left=0.5,
  'A silent':({m})=>m['a-audio'].matched_exact=7,
  'wrong A handle':({m})=>m['new-A-audio'].handle=m.B.handle,
  'WGC sink leaked':({m})=>m['retire-A'].capture_gone=false,
  'lease leaked':({m})=>m['retire-new-A'].cleanup.lease_retired=false,
  'unreaped child':({m})=>m['retire-B'].cleanup.pid_gone=false,
  'unreleased registration':({m})=>m.end.released=2,
  'end marked error':({m})=>m.end.error='failure',
  'invented device result':({m})=>m.wasapi.device_xruns=0,
  'promoted physical input':({m})=>m.identity.hardware_input=true,
})) test('reject '+name,()=>{
  const f=fixture(); alter(f);
  assert.throws(()=>pair(f.rows,f.audio));
});

test('CLI binds raw callback digest and rejects truncation',()=>{
  const out=mkdtempSync(join(tmpdir(),'rf1242-pair-'));
  try {
    const {rows,audio}=fixture();
    const file=join(out,'audio.jsonl');
    const cmd=[fileURLToPath(new URL('./audit-pair.mjs',import.meta.url)),out];
    writeFileSync(join(out,'pair.jsonl'),jsonl(rows));
    writeFileSync(file,jsonl(audio));
    assert.equal(JSON.parse(execFileSync(process.execPath,cmd)).verdict,'PairReplacementObserved');
    writeFileSync(file,jsonl(audio.slice(1)));
    const bad=spawnSync(process.execPath,cmd);
    assert.equal(bad.status,1);
    assert.match(JSON.parse(bad.stdout).problem,/digest/);
  } finally {rmSync(out,{recursive:true,force:true});}
});
