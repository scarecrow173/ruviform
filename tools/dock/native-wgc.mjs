// Join a copy of the optical marker read from WGC to its independent
// desktop observation. WGC paint timestamps alone are never visibility.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { actual, check, digest, natural, positive, quantiles, records } from './native-common.mjs';

function route(row, pid, display) {
  const primary = pid === row.pid;
  const screen = primary ? row.visual.display : row.visual.sibling;
  return {screen, display, matched:0, missing:0, paint:[], last:null, marker:null, next:0,
    arrivals:[], intervals:[], position:0, excluded:0, lastCapture:null};
}

async function* sidecar(dir, row, kind, result) {
  const name = row.arm + '.' + kind + '.jsonl';
  const file = row.visual[kind + '_file'];
  const hash = row.visual[kind + '_sha256'];
  if (file == null && hash == null) {
    result.gap(row.arm + ': no ' + kind + ' sidecar');
    return;
  }
  check(file === name && digest(hash), name + ': incorrect file binding');
  const h = createHash('sha256');
  for await (const s of records(join(dir, name), false, h)) {
    actual(s);
    check(s.arm === row.arm && s.run_id === row.run_id && s.qpc_hz === row.qpc_hz &&
      positive(s.seq) && positive(s.width) && positive(s.height) && positive(s.capture_qpc) &&
      s.capture_qpc <= row.end_qpc, name + ': wrong capture identity, clock or size');
    yield s;
  }
  check(h.digest('hex') === hash, name + ': digest mismatch');
}

async function arrivals(dir, row, legs, result) {
  for await (const s of sidecar(dir, row, 'arrival', result)) {
    const leg = legs.get(s.pid);
    check(leg && s.capture_qpc >= row.start_qpc && s.wgc_generation === leg.screen.final.generation &&
      s.dock_hwnd === leg.screen.final.surface, row.arm + ': foreign WGC arrival');
    const previous = leg.lastCapture;
    if (previous) {
      check(s.seq > previous.seq && s.capture_qpc > previous.capture_qpc,
        row.arm + ': duplicate or reversed WGC arrival');
      if (s.seq !== previous.seq + 1) result.gap(row.arm + ': missing WGC capture sequence');
      // Same reciprocal consecutive-frame intervals and >240Hz noise cap
      // as the original C1.3 fps_interval_stats, including quantile convention.
      const fps = row.qpc_hz / (s.capture_qpc - previous.capture_qpc);
      if (fps <= 240) leg.intervals.push(fps);
      else ++leg.excluded;
    }
    if (s.width !== 1920 || s.height !== 1080) result.gap(row.arm + ': WGC size outside 1080p');
    leg.arrivals.push(s.seq, s.capture_qpc, s.width, s.height);
    leg.lastCapture = s;
  }
}

function compareArrival(s, leg, row, result) {
  if (s.capture_qpc < row.start_qpc || !leg.arrivals.length) {
    result.gap(row.arm + ': WGC presentation outside capture record');
    return;
  }
  const a = leg.arrivals;
  while (leg.position < a.length && a[leg.position] < s.seq) leg.position += 4;
  const i = leg.position;
  check(a[i] === s.seq && a[i+1] === s.capture_qpc && a[i+2] === s.width && a[i+3] === s.height,
    row.arm + ': WGC presentation not bound to capture');
  leg.position += 4;
}

function match(leg, frame, key, result) {
  const t = frame.token;
  if (t == null) {
    ++leg.missing;
    result.gap(key + ': WGC marker not decoded');
    return;
  }
  actual(t);
  const previous = leg.marker;
  check(positive(t.child) && positive(t.generation) && positive(t.seq) && positive(t.qpc) &&
    natural(t.event) && natural(t.kind) && t.kind <= 3 && (t.kind === 0) === (t.event === 0) &&
    t.qpc <= frame.capture_qpc, key + ': WGC token binding');
  if (previous) {
    check(t.generation === previous.generation && t.child === previous.child &&
      t.event >= previous.event && (t.event !== previous.event || t.kind === previous.kind) &&
      ((t.seq > previous.seq && t.qpc > previous.qpc) ||
       (t.seq === previous.seq && t.qpc === previous.qpc && t.event === previous.event)),
    key + ': WGC marker reversal');
  }
  leg.marker = t;
  if (!leg.display) return;

  // A single token can be painted several times. Match its earliest WGC
  // occurrence only. Compact records: child seq, QPC, event, kind, DXGI QPC.
  const {previous: visible, tokens} = leg.display;
  check(t.child === visible.child_hwnd && t.generation === visible.generation,
    key + ': foreign child or attachment');
  while (leg.next < tokens.length && tokens[leg.next] < t.seq) leg.next += 5;
  const i = leg.next;
  if (tokens[i] !== t.seq) return;
  check(tokens[i+1] === t.qpc && tokens[i+2] === t.event && tokens[i+3] === t.kind &&
    frame.capture_qpc <= tokens[i+4] && frame.submit_qpc <= tokens[i+4], key + ': inconsistent WGC/desktop receipt');
  if (frame.paint_qpc > tokens[i+4]) result.gap(key + ': ambiguous paint completion time');
  else ++leg.matched;
  leg.next += 5;
}

export async function wgc(dir, row, states, result) {
  const pids = row.arm === 'pair' ? [row.pid, row.sibling_pid] : [row.pid];
  const key = pid => row.arm + '/' + pid;
  const legs = new Map(pids.map(pid => [pid, route(row, pid, states.get(key(pid)))]));
  await arrivals(dir, row, legs, result);
  for await (const s of sidecar(dir, row, 'wgc', result)) {
    const leg = legs.get(s.pid);
    const name = key(s.pid);
    check(leg && s.wgc_generation === leg.screen.final.generation &&
      s.dock_hwnd === leg.screen.final.surface && positive(s.submit_qpc) && positive(s.paint_qpc) &&
      s.submit_qpc >= row.start_qpc && s.submit_qpc <= s.paint_qpc &&
      s.capture_qpc <= s.paint_qpc && s.paint_qpc <= row.end_qpc &&
      s.paint_qpc >= row.start_qpc, name + ': foreign WGC frame, generation or clock');
    if (leg.last)
      check(s.seq > leg.last.seq && s.capture_qpc >= leg.last.capture_qpc &&
        s.paint_qpc > leg.last.paint_qpc, name + ': duplicate or reversed WGC receipt');
    if (s.width !== 1920 || s.height !== 1080) result.gap(name + ': WGC size outside 1080p');
    if (s.capture_qpc < row.start_qpc || (s.token && s.token.qpc < row.start_qpc))
      result.gap(name + ': WGC startup image outside observation');
    compareArrival(s, leg, row, result);
    leg.paint.push(1000 * (s.paint_qpc - s.capture_qpc) / row.qpc_hz);
    match(leg, s, name, result);
    leg.last = s;
  }
  const summaries = {};
  for (const [pid, leg] of legs) {
    const name = key(pid);
    const values = leg.intervals.sort((a,b) => a - b);
    const at = p => values[Math.floor(values.length * p / 100)] ?? null;
    const fps = {n:values.length, excluded:leg.excluded, p5:at(5), p50:at(50), p95:at(95)};
    if (!values.length || leg.lastCapture.capture_qpc - leg.arrivals[1] < 60 * row.qpc_hz)
      result.gap(name + ': less than 60s WGC cadence');
    else if (fps.p5 < 24 || fps.p50 < 30) result.fail(name + ': WGC capture cadence');
    if (!leg.last) {
      result.gap(name + ': no WGC path evidence');
      continue;
    }
    check(leg.last.seq === leg.screen.final.seq, name + ': WGC final sequence mismatch');
    const visible = leg.display?.tokens.length / 5;
    if (!visible || visible !== leg.matched) result.gap(name + ': incomplete WGC/desktop join');
    summaries[name] = {capture_to_paint_ms:quantiles(leg.paint), capture_fps:fps,
      matched:leg.matched, marker_missing:leg.missing};
  }
  return summaries;
}
