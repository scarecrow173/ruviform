import test from 'node:test';
import assert from 'node:assert/strict';
import { inspect } from './audit-c4.mjs';

// Synthetic consistency examples only; not measured rows.
const q = n => ({ n,p5:10,p50:20,p95:80,p99:100,max:111 });
const clean = () => ({ closed_once:true,destroyed:true,pid_gone:true,lease_retired:true,ms:4 });
const sample = () => ({ cpu_100ns:44,private_bytes:1000,working_set_bytes:500,handles:100 });
const screen = surface => ({
  copy_to_paint_us:q(4000), paint_interval_us:q(3999), skipped_buffers:1,
  intervals_over_two_vsync:0, final:{ surface,generation:1,seq:4010,painted:4010,green:0.64 },
});
function rows(seconds = 60) {
  const n = seconds * 48000 / 512;
  const m = {
    seconds,os:'windows',arch:'x86_64',release:true,machine_operator_record:'synthetic',
    monitor_count:1,rate:48000,frames:512,runner_sha256:'a'.repeat(64),fixture_sha256:'b'.repeat(64),
    driver:'paced PluginEndpoint, not WASAPI',native_dock_pass:false,cleanup:clean(),after_close:sample(),
  };
  for (const load of ['closed','floating','composed','resize','keys','pair']) {
    m[load] = {
      load,pid:1,handle:'same',seconds,endpoint_returned:true,
      audio:{ rate:48000,frames:512,warmup:8,scheduled:n,callback_ns:q(n),complete:true,reason:null,
        observed:n,late:0,dropped:0,missing:0,device_xruns:null },
      resources:{ before:sample(),last:sample(),warmup30_private_bytes:1000,peak_private_bytes:2000,
        mean_basis_points:20,one_core_basis_points:q(seconds),gpu_percent:null,gpu_textures:null },
      activity:{ resizes:load === 'resize' ? 600 : 0,key_pairs:load === 'keys' ? 1200 : 0 },
    };
    if (!['closed','floating'].includes(load)) m[load].display = screen(2);
  }
  m.pair.sibling = screen(3);
  m.pair.sibling_pid = 2;
  m.pair.cleanup = clean();
  return ['endpoint-comparison','device-xruns','end-to-end','gpu-and-leak','stress-acceptance']
    .map((sub,i) => ({ case:'C4.' + (i+1),sub,runtime:null,requirement:'Required',
      verdict:i ? 'NotRun' : 'Pass',metrics:i ? { reason:'unmeasured' } : m }));
}

test('endpoint-only result is never a Dock or physical pass', () => {
  for (const secs of [60,1800]) {
    const result = inspect(rows(secs));
    assert.equal(result.controls,true);
    assert.equal(result.native_dock_pass,false);
    assert.equal(result.not_run.length,4);
    assert.deepEqual(result.warnings,[]);
  }
});
test('reject incomplete, spliced, promoted or contradictory rows', () => {
  for (const change of [
    (m,r) => r.pop(), (m,r) => r.push(r[0]), (m,r) => r[3].verdict = 'Pass',
    m => m.native_dock_pass = true, m => m.fixture_sha256 = m.runner_sha256,
    m => m.pair.sibling_pid = 1, m => m.closed.endpoint_returned = false,
    m => m.floating.pid++, m => m.composed.handle = 'different', m => m.keys.activity.key_pairs = 0,
    m => m.pair.sibling.final.surface = 2, m => m.pair.cleanup.pid_gone = false,
    m => m.resize.display.final.painted++, m => m.closed.audio.observed--,
    m => m.composed.audio.device_xruns = 0, m => m.composed.resources.gpu_percent = 0,
    m => m.composed.audio.callback_ns.p99 = 111, m => m.composed.audio.late++,
    m => { m.closed.audio.late++; m.composed.audio.late++; },
    m => { m.composed.audio.observed--; m.composed.audio.missing++; },
    m => { m.keys.audio.observed--; m.keys.audio.dropped++; },
  ]) {
    const data = rows();
    change(data[0].metrics,data);
    assert.equal(inspect(data).controls,false,String(change));
  }
});
test('preserve independently detectable resource warnings and the exact p99 boundary', () => {
  const data = rows(1800);
  const m = data[0].metrics;
  m.composed.audio.callback_ns.p99 = 110;
  m.composed.resources.last.private_bytes = 1050;
  m.after_close.handles += 6;
  m.composed.display.intervals_over_two_vsync = 200;
  m.composed.resources.mean_basis_points += 1001;
  assert.deepEqual(inspect(data).warnings,['CPU','paint intervals','private bytes','handles']);
});
