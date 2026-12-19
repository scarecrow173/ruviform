// Independent RF#1795 full-order/repetition reducer. It re-audits raw run
// evidence rather than trusting driver summaries; Pass means only that the
// predeclared reduction was complete, never that performance passed.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditRf1733 } from './audit-rf1733.mjs';
import { SERIES_SCHEDULE } from './run-rf1795-series.mjs';
import { positive, records } from './native-common.mjs';

const ARMS = ['closed','floating','prod-l1-direct'];
const METRICS = ['mean','p50','p99'];
const POSITIONS = [0,1,2];

function usableProduction(report) {
  return report.schema === 'rf1735-production-callback-v1' && report.production &&
    report.audio?.positive_control?.pass === true &&
    report.audio?.negative_control?.detected === true &&
    ARMS.every(arm => report.audio?.measured?.[arm]?.callback_mean != null &&
      positive(report.audio?.measured?.[arm]?.callback_ticks?.p99));
}

function metric(report, arm, field) {
  return field === 'mean' ? report.audio.measured[arm].callback_mean :
    report.audio.measured[arm].callback_ticks[field];
}

export function tailClasses(report) {
  const closed = metric(report,'closed','p99');
  const floating = metric(report,'floating','p99');
  const prod = metric(report,'prod-l1-direct','p99');
  const prodExcess = BigInt(prod) * 10n > BigInt(closed) * 11n;
  const floatingExcess = BigInt(floating) * 10n > BigInt(closed) * 11n;
  return {
    prod_tail_excess:prodExcess,
    floating_tail_excess:floatingExcess,
    class:prodExcess && floatingExcess ? 'baseline-common-excess' :
      prodExcess ? 'prod-specific-excess' :
      floatingExcess ? 'floating-only-excess' : 'no-tail-excess',
    ratios:{
      prod_over_closed:prod / closed,
      floating_over_closed:floating / closed,
      prod_over_floating:prod / floating,
    },
    p99_ticks:{closed,floating,prod_l1_direct:prod},
  };
}

async function readRows(file) {
  const out = [];
  for await (const row of records(file,true)) out.push(row);
  return out;
}

function processHandles(row, pid) {
  return row.processes?.find(process => process.pid === pid)?.handles ?? null;
}

export function handleAttributionRows(runRows, resourceRows) {
  const arm = runRows.find(row => row.kind === 'arm' && row.arm === 'floating');
  if (!arm || !positive(arm.post_close_qpc)) return {verdict:'NotRun', reason:'missing floating arm/post-close row'};
  const rows = resourceRows.filter(row => row.run_id === arm.run_id && row.arm === 'floating')
    .sort((a,b) => a.qpc - b.qpc);
  const before = rows.find(row => row.phase === 'before');
  const afterRows = rows.filter(row => row.phase === 'after_close' && row.qpc >= arm.post_close_qpc);
  if (!before || !afterRows.length) return {verdict:'NotRun', reason:'missing before/after-close resource rows'};
  const hz = arm.qpc_hz;
  const bySecond = new Map();
  for (const row of afterRows) {
    const second = Math.round((row.qpc - arm.post_close_qpc) / hz);
    if (second >= 1 && second <= 11 && !bySecond.has(second)) bySecond.set(second,row);
  }
  const point = row => {
    if (!row) return null;
    const beforeHost = processHandles(before,arm.host_pid);
    const beforeChild = processHandles(before,arm.pid);
    const host = processHandles(row,arm.host_pid);
    const child = processHandles(row,arm.pid);
    return {
      qpc:row.qpc,
      offset_ms:(row.qpc - arm.post_close_qpc) * 1000 / hz,
      handles:row.handles,
      handles_delta:row.handles - before.handles,
      host_handles_delta:host != null && beforeHost != null ? host - beforeHost : null,
      child_handles_delta:child != null && beforeChild != null ? child - beforeChild : null,
      private_bytes_delta:row.private_bytes - before.private_bytes,
      hwnd_delta:(row.hwnds ?? 0) - (before.hwnds ?? 0),
    };
  };
  const timeline = Object.fromEntries(Array.from({length:11},(_,i) => [i + 1,point(bySecond.get(i + 1))]));
  const first = timeline[1];
  let owner = 'none-positive';
  if (first) {
    if (first.host_handles_delta == null || first.child_handles_delta == null) owner = 'unobserved-process-attribution';
    else if (first.host_handles_delta > 0 || first.child_handles_delta > 0)
      owner = first.host_handles_delta === first.child_handles_delta ? 'host-and-child-equal' :
        first.host_handles_delta > first.child_handles_delta ? 'host-process' : 'child-artifact-runner-process';
  }
  const withinNoiseAtOne = first != null && Math.abs(first.handles_delta) <= 4;
  let resolvedSecond = null;
  if (!withinNoiseAtOne) {
    for (let second = 2; second <= 11; ++second) {
      const row = timeline[second];
      if (row && Math.abs(row.handles_delta) <= 4) {
        resolvedSecond = second;
        break;
      }
    }
  }
  return {
    verdict:first ? 'Pass' : 'NotRun',
    semantics:'Pass means the process-level handle trajectory was observed; it is not a cleanup performance verdict',
    before:{qpc:before.qpc,handles:before.handles,private_bytes:before.private_bytes,hwnds:before.hwnds ?? null,
      host_handles:processHandles(before,arm.host_pid),child_handles:processHandles(before,arm.pid)},
    post_close_qpc:arm.post_close_qpc,
    at_plus_1s:first,
    owner_candidate_at_plus_1s:owner,
    resolution_noise_band_handles:4,
    resolved_within_11s:withinNoiseAtOne || resolvedSecond != null,
    first_resolved_second:resolvedSecond,
    state:withinNoiseAtOne ? 'within-noise-at-plus-1s' :
      resolvedSecond != null ? 'resolves-within-11s' : 'unresolved-within-11s',
    timeline,
    unsupported:['kernel handle object type attribution is not observed; owner is process-level only'],
  };
}

async function analyzeHandleAttribution(dataDir) {
  try {
    const runRows = await readRows(join(dataDir,'run.jsonl'));
    const resourceRows = await readRows(join(dataDir,'resources.jsonl'));
    return handleAttributionRows(runRows,resourceRows);
  } catch (error) {
    return {verdict:'NotRun', reason:error instanceof Error ? error.message : String(error)};
  }
}

function mean(values) {
  return values.reduce((a,b) => a + b,0) / values.length;
}

function summarize(values) {
  return {n:values.length, values, mean:mean(values), min:Math.min(...values), max:Math.max(...values)};
}

export function positionReduction(matrixRuns) {
  const grouped = {};
  for (const arm of ARMS) {
    grouped[arm] = {};
    for (const field of METRICS) grouped[arm][field] = Object.fromEntries(POSITIONS.map(position => [position,[]]));
  }
  for (const entry of matrixRuns) {
    for (const [position,arm] of entry.sequence.entries()) {
      for (const field of METRICS) grouped[arm][field][position].push(metric(entry.report,arm,field));
    }
  }
  const out = {};
  for (const arm of ARMS) {
    out[arm] = {};
    for (const field of METRICS) {
      const positions = {};
      const means = [];
      for (const position of POSITIONS) {
        const values = grouped[arm][field][position];
        positions[position] = values.length ? summarize(values) : {n:0,values:[],mean:null,min:null,max:null};
        if (values.length) means.push(positions[position].mean);
      }
      out[arm][field] = {positions,
        positional_spread:means.length ? Math.max(...means) - Math.min(...means) : null,
        unit:'QPC ticks'};
    }
  }
  return out;
}

async function auditRun(planRoot, item) {
  const dir = join(planRoot,item.id);
  const dataDir = join(dir,'vst3');
  const base = {...item, out:dir, data_dir:dataDir, exists:existsSync(dataDir)};
  if (!existsSync(dataDir)) return {...base, usable:false, invalid:'evidence directory missing'};
  try {
    const report = await auditRf1733(dataDir);
    const expected = item.order;
    const sequence = expected === 'forward' ? ['closed','floating','prod-l1-direct'] :
      expected === 'reverse' ? ['prod-l1-direct','floating','closed'] :
      expected === 'closed-prod-floating' ? ['closed','prod-l1-direct','floating'] :
      expected === 'floating-closed-prod' ? ['floating','closed','prod-l1-direct'] :
      expected === 'floating-prod-closed' ? ['floating','prod-l1-direct','closed'] :
      ['prod-l1-direct','closed','floating'];
    const usable = usableProduction(report) && report.arm_order === item.order;
    return {...base, report, sequence, usable,
      invalid:report.arm_order === item.order ? null : 'run order mismatch',
      tail:usableProduction(report) ? tailClasses(report) : null,
      deltas:report.production?.deltas ?? null,
      lane_verdicts:{
        overall:report.verdict,audio:report.audio?.verdict,visual:report.visual?.verdict,
        resources:report.resources?.verdict,device_xrun:report.device_xrun?.verdict ?? 'NotRun',
      },
      handle_attribution:await analyzeHandleAttribution(dataDir),
    };
  } catch (error) {
    return {...base, usable:false, invalid:error instanceof Error ? error.message : String(error),
      handle_attribution:await analyzeHandleAttribution(dataDir)};
  }
}

function verifyPlan(rootDir) {
  const file = join(rootDir,'series-plan.json');
  if (!existsSync(file)) throw Error('series-plan.json missing');
  const plan = JSON.parse(readFileSync(file,'utf8'));
  if (plan.schema !== 'rf1795-series-plan-v1' || plan.abi !== 'vst3' ||
    JSON.stringify(plan.schedule) !== JSON.stringify(SERIES_SCHEDULE))
    throw Error('series plan does not match the predeclared RF#1795 schedule');
  return plan;
}

export async function auditProductionMatrix(rootArg) {
  const rootDir = resolve(rootArg);
  const plan = verifyPlan(rootDir);
  const runs = [];
  for (const item of SERIES_SCHEDULE) runs.push(await auditRun(rootDir,item));
  const reverse = runs.filter(run => run.order === 'reverse');
  const reverseUsable = reverse.filter(run => run.usable);
  const counts = {'prod-specific-excess':0,'baseline-common-excess':0,'floating-only-excess':0,'no-tail-excess':0};
  for (const run of reverseUsable) counts[run.tail.class] += 1;
  const denominator = reverseUsable.length;
  const rates = Object.fromEntries(Object.entries(counts).map(([key,count]) =>
    [key,{count,denominator,rate:denominator ? count / denominator : null}]));
  const matrix = runs.filter(run => run.matrix);
  const matrixUsable = matrix.filter(run => run.usable);
  const complete = matrixUsable.length === 6 && denominator === 6;
  return {
    oracle:'rf1795-production-matrix-v1',
    verdict:complete ? 'Pass' : 'NotRun',
    semantics:'Pass means the predeclared reduction had complete control-validated callback data; it is not a performance-pass claim',
    not_run:complete ? [] : [
      `usable full-order matrix runs: ${matrixUsable.length}/6`,
      `usable reverse repetition runs: ${denominator}/6`,
    ],
    series_plan:{
      abi:plan.abi,
      thresholds_sha256:plan.thresholds_sha256,
      created_utc:plan.created_utc,
    },
    reproduction:{
      order:'reverse',
      usable_runs:denominator,
      scheduled_runs:reverse.length,
      counts,
      rates,
      classes:Object.fromEntries(reverse.map(run => [run.repetition ?? 'R0',
        run.usable ? run.tail.class : 'NotRun'])),
      tails:Object.fromEntries(reverse.filter(run => run.tail).map(run => [run.repetition ?? 'R0',run.tail])),
    },
    order_effect:{
      matrix_usable_runs:matrixUsable.length,
      matrix_scheduled_runs:matrix.length,
      note:'descriptive full-order reduction only; no significance or causality claim; extra reverse repetitions are excluded',
      positions:positionReduction(matrixUsable),
      run_deltas:Object.fromEntries(matrixUsable.map(run => [run.order,run.deltas])),
    },
    handle_attribution:Object.fromEntries(runs.map(run => [run.id,run.handle_attribution])),
    runs:runs.map(({report,...run}) => ({...run,
      audit:report ? {
        verdict:report.verdict,
        failures:report.failures,
        not_run:report.not_run,
        positive_control:report.positive_control,
        negative_control:report.negative_control,
      } : null,
    })),
  };
}

async function main() {
  const [rootArg,outArg] = process.argv.slice(2);
  if (!rootArg || !outArg) {
    console.error('usage: node tools/dock/audit-rf1795-production-matrix.mjs SERIES_ROOT OUTPUT_JSON');
    process.exitCode = 64;
    return;
  }
  try {
    const report = await auditProductionMatrix(rootArg);
    writeFileSync(resolve(outArg),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify(report,null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : 2;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
