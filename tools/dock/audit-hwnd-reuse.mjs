// C3.6 witness checker. Never turn a Route dry-run into an OS input result.
import { pathToFileURL } from 'node:url';
import { check, digest, positive, records } from './native-common.mjs';

export function verifyHwReuse(r) {
  check(r?.probe === 'plugin-dock-recovery' && r.fixture_cleanup === true &&
    r.native_dock_pass === false && digest(r.artifact_sha256) &&
    !r.mock && !r.synthetic && !r.simulated && !r.fallback &&
    r.limit === 65536 && positive(r.attempts) && r.attempts <= r.limit &&
    positive(r.old?.hwnd) && positive(r.old?.pid), 'unbound owned-window receipt');
  if (r.verdict === 'NotRun') {
    check(r.reason === 'not reassigned within bounded owned allocations' &&
      r.new === undefined && r.sibling === undefined &&
      r.rejected_per_route === undefined, 'ambiguous NotRun');
    return r.verdict;
  }
  check(r.verdict === 'HwndOwnerReuseObserved' && r.old_hwnd_absent_before_reuse === true &&
    r.route_control_only === true && positive(r.new?.hwnd) && positive(r.sibling?.hwnd) &&
    positive(r.new?.pid) && positive(r.sibling?.pid) &&
    r.new.hwnd === r.old.hwnd && r.new.hwnd !== r.sibling.hwnd &&
    new Set([r.old.pid,r.new.pid,r.sibling.pid]).size === 3 &&
    [r.old,r.new,r.sibling].every(w => positive(w.gen)) &&
    new Set([r.old.gen,r.new.gen,r.sibling.gen]).size === 3 && r.new.gen > r.old.gen &&
    r.rejected_per_route?.frames === 1 && r.rejected_per_route?.keys === 2,
  'same-number, changed-PID, generation or rejection receipt missing');
  return r.verdict;
}

export async function auditHwReuse(file) {
  let observed;
  for await (const row of records(file)) {
    check(observed === undefined, 'duplicate HWND receipt');
    observed = verifyHwReuse(row);
  }
  check(observed, 'missing HWND receipt');
  return observed;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length === 3,'usage: node tools/dock/audit-hwnd-reuse.mjs NEW_JSONL');
    const verdict = await auditHwReuse(process.argv[2]);
    console.log(JSON.stringify({verdict,native_dock_pass:false}));
    process.exitCode = verdict === 'NotRun' ? 2 : 0;
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:error.message}));
    process.exitCode = 1;
  }
}
