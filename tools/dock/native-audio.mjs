// WASAPI audio is NOT the paced C4.1 control. Deadline and the independent
// ETW stream are separate measurements. No inferred device zeros.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { compareCallbackArm } from './native-arm-budget.mjs';
import { actual, arms, check, digest, natural, positive, quantiles, records, two } from './native-common.mjs';

const guid = id => typeof id === 'string' &&
  /^[A-F0-9]{8}-(?:[A-F0-9]{4}-){3}[A-F0-9]{12}$/.test(id) && /[1-9A-F]/.test(id);
const route = ['primary', 'sibling'];
const count = () => ({Observed: 0, Missing: 0, SubmitDropped: 0});
const frameTicks = (frames, hz) => Number((BigInt(frames) * BigInt(hz) + 47999n) / 48000n);

// Signed ceil. A fixed-rate wall-clock projection drifts over the soak.
// Use the latest hardware-correlated (device position, QPC) observation.
export function playbackDeadline(a, s, frames) {
  const hz = BigInt(a.clock_hz);
  const delta = BigInt(frames) * hz - (BigInt(s.position) - BigInt(a.epoch_frame)) * 48000n;
  const d = 48000n * hz;
  const n = delta * BigInt(a.qpc_hz);
  return s.position_qpc + Number(n > 0n ? (n + d - 1n) / d : n / d);
}

// Match the callback and its two-block lookback against the host call,
// NOT against a guessed display time. A temporal overlap is not a cause.
// Keep only bounded excerpts even on a long run with continuous losses.
function resizeDiagnostics(row, strict) {
  const {activity, start_qpc, end_qpc} = row;
  const windows = activity.resize_qpc;
  if (strict || windows !== undefined) {
    check(Array.isArray(windows) && activity.resize_every === 6 &&
      windows.length === activity.resizes && activity.resizes === Math.ceil(activity.steps / 6) &&
      windows.every((w,i) => Array.isArray(w) && w.length === 2 && w.every(positive) &&
        w[0] >= (i ? windows[i-1][1] : start_qpc) && w[0] <= w[1] && w[1] <= end_qpc),
    'resize: invalid SetGuiSize timing or count');
  }
  const counters = row.host_counters_including_warmup;
  const delta = {};
  for (const key of ['slot_busy','channel_full','dropped_submits','results_failed','results_dropped']) {
    const a = counters?.before?.[0], b = counters?.after?.[0];
    delta[key] = a?.pid === row.pid && b?.pid === row.pid &&
      natural(a[key]) && natural(b[key]) && b[key] >= a[key] ? b[key] - a[key] : null;
  }
  const overlap = [], outside = [], events = [], history = [null,null];
  let index = 0, longest = null;
  return {
    observe(s, previous) {
      const duration = s.end_qpc - s.start_qpc;
      let call = null;
      if (windows) {
        while (index < windows.length && windows[index][1] < s.start_qpc) ++index;
        const w = windows[index];
        if (w && w[0] <= s.end_qpc) call = index;
        (call === null ? outside : overlap).push(duration);
      }
      const status = s.legs[0].status;
      const late = s.end_qpc > s.deadline_qpc;
      const slot = s.seq % 2;
      const event = {seq:s.seq, ticks:duration, padding:s.padding,
        interval_ticks:previous ? s.start_qpc - previous.start_qpc : null,
        resize_index:call, status, late};
      const excerpt = () => ({...event, two_blocks_earlier:history[slot]});
      if (events.length < 8 && (late || status !== 'Observed')) events.push(excerpt());
      if (!longest || duration > longest.ticks) longest = excerpt();
      history[slot] = event;
    },
    report() {
      return {host_delta_including_warmup:delta, first_faults:events, longest,
        set_gui_size: windows ? {calls:windows.length,
          call_ticks:quantiles(windows.map(([a,b]) => b-a)),
          overlap_ticks:quantiles(overlap), outside_ticks:quantiles(outside)} : null};
    }
  };
}

export async function measureAudio(dir, header, row) {
  const {arm, audio: a} = row;
  actual(a, header.abi);
  const invalid = reason => arm + ': ' + reason;
  const n = two(arm) ? 2 : 1;
  check(a.backend === 'wasapi-shared' && a.channels === 2 && a.rate === 48000 &&
    positive(a.qpc_hz) && a.qpc_hz === row.qpc_hz && positive(a.clock_hz) &&
    positive(a.epoch_qpc) && natural(a.epoch_frame) && positive(a.sample_count) &&
    a.warmup === 8 && a.complete === true && a.reason === null &&
    a.requested_frames === a.period_frames && positive(a.period_frames) && positive(a.buffer_frames) &&
    a.buffer_frames >= a.period_frames && digest(a.endpoint_hash) && guid(a.session_guid) &&
    a.host_pid === header.host_pid && a.device_xruns === null && a.underruns === null,
    invalid('WASAPI provenance, clock or device counter'));
  check(Array.isArray(a.streams) && a.streams.length === n &&
    a.streams.every((s,i) => s.pid === (i ? row.sibling_pid : row.pid) &&
      natural(s.generation) && s.handle === (i ? row.sibling_handle : row.handle)), invalid('endpoint identity'));
  const samplesFile = row.kind === 'arm-segment' ?
    `${arm}.seg${row.segment_index}.audio.jsonl` : arm + '.audio.jsonl';
  check(a.samples_file === samplesFile && digest(a.samples_sha256), invalid('samples file binding'));
  const hash = createHash('sha256');
  const ticks = [], legs = a.streams.map(count);
  let frames = 0, previous, late = 0, first, minFrames = Infinity, maxFrames = 0;
  const seconds = row.segment_seconds ?? header.seconds;
  const target = seconds * a.rate;
  const targetTicks = seconds * a.qpc_hz;
  const strict = a.coverage === 'frames+qpc-v1';
  check(positive(targetTicks) && (strict || !Object.hasOwn(a, 'coverage')), invalid('unknown capture window'));
  const resize = arm === 'resize' ? resizeDiagnostics(row, strict) : null;
  for await (const s of records(join(dir, samplesFile), false, hash)) {
    actual(s, header.abi);
    const require = (ok, problem) => check(ok, arm + ' sample ' + ticks.length + ': ' + problem);
    // Reject padding past the FIRST callback satisfying both floors. A v1
    // frame-only acquisition may not supply a tail or lose its original gap.
    const needMore = frames < target || (strict && previous.end_qpc - first < targetTicks);
    require(needMore && frames < target + a.rate, 'unexpected extra callback');
    require(s.seq === ticks.length && s.submitted === frames &&
      s.frames === a.period_frames && s.frames <= a.buffer_frames && natural(s.padding) &&
      s.frames + s.padding <= a.buffer_frames, 'sequence, submitted frames or padding');
    require(positive(s.start_qpc) && positive(s.end_qpc) && s.end_qpc > s.start_qpc &&
      positive(s.position_qpc) && natural(s.position) &&
      s.start_qpc >= row.start_qpc && s.end_qpc <= row.end_qpc && s.position_qpc <= s.end_qpc,
      'unattributed callback clock');
    if (!previous) {
      first = s.start_qpc;
      require(s.position_qpc === a.epoch_qpc && s.position === a.epoch_frame, 'wrong playback epoch');
    } else {
      require(s.start_qpc >= previous.end_qpc && s.position_qpc >= previous.position_qpc &&
        s.position >= previous.position, 'clock reversal');
    }
    frames += s.frames;
    minFrames = Math.min(minFrames, s.frames);
    maxFrames = Math.max(maxFrames, s.frames);
    const deadline = playbackDeadline(a, s, frames);
    require(positive(deadline) && s.deadline_qpc === deadline, 'miscomputed callback deadline');
    if (s.end_qpc > deadline) ++late;
    ticks.push(s.end_qpc - s.start_qpc);
    require(Array.isArray(s.legs) && s.legs.length === n, 'missing or extra audio route');
    s.legs.forEach((leg,i) => {
      actual(leg, header.abi);
      require(leg.stimulus === route[i] && Object.hasOwn(legs[i], leg.status) &&
        typeof leg.status === 'string', 'route identity or status');
      require(leg.stimulus_block === s.seq + 8 &&
        leg.output_block === (leg.status === 'Observed' ? s.seq + 6 : null), 'stale block');
      require(leg.output === (leg.status === 'Observed' ? route[i] : null),
        'silent, misrouted or spurious receipt');
      ++legs[i][leg.status];
    });
    resize?.observe(s, previous);
    previous = s;
  }
  check(hash.digest('hex') === a.samples_sha256, invalid('audio digest mismatch'));
  check(a.sample_count === ticks.length && frames >= target && previous.position > a.epoch_frame &&
    previous.position_qpc > a.epoch_qpc && legs.every(l => l.Observed > 0),
    invalid('incomplete audio window or silent path'));
  // Keep the historical edge rule only for existing frame-only captures.
  const span = previous.end_qpc - first;
  check(span > seconds * a.qpc_hz / 2, invalid('shortened real-time observation'));
  if (strict) check(span >= targetTicks, invalid('truncated callback span'));
  const short = !strict && (span + frameTicks(maxFrames, a.qpc_hz) < targetTicks ||
    row.end_qpc - row.start_qpc < targetTicks);
  const callbackTicks = quantiles(ticks);
  const claimed = a.acquisition;
  const agrees = (observed, summary) => Object.keys(observed).every(k => observed[k] === summary?.[k]);
  check(claimed?.late === late && agrees(callbackTicks, claimed.callback_ticks) &&
    Array.isArray(claimed.legs) && claimed.legs.length === legs.length &&
    legs.every((leg,i) => agrees(leg, claimed.legs[i])), invalid('runner budget does not match samples'));
  return {callback_ticks: callbackTicks, callback_mean: ticks.reduce((a,b) => a + b, 0) / ticks.length,
    qpc_hz: a.qpc_hz, frames, min_frames: minFrames,
    max_frames: maxFrames, late, legs, first_qpc: first, last_qpc: previous.end_qpc,
    callback_span_ticks:span, target_ticks:targetTicks, tail_callbacks:ticks.length - Math.ceil(target / a.period_frames),
    ...(resize && {resize:resize.report()}), short, device: null};
}

// Normalized per-session WPR/ETW evidence, exported independently of the runner.
// Each window has attributed raw events, not just device-counter summaries.
// A deliberately loaded control must exhibit a real glitch on the same endpoint.
export async function attachEtw(dir, header, runs, findings, detector) {
  // A normalized table alone cannot prove the driver exposed every event.
  // inspect-native-etw.py inventories provider/version and candidate fields;
  // until the event and loss mappings are verified, this is diagnostic only.
  findings.gap('ETW provider/session/clock and loss schema not independently verified');
  if (detector == null) {
    findings.gap('no opt-in private WASAPI starvation control');
  } else {
    actual(detector);
    const a = runs.closed.audio;
    check(detector.kind === 'wasapi-private-cpu' && guid(detector.session_guid) &&
      detector.endpoint_hash === a.endpoint_hash && detector.qpc_hz === a.qpc_hz &&
      detector.host_pid === header.host_pid &&
      ['backend','rate','channels','period_frames','clock_hz'].every(k => detector[k] === a[k]) &&
      [detector.start_qpc, detector.load_start_qpc, detector.load_end_qpc, detector.end_qpc]
        .every(positive) && detector.start_qpc < detector.load_start_qpc &&
      detector.load_start_qpc < detector.load_end_qpc && detector.load_end_qpc < detector.end_qpc &&
      Object.values(runs).every(r => detector.session_guid !== r.audio.session_guid &&
        (detector.end_qpc < r.start_qpc || detector.start_qpc > r.end_qpc)),
    'invalid or overlapping private control');
  }
  const seen = new Set();
  let etl;
  for await (const e of records(join(dir, 'etw.jsonl'), true)) {
    actual(e);
    const control = e.arm === 'cpu-load-control';
    check(e.schema === 'rf1242-etw-v1' && e.run_id === header.run_id && e.abi === header.abi &&
      e.source === 'WPR/ETW' && digest(e.etl_sha256) && !seen.has(e.arm) &&
      (control || arms.includes(e.arm)) && natural(e.lost_events) && positive(e.start_qpc) &&
      positive(e.end_qpc) && e.end_qpc > e.start_qpc && Array.isArray(e.events),
      'foreign, duplicate or malformed ETW window');
    check(!etl || etl === e.etl_sha256, 'inconsistent ETL source across windows');
    etl = e.etl_sha256;
    seen.add(e.arm);
    const {audio: a, measured: m} = runs[control ? 'closed' : e.arm];
    check(e.endpoint_hash === a.endpoint_hash && e.host_pid === header.host_pid &&
      e.qpc_hz === a.qpc_hz && guid(e.session_guid), e.arm + ': ETW endpoint/clock');
    if (control) {
      check(detector && detector.session_guid === e.session_guid &&
        e.start_qpc <= detector.start_qpc && e.end_qpc >= detector.end_qpc,
      'unbound ETW control');
    } else {
      check(e.session_guid === a.session_guid && e.start_qpc <= m.first_qpc &&
        e.end_qpc >= m.last_qpc, e.arm + ': ETW session or coverage');
    }
    const byType = {xrun: 0, underrun: 0};
    let last = 0;
    const ids = new Set();
    for (const event of e.events) {
      actual(event);
      check(positive(event.qpc) && event.qpc >= last && event.qpc >= e.start_qpc &&
        event.qpc <= e.end_qpc && event.session_guid === e.session_guid &&
        event.host_pid === e.host_pid && positive(event.record_id) && !ids.has(event.record_id) &&
        typeof event.type === 'string' && Object.hasOwn(byType, event.type),
        e.arm + ': invalid, duplicate or unattributed ETW event');
      last = event.qpc;
      ids.add(event.record_id);
      const inside = control ? event.qpc >= detector.load_start_qpc && event.qpc <= detector.end_qpc :
        event.qpc >= m.first_qpc && event.qpc <= m.last_qpc;
      if (inside) ++byType[event.type];
    }
    if (e.lost_events || e.attributed !== true) {
      findings.gap(e.arm + ': incomplete ETW attribution');
    } else if (control) {
      if (!byType.xrun && !byType.underrun) findings.gap('no glitch observed in detection control');
    } else {
      m.unverified_etw = byType;
    }
  }
  if (seen.size !== arms.length + 1) findings.gap('missing ETW windows or CPU load detection control');
}

export function compareAudio(runs, findings, header) {
  for (const name of arms) {
    if (!runs[name]) continue;
    const pair = two(name);
    const s = runs[name], a = s.audio, m = s.measured;
    if (m.short) findings.gap(name + ': QPC coverage shorter than requested duration');
    if (a.period_frames < 256 || a.period_frames > 512 ||
        m.min_frames < 256 || m.max_frames > 512) findings.gap(name + ': outside trial buffer profile');
    if (['closed','floating','closed2','floating2'].includes(name)) continue;
    const base = runs[pair ? 'closed2' : 'closed'].measured;
    const floating = runs[pair ? 'floating2' : 'floating'].measured;
    const workload = name === 'composed' ? 'idle' : name;
    const comparison = compareCallbackArm('C2', workload, header, runs[pair ? 'closed2' : 'closed'],
      runs[pair ? 'floating2' : 'floating'], s);
    for (const reason of comparison.failures) findings.fail(name + ': ' + reason);
    if (m.unverified_etw && base.unverified_etw && floating.unverified_etw) {
      for (const key of ['xrun', 'underrun']) {
        if (m.unverified_etw[key] > Math.min(base.unverified_etw[key], floating.unverified_etw[key]))
          findings.fail(name + ': reported extra ETW ' + key);
      }
    }
  }
}
