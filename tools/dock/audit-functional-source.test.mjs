// Artificial consistency and rejection tests only, never acquisition evidence.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { auditSource } from './audit-functional-source.mjs';

const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const encode = rows => rows.map(r => JSON.stringify(r)+'\n').join('');
function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(),'rf1242-unit-'));
  t.after(() => rmSync(dir,{recursive:true,force:true}));
  const audio = Array.from({length:12},(_,i)=>({seq:i,frames:480,submitted:480*i,
    start_qpc:400+12*i,end_qpc:405+12*i,legs:[{status:'Observed',stimulus:'primary',
      output:'primary',stimulus_block:i+8,output_block:i+6}]}));
  const session = {slot:2,generation:3};
  const row = (sub,metrics,verdict='Pass')=>({case:'VST3',sub,requirement:'Required',
    runtime:'Attached',verdict,metrics});
  function view(seq,event,kind,child=88,generation=1) {
    const wgc = {child,seq,event,kind,generation,qpc:400+seq*10};
    return {pid:51,wgc,display:{source:'independent-screen-pixels',pid:300+seq,
      dock:71,qpc:wgc.qpc+5,token:{...wgc}}};
  }
  const raw = [];
  const ops = [513,514,513,514,513,512,514,256,257].map((wm,i)=>{
    const relay = i >= 2, mouse = i < 7, held = wm !== 514;
    const x = i*32;
    const child_pointer = mouse && relay ? {seq:raw.length,x,y:64,held} : null;
    if (child_pointer) raw.push({seq:raw.length,hwnd:88,t_ms:100+i,
      msg:['WM_MOUSEMOVE','WM_LBUTTONDOWN','WM_LBUTTONUP'][wm-512],
      msg_id:'0x0'+wm.toString(16),wp:held?'0x00000001':'0x00000000',
      lp:'0x0040'+x.toString(16).padStart(4,'0')});
    return row('op-'+(i+1),{...view(i+2,relay?Math.min(i-1,6):0,relay?(mouse?3:1):0),
      operation:i+1,wm,relay,hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:mouse?2:1,gui_session:{...session},
      received_qpc:416+i*10,wgc_generation:1,wgc_seq:1+i,client:mouse?[x+4,68]:null,
      container_client:mouse?[x+8,80]:null,child_pointer});
  });
  const rows = [
    row('identity',{abi:'vst3',host_pid:50,fixture_sha256:sha('f'),runner_sha256:sha('r'),
      exe_sha256:sha('e'),native_dock_pass:false}),
    row('baseline',{...view(1,0,0),editor:88,container:90,session,handle:{slot:1,generation:3}}),
    ...ops,
    row('reopen',{...view(11,0,0,91,2),new_session:{slot:2,generation:4},editor_size:[704,512],
      stale_frames_rejected:1,stale_keys_rejected:2,baseline_sha256:sha('initial'),reopened_sha256:sha('initial')}),
    row('wasapi',{samples_file:'audio.jsonl',reason:'cancelled',sample_count:12,period_frames:480,
      samples_sha256:sha(encode(audio)),host_pid:50,backend:'wasapi-shared',rate:48000,channels:2,
      requested_frames:480,warmup:8,complete:false,device_xruns:null,underruns:null},'NotRun'),
    row('function-end',{end_qpc:555}),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
  ];
  function save() {
    return [rows,raw,audio].map((records,i)=>{
      const bytes = encode(records);
      writeFileSync(join(dir,['functional.jsonl','child-input.jsonl','audio.jsonl'][i]),bytes);
      return sha(bytes);
    });
  }
  return {dir,rows,raw,audio,save};
}

test('original receipt digests are external; state equality does not prove mutation',async t=>{
  const {dir,rows,save} = fixture(t);
  const expected = save();
  assert.deepEqual(await auditSource(dir,expected),{verdict:'SourceReceiptsConsistent',
    operations:9,callbacks:12,pointer_receipts:5,initial_equals_saved:true,
    device_xrun:'NotRun',native_dock_pass:false});
  rows[11].metrics.reopened_sha256 = sha('changed');
  const revised = save();
  await assert.rejects(auditSource(dir,expected),/external digest/);
  assert.equal((await auditSource(dir,revised)).initial_equals_saved,false);
  for (const i of [0,1,2]) {
    await assert.rejects(auditSource(dir,revised.with(i,sha('foreign'))),/external digest/);
  }
  await assert.rejects(auditSource(dir,[]),/usage/);
});

test('CLI reads the originals without rewriting; a bad file does not expose private paths or text',t=>{
  const {dir,save} = fixture(t);
  const anchors = save().map(h=>h.toUpperCase());
  const command = fileURLToPath(new URL('./audit-functional-source.mjs',import.meta.url));
  const run = () => spawnSync(process.execPath,[command,dir,...anchors],{encoding:'utf8'});
  const good = run();
  assert.equal(good.status,0);
  assert.equal(JSON.parse(good.stdout).pointer_receipts,5);
  ['functional.jsonl','child-input.jsonl','audio.jsonl'].forEach((name,i) => {
    assert.equal(sha(readFileSync(join(dir,name))).toUpperCase(),anchors[i]);
  });
  writeFileSync(join(dir,'child-input.jsonl'),'invalid private text');
  const bad = run();
  assert.equal(bad.status,1);
  assert.equal(bad.stderr,'');
  assert.equal(JSON.parse(bad.stdout).verdict,'InvalidOrIncomplete');
  assert.ok(!bad.stdout.includes(dir) && !bad.stdout.includes('private text'));
});

for (const [name,change,problem] of [
  ['wrong HWND',(_,r)=>r[0].hwnd++,/foreign/],
  ['changed LPARAM',(_,r)=>r[1].lp='0x00000000',/LPARAM/],
  ['wrong held state',(_,r)=>r[3].wp='0x00000000',/button/],
  ['changed message',(_,r)=>r[0].msg='WM_RBUTTONDOWN',/misordered/],
  ['truncated child trace',(_,r)=>r.pop(),/missing child/],
  ['duplicate egress',(_,r)=>r.push({...r[4],seq:5}),/extra/],
  ['stale sequence',(_,r)=>r[2].seq--,/sequence/],
  ['foreign GUI session',r=>r[4].metrics.gui_session.slot++,/misrouted/],
  ['rewritten coordinate origin',r=>r[5].metrics.container_client[1]++,/mapping/],
  ['wrong independent screen',r=>r[6].metrics.display.token.seq++,/pixels/],
  ['stale screen clock',r=>r[6].metrics.display.qpc=9000,/screen order/],
  ['invalid state hash',r=>r[11].metrics.baseline_sha256='?',/reopened/],
  ['unbound WASAPI',r=>r[12].metrics.host_pid++,/WASAPI/],
  ['altered audio',(_,r,a)=>a[3].start_qpc++,/WASAPI/],
  ['simulated input',(_,r)=>r[0].synthetic=true,/synthetic/],
]) test('rejects even with a new digest: '+name,async t=>{
  const {dir,rows,raw,audio,save} = fixture(t);
  change(rows,raw,audio);
  await assert.rejects(auditSource(dir,save()),problem);
});
