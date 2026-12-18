import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { auditRf1733, RF1733_SCHEMA, RF1733_SEPARATION_SCHEMA, RF1733_WORKLOAD_SHA256 } from './audit-rf1733.mjs';
import { auditSeparationSeries, usable } from './audit-rf1733-separation-series.mjs';
import { playbackDeadline } from './native-audio.mjs';
import { quantiles } from './native-common.mjs';

const HZ = 10_000_000;
const SECONDS = 60;
const RATE = 48_000;
const PERIOD = 480;
const RUN_ID = '1733-test-run';
const HOST_PID = 10;
const CHILD_PID = 20;

const jsonl = rows => rows.map(row => JSON.stringify(row)).join('\n') + '\n';
const sha256 = text => createHash('sha256').update(text).digest('hex');
const hex = ch => ch.repeat(64);
const guid = n => `10000000-0000-0000-0000-${String(n).padStart(12,'0')}`.toUpperCase();

function durationQpc(ticks) {
  return Number((16_666_667n * BigInt(ticks) * BigInt(HZ) + 500_000_000n) / 1_000_000_000n);
}

function audioArm(dir, arm, first, attachSequence, sequence = null, durationBias = 0) {
  const target = SECONDS * RATE;
  const targetTicks = SECONDS * HZ;
  const periodTicks = HZ / 100;
  const rows = [];
  const audio = {
    clock_hz:HZ, qpc_hz:HZ, epoch_frame:0, epoch_qpc:first,
  };
  let frames = 0;
  while (!rows.length || frames < target || rows[rows.length - 1].end_qpc - rows[0].start_qpc < targetTicks) {
    const seq = rows.length;
    const start = first + seq * periodTicks;
    const end = start + 5_000 + durationBias;
    const row = {
      seq, submitted:frames, frames:PERIOD, padding:0,
      start_qpc:start, end_qpc:end, position:frames, position_qpc:start,
      legs:[{stimulus:'primary', status:'Observed', output:'primary',
        stimulus_block:seq + 8, output_block:seq + 6}],
    };
    frames += PERIOD;
    row.deadline_qpc = playbackDeadline(audio,row,frames);
    rows.push(row);
  }
  const text = jsonl(rows);
  writeFileSync(join(dir,`${arm}.audio.jsonl`),text);
  const durations = rows.map(row => row.end_qpc - row.start_qpc);
  const callbackTicks = quantiles([...durations]);
  const legs = [{Observed:rows.length, Missing:0, SubmitDropped:0}];
  const firstRow = rows[0], lastRow = rows[rows.length - 1];
  return {
    row:{
      kind:'arm', schema:sequence?.schema ?? RF1733_SCHEMA, method:'B0', workload_sha256:RF1733_WORKLOAD_SHA256,
      arm, abi:'vst3', run_id:RUN_ID, qpc_hz:HZ, pid:CHILD_PID, host_pid:HOST_PID,
      handle:'PluginHandle(1)', sibling_pid:null, sibling_handle:null, start_qpc:firstRow.start_qpc,
      end_qpc:lastRow.end_qpc + 1_000, endpoint_returned:true,
      before_open_qpc:firstRow.start_qpc - 20 * HZ, post_close_qpc:lastRow.end_qpc + 2_000,
      arm_order:sequence?.order, sequence_index:sequence?.index, sequence_len:sequence?.len,
      ownership:{sessions_registered_end:true}, editor_destroyed:arm === 'closed' ? undefined : true,
      surface_control:arm.endsWith('320x240') ? {set_gui_size:[320,240], before_measurement:true} : undefined,
      endpoint:{host_run:'host-run', slot:0, instance_generation:1, attach_sequence:attachSequence},
    },
    audio:{
      backend:'wasapi-shared', rate:RATE, channels:2, host_pid:HOST_PID,
      session_guid:guid(attachSequence), endpoint_hash:hex('d'), requested_frames:PERIOD,
      buffer_frames:PERIOD * 2, period_frames:PERIOD, warmup:8, clock_hz:HZ, qpc_hz:HZ,
      device_xruns:null, underruns:null, complete:true, reason:null,
      epoch_qpc:firstRow.start_qpc, epoch_frame:0, sample_count:rows.length,
      samples_file:`${arm}.audio.jsonl`, samples_sha256:sha256(text), coverage:'frames+qpc-v1',
      streams:[{pid:CHILD_PID, handle:'PluginHandle(1)', generation:1, host_run:'host-run',
        slot:0, instance_generation:1, attach_sequence:attachSequence}],
      acquisition:{late:0, callback_ticks:callbackTicks, legs},
    },
    first:firstRow.start_qpc, last:lastRow.end_qpc,
  };
}

function activity(dir, arm, start) {
  const rows = [{kind:'activity-header', schema:'rf1733-activity-v1', arm,
    input:'host-wire SendGuiKey; no SendInput; no physical input', workload:'keys'}];
  const inputs = [];
  if (arm !== 'closed') {
    const step = durationQpc(60);
    let target = start + step, id = 0;
    const end = start + SECONDS * HZ;
    while (target < end) {
      const input = {kind:'input', arm, input_id:id, key:'b', key_code:0x42,
        scheduled_qpc:target, down_start_qpc:target + 20,
        down_end_qpc:target + 60, up_end_qpc:target + 100,
        down_ok:true, down_error:null, up_ok:true, up_error:null};
      inputs.push(input);
      rows.push(input);
      ++id;
      target += step;
    }
    rows.push({kind:'activity-complete', arm, inputs:id, end_qpc:end});
  }
  writeFileSync(join(dir,`${arm}.activity.jsonl`),jsonl(rows));
  return inputs;
}

function display(dir, arm, inputs, start) {
  if (arm === 'closed') return;
  const events = new Map(inputs.map(input => [input.down_start_qpc + 199_980, input.input_id + 1]));
  const rows = [];
  let seq = 0;
  for (let present = start + 100_000; present < start + SECONDS * HZ; present += 100_000) {
    const event = events.get(present) ?? (rows.length ? rows[rows.length - 1].marker_event : 0);
    rows.push({source:'DXGI_OUTDUPL_FRAME_INFO.LastPresentTime', run_id:RUN_ID, arm,
      pid:CHILD_PID, host_pid:HOST_PID, qpc_hz:HZ, editor_hwnd:200, child_hwnd:200,
      dock_hwnd:100, generation:1, wgc_generation:null, seq:++seq,
      child_qpc:present - 10_000, present_qpc:present, accumulated_frames:1,
      width:arm.endsWith('320x240') ? 320 : 400, height:arm.endsWith('320x240') ? 240 : 300,
      marker_event:event, marker_kind:event ? 1 : 0,
      adapter:'luid-test', observer_pid:50});
  }
  return rows;
}

function resources(arm, start) {
  const rows = [];
  const baseCpu = arm === 'b0-keys' ? 1_500 : 1_000;
  const memory = arm === 'b0-keys' ? 120 * 1024 * 1024 : 100 * 1024 * 1024;
  const make = (phase,qpc,cpu) => ({run_id:RUN_ID, arm, pid:CHILD_PID, phase, qpc_hz:HZ,
    qpc, read_end_qpc:qpc + 100, processes:[], observer_pid:50, adapter:'luid-test',
    cpu_100ns:cpu, private_bytes:memory, working_set_bytes:memory, handles:100, hwnds:3,
    gpu_percent:arm === 'b0-keys' ? 3 : 2, gpu_bytes:1024 * 1024,
    gpu_host_percent:arm === 'b0-keys' ? 2 : 1, gpu_host_dedicated_bytes:1024 * 1024,
    gpu_engines:null, gpu_dedicated:null, gpu_shared:null, textures:null, leases:null});
  rows.push(make('before',start - HZ,0));
  for (let second = 1; second <= 59; ++second) {
    const phase = second <= 29 ? 'ramp' : second === 30 ? 'warm' : 'steady';
    rows.push(make(phase,start + second * HZ,second * baseCpu));
  }
  rows.push(make('after_close',start + (SECONDS + 1) * HZ,SECONDS * baseCpu));
  return rows;
}

function writeTextureFixture(dir, arms) {
  const rows = [];
  let n = 0;
  for (const arm of ['floating-320x240','b0-320x240']) {
    const row = arms[arm];
    if (!row) continue;
    const object = `0X${(0x1000 + ++n).toString(16).toUpperCase()}`;
    rows.push({schema:'rf1733-d3d11-resource-event-v1', qpc:row.before_open_qpc + HZ,
      pid:HOST_PID, tid:99, event_id:12, opcode:1, task:6, object, surface:'0X2000',
      device:'0X3000', width:320, height:240, format:87, usage:0, bind_flags:32, misc_flags:0});
    rows.push({schema:'rf1733-d3d11-resource-event-v1', qpc:row.post_close_qpc,
      pid:HOST_PID, tid:99, event_id:13, opcode:2, task:6, object, surface:'0X2000',
      device:'0X3000', width:320, height:240, format:87, usage:0, bind_flags:32, misc_flags:0});
  }
  rows.push({schema:'rf1733-d3d11-resource-event-v1', qpc:1000, pid:HOST_PID, tid:99,
    event_id:18, opcode:0, task:6});
  const text = jsonl(rows);
  writeFileSync(join(dir,'d3d11-resource-events.jsonl'),text);
  writeFileSync(join(dir,'d3d11-resource-etw.json'),JSON.stringify({
    schema:'rf1733-d3d11-resource-etw-v1', provider:'{DB6F6DDB-AC77-4E88-8253-819DF9BBF140}',
    keyword:'0x4', session:'contract', qpc_clock:'perf', etl_file:'contract.etl',
    etl_sha256:hex('e'), xml_sha256:hex('f'), events_file:'d3d11-resource-events.jsonl',
    events_sha256:sha256(text), event_rows:rows.length, events_lost:0, buffers_lost:0,
    tracerpt_xml_deleted:true, filter:'contract', stop_status:0,
  },null,2) + '\n');
}

function fixture({separation = false, reverse = false} = {}) {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-audit-'));
  const forward = ['closed','floating','floating-320x240','b0-keys','b0-320x240'];
  const armNames = separation ? reverse ? [...forward].reverse() : forward : ['closed','floating','b0-keys'];
  const schema = separation ? RF1733_SEPARATION_SCHEMA : RF1733_SCHEMA;
  const order = reverse ? 'reverse' : 'forward';
  const starts = Object.fromEntries(armNames.map((arm,i) => [arm,500_000_000 + i * 1_000_000_000]));
  const arms = {};
  const displayRows = [], resourceRows = [];
  for (const [i,arm] of armNames.entries()) {
    const sequence = separation ? {schema, order, index:i, len:armNames.length} : null;
    const durationBias = separation ? {closed:0, floating:0, 'floating-320x240':0, 'b0-keys':100, 'b0-320x240':50}[arm] : 0;
    const made = audioArm(dir,arm,starts[arm],i + 1,sequence,durationBias);
    made.row.audio = made.audio;
    arms[arm] = made.row;
    const inputs = activity(dir,arm,starts[arm]);
    displayRows.push(...(display(dir,arm,inputs,starts[arm]) ?? []));
    resourceRows.push(...resources(arm,starts[arm]));
  }
  const header = {kind:'run', schema, method:'B0', workload:'keys',
    workload_sha256:RF1733_WORKLOAD_SHA256, abi:'vst3', machine:'contract-test-machine',
    suite:separation ? 'separation' : undefined, arm_order:separation ? order : undefined,
    arm_sequence:separation ? armNames : undefined,
    os:'windows', release:true, seconds:SECONDS, host_pid:HOST_PID,
    fixture_sha256:hex('a'), runner_sha256:hex('b'), executable_sha256:hex('c'),
    run_id:RUN_ID, qpc_hz:HZ};
  writeFileSync(join(dir,'run.jsonl'),jsonl([header,...armNames.map(arm => arms[arm]),
    {kind:'cleanup', schema, run_id:RUN_ID, qpc_hz:HZ},
    {kind:'lease-release', schema, run_id:RUN_ID, qpc_hz:HZ, result:true}]));
  writeFileSync(join(dir,'display.jsonl'),jsonl(displayRows));
  writeFileSync(join(dir,'resources.jsonl'),jsonl(resourceRows));
  writeFileSync(join(dir,'observer.jsonl'),'');
  if (separation) writeTextureFixture(dir,arms);
  return dir;
}

test('rf1733 auditor reconstructs audio/visual/resources and detects the negative control', async () => {
  const report = await auditRf1733(fixture());
  assert.equal(report.audio.verdict,'Pass');
  assert.equal(report.audio.positive_control.pass,true);
  assert.equal(report.audio.negative_control.detected,true);
  assert.equal(report.visual.verdict,'Pass');
  assert.equal(report.visual.positive_control.pass,true);
  assert.equal(report.visual.arms['b0-keys'].matches,59);
  assert.equal(report.visual.arms['b0-keys'].latency_ms.p95 <= 100,true);
  assert.deepEqual(report.resources.failures,[]);
  assert.equal(report.resources.verdict,'NotRun');
  assert.equal(report.verdict,'NotRun');
  assert.ok(report.not_run.some(reason => reason.includes('device_xrun')));
});

test('rf1733 separation auditor validates controlled arms, texture evidence, and reverse order', async () => {
  for (const reverse of [false,true]) {
    const report = await auditRf1733(fixture({separation:true,reverse}));
    assert.equal(report.schema,RF1733_SEPARATION_SCHEMA);
    assert.equal(report.arm_order,reverse ? 'reverse' : 'forward');
    assert.equal(report.audio.verdict,'Pass');
    assert.equal(report.visual.verdict,'Pass');
    assert.equal(report.visual.controlled_size['floating-320x240'].pass,true);
    assert.equal(report.visual.controlled_size['b0-320x240'].pass,true);
    assert.equal(report.resources.texture.verdict,'Pass');
    assert.equal(report.resources.texture.positive_control['floating-320x240'].pass,true);
    assert.equal(report.resources.texture.positive_control['b0-320x240'].pass,true);
    assert.equal(report.resources.gpu.host_scope.utilization.floating.n,29);
    assert.deepEqual(report.resources.failures,[]);
    assert.equal(report.separation.unit.includes('QPC ticks'),true);
    for (const field of ['mean','p50','p99'])
      assert.deepEqual(Object.keys(report.separation.deltas[field]),[
        'canonical_paired_b0_minus_floating',
        'topology_at_fixed_size_b0_minus_floating',
        'b0_size_effect_large_minus_control',
        'floating_size_effect_natural_minus_control',
      ]);
  }
});

test('rf1733 separation series requires validated directional data and classifies fixed-size topology', async () => {
  const forward = fixture({separation:true});
  const reverse = fixture({separation:true,reverse:true});
  const forwardReport = await auditRf1733(forward);
  assert.equal(usable(forwardReport),true);
  const series = await auditSeparationSeries(forward,reverse);
  assert.equal(series.verdict,'Pass');
  assert.deepEqual(series.classification,['topology-independent-positive']);
  assert.equal(series.identity.same_endpoint_hash,true);
  assert.equal(series.metrics.mean.topology_at_fixed_size_b0_minus_floating.forward,50);
  assert.equal(series.metrics.mean.topology_at_fixed_size_b0_minus_floating.reverse,50);
  assert.equal(series.metrics.mean.canonical_paired_b0_minus_floating.sign_consistent,true);
});
