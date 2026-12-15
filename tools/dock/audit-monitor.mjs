// RF #1242: independent, read-only reconciliation of C1.7/C2.2 monitor
// controls. No latency gate, synthetic click, absolute OS setting change,
// or inference that every frame, every plugin or WASAPI was measured.
import { lstat } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual as same } from 'node:util';
import { check, digest, inputDeviceMatches, natural, positive, records } from './native-common.mjs';

const number = n => Number.isSafeInteger(n) && n >= -32768 && n <= 32767;
const pair = p => Array.isArray(p) && p.length === 2 && p.every(number);
const size = ([x,y,r,b]) => [r-x,b-y];
const rect = r => Array.isArray(r) && r.length === 4 && r.every(number) && size(r).every(positive);
const area = (a,b) => Math.max(0,Math.min(a[2],b[2])-Math.max(a[0],b[0])) *
  Math.max(0,Math.min(a[3],b[3])-Math.max(a[1],b[1]));
const covers = (a,b) => area(a,b) === (b[2]-b[0])*(b[3]-b[1]);
const hex = (v,n) => '0x' + v.toString(16).padStart(n,'0');
const extra = new Map([[6,'WM_ACTIVATE'],[7,'WM_SETFOCUS'],[8,'WM_KILLFOCUS'],[28,'WM_ACTIVATEAPP'],
  [32,'WM_SETCURSOR'],[132,'WM_NCHITTEST'],[135,'WM_GETDLGCODE'],[533,'WM_CAPTURECHANGED']]);

function measured(v) {
  if (v === null || typeof v !== 'object') return;
  check(!v.synthetic && !v.mock && !v.fallback && !v.simulated && !v.native_dock_pass && !v.docked,
    'synthetic or promoted observation');
  for (const child of Object.values(v)) measured(child);
}

function inputs(rows, editor) {
  const result = [];
  for (const [i,r] of rows.entries()) {
    const id = Number(r.msg_id);
    check(r.seq === i && positive(r.t_ms) && r.hwnd === editor && positive(id) && r.msg_id === hex(id,4),
      'invalid raw input source or sequence');
    if (extra.has(id) && r.msg === extra.get(id)) continue;
    if (id === 512 && r.msg === 'WM_MOUSEMOVE' && r.wp === hex(0,8)) continue;
    check((id === 513 && r.msg === 'WM_LBUTTONDOWN') || (id === 514 && r.msg === 'WM_LBUTTONUP'),
      'unexpected child action');
    result.push(r);
  }
  return result;
}

function layout(l, initial, mode, step, shape, marker) {
  const original = initial.monitors;
  const {monitors,active,dpi,client,outer,source,visible,container_client:c,editor_client:e,origin} = l;
  const mixed = mode === 'monitor-mixed', plug = mode === 'monitor-plug';
  const dual = mixed || mode === 'monitor-move' || (plug && step === 'change');
  const second = dual && !plug && !['base','return'].includes(step);
  const spans = ['span','resize'].includes(step);
  check(Array.isArray(monitors) && monitors.length === (dual ? 2 : 1) &&
    monitors.every(r => rect(r) && size(r)[0] >= 1280 && size(r)[1] >= 800) &&
    same(monitors[0].slice(0,2),[0,0]) && same(monitors[0],original[0]) &&
    (!dual || (!area(...monitors) && (plug || same(monitors,original)))) &&
    (!mixed || (monitors[1][0] === monitors[0][2] && monitors[1][1] === 0)),
    'monitor inventory or virtual origin');
  const requested = step === 'resize' ? [704,512] : [640,480];
  check([client,outer,source,visible,c,e].every(rect) && covers(outer,client) && covers(outer,source) &&
    covers(source,c) && covers(source,visible) && same(size(source),requested) && area(c,e) > 0 &&
    (same(size(e),requested) || same(e,c) || (step !== 'resize' && same(size(e),size(initial.editor_client)))) &&
    same(origin,[e[0]-c[0],e[1]-c[1]]) && same(size(client),shape) &&
    shape[0] >= 192 && shape[0] <= 1280 && shape[1] >= 96 && shape[1] <= 960,
    'clipped source or wrong physical grid');
  // The captured border can be the HWND or the compositor's visible
  // frame. Do not infer the expected offset from the marker being tested.
  const bounds = [source,visible].filter(r => same(size(r),shape));
  check(bounds.length && bounds.every(b => marker.every((n,i) => n === e[i]+8-b[i])) &&
    origin.every((n,i) => n >= 0 && n+[136,24][i] <= size(c)[i]),
    'WGC crop or 4x2 grid differs from physical source');
  const expected = monitors[Number(second)];
  check(same(expected,active) &&
    dpi === ((mode === 'monitor-dpi' && step === 'change') || (mixed && second) ? 144 : 96),
    'unexpected active display or scale');
  for (const r of [outer,client,source,e]) {
    check(spans ? area(monitors[0],r) > 0 && area(active,r) > area(monitors[0],r) &&
      area(active,r)+area(monitors[0],r) === size(r)[0]*size(r)[1] : covers(active,r),
    'not on required display or not spanning');
  }
  return !covers(c,e);
}

function transition(m, previous, mode, qpc) {
  const {transition:t,old,first} = m;
  if (!previous) {
    check(old === null && t === null,'unexpected initial route');
    return qpc;
  }
  const events = t?.messages, epoch = previous.first.epoch;
  check(Array.isArray(events) && events.length === 5 && events.every(natural) &&
    events[mode === 'monitor-plug' ? 1 : mode === 'monitor-dpi' ? 0 : 3] > 0 &&
    (previous.layout.dpi === m.layout.dpi || events[0] > 0) &&
    positive(t.first_event_qpc) && positive(t.cleared_qpc) &&
    qpc < t.first_event_qpc && t.first_event_qpc <= t.cleared_qpc &&
    same(t.new_grid, first.grid) && old?.retired === epoch && first.epoch > epoch &&
    old.rejected_frames === 1 && old.route_accepted === false,
  'missing OS transition, clear or stale route rejection');
  return t.cleared_qpc;
}

function gesture(edge,row,layout,marker,down,last) {
  const {client,screen,wire,child,input_qpc} = edge;
  check(edge.hardware === false && edge.input_origin === 'injected-sendinput' && edge.origin_id === 2 &&
    inputDeviceMatches(down ? 0x201 : 0x202,edge.device_type) && edge.held === down &&
    positive(input_qpc) && input_qpc > last &&
    [client,screen,wire,child].every(pair) && client.every((v,i) =>
      v >= 0 && v < size(layout.client)[i] && screen[i] === v + layout.client[i] &&
      child[i] === v+8-marker[i] && wire[i] === child[i]+layout.origin[i] &&
      wire[i] >= 0 && wire[i] < size(layout.container_client)[i]),
  'injected pointer or signed screen/client/child mapping');
  const [x,y] = child, [w,h] = size(layout.editor_client);
  check(Math.abs(4*x-3*w) <= w/2 && Math.abs(2*y-h) <= h/2 &&
    row && row.seq === edge.child_seq && row.msg_id === (down ? '0x0201' : '0x0202') &&
    row.lp === hex(x+y*65536,8) && row.wp === hex(Number(down),8),
  'child target, button, LPARAM or ordinal');
  return input_qpc;
}

export function monitor(rows, raw) {
  measured(rows); measured(raw);
  const id = rows[0]?.metrics, mode = id?.mode;
  check(['monitor-dpi','monitor-plug','monitor-move','monitor-mixed'].includes(mode),'unknown mode');
  const steps = mode === 'monitor-mixed' ? ['base','second','span','resize','return'] : ['base','change','return'];
  const keys = ['identity',...steps,'cleanup'];
  check(rows.length === keys.length && rows.every((r,i) =>
    r.sub === keys[i] && r.verdict === 'Pass' && r.requirement === 'Required' &&
    (i === 0 || i === keys.length-1 ? r.case === 'VST3' : r.case === 'C1.7' && r.runtime === 'Attached')),
  'missing, duplicate, failed or interrupted stage');
  const hashes = [id.runner_sha256,id.fixture_sha256,id.exe_sha256], b = rows[1].metrics;
  check(id.abi === 'vst3' && id.native_dock_pass === false && hashes.every(digest) &&
    new Set(hashes).size === 3 && positive(id.host_pid) && positive(b.pid) && b.pid !== id.host_pid &&
    positive(b.qpc_hz) && [b.editor,b.container,b.layout.dock].every(positive) &&
    new Set([b.editor,b.container,b.layout.dock]).size === 3 &&
    natural(b.session?.slot) && natural(b.session?.generation) &&
    Array.isArray(b.handle) && b.handle.length === 2 && b.handle.every(natural),'identity');
  const rawClicks = inputs(raw,b.editor);
  let previous, qpc = 0, event = 0, seq = 0;
  const clipped = [], transitions = [];
  for (const [i,step] of steps.entries()) {
    const m = rows[i+1].metrics, {first,edges,layout:l} = m;
    check(['pid','editor','container','session','handle','qpc_hz'].every(k => same(m[k],b[k])) &&
      l.dock === b.layout.dock && Array.isArray(edges) && edges.length === 2 &&
      positive(first.epoch) && pair(first.marker) && first.marker.every(natural) &&
      first.marker[0] <= 64 && first.marker[1] <= 80,'fixture or marker changed');
    if (layout(l,b.layout,mode,step,first.grid,first.marker)) clipped.push(step);
    qpc = transition(m,previous,mode,qpc);
    let copied = 0;
    for (const edge of [null,...edges]) {
      if (edge) {
        qpc = gesture(edge,rawClicks[event],l,first.marker,event % 2 === 0,qpc);
        ++event;
      }
      const v = edge ? edge.view : first, t = v.wgc, o = v.display;
      check(positive(v.anchor) && v.anchor >= qpc && positive(t.qpc) && t.qpc >= v.anchor &&
        positive(o.qpc) && o.qpc >= t.qpc && t.child === b.editor && t.event === event &&
        t.kind === (event ? 3 : 0) && positive(t.generation) && t.generation === b.first.wgc.generation &&
        v.epoch === first.epoch && positive(t.seq) && t.seq > seq && positive(v.seq) && v.seq > copied &&
        same(v.marker,first.marker) && same(v.grid,first.grid),'stale, redrawn or foreign frame');
      check(o.source === 'independent-screen-pixels' && positive(o.pid) && ![id.host_pid,b.pid].includes(o.pid) &&
        o.dock === l.dock && o.dpi === l.dpi && same(o.client,l.client) &&
        same(o.marker,v.marker) && same(o.token,t),'independent screen identity or token');
      qpc = o.qpc; seq = t.seq; copied = v.seq;
    }
    if (previous) {
      const delta = t => (t-m.transition.first_event_qpc)*1000/m.qpc_hz;
      transitions.push({step,clear_observed_ms:delta(m.transition.cleared_qpc),
        first_verified_ms:delta(first.display.qpc)});
    }
    previous = m;
  }
  const c = rows.at(-1).metrics.cleanup;
  check(rawClicks.length === event && natural(c?.ms) && c.closed_once === true &&
    c.destroyed === true && c.lease_retired === true && c.pid_gone === true,
  'extra pointer or incomplete cleanup');
  return {verdict:'MonitorControlsObserved',mode,stages:steps.length,input_edges:event,
    marker_offset_error_px:[0,0],pointer_error_px:[0,0],clipped_editor_stages:clipped,transitions,
    every_refresh:'NotRun',device_xrun:'NotRun',native_dock_pass:false};
}

async function load(dir,file,limit) {
  const path = join(dir,file), rows = [];
  try {
    const stat = await lstat(path);
    check(stat.isFile() && stat.size <= 4*1024*1024,'source bounds');
    for await (const row of records(path)) {
      check(rows.length < limit,'too many records');
      rows.push(row);
    }
  } catch { throw Error(file + ': missing, malformed or oversized'); }
  return rows;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length === 3,'usage: node tools/dock/audit-monitor.mjs DIR');
    const dir = process.argv[2];
    console.log(JSON.stringify(monitor(await load(dir,'functional.jsonl',7),
      await load(dir,'child-input.jsonl',16384))));
  } catch (e) {
    console.error(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,
      reason:e.constructor === Error ? e.message : 'invalid evidence shape'}));
    process.exitCode = 1;
  }
}
