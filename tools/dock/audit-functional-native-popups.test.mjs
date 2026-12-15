import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import test from 'node:test';
import { auditNativePopups } from './audit-functional-native-popups.mjs';

const d='f'.repeat(64);
const row=(sub,metrics,verdict='Pass')=>({case:'VST3',sub,metrics,verdict,requirement:'Required'});
const hex=(x,n)=>'0x'+x.toString(16).padStart(n,'0');

function artifacts() {
  const host=32, child=48, root=64, dock=80, editor=96;
  const t=(i,event,kind)=>({child:editor,seq:i+1,qpc:120+i*200,generation:4,event,kind});
  const display=token=>({pid:144,dock,token:{...token},source:'independent-screen-pixels',qpc:token.qpc+5});
  const first=t(0,0,0), control=[];
  const manifest=[
    row('identity',{abi:'vst3',mode:'native-popups',host_pid:host,exe_sha256:d,fixture_sha256:d,
      runner_sha256:d,native_dock_pass:false}),
    row('native-popup-start',{pid:child,root,editor,device_xrun:'NotRun',route_generation:5,wgc:first,display:display(first)}),
  ];
  const raw=[], fixture=[];
  const config=[
    [1,'#32768',0,41,'commit',[0x204,0x205],0,0],
    [1,'#32768',41,41,'cancel',[0x204,0x205],0,0],
    [2,'ComboLBox',0,1,'commit',[0x201,0x202],2,3],
    [2,'ComboLBox',1,1,'cancel',[0x201,0x202],4,3],
    [3,'tooltips_class32',0,0,'dismiss',[0x200,0x200],4,3],
  ];
  for (const [i,c] of config.entries()) {
    const [op,cls,before,value,outcome,edges,event,kind]=c;
    const seq=i+1, panel=200+i*10, widget=panel+2, aux=op===1?0:op===2?panel+1:widget;
    const q=140+i*200;
    const native=(phase,value)=>({seq,op,phase,panel,aux,before,value});
    const ready=native('ready',before), open=op===1?null:native('open',before);
    const terminal=native(outcome,value);
    fixture.push({...ready},...(open?[{...open}]:[]),{...terminal});
    const receipts=[], observed=q+40;
    const input=edges.map((wm,k)=>{
      const x=op===3?(k===0?500:100):240,y=180,wp=hex(k===0?(op===1?2:op===2?1:0):0,8);
      const lp=hex(x+y*65536,8);
      const r={seq:i*2+k,hwnd:editor,msg:'native-input',msg_id:hex(wm,4),lp,wp,t_ms:10+i*2+k};
      raw.push({...r}); receipts.push(r);
      return {wm,lp,wp,qpc:q+k*(op===3?65:10),child_x:x,child_y:y,hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:2};
    });
    const wgc=t(seq,event,kind);
    control.push(row('native-popup-'+seq,{ready,open,terminal,op,seq,editor,
      destroyed:true,foreground:dock,route_generation:5,popup_composition:'NotRun',native_terminal_input:'injected-os-surface',
      wgc,display:display(wgc),opening_and_hover_edges:input,raw_child:receipts,focus_return_input_qpc:[q+100,q+105],
      focus_return_hardware:[false,false],focus_return_input_origin:Array(2).fill('injected-sendinput'),
      focus_return_origin_id:[2,2],focus_return_device_type:[2,2],
      surface:{source:'independent-native-popup-pixels',host_pid:host,child_pid:child,observer_pid:128,
        root,panel,aux,widget,rect:[900,158,1020,210],pixel_count:100,contrast:140,outliers:25,
        observed_qpc:observed,op,class:cls,thread_id:170,
        ownership_source:['GetGUIThreadInfo:menu-owner','GetComboBoxInfo:list','GetWindow:tooltip-owner'][op-1]}}));
  }
  const audio=Array.from({length:26},(_,i)=>({seq:i,frames:480,submitted:480*i,start_qpc:100+i*49,
    end_qpc:108+i*49,deadline_qpc:106+i*49,legs:[{
      status:'Observed',output:'primary',stimulus:'primary',stimulus_block:i+8,output_block:i+6
    }]}));
  manifest.push(...control,
    row('wasapi',{reason:'cancelled',samples_file:'audio.jsonl',samples_sha256:d,sample_count:audio.length,
      period_frames:480},'NotRun'),
    row('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true}}),
    row('native-popup-source',{fixture_rows_sha256:d,child_rows_sha256:d}));
  return [manifest,fixture,raw,audio];
}

test('native controls and feedback observed, with lateness disclosed but no latency or Dock verdict',()=>{
  assert.deepEqual(auditNativePopups(...artifacts()),{verdict:'Vst3NativePopupControlsObserved',
    context_menu:2,dropdown:2,tooltip:1,callbacks:26,late_callbacks:26,device_xrun:'NotRun',
    auxiliary_composition:'NotRun',native_terminal_hardware_source:'NotInstrumented',native_dock_pass:false});
});

for(const [name,damage] of [
  ['forged Docked verdict',([m])=>m[0].metrics.native_dock_pass=true],
  ['Windows test not completed',([m])=>m.pop()],
  ['synthetic right down',([m])=>m[2].metrics.opening_and_hover_edges[0].synthetic=true],
  ['physical right down claimed',([m])=>m[2].metrics.opening_and_hover_edges[0].hardware=true],
  ['mouse edge reported as keyboard',([m])=>m[2].metrics.opening_and_hover_edges[0].device_type=1],
  ['focus return reported as keyboard',([m])=>m[3].metrics.focus_return_device_type=[1,1]],
  ['focus return hardware rows missing',([m])=>m[3].metrics.focus_return_hardware=[]],
  ['focus return origin rows missing',([m])=>m[3].metrics.focus_return_input_origin=[]],
  ['focus return origin id rows missing',([m])=>m[3].metrics.focus_return_origin_id=[]],
  ['focus return device rows missing',([m])=>m[3].metrics.focus_return_device_type=[]],
  ['same-process pixels',([m])=>m[2].metrics.surface.observer_pid=32],
  ['other instance',([m])=>m[2].metrics.surface.child_pid=50],
  ['dialog substituted for the menu',([m])=>m[2].metrics.surface.class='#32770'],
  ['foreign screen coordinates',([m])=>m[2].metrics.surface.rect[0]=750],
  ['flat pixels without content contrast',([m])=>m[2].metrics.surface.contrast=3],
  ['overlay was closed before observer read it',([m])=>m[6].metrics.opening_and_hover_edges[1].qpc=935],
  ['dropdown selection while canceled',([m])=>m[5].metrics.terminal.value=0],
  ['native menu fallback missing owner',([m])=>m[2].metrics.surface.panel=m[2].metrics.surface.root],
  ['no injected focus return',([m])=>m[3].metrics.focus_return_input_qpc=[]],
  ['menu survived',([m])=>m[2].metrics.destroyed=false],
  ['clipped parser row',([,p])=>p.pop()],
  ['missing real child WM row',([,,raw])=>raw.shift()],
  ['mismatched child coordinate',([,,raw])=>raw[0].lp='0x00000000'],
  ['replayed old WGC generation',([m])=>m[4].metrics.wgc.generation=2],
  ['unobserved audio cannot claim continuity',([,,,audio])=>audio[3].legs[0].status='Missing'],
  ['dropped submit is not observed',([,,,audio])=>audio[3].legs[0].status='SubmitDropped'],
  ['late callback does not imply a device xrun',([m])=>m.find(r=>r.sub==='wasapi').verdict='Pass'],
  ['child process alive',([m])=>m.find(r=>r.sub==='cleanup').metrics.cleanup.pid_gone=false],
]) test('rejects '+name,()=>{
  const input=artifacts(); damage(input);
  assert.throws(()=>auditNativePopups(...input));
});

test('CLI independently hashes raw child/popup/audio artifacts and refuses substitution',()=>{
  const dir=mkdtempSync(join(tmpdir(),'rf1242-native-popup-test-'));
  try {
    const [m,p,c,a]=artifacts();
    function write(name,data) {
      const bytes=data.map(r=>JSON.stringify(r)).join('\n')+'\n';
      writeFileSync(join(dir,name),bytes);
      return createHash('sha256').update(bytes).digest('hex');
    }
    const source=m.find(r=>r.sub==='native-popup-source').metrics;
    const device=m.find(r=>r.sub==='wasapi').metrics;
    source.fixture_rows_sha256=write('native-popup.jsonl',p);
    // A pre-cleanup hash deliberately misses the trailing native focus receipt.
    const stale=write('child-input.jsonl',c);
    const teardown={...c.at(-1),seq:100,msg:'WM_KILLFOCUS',msg_id:'0x0008'};
    source.child_rows_sha256=write('child-input.jsonl',[...c,teardown]);
    device.samples_sha256=write('audio.jsonl',a);
    write('functional.jsonl',m);
    const invoke=()=>spawnSync(process.execPath,['tools/dock/audit-functional-native-popups.mjs',dir],{encoding:'utf8'});
    const ran=invoke();
    assert.equal(ran.status,0,ran.stdout+ran.stderr);
    assert.equal(JSON.parse(ran.stdout).verdict,'Vst3NativePopupControlsObserved');
    source.child_rows_sha256=stale;
    write('functional.jsonl',m);
    const bad=invoke();
    assert.equal(bad.status,1);
    assert.match(bad.stdout,/foreign child-input/);
  } finally {rmSync(dir,{recursive:true,force:true});}
});

test('the digest cannot precede observed child teardown',()=>{
  const f=artifacts();
  const m=f[0], a=m.pop(), b=m.pop();
  m.push(a,b);
  assert.throws(()=>auditNativePopups(...f),/invalid native-popup manifest/);
});
