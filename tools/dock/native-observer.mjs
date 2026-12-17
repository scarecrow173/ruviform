// Independent observations are not interchangeable with WGC copy-to-paint.
import { join } from 'node:path';
import { actual, arms, check, natural, positive, quantiles, records, two } from './native-common.mjs';

import { wgc } from './native-wgc.mjs';

const screens = ['composed', 'resize', 'keys', 'pair'];
const mib = 1024 * 1024;

export async function boundaries(dir, header, runs, visual, usage) {
  const stages = ['before','ready','start','stop','post-close'];
  const expected = arms.flatMap(arm => stages.map(stage => arm + '/' + stage)).concat('pair/end');
  const gaps = message => { visual.gap(message); usage.gap(message); };
  const recoveryWindows = new Map();
  let pid, pending, last = -1, time = 0, observed = 0;
  for await (const s of records(join(dir, 'observer.jsonl'), true)) {
    actual(s);
    check(s.run_id === header.run_id && arms.includes(s.arm) && s.host_pid === header.host_pid &&
      positive(s.observer_pid) && s.qpc_hz === header.qpc_hz && positive(s.qpc) &&
      (!pid || s.observer_pid === pid) &&
      ![header.host_pid, runs.closed.pid, runs.pair.sibling_pid].includes(s.observer_pid),
    'foreign observer identity');
    pid = s.observer_pid;
    if (s.kind === 'gap') {
      gaps(s.arm + ': observer gap ' + s.reason);
      continue;
    }
    const idx = expected.indexOf(s.arm + '/' + s.stage);
    check(s.kind === 'boundary' && idx > last && s.qpc > time, 'observer phase or time reversal');
    const r = runs[s.arm];
    check(positive(s.observed_qpc) && s.observed_qpc >= s.qpc && s.observed_qpc > observed &&
      (s.stage === 'end' ? s.error == null : s.pid === r.pid && s.handle === r.handle &&
        s.sibling_pid === r.sibling_pid && s.sibling_handle === r.sibling_handle) &&
      (s.stage !== 'start' || s.qpc === r.start_qpc) && (s.stage !== 'stop' || s.qpc === r.end_qpc),
    'observer boundary does not match runner');
    if (idx !== last + 1) gaps(s.arm + ': missed observer boundary');
    if (pending && idx === last + 1) {
      const {arm, phase, lo, hi} = pending;
      const windows = recoveryWindows.get(arm) ?? {};
      windows[phase] = {lo, hi:Math.min(hi,s.qpc)};
      recoveryWindows.set(arm,windows);
    }
    pending = null;
    // The C2 runner holds "before" for >=1s before opening, and
    // "post-close" for >=2s after recording ownership_after. Only the
    // second post-close second is sampled by the independent observer.
    // Do not extrapolate a wider quiet interval from a delayed poll.
    if (s.stage === 'before' || s.stage === 'post-close') {
      const before = s.stage === 'before';
      check(before ? s.qpc >= r.ownership_before.qpc && s.qpc < r.start_qpc :
        s.qpc >= r.ownership_after.qpc && s.qpc > r.end_qpc,
      s.arm + ': resource boundary outside runner lifecycle');
      const hz = r.qpc_hz;
      pending = {arm:s.arm, phase:before ? 'before' : 'after_close',
        lo:Math.max(s.observed_qpc, before ? s.qpc : s.qpc + hz),
        hi:before ? Math.min(r.start_qpc, s.qpc + hz) : s.qpc + 2 * hz,
      };
    }
    last = idx;
    time = s.qpc;
    observed = s.observed_qpc;
  }
  if (last !== expected.length - 1) gaps('missing observer or terminal boundary');
  return {pid, adapter: null, recoveryWindows};
}

function bind(s, header, runs, observation) {
  actual(s);
  check(s.run_id === header.run_id && arms.includes(s.arm), 'foreign observer run/arm');
  const row = runs[s.arm];
  check(positive(s.observer_pid) && (!observation.pid || observation.pid === s.observer_pid) &&
    ![header.host_pid, runs.closed.pid, runs.pair.sibling_pid].includes(s.observer_pid),
  s.arm + ': different observer');
  observation.pid = s.observer_pid;
  if (s.adapter != null) {
    check(/^luid_0x[0-9a-f]{8}_0x[0-9a-f]{8}$/.test(s.adapter) &&
      (!observation.adapter || observation.adapter === s.adapter), s.arm + ': changed adapter');
    observation.adapter = s.adapter;
  }
  check(s.qpc_hz === row.qpc_hz && positive(s.pid) &&
    (s.pid === row.pid || (s.arm === 'pair' && s.pid === row.sibling_pid)),
  s.arm + ': foreign observer PID/clock');
  return row;
}

// Reject wrong generation and unobserved/aliased input receipts, preserving
// ambiguity from the duplication API instead of calling it a slow visible frame.
export async function displays(dir, header, runs, result, observation = {}) {
  const states = new Map(), generations = new Map();
  for await (const s of records(join(dir, 'display.jsonl'), true)) {
    const row = bind(s, header, runs, observation);
    const key = s.arm + '/' + s.pid;
    const primary = s.pid === row.pid;
    const screen = primary ? row.visual?.display : row.visual?.sibling;
    const activity = primary ? row.activity : row.sibling_activity;
    const last = states.get(key) ?? {times: [], intervals: [], clicks: [], keys: [], drops: 0,
      keyById:new Map(activity.keys.map(e => [e.id,e])),
      clickById:new Map(activity.clicks.map(e => [e.id,e])),
      events: new Set(), tokens:[], first: s.present_qpc, previous: null};
    const editor = primary ? row.editor_hwnd : row.sibling_editor_hwnd;
    check(s.source === 'DXGI_OUTDUPL_FRAME_INFO.LastPresentTime' && s.host_pid === header.host_pid &&
      s.adapter && positive(s.child_hwnd) && natural(s.marker_event) && natural(s.marker_kind) &&
      s.marker_kind <= 3 && (s.marker_kind === 0) === (s.marker_event === 0) &&
      screens.includes(s.arm) && screen?.final && positive(s.generation) &&
      s.wgc_generation === screen.final.generation && positive(s.editor_hwnd) &&
      s.editor_hwnd === editor && s.dock_hwnd === screen.final.surface && positive(s.seq) && positive(s.child_qpc) &&
      positive(s.present_qpc) && positive(s.accumulated_frames) &&
      s.child_qpc <= s.present_qpc && s.child_qpc >= row.start_qpc &&
      s.present_qpc <= row.end_qpc && positive(s.width) && positive(s.height), key + ': marker binding');
    if (!last.previous) {
      check(s.generation > (generations.get(s.pid) ?? 0), key + ': reused marker attachment');
      generations.set(s.pid, s.generation);
    }
    if (s.width !== 1920 || s.height !== 1080) result.gap(key + ': non-1080p capture surface');
    if (last.previous) {
      const dt = s.present_qpc - last.previous.present_qpc;
      check(s.generation === last.previous.generation && generations.get(s.pid) === s.generation &&
        s.child_hwnd === last.previous.child_hwnd && s.marker_event >= last.previous.marker_event &&
        (s.marker_event !== last.previous.marker_event || s.marker_kind === last.previous.marker_kind) &&
        s.seq > last.previous.seq && s.child_qpc > last.previous.child_qpc && dt > 0,
        key + ': stale frame, duplicate marker or clock reversal');
      last.intervals.push(dt);
      if (dt * 30 > s.qpc_hz) ++last.drops;
    }
    if (s.accumulated_frames !== 1) {
      result.gap(key + ': ambiguous desktop accumulation');
      last.ambiguous = true;
    }
    last.times.push(1000 * (s.present_qpc - s.child_qpc) / s.qpc_hz);
    const prevEvent = last.previous?.marker_event ?? 0;
    check((s.marker_event !== prevEvent) === (s.input_id != null), key + ': missing or repeated event');
    if (s.input_qpc != null || s.input_kind != null || s.input_id != null) {
      const click = s.input_kind === 'click';
      const host = (click ? last.clickById : last.keyById).get(s.input_id);
      check((click ? s.input_source === 'wm_lbuttondown' :
        s.input_kind === 'key' && ['wire','wm_keydown'].includes(s.input_source)) &&
        s.input_source === [null,'wire','wm_keydown','wm_lbuttondown'][s.marker_kind] &&
        positive(s.input_id) && s.input_id === s.marker_event && host && !last.events.has(s.input_id) && host.qpc >= row.start_qpc &&
        host.qpc <= s.child_qpc && (s.input_qpc == null || s.input_qpc === host.qpc),
      key + ': invalid input receipt');
      last.events.add(s.input_id);
      last[s.input_kind === 'click' ? 'clicks' : 'keys'].push(
        1000 * (s.present_qpc - host.qpc) / s.qpc_hz);
    }
    last.tokens.push(s.seq, s.child_qpc, s.marker_event, s.marker_kind, s.present_qpc);
    last.previous = s;
    states.set(key, last);
  }
  const summaries = {};
  for (const arm of screens) {
    const row = runs[arm];
    const receipts = await wgc(dir, row, states, result);
    for (const pid of arm === 'pair' ? [row.pid, row.sibling_pid] : [row.pid]) {
      const key = arm + '/' + pid;
      const state = states.get(key);
      if (!state) {
        summaries[key] = {wgc:receipts[key] ?? null};
        result.gap(key + ': no independent OS-visible frames');
        continue;
      }
      const {times, intervals, clicks, keys, drops, previous, first} = state;
      const paint = quantiles(times), click = quantiles(clicks), keyboard = quantiles(keys);
      summaries[key] = {wgc:receipts[key] ?? null, paint_to_desktop_ms: paint, click_ms: click, key_ms: keyboard,
        intervals: intervals.length, drops};
      if (previous.present_qpc - first < 60 * row.qpc_hz)
        result.gap(key + ': less than 60s of independent frames');
      const activity = pid === row.pid ? row.activity : row.sibling_activity;
      if (!click || !keyboard || click.n !== activity.clicks.length || keyboard.n !== activity.keys.length)
        result.gap(key + ': missing host input/desktop correlation');
      if (paint.p95 > 100 || paint.max > 250 || click?.p95 > 150 || keyboard?.p95 > 100 ||
          drops * 20 > intervals.length) {
        if (state.ambiguous) result.gap(key + ': display limit inconclusive due to accumulation');
        else result.fail(key + ': display latency/drop limit');
      }
    }
  }
  // The observer cannot establish source capture cadence or real OS stimulus
  // completeness by itself, regardless of the count of successful desktop reads.
  result.gap('direct-draw/Floating controls, physical input and capture-stop controls not established');
  return summaries;
}

function checkGrowth(name, warm, last, result) {
  for (const key of ['private_bytes','gpu_bytes']) {
    if (!positive(warm[key]) || !natural(last[key])) result.gap(name + ': unmeasured ' + key);
    else if (BigInt(last[key]) * 100n >= BigInt(warm[key]) * 105n)
      result.fail(name + ': steady growth >= 5% ' + key);
  }
}

function boundSnapshot(s, window) {
  return window && s.scheduled_qpc >= window.lo && s.read_end_qpc < window.hi;
}

// Per-arm snapshots, not a leak/soak verdict. A small finite delta does
// not establish that the same HWNDs or allocations survived or retired.
function recovery(name, stats, windows, result) {
  const base = stats?.base, after = stats?.last;
  const bound = base && after?.phase === 'after_close' &&
    boundSnapshot(base,windows?.before) && boundSnapshot(after,windows?.after_close);
  const out = {};
  if (!bound) result.gap(name + ': no lifecycle-bound before/after-close observations');
  for (const field of ['private_bytes', 'gpu_bytes', 'handles', 'hwnds', 'leases', 'textures']) {
    if (!bound || !natural(base[field]) || !natural(after[field])) {
      out[field] = {status:'NotRun'};
      if (bound) result.gap(name + ': missing cleanup counter ' + field);
      continue;
    }
    const delta = after[field] - base[field], abs = Math.abs(delta);
    const ok = field === 'handles' ? 20n * BigInt(abs) <= BigInt(base.handles) :
      field.endsWith('_bytes') ? abs <= 32 * mib : abs === 0;
    out[field] = {status:ok ? 'WithinBudget' : 'Fail',before:base[field],after:after[field],delta};
    if (!ok) result.fail(name + ': not reclaimed: ' + field);
  }
  return out;
}

// Rebuild the observer's totals from stable process identities. PDH values
// from different engines or different graphics adapters are not additive.
function validateGroup(s, row, header, processes) {
  const pids = [header.host_pid, row.pid];
  if (two(s.arm)) pids.push(row.sibling_pid);
  check(s.pid === row.pid && Array.isArray(s.processes) && pids.length === s.processes.length &&
    positive(s.scheduled_qpc) && s.scheduled_qpc <= s.qpc && positive(s.read_end_qpc) &&
    s.read_end_qpc >= s.qpc, s.arm + ': process group or timing');
  const fields = ['cpu_100ns', 'handles', 'private_bytes', 'working_set_bytes'];
  for (const [i,p] of s.processes.entries()) {
    actual(p);
    const last = processes.get(p.pid);
    check(p.pid === pids[i] && typeof p.born_100ns === 'string' && /^[1-9]\d*$/.test(p.born_100ns) &&
      fields.every(k => natural(p[k])) && (!last || (p.born_100ns === last.born_100ns &&
        p.cpu_100ns >= last.cpu_100ns)), s.arm + ': reused PID or reversed CPU time');
    processes.set(p.pid, p);
  }
  for (const k of fields)
    check(s[k] === s.processes.reduce((n,p) => n+p[k], 0), s.arm + ': wrong process sum ' + k);
  if (s.gpu_bytes != null) {
    const instances = pids.map(p => 'pid_' + p + '_' + s.adapter + '_phys_0');
    check(s.adapter && instances.every(k => s.gpu_shared?.[k] === 0 && natural(s.gpu_dedicated?.[k])) &&
      [s.gpu_shared,s.gpu_dedicated].every(m => Object.keys(m).length === pids.length) &&
      instances.reduce((n,k) => n+s.gpu_dedicated[k], 0) === s.gpu_bytes,
    s.arm + ': unverified memory or double-counted shared bytes');
  }
  if (s.gpu_percent == null) return;
  const units = new Map(), seen = new Set(), covered = new Set();
  check(s.adapter && s.gpu_engines, s.arm + ': missing GPU engine sources');
  for (const [name,value] of Object.entries(s.gpu_engines)) {
    const parts = /^pid_(\d+)_(luid_0x[0-9a-f]{8}_0x[0-9a-f]{8})_phys_(\d+)_eng_(\d+)_engtype_.+$/.exec(name);
    check(parts && pids.includes(+parts[1]) && parts[2] === s.adapter && Number.isFinite(value) &&
      value >= 0 && value <= 100, s.arm + ': wrong GPU engine attribution');
    const key = +parts[3] + '/' + +parts[4];
    const processUnit = +parts[1] + '/' + key;
    check(!seen.has(processUnit), s.arm + ': duplicate GPU engine');
    seen.add(processUnit);
    covered.add(+parts[1]);
    units.set(key, (units.get(key) ?? 0) + value);
  }
  check(covered.size === pids.length && Math.abs(Math.max(...units.values()) - s.gpu_percent) < 1e-8,
    s.arm + ': wrong GPU use');
}

// The Windows worker reads counters after dequeuing a scheduled request. Its
// phase label describes the request, not when the counters were measured.
function inArmRead(s, row) {
  return s.scheduled_qpc >= row.start_qpc && s.read_end_qpc <= row.end_qpc &&
    s.read_end_qpc - s.scheduled_qpc <= row.qpc_hz;
}

export async function resources(dir, header, runs, result, observation = {}) {
  const states = new Map(), processes = new Map();
  for await (const s of records(join(dir, 'resources.jsonl'), true)) {
    const row = bind(s, header, runs, observation);
    validateGroup(s, row, header, processes);
    // The current independent sampler never enumerates leases or textures.
    // Ownership receipts and GPU byte counters cannot manufacture these.
    check(s.leases == null && s.textures == null && (s.hwnds == null || natural(s.hwnds)),
      s.arm + ': unsupported lifetime counter or invalid HWND count');
    const key = s.arm;
    const stats = states.get(key) ?? {cpu: [], gpu: [], last: null, steady: null, base: null, warm: null};
    check(positive(s.qpc) && natural(s.cpu_100ns) && positive(s.private_bytes) &&
      positive(s.working_set_bytes) && positive(s.handles) &&
      (s.gpu_percent === null || (Number.isFinite(s.gpu_percent) && s.gpu_percent >= 0 &&
        s.gpu_percent <= 100)) && (s.gpu_bytes === null || natural(s.gpu_bytes)) &&
      ['before', 'ramp', 'warm', 'steady', 'after_close'].includes(s.phase), key + ': resource samples');
    if (['ramp','warm','steady'].includes(s.phase)) {
      const sec = (s.scheduled_qpc - row.start_qpc) / row.qpc_hz;
      check(sec >= 1 && s.phase === (sec < 30 ? 'ramp' : sec < 31 ? 'warm' : 'steady'),
        key + ': invalid warmup timing');
      if ((!stats.last || stats.last.phase === 'before') ? sec !== 1 :
        s.scheduled_qpc !== stats.last.scheduled_qpc + row.qpc_hz)
        result.gap(key + ': missed resource schedule');
    }
    if (s.read_end_qpc - s.scheduled_qpc > row.qpc_hz)
      result.gap(key + ': late resource observation');
    if (stats.last) {
      check(s.qpc > stats.last.qpc && s.cpu_100ns >= stats.last.cpu_100ns &&
        stats.last.phase !== 'after_close', key + ': resource clock or sequence');
      if (s.phase === 'steady') {
        const prev = stats.last;
        if ((prev.phase === 'warm' || prev.phase === 'steady') && inArmRead(prev,row) &&
          inArmRead(s,row) && s.scheduled_qpc === prev.scheduled_qpc + row.qpc_hz &&
          prev.read_end_qpc <= s.qpc && s.qpc - prev.qpc <= 2 * row.qpc_hz) {
          stats.cpu.push((s.cpu_100ns - prev.cpu_100ns) / 1e5 * s.qpc_hz / (s.qpc - prev.qpc));
          if (s.gpu_percent != null) stats.gpu.push(s.gpu_percent);
          stats.steady = s;
        } else {
          result.gap(key + ': no adjacent, in-arm steady resource interval');
        }
      }
    }
    if (s.phase === 'ramp') check(!stats.warm && !stats.steady, key + ': late ramp');
    if (s.phase === 'before') {
      check(!stats.last, key + ': duplicated baseline');
      stats.base = s;
    }
    if (s.phase === 'warm') {
      check(!stats.warm && !stats.steady, key + ': misplaced warm sample');
      stats.warm = s;
    }
    stats.last = s;
    states.set(key, stats);
  }
  const summary = {};
  for (const arm of arms) {
    const stats = states.get(arm);
    const close = recovery(arm,stats,observation.recoveryWindows?.get(arm),result);
    summary[arm] = {recovery:close};
    if (!stats?.cpu.length) {
      result.gap(arm + ': no independent resource series');
      continue;
    }
    if (!stats.warm || !stats.base || stats.last.phase !== 'after_close')
      result.gap(arm + ': missing baseline, warmup or recovery window');
    if (stats.gpu.length !== stats.cpu.length || stats.steady.gpu_bytes == null ||
      stats.steady.textures == null) result.gap(arm + ': incomplete GPU or texture accounting');
    if (header.seconds !== 1800 || stats.cpu.length < 1769) result.gap(arm + ': no full resource soak');
    else if (stats.warm && inArmRead(stats.warm,runs[arm])) checkGrowth(arm, stats.warm, stats.steady, result);
    const cpu = quantiles(stats.cpu);
    const gpu = quantiles(stats.gpu);
    summary[arm] = {recovery:close, cpu, mean: stats.cpu.reduce((a,b) => a+b, 0) / cpu.n, gpu,
      private_bytes: stats.steady.private_bytes, gpu_bytes: stats.steady.gpu_bytes};
  }
  for (const arm of screens) {
    const s = summary[arm], f = summary[two(arm) ? 'floating2' : 'floating'];
    if (!s?.cpu || !f?.cpu) continue;
    if (s.mean - f.mean > 10 || s.cpu.p95 - f.cpu.p95 > 15)
      result.fail(arm + ': process-tree CPU delta');
    if (s.gpu && f.gpu && s.gpu.p95 - f.gpu.p95 > 10) result.fail(arm + ': GPU delta');
    for (const field of ['private_bytes', 'gpu_bytes']) {
      if (natural(s[field]) && natural(f[field]) && s[field] - f[field] > 256 * mib)
        result.fail(arm + ': ' + field + ' delta');
    }
  }
  result.gap('no independently verified GPU allocation lifetime or leak negative control');
  return summary;
}
