// Independent forward/reverse separation-series reducer. It combines two
// already audited raw evidence directories and reports predeclared raw sign
// consistency; it does not convert performance regressions into Pass.
import { writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditRf1733 } from './audit-rf1733.mjs';

export function usable(report) {
  return report.schema === 'rf1733-separation-callback-v1' && report.separation &&
    report.audio?.positive_control?.pass === true &&
    report.audio?.negative_control?.detected === true &&
    ['closed','floating','floating-320x240','b0-keys','b0-320x240']
      .every(arm => report.audio?.measured?.[arm]?.callback_mean != null);
}

function sign(value) {
  return value > 0 ? 'positive' : value < 0 ? 'negative' : 'zero';
}

function orderDependent(f, r) {
  if (Math.sign(f) !== Math.sign(r)) return true;
  const small = Math.min(Math.abs(f),Math.abs(r));
  const large = Math.max(Math.abs(f),Math.abs(r));
  return small <= 5 && large > 2 * small;
}

function classification(forward, reverse, ok) {
  if (!ok) return ['inconclusive'];
  const canonicalF = forward.separation.deltas.mean.canonical_paired_b0_minus_floating;
  const canonicalR = reverse.separation.deltas.mean.canonical_paired_b0_minus_floating;
  const topologyF = forward.separation.deltas.mean.topology_at_fixed_size_b0_minus_floating;
  const topologyR = reverse.separation.deltas.mean.topology_at_fixed_size_b0_minus_floating;
  const topologyPositive = topologyF > 5 && topologyR > 5;
  const surfaceCollapse = [
    [topologyF,canonicalF],
    [topologyR,canonicalR],
  ].every(([topology,canonical]) =>
    Math.abs(topology) <= 5 || Math.abs(topology) <= 0.25 * Math.abs(canonical));
  const labels = [];
  if (topologyPositive) labels.push('topology-independent-positive');
  if (surfaceCollapse) labels.push('surface-collapse');
  if (orderDependent(canonicalF,canonicalR)) labels.push('order-dependent');
  if ((topologyPositive && surfaceCollapse) || !labels.length) return ['inconclusive'];
  return labels;
}

function compareMetric(forward, reverse, metric) {
  const out = {};
  for (const name of Object.keys(forward.separation.deltas[metric])) {
    const f = forward.separation.deltas[metric][name], r = reverse.separation.deltas[metric][name];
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

export async function auditSeparationSeries(forwardArg, reverseArg) {
  const forward = await auditRf1733(resolve(forwardArg));
  const reverse = await auditRf1733(resolve(reverseArg));
  if (forward.arm_order !== 'forward' || reverse.arm_order !== 'reverse')
    throw Error('input directories are not the predeclared forward/reverse pair');
  const sameIdentity = forward.audio?.endpoint?.floating?.endpoint_hash === reverse.audio?.endpoint?.floating?.endpoint_hash;
  const ok = usable(forward) && usable(reverse);
  return {
    oracle:'rf1733-separation-series-v1',
    verdict:ok ? 'Pass' : 'NotRun',
    semantics:'Pass means the paired separation reduction has complete, control-validated callback data; it is not a performance-pass claim',
    classification:classification(forward,reverse,ok),
    not_run:ok ? [] : ['one or both directional runs lack complete control-validated callback data'],
    identity:{
      same_endpoint_hash:sameIdentity,
      forward_verdict:forward.verdict,
      reverse_verdict:reverse.verdict,
    },
    unit:'QPC ticks; positive delta means the first named arm is slower',
    metrics:{
      mean:compareMetric(forward,reverse,'mean'),
      p50:compareMetric(forward,reverse,'p50'),
      p99:compareMetric(forward,reverse,'p99'),
    },
    forward,
    reverse,
  };
}

async function main() {
  const [forwardArg,reverseArg,outArg] = process.argv.slice(2);
  if (!forwardArg || !reverseArg || !outArg) {
    console.error('usage: node tools/dock/audit-rf1733-separation-series.mjs FORWARD_DATA_DIR REVERSE_DATA_DIR OUTPUT_JSON');
    process.exitCode = 64;
    return;
  }
  try {
    const report = await auditSeparationSeries(forwardArg,reverseArg);
    writeFileSync(resolve(outArg),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify({...report, forward:undefined, reverse:undefined},null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : 2;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) await main();
