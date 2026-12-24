// node tools/dock/audit-native.mjs OUTPUT_DIR  |  --clap smoke.jsonl
// exit 1: invalid evidence or observed regression, 2: not a Dock acceptance.
// Read-only. A successful sub-control is not a Phase 6 decision.
import { join } from 'node:path';
import { evidenceWire } from './wire-evidence.mjs';
import { pathToFileURL } from 'node:url';
import { actual, arms, check, digest, findings, named, natural, positive, records, two } from './native-common.mjs';
import { attachEtw, compareAudio, measureAudio } from './native-audio.mjs';
import { boundaries, displays, resources } from './native-observer.mjs';

const clean = c => c?.closed_once === true && c.destroyed === true && c.pid_gone === true &&
  c.lease_retired === true && natural(c.ms);
const identity = h => [h.runner_sha256, h.fixture_sha256, h.exe_sha256 ?? h.executable_sha256];
const validHashes = h => identity(h).every(digest) && new Set(identity(h)).size === 3;

export function clapControls(rows, mode = 'current') {
  const wire = evidenceWire(mode);
  const keys = ['C5.1/identity','C5.1/floating-wgc','C5.1/audio','C5.2/relay-controls',
    'C5.1/state-reopen','C5.1/cleanup','C5.1/acceptance','C5.2/acceptance'];
  check(rows.length === keys.length && rows.every((r,i) => r.abi === 'clap' &&
    r.case + '/' + r.sub === keys[i] && !r.native_dock_pass && r.verdict !== 'Pass' &&
    !r.mock && !r.simulated && (i === 3 || !r.synthetic)), 'CLAP manifest/ABI or promotion');
  const [h, windows, audio, relay, state, cleanup, core, input] = rows;
  check(h.fixture_id === 'org.ruviform-test.clap-test-editor' &&
    h.editor_class === 'RuviformClapTestEditor' && h.wire === wire &&
    validHashes(h) && positive(h.runner_pid), 'CLAP fixture, digests or wire');
  const blue = f => Number.isFinite(f) && f >= 0.5 && f <= 1;
  check([windows.runner_pid, windows.container_pid, windows.editor_pid, state.runner_pid]
    .every(pid => pid === h.runner_pid) && windows.attach_seq === 1 &&
    windows.floating === true && windows.docked === false && positive(windows.frames) &&
    blue(windows.direct_blue) && windows.resize_width === 704 && windows.resize_height === 512 &&
    blue(windows.blue) && blue(windows.dock_blue), 'CLAP WGC identity or observed color');
  check(audio.blocks === 24 && audio.matched === 24 && audio.exact === 24 &&
    audio.substituted === 0 && audio.dropped === 0 && audio.failed === 0, 'CLAP audio receipt');
  check(relay.synthetic === true && relay.title ===
    'rvf-test-editor-attach-1|f:1,kd:0061:0041:0000,ku:0061:0041:0000',
  'CLAP synthetic control only');
  check(state.stale_rejected === true && state.initial === '5243453100000000ffffffff' &&
    state.changed === '5243453110325476efcdab89' &&
    state.reopened === state.changed && state.restored === state.initial &&
    state.title === 'rvf-test-editor-attach-2|s:76543210' &&
    state.restored_title === 'rvf-test-editor-attach-2', 'CLAP state, generation or restoration');
  check(cleanup.runner_gone === true && cleanup.windows_gone === true &&
    cleanup.wgc_stopped === true && cleanup.registered === 1 && cleanup.released === 1,
  'CLAP cleanup');
  check([core, input].every(c => c.verdict === 'NotRun' && c.native_dock_pass === false),
    'CLAP aggregate is not accepted');
  return {abi: 'clap', wire_mode: mode, controls: true, native_dock_pass: false, verdict: 'NotRun',
    not_run: ['C5.1 independent full C1/C3/C4', 'C5.2 real input, focus and popup']};
}

function impulses(row, activity) {
  const {arm} = row;
  check(positive(activity?.steps) && natural(activity.key_pairs) &&
    Array.isArray(activity.keys) && Array.isArray(activity.clicks) &&
    activity.keys.length === activity.key_pairs, arm + ': activity log');
  const entries = [...activity.keys, ...activity.clicks].sort((a,b) => a.id - b.id);
  check(entries.every((e,i) => e.id === i+1 && positive(e.qpc) && e.qpc >= row.start_qpc &&
    e.qpc <= row.end_qpc && (!i || e.qpc > entries[i-1].qpc)), arm + ': input order or clock');
  if (['closed','closed2'].includes(arm)) check(entries.length === 0, arm + ': closed editor input');
  else check(activity.keys.length > 0 && activity.clicks.length > 0, arm + ': missing key/click');
}

function ownership(row, runs) {
  const arm = row.arm;
  const n = two(arm) ? 2 : 1;
  const open = !['closed','closed2'].includes(arm);
  const dock = ['composed','resize','keys','pair'].includes(arm);
  const pids = [row.pid, row.sibling_pid].slice(0,n);
  const bits = [row.gui_mask, row.sibling_gui_mask].slice(0,n);
  check(bits.every(v => natural(v) && v <= 0xffffffff && (v & 0x11) === 1),
    arm + ': not floating-only');
  const streams = row.audio?.streams;
  const previous = Object.values(runs).at(-1);
  check(Array.isArray(streams) && streams.length === n &&
    streams.every((s,i) => typeof s.host_run === 'string' && /^\d+$/.test(s.host_run) &&
      natural(s.slot) && positive(s.attach_sequence) &&
      s.host_run === (runs.closed ?? row).audio.streams[0].host_run &&
      s.slot === ((i ? runs.closed2 : runs.closed) ?? row).audio.streams[i].slot &&
      s.attach_sequence > (i ? streams[0].attach_sequence :
        previous?.audio.streams.at(-1).attach_sequence ?? 0)) &&
    (n === 1 || streams[0].slot !== streams[1].slot), arm + ': alias or reused endpoint attachment');
  const before = row.ownership_before, after = row.ownership_after;
  const idle = v => positive(v?.qpc) && natural(v.registered) && v.released === v.registered &&
    v.routes?.length === 0 && v.sessions?.length === 0;
  check(idle(before) && idle(after) && before.qpc < row.start_qpc && after.qpc > row.end_qpc &&
    (!previous || previous.ownership_after.registered === before.registered) &&
    after.registered === before.registered + (dock ? n : 0), arm + ': session or dock not reclaimed');
  const samples = row.resources?.ownership;
  check(Array.isArray(samples) && samples.length > 0, arm + ': missing ownership samples');
  for (const [i,s] of samples.entries()) {
    check(positive(s.qpc) && s.qpc >= row.start_qpc && s.qpc <= row.end_qpc &&
      (!i || s.qpc > samples[i-1].qpc) && s.registered === after.registered &&
      s.released === before.released && s.sessions.length === (open ? n : 0) &&
      s.routes.length === (dock ? n : 0) &&
      s.sessions.every((v,j) => v.pid === pids[j] && natural(v.slot) && natural(v.generation) &&
        v.slot === samples[0].sessions[j].slot && v.generation === samples[0].sessions[j].generation) &&
      s.routes.every((v,j) => v.pid === pids[j] && v.hwnd === (j ? row.sibling_dock_hwnd : row.dock_hwnd) &&
        v.generation === (j ? row.sibling_generation : row.generation)), arm + ': changed session or route');
  }
}

function checkArm(h, row, runs) {
  const name = row.arm;
  check(row.error === null && row.endpoint_returned === true && row.run_id === h.run_id &&
    row.qpc_hz === h.qpc_hz && (row.abi == null || row.abi === h.abi) &&
    positive(row.start_qpc) && positive(row.end_qpc) && row.end_qpc > row.start_qpc &&
    row.end_qpc - row.start_qpc <= (h.seconds + 30) * h.qpc_hz &&
    positive(row.qpc_hz) && positive(row.pid) && row.pid !== h.host_pid && named(row.handle),
  name + ': identity or arm bounds');
  check(Object.values(runs).every(r => r.audio.session_guid !== row.audio?.session_guid),
    name + ': repeated WASAPI session');
  ownership(row, runs);
  impulses(row, row.activity);
  const base = runs.closed;
  if (base) {
    const previous = runs[arms[arms.indexOf(name) - 1]];
    check(previous.end_qpc <= row.start_qpc && base.pid === row.pid && base.handle === row.handle &&
      row.qpc_hz === base.qpc_hz &&
      row.audio?.streams?.[0]?.generation === base.audio.streams[0].generation &&
      ['endpoint_hash','requested_frames','buffer_frames','period_frames','clock_hz','coverage']
        .every(k => row.audio?.[k] === base.audio[k]), name + ': changed device, clock or instance');
  }
  if (two(name)) {
    impulses(row, row.sibling_activity);
    check(positive(row.sibling_pid) && ![row.pid, h.host_pid].includes(row.sibling_pid) &&
      named(row.sibling_handle) && row.sibling_handle !== row.handle &&
      (!runs.closed2 || (row.sibling_pid === runs.closed2.sibling_pid &&
      row.sibling_handle === runs.closed2.sibling_handle &&
      row.audio?.streams?.[1]?.generation === runs.closed2.audio.streams[1].generation)), name + ': alias or missing sibling');
  }
  if (name === 'keys') check(positive(row.activity?.key_pairs), name + ': no key pairs');
  if (name === 'resize') check(positive(row.activity?.resizes) && row.activity.resizes >= 2,
    name + ': insufficient resize activity');
  if (['composed','keys','resize','pair'].includes(name)) {
    function present(d, surface, generation) {
      return positive(d?.final?.generation) && d.final.generation === generation && d.final.surface === surface && positive(d.final.surface) &&
        positive(d.final.seq) && d.final.seq === d.final.painted &&
        Number.isFinite(d.final.green) && d.final.green > 0.4 && d.final.green <= 1;
    }
    check(Object.values(runs).every(r => !r.visual?.display || r.generation !== row.generation),
      name + ': reused WGC route');
    check(present(row.visual?.display, row.dock_hwnd, row.generation) && (name !== 'pair' ||
      (present(row.visual.sibling, row.sibling_dock_hwnd, row.sibling_generation) && row.sibling_dock_hwnd !== row.dock_hwnd && row.sibling_generation !== row.generation)),
    name + ': missing or stale WGC endpoint');
  }
}

export async function audit(dir) {
  let header, end;
  const runs = {};
  const audio = findings(), visual = findings(), usage = findings(), stress = findings();
  for await (const r of records(join(dir, 'run.jsonl'))) {
    actual(r);
    if (!header) {
      check(r.kind === 'run' && r.schema === 'rf1242-native-v1' && r.abi === 'vst3' &&
        positive(r.qpc_hz) && named(r.run_id) &&
        r.run_id.startsWith(r.host_pid + '-') && /^\d+-\d+$/.test(r.run_id) && [60,1800].includes(r.seconds) &&
        r.os === 'windows' && r.arch === 'x86_64' && r.release === true &&
        named(r.machine) && !/mock|synthetic|^<.*>$/i.test(r.machine) && positive(r.host_pid) &&
        validHashes(r), 'native run, release, fixture or ABI');
      header = r;
      if (r.monitor_count !== 1 || r.width !== 1920 || r.height !== 1080 ||
          r.refresh_hz !== 60 || r.dpi !== 96) {
        for (const lane of [audio, visual, usage]) lane.gap('display outside single 1080p60/100% profile');
      }
    } else if (r.kind === 'end') {
      check(!end && (r.error === null || named(r.error)) && r.qpc_hz === header.qpc_hz &&
        r.run_id === header.run_id && clean(r.cleanup) &&
        (runs.closed2 ? clean(r.sibling_cleanup) : r.sibling_cleanup == null),
        'terminal process or lease cleanup');
      end = r;
    } else {
      check(!end && r.kind === 'arm' && arms.includes(r.arm) &&
        r.arm === arms[Object.keys(runs).length], 'arm missing, duplicate or out of order');
      checkArm(header, r, runs);
      r.measured = await measureAudio(dir, header, r);
      runs[r.arm] = r;
    }
  }
  check(end, 'incomplete end manifest');
  const recorded = Object.keys(runs);
  check(recorded.every((arm,i) => runs[arm].halt === (i === recorded.length - 1 ? end.error : null)),
    'unconfirmed early stop: arm/end mismatch');
  const metrics = Object.fromEntries(recorded.map(a => [a, runs[a].measured]));
  let display = null, resource = null;
  if (end.error !== null) {
    // The runner stops on the first budget violation. Preserve its measured
    // failure even if the rest of the plan was never started.
    compareAudio(runs, audio, header);
    check(end.error === audio.result().failures[0] && end.error.startsWith(recorded.at(-1) + ':'),
      'unconfirmed early stop: ' + end.error);
    audio.gap('ETW not assessed after stop');
    visual.gap('audio gate stopped run');
    usage.gap('audio gate stopped run');
  } else {
    check(recorded.length === arms.length, 'incomplete arm manifest');
    await attachEtw(dir, header, runs, audio, end.control);
    const observation = await boundaries(dir, header, runs, visual, usage);
    compareAudio(runs, audio, header);
    display = await displays(dir, header, runs, visual, observation);
    resource = await resources(dir, header, runs, usage, observation);
  }
  const lanes = {'C4.2': audio.result(), 'C4.3': visual.result(), 'C4.4': usage.result()};
  for (const [name, lane] of Object.entries(lanes)) {
    if (lane.verdict === 'Fail') stress.fail(name + ': component failure');
    if (lane.verdict === 'NotRun') stress.gap(name + ': incomplete component coverage');
  }
  lanes['C4.5'] = stress.result();
  return {run_id: header.run_id, abi: header.abi, native_dock_pass: false, lanes, metrics,
    display, resource, verdict: stress.result().verdict};
}

async function command(args) {
  const historical = args[0]?.startsWith('--historical-v');
  const mode = historical ? args[0].slice(2) : 'current';
  if (historical) args = args.slice(1);
  if (!historical && args.length === 1 && args[0] !== '--clap') return audit(args[0]);
  check(args.length === 2 && args[0] === '--clap', 'usage: audit-native.mjs OUTPUT_DIR | [--historical-v18|--historical-v19|--historical-v20] --clap FILE');
  const rows = [];
  for await (const r of records(args[1])) {
    check(rows.length < 8, 'unexpected extra CLAP rows');
    rows.push(r);
  }
  return clapControls(rows, mode);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const report = await command(process.argv.slice(2));
    console.log(JSON.stringify(report));
    process.exitCode = report.verdict === 'Fail' ? 1 : 2;
  } catch (error) {
    console.log(JSON.stringify({verdict: 'Invalid', native_dock_pass: false, problem: error.message}));
    process.exitCode = 1;
  }
}
