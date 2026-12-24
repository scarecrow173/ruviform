import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { auditRun, classify, extendedEvidence } from './audit-c3.mjs';

const load = name => readFileSync(new URL('./fixtures/' + name, import.meta.url), 'utf8');
const historical = n => load('phase3-lifecycle-fix-run' + n + '.jsonl');
const fixture = () => historical(1).trim().split(/\r?\n/).map(line => JSON.parse(line));
const audit = rows => auditRun(rows.map(r => JSON.stringify(r)).join('\n'), 'fixture');

test('independent historical runs cover four of 34 case IDs, never 60 cases', () => {
  // #1242 Phase 0 counts per phase, not the number of JSONL rows collected.
  const plan = [7, 7, 13, 5, 2].flatMap((count, phase) =>
    Array.from({ length: count }, (_, i) => 'C' + (phase + 1) + '.' + (i + 1)));
  assert.equal(new Set(plan).size, 34);
  const expected = [[57,89], [59,87], [37,37], [41,60], [48,75], [44,61]];
  for (const [i, [observed, calls]] of expected.entries()) {
    const run = auditRun(historical(i + 1), 'run' + (i + 1));
    assert.deepEqual(run.errors, []);
    assert.equal(run.rows, 10);
    assert.deepEqual(run.cases, ['C3.1', 'C3.2', 'C3.3', 'C3.4']);
    assert.deepEqual(run.native, { observed, calls, result: 'continued' });
    assert.ok(run.cases.every(id => plan.includes(id)));
  }
});

test('all ten rows are independently mandatory and unique', () => {
  for (const [i, item] of fixture().entries()) {
    const rows = fixture();
    assert.equal(audit(rows.toSpliced(i, 1)).complete, false);
    assert.equal(audit([...rows, item]).complete, false);
    assert.equal(audit(rows.toSpliced(i, 1, { ...item, verdict: 'NotRun' })).complete, false);
    assert.equal(audit(rows.toSpliced(i, 1, { ...item, requirement: 'Optional' })).complete, false);
  }
  assert.equal(auditRun('', 'empty').complete, false);
  assert.equal(auditRun('broken\n' + historical(1), 'malformed').complete, false);
});

test('NotRun cannot be backfilled and context is not a C3.9 case', () => {
  const rows = fixture();
  rows.find(r => r.sub === 'exit-42').verdict = 'NotRun';
  const first = audit(rows);
  assert.equal(auditRun(historical(2), 'other').complete, true);
  assert.equal(first.complete, false);
  assert.match(first.errors[0], /exit-42: NotRun/);
  rows.find(r => r.sub === 'docked-gate-context').case = 'C3.9';
  assert.match(audit(rows).errors.join(' '), /missing row: C3.4\/docked-gate-context/);
});

test('native threshold excludes the eight carryover calls', () => {
  const evalPlane = (observed_native, native_zone_calls, unexpected_provenance = false) =>
    classify({ observed_native, native_zone_calls, carryover_calls: 8, unexpected_provenance });
  assert.equal(evalPlane(8,32), 'continued');
  assert.equal(evalPlane(8,33), 'sporadic');
  assert.equal(evalPlane(7,7), 'inconclusive');
  assert.equal(evalPlane(0,8), 'starved');
  assert.equal(evalPlane(8,8,true), 'inconclusive');
  assert.equal(evalPlane(9,8), 'inconclusive');
});

test('a pass label cannot mask a different route, missing metrics or a forged audio count', () => {
  for (const mutate of [
    r => { r[2].metrics.isolation = 'pooled'; },
    r => { r[4].metrics.exit.code = 0; },
    r => { r[5].metrics = {}; },
    r => { r[6].metrics.audio_plane.observed_native += 1; },
    r => { r[6].metrics.audio_plane.unexpected_provenance = true; },
    r => { r[8].metrics.orphans = 1; },
  ]) {
    const rows = fixture();
    mutate(rows);
    assert.equal(audit(rows).complete, false);
  }
});

test('explicit C3.9 manifest: typed refusal, one same-request retry, degraded only, teardown', () => {
  // Synthetic mutation control, never persisted as measured desktop evidence.
  const rows = fixture();
  const call = { session: { slot: 3, generation: 7 }, size: [640,480] };
  const row = {
    ...rows[0], case: 'C3.9', sub: 'explicit-floating-fallback', runtime: 'Degraded',
    metrics: {
      native_dock_pass: false, gate: 'Err(Unsupported)', expected_capabilities: true,
      runner_pid: 33, baseline_matched: 8, negotiated_mask: 1, wire_version: 21, window_pair: [8,9],
      closed: true, retired: true, destroyed: true, orphans: 0, close_events: ['Closed'],
      fallback: {
        native_dock_pass: false, same_request: true, attached_floating: true,
        degraded_floating: true, degraded_event_only: true, events: ['Degraded { mode: Floating }'],
        open_outcome: 'Ok(Degraded { mode: Floating, capabilities: mock })',
        state: 'Attached { mode: Floating }',
        attempts: [
          { ...structuredClone(call), mode: 'Docked', error: 'Unsupported' },
          { ...structuredClone(call), mode: 'Floating', error: null },
        ],
      },
    },
  };
  const check = (list, mode) => auditRun(list.map(item => JSON.stringify(item)).join('\n'), 'generated', true, false, mode);
  const withRow = extra => [...rows.slice(0,-1), extra, rows.at(-1)];
  assert.equal(check(rows).complete, false);
  assert.equal(audit(withRow(row)).complete, false);
  assert.equal(check(withRow(row)).complete, true);
  assert.equal(check(withRow(row), 'historical-v18').complete, false);
  const old = structuredClone(row);
  old.metrics.wire_version = 18;
  assert.equal(check(withRow(old)).complete, false);
  assert.equal(check(withRow(old), 'historical-v18').complete, true);
  assert.equal(check(withRow(old), 'historical-v18').wire_mode, 'historical-v18');
  for (const wire of [19, 20]) {
    old.metrics.wire_version = wire;
    assert.equal(check(withRow(old)).complete, false);
    assert.equal(check(withRow(old), 'historical-v18').complete, false);
    assert.equal(check(withRow(old), `historical-v${wire}`).complete, true);
  }
  old.metrics.wire_version = 22;
  assert.equal(check(withRow(old)).complete, false);
  for (const mutate of [
    r => { r.runtime = 'Attached'; }, r => { r.metrics.gate = 'Err(PluginFailed)'; },
    r => { r.metrics.negotiated_mask = 17; },
    r => { r.metrics.fallback.native_dock_pass = true; },
    r => { r.metrics.fallback.events.push('Attached'); },
    r => { r.metrics.fallback.attempts.push(r.metrics.fallback.attempts[1]); },
    r => { r.metrics.fallback.attempts[0].error = 'Plugin'; },
    r => { r.metrics.fallback.attempts[1].error = 'HostLost'; },
    r => { r.metrics.fallback.attempts[1].session.generation++; },
    r => { r.metrics.fallback.attempts[1].size[0]--; },
    r => { r.metrics.fallback.attempts[0] = null; },
    r => { r.metrics.fallback.attempts[1] = null; },
    r => { r.metrics.window_pair[1] = r.metrics.window_pair[0]; },
    r => { r.metrics.destroyed = false; }, r => { r.metrics.orphans++; },
  ]) {
    const altered = structuredClone(row);
    mutate(altered);
    assert.equal(check(withRow(altered)).complete, false);
  }
});

test('extended manifest cannot silently borrow legacy or fallback rows', () => {
  const r = auditRun(historical(1), 'old', false, true);
  assert.equal(r.complete, false);
  assert.equal(r.errors.filter(e => e.startsWith('missing row:')).length, 13);
  assert.ok(r.errors.some(e => e.includes('stale pixels')));
  for (const key of ['C3.6/numeric-hwnd-reuse','C3.10/device-removed']) {
    assert.ok(r.errors.includes('missing row: ' + key));
  }
});

test('extended C3 controls reject unknown, aliased, leaked and stale observations', () => {
  const cleanup = { closed_once: true, destroyed: true, lease_retired: true, pid_gone: true, ms: 451 };
  const before = { surface: 444, seq: 1, painted: 1, generation: 5, green: 0.92 };
  const after = { ...before, generation: 6 };
  const lost = { slate: 1, green: 0, stale_rejected: true, cleared_ms: 90 };
  const base = { native_dock_pass: false, mode: 'Floating', pid: 33, editor: 12, container: 13,
    session: {slot:0,generation:0}, registered: 1, released: 1, cleanup, before, after, lost,
    retired: { frames: 1, keys: 2 } };
  const evidence = (key,m,mutations) => {
    assert.equal(extendedEvidence(key,m), true);
    for (const change of [{mode:'Docked'}, {released:0},{native_dock_pass:true},
      {cleanup:{...cleanup,pid_gone:false}},{before:{...before, painted:0}},...mutations]) {
      assert.equal(extendedEvidence(key,{...m,...change}),false, JSON.stringify(change));
    }
  };
  const two = {...base, registered:2,released:2};
  evidence('C3.5/surface-recreate',two,[{after:before}]);
  evidence('C3.6/retired-frame-input',base,[{after:{...after,surface:42}},{retired:{keys:1,frames:1}}]);
  evidence('C3.7/lease-refused-recover',{...two,injected:'LeaseRejected'},[{injected:'Other'}]);
  const exit = code => ({expected:code,observed:code,failed:true,unrelated:0});
  for (const [sub,code] of [['close',81],['resize',82],['popup',42]]) {
    evidence('C3.8/during-'+sub,{...base,exit:exit(code),popup:17},
      [{exit:exit(0)}, {lost:{...lost,green:0.8}}, {lost:{...lost,stale_rejected:false}}]);
  }
  const audio = {class:'continued',trigger_calls:12,carryover_calls:8,observed_native:10,
    native_zone_calls:40,unexpected_provenance:false,errors:0,non_continue:0};
  evidence('C3.10/capture-stopped',{...base,stop_ms:88,failure:'GraphicsLost',audio},
    [{audio:{...audio,observed_native:9}},{audio:{...audio,trigger_calls:0}}]);
  evidence('C3.11/host-window-close',{...base,window_closed:true},[{window_closed:false}]);
  const first = {before,after,session:{slot:0,generation:1},bytes:48,repaint_ms:42,mutated:true,restored:true};
  const second = {...first,before:after,after:{...after,generation:7},session:{slot:0,generation:2}};
  evidence('C3.12/restore-reopen',{...base,registered:3,released:3,rounds:[first,second]},
    [{rounds:[first]},{rounds:[first,first]},{rounds:[first,{...second,mutated:false}]}]);
  const other = {pid:35,container:17,editor:18,cleanup,frame:{...after,surface:999}};
  const survivor = {...other.frame,seq:3,painted:3};
  evidence('C3.13/sibling-isolation',{...two,other,survivor,audio,exit:exit(42),titles:['kd:0061:0041','kd:0062:0042']},
    [{survivor:other.frame},{other:{...other,pid:33}},{titles:['kd:0061:0041 kd:0062:0042','kd:0062:0042']}]);
  for (const key of ['C3.6/numeric-hwnd-reuse','C3.10/device-removed','unexpected']) {
    assert.equal(extendedEvidence(key,base),false);
  }
});
