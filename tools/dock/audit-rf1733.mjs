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
export const RF1733_SEPARATION_SCHEMA = 'rf1733-separation-callback-v1';
export const RF1735_PRODUCTION_SCHEMA = 'rf1735-production-callback-v1';
export const RF1733_WORKLOAD_SHA256 = '9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455';
const CANONICAL_ARMS = ['closed', 'floating', 'b0-keys'];
const SEPARATION_FORWARD = ['closed', 'floating', 'floating-320x240', 'b0-keys', 'b0-320x240'];
const SEPARATION_REVERSE = [...SEPARATION_FORWARD].reverse();
const PRODUCTION_FORWARD = ['closed', 'floating', 'prod-l1-direct'];
const PRODUCTION_REVERSE = [...PRODUCTION_FORWARD].reverse();
const PRODUCTION_ORDERS = {
  forward:PRODUCTION_FORWARD,
  reverse:PRODUCTION_REVERSE,
  'closed-prod-floating':['closed','prod-l1-direct','floating'],
  'floating-closed-prod':['floating','closed','prod-l1-direct'],
  'floating-prod-closed':['floating','prod-l1-direct','closed'],
  'prod-closed-floating':['prod-l1-direct','closed','floating'],
};
const CANONICAL_EDITOR_ARMS = ['floating', 'b0-keys'];
const SEPARATION_EDITOR_ARMS = ['floating', 'floating-320x240', 'b0-keys', 'b0-320x240'];
const PRODUCTION_EDITOR_ARMS = ['floating', 'prod-l1-direct'];
const SMALL_ARMS = ['floating-320x240', 'b0-320x240'];
const TICK_NS = 16_666_667n;
const WARMUP_TICKS = 60n;
const KEY_EVERY_TICKS = 60n;
const VISUAL_P95_MS = 100;

async function rows(file, optional = false) {
  const out = [];
  for await (const row of records(file, optional)) out.push(row);
  return out;
}

function parseJsonLines(text, file) {
  return text.split(/\r?\n/).filter(line => line.length > 0).map((line,index) => {
    let row;
    try { row = JSON.parse(line); }
    catch { throw new Error(`${file}:${index + 1}: invalid JSON`); }
    check(row && typeof row === 'object' && !Array.isArray(row), `${file}:${index + 1}: not a record`);
    return row;
  });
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
  return armRow.start_qpc + (armRow.segment_seconds ?? 60) * armRow.qpc_hz;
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

function schemaInfo(header) {
  if (header.schema === RF1733_SCHEMA)
    return {schema:header.schema, arms:CANONICAL_ARMS, editorArms:CANONICAL_EDITOR_ARMS,
      separation:false, production:false, method:'B0', candidate:'b0-keys', ordered:false,
      order:header.arm_order ?? 'forward'};
  if (header.schema === RF1733_SEPARATION_SCHEMA) {
    const expected = header.arm_order === 'forward' ? SEPARATION_FORWARD :
      header.arm_order === 'reverse' ? SEPARATION_REVERSE : null;
    check(header.suite === 'separation' && Array.isArray(expected) &&
      JSON.stringify(header.arm_sequence) === JSON.stringify(expected),
      'not a predeclared RF#1733 separation order');
    return {schema:header.schema, arms:expected, editorArms:SEPARATION_EDITOR_ARMS,
      separation:true, production:false, method:'B0', candidate:'b0-keys', ordered:true,
      order:header.arm_order};
  }
  if (header.schema === RF1735_PRODUCTION_SCHEMA) {
    const expected = PRODUCTION_ORDERS[header.arm_order] ?? null;
    check(header.suite === 'production' && Array.isArray(expected) &&
      JSON.stringify(header.arm_sequence) === JSON.stringify(expected),
      'not a predeclared RF#1735 production order');
    return {schema:header.schema, arms:expected, editorArms:PRODUCTION_EDITOR_ARMS,
      separation:false, production:true, method:'PROD', candidate:'prod-l1-direct', ordered:true,
      order:header.arm_order};
  }
  check(false, 'not a predeclared RF#1733/RF#1735 schema');
}

function validateHeader(header) {
  actual(header, header.abi);
  check(header.kind === 'run' &&
    [RF1733_SCHEMA,RF1733_SEPARATION_SCHEMA,RF1735_PRODUCTION_SCHEMA].includes(header.schema) &&
    header.workload === 'keys' &&
    header.workload_sha256 === RF1733_WORKLOAD_SHA256,
    'not a predeclared RF#1733/RF#1735 keys run');
  const info = schemaInfo(header);
  check(header.method === info.method, 'run method does not match the predeclared suite');
  if (!info.ordered) check(header.arm_order == null || header.arm_order === 'forward',
    'canonical RF#1733 run uses the fixed forward order');
  check(header.machine !== 'unrecorded', 'hardware/machine identity unrecorded');
  check(header.os === 'windows' && header.release === true && header.seconds === 60,
    'not the fixed 60 second Windows release acquisition');
  check(['vst3','clap'].includes(header.abi) && positive(header.host_pid) && positive(header.qpc_hz),
    'missing ABI, host or clock identity');
  check(digest(header.fixture_sha256) && digest(header.runner_sha256) && digest(header.executable_sha256),
    'missing executable/fixture hashes');
  return info;
}

function validateArmRows(all, info) {
  const arms = all.filter(row => row.kind === 'arm');
  check(arms.length === info.arms.length && info.arms.every((name,i) => arms[i].arm === name),
    'arm rows do not match the predeclared execution order');
  for (const [i,row] of arms.entries()) {
    check(row.schema === info.schema && row.method === info.method &&
      row.workload_sha256 === RF1733_WORKLOAD_SHA256 && positive(row.pid) &&
      positive(row.start_qpc) && row.end_qpc >= row.start_qpc + 60 * row.qpc_hz,
      'malformed RF#1733 arm row');
    if (info.ordered)
      check(row.sequence_index === i && row.sequence_len === info.arms.length &&
        row.arm_order === info.order,
        'sequence metadata mismatch');
    check(row.ownership?.sessions_registered_end === true, `${row.arm}: editor session ownership was not retired`);
    if (row.arm !== 'closed') check(row.editor_destroyed === true, `${row.arm}: editor HWND survived close`);
  }
  return Object.fromEntries(arms.map(row => [row.arm, row]));
}

async function auditAudio(dir, header, armRows, info) {
  for (const name of info.arms) {
    const row = armRows[name];
    actual(row, header.abi);
    row.measured = await measureAudio(dir, header, row);
  }
  const compared = compareCallbackArm(info.method,'keys',header,
    armRows.closed,armRows.floating,armRows[info.candidate]);
  const observed = arm => armRows[arm].measured.legs.every(leg => positive(leg.Observed));
  const positiveControl = {
    kind:'real-endpoint positive control',
    pass:observed('closed') && observed('floating'),
    detail:'closed and Floating references each produced independently reconstructed WASAPI callback rows',
  };

  const candidate = structuredClone(armRows[info.candidate]);
  const base = armRows.closed.measured, floating = armRows.floating.measured;
  candidate.measured.callback_ticks.p99 = base.callback_ticks.p99 * 2 + 1;
  candidate.measured.late = Math.min(base.late,floating.late) + 1;
  for (const [i,leg] of candidate.measured.legs.entries()) {
    leg.Missing = Math.min(base.legs[i].Missing,floating.legs[i].Missing) + 1;
    leg.SubmitDropped = Math.min(base.legs[i].SubmitDropped,floating.legs[i].SubmitDropped) + 1;
  }
  const negativeCompared = compareCallbackArm(info.method,'keys',header,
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
    measured:Object.fromEntries(info.arms.map(name => [name,armRows[name].measured])),
    endpoint:Object.fromEntries(info.arms.map(name => [name,{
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

export function validateActivity(activityRows, armRow, hz) {
  const arm = armRow.arm;
  check(activityRows[0]?.kind === 'activity-header' && activityRows[0].arm === arm &&
    activityRows[0].schema === 'rf1733-activity-v1', `missing ${arm} activity header`);
  const inputs = activityRows.filter(row => row.kind === 'input');
  if (arm === 'closed') {
    check(inputs.length === 0, 'closed arm received editor input');
    return {verdict:'Pass', inputs, expected_inputs:0, max_schedule_delay_ms:0};
  }
  const expected = expectedInputCount(hz, armRow.segment_seconds ?? 60);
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

export function visualRowsFor(displayRows, armRow) {
  const rowsForArm = displayRows.filter(row => row.arm === armRow.arm &&
    (armRow.kind !== 'arm-segment' || row.segment_index === armRow.segment_index));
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

export function matchVisual(armRow, displayRows, inputs, gaps) {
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

async function auditVisual(dir, armRows, info) {
  const displayPath = path.join(dir,'display.jsonl');
  const observerPath = path.join(dir,'observer.jsonl');
  if (!existsSync(displayPath) || !existsSync(observerPath))
    return {verdict:'NotRun', not_run:['independent desktop observer output is absent'], arms:{}, positive_control:{pass:false}};
  const displayRows = await rows(displayPath,true);
  const observerRows = await rows(observerPath,true);
  const activity = {};
  for (const arm of info.arms) {
    const file = path.join(dir,`${arm}.activity.jsonl`);
    activity[arm] = validateActivity(await rows(file),armRows[arm],armRows[arm].qpc_hz);
  }
  const visualGap = reason => /desktop|dock|marker|HWND|token|output|frame|DPI|clipped|occluded|foreign/i.test(reason);
  const arms = {}, controlledSize = {};
  for (const arm of info.editorArms) {
    const rowsForArm = visualRowsFor(displayRows,armRows[arm]);
    const gaps = observerRows.filter(row => row.kind === 'gap' && row.arm === arm &&
      row.stage === 'start' && visualGap(row.reason ?? ''));
    if (SMALL_ARMS.includes(arm)) {
      const controlled = rowsForArm.filter(row => row.width === 320 && row.height === 240).length;
      const ratio = rowsForArm.length ? controlled / rowsForArm.length : 0;
      controlledSize[arm] = {rows:rowsForArm.length, controlled_rows:controlled, ratio,
        pass:rowsForArm.length > 0 && ratio >= 0.95};
      if (!controlledSize[arm].pass)
        gaps.push({reason:`controlled editor surface is 320x240 in ${controlled}/${rowsForArm.length} desktop rows`});
    }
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
    for (const arm of info.editorArms) {
      arms[arm] = {verdict:'NotRun', failures:[], not_run:['Floating visual positive control produced no correlation'],
        raw_arm_result:arms[arm], matches:arms[arm].matches ?? 0};
    }
  }
  const combined = findings();
  for (const arm of info.editorArms) {
    if (arms[arm].verdict === 'Fail') combined.fail(`${arm}: ${arms[arm].failures.join('; ')}`);
    if (arms[arm].verdict === 'NotRun') combined.gap(`${arm}: ${arms[arm].not_run.join('; ')}`);
  }
  if (!positiveControl.pass) combined.gap('Floating positive control produced no input→visual correlation');
  const result = combined.result();
  return {...result, arms, controlled_size:controlledSize, positive_control:positiveControl,
    negative_control:{verdict:'NotRun', reason:'resource/visual negative-control hooks are not implemented; endpoint negative control is the predeclared oracle control'}};
}

function resourceRowsByArm(resourceRows, armRows, info) {
  const out = {};
  for (const arm of info.arms) {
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

function compareResources(byArm, gaps, info) {
  const f = findings();
  const stats = {}, retirement = {}, gpu = {observed:true};
  const candidate = info.candidate;
  const label = info.production ? 'prod-l1-direct' : 'B0';
  const hostScopeGpu = info.separation || info.production;
  for (const arm of info.arms) {
    stats[arm] = resourceStats(byArm[arm]);
    if (stats[arm].error) f.gap(`${arm}: ${stats[arm].error}`);
  }
  if (gaps.length) f.gap('resource observation gap: ' + gaps.map(gap => gap.reason).join('; '));
  if (!Object.values(stats).some(stat => stat.error)) {
    const cpuMeanDelta = stats[candidate].cpu_mean - stats.floating.cpu_mean;
    const cpuP95Delta = stats[candidate].cpu_quantiles.p95 - stats.floating.cpu_quantiles.p95;
    const memoryDelta = stats[candidate].memory_mean - stats.floating.memory_mean;
    if (cpuMeanDelta > 10) f.fail(`${label} CPU mean delta ${cpuMeanDelta.toFixed(3)}% exceeds +10% of one core`);
    if (cpuP95Delta > 15) f.fail(`${label} CPU p95 delta ${cpuP95Delta.toFixed(3)}% exceeds +15% of one core`);
    if (memoryDelta > 256 * 1024 * 1024) f.fail(`${label} private memory delta exceeds +256 MiB`);
    for (const arm of info.arms) {
      const growth = stats[arm].growth;
      if ((growth.private_bytes ?? 0) >= 0.05 || (growth.handles ?? 0) >= 0.05)
        f.fail(`${arm}: steady resource growth exceeds 5%`);
    }

    const gpuPairs = ['floating',candidate].map(arm => {
      const steady = byArm[arm].filter(row => row.phase === 'steady');
      return steady.length > 0 && steady.every(row => row.gpu_percent != null && row.gpu_bytes != null);
    });
    if (gpuPairs.every(Boolean)) {
      const percent = arm => byArm[arm].filter(row => row.phase === 'steady' && row.gpu_percent != null)
        .map(row => row.gpu_percent);
      const floatingQ = quantiles([...percent('floating')]);
      const candidateQ = quantiles([...percent(candidate)]);
      if (!floatingQ || !candidateQ) f.gap('GPU utilization samples missing in steady phase');
      else {
        if (candidateQ.p95 - floatingQ.p95 > 10) f.fail(`${label} GPU utilization p95 delta exceeds +10 points`);
        gpu.utilization = {floating:floatingQ,[candidate]:candidateQ};
      }
      const bytes = arm => byArm[arm].filter(row => row.phase === 'steady' && row.gpu_bytes != null)
        .map(row => row.gpu_bytes);
      const memoryDeltaGpu = mean(bytes(candidate)) - mean(bytes('floating'));
      if (memoryDeltaGpu > 256 * 1024 * 1024) f.fail(`${label} GPU memory delta exceeds +256 MiB`);
      gpu.bytes_delta = memoryDeltaGpu;
    } else {
      gpu.observed = false;
      gpu.coverage = Object.fromEntries(['floating',candidate].map(arm => {
        const steady = byArm[arm].filter(row => row.phase === 'steady');
        const pids = new Set();
        let sharedBytes = 0, engineRows = 0, memoryRows = 0;
        for (const row of steady) {
          for (const key of Object.keys(row.gpu_engines ?? {})) {
            const pid = Number(/^pid_(\d+)_/.exec(key)?.[1]);
            if (pid) pids.add(pid);
          }
          engineRows += Object.keys(row.gpu_engines ?? {}).length ? 1 : 0;
          memoryRows += Object.keys(row.gpu_dedicated ?? {}).length ? 1 : 0;
          sharedBytes += Object.values(row.gpu_shared ?? {}).some(value => value !== 0) ? 1 : 0;
        }
        return [arm,{steady_rows:steady.length, rows_with_engine_counters:engineRows,
          rows_with_memory_counters:memoryRows, rows_with_nonzero_shared_bytes:sharedBytes,
          counter_process_ids:[...pids].sort((a,b) => a-b)}];
      }));
      f.gap('GPU utilization/bytes attribution unavailable: PDH omits idle process instances without an independent zero/non-enumeration discriminator, and shared GPU memory is not exclusively attributable to the measured processes');
    }

    if (hostScopeGpu) {
      const hostPairs = ['floating',candidate].map(arm => {
        const steady = byArm[arm].filter(row => row.phase === 'steady');
        return steady.length > 0 && steady.every(row =>
          row.gpu_host_percent != null && row.gpu_host_dedicated_bytes != null);
      });
      if (hostPairs.every(Boolean)) {
        const percent = arm => byArm[arm].filter(row => row.phase === 'steady')
          .map(row => row.gpu_host_percent);
        const bytes = arm => byArm[arm].filter(row => row.phase === 'steady')
          .map(row => row.gpu_host_dedicated_bytes);
        const floatingQ = quantiles([...percent('floating')]);
        const candidateQ = quantiles([...percent(candidate)]);
        const bytesDelta = mean(bytes(candidate)) - mean(bytes('floating'));
        if (candidateQ.p95 - floatingQ.p95 > 10)
          f.fail(`${label} host-scope GPU utilization p95 delta exceeds +10 points`);
        if (bytesDelta > 256 * 1024 * 1024)
          f.fail(`${label} host-scope dedicated GPU memory delta exceeds +256 MiB`);
        gpu.host_scope = {
          utilization:{floating:floatingQ,[candidate]:candidateQ},
          dedicated_bytes_delta:bytesDelta,
          scope:'measured host process only; child and DWM/compositor GPU work remain unobserved',
        };
      } else {
        f.gap('host-scope PDH GPU counters missing in one or more canonical comparison arms');
      }
      f.gap('child-process and DWM/compositor GPU work are outside host-scope attribution and remain unobserved');
    }

    for (const arm of info.arms) {
      const before = stats[arm].before_open, after = stats[arm].after_close;
      if (!before || !after) {
        f.gap(`${arm}: missing before-open or post-close+1s resource sample`);
        continue;
      }
      const gpuValue = row => hostScopeGpu ? row.gpu_host_dedicated_bytes : row.gpu_bytes;
      const item = {
        private_bytes_delta:after.private_bytes - before.private_bytes,
        handles_delta:after.handles - before.handles,
        hwnd_delta:(after.hwnds ?? 0) - (before.hwnds ?? 0),
        gpu_bytes_delta:gpuValue(after) != null && gpuValue(before) != null ?
          gpuValue(after) - gpuValue(before) : null,
        gpu_bytes_scope:hostScopeGpu ?
          'measured host process dedicated bytes only; child and compositor memory remain unobserved' :
          'legacy process-attributed bytes',
      };
      retirement[arm] = item;
      if (Math.abs(item.private_bytes_delta) > 32 * 1024 * 1024)
        f.fail(`${arm}: private bytes did not retire within ±32 MiB`);
      if (Math.abs(item.handles_delta) > before.handles * 0.05)
        f.fail(`${arm}: handle count did not retire within ±5%`);
      if (item.hwnd_delta > 0) f.fail(`${arm}: HWND count increased after close`);
      if (item.gpu_bytes_delta == null)
        f.gap(`${arm}: ${hostScopeGpu ? 'host-scope GPU byte' : 'GPU byte'} retirement unobserved`);
      else if (Math.abs(item.gpu_bytes_delta) > 32 * 1024 * 1024)
        f.fail(`${arm}: GPU bytes did not retire within ±32 MiB`);
    }
  }
  const result = f.result();
  return {...result, stats:Object.fromEntries(Object.entries(stats).map(([arm,stat]) => [arm,stat.error ? stat : {
    cpu_mean_percent:stat.cpu_mean, cpu_quantiles:stat.cpu_quantiles,
    memory_mean_bytes:stat.memory_mean, steady_count:stat.steady_count, growth:stat.growth,
  }])), retirement, gpu};
}

function pointer(value) {
  return typeof value === 'string' && /^0[xX][0-9A-Fa-f]+$/.test(value);
}

function auditTextureRetirement(dir, armRows) {
  const metaPath = path.join(dir,'d3d11-resource-etw.json');
  const eventsPath = path.join(dir,'d3d11-resource-events.jsonl');
  if (!existsSync(metaPath) || !existsSync(eventsPath))
    return {verdict:'NotRun', not_run:['D3D11 Resources ETW capture is absent']};
  const meta = JSON.parse(readFileSync(metaPath,'utf8'));
  check(meta.schema === 'rf1733-d3d11-resource-etw-v1' &&
    meta.provider?.toUpperCase() === '{DB6F6DDB-AC77-4E88-8253-819DF9BBF140}' &&
    meta.keyword === '0x4' && digest(meta.etl_sha256) && digest(meta.events_sha256),
    'malformed D3D11 resource capture metadata');
  const rows = parseJsonLines(readFileSync(eventsPath,'utf8'),eventsPath);
  const eventsHash = createHash('sha256').update(readFileSync(eventsPath)).digest('hex');
  check(eventsHash === meta.events_sha256 && rows.length === meta.event_rows,
    'D3D11 resource event file does not match capture metadata');
  const loss = Number(meta.events_lost ?? 0) + Number(meta.buffers_lost ?? 0);
  if (loss !== 0 || meta.stop_status !== 0)
    return {verdict:'NotRun', not_run:[`D3D11 ETW capture incomplete: lost=${loss}, stop=${meta.stop_status}`]};

  const allowedPids = new Set();
  for (const row of Object.values(armRows)) {
    allowedPids.add(row.pid);
    allowedPids.add(row.host_pid);
  }
  const key = row => `${row.pid}:${row.device}:${row.object}`;
  const starts = new Map(), preexisting = new Map(), pairs = [], unmatchedStops = [];
  const push = (map,row) => {
    const id = key(row);
    if (!map.has(id)) map.set(id,[]);
    map.get(id).push(row);
  };
  for (const [index,row] of rows.entries()) {
    check(row.schema === 'rf1733-d3d11-resource-event-v1' && allowedPids.has(row.pid) &&
      positive(row.qpc) && [12,13,14,18].includes(row.event_id),
      `malformed D3D11 resource event ${index}`);
    if (row.event_id !== 18)
      check(pointer(row.object) && pointer(row.device), `malformed D3D11 Texture2D event ${index}`);
    if (row.event_id === 12) push(starts,row);
    if (row.event_id === 14) push(preexisting,row);
    if (row.event_id === 13) {
      const id = key(row);
      const creation = starts.get(id)?.shift() ?? preexisting.get(id)?.shift() ?? null;
      if (creation) pairs.push({creation, destruction:row});
      else unmatchedStops.push(row);
    }
  }

  const arms = {};
  for (const arm of Object.keys(armRows)) {
    const armRow = armRows[arm];
    const before = armRow.before_open_qpc ?? armRow.start_qpc;
    const close = armRow.post_close_qpc ?? armRow.end_qpc;
    const end = close + armRow.qpc_hz;
    const inWindow = row => row.qpc >= before && row.qpc <= end;
    const created = rows.filter(row => row.event_id === 12 && inWindow(row));
    const destroyed = rows.filter(row => row.event_id === 13 && inWindow(row));
    const createdKeys = new Set(created.map(key));
    arms[arm] = {
      window_qpc:{before,close,end},
      texture2d_created:created.length,
      texture2d_destroyed:destroyed.length,
      created_destroyed_in_window:destroyed.filter(row => createdKeys.has(key(row))).length,
      dcstart_seen:rows.filter(row => row.event_id === 14 && inWindow(row)).length,
    };
  }

  const positive_control = {};
  for (const arm of SMALL_ARMS) {
    const armRow = armRows[arm];
    if (!armRow) continue;
    const openEnd = armRow.start_qpc + armRow.qpc_hz;
    const retireEnd = (armRow.post_close_qpc ?? armRow.end_qpc) + armRow.qpc_hz;
    const candidates = rows.filter(row => row.event_id === 12 && row.width === 320 && row.height === 240 &&
      row.qpc >= (armRow.before_open_qpc ?? armRow.start_qpc) && row.qpc <= openEnd);
    const retired = candidates.filter(candidate => pairs.some(pair =>
      pair.creation.qpc === candidate.qpc && pair.creation.object === candidate.object &&
      pair.creation.pid === candidate.pid && pair.destruction.qpc <= retireEnd));
    positive_control[arm] = {candidates:candidates.length, retired:retired.length,
      pass:retired.length > 0};
  }
  const positivePass = Object.values(positive_control).length === SMALL_ARMS.length &&
    Object.values(positive_control).every(control => control.pass);
  if (!rows.length) return {verdict:'NotRun', not_run:['D3D11 Resources capture contained no target-process Texture2D events'], positive_control};
  if (!positivePass)
    return {verdict:'Unsupported', unsupported:['320x240 Texture2D creation/destruction positive control did not pass for both controlled-size arms; surface attribution is not established'],
      positive_control, arms, unmatched_stops:unmatchedStops.length,
      scope:'ETW object identity and dimensions are inferred editor evidence, not semantic editor leases'};
  return {verdict:'Pass', positive_control, arms, unmatched_stops:unmatchedStops.length,
    scope:'Texture2D object lifetimes filtered to measured process IDs; editor attribution remains dimension-inferred and lease semantics are not observed'};
}

async function auditResources(dir, armRows, info) {
  const resourcePath = path.join(dir,'resources.jsonl');
  const observerPath = path.join(dir,'observer.jsonl');
  if (!existsSync(resourcePath) || !existsSync(observerPath))
    return {verdict:'NotRun', not_run:['independent resource observer output is absent']};
  const resourceRows = await rows(resourcePath,true);
  const observerRows = await rows(observerPath,true);
  if (!resourceRows.length) return {verdict:'NotRun', not_run:['resource observer wrote no samples']};
  const resourceGap = row => row.kind === 'gap' &&
    /resource|process|sampler|target executable|device runner/i.test(row.reason ?? '');
  const result = compareResources(resourceRowsByArm(resourceRows,armRows,info),observerRows.filter(resourceGap),info);
  const texture = info.separation ? auditTextureRetirement(dir,armRows) :
    {verdict:'NotRun', not_run:['texture/lease retirement cannot be independently counted by this observer']};
  result.texture = texture;
  if (texture.verdict !== 'Pass') {
    if (result.verdict === 'Pass') result.verdict = 'NotRun';
    result.not_run = [...(result.not_run ?? []),
      ...(texture.not_run ?? texture.unsupported ?? ['texture retirement oracle unsupported'])];
  } else {
    result.not_run = [...(result.not_run ?? []),'editor lease retirement semantics remain unobserved even when Texture2D object lifetimes are counted'];
    if (result.verdict === 'Pass') result.verdict = 'NotRun';
  }
  return result;
}

function separationDeltas(audio) {
  const metric = (arm, field) => field === 'mean' ? audio.measured[arm].callback_mean :
    audio.measured[arm].callback_ticks[field];
  const delta = (a,b,field) => metric(a,field) - metric(b,field);
  const out = {};
  for (const field of ['mean','p50','p99']) {
    out[field] = {
      canonical_paired_b0_minus_floating:delta('b0-keys','floating',field),
      topology_at_fixed_size_b0_minus_floating:delta('b0-320x240','floating-320x240',field),
      b0_size_effect_large_minus_control:delta('b0-keys','b0-320x240',field),
      floating_size_effect_natural_minus_control:delta('floating','floating-320x240',field),
    };
  }
  return out;
}

function productionDeltas(audio) {
  const metric = (arm, field) => field === 'mean' ? audio.measured[arm].callback_mean :
    audio.measured[arm].callback_ticks[field];
  const delta = (a,b,field) => metric(a,field) - metric(b,field);
  const out = {};
  for (const field of ['mean','p50','p99']) {
    out[field] = {
      prod_minus_floating:delta('prod-l1-direct','floating',field),
      prod_minus_closed:delta('prod-l1-direct','closed',field),
    };
  }
  return out;
}

export async function auditRf1733(dir) {
  const all = await rows(path.join(dir,'run.jsonl'));
  const header = all.find(row => row.kind === 'run');
  const info = validateHeader(header);
  const armRows = validateArmRows(all,info);
  const audio = await auditAudio(dir,header,armRows,info);
  const visual = await auditVisual(dir,armRows,info);
  const resources = await auditResources(dir,armRows,info);
  let deviceXrun = null;
  const xrunPath = path.join(dir,'device-xrun-oracle.json');
  if (existsSync(xrunPath)) {
    const parsed = JSON.parse(readFileSync(xrunPath,'utf8'));
    check(parsed.oracle === 'rf1735-device-xrun-oracle-v1' &&
      ['Pass','Fail','NotRun','Unsupported'].includes(parsed.verdict) && Array.isArray(parsed.reasons),
      'malformed device-xrun oracle artifact');
    deviceXrun = {
      ...parsed,
      failures:parsed.verdict === 'Fail' ? parsed.reasons : [],
      not_run:parsed.verdict === 'NotRun' || parsed.verdict === 'Unsupported' ? parsed.reasons : [],
    };
  }
  const combined = findings();
  const lanes = {audio,visual,resources};
  if (deviceXrun) lanes.device_xrun = deviceXrun;
  for (const [lane,result] of Object.entries(lanes)) {
    if (result.verdict === 'Fail') combined.fail(`${lane}: ${(result.failures ?? []).join('; ') || 'lane failed'}`);
    if (result.verdict === 'NotRun' || result.verdict === 'Unsupported')
      combined.gap(`${lane}: ${(result.not_run ?? []).join('; ') || 'lane not run'}`);
  }
  if (!deviceXrun) combined.gap('device_xrun remains unobserved; zero is not inferred');
  combined.gap('GPU detail and texture/lease retirement are only partially observable');
  combined.gap('physical output is not observed');
  const result = combined.result();
  return {
    oracle:'rf1733-independent-audit-v1',
    schema:info.schema,
    abi:header.abi,
    suite:info.separation ? 'separation' : info.production ? 'production' : 'canonical',
    arm_order:header.arm_order ?? 'forward',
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
    separation:info.separation ? {
      unit:'QPC ticks; positive means the first arm is slower',
      deltas:separationDeltas(audio),
      interpretation:'run-level raw deltas only; forward/reverse series classification is performed by the independent series auditor',
    } : null,
    production:info.production ? {
      unit:'QPC ticks; positive means prod-l1-direct is slower',
      deltas:productionDeltas(audio),
      interpretation:'run-level raw deltas only; forward/reverse series reduction is performed by the independent production series auditor',
    } : null,
    audio,
    visual,
    resources,
    device_xrun:deviceXrun,
    artifacts:provenance(dir,[
      'run.jsonl','live.json','observer.jsonl','display.jsonl','resources.jsonl',
      ...info.arms.flatMap(arm => [`${arm}.audio.jsonl`,`${arm}.activity.jsonl`]),
      'd3d11-resource-etw.json','d3d11-resource-events.jsonl','audio-glitch-etw.json','audio-glitch-events.jsonl','audio-glitch-control.json','audio-glitch-oracle.json',
      'audio-correlation-etw.json','audio-correlation-events.jsonl','audio-correlation-oracle.json','device-xrun-oracle.json',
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
