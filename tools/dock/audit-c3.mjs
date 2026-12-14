// VST3 phase-3 C3.1–C3.4; --with-fallback also requires C3.9. No Dock verdict.
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';

const historical = new Map([
  ['environment/phase3-c3', null],
  ['dock-surface/ui-thread', 'Attached'],
  ['route/out-of-process', null],
  ['C3.1/abort', 'Attached'],
  ['C3.1/exit-42', 'Attached'],
  ['C3.2/process-hang', 'Attached'],
  ['C3.3/editor-keydown-hang', 'Attached'],
  ['C3.4/docked-gate-context', null],
  ['C3.4/attach-fail-open', 'Attached'],
  ['lane/complete', null],
]);

export function classify({ carryover_calls: carry, native_zone_calls: total,
  observed_native: observed, unexpected_provenance: unexpected }) {
  if (![carry, total, observed].every(n => Number.isSafeInteger(n) && n >= 0)
    || carry > 8 || (total > 0 && carry !== 8) || observed > total
    || unexpected !== false || carry + total < 16) return 'inconclusive';
  if (!observed) return 'starved';
  return observed >= 8 && 4 * observed >= total ? 'continued' : 'sporadic';
}

const nonempty = value => typeof value === 'string' && value.trim().length > 0;


// C3.9 is not inferred from the C3.4 context probe or the presence of a
// row in a run. Callers select the augmented manifest before scoring it.
function validFallback(m) {
  const f = m.fallback;
  const calls = f?.attempts;
  if (!Array.isArray(calls) || calls.length !== 2) return false;
  const [first, retry] = calls;
  const id = first?.session;
  return m.native_dock_pass === false && f.native_dock_pass === false
    && m.gate === 'Err(Unsupported)' && m.expected_capabilities === true
    && Number.isSafeInteger(m.runner_pid) && m.runner_pid > 0
    && Number.isSafeInteger(m.baseline_matched) && m.baseline_matched >= 4 && m.baseline_matched <= 8
    && Number.isSafeInteger(m.negotiated_mask) && m.negotiated_mask > 0 && m.negotiated_mask <= 0xffffffff
    && (m.negotiated_mask & 0x11) === 1 && m.wire_version === 18
    && Array.isArray(m.window_pair) && m.window_pair.length === 2
    && m.window_pair.every(i => Number.isSafeInteger(i) && i > 0) && m.window_pair[0] !== m.window_pair[1]
    && f.same_request === true && f.attached_floating === true && f.degraded_floating === true
    && f.degraded_event_only === true && Array.isArray(f.events)
    && f.events.length === 1 && f.events[0] === 'Degraded { mode: Floating }'
    && f.state === 'Attached { mode: Floating }' && typeof f.open_outcome === 'string'
    && f.open_outcome.startsWith('Ok(Degraded { mode: Floating,')
    && Number.isSafeInteger(id?.slot) && id.slot >= 0
    && Number.isSafeInteger(id.generation) && id.generation >= 0
    && retry?.session?.slot === id.slot && retry.session.generation === id.generation
    && [first, retry].every(a => Array.isArray(a.size)
      && a.size.length === 2 && a.size[0] === 640 && a.size[1] === 480)
    && first.mode === 'Docked' && first.error === 'Unsupported'
    && retry.mode === 'Floating' && retry.error === null
    && m.closed === true && m.retired === true && m.destroyed === true && m.orphans === 0
    && Array.isArray(m.close_events) && m.close_events.length === 1 && m.close_events[0] === 'Closed';
}

export function auditRun(text, name, withFallback = false) {
  const required = new Map(historical);
  if (withFallback) required.set('C3.9/explicit-floating-fallback', 'Degraded');
  const seen = new Map();
  const errors = [];
  let native = null;
  for (const [index, line] of text.split(/\r?\n/).entries()) {
    if (!line.trim()) continue;
    let row;
    try { row = JSON.parse(line); } catch {
      errors.push('invalid JSON at line ' + (index + 1));
      continue;
    }
    const key = row?.case + '/' + row?.sub;
    if (!required.has(key)) { errors.push('unknown row: ' + key); continue; }
    if (seen.has(key)) { errors.push('duplicate row: ' + key); continue; }
    seen.set(key, row);
    const m = row.metrics;
    if (!Number.isSafeInteger(row.ts_ms) || row.ts_ms <= 0 || !nonempty(row.detail)
      || !m || typeof m !== 'object' || Array.isArray(m)
      || row.requirement !== 'Required' || row.runtime !== required.get(key)) {
      errors.push('invalid evidence: ' + key);
      continue;
    }
    if (row.verdict !== 'Pass') {
      errors.push(key + ': ' + row.verdict + ' / ' + row.detail);
      continue;
    }
    if (key === 'environment/phase3-c3' && (m.os !== 'windows' || m.arch !== 'x86_64'
      || m.profile !== 'release' || !Number.isSafeInteger(m.command_timeout_ms) || m.command_timeout_ms <= 0)) {
      errors.push('wrong environment');
    }
    if (key === 'dock-surface/ui-thread' && (!Number.isSafeInteger(m.hwnd) || m.hwnd <= 0)) {
      errors.push('missing dock HWND');
    }
    if (key === 'route/out-of-process' && (m.isolation !== 'dedicated'
      || m.plugin_id !== '624c8a3f1e9d057ba6f348d9c2e75b81')) errors.push('wrong VST3 route');
    if (key === 'C3.4/docked-gate-context' && m.result !== 'Err(Unsupported)') {
      errors.push('unexpected gate context');
    }
    if (['C3.1', 'C3.2', 'C3.3'].includes(row.case) && (m.session_concluded !== true
      || m.session_events_ok !== true || m.sibling_instance_ok !== true)) errors.push(key + ': session did not converge');
    if (row.case === 'C3.1' && (m.container_gone !== true || m.orphan_containers !== 0
      || m.orphan_editors !== 0 || !Number.isInteger(m.exit?.code) || m.exit.code === 0
      || ((row.sub === 'exit-42') !== (m.exit.code === 42)))) errors.push(key + ': crash evidence');
    if (['C3.2', 'C3.3'].includes(row.case) && (m.timeout_fired !== true || m.destroyed !== true
      || m.orphans !== 0 || m.container_gone_after_kill !== true)) errors.push(key + ': timeout teardown');
    if (key === 'C3.4/attach-fail-open' && (m.open_gui_result !== 'Err(PluginFailed)'
      || m.session_failed_plugin_failed_state !== true || m.session_closed !== true
      || m.destroyed !== true || m.orphans !== 0 || m.sibling_open_ok !== true
      || m.sibling_instance_ok !== true)) errors.push(key + ': open failure evidence');
    if (row.case === 'C3.9' && !validFallback(m)) errors.push(key + ': invalid fallback contract');
    if (row.case === 'C3.3') {
      const p = m.audio_plane ?? {};
      const t = m.during_trigger ?? {};
      const result = classify(p);
      native = { observed: p.observed_native, calls: p.native_zone_calls, result };
      if (result !== 'continued' || p.class !== result || m.dsp_continued !== true
        || !Number.isSafeInteger(p.observed_carryover) || p.observed_carryover < 0
        || p.observed_carryover > p.carryover_calls || p.min_window_calls !== 16
        || p.continued_min_native !== 8 || p.continued_min_rate !== '1/4'
        || t.calls !== p.native_zone_calls + p.carryover_calls
        || t.observed_native !== p.observed_native || t.observed_carryover !== p.observed_carryover
        || t.observed !== p.observed_native + p.observed_carryover) {
        errors.push(key + ': audio plane ' + result + ' or inconsistent counts');
      }
    }
  }
  for (const key of required.keys()) if (!seen.has(key)) errors.push('missing row: ' + key);
  const env = seen.get('environment/phase3-c3')?.metrics;
  const route = seen.get('route/out-of-process')?.metrics;
  if (env && route && route.command_timeout_ms !== env.command_timeout_ms) errors.push('timeout mismatch');
  return { name, rows: seen.size, cases: [...new Set([...seen.values()].map(r => r.case)
    .filter(c => /^C3\./.test(c)))].sort(), native, errors, complete: errors.length === 0 };
}

if (import.meta.main) {
  const withFallback = process.argv[2] === '--with-fallback';
  const paths = process.argv.slice(withFallback ? 3 : 2);
  if (!paths.length) {
    console.error('usage: node tools/dock/audit-c3.mjs [--with-fallback] <phase3-lifecycle.jsonl> [...]');
    process.exitCode = 2;
  }
  for (const path of paths) {
    const report = auditRun(readFileSync(path, 'utf8'), basename(path), withFallback);
    console.log(JSON.stringify(report));
    if (!report.complete) process.exitCode = 1;
  }
}
