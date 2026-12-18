// RF #1733: compare *already independently reconstructed* WASAPI callback
// observations. No public function here authenticates artifacts, measures
// native Docks, or converts an unobserved device/OS metric to zero.
import { check, digest, named, natural, positive } from './native-common.mjs';

const cases = Object.freeze({
  idle: 'composed', resize: 'resize', keys: 'keys', pair: 'pair',
});

// Fixed before acquisition: one or two instances must use like-for-like
// no-editor and L1 Floating references. C4 §8 keeps p99 at closed × 1.10;
// missed deadlines or per-route loss may not exceed EITHER reference.
// `PROD` is the rf#1735 production generic artifact runner comparison: its
// candidate arm name `prod-l1-direct` is fixed pre-measurement and does not
// follow the test-only `<method>-<workload>` naming pattern.
export function callbackPlan(method, workload) {
  check(['B0','B','C2','PROD'].includes(method) && Object.hasOwn(cases, workload),
    'unknown Dock callback comparison');
  const pair = workload === 'pair';
  return Object.freeze({method, workload, routes:pair ? 2 : 1,
    closed:pair ? 'closed2' : 'closed', floating:pair ? 'floating2' : 'floating',
    candidate:method === 'C2' ? cases[workload] :
      method === 'PROD' ? 'prod-l1-direct' : method.toLowerCase() + '-' + workload});
}

const guid = s => typeof s === 'string' &&
  /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/i.test(s) && /[1-9a-f]/i.test(s);
const clean = o => o && !o.mock && !o.synthetic && !o.simulated && !o.fallback &&
  !o.native_dock_pass && o.verdict !== 'Pass' && o.pass !== true;
const same = (a,b,keys) => keys.every(k => a[k] === b[k]);

export function compareCallbackArm(method, workload, header, closed, floating, candidate) {
  const plan = callbackPlan(method,workload);
  const rows = [closed,floating,candidate], names = [plan.closed,plan.floating,plan.candidate];
  const hashes = [header?.fixture_sha256,header?.runner_sha256,header?.executable_sha256 ?? header?.exe_sha256];
  check(clean(header) && header.os === 'windows' && header.release === true &&
    ['vst3','clap'].includes(header.abi) && named(header.machine) && named(header.run_id) &&
    positive(header.host_pid) && positive(header.qpc_hz) && [60,1800].includes(header.seconds) &&
    hashes.every(digest) && new Set(hashes).size === 3, 'missing run/fixture provenance');
  const direct = method !== 'C2';
  if (direct) {
    check(['rf1733-direct-callback-v1','rf1733-separation-callback-v1','rf1735-production-callback-v1'].includes(header.schema) &&
      header.method === method && header.workload === workload && digest(header.workload_sha256),
      'predeclared direct-Dock workload required');
  } else {
    check(header.schema === 'rf1242-native-v1' && header.abi === 'vst3', 'not the legacy C2 acquisition');
  }
  const routes = plan.routes, sessions = new Set(), attachments = new Set();
  for (const [i,r] of rows.entries()) {
    const a = r?.audio, m = r?.measured;
    check(clean(r) && clean(a) && clean(m) && r.kind === 'arm' && r.arm === names[i] && r.endpoint_returned === true &&
      r.run_id === header.run_id && r.qpc_hz === header.qpc_hz && (r.abi == null || r.abi === header.abi) &&
      positive(r.start_qpc) && r.end_qpc > r.start_qpc && positive(r.end_qpc),
      'mismatched role, run or arm chronology');
    if (direct) {
      check(r.method === method && r.abi === header.abi && r.workload_sha256 === header.workload_sha256 &&
        a.coverage === 'frames+qpc-v1' && m.target_ticks === header.seconds * header.qpc_hz &&
        Number.isSafeInteger(m.callback_span_ticks) && m.callback_span_ticks >= m.target_ticks &&
        m.short === false, 'missing direct-arm workload or complete observation span');
    }
    check(a.backend === 'wasapi-shared' && a.rate === 48000 && a.channels === 2 &&
      a.complete === true && a.reason === null && a.host_pid === header.host_pid && a.qpc_hz === header.qpc_hz && digest(a.endpoint_hash) &&
      positive(a.period_frames) && a.requested_frames === a.period_frames &&
      positive(a.buffer_frames) && a.buffer_frames >= a.period_frames && positive(a.clock_hz) &&
      a.device_xruns === null && a.underruns === null && guid(a.session_guid) &&
      !sessions.has(a.session_guid.toLowerCase()) && Array.isArray(a.streams) && a.streams.length === routes &&
      same(a,closed.audio,['backend','rate','channels','period_frames','buffer_frames','clock_hz','endpoint_hash','coverage']),
    'incomparable endpoint, period or duplicate capture session');
    sessions.add(a.session_guid.toLowerCase());
    check(positive(m.min_frames) && positive(m.max_frames) && m.min_frames <= m.max_frames &&
      positive(m.callback_ticks?.p99) && natural(m.late) && Array.isArray(m.legs) && m.legs.length === routes,
      'incomplete callback observation');
    for (let j = 0; j < routes; ++j) {
      const stream = a.streams[j], leg = m.legs[j];
      const attachment = stream && `${stream.host_run}:${stream.slot}:${stream.attach_sequence}`;
      check(stream && positive(stream.pid) && named(stream.handle) && natural(stream.generation) &&
        stream.pid === (j ? r.sibling_pid : r.pid) && stream.handle === (j ? r.sibling_handle : r.handle) &&
        named(stream.host_run) && natural(stream.slot) && positive(stream.attach_sequence) &&
        same(stream,closed.audio.streams[j],['pid','handle','generation','host_run','slot']) &&
        !attachments.has(attachment) &&
        (!j || (stream.pid !== a.streams[0].pid && stream.slot !== a.streams[0].slot)) &&
        leg && positive(leg.Observed) && natural(leg.Missing) && natural(leg.SubmitDropped),
      'changed instance, aliased route or absent callback counters');
      attachments.add(attachment);
    }
  }
  for (const [i,a] of rows.entries()) for (const b of rows.slice(i + 1))
    check(a.end_qpc <= b.start_qpc || b.end_qpc <= a.start_qpc,
      'mismatched role, run or arm chronology');
  const [base,flt,m] = rows.map(r => r.measured);
  const failures = [];
  if (BigInt(m.callback_ticks.p99) * 10n > BigInt(base.callback_ticks.p99) * 11n)
    failures.push('callback p99 > closed + 10%');
  if (m.late > Math.min(base.late,flt.late)) failures.push('added deadline misses');
  for (const [i,leg] of m.legs.entries())
    for (const field of ['Missing','SubmitDropped'])
      if (leg[field] > Math.min(base.legs[i][field],flt.legs[i][field]))
        failures.push('route ' + i + ' added ' + field);
  const profileGaps = rows.some(r => r.measured.short || r.audio.period_frames < 256 ||
    r.audio.period_frames > 512 || !(r.measured.min_frames >= 256 && r.measured.max_frames <= 512));
  return {method,workload,failures, callback_budget:failures.length ? 'Fail' : profileGaps ? 'NotRun' : 'WithinBudget',
    device_xrun:'NotRun', cpu_gpu:'NotRun', resource_retirement:'NotRun', physical_output:'NotRun',
    native_dock_pass:false};
}
