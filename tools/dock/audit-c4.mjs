// RF#1242. Independent consistency checks for the paced endpoint lane.
// Never a WASAPI, GPU or Native Dock verdict, even for complete controls.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const whole = n => Number.isSafeInteger(n) && n >= 0;
const positive = n => whole(n) && n > 0;
const clean = c => c?.closed_once === true && c.destroyed === true &&
  c.pid_gone === true && c.lease_retired === true && whole(c.ms);
const named = s => typeof s === 'string' && s.trim().length > 0;
const digest = s => named(s) && /^[0-9a-f]{64}$/.test(s);
function distribution(q) {
  if (!positive(q?.n)) return false;
  const ns = [q.p5, q.p50, q.p95, q.p99, q.max];
  return ns.every((n,i) => whole(n) && (!i || n >= ns[i-1]));
}
function paint(d, seconds) {
  return distribution(d?.copy_to_paint_us) && d.copy_to_paint_us.n >= seconds &&
    distribution(d.paint_interval_us) && d.paint_interval_us.n + 1 === d.copy_to_paint_us.n &&
    whole(d.skipped_buffers) && whole(d.intervals_over_two_vsync) &&
    d.intervals_over_two_vsync <= d.paint_interval_us.n &&
    positive(d.final?.surface) && positive(d.final.generation) &&
    positive(d.final.seq) && d.final.seq === d.final.painted &&
    Number.isFinite(d.final.green) && d.final.green > 0.4 && d.final.green <= 1;
}
const sample = s => positive(s?.private_bytes) && positive(s.working_set_bytes) &&
  positive(s.handles) && whole(s.cpu_100ns);
const manifest = ['endpoint-comparison','device-xruns','end-to-end','gpu-and-leak','stress-acceptance'];

export function inspect(rows) {
  const bad = problem => ({ controls: false, problem, native_dock_pass: false });
  if (!Array.isArray(rows) || rows.length !== manifest.length ||
      !manifest.every((sub, i) => {
        const r = rows[i];
        return r?.case === 'C4.' + (i + 1) && r.sub === sub &&
          r.requirement === 'Required' && r.runtime === null &&
          (i ? r.verdict === 'NotRun' && named(r.metrics?.reason) : r.verdict === 'Pass');
      })) return bad('missing, failed or promoted rows');
  const m = rows[0].metrics;
  if (m?.os !== 'windows' || m.arch !== 'x86_64' || m.release !== true ||
      !named(m.machine_operator_record) || !positive(m.monitor_count) ||
      !digest(m.runner_sha256) || !digest(m.fixture_sha256) || m.fixture_sha256 === m.runner_sha256 ||
      m.rate !== 48000 || m.frames !== 512 || ![60,1800].includes(m.seconds) ||
      m.driver !== 'paced PluginEndpoint, not WASAPI' || m.native_dock_pass !== false ||
      !clean(m.cleanup) || !sample(m.after_close)) return bad('environment or cleanup');
  const n = m.rate * m.seconds / m.frames;
  for (const load of ['closed','floating','composed','resize','keys','pair']) {
    const arm = m[load], a = arm?.audio, r = arm?.resources;
    if (arm?.load !== load || arm.endpoint_returned !== true || !positive(arm.pid) || arm.pid !== m.closed.pid ||
        !named(arm.handle) || arm.handle !== m.closed.handle || arm.seconds !== m.seconds ||
        a?.complete !== true || a.reason !== null || a.device_xruns !== null ||
        a.rate !== m.rate || a.frames !== m.frames || a.scheduled !== n || a.warmup !== 8 ||
        ![a.late,a.observed,a.dropped,a.missing].every(whole) || a.late > n ||
        a.observed * 4 < n || a.observed + a.dropped + a.missing !== n ||
        !distribution(a.callback_ns) || !positive(a.callback_ns.p99) || a.callback_ns.n !== n)
      return bad(load + ': mismatched trace, instance or endpoint');
    if (!sample(r?.before) || !sample(r.last) || r.last.cpu_100ns < r.before.cpu_100ns ||
        !positive(r.warmup30_private_bytes) || !positive(r.peak_private_bytes) ||
        r.peak_private_bytes < Math.max(r.before.private_bytes,r.last.private_bytes,r.warmup30_private_bytes) ||
        !whole(r.mean_basis_points) || !distribution(r.one_core_basis_points) ||
        r.one_core_basis_points.n < m.seconds - 1 || r.gpu_percent !== null || r.gpu_textures !== null)
      return bad(load + ': resource samples');
    if (load === 'closed' || load === 'floating') continue;
    if (!paint(arm.display, m.seconds) ||
        (load === 'resize' && !(positive(arm.activity?.resizes) && arm.activity.resizes >= 2)) ||
        (load === 'keys' && !positive(arm.activity?.key_pairs)) ||
        (load === 'pair' && (!positive(arm.sibling_pid) || arm.sibling_pid === arm.pid ||
          !clean(arm.cleanup) || !paint(arm.sibling,m.seconds) ||
          arm.sibling.final.surface === arm.display.final.surface)))
      return bad(load + ': missing display, stimulus or sibling');
    if (BigInt(a.callback_ns.p99) * 10n > BigInt(m.closed.audio.callback_ns.p99) * 11n ||
        ['late','dropped','missing'].some(k => a[k] > Math.min(m.closed.audio[k],m.floating.audio[k])))
      return bad(load + ': additional misses or p99 regression');
  }
  // Process-only warnings, not a substitute for the physical controls.
  const c = m.composed.resources, f = m.floating.resources, base = m.closed.resources.before;
  const d = m.composed.display, warnings = [];
  if (c.mean_basis_points - f.mean_basis_points > 1000 ||
      c.one_core_basis_points.p95 - f.one_core_basis_points.p95 > 1500) warnings.push('CPU');
  if (d.intervals_over_two_vsync * 20 > d.paint_interval_us.n) warnings.push('paint intervals');
  if (c.last.private_bytes - f.last.private_bytes > 256 * 1024 ** 2 ||
      Math.abs(m.after_close.private_bytes - base.private_bytes) > 32 * 1024 ** 2 ||
      (m.seconds === 1800 && 100 * c.last.private_bytes >= 105 * c.warmup30_private_bytes))
    warnings.push('private bytes');
  if (Math.abs(m.after_close.handles - base.handles) * 20 > base.handles) warnings.push('handles');
  return { controls: true, warnings, not_run: manifest.slice(1), native_dock_pass: false };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const rows = readFileSync(process.argv[2], 'utf8').trim().split(/\r?\n/).map(s => JSON.parse(s));
    const report = inspect(rows);
    console.log(JSON.stringify(report));
    // Explicitly incomplete. Never signal acceptance for partial evidence.
    process.exitCode = report.controls ? 2 : 1;
  } catch (e) {
    console.error(e.message);
    process.exitCode = 1;
  }
}
