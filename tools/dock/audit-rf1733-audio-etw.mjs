// Independent feasibility oracle for the bounded audio-glitch ETW probe.
// It never infers zero xruns: absence of attributable glitch events remains
// NotRun/Unsupported rather than a performance Pass.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

function readJsonl(file) {
  return readFileSync(file,'utf8').split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line));
}

function normalizeGuid(value) {
  return String(value ?? '').trim().replace(/^\{|\}$/g,'').toUpperCase();
}

export function auditAudioEtw(dir) {
  const metaPath = join(dir,'audio-glitch-etw.json');
  const rowsPath = join(dir,'audio-glitch-events.jsonl');
  const controlPath = join(dir,'audio-glitch-control.json');
  for (const file of [metaPath,rowsPath,controlPath])
    if (!existsSync(file)) throw Error(`missing audio ETW artifact: ${file}`);
  const meta = JSON.parse(readFileSync(metaPath,'utf8'));
  const control = JSON.parse(readFileSync(controlPath,'utf8'));
  const rows = readJsonl(rowsPath);
  const rowsHash = createHash('sha256').update(readFileSync(rowsPath)).digest('hex');
  if (meta.schema !== 'rf1733-audio-glitch-etw-v1' || rowsHash !== meta.events_sha256 ||
    rows.length !== meta.event_rows) throw Error('audio ETW artifact hash/count mismatch');
  const lost = Number(meta.events_lost ?? 0) + Number(meta.buffers_lost ?? 0);
  const start = Number(control.load_start_qpc ?? control.start_qpc);
  const end = Number(control.end_qpc);
  const sessionGuid = normalizeGuid(control.session_guid);
  const endpointHash = String(control.endpoint_hash ?? '').toLowerCase();
  const inWindow = Number.isSafeInteger(start) && Number.isSafeInteger(end) && end >= start;
  const windowRows = inWindow ? rows.filter(row => row.qpc >= start && row.qpc <= end) : [];
  const keys = new Set(), sessionMatches = [], endpointMatches = [], processMatches = [], negativeMatches = [];
  const absentGuid = '00000000-0000-0000-0000-000000000001';
  for (const row of windowRows) {
    for (const [key,value] of Object.entries(row.data ?? {})) {
      keys.add(key);
      if (normalizeGuid(value) === sessionGuid && sessionGuid) sessionMatches.push({row,key});
      if (normalizeGuid(value) === absentGuid) negativeMatches.push({row,key});
      if (String(value).toLowerCase() === endpointHash && endpointHash) endpointMatches.push({row,key});
    }
    if (meta.control?.pid != null && row.pid === meta.control.pid) processMatches.push(row);
  }

  let verdict, reasons;
  if (lost !== 0 || meta.stop_status !== 0 || meta.control?.status !== 0) {
    verdict = 'NotRun';
    reasons = [`capture/control incomplete: lost=${lost}, stop=${meta.stop_status}, control=${meta.control?.status}`];
  } else if (!rows.length) {
    verdict = 'NotRun';
    reasons = ['Microsoft-Windows-Audio GlitchKeyword capture emitted no provider events'];
  } else if (!inWindow || !windowRows.length) {
    verdict = 'NotRun';
    reasons = ['no provider events were observed in the bounded private-stream control window'];
  } else if (!sessionMatches.length) {
    verdict = 'Unsupported';
    reasons = [
      'glitch events occurred in the control window but no payload field exactly matches the WASAPI session GUID',
      'ETW header process IDs and endpoint identity cannot uniquely attribute shared-endpoint starvation to this private session',
    ];
  } else if (negativeMatches.length) {
    verdict = 'NotRun';
    reasons = ['the predeclared absent-session negative lookup unexpectedly matched an event payload'];
  } else {
    verdict = 'Pass';
    reasons = ['at least one control-window glitch event carries the exact WASAPI session GUID and the absent-GUID lookup is empty'];
  }

  return {
    oracle:'rf1733-audio-glitch-etw-oracle-v1',
    verdict,
    reasons,
    evidence:{
      event_rows:rows.length,
      control_window_rows:windowRows.length,
      session_guid_exact_matches:sessionMatches.length,
      endpoint_hash_exact_matches:endpointMatches.length,
      absent_guid_negative_matches:negativeMatches.length,
      control_process_header_matches:processMatches.length,
      payload_keys:[...keys].sort(),
      control:{
        session_guid:control.session_guid ?? null,
        endpoint_hash:control.endpoint_hash ?? null,
        start_qpc:control.start_qpc ?? null,
        load_start_qpc:control.load_start_qpc ?? null,
        load_end_qpc:control.load_end_qpc ?? null,
        end_qpc:control.end_qpc ?? null,
      },
      capture:{
        events_lost:meta.events_lost,
        buffers_lost:meta.buffers_lost,
        stop_status:meta.stop_status,
        control_status:meta.control?.status,
      },
    },
    scope:verdict === 'Pass' ?
      'feasibility only for exact-session-attributed Microsoft-Windows-Audio glitch events' :
      'device xrun/glitch observation is not established; zero glitches are not inferred',
  };
}

function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1733-audio-etw.mjs <probe-output-dir>');
    process.exitCode = 64;
    return;
  }
  try {
    const report = auditAudioEtw(resolve(dir));
    writeFileSync(join(resolve(dir),'audio-glitch-oracle.json'),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify(report,null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 3;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) main();
