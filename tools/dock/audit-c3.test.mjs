import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { auditRun, classify } from './audit-c3.mjs';

const load = name => readFileSync(new URL('../../evidence/rf1242/' + name, import.meta.url), 'utf8');
const historical = n => load('phase3-lifecycle-fix-run' + n + '.jsonl');
const fixture = () => historical(1).trim().split(/\r?\n/).map(line => JSON.parse(line));
const audit = rows => auditRun(rows.map(r => JSON.stringify(r)).join('\n'), 'fixture');

test('independent historical runs cover four of 34 case IDs, never 60 cases', () => {
  const plan = [...load('poc-phase0-plan.md').matchAll(/^### (C[1-5]\.\d+)\s/gm)].map(m => m[1]);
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
      runner_pid: 33, baseline_matched: 8, negotiated_mask: 1, wire_version: 18, window_pair: [8,9],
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
  const check = list => auditRun(list.map(item => JSON.stringify(item)).join('\n'), 'generated', true);
  const withRow = extra => [...rows.slice(0,-1), extra, rows.at(-1)];
  assert.equal(check(rows).complete, false);
  assert.equal(audit(withRow(row)).complete, false);
  assert.equal(check(withRow(row)).complete, true);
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
