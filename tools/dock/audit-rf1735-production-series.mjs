// Independent forward/reverse RF#1735 production-series reducer. It combines
// two already audited raw evidence directories of one ABI and reports raw
// sign consistency of the predeclared prod-l1-direct deltas; it does not
// convert performance regressions into Pass.
import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditRf1733 } from './audit-rf1733.mjs';

const ARMS = ['closed','floating','prod-l1-direct'];

export function usableProduction(report) {
  return report.schema === 'rf1735-production-callback-v1' && report.production &&
    report.audio?.positive_control?.pass === true &&
    report.audio?.negative_control?.detected === true &&
    ARMS.every(arm => report.audio?.measured?.[arm]?.callback_mean != null);
}

function sign(value) {
  return value > 0 ? 'positive' : value < 0 ? 'negative' : 'zero';
}

function compareMetric(forward, reverse, metric) {
  const out = {};
  for (const name of Object.keys(forward.production.deltas[metric])) {
    const f = forward.production.deltas[metric][name], r = reverse.production.deltas[metric][name];
    out[name] = {
      forward:f,
      reverse:r,
      forward_sign:sign(f),
      reverse_sign:sign(r),
      sign_consistent:f === 0 || r === 0 ? f === r : Math.sign(f) === Math.sign(r),
      reverse_minus_forward:r - f,
      reverse_over_forward:f === 0 ? null : r / f,
    };
  }
  return out;
}

function laneSummary(report) {
  return {
    verdict:report.verdict,
    audio:report.audio?.verdict,
    visual:report.visual?.verdict,
    resources:report.resources?.verdict,
    device_xrun:report.device_xrun?.verdict ?? 'NotRun',
    visual_p95_ms:Object.fromEntries(ARMS.filter(arm => arm !== 'closed').map(arm =>
      [arm,report.visual?.arms?.[arm]?.latency_ms?.p95 ?? null])),
    failures:report.failures,
    not_run:report.not_run,
  };
}

export async function auditProductionSeries(forwardArg, reverseArg) {
  const forward = await auditRf1733(resolve(forwardArg));
  const reverse = await auditRf1733(resolve(reverseArg));
  if (forward.arm_order !== 'forward' || reverse.arm_order !== 'reverse')
    throw Error('input directories are not the predeclared forward/reverse pair');
  if (!forward.production || !reverse.production)
    throw Error('input directories are not RF#1735 production runs');
  if (forward.abi !== reverse.abi)
    throw Error('forward/reverse pair mixes different ABIs');
  const sameIdentity = forward.audio?.endpoint?.floating?.endpoint_hash === reverse.audio?.endpoint?.floating?.endpoint_hash;
  const ok = usableProduction(forward) && usableProduction(reverse);
  return {
    oracle:'rf1735-production-series-v1',
    verdict:ok ? 'Pass' : 'NotRun',
    semantics:'Pass means the paired production reduction has complete, control-validated callback data; it is not a performance-pass claim',
    not_run:ok ? [] : ['one or both directional runs lack complete control-validated callback data'],
    identity:{
      same_endpoint_hash:sameIdentity,
      forward_verdict:forward.verdict,
      reverse_verdict:reverse.verdict,
    },
    unit:'QPC ticks; positive delta means prod-l1-direct is slower than the named reference',
    metrics:{
      mean:compareMetric(forward,reverse,'mean'),
      p50:compareMetric(forward,reverse,'p50'),
      p99:compareMetric(forward,reverse,'p99'),
    },
    lanes:{
      forward:laneSummary(forward),
      reverse:laneSummary(reverse),
    },
    forward,
    reverse,
  };
}

async function main() {
  const [forwardArg,reverseArg,outArg] = process.argv.slice(2);
  if (!forwardArg || !reverseArg || !outArg) {
    console.error('usage: node tools/dock/audit-rf1735-production-series.mjs FORWARD_DATA_DIR REVERSE_DATA_DIR OUTPUT_JSON');
    process.exitCode = 64;
    return;
  }
  try {
    const report = await auditProductionSeries(forwardArg,reverseArg);
    writeFileSync(resolve(outArg),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify({...report, forward:undefined, reverse:undefined},null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : 2;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
