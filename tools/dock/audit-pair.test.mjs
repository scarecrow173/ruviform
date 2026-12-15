// Fabricated records exercise the auditor, never the Windows acceptance criteria.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pair, clapPair } from './audit-pair.mjs';
import { auditClapDual, auditDual } from './audit-pair-device.mjs';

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

function clapFixture() {
  const f=fixture(), child=new Map();
  f.rows.forEach(r=>r.case='CLAP-pair');
  Object.assign(f.m.identity,{abi:'clap',fixture_id:'org.ruviform-test.clap-test-editor',
    editor_class:'RuviformClapTestEditor'});
  f.m['exit-A'].lost.blue=0;
  Object.assign(f.m.wasapi,{endpoint_returned:true,owner_handle:f.m.B.handle});
  for (const [,v] of Object.entries(f.m)) {
    if (!v.wire) continue;
    const digits=n=>n.toString(16).padStart(4,'0');
    const k=digits(v.wire+32)+':'+digits(v.wire)+':0000';
    v.editor_title='rvf-test-editor-attach-1|kd:'+k+',ku:'+k;
    const xs=child.get(v.pid)??[];
    xs.push({pid:v.pid,hwnd:v.editor,generation:v.wgc.generation,event:v.wgc.event,kind:1,
      qpc:v.start+1,msg:0,wp:0,lp:0});
    child.set(v.pid,xs);
  }
  return {...f,child};
}

test('explicit CLAP lane audits its distinct child logs; no VST3 promotion',()=>{
  const f=clapFixture();
  assert.equal(clapPair(f.rows,f.audio,f.child).verdict,'ClapPairReplacementObserved');
  assert.throws(()=>pair(f.rows,f.audio));
  const vst3=fixture();
  assert.throws(()=>clapPair(vst3.rows,vst3.audio,f.child));
});

for (const [name,change] of Object.entries({
  'similarly named wrong fixture': f=>f.m.identity.fixture_id='test_editor',
  'journal from prior A': f=>f.child.set(f.m['new-A'].pid,f.child.get(f.m.A.pid)),
  'stale key did reach B': f=>f.child.get(f.m.B.pid).push({...f.child.get(f.m.B.pid)[0]}),
  'wrong child event time': f=>f.child.get(f.m.B.pid)[1].qpc=f.m['surviving-B'].wgc.qpc+1,
  'missing release title': f=>f.m['B-final'].editor_title='not the child receipt',
  'second endpoint confused with B': f=>f.m.wasapi.owner_handle=f.m.A.handle,
  'missing B endpoint return': f=>f.m.wasapi.endpoint_returned=false,
  'remaining blue A on screen': f=>f.m['exit-A'].lost.blue=0.2
})) test('CLAP pair rejects '+name,()=>{
  const f=clapFixture();change(f);
  assert.throws(()=>clapPair(f.rows,f.audio,f.child));
});

test('CLAP CLI binds B callback digest and PID-specific child receipt files',()=>{
  const out=mkdtempSync(join(tmpdir(),'rf1242-clap-pair-'));
  try {
    const f=clapFixture();
    writeFileSync(join(out,'clap-pair.jsonl'),jsonl(f.rows));
    writeFileSync(join(out,'audio.jsonl'),jsonl(f.audio));
    for(const [pid,rows] of f.child) writeFileSync(join(out,'child-'+pid+'.jsonl'),jsonl(rows));
    const cmd=[fileURLToPath(new URL('./audit-clap-pair.mjs',import.meta.url)),out];
    assert.equal(JSON.parse(execFileSync(process.execPath,cmd)).verdict,'ClapPairReplacementObserved');
    writeFileSync(join(out,'child-'+f.m['new-A'].pid+'.jsonl'),jsonl(f.child.get(f.m.A.pid)));
    const bad=spawnSync(process.execPath,cmd);
    assert.equal(bad.status,1);
    assert.match(JSON.parse(bad.stdout).problem,/child key/);
  } finally {rmSync(out,{recursive:true,force:true});}
});

test('CLAP dual route uses the same audited pair snapshot and all three child logs',async()=>{
  const f=clapFixture();
  // Leave enough simulated clock space between each non-device check
  // and the following native event for a one-second dual-stream witness.
  function stretch(o) {
    for (const [k,v] of Object.entries(o)) {
      if (v && typeof v==='object') stretch(v);
      else if (['qpc','start','end'].includes(k)) o[k]=v*25;
    }
  }
  f.rows.forEach(stretch);
  f.child.forEach(rows=>rows.forEach(stretch));
  const endpoint_hash='d'.repeat(64);
  const guid=i=>'00000000-1111-2222-3333-00000000000'+i;
  const clock={endpoint_hash,host_pid:f.m.identity.host,qpc_hz:1000,period_frames:480};
  const callbacks=(count,epoch,offset=0)=>Array.from({length:count},(_,i)=>{
    const tick=epoch+10*i+1, tag=offset?'isolation':'primary';
    return {seq:i,frames:480,submitted:480*i,start_qpc:tick,end_qpc:tick+1,
      position:480*i,position_qpc:tick,legs:[{status:'Observed',stimulus:tag,output:tag,
        stimulus_block:offset+i+8,output_block:offset+i+6}]};
  });
  const b=callbacks(Math.ceil(f.m['B-final'].display.qpc/10)+20,0);
  const hash=rows=>createHash('sha256').update(jsonl(rows)).digest('hex');
  Object.assign(f.m.wasapi,{...clock,session_guid:guid(1),sample_count:b.length,samples_sha256:hash(b)});
  const out=mkdtempSync(join(tmpdir(),'rf1242-clap-dual-'));
  function archive(){
    writeFileSync(join(out,'clap-pair.jsonl'),jsonl(f.rows));
    writeFileSync(join(out,'audio.jsonl'),jsonl(b));
    for (const [pid,rows] of f.child) writeFileSync(join(out,'child-'+pid+'.jsonl'),jsonl(rows));
  }
  try {
    archive();
    const sides=[
      ['A-original',f.m.A,48000,f.m['a-audio'].end+10],
      ['A-replacement',f.m['new-A'],96000,f.m['new-A-audio'].end+10]
    ].map(([role,owner,offset,start],i)=>{
      const samples=callbacks(100,start,offset);
      const wasapi={...clock,reason:'cancelled',rate:48000,channels:2,backend:'wasapi-shared',
        session_guid:guid(i+2),requested_frames:480,device_xruns:null,underruns:null,warmup:8,
        signal_offset:offset,samples_file:role+'.jsonl',samples_sha256:hash(samples),sample_count:samples.length};
      writeFileSync(join(out,wasapi.samples_file),jsonl(samples));
      return {role,owner_pid:owner.pid,owner_handle:owner.handle,start,end:start+1005,
        endpoint_returned:true,hardware_output:'NotRun',device_xrun:'NotRun',native_dock_pass:false,wasapi};
    });
    const reports=join(out,'pair-device.jsonl');
    writeFileSync(reports,jsonl(sides));
    const got=await auditClapDual(out);
    assert.equal(got.verdict,'ClapDualWasapiPairObserved');
    assert.equal(got.sessions,3);
    assert.equal(got.output_endpoint_count,1);
    assert.equal(got.physical_output,'NotRun');
    assert.equal(got.device_xrun,'NotRun');
    const cmd=[fileURLToPath(new URL('./audit-pair-device.mjs',import.meta.url)),'--clap',out];
    assert.deepEqual(JSON.parse(execFileSync(process.execPath,cmd)),got);
    await assert.rejects(()=>auditDual(out)); // default VST3 cannot read a CLAP archive
    sides[1].owner_pid=f.m.A.pid;
    writeFileSync(reports,jsonl(sides));
    await assert.rejects(()=>auditClapDual(out),/unbound owner/);
    sides[1].owner_pid=f.m['new-A'].pid;
    writeFileSync(reports,jsonl(sides));
    writeFileSync(join(out,'child-'+f.m.B.pid+'.jsonl'),jsonl(f.child.get(f.m.A.pid)));
    await assert.rejects(()=>auditClapDual(out),/child key/);
    archive();
    const samples=sides[1].wasapi.samples_file;
    writeFileSync(join(out,samples),jsonl(callbacks(2,1500,96000)));
    await assert.rejects(()=>auditClapDual(out),/wrong isolation trace digest/);
  } finally {rmSync(out,{recursive:true,force:true});}
});
