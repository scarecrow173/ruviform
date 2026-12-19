// Independent RF#1795 bounded production-soak auditor. Raw segment rows are
// reconstructed locally; runner summaries and verdict-like fields are not inputs.
import { createHash } from 'node:crypto';
import { closeSync, existsSync, openSync, readSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  RF1733_WORKLOAD_SHA256,
  matchVisual,
  validateActivity,
  visualRowsFor,
} from './audit-rf1733.mjs';
import { measureAudio } from './native-audio.mjs';
import { actual, check, digest, findings, natural, positive, records } from './native-common.mjs';

export const RF1795_SOAK_SCHEMA = 'rf1795-production-soak-v1';
const SEGMENTS = 8;
const SEGMENT_SECONDS = 1800;
const TOTAL_SECONDS = SEGMENTS * SEGMENT_SECONDS;
const MIB = 1024 * 1024;

async function rows(file, optional = false) {
  const out = [];
  for await (const row of records(file, optional)) out.push(row);
  return out;
}

function sha256(file) {
  const hash = createHash('sha256');
  const fd = openSync(file,'r');
  try {
    const buffer = Buffer.allocUnsafe(1024 * 1024);
    let bytes;
    while ((bytes = readSync(fd,buffer,0,buffer.length,null)) !== 0)
      hash.update(buffer.subarray(0,bytes));
  } finally {
    closeSync(fd);
  }
  return hash.digest('hex');
}

function provenance(dir, names) {
  const out = {};
  for (const name of names) {
    const file = path.join(dir, name);
    if (existsSync(file)) out[name] = {bytes: statSync(file).size, sha256: sha256(file)};
  }
  return out;
}

function median(values) {
  if (!values.length) return null;
  const sorted = [...values].sort((a,b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function validateHeader(header) {
  actual(header, header?.abi);
  check(header.kind === 'run' && header.schema === RF1795_SOAK_SCHEMA &&
    header.method === 'PROD' && header.workload === 'keys' &&
    header.workload_sha256 === RF1733_WORKLOAD_SHA256 &&
    header.suite === 'production-soak' && header.arm_order === 'forward' &&
    JSON.stringify(header.arm_sequence) === JSON.stringify(['prod-l1-direct']) &&
    header.machine !== 'unrecorded' && header.os === 'windows' && header.release === true &&
    header.seconds === TOTAL_SECONDS && header.segment_seconds === SEGMENT_SECONDS &&
    header.segment_count === SEGMENTS && ['vst3','clap'].includes(header.abi) &&
    positive(header.host_pid) && positive(header.qpc_hz) &&
    digest(header.fixture_sha256) && digest(header.runner_sha256) && digest(header.executable_sha256),
    'not the predeclared RF#1795 production soak');
  return header;
}

function validateSegmentRows(all, header) {
  const segments = all.filter(row => row.kind === 'arm-segment')
    .sort((a,b) => a.segment_index - b.segment_index);
  check(segments.length <= SEGMENTS, 'more soak segment rows than predeclared');
  let endpoint = null;
  let endpointHash = null;
  let previousEnd = 0;
  for (const [expected, row] of segments.entries()) {
    actual(row, header.abi);
    check(row.schema === header.schema && row.method === 'PROD' && row.arm === 'prod-l1-direct' &&
      row.segment_index === expected && row.segment_count === SEGMENTS &&
      row.segment_seconds === SEGMENT_SECONDS && row.abi === header.abi &&
      row.pid > 0 && row.host_pid === header.host_pid && row.qpc_hz === header.qpc_hz &&
      positive(row.start_qpc) && row.end_qpc >= row.start_qpc + SEGMENT_SECONDS * row.qpc_hz &&
      row.start_qpc >= previousEnd && row.input_drive_error == null,
      `malformed or overlapping soak segment ${expected}`);
    previousEnd = row.end_qpc;
    const currentEndpoint = JSON.stringify(row.endpoint);
    const currentHash = row.audio?.endpoint_hash;
    if (expected === 0) {
      endpoint = currentEndpoint;
      endpointHash = currentHash;
    } else {
      check(currentEndpoint === endpoint && currentHash === endpointHash,
        'soak endpoint identity changed across segments');
    }
  }
  return segments;
}

function validateClose(all, header) {
  const close = all.find(row => row.kind === 'soak-close');
  if (!close) return {row:null, failures:[], not_run:['soak-close row is missing; post-close retirement unobserved']};
  const failures = [];
  if (close.schema !== header.schema || close.method !== 'PROD' || close.arm !== 'prod-l1-direct' ||
    close.abi !== header.abi || close.host_pid !== header.host_pid)
    failures.push('soak-close identity mismatch');
  if (close.endpoint_returned !== true) failures.push('endpoint was not returned after the final segment');
  if (close.editor_destroyed !== true) failures.push('editor HWND survived close');
  if (close.ownership?.sessions_registered_end !== true) failures.push('editor session ownership was not retired');
  if (!positive(close.post_close_qpc)) failures.push('post-close QPC missing');
  return {row:close, failures, not_run:[]};
}

function audioMetrics(measured) {
  const leg = measured.legs[0];
  return {
    mean:measured.callback_mean,
    p50:measured.callback_ticks.p50,
    p99:measured.callback_ticks.p99,
    late:measured.late,
    Missing:leg.Missing,
    SubmitDropped:leg.SubmitDropped,
    Observed:leg.Observed,
    sample_count:measured.callback_ticks.n,
  };
}

export function evaluateCallbackStability(segments) {
  const failures = [];
  const metricMedian = (field, slice) => median(slice.map(segment => segment.metrics[field]));
  const first = segments.slice(0,4), second = segments.slice(4,8);
  const comparison = {};
  for (const [field,ratio] of [['mean',1.05],['p50',1.05],['p99',1.10]]) {
    const early = metricMedian(field,first), late = metricMedian(field,second);
    comparison[field] = {early, late, late_over_early:early ? late / early : null, allowed_ratio:ratio};
    if (late > early * ratio) failures.push(`callback ${field} drift exceeds the predeclared ratio`);
  }
  const counts = {};
  for (const field of ['late','Missing','SubmitDropped']) {
    const early = first.reduce((sum,segment) => sum + segment.metrics[field],0);
    const late = second.reduce((sum,segment) => sum + segment.metrics[field],0);
    counts[field] = {early,late};
    if (late > early) failures.push(`${field} count increased in the second half`);
  }
  return {failures, comparison, counts};
}

export function soakStabilityNegativeControl(measured) {
  const tampered = structuredClone(measured);
  const first = tampered.slice(0,4);
  const earlyMissing = first.reduce((sum,segment) => sum + segment.metrics.Missing,0);
  for (const segment of tampered.slice(4)) {
    for (const field of ['mean','p50','p99']) {
      const earlyMaximum = Math.max(...first.map(item => item.metrics[field]));
      segment.metrics[field] = earlyMaximum * 2 + 1;
    }
    segment.metrics.Missing = earlyMissing + 1;
  }
  const negative = evaluateCallbackStability(tampered);
  return {
    kind:'in-memory soak stability negative control',
    synthetic_control:true,
    detected:negative.failures.length >= 4,
    failures:negative.failures,
  };
}

async function auditSoakAudio(dir, header, segments) {
  const measured = [];
  for (const row of segments) {
    row.measured = await measureAudio(dir, header, row);
    measured.push({
      segment_index:row.segment_index,
      start_qpc:row.start_qpc,
      end_qpc:row.end_qpc,
      metrics:audioMetrics(row.measured),
      endpoint_hash:row.audio.endpoint_hash,
      session_guid:row.audio.session_guid,
      sample_sha256:row.audio.samples_sha256,
    });
  }
  const positiveControl = {
    kind:'per-segment deterministic callback signal positive control',
    pass:measured.length > 0 && measured.every(segment => segment.metrics.Observed > 0),
    observed:Object.fromEntries(measured.map(segment => [segment.segment_index,segment.metrics.Observed])),
  };
  let stability = null;
  let negativeControl = {kind:'in-memory soak stability negative control', synthetic_control:true, detected:false};
  if (measured.length === SEGMENTS) {
    stability = evaluateCallbackStability(measured);
    negativeControl = soakStabilityNegativeControl(measured);
  }
  return {segments:measured, positive_control:positiveControl,
    negative_control:negativeControl, stability};
}

const visualGap = reason => /desktop|dock|marker|HWND|token|output|frame|DPI|clipped|occluded|foreign/i.test(reason);

async function auditSoakVisual(dir, segments) {
  const displayPath = path.join(dir,'display.jsonl');
  const observerPath = path.join(dir,'observer.jsonl');
  if (!existsSync(displayPath) || !existsSync(observerPath))
    return {verdict:'NotRun', not_run:['independent desktop observer output is absent'], segments:{},
      positive_control:{pass:false}};
  const displayRows = await rows(displayPath,true);
  const observerRows = await rows(observerPath,true);
  const combined = findings();
  const results = {};
  for (const segment of segments) {
    const index = segment.segment_index;
    const activityPath = path.join(dir,`prod-l1-direct.seg${index}.activity.jsonl`);
    if (!existsSync(activityPath)) {
      results[index] = {verdict:'NotRun', not_run:['activity journal is absent'], failures:[]};
      combined.gap(`segment ${index}: activity journal is absent`);
      continue;
    }
    const activityRows = await rows(activityPath);
    const journal = validateActivity(activityRows,segment,segment.qpc_hz);
    const rowsForSegment = visualRowsFor(displayRows,segment);
    const gaps = observerRows.filter(row => row.kind === 'gap' && row.arm === 'prod-l1-direct' &&
      row.stage === 'start' && row.segment_index === index && visualGap(row.reason ?? ''));
    if (journal.verdict === 'NotRun') {
      results[index] = {...journal, matches:0};
    } else {
      results[index] = matchVisual(segment,rowsForSegment,journal.inputs,gaps);
      results[index].activity = {...journal, inputs:undefined};
    }
    if (results[index].verdict === 'Fail')
      combined.fail(`segment ${index}: ${results[index].failures.join('; ')}`);
    if (results[index].verdict === 'NotRun')
      combined.gap(`segment ${index}: ${results[index].not_run.join('; ')}`);
  }
  const positiveControl = {
    kind:'per-segment host-wire input to desktop-token positive control',
    pass:segments.length > 0 && segments.every(segment => (results[segment.segment_index]?.matches ?? 0) > 0),
    matches:Object.fromEntries(segments.map(segment => [segment.segment_index,results[segment.segment_index]?.matches ?? 0])),
  };
  if (!positiveControl.pass) combined.gap('one or more segments produced no input-visual correlation');
  if (segments.length !== SEGMENTS)
    combined.gap(`visual observation incomplete: ${segments.length}/${SEGMENTS} segments`);
  const result = combined.result();
  return {...result, segments:results, positive_control:positiveControl};
}

function resourceMedian(rowsForSegment, field) {
  return median(rowsForSegment.filter(row => row.phase === 'steady').map(row => row[field]).filter(natural));
}

function processHandles(row, pid) {
  return row.processes?.find(process => process.pid === pid)?.handles ?? null;
}

function auditSoakResources(resourceRows, segments, close) {
  const f = findings();
  const bySegment = {};
  for (const segment of segments) {
    const rowsForSegment = resourceRows.filter(row => row.arm === 'prod-l1-direct' &&
      row.qpc >= segment.start_qpc && row.qpc <= segment.end_qpc)
      .sort((a,b) => a.qpc - b.qpc);
    const steady = rowsForSegment.filter(row => row.phase === 'steady');
    if (steady.length < SEGMENT_SECONDS - 120)
      f.gap(`segment ${segment.segment_index}: fewer than expected steady resource samples`);
    bySegment[segment.segment_index] = {
      steady_count:steady.length,
      private_bytes_median:resourceMedian(rowsForSegment,'private_bytes'),
      handles_median:resourceMedian(rowsForSegment,'handles'),
      hwnds_median:resourceMedian(rowsForSegment,'hwnds'),
    };
  }
  let growth = null;
  if (segments.length === SEGMENTS && bySegment[0] && bySegment[SEGMENTS - 1]) {
    const first = bySegment[0], last = bySegment[SEGMENTS - 1];
    const delta = field => first[field] != null && last[field] != null ?
      last[field] - first[field] : null;
    const privateDelta = delta('private_bytes_median');
    const handleDelta = delta('handles_median');
    const hwndDelta = delta('hwnds_median');
    growth = {
      first_segment:first,
      last_segment:last,
      private_bytes_delta:privateDelta,
      private_bytes_ratio:privateDelta != null && first.private_bytes_median ?
        privateDelta / first.private_bytes_median : null,
      handles_delta:handleDelta,
      handles_ratio:handleDelta != null && first.handles_median ?
        handleDelta / first.handles_median : null,
      hwnds_delta:hwndDelta,
    };
    if (privateDelta == null || handleDelta == null || hwndDelta == null) {
      f.gap('first/last resource median is unobserved; zero growth is not inferred');
    } else {
      if (privateDelta > 64 * MIB || privateDelta > first.private_bytes_median * 0.05)
        f.fail('private bytes growth exceeds +64 MiB or +5% across the soak');
      if (handleDelta > first.handles_median * 0.05) f.fail('handle growth exceeds +5% across the soak');
      if (hwndDelta > 0) f.fail('HWND count increased across the soak');
    }
  } else {
    f.gap('complete first/last segment resource medians are unavailable');
  }

  let retirement = null;
  if (close.row && positive(close.row.post_close_qpc)) {
    const before = resourceRows.find(row => row.phase === 'before' && row.arm === 'prod-l1-direct');
    const afterRows = resourceRows.filter(row => row.phase === 'after_close' && row.arm === 'prod-l1-direct' &&
      row.qpc >= close.row.post_close_qpc).sort((a,b) => a.qpc - b.qpc);
    const firstAfter = afterRows[0];
    if (!before || !firstAfter) {
      f.gap('missing before-open or post-close+1s resource sample');
    } else {
      const timeline = {};
      for (let second = 1; second <= 11; ++second) {
        const row = afterRows.find(candidate =>
          Math.round((candidate.qpc - close.row.post_close_qpc) / close.row.qpc_hz) === second);
        if (!row) {
          timeline[second] = null;
          continue;
        }
        const beforeHost = processHandles(before,close.row.host_pid);
        const beforeChild = processHandles(before,close.row.pid);
        const host = processHandles(row,close.row.host_pid);
        const child = processHandles(row,close.row.pid);
        timeline[second] = {
          qpc:row.qpc,
          handles_delta:row.handles - before.handles,
          private_bytes_delta:row.private_bytes - before.private_bytes,
          hwnd_delta:(row.hwnds ?? 0) - (before.hwnds ?? 0),
          host_handles_delta:host != null && beforeHost != null ? host - beforeHost : null,
          child_handles_delta:child != null && beforeChild != null ? child - beforeChild : null,
        };
      }
      retirement = {
        before:{handles:before.handles,private_bytes:before.private_bytes,hwnds:before.hwnds ?? null},
        at_plus_1s:timeline[1],
        timeline,
      };
      const item = timeline[1];
      if (!item) f.gap('post-close+1s resource sample missing');
      else {
        if (Math.abs(item.private_bytes_delta) > 32 * MIB)
          f.fail('post-close private bytes did not retire within ±32 MiB');
        if (Math.abs(item.handles_delta) > before.handles * 0.05)
          f.fail('post-close handles did not retire within ±5%');
        if (item.hwnd_delta > 0) f.fail('post-close HWND count increased');
      }
    }
  }
  const result = f.result();
  return {...result, segments:bySegment, growth, retirement};
}

export async function auditRf1795Soak(dirArg) {
  const dir = path.resolve(dirArg);
  const all = await rows(path.join(dir,'run.jsonl'));
  const header = validateHeader(all.find(row => row.kind === 'run'));
  const segmentRows = validateSegmentRows(all,header);
  const close = validateClose(all,header);
  const audio = await auditSoakAudio(dir,header,segmentRows);
  const visual = segmentRows.length ? await auditSoakVisual(dir,segmentRows) :
    {verdict:'NotRun',not_run:['no completed soak segments'],segments:{},positive_control:{pass:false}};
  const resourceRows = existsSync(path.join(dir,'resources.jsonl')) ?
    await rows(path.join(dir,'resources.jsonl'),true) : [];
  const resources = resourceRows.length ? auditSoakResources(resourceRows,segmentRows,close) :
    {verdict:'NotRun',failures:[],not_run:['independent resource observer output is absent']};

  const combined = findings();
  for (const reason of close.failures) combined.fail(reason);
  for (const reason of close.not_run) combined.gap(reason);
  if (segmentRows.length !== SEGMENTS)
    combined.gap(`completed soak segments: ${segmentRows.length}/${SEGMENTS}`);
  if (audio.positive_control.pass !== true) combined.gap('audio positive control incomplete');
  if (audio.negative_control.detected !== true) combined.gap('audio stability negative control did not fail as required');
  if (audio.stability) for (const reason of audio.stability.failures) combined.fail(reason);
  for (const [name,lane] of [['visual',visual],['resources',resources]]) {
    if (lane.verdict === 'Fail') combined.fail(`${name}: ${lane.failures.join('; ')}`);
    if (lane.verdict === 'NotRun') combined.gap(`${name}: ${lane.not_run.join('; ')}`);
  }
  const result = combined.result();
  return {
    oracle:'rf1795-production-soak-audit-v1',
    schema:header.schema,
    abi:header.abi,
    verdict:result.verdict,
    failures:result.failures,
    not_run:result.not_run,
    unsupported:[
      'device xrun: machine-wide 4h ETW is intentionally not collected in this lane',
      'physical output: no loopback/photonic output observation',
      'kernel handle object type attribution',
    ],
    completed_segments:segmentRows.length,
    planned_segments:SEGMENTS,
    audio,
    visual,
    resources,
    close:close.row,
    artifacts:provenance(dir,[
      'run.jsonl','live.json','observer.jsonl','display.jsonl','resources.jsonl',
      ...Array.from({length:SEGMENTS},(_,i) => `prod-l1-direct.seg${i}.audio.jsonl`),
      ...Array.from({length:SEGMENTS},(_,i) => `prod-l1-direct.seg${i}.activity.jsonl`),
    ]),
  };
}

async function main() {
  const [dir,out] = process.argv.slice(2);
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1795-soak.mjs <evidence-dir> [OUTPUT_JSON]');
    process.exit(64);
  }
  try {
    const report = await auditRf1795Soak(dir);
    const text = JSON.stringify(report,null,2) + '\n';
    if (out) writeFileSync(path.resolve(out),text,{flag:'wx'});
    process.stdout.write(text);
    process.exit(report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 1);
  } catch (error) {
    console.log(JSON.stringify({oracle:'rf1795-production-soak-audit-v1',verdict:'Invalid',
      error:error instanceof Error ? error.message : String(error)},null,2));
    process.exit(1);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === path.resolve(process.argv[1])) await main();
