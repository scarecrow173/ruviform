// C3.10 is a same-device trigger witness, not release or product approval.
import { pathToFileURL } from 'node:url';
import { check, digest, natural, positive, records } from './native-common.mjs';

const reasons = new Set(['0x887a0005','0x887a0006','0x887a0007','0x887a0020']);
const uint32 = n => natural(n) && n < 2 ** 32;
export function verifyDxgi(r) {
  check(r?.probe === 'plugin-dock-recovery' && r.backend === 'same-wgc-id3d11device' &&
    r.resource_boundary === 'owned-harness-only' && r.wgc_sink_released === true &&
    r.capture_stop_error === null && r.native_dock_pass === false &&
    !r.mock && !r.synthetic && !r.simulated && !r.fallback &&
    digest(r.artifact_sha256) && positive(r.host_pid) &&
    positive(r.vendor) && positive(r.device) && r.adapter?.length === 2 &&
    r.adapter.every(uint32) && r.adapter.some(Boolean) &&
    positive(r.qpc_hz) && positive(r.wait_limit_secs) && r.wait_limit_secs >= 5 &&
    r.wait_limit_secs <= 300 && r.dock_cleanup?.registered === 1 &&
    r.dock_cleanup.released === 1 &&
    positive(r.begin) && positive(r.last_healthy) && r.last_healthy >= r.begin &&
    positive(r.baseline_frame) && positive(r.last_healthy_frame) &&
    r.last_healthy_frame >= r.baseline_frame, 'unclean or unbound same-device receipt');
  if (r.verdict === 'NotRun') {
    check(r.reason === 'no same-device reason in the passive window' &&
      r.removed_hresult === undefined && r.invalidated === undefined &&
      r.last_healthy - r.begin >= r.wait_limit_secs * r.qpc_hz,
    'ambiguous or truncated NotRun');
    return r.verdict;
  }
  const x = r.invalidated;
  check(r.verdict === 'DxgiLossObserved' && reasons.has(r.removed_hresult) &&
    typeof r.capture_worker_done === 'boolean' && positive(r.query_before) && positive(r.query_after) &&
    r.last_healthy <= r.query_before && r.query_before <= r.query_after &&
    x?.stale_rejected === true && positive(x.at) && x.at >= r.query_after &&
    Number.isFinite(x.slate) && x.slate > 0.95 && x.slate <= 1 &&
    Number.isFinite(x.green) && x.green >= 0 && x.green < 0.01 &&
    r.dock_cleanup.discarded_frames === 1, 'same-device removal or clear not proven');
  return r.verdict;
}

export async function auditDxgi(file) {
  let verdict;
  for await (const row of records(file)) {
    check(verdict === undefined, 'duplicate DXGI receipt');
    verdict = verifyDxgi(row);
  }
  check(verdict, 'missing DXGI receipt');
  return verdict;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length === 3, 'usage: node tools/dock/audit-dxgi-loss.mjs NEW_JSONL');
    const verdict = await auditDxgi(process.argv[2]);
    console.log(JSON.stringify({verdict,native_dock_pass:false}));
    process.exitCode = verdict === 'NotRun' ? 2 : 0;
  } catch (e) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',problem:e.message,native_dock_pass:false}));
    process.exitCode = 1;
  }
}
