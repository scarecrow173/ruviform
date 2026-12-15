import assert from 'node:assert/strict';
import test from 'node:test';
import { exposure } from './audit-clap-exposure.mjs';

function control() {
  return Object.entries({
    identity:{abi:'clap',host_pid:1,fixture:'org.ruviform-test.clap-test-editor',
      exe_sha256:'a'.repeat(64),fixture_sha256:'b'.repeat(64),runner_sha256:'c'.repeat(64),native_dock_pass:false},
    direct:{container:3,editor:4,source_points_blue:true,prediction_taskbar_alt_tab:true,
      taskbar:'visible',alt_tab:'visible',shell_oracle:'operator-observed'},
    concealed:{container:3,editor:4,dock:5,source_points_covered:true,capture_seq:384,
      prediction_taskbar_alt_tab:false,taskbar:'absent',alt_tab:'absent',shell_oracle:'operator-observed',
      source_visible:true,source_toolwindow:true},
    minimized:{container:3,iconic:true,explicit_retirement:true,frame_cleared:true},
    restored:{container:3,editor:4,fresh_capture:true,capture_seq:2},
    'dock-cleanup':{registered:1,released:1},
    cleanup:{child_gone:true,windows_gone:true,wgc_stopped:true}
  }).map(([sub,x])=>({case:'C1.4',sub,requirement:'Required',verdict:'Pass',metrics:{pid:2,...x}}));
}

test('counts separately observed shell responses, never a native verdict',()=>{
  assert.deepEqual(exposure(control()),{verdict:'ClapExposureObserved',shell_observations:2,
    shell_oracle:'operator-observed',native_dock_pass:false,device_audio:'NotRun'});
});
for(const [name,index,field,value] of [
  ['wrong ABI',0,'abi','vst3'],['no visible control',1,'alt_tab','absent'],
  ['prediction not attestation',2,'shell_oracle','heuristic'],
  ['unknown taskbar visibility',2,'taskbar','unknown'],
  ['different source',2,'editor',99],['foreign capture',2,'synthetic',true],
  ['not visibly concealed',2,'source_points_covered',false],
  ['renderer left stale pixels',3,'frame_cleared',false],
  ['not a new capture',4,'fresh_capture',false],['unreleased route',5,'released',0],
  ['orphan',6,'child_gone',false]
]) {
  test('rejects '+name,()=>{
    const rows=control();
    rows[index].metrics[field]=value;
    assert.throws(()=>exposure(rows));
  });
}
test('does not promote missing, duplicate, or failed stage',()=>{
  const rows=control();
  for (const invalid of [rows.slice(0,-1),[...rows,rows[5]],
    rows.map((x,i)=>i===2?{...x,verdict:'NotRun'}:x)]) {
    assert.throws(()=>exposure(invalid));
  }
});
