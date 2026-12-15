import test from 'node:test';
import assert from 'node:assert/strict';
import { verifyDxgi } from './audit-dxgi-loss.mjs';

const run = () => ({
  verdict:'DxgiLossObserved', probe:'plugin-dock-recovery', backend:'same-wgc-id3d11device',
  resource_boundary:'owned-harness-only', wgc_sink_released:true, capture_stop_error:null,
  native_dock_pass:false, artifact_sha256:'1'.repeat(64), host_pid:3, vendor:2, device:8,
  adapter:[100,9], qpc_hz:1000, wait_limit_secs:5, begin:1, last_healthy:4510,
  baseline_frame:1,last_healthy_frame:3,query_before:4515,query_after:4520,
  removed_hresult:'0x887a0007', capture_worker_done:false,
  invalidated:{at:4530,slate:0.99,green:0,stale_rejected:true},
  dock_cleanup:{registered:1,released:1,discarded_frames:1},
});
test('known native reason and stale buffer rejection (model)', () => {
  for (const reason of ['0x887a0005','0x887a0006','0x887a0007','0x887a0020']) {
    assert.equal(verifyDxgi({...run(),removed_hresult:reason}),'DxgiLossObserved');
  }
});
for (const [name, mutate] of Object.entries({
  'different adapter canary': r => r.backend = 'canary-device',
  'unknown adapter': r => r.adapter = [0,0],
  'invalid call HRESULT is not proven device loss': r => r.removed_hresult = '0x887a0001',
  'success HRESULT': r => r.removed_hresult = '0x00000000',
  'stopped but no HRESULT': r => {delete r.removed_hresult; r.capture_worker_done = true;},
  'synthetic removal': r => r.synthetic = true,
  'awaited cleanup timed out': r => r.capture_stop_error = '10 sec',
  'window registry leak': r => r.dock_cleanup.released = 0,
  'sink retained': r => r.wgc_sink_released = false,
  'unexpected frame': r => r.dock_cleanup.discarded_frames = 0,
  'stale display': r => r.invalidated.green = 0.22,
  'unsequenced clear': r => r.invalidated.at = r.query_after - 1,
  'wrong timestamp order': r => r.query_before = r.last_healthy - 1,
  'promotion prohibited': r => r.native_dock_pass = true,
})) {
  test(name, () => {
    const receipt = run();
    mutate(receipt);
    assert.throws(() => verifyDxgi(receipt));
  });
}
test('a complete healthy passive window is NotRun, not pass', () => {
  const candidate = run();
  delete candidate.removed_hresult;
  delete candidate.invalidated;
  candidate.verdict = 'NotRun';
  candidate.last_healthy = candidate.begin + candidate.wait_limit_secs * candidate.qpc_hz;
  candidate.reason = 'no same-device reason in the passive window';
  assert.equal(verifyDxgi(candidate), 'NotRun');
  candidate.last_healthy--;
  assert.throws(() => verifyDxgi(candidate));
});
