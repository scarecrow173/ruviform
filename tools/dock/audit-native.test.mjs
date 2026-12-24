// Generated consistency examples only. Never fed into the native verdict.
import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { mkdtempInTestTmp } from '../test-tmp.mjs';
import { fileURLToPath } from 'node:url';
import { audit, clapControls } from './audit-native.mjs';
import { actual, arms, findings, two } from './native-common.mjs';
import { attachEtw, compareAudio, measureAudio, playbackDeadline } from './native-audio.mjs';
import { boundaries, displays, resources } from './native-observer.mjs';

function temporary(t) {
  const dir = mkdtempInTestTmp('rf1242-controls-');
  t.after(() => rmSync(dir, {recursive: true, force: true}));
  return dir;
}
const jsonl = rows => rows.map(r => JSON.stringify(r) + '\n').join('');
const run_id = '17-1234';
const qpc_hz = 10_000_000;
const clean = {closed_once: true, destroyed: true, pid_gone: true, lease_retired: true, ms: 2};
const hashes = {fixture_sha256: 'c'.repeat(64), runner_sha256: 'd'.repeat(64)};
const header = {schema: 'rf1242-native-v1', kind: 'run', run_id, abi: 'vst3', seconds: 60,
  os: 'windows', arch: 'x86_64', release: true, machine: 'Win11 WGC', monitor_count: 1,
  width: 1920, height: 1080, refresh_hz: 60, dpi: 96, host_pid: 17,
  executable_sha256: 'e'.repeat(64), qpc_hz, ...hashes};
const streams = [{pid: 24, handle: 'instance 1', generation: 0}, {pid: 25, handle: 'instance 2', generation: 0}];
const observed = {observer_pid:50, adapter:'luid_0x00000000_0x0193ab1c'};
const detector = {kind:'wasapi-private-cpu', host_pid:17, session_guid:'1AB23456-0000-0000-0000-123456789ABF',
  endpoint_hash:'9'.repeat(64), qpc_hz, period_frames:480, clock_hz:48000,
  rate:48000, channels:2, backend:'wasapi-shared', start_qpc:2, load_start_qpc:5, load_end_qpc:80, end_qpc:124};
const screen = (surface, generation) => ({final: {surface, generation, seq: 3600, painted: 3600, green: 0.8}});
function arm(name) {
  const start = (arms.indexOf(name) + 1) * 62 * qpc_hz;
  const open = !name.startsWith('closed');
  const generation = arms.indexOf(name) + 5;
  const count = two(name) ? 2 : 1;
  const active = streams.slice(0,count).map((s,i) => ({...s,host_run:'1',slot:i,
    attach_sequence:1+2*arms.indexOf(name)+i}));
  const dock = ['composed','resize','keys','pair'].includes(name);
  const before = [0,0,0,1,2,3,3,3][arms.indexOf(name)];
  const after = before + (dock ? count : 0);
  const idle = (qpc,n) => ({qpc,registered:n,released:n,sessions:[],routes:[]});
  const activity = {steps:3600, resizes:name === 'resize' ? 600 : 0, key_pairs:open ? 1 : 0,
    keys:open ? [{id:1,qpc:start+1}] : [], clicks:open ? [{id:2,qpc:start+2}] : []};
  return {kind: 'arm', arm: name, run_id, qpc_hz, start_qpc: start, end_qpc: start + 61 * qpc_hz,
    ...streams[0], sibling_pid: two(name) ? 25 : null, sibling_handle: two(name) ? 'instance 2' : null,
    halt:null, gui_mask:1, sibling_gui_mask:1, endpoint_returned:true, error:null, generation, sibling_generation:generation+1, dock_hwnd:1,
    sibling_dock_hwnd:2, editor_hwnd:100, sibling_editor_hwnd:200,
    ownership_before:idle(start-1,before),ownership_after:idle(start+61*qpc_hz+1,after),
    resources:{ownership:[{qpc:start+qpc_hz, registered:after,released:before,
      sessions:open?active.map(s=>({pid:s.pid,slot:0,generation})):[],
      routes:dock?active.map((s,i)=>({pid:s.pid,hwnd:i+1,generation:generation+i})):[]}]},
    activity, sibling_activity:two(name) ? structuredClone(activity) : null,
    visual: {display: screen(1, generation), sibling: two(name) ? screen(2, generation+1) : null},
    audio: {warmup:8, complete:true, reason:null, backend: 'wasapi-shared', rate: 48000, host_pid: 17, channels: 2, requested_frames: 480,
      period_frames: 480, buffer_frames: 960, clock_hz: 48000, qpc_hz, epoch_frame: 3840, epoch_qpc: start,
      session_guid: '1AB23456-0000-0000-0000-123456789AB' + arms.indexOf(name),
      endpoint_hash: '9'.repeat(64), streams:active,
      samples_file: name + '.audio.jsonl', device_xruns: null, underruns: null}};
}

function writeAudio(dir, row, count = 6000, mutate = () => {}) {
  const records = Array.from({length: count}, (_, seq) => {
    const at = row.start_qpc + seq * 100000;
    const record = {seq, submitted: seq * 480, frames: 480, padding: 480, start_qpc: at,
      end_qpc: at + 50, deadline_qpc: at + 100000,
      position: 3840 + seq * 480, position_qpc: at,
      legs: ['primary','sibling'].slice(0, row.audio.streams.length)
        .map(stimulus => ({status: 'Observed', stimulus, output: stimulus, stimulus_block:seq+8, output_block:seq+6}))};
    mutate(record, seq);
    return record;
  });
  const bytes = jsonl(records);
  row.audio.sample_count = count;
  row.audio.acquisition = {
    callback_ticks:{n:count,p5:50,p50:50,p95:50,p99:50,max:50},late:0,
    legs:row.audio.streams.map(() => ({Observed:count, Missing:0, SubmitDropped:0})),
  };
  row.audio.samples_sha256 = createHash('sha256').update(bytes).digest('hex');
  writeFileSync(join(dir, row.audio.samples_file), bytes);
}

function runs() {
  return Object.fromEntries(arms.map(a => [a, arm(a)]));
}

function trial(dir) {
  const rows = Object.values(runs());
  for (const r of rows) writeAudio(dir, r);
  const manifest = [header, ...rows, {kind: 'end', run_id, error:null, qpc_hz, cleanup: clean, sibling_cleanup: clean}];
  writeFileSync(join(dir,'run.jsonl'), jsonl(manifest));
  return manifest;
}

function cli(...args) {
  const tool = fileURLToPath(new URL('./audit-native.mjs', import.meta.url));
  const cmd = spawnSync(process.execPath,[tool, ...args], {encoding:'utf8'});
  assert.equal(cmd.stderr, '');
  return {status: cmd.status, report: JSON.parse(cmd.stdout)};
}

test('eight complete WASAPI windows with no independent telemetry stay incomplete, never zeros', async t => {
  const dir = temporary(t);
  const manifest = trial(dir);
  const {status, report} = cli(dir);
  assert.equal(status, 2);
  assert.equal(report.verdict, 'NotRun');
  assert.equal(report.native_dock_pass, false);
  for (const lane of Object.values(report.lanes)) assert.equal(lane.verdict, 'NotRun');
  assert.equal(report.metrics.pair.device, null);
  assert.equal(report.metrics.pair.legs[1].Observed, 6000);
  assert.equal(report.metrics.closed.callback_ticks.p99, 50);
  const file = join(dir, 'run.jsonl');
  for (const edit of [
    rows => rows[1].gui_mask=17, rows => rows[1].ownership_after.sessions.push({}),
    rows => rows[2].audio.streams[0].attach_sequence=1, rows => rows[2].audio.streams[0].host_run='2',
    rows => rows[6].audio.streams[1].slot=0, rows => rows[8].resources.ownership[0].routes.pop(),
    rows => rows[3].resources.ownership[0].sessions.pop(),
    rows => rows[0].abi = 'clap', rows => rows[0].native_dock_pass = true,
    rows => rows[0].synthetic = true, rows => rows[1].run_id = 'other',
    rows => rows[2].audio.streams[0] = {...rows[2].audio.streams[0],generation:2},
    rows => rows[1].audio.requested_frames--,
    rows => rows[1].audio.acquisition.late++, rows => rows[1].audio.acquisition.legs[0].Observed--,
    rows => rows[1].audio.sample_count--, rows => rows[1].audio.complete = false,
    rows => rows[1].endpoint_returned = false, rows => rows[1].error = 'capture timeout',
    rows => rows[2].audio.session_guid = rows[1].audio.session_guid,
    rows => rows[1].audio.backend = 'paced', rows => rows[1].audio.device_xruns = 0,
    rows => rows[1].audio.samples_sha256 = '0'.repeat(64),
    rows => rows[1].audio.samples_file = 'foreign.jsonl',
    rows => rows[1].arm = 'keys', rows => rows.splice(1,1),
    rows => rows[2].audio.endpoint_hash = 'a'.repeat(64),
    rows => rows[2].start_qpc = rows[1].start_qpc,
    rows => rows[3].visual.display.final.painted--,
    rows => rows[8].sibling_handle = rows[8].handle, rows => rows[8].sibling_pid = rows[8].pid,
    rows => rows[8].visual.sibling.final.surface = 1,
    rows => rows[9].sibling_cleanup.lease_retired = false, rows => rows.pop(), rows => rows.push(rows[9])
  ]) {
    const m = structuredClone(manifest);
    edit(m);
    writeFileSync(file, jsonl(m));
    await assert.rejects(audit(dir), Error, String(edit));
  }
  assert.equal(cli(dir).status, 1);
});

test('early budget stop must exactly match first raw regression; do not hide the failure', async t => {
  const dir = temporary(t);
  const rows = [arm('closed'),arm('floating'),arm('composed')];
  for (const row of rows) writeAudio(dir,row,6000,s => {
    if (row.arm === 'composed') s.end_qpc += 6;
  });
  rows[2].audio.acquisition.callback_ticks = {n:6000,p5:56,p50:56,p95:56,p99:56,max:56};
  const stop = {kind:'end', run_id, qpc_hz, cleanup:clean, error:'composed: callback p99 > closed + 10%'};
  const check = () => {
    rows[2].halt = stop.error;
    writeFileSync(join(dir,'run.jsonl'),jsonl([header,...rows,stop]));
    return audit(dir);
  };
  const report = await check();
  assert.equal(report.verdict,'Fail');
  assert.equal(report.lanes['C4.2'].failures[0],stop.error);
  assert.equal(report.lanes['C4.3'].verdict,'NotRun');
  assert.equal(cli(dir).status,1);
  stop.error = 'composed: added deadline misses';
  await assert.rejects(check(), /unconfirmed early stop/);
  stop.error = null;
  await assert.rejects(check(), /incomplete/);
});

test('resize continuation evidence does not silence the independent p99 failure', async t => {
  const dir = temporary(t);
  const manifest = trial(dir);
  const resize = manifest[4];
  writeAudio(dir,resize,6000,s => { s.end_qpc += 6; });
  resize.audio.acquisition.callback_ticks = {n:6000,p5:56,p50:56,p95:56,p99:56,max:56};
  resize.resize_p99_continue = {opt_in:'RVF_C4_RESIZE_P99_CONTINUE=1',observed_p99_ticks:56,
    closed_p99_ticks:50,limit_p99_ticks:55,waived_stop_conditions:['resize: callback p99 > closed + 10%']};
  writeFileSync(join(dir,'run.jsonl'),jsonl(manifest));
  const report = await audit(dir);
  assert.equal(report.verdict,'Fail');
  assert.equal(report.lanes['C4.2'].failures[0],'resize: callback p99 > closed + 10%');
  assert.equal(cli(dir).status,1);
});

test('streamed samples reject gaps, reversal, fake deadline and wrong second route even with new SHA', async t => {
  const dir = temporary(t);
  for (const [edit,re] of [
    [s => s.seq++, /sequence/], [s => s.submitted--, /sequence/],
    [s => s.start_qpc -= 100000, /clock reversal/], [s => s.position = 0, /clock reversal/],
    [s => s.deadline_qpc++, /deadline/], [s => s.legs.pop(), /missing or extra/],
    [s => s.legs[1].output_block--, /stale/],
    [s => s.legs[1].output = 'primary', /misrouted/],
    [s => s.legs[1].output = null, /silent/], [s => s.legs[1].stimulus = 'primary', /identity/],
    [s => s.synthetic = true, /synthetic/]
  ]) {
    const row = arm('pair');
    writeAudio(dir, row, 3, (s,i) => { if (i === 1) edit(s); });
    await assert.rejects(measureAudio(dir,header,row), re);
  }
  const row = arm('pair');
  writeAudio(dir, row, 2);
  await assert.rejects(measureAudio(dir, header, row), /incomplete/);
});

test('strict acquisition ends at the first complete QPC + frame window, no synthetic padding', async t => {
  const dir = temporary(t);
  const r = arm('closed');
  const read = () => measureAudio(dir,header,r);
  const drift = (s,i) => {
    for (const key of ['start_qpc','end_qpc','position_qpc','deadline_qpc']) s[key] -= i;
  };
  writeAudio(dir,r,6000,drift);
  assert.equal((await read()).short,true, 'legacy short recording retains its gap');
  writeAudio(dir,r,6001,drift);
  await assert.rejects(read(), /extra callback/);
  r.audio.coverage = 'frames+qpc-v1';
  await assert.rejects(read(), /truncated callback span/);
  writeAudio(dir,r,6002,drift);
  const m = await read();
  assert.equal(m.tail_callbacks,2);
  assert.equal(m.callback_ticks.n,6002);
  assert.equal(m.short,false);
  assert.ok(m.callback_span_ticks >= m.target_ticks);
  writeAudio(dir,r,6003,drift);
  await assert.rejects(read(), /extra callback/);
  writeAudio(dir,r,6101,(s,i) => {
    for (const key of ['start_qpc','end_qpc','position_qpc','deadline_qpc']) s[key] -= i * 2000;
  });
  await assert.rejects(read(), /extra callback/);
  r.audio.coverage = 'sleep';
  await assert.rejects(read(), /unknown capture window/);
});

test('resize stop preserves p99, Missing and tail SubmitDropped independent of display and coverage', async t => {
  const dir = temporary(t);
  const rows = arms.slice(0,4).map(arm);
  const resize = rows[3];
  const ticks = [482,356,410,757];
  const {activity, pid, start_qpc:start} = resize;
  activity.resize_every = 6;
  activity.resize_qpc = Array.from({length:600}, (_,i) =>
    [start + i*1000000, start + i*1000000 + 200]);
  resize.host_counters_including_warmup = {
    before:[{pid,slot_busy:3,channel_full:7}], after:[{pid,slot_busy:4,channel_full:7}]};
  rows.forEach((r,i) => {
    r.audio.coverage = 'frames+qpc-v1';
    const v = ticks[i];
    writeAudio(dir,r,6001,(s,n) => {
      s.end_qpc = s.start_qpc + v;
      if (r === resize && (n === 12 || n === 6000))
        Object.assign(s.legs[0],{output_block:null,output:null,status:n === 12 ? 'Missing' : 'SubmitDropped'});
    });
    r.audio.acquisition.callback_ticks = {n:6001,p5:v,p50:v,p95:v,p99:v,max:v};
  });
  resize.audio.acquisition.legs[0] = {Observed:5999,Missing:1,SubmitDropped:1};
  resize.halt = 'resize: callback p99 > closed + 10%';
  const stop = {kind:'end', run_id, qpc_hz, cleanup:clean, error:resize.halt};
  const check = () => {
    writeFileSync(join(dir,'run.jsonl'),jsonl([{...header,monitor_count:2},...rows,stop]));
    return audit(dir);
  };
  const result = await check();
  const lane = result.lanes['C4.2'];
  assert.deepEqual(lane.failures,[resize.halt,'resize: route 0 added Missing','resize: route 0 added SubmitDropped']);
  assert.ok(lane.not_run.some(r => r.includes('display outside')));
  assert.ok(!lane.not_run.some(r => r.includes('shorter')));
  assert.equal(result.lanes['C4.5'].verdict,'Fail');
  assert.equal(result.lanes['C4.4'].verdict,'NotRun');
  const m = result.metrics.resize;
  assert.equal(m.tail_callbacks,1);
  const diag = m.resize;
  assert.equal(diag.host_delta_including_warmup.slot_busy,1);
  assert.equal(diag.host_delta_including_warmup.channel_full,0);
  assert.equal(diag.host_delta_including_warmup.results_dropped,null);
  assert.equal(diag.set_gui_size.overlap_ticks.n,600);
  assert.equal(diag.set_gui_size.outside_ticks.n,5401);
  assert.deepEqual(diag.first_faults.map(s => s.seq),[12,6000]);
  assert.equal(diag.first_faults[0].resize_index,null);
  assert.equal(diag.first_faults[0].two_blocks_earlier.resize_index,1);
  activity.resize_qpc[1][0] = start;
  await assert.rejects(check(), /SetGuiSize/);
  delete activity.resize_qpc;
  await assert.rejects(check(), /SetGuiSize/);
  delete resize.audio.coverage;
  await assert.rejects(check(), /changed device/);
});

test('deadline is hardware correlated, signed and rounded up in non-frame clock units', () => {
  const clock = {clock_hz:384000, epoch_frame:100, qpc_hz};
  const at = position => playbackDeadline(clock, {position_qpc:500000, position}, 480);
  assert.equal(at(100), 600000);
  assert.equal(at(3940), 500000);
  assert.equal(at(3941), 499974);
  assert.equal(at(3939), 500027);
});

function comparisons() {
  const data = runs();
  for (const row of Object.values(data)) {
    row.measured = {late: 0, max_frames: 480, min_frames: 480,
      first_qpc: row.start_qpc, last_qpc: row.end_qpc - 10000, callback_ticks: {p99: 100},
      legs: row.audio.streams.map(() => ({Observed:6000, Missing:0, SubmitDropped:0})), device: null};
  }
  return data;
}

test('p99 exact boundary, additional misses and independent second route', () => {
  const data = comparisons();
  data.pair.measured.callback_ticks.p99 = 110;
  let f = findings();
  compareAudio(data,f, header);
  assert.deepEqual(f.result().failures, []);
  data.pair.measured.callback_ticks.p99 = 111;
  data.pair.measured.legs[1].Missing = 1;
  data.closed.measured.late = data.keys.measured.late = 1;
  f = findings();
  compareAudio(data,f, header);
  assert.equal(f.result().failures.length,3);
});

function events(data) {
  return [...arms, 'cpu-load-control'].map(arm => {
    const control = arm === 'cpu-load-control';
    const r = data[control ? 'closed' : arm];
    const start_qpc = control ? 1 : r.start_qpc;
    const end_qpc = control ? 125 : r.end_qpc;
    const identifiers = {host_pid: header.host_pid, session_guid: control ? detector.session_guid : r.audio.session_guid};
    return {schema:'rf1242-etw-v1', run_id, abi:'vst3', arm, qpc_hz, start_qpc, end_qpc,
      ...identifiers, source:'WPR/ETW', etl_sha256:'a'.repeat(64), endpoint_hash:r.audio.endpoint_hash,
      lost_events:0, attributed:true,
      events:control ? [{...identifiers, qpc: 20, type:'xrun', record_id:1}] : []};
  });
}

test('independent normalized ETW requires session, coverage, detected stress control and zero loss', async t => {
  const dir = temporary(t);
  const issue = async change => {
    const data = comparisons(), rows = events(data);
    change(rows);
    writeFileSync(join(dir,'etw.jsonl'), jsonl(rows));
    const f = findings();
    await attachEtw(dir, header, data, f, detector);
    compareAudio(data, f, header);
    return f.result();
  };
  assert.equal((await issue(() => {})).verdict, 'NotRun');
  assert.match((await issue(r => r.pop())).not_run.join(), /missing ETW/);
  assert.match((await issue(r => r[8].events = [])).not_run.join(), /no glitch/);
  assert.match((await issue(r => r[1].lost_events++)).not_run.join(), /incomplete ETW/);
  assert.equal((await issue(r => r[0].attributed = false)).verdict, 'NotRun');
  assert.equal((await issue(r => {
    r[7].events = [{host_pid:17, session_guid:r[7].session_guid, qpc:r[7].start_qpc, type:'underrun', record_id:2}];
  })).verdict,'Fail');
  for (const edit of [r => r[0].session_guid = r[1].session_guid, r => r[1].abi = 'clap', r => r[7].etl_sha256 = 'd'.repeat(64),
    r => r[2].start_qpc++, r => r[3].host_pid++, r => r[4].arm = 'closed',
    r => r[8].events[0].session_guid = r[1].session_guid, r => r[8].events.push(r[8].events[0])])
    await assert.rejects(issue(edit));
});

test('visible stale/foreign/late marker is not a fresh frame', async t => {
  const dir = temporary(t), data = runs(), qpc = data.composed.start_qpc;
  const a = {...observed,source:'DXGI_OUTDUPL_FRAME_INFO.LastPresentTime',host_pid:17,
    child_hwnd:101,editor_hwnd:100,dock_hwnd:1,wgc_generation:7,marker_event:0,marker_kind:0,
    run_id, arm:'composed', pid:24, qpc_hz, seq:1, generation:7, width:1920,height:1080,
    child_qpc:qpc, present_qpc:qpc + 2510000, accumulated_frames:1};
  const inspect = async rows => {
    const f = findings();
    writeFileSync(join(dir, 'display.jsonl'),jsonl(rows));
    await displays(dir, header, data, f);
    return f.result();
  };
  assert.equal((await inspect([a])).verdict,'Fail');
  await assert.rejects(inspect([a,a]), /stale/);
  await assert.rejects(inspect([{...a,wgc_generation:8}]), /marker/);
  await assert.rejects(inspect([{...a,pid:99}]), /observer/);
  await assert.rejects(inspect([{...a,present_qpc:qpc-1}]), /marker/);
  const key = {...a, child_qpc:qpc+2, timestamp:qpc+3, marker_kind:1, marker_event:1,
    input_kind:'key', input_id:1, input_source:'wire'};
  assert.equal((await inspect([key])).verdict,'Fail');
  await assert.rejects(inspect([{...key,input_source:'wm_lbuttondown'}]), /receipt/);
  await assert.rejects(inspect([{...key,input_id:2}]), /receipt/);
  await assert.rejects(inspect([{...key,child_qpc:qpc}]), /receipt/);
  await assert.rejects(inspect([{...a,source:'WGC'}]), /marker/);
  await assert.rejects(inspect([a,{...a,seq:2,child_qpc:qpc+1,present_qpc:qpc+3000000,generation:8}]), /stale/);
});

test('independent WGC path joins child markers to desktop and uses every WGC arrival for cadence', async t => {
  const dir = temporary(t), data = runs(), row = data.composed, qpc = row.start_qpc;
  const screen = row.visual.display.final;
  screen.seq = screen.painted = 3001;
  const visible = {...observed, source:'DXGI_OUTDUPL_FRAME_INFO.LastPresentTime', host_pid:17,
    child_hwnd:101,editor_hwnd:100,dock_hwnd:1,wgc_generation:7,marker_event:0,marker_kind:0,
    run_id, arm:'composed', pid:24, qpc_hz, seq:1, generation:8, width:1920,height:1080,
    child_qpc:qpc+1, present_qpc:qpc+100, accumulated_frames:1};
  writeFileSync(join(dir,'display.jsonl'),jsonl([visible]));
  function write(kind, samples) {
    const filename = 'composed.' + kind + '.jsonl';
    const bytes = jsonl(samples);
    row.visual[kind + '_file'] = filename;
    row.visual[kind + '_sha256'] = createHash('sha256').update(bytes).digest('hex');
    writeFileSync(join(dir,filename),bytes);
  }
  function prepare(n, mutate = () => {}) {
    const arrivals = Array.from({length:n+1}, (_,i) => ({
      run_id,arm:'composed',pid:24,qpc_hz,seq:3001-n+i,capture_qpc:qpc+2+i*60*qpc_hz/n,
      width:1920,height:1080,wgc_generation:7,dock_hwnd:1,
    }));
    write('arrival', arrivals);
    const paints = [arrivals[0],arrivals.at(-1)].map((a,i) => ({
      ...a,submit_qpc:a.capture_qpc+1,paint_qpc:a.capture_qpc+2,
      token:{child:101,generation:8,seq:i+1,qpc:a.capture_qpc-1,event:0,kind:0},
    }));
    mutate(paints);
    write('wgc', paints);
  }
  const run = async () => {
    const f = findings();
    const info = (await displays(dir,header,data,f))['composed/24'].wgc;
    return {info, ...f.result()};
  };
  prepare(3000);
  const report = await run();
  assert.equal(report.info.matched,1);
  assert.equal(report.info.capture_fps.p50,50);
  assert.equal(report.info.capture_fps.n,3000);
  assert.equal(report.verdict,'NotRun');
  prepare(1200);
  assert.match((await run()).failures.join(), /capture cadence/);
  prepare(3000, ([s]) => { s.token = null; });
  assert.match((await run()).not_run.join(), /marker not decoded/);
  for (const mutate of [s=>s.wgc_generation++, s=>s.token.generation++, s=>s.token.qpc++,
    s=>s.width++,s=>s.paint_qpc-=2,s=>s.pid++,s=>s.dock_hwnd++,s=>s.token.event++]) {
    prepare(3000, ([s]) => mutate(s));
    await assert.rejects(run(),Error,String(mutate));
  }
  prepare(3000);
  row.visual.arrival_sha256 = '5'.repeat(64);
  await assert.rejects(run(), /digest/);
});

async function recoveryFixture(t) {
  const dir = temporary(t), data = runs();
  const row = data.closed;
  const before = row.start_qpc - 3 * qpc_hz, post = row.end_qpc + qpc_hz;
  row.ownership_before.qpc = before - 1;
  const events = [['before',before],['ready',before+qpc_hz+1],['start',row.start_qpc],['stop',row.end_qpc],['post-close',post]]
    .map(([stage,qpc]) => ({kind:'boundary',run_id,arm:'closed',stage,host_pid:17,pid:24,
      handle:row.handle,sibling_pid:null,sibling_handle:null,qpc_hz,qpc,observed_qpc:qpc+1,observer_pid:50}));
  const next = post + 2*qpc_hz;
  data.floating.ownership_before.qpc = next - 1;
  data.floating.start_qpc = next + 3*qpc_hz;
  events.push({...events[0],arm:'floating',qpc:next,observed_qpc:next+1});
  writeFileSync(join(dir,'observer.jsonl'),jsonl(events));
  const observation = await boundaries(dir,header,data,findings(),findings());
  const times = [before+2,row.start_qpc+30*qpc_hz,row.start_qpc+31*qpc_hz,post+qpc_hz];
  const samples = ['before','warm','steady','after_close'].map((phase,i) => ({
    ...observed, scheduled_qpc:times[i], read_end_qpc:times[i] + 1,
    processes:[17,24].map(pid => ({pid, born_100ns:String(pid*123456), cpu_100ns:25*i,
      handles:i===3?55:50, private_bytes:500, working_set_bytes:1000})),
    run_id, arm:'closed', pid:24, qpc_hz, phase, qpc:times[i],
    cpu_100ns:50*i, private_bytes:1000, working_set_bytes:2000, handles:i === 3 ? 110 : 100,
    gpu_bytes:null, gpu_percent:null, textures:null, hwnds:0, leases:null,
  }));
  const inspect = async (rows, obs = observation) => {
    writeFileSync(join(dir,'resources.jsonl'),jsonl(rows));
    const lane = findings();
    const measured = await resources(dir,header,data,lane,obs);
    return {measured, ...lane.result()};
  };
  return {samples, before, post, observation, inspect};
}

test('resource audit reports bound deltas separately from a full series or missing counters', async t => {
  const {samples, inspect} = await recoveryFixture(t);
  const {measured, failures, not_run} = await inspect(samples);
  assert.deepEqual(measured.closed.recovery, {
    private_bytes:{status:'WithinBudget',before:1000,after:1000,delta:0}, gpu_bytes:{status:'NotRun'},
    handles:{status:'Fail',before:100,after:110,delta:10},
    hwnds:{status:'WithinBudget',before:0,after:0,delta:0}, leases:{status:'NotRun'}, textures:{status:'NotRun'},
  });
  assert.deepEqual(measured.floating.recovery.handles,{status:'NotRun'});
  assert.match(failures.join(), /handles/);
  assert.match(not_run.join(), /GPU/);
});

test('recovery is NotRun for missing boundaries or misplaced/straddling reads', async t => {
  const {samples, before, post, observation, inspect} = await recoveryFixture(t);
  // Same counters, but too early, straddling the open/next-arm boundary,
  // or absent independent observer evidence: never infer a recovery failure.
  for (const [i, time, end, obs] of [
    [3,post+qpc_hz-1,post+qpc_hz,observation],
    [0,before+2,before+qpc_hz,observation],
    [3,post+qpc_hz,post+2*qpc_hz,observation],
    [0,before,before+1,observation],
    [0,before+2,before+3,{}],
  ]) {
    const rows = structuredClone(samples);
    Object.assign(rows[i],{qpc:time,scheduled_qpc:time,read_end_qpc:end});
    const out = await inspect(rows,obs);
    assert.deepEqual(out.measured.closed.recovery.handles,{status:'NotRun'});
    assert.deepEqual(out.failures,[]);
    assert.match(out.not_run.join(), /lifecycle-bound/);
  }
});

test('two bound snapshots enforce exact inclusive recovery budgets but cannot prove a soak', async t => {
  const {samples, inspect} = await recoveryFixture(t);
  // Fixed pre-acquisition cleanup limits: ±32 MiB, ±5% handles, ±0 HWNDs.
  // Both directions count; optional fields remain NotRun, including
  // independently unavailable leases/textures. Two snapshots aren't a soak.
  const mib32 = 32 * 1024**2;
  for (const sign of [-1,1]) for (const extra of [0,1]) {
    const rows = [structuredClone(samples[0]),structuredClone(samples[3])];
    for (const [i,r] of rows.entries()) {
      r.processes[0].handles = 50 + i * sign * (5 + extra);
      r.processes[1].handles = 50;
      r.handles = r.processes[0].handles + r.processes[1].handles;
      r.processes[0].private_bytes = 2 * mib32 + i * sign * (mib32 + extra);
      r.private_bytes = r.processes[0].private_bytes + r.processes[1].private_bytes;
      r.hwnds = 2 + i * sign * extra;
    }
    const out = await inspect(rows), ret = out.measured;
    for (const field of ['handles','private_bytes','hwnds']) {
      assert.equal(ret.closed.recovery[field].status,extra ? 'Fail' : 'WithinBudget');
      assert.equal(ret.closed.recovery[field].delta,rows[1][field]-rows[0][field]);
    }
    assert.equal(out.verdict,extra ? 'Fail' : 'NotRun');
    assert.match(out.not_run.join(),/no independent resource series/);
  }
});

test('steady resource deltas use two adjacent in-arm reads, not late worker samples', async t => {
  const dir = temporary(t);
  const {samples} = await recoveryFixture(t);
  const inspect = async change => {
    const rows = [], data = runs();
    for (const arm of ['floating','composed']) {
      const run = data[arm];
      const first = run.start_qpc + 30 * qpc_hz;
      const pair = ['warm','steady'].map((phase,i) => {
        const r = structuredClone(samples[i+1]);
        const time = first + i*qpc_hz;
        const cpu = (arm === 'floating' ? 0 : qpc_hz) + (arm === 'composed' ? i*qpc_hz/2 : 0);
        for (const p of r.processes) p.cpu_100ns = cpu;
        return {...r, arm, phase, cpu_100ns:2*cpu, qpc:time, scheduled_qpc:time, read_end_qpc:time+1};
      });
      if (arm === 'composed') change(pair,run);
      rows.push(...pair);
    }
    writeFileSync(join(dir,'resources.jsonl'),jsonl(rows));
    const result = findings(), summaries = await resources(dir,header,data,result);
    return {summaries,...result.result()};
  };
  // The large in-arm CPU increase remains detectable; limits are unchanged.
  const within = await inspect(()=>{});
  assert.equal(within.summaries.composed.cpu.n,1);
  assert.match(within.failures.join(),/process-tree CPU delta/);
  for (const change of [
    // Began inside, finished beyond the recorded stop (the real sampler's queued reads can lag).
    ([,s],run)=>{ run.end_qpc=s.qpc+10; s.read_end_qpc=run.end_qpc+1; },
    // First read missed its scheduled window, even though the second arrived on time.
    ([w,s])=>{ w.qpc=w.read_end_qpc=s.qpc+1; s.qpc+=3; s.read_end_qpc=s.qpc+1; },
    // The counter reads overlap even though both request timestamps are in the arm.
    ([w,s])=>{ w.read_end_qpc=s.qpc+1; },
    // Lost one poll; using the two-second CPU delta as a one-second sample is not valid.
    ([,s])=>{ s.qpc+=qpc_hz; s.scheduled_qpc+=qpc_hz; s.read_end_qpc+=qpc_hz; },
    // A steady reading after a missed warm-up is not anchored to another in-arm steady read.
    ([w],run)=>{ w.phase='before'; w.qpc=w.scheduled_qpc=run.start_qpc-5; w.read_end_qpc=w.qpc+1; },
  ]) {
    const out = await inspect(change);
    assert.equal(out.summaries.composed.cpu,undefined,String(change));
    assert.doesNotMatch(out.failures.join(),/process-tree CPU delta/);
    assert.match(out.not_run.join(),/composed: no independent resource series/);
  }
});

test('foreign identities, invented counts and inconsistent source totals cannot enter the comparison', async t => {
  const {samples, inspect} = await recoveryFixture(t);
  for (const edit of [s=>s.processes[1].pid++, s=>s.processes[0].born_100ns='1',
    s=>s.gpu_bytes=0, s=>s.gpu_percent=0, s=>s.textures=0, s=>s.leases=0, s=>s.hwnds=-1,
    s=>s.cpu_100ns--, s=>s.observer_pid=17]) {
    const rows = structuredClone(samples);
    edit(rows[2]);
    await assert.rejects(inspect(rows), Error, String(edit));
  }
});

test('incomplete or lossy observer cannot promote even otherwise clean metrics', async t => {
  const dir = temporary(t), data = runs();
  const start = {kind:'boundary',run_id,arm:'closed',stage:'start',host_pid:17,pid:24,
    handle:'instance 1',sibling_pid:null,sibling_handle:null,qpc_hz,qpc:data.closed.start_qpc,
    observed_qpc:data.closed.start_qpc+1,observer_pid:50};
  const inspect = async rows => {
    writeFileSync(join(dir, 'observer.jsonl'), jsonl(rows));
    const visual = findings(), usage = findings();
    await boundaries(dir,header,data,visual,usage);
    assert.deepEqual(usage.result(),visual.result());
    return visual.result();
  };
  assert.equal((await inspect([])).verdict,'NotRun');
  assert.match((await inspect([start,{...start,kind:'gap',reason:'occluded'}])).not_run.join(), /occluded/);
  await assert.rejects(inspect([start,start]), /reversal/);
  await assert.rejects(inspect([{...start,observer_pid:17}]), /foreign/);
  await assert.rejects(inspect([{...start,qpc:start.qpc-1}]), /boundary/);
});

function clap() {
  return [
    {sub:'identity', fixture_id:'org.ruviform-test.clap-test-editor', editor_class:'RuviformClapTestEditor',
      ...hashes, exe_sha256:'b'.repeat(64), wire:21, runner_pid:5},
    {sub:'floating-wgc',runner_pid:5, container_pid:5, editor_pid:5, attach_seq:1,
      floating:true, docked:false, frames:2, direct_blue:0.9, resize_width:704, resize_height:512, blue:0.9, dock_blue:0.9},
    {sub:'audio',blocks:24, matched:24, exact:24, substituted:0, dropped:0, failed:0},
    {case:'C5.2',sub:'relay-controls',synthetic:true,
      title:'rvf-test-editor-attach-1|f:1,kd:0061:0041:0000,ku:0061:0041:0000'},
    {sub:'state-reopen', stale_rejected:true, runner_pid:5, initial:'5243453100000000ffffffff',
      changed:'5243453110325476efcdab89', reopened:'5243453110325476efcdab89',
      restored:'5243453100000000ffffffff',title:'rvf-test-editor-attach-2|s:76543210',restored_title:'rvf-test-editor-attach-2'},
    {sub:'cleanup',runner_gone:true, windows_gone:true, wgc_stopped:true,registered:1,released:1},
    {sub:'acceptance', verdict:'NotRun',native_dock_pass:false},
    {case:'C5.2',sub:'acceptance', verdict:'NotRun',native_dock_pass:false},
  ].map(x => ({abi:'clap',case:'C5.1',...x}));
}

test('CLAP controls are separate and synthetic relay remains explicitly non-admissible', t => {
  const data = clap(), file = join(temporary(t),'clap.jsonl');
  writeFileSync(file,jsonl(data));
  assert.equal(cli('--clap',file).status,2);
  assert.equal(clapControls(data).native_dock_pass,false);
  assert.throws(() => clapControls(data, 'historical-v18'));
  const old = clap();
  old[0].wire = 18;
  assert.throws(() => clapControls(old));
  assert.equal(clapControls(old, 'historical-v18').wire_mode, 'historical-v18');
  assert.equal(clapControls(old, 'historical-v18').native_dock_pass, false);
  writeFileSync(file,jsonl(old));
  assert.equal(cli('--clap',file).status,1);
  assert.equal(cli('--historical-v18','--clap',file).status,2);
  for (const wire of [19, 20]) {
    old[0].wire = wire;
    assert.throws(() => clapControls(old));
    assert.throws(() => clapControls(old, 'historical-v18'));
    assert.equal(clapControls(old, `historical-v${wire}`).native_dock_pass, false);
    writeFileSync(file,jsonl(old));
    assert.equal(cli(`--historical-v${wire}`,'--clap',file).status,2);
  }
  old[0].wire = 22;
  assert.throws(() => clapControls(old));
  for (const edit of [x => x[0].abi = 'vst3', x => x[0].editor_class = 'vst3',
    x => x[1].resize_width++, x => x[1].direct_blue=0, x => x[4].stale_rejected=false,
    x => x[1].editor_pid++, x => x[1].blue = 0.1, x => x[2].dropped++,
    x => x[3].synthetic = false, x => x[4].initial = x[4].changed, x => x[4].runner_pid++,
    x => x[5].runner_gone = false, x => x[6].native_dock_pass = true,
    x => x[7].verdict = 'Pass', x => x.pop(), x => x.push(x[1])]) {
    const m = clap();
    edit(m);
    assert.throws(() => clapControls(m),Error,String(edit));
  }
  assert.throws(() => actual({mock:true}));
});
