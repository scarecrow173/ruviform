// RF #1733 independent auditor. It consumes raw acquisition rows only; no
// verdict field in those rows is trusted, and absent device/OS measurements
// remain NotRun rather than becoming zero.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { actual, check, digest, findings, natural, positive, quantiles, records } from './native-common.mjs';
import { measureAudio } from './native-audio.mjs';
import { compareCallbackArm } from './native-arm-budget.mjs';

export const RF1733_SCHEMA = 'rf1733-direct-callback-v1';
export const RF1733_WORKLOAD_SHA256 = '9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455';
const ARMS = ['closed', 'floating', 'b0-keys'];
const EDITOR_ARMS = ['floating', 'b0-keys'];
const TICK_NS = 16_666_667n;
const WARMUP_TICKS = 60n;
const KEY_EVERY_TICKS = 60n;
const VISUAL_P95_MS = 100;

async function rows(file, optional = false) {
  const out = [];
  for await (const row of records(file, optional)) out.push(row);
  return out;
}

function sha256(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

function durationQpc(hz, ticks) {
  return Number((TICK_NS * BigInt(ticks) * BigInt(hz) + 500_000_000n) / 1_000_000_000n);
}

function expectedInputCount(hz, seconds) {
  const end = BigInt(seconds) * BigInt(hz);
  let target = BigInt(durationQpc(hz, Number(WARMUP_TICKS))), n = 0;
  const step = BigInt(durationQpc(hz, Number(KEY_EVERY_TICKS)));
  while (target < end) {
    ++n;
    target += step;
  }
  return n;
}

function ms(delta, hz) {
  return delta * 1000 / hz;
}

function measurementEnd(armRow) {
  return armRow.start_qpc + 60 * armRow.qpc_hz;
}

function mean(values) {
  return values.reduce((a,b) => a + b, 0) / values.length;
}

function provenance(dir, names) {
  const out = {};
  for (const name of names) {
    const file = path.join(dir, name);
    if (existsSync(file)) out[name] = {bytes: readFileSync(file).length, sha256: sha256(file)};
  }
  return out;
}

function validateHeader(header) {
  actual(header, header.abi);
  check(header.kind === 'run' && header.schema === RF1733_SCHEMA && header.method === 'B0' &&
    header.workload === 'keys' && header.workload_sha256 === RF1733_WORKLOAD_SHA256,
    'not a predeclared RF#1733 B0 keys run');
  check(header.machine !== 'unrecorded', 'hardware/machine identity unrecorded');
  check(header.os === 'windows' && header.release === true && header.seconds === 60,
    'not the fixed 60 second Windows release acquisition');
  check(['vst3','clap'].includes(header.abi) && positive(header.host_pid) && positive(header.qpc_hz),
    'missing ABI, host or clock identity');
  check(digest(header.fixture_sha256) && digest(header.runner_sha256) && digest(header.executable_sha256),
    'missing executable/fixture hashes');
}

function validateArmRows(all) {
  const arms = all.filter(row => row.kind === 'arm');
  check(arms.length === 3 && ARMS.every((name,i) => arms[i].arm === name),
    'expected exactly closed/floating/b0-keys arm rows in order');
  for (const row of arms) {
    check(row.schema === RF1733_SCHEMA && row.method === 'B0' &&
      row.workload_sha256 === RF1733_WORKLOAD_SHA256 && positive(row.pid) &&
      positive(row.start_qpc) && row.end_qpc >= row.start_qpc + 60 * row.qpc_hz,
      'malformed RF#1733 arm row');
    check(row.ownership?.sessions_registered_end === true, `${row.arm}: editor session ownership was not retired`);
    if (row.arm !== 'closed') check(row.editor_destroyed === true, `${row.arm}: editor HWND survived close`);
  }
  return Object.fromEntries(arms.map(row => [row.arm, row]));
}

async function auditAudio(dir, header, armRows) {
  for (const name of ARMS) {
    const row = armRows[name];
    actual(row, header.abi);
    row.measured = await measureAudio(dir, header, row);
  }
  const compared = compareCallbackArm('B0','keys',header,
    armRows.closed,armRows.floating,armRows['b0-keys']);
  const observed = arm => armRows[arm].measured.legs.every(leg => positive(leg.Observed));
  const positiveControl = {
    kind:'real-endpoint positive control',
    pass:observed('closed') && observed('floating'),
    detail:'closed and Floating references each produced independently reconstructed WASAPI callback rows',
  };

  const candidate = structuredClone(armRows['b0-keys']);
  const base = armRows.closed.measured, floating = armRows.floating.measured;
  candidate.measured.callback_ticks.p99 = base.callback_ticks.p99 * 2 + 1;
  candidate.measured.late = Math.min(base.late,floating.late) + 1;
  for (const [i,leg] of candidate.measured.legs.entries()) {
    leg.Missing = Math.min(base.legs[i].Missing,floating.legs[i].Missing) + 1;
    leg.SubmitDropped = Math.min(base.legs[i].SubmitDropped,floating.legs[i].SubmitDropped) + 1;
  }
  const negativeCompared = compareCallbackArm('B0','keys',header,
    armRows.closed,armRows.floating,candidate);
  const negativeControl = {
    kind:'in-memory negative control over independently reconstructed rows',
    synthetic_control:true,
    tampering:{
      callback_p99_ticks:candidate.measured.callback_ticks.p99,
      added_deadline_misses:candidate.measured.late,
      added_missing: candidate.measured.legs.map(leg => leg.Missing),
      added_submit_dropped: candidate.measured.legs.map(leg => leg.SubmitDropped),
    },
    detected:negativeCompared.callback_budget === 'Fail' && negativeCompared.failures.length >= 3,
    failures:negativeCompared.failures,
  };

  return {
    verdict:compared.callback_budget === 'WithinBudget' ? 'Pass' :
      compared.callback_budget === 'Fail' ? 'Fail' : 'NotRun',
    budget:compared,
    positive_control:positiveControl,
    negative_control:negativeControl,
    measured:Object.fromEntries(ARMS.map(name => [name,armRows[name].measured])),
    endpoint:Object.fromEntries(ARMS.map(name => [name,{
      period_frames:armRows[name].audio.period_frames,
      buffer_frames:armRows[name].audio.buffer_frames,
      session_guid:armRows[name].audio.session_guid,
      endpoint_hash:armRows[name].audio.endpoint_hash,
      coverage:armRows[name].audio.coverage,
      device_xruns:armRows[name].audio.device_xruns,
      underruns:armRows[name].audio.underruns,
    }])),
    not_run:[
      'device_xrun: no independent real-device xrun signal in WASAPI shared mode',
      'physical_output: no loopback/photonic output observation',
    ],
  };
}

function validateActivity(activityRows, armRow, hz) {
  const arm = armRow.arm;
  check(activityRows[0]?.kind === 'activity-header' && activityRows[0].arm === arm &&
    activityRows[0].schema === 'rf1733-activity-v1', `missing ${arm} activity header`);
  const inputs = activityRows.filter(row => row.kind === 'input');
  if (arm === 'closed') {
    check(inputs.length === 0, 'closed arm received editor input');
    return {verdict:'Pass', inputs, expected_inputs:0, max_schedule_delay_ms:0};
  }
  const expected = expectedInputCount(hz, 60);
  const complete = activityRows.find(row => row.kind === 'activity-complete');
  const f = findings();
  if (!complete || complete.inputs !== expected || inputs.length !== expected)
    f.gap(`input journal incomplete: got ${inputs.length}, expected ${expected}`);
  const step = durationQpc(hz,Number(KEY_EVERY_TICKS));
  let target = armRow.start_qpc + durationQpc(hz,Number(WARMUP_TICKS));
  let maxDelay = 0;
  for (const [i,input] of inputs.entries()) {
    if (input.input_id !== i || input.key_code !== 0x42 || input.scheduled_qpc !== target ||
      input.down_start_qpc < target || input.down_end_qpc < input.down_start_qpc ||
      input.up_end_qpc < input.down_end_qpc || input.up_end_qpc > armRow.end_qpc + hz)
      f.gap(`input ${i} violated the fixed journal schedule`);
    if (input.down_ok !== true || input.up_ok !== true || input.down_error != null || input.up_error != null)
      f.gap(`input ${i} was not delivered through the host-wire path`);
    maxDelay = Math.max(maxDelay,ms(input.down_start_qpc - target,hz));
    target += step;
  }
  const result = f.result();
  return {...result, inputs, expected_inputs:expected, max_schedule_delay_ms:maxDelay};
}

function visualRowsFor(displayRows, armRow) {
  const rowsForArm = displayRows.filter(row => row.arm === armRow.arm);
  rowsForArm.sort((a,b) => a.present_qpc - b.present_qpc);
  for (const row of rowsForArm) {
    check(row.source === 'DXGI_OUTDUPL_FRAME_INFO.LastPresentTime' && row.run_id === armRow.run_id &&
      row.qpc_hz === armRow.qpc_hz && row.pid === armRow.pid && row.host_pid === armRow.host_pid &&
      positive(row.present_qpc) && positive(row.child_qpc) && row.child_qpc <= row.present_qpc &&
      natural(row.marker_event) && natural(row.seq), 'malformed desktop observation row');
  }
  for (let i = 1; i < rowsForArm.length; ++i)
    check(rowsForArm[i].present_qpc > rowsForArm[i - 1].present_qpc,
      'desktop observation clock reversal');
  return rowsForArm;
}

function matchVisual(armRow, displayRows, inputs, gaps) {
  const f = findings();
  if (!displayRows.length) {
    f.gap('no attributed desktop rows for arm');
    return {...f.result(), matches:0, missing_inputs:inputs.map(input => input.input_id)};
  }
  const quarterHz = Math.floor(armRow.qpc_hz / 4);
  if (displayRows[0].present_qpc > armRow.start_qpc + quarterHz ||
    displayRows[displayRows.length - 1].present_qpc < measurementEnd(armRow) - quarterHz)
    f.gap('desktop observation does not cover the fixed measurement window');
  if (gaps.length) f.gap('desktop observation gap: ' + gaps.map(gap => gap.reason).join('; '));

  const latencies = [], missing = [];
  let cursor = 0, baseline = null;
  for (const [index,input] of inputs.entries()) {
    while (cursor < displayRows.length && displayRows[cursor].present_qpc < input.down_start_qpc) {
      baseline = Math.max(baseline ?? 0,displayRows[cursor].marker_event);
      ++cursor;
    }
    if (baseline === null) {
      f.gap('no desktop token baseline before first input');
      break;
    }
    const deadline = index + 1 < inputs.length ? inputs[index + 1].down_start_qpc : measurementEnd(armRow);
    let found = null, scan = cursor;
    for (; scan < displayRows.length && displayRows[scan].present_qpc < deadline; ++scan) {
      const row = displayRows[scan];
      if ((row.marker_kind === 1 || row.marker_kind === 2) && row.marker_event > baseline) {
        found = row;
        break;
      }
    }
    if (!found) {
      missing.push(input.input_id);
      continue;
    }
    latencies.push(ms(found.present_qpc - input.down_start_qpc,armRow.qpc_hz));
    baseline = found.marker_event;
    cursor = scan + 1;
  }
  const stats = quantiles([...latencies]);
  if (missing.length || latencies.length !== inputs.length)
    f.fail(`input→visual correlation incomplete: ${latencies.length}/${inputs.length}`);
  if (!stats || stats.p95 > VISUAL_P95_MS)
    f.fail(`input→visual p95 ${stats?.p95 ?? 'unmeasured'} ms exceeds ${VISUAL_P95_MS} ms`);
  const result = f.result();
  return {...result, matches:latencies.length, total_inputs:inputs.length,
    missing_inputs:missing, latency_ms:stats, max_latency_ms:stats?.max ?? null};
}

async function auditVisual(dir, armRows) {
  const displayPath = path.join(dir,'display.jsonl');
  const observerPath = path.join(dir,'observer.jsonl');
  if (!existsSync(displayPath) || !existsSync(observerPath))
    return {verdict:'NotRun', not_run:['independent desktop observer output is absent'], arms:{}, positive_control:{pass:false}};
  const displayRows = await rows(displayPath,true);
  const observerRows = await rows(observerPath,true);
  const activity = {};
  for (const arm of ARMS) {
    const file = path.join(dir,`${arm}.activity.jsonl`);
    activity[arm] = validateActivity(await rows(file),armRows[arm],armRows[arm].qpc_hz);
  }
  const visualGap = reason => /desktop|dock|marker|HWND|token|output|frame|DPI|clipped|occluded|foreign/i.test(reason);
  const arms = {};
  for (const arm of EDITOR_ARMS) {
    const rowsForArm = visualRowsFor(displayRows,armRows[arm]);
    const gaps = observerRows.filter(row => row.kind === 'gap' && row.arm === arm &&
      row.stage === 'start' && visualGap(row.reason ?? ''));
    const journal = activity[arm];
    if (journal.verdict === 'NotRun') {
      arms[arm] = {...journal, matches:0};
    } else {
      arms[arm] = matchVisual(armRows[arm],rowsForArm,journal.inputs,gaps);
      arms[arm].activity = {...journal, inputs:undefined};
    }
  }
  const positiveControl = {
    kind:'L1 Floating optical positive control',
    pass:(arms.floating?.matches ?? 0) > 0,
    matches:arms.floating?.matches ?? 0,
  };
  if (!positiveControl.pass) {
    for (const arm of EDITOR_ARMS) {
      arms[arm] = {verdict:'NotRun', failures:[], not_run:['Floating visual positive control produced no correlation'],
        raw_arm_result:arms[arm], matches:arms[arm].matches ?? 0};
    }
  }
  const combined = findings();
  for (const arm of EDITOR_ARMS) {
    if (arms[arm].verdict === 'Fail') combined.fail(`${arm}: ${arms[arm].failures.join('; ')}`);
    if (arms[arm].verdict === 'NotRun') combined.gap(`${arm}: ${arms[arm].not_run.join('; ')}`);
  }
  if (!positiveControl.pass) combined.gap('Floating positive control produced no input→visual correlation');
  const result = combined.result();
  return {...result, arms, positive_control:positiveControl,
    negative_control:{verdict:'NotRun', reason:'resource/visual negative-control hooks are not implemented; endpoint negative control is the predeclared oracle control'}};
}

function resourceRowsByArm(resourceRows, armRows) {
  const out = {};
  for (const arm of ARMS) {
    const rowsForArm = resourceRows.filter(row => row.arm === arm && row.run_id === armRows[arm].run_id);
    rowsForArm.sort((a,b) => a.qpc - b.qpc);
    for (const row of rowsForArm) {
      check(row.qpc_hz === armRows[arm].qpc_hz && positive(row.qpc) && row.read_end_qpc >= row.qpc &&
        natural(row.cpu_100ns) && natural(row.private_bytes) && natural(row.handles),
        'malformed resource row');
    }
    for (let i = 1; i < rowsForArm.length; ++i)
      check(rowsForArm[i].qpc > rowsForArm[i - 1].qpc,'resource observation clock reversal');
    out[arm] = rowsForArm;
  }
  return out;
}

function resourceStats(rowsForArm) {
  const steady = rowsForArm.filter(row => row.phase === 'steady');
  if (steady.length < 20) return {error:'fewer than 20 steady resource samples'};
  const cpu = [];
  for (let i = 1; i < rowsForArm.length; ++i) {
    const prev = rowsForArm[i - 1], row = rowsForArm[i];
    if (row.phase !== 'steady') continue;
    cpu.push((row.cpu_100ns - prev.cpu_100ns) / 1e5 * row.qpc_hz / (row.qpc - prev.qpc));
  }
  if (cpu.length < 20) return {error:'fewer than 20 steady CPU deltas'};
  const memory = steady.map(row => row.private_bytes);
  const first = steady[0], last = steady[steady.length - 1];
  const growth = {
    private_bytes:first.private_bytes ? (last.private_bytes - first.private_bytes) / first.private_bytes : null,
    handles:first.handles ? (last.handles - first.handles) / first.handles : null,
  };
  const beforeOpen = rowsForArm.find(row => row.phase === 'before');
  const afterClose = rowsForArm.find(row => row.phase === 'after_close');
  return {cpu, cpu_mean:mean(cpu), cpu_quantiles:quantiles([...cpu]),
    memory_mean:mean(memory), steady_count:steady.length, growth,
    first_steady:first, last_steady:last, before_open:beforeOpen, after_close:afterClose};
}

function compareResources(byArm, gaps) {
  const f = findings();
  const stats = {}, retirement = {}, gpu = {observed:true};
  for (const arm of ARMS) {
    stats[arm] = resourceStats(byArm[arm]);
    if (stats[arm].error) f.gap(`${arm}: ${stats[arm].error}`);
  }
  if (gaps.length) f.gap('resource observation gap: ' + gaps.map(gap => gap.reason).join('; '));
  if (!Object.values(stats).some(stat => stat.error)) {
    const cpuMeanDelta = stats['b0-keys'].cpu_mean - stats.floating.cpu_mean;
    const cpuP95Delta = stats['b0-keys'].cpu_quantiles.p95 - stats.floating.cpu_quantiles.p95;
    const memoryDelta = stats['b0-keys'].memory_mean - stats.floating.memory_mean;
    if (cpuMeanDelta > 10) f.fail(`B0 CPU mean delta ${cpuMeanDelta.toFixed(3)}% exceeds +10% of one core`);
    if (cpuP95Delta > 15) f.fail(`B0 CPU p95 delta ${cpuP95Delta.toFixed(3)}% exceeds +15% of one core`);
    if (memoryDelta > 256 * 1024 * 1024) f.fail('B0 private memory delta exceeds +256 MiB');
    for (const arm of ARMS) {
      const growth = stats[arm].growth;
      if ((growth.private_bytes ?? 0) >= 0.05 || (growth.handles ?? 0) >= 0.05)
        f.fail(`${arm}: steady resource growth exceeds 5%`);
    }

    const gpuPairs = ARMS.map(arm => {
      const steady = byArm[arm].filter(row => row.phase === 'steady');
      return steady.length > 0 && steady.every(row => row.gpu_percent != null && row.gpu_bytes != null);
    });
    if (gpuPairs.every(Boolean)) {
      const percent = arm => byArm[arm].filter(row => row.phase === 'steady' && row.gpu_percent != null)
        .map(row => row.gpu_percent);
      const floatingQ = quantiles([...percent('floating')]);
      const b0Q = quantiles([...percent('b0-keys')]);
      if (!floatingQ || !b0Q) f.gap('GPU utilization samples missing in steady phase');
      else {
        if (b0Q.p95 - floatingQ.p95 > 10) f.fail('B0 GPU utilization p95 delta exceeds +10 points');
        gpu.utilization = {floating:floatingQ,b0_keys:b0Q};
      }
      const bytes = arm => byArm[arm].filter(row => row.phase === 'steady' && row.gpu_bytes != null)
        .map(row => row.gpu_bytes);
      const memoryDeltaGpu = mean(bytes('b0-keys')) - mean(bytes('floating'));
      if (memoryDeltaGpu > 256 * 1024 * 1024) f.fail('B0 GPU memory delta exceeds +256 MiB');
      gpu.bytes_delta = memoryDeltaGpu;
    } else {
      gpu.observed = false;
      f.gap('GPU utilization/bytes attribution unavailable for one or more arms');
    }

    for (const arm of ARMS) {
      const before = stats[arm].before_open, after = stats[arm].after_close;
      if (!before || !after) {
        f.gap(`${arm}: missing before-open or post-close+1s resource sample`);
        continue;
      }
      const item = {
        private_bytes_delta:after.private_bytes - before.private_bytes,
        handles_delta:after.handles - before.handles,
        hwnd_delta:(after.hwnds ?? 0) - (before.hwnds ?? 0),
        gpu_bytes_delta:after.gpu_bytes != null && before.gpu_bytes != null ?
          after.gpu_bytes - before.gpu_bytes : null,
      };
      retirement[arm] = item;
      if (Math.abs(item.private_bytes_delta) > 32 * 1024 * 1024)
        f.fail(`${arm}: private bytes did not retire within ±32 MiB`);
      if (Math.abs(item.handles_delta) > before.handles * 0.05)
        f.fail(`${arm}: handle count did not retire within ±5%`);
      if (item.hwnd_delta > 0) f.fail(`${arm}: HWND count increased after close`);
      if (item.gpu_bytes_delta == null) f.gap(`${arm}: GPU byte retirement unobserved`);
      else if (Math.abs(item.gpu_bytes_delta) > 32 * 1024 * 1024)
        f.fail(`${arm}: GPU bytes did not retire within ±32 MiB`);
      f.gap(`${arm}: texture/lease retirement cannot be independently counted by this observer`);
    }
  }
  const result = f.result();
  return {...result, stats:Object.fromEntries(Object.entries(stats).map(([arm,stat]) => [arm,stat.error ? stat : {
    cpu_mean_percent:stat.cpu_mean, cpu_quantiles:stat.cpu_quantiles,
    memory_mean_bytes:stat.memory_mean, steady_count:stat.steady_count, growth:stat.growth,
  }])), retirement, gpu};
}

async function auditResources(dir, armRows) {
  const resourcePath = path.join(dir,'resources.jsonl');
  const observerPath = path.join(dir,'observer.jsonl');
  if (!existsSync(resourcePath) || !existsSync(observerPath))
    return {verdict:'NotRun', not_run:['independent resource observer output is absent']};
  const resourceRows = await rows(resourcePath,true);
  const observerRows = await rows(observerPath,true);
  if (!resourceRows.length) return {verdict:'NotRun', not_run:['resource observer wrote no samples']};
  const resourceGap = row => row.kind === 'gap' &&
    /resource|process|sampler|target executable|device runner/i.test(row.reason ?? '');
  return compareResources(resourceRowsByArm(resourceRows,armRows),observerRows.filter(resourceGap));
}

export async function auditRf1733(dir) {
  const all = await rows(path.join(dir,'run.jsonl'));
  const header = all.find(row => row.kind === 'run');
  validateHeader(header);
  const armRows = validateArmRows(all);
  const audio = await auditAudio(dir,header,armRows);
  const visual = await auditVisual(dir,armRows);
  const resources = await auditResources(dir,armRows);
  const combined = findings();
  for (const [lane,result] of Object.entries({audio,visual,resources})) {
    if (result.verdict === 'Fail') combined.fail(`${lane}: ${(result.failures ?? []).join('; ') || 'lane failed'}`);
    if (result.verdict === 'NotRun') combined.gap(`${lane}: ${(result.not_run ?? []).join('; ') || 'lane not run'}`);
  }
  combined.gap('device_xrun remains unobserved; zero is not inferred');
  combined.gap('GPU detail and texture/lease retirement are only partially observable');
  combined.gap('physical output is not observed');
  const result = combined.result();
  return {
    oracle:'rf1733-independent-audit-v1',
    schema:RF1733_SCHEMA,
    verdict:result.verdict,
    failures:result.failures,
    not_run:result.not_run,
    unsupported:[],
    positive_control:{
      audio:audio.positive_control,
      visual:visual.positive_control,
    },
    negative_control:{
      audio:audio.negative_control,
      visual:visual.negative_control,
    },
    audio,
    visual,
    resources,
    artifacts:provenance(dir,[
      'run.jsonl','live.json','observer.jsonl','display.jsonl','resources.jsonl',
      'closed.audio.jsonl','floating.audio.jsonl','b0-keys.audio.jsonl',
      'closed.activity.jsonl','floating.activity.jsonl','b0-keys.activity.jsonl',
    ]),
  };
}

async function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1733.mjs <evidence-dir>');
    process.exit(64);
  }
  try {
    const report = await auditRf1733(dir);
    console.log(JSON.stringify(report,null,2));
    process.exit(report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 1);
  } catch (error) {
    console.log(JSON.stringify({oracle:'rf1733-independent-audit-v1',verdict:'Invalid',
      error:error instanceof Error ? error.message : String(error)},null,2));
    process.exit(1);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) await main();
