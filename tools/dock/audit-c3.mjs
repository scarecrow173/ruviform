// Historical VST3 phase-3 C3.1–C3.4 only. No real-window or Dock verdict.
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';

const required = new Map([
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

export function auditRun(text, name) {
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
  const paths = process.argv.slice(2);
  if (!paths.length) {
    console.error('usage: node tools/dock/audit-c3.mjs <phase3-lifecycle.jsonl> [...]');
    process.exitCode = 2;
  }
  for (const path of paths) {
    const report = auditRun(readFileSync(path, 'utf8'), basename(path));
    console.log(JSON.stringify(report));
    if (!report.complete) process.exitCode = 1;
  }
}
