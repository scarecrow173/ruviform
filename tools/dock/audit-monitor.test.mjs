// Simulated audit inputs only. These do not exercise Windows.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { monitor } from './audit-monitor.mjs';

function fixture(mode = 'mixed') {
  const raw = [], rows = [];
  const add = (sub,metrics,group='VST3') => rows.push({sub,metrics,case:group,requirement:'Required',
    verdict:'Pass',runtime:group === 'C1.7' ? 'Attached' : null});
  add('identity',{mode:'monitor-'+mode,abi:'vst3',host_pid:11,native_dock_pass:false,
    fixture_sha256:'1'.repeat(64),runner_sha256:'2'.repeat(64),exe_sha256:'3'.repeat(64)});
  const primary = [0,0,1920,1080], right = [1920,0,3840,1080], left = [-1920,-120,0,960];
  let event = 0, seq = 0, qpc = 1000;
  const steps = mode === 'mixed' ? ['base','second','span','resize','return'] : ['base','change','return'];
  for (const [i,step] of steps.entries()) {
    const secondary = mode === 'move' ? left : right;
    const both = ['move','mixed'].includes(mode) || (mode === 'plug' && i === 1);
    const away = i !== 0 && step !== 'return';
    const dpi = away && ['dpi','mixed'].includes(mode) ? 144 : 96;
    const active = both && away && mode !== 'plug' ? secondary : primary;
    const x = step === 'span' ? 1720 : step === 'resize' ? 1680 : active[0]+32;
    const y = active[1]+32;
    const [w,h] = step === 'resize' ? [704,512] : [640,480];
    const box = (dx,dy,width,height) => [x+dx,y+dy,x+dx+width,y+dy+height];
    const grid = [w,h], marker = [10,38];
    const layout = {dpi,active,monitors:both ? [primary,secondary] : [primary],dock:2,
      outer:box(0,0,w+28,h+80),client:box(10,32,...grid),source:box(0,0,...grid),
      visible:box(0,0,...grid),
      container_client:box(1,29,w-1,h-29),editor_client:box(2,30,w,h),origin:[1,1]};
    const transition = i ? {first_event_qpc:++qpc,messages:[Number(dpi!==rows.at(-1).metrics.layout.dpi),
      Number(mode==='plug'),1,Number(['move','mixed'].includes(mode)),0],cleared_qpc:++qpc,new_grid:grid} : null;
    let copied = 0;
    function view() {
      const anchor = ++qpc;
      const wgc = {child:4,generation:6,seq:++seq,event,kind:event ? 3 : 0,qpc:++qpc};
      const display = {source:'independent-screen-pixels',pid:140+seq,dock:2,
        qpc:++qpc,token:{...wgc},marker:[...marker],dpi,client:[...layout.client]};
      return {anchor,wgc,display,marker:[...marker],epoch:i+1,seq:++copied,grid:[...grid]};
    }
    function click(held) {
      const child = [w*3/4,h/2];
      const client = [child[0]+2,child[1]+30];
      const wire = [child[0]+1,child[1]+1];
      const screen = [client[0]+x+10,client[1]+y+32];
      const child_seq = event++;
      raw.push({hwnd:4,msg:held?'WM_LBUTTONDOWN':'WM_LBUTTONUP',msg_id:held?'0x0201':'0x0202',
        seq:child_seq,t_ms:120000+child_seq,wp:held?'0x00000001':'0x00000000',
        lp:'0x'+(child[0]+65536*child[1]).toString(16).padStart(8,'0')});
      return {hardware:false,input_origin:'injected-sendinput',origin_id:2,device_type:2,held,input_qpc:++qpc,screen,client,wire,child,child_seq,view:view()};
    }
    add(step,{layout,transition,session:{slot:0,generation:1},handle:[1,0],
      pid:12,container:3,editor:4,qpc_hz:10000000,
      old:i ? {retired:i,rejected_frames:1,route_accepted:false} : null,
      first:view(),edges:[click(true),click(false)]},'C1.7');
  }
  add('cleanup',{cleanup:{closed_once:true,destroyed:true,pid_gone:true,lease_retired:true,ms:5}});
  return [rows,raw];
}

for (const mode of ['dpi','move','plug','mixed']) {
  test('bounded control only: ' + mode, () => {
    const [rows,raw] = fixture(mode);
    if (mode === 'move') assert.ok(rows[2].metrics.edges[0].screen[0] < 0);
    const {transitions,clipped_editor_stages,...result} = monitor(rows,raw);
    assert.equal(transitions.length,rows.length-3);
    assert.ok(transitions.every(t => t.first_verified_ms > t.clear_observed_ms));
    assert.deepEqual(clipped_editor_stages,rows.slice(1,-1).map(r=>r.sub));
    assert.deepEqual(result,{marker_offset_error_px:[0,0],pointer_error_px:[0,0],every_refresh:'NotRun',verdict:'MonitorControlsObserved',mode:'monitor-'+mode,
      stages:mode==='mixed'?5:3,input_edges:mode==='mixed'?10:6,device_xrun:'NotRun',native_dock_pass:false});
  });
}

for (const [name,mutate] of Object.entries({
  'not straddling': m => m.layout.editor_client[0] = 1920,
  'wrong optical origin despite matching screen': m => {
    for (const v of [m.first,...m.edges.map(e=>e.view)]) v.display.marker = v.marker = [11,38];
  },
  'crop not matching physical bounds': m => m.layout.source[3]++,
  'wrong monitor': m => m.layout.active = m.layout.monitors[0],
  'missing event': m => m.transition.messages[3] = 0,
  'missing slate timestamp': m => m.transition.cleared_qpc = 0,
  'epoch reuse': m => m.first.epoch = m.old.retired,
  'stale frame accepted': m => m.old.rejected_frames = 0,
  'old input route accepted': m => m.old.route_accepted = true,
  'switched instance': m => m.handle[1]++,
  'double scaled child': m => m.edges[0].child[0] *= 1.5,
  'wrong wire origin': m => m.edges[0].wire[1]++,
  'wrong screen position': m => m.edges[1].screen[0]++,
  'physical input claimed': m => m.edges[0].hardware = true,
  'mouse input reported as keyboard': m => m.edges[0].device_type = 1,
  'early release': m => m.edges[1].input_qpc = m.edges[0].input_qpc,
  'token predates switch': m => m.first.wgc.qpc = m.first.display.token.qpc = m.transition.first_event_qpc,
  'foreign optical token': m => m.first.display.token.child++,
  'virtualized marker': m => m.edges[1].view.display.marker[0]++,
  'changed dpi': m => m.layout.dpi = 96,
  'host as observer': m => m.first.display.pid = 11,
  'synthetic': m => m.edges[0].view.display.mock = true,
  'extra action': (_,r) => r.push({...r[0],seq:r.length}),
  'wrong button receipt': (_,r) => r[4].wp = '0x00000000',
  'wrong LPARAM receipt': (_,r) => r[4].lp = '0x00000000',
  'failed cleanup': (_,r,rows) => rows.at(-1).metrics.cleanup.pid_gone = false,
  'missing stage': (_,r,rows) => rows.splice(2,1),
})) {
  test('rejects ' + name, () => {
    const [rows,raw] = fixture();
    mutate(rows[3].metrics,raw,rows);
    assert.throws(() => monitor(rows,raw));
  });
}

test('CLI requires both complete files, refuses an unparseable log without echoing paths', t => {
  const dir = mkdtempSync(join(tmpdir(),'monitor-audit-'));
  t.after(() => rmSync(dir,{recursive:true,force:true}));
  const cli = fileURLToPath(new URL('./audit-monitor.mjs',import.meta.url));
  const run = () => spawnSync(process.execPath,[cli,dir],{encoding:'utf8'});
  const [rows,raw] = fixture('move');
  const lines = r => r.map(v => JSON.stringify(v)).join('\n')+'\n';
  writeFileSync(join(dir,'functional.jsonl'),lines(rows));
  assert.equal(run().status,1);
  writeFileSync(join(dir,'child-input.jsonl'),lines(raw));
  const ok = run();
  assert.equal(ok.status,0,ok.stderr);
  assert.equal(JSON.parse(ok.stdout).input_edges,6);
  writeFileSync(join(dir,'child-input.jsonl'),lines(raw)+'{');
  const bad = run();
  assert.equal(bad.status,1);
  assert.equal(bad.stderr.includes(dir),false);
});
