import test from 'node:test';
import assert from 'node:assert/strict';
import { callbackPlan, compareCallbackArm } from './native-arm-budget.mjs';

// Synthetic classifier controls. No OS/device/plugin operation is performed.
function control(method = 'B0', workload = 'resize', abi = 'vst3') {
  const plan = callbackPlan(method,workload);
  const qpc_hz = 10_000_000, ticks = 60 * qpc_hz;
  const header = {kind:'run', run_id:'4-125', host_pid:4, qpc_hz, seconds:60,
    os:'windows', release:true, machine:'control PC', abi,
    schema:method === 'C2' ? 'rf1242-native-v1' : 'rf1733-direct-callback-v1',
    method, workload, workload_sha256:'a'.repeat(64),
    fixture_sha256:'1'.repeat(64), runner_sha256:'2'.repeat(64), executable_sha256:'3'.repeat(64)};
  const rows = [plan.closed,plan.floating,plan.candidate].map((arm,i) => {
    const streams = Array.from({length:plan.routes},(_,j) =>
      ({pid:20+j,handle:'instance-'+j,generation:1,host_run:'3',slot:j,attach_sequence:1+2*i+j}));
    const start_qpc = 1 + i * (ticks+1);
    return {kind:'arm',arm,method,abi,run_id:header.run_id,workload_sha256:header.workload_sha256,
      start_qpc,end_qpc:start_qpc+ticks,qpc_hz,endpoint_returned:true,pid:20,handle:'instance-0',
      sibling_pid:plan.routes === 2 ? 21 : null,sibling_handle:plan.routes === 2 ? 'instance-1' : null,
      audio:{host_pid:4, qpc_hz, backend:'wasapi-shared',rate:48000,channels:2,complete:true,reason:null,
        clock_hz:48000,requested_frames:480,period_frames:480,buffer_frames:960,endpoint_hash:'f'.repeat(64),
        coverage:'frames+qpc-v1', session_guid:'10000000-0000-0000-0000-00000000000'+i, device_xruns:null,
        underruns:null,streams},
      measured:{target_ticks:ticks,callback_span_ticks:ticks,short:false,min_frames:480,max_frames:480,
        callback_ticks:{p99:100},late:0,legs:streams.map(()=>({Observed:6000,Missing:0,SubmitDropped:0}))}};
  });
  return {header, rows, run:()=>compareCallbackArm(method,workload,header,...rows)};
}

test('predeclared names, exact boundary, both references and both routes', () => {
  for (const method of ['C2','B0','B']) for (const workload of ['idle','keys','resize','pair']) {
    const c = control(method,workload,method === 'B' ? 'clap' : 'vst3');
    const [base,flt,candidate] = c.rows.map(r => r.measured);
    candidate.callback_ticks.p99 = 110;
    assert.equal(c.run().callback_budget,'WithinBudget');
    for (const field of ['device_xrun','cpu_gpu','resource_retirement','physical_output'])
      assert.equal(c.run()[field],'NotRun');
    assert.equal(c.run().native_dock_pass,false);
    candidate.callback_ticks.p99++;
    base.late = candidate.late = 1; // Floating is clean; no increase is allowed.
    flt.legs.at(-1).SubmitDropped = candidate.legs.at(-1).SubmitDropped = 1; // Closed is clean.
    base.legs.at(-1).Missing = candidate.legs.at(-1).Missing = 1;
    assert.deepEqual(c.run().failures, ['callback p99 > closed + 10%', 'added deadline misses',
      'route '+(base.legs.length-1)+' added Missing','route '+(base.legs.length-1)+' added SubmitDropped']);
    assert.equal(c.run().callback_budget,'Fail');
  }
});

test('reject cross-ABI, cross-run, cross-route, synthetic or post-hoc comparisons', () => {
  const edits = [
    (h,r) => h.schema='rf1242-native-v1',
    (h,r) => h.method='B',
    (h,r) => h.runner_sha256=h.fixture_sha256,
    (h,r) => h.workload='idle',
    (h,r) => r[2].arm='resize',
    (h,r) => r[1].abi='clap',
    (h,r) => r[1].method='C2',
    (h,r) => r[2].workload_sha256='b'.repeat(64),
    (h,r) => r[0].run_id='another trial',
    (h,r) => r[0].audio.endpoint_hash='b'.repeat(64),
    (h,r) => r[0].audio.qpc_hz/=2,
    (h,r) => r[2].start_qpc=r[0].start_qpc,
    (h,r) => r[2].audio.session_guid=r[1].audio.session_guid,
    (h,r) => r[2].audio.period_frames=r[2].audio.requested_frames=256,
    (h,r) => r[2].audio.streams[1].pid=r[2].sibling_pid=r[2].pid,
    (h,r) => r[2].audio.streams[1].slot=r[2].audio.streams[0].slot,
    (h,r) => r[2].audio.streams[1].attach_sequence=r[1].audio.streams[1].attach_sequence,
    (h,r) => r[2].measured.legs.pop(),
    (h,r) => r[2].measured.legs[1].Missing=null,
    (h,r) => r[2].measured.late=-1,
    (h,r) => r[2].measured.callback_span_ticks--,
    (h,r) => r[2].audio.device_xruns=0,
    (h,r) => r[2].audio.synthetic=true,
    (h,r) => r[2].measured.native_dock_pass=true,
  ];
  for (const edit of edits) {
    const c = control('B0','pair');
    edit(c.header,c.rows);
    assert.throws(c.run, undefined, String(edit));
  }
  assert.throws(()=>callbackPlan('C2','not-a-workload'));
  assert.throws(()=>callbackPlan('something-else','resize'));
});

test('out-of-profile buffer or short legacy sample remains unverified', () => {
  const c = control('C2','resize');
  c.rows[1].measured.short = true;
  assert.equal(c.run().callback_budget,'NotRun');
  c.rows[1].measured.short = false;
  for (const r of c.rows) r.audio.period_frames = r.audio.requested_frames = r.measured.max_frames = 768;
  assert.equal(c.run().callback_budget,'NotRun');
});

test('production candidate uses the fixed pre-measurement arm name and schema', () => {
  const plan = callbackPlan('PROD','keys');
  assert.equal(plan.candidate,'prod-l1-direct');
  assert.equal(plan.closed,'closed');
  assert.equal(plan.floating,'floating');
  const c = control('PROD','keys');
  c.header.schema = 'rf1735-production-callback-v1';
  assert.equal(c.run().callback_budget,'WithinBudget');
  const rows = c.rows.map(row => row.measured);
  rows[2].callback_ticks.p99 = 111;
  assert.equal(c.run().callback_budget,'Fail');
});
