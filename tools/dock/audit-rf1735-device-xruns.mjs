// RF#1735 production device-xrun oracle. It attributes Microsoft Windows
// audio SERVER_INPUT_STARVATION events to the exact WASAPI session of each
// measured arm through the SessionCreated -> correlation activity ->
// CreatingAudioStream -> CrossProcess Glitch chain proven by PR #1789. The
// bounded private-stream control is the positive control: when it does not
// pass, zero glitches in the measured arms are never inferred as zero xruns.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { auditAudioCorrelation } from './audit-rf1733-audio-correlation.mjs';

const SCHEMA = 'rf1735-production-callback-v1';
const CANDIDATE = 'prod-l1-direct';
const ARMS = ['closed','floating',CANDIDATE];

function readJsonl(file) {
  return readFileSync(file,'utf8').split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line));
}

function normalizeGuid(value) {
  return String(value ?? '').trim().replace(/^\{|\}$/g,'').toUpperCase();
}

function sessionIdentityMatches(value,guid,pid) {
  const text = String(value ?? '').toUpperCase();
  return text.includes(`%B{${guid}}|1%B${pid}`);
}

export function auditDeviceXruns(dir) {
  const runPath = join(dir,'run.jsonl');
  const rowsPath = join(dir,'audio-correlation-events.jsonl');
  const metaPath = join(dir,'audio-correlation-etw.json');
  for (const file of [runPath,rowsPath,metaPath])
    if (!existsSync(file)) throw Error(`missing device-xrun input artifact: ${file}`);
  const runRows = readJsonl(runPath);
  const header = runRows.find(row => row.kind === 'run');
  if (header?.schema !== SCHEMA)
    throw Error('device-xrun oracle requires the predeclared RF#1735 production schema');
  const meta = JSON.parse(readFileSync(metaPath,'utf8'));
  const rows = readJsonl(rowsPath);
  const rowsHash = createHash('sha256').update(readFileSync(rowsPath)).digest('hex');
  if (meta.schema !== 'rf1733-audio-correlation-etw-v1' || rowsHash !== meta.events_sha256 ||
    rows.length !== meta.event_rows) throw Error('audio correlation artifact hash/count mismatch');

  const control = auditAudioCorrelation(dir);
  const absentGuid = '00000000-0000-0000-0000-000000000001';
  const serviceRows = rows.filter(row => row.capture === 'service');
  const crossRows = rows.filter(row => row.capture === 'crossprocess');
  const sessionRows = serviceRows.filter(row => row.task_name === 'SessionCreated');
  const negativeMatches = sessionRows.filter(row =>
    sessionIdentityMatches(row.data?.SessionInstanceId,absentGuid,header.host_pid)).length;

  const arms = {};
  const problems = [];
  if (control.verdict === 'Pass' && negativeMatches === 0) {
    for (const armRow of runRows.filter(row => row.kind === 'arm')) {
      const arm = armRow.arm;
      if (!ARMS.includes(arm)) continue;
      const guid = normalizeGuid(armRow.audio?.session_guid);
      const pid = Number(armRow.host_pid);
      const start = Number(armRow.start_qpc);
      const end = Number(armRow.end_qpc);
      if (!guid || !Number.isSafeInteger(pid) || !Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end < start) {
        arms[arm] = {verdict:'NotRun', reasons:['arm row does not carry a complete session identity or measurement window']};
        continue;
      }
      const sessions = sessionRows.filter(row =>
        Number(row.data?.ProcessId) === pid && sessionIdentityMatches(row.data?.SessionInstanceId,guid,pid));
      const activities = [...new Set(sessions.map(row => normalizeGuid(row.activity_id)).filter(Boolean))];
      if (!sessions.length) {
        arms[arm] = {verdict:'NotRun', reasons:['no SessionCreated event exactly matches this arm session GUID and process; attribution impossible, zero is not inferred']};
        continue;
      }
      if (activities.length !== 1) {
        arms[arm] = {verdict:'Unsupported', reasons:[`session identity is ambiguous: ${activities.length} correlation activities matched`]};
        continue;
      }
      const activity = activities[0];
      const streamCreates = serviceRows.filter(row =>
        row.task_name === 'CreatingAudioStream' && normalizeGuid(row.activity_id) === activity &&
        Number(row.data?.ClientProcessId) === pid);
      const inWindow = crossRows.filter(row =>
        row.task_name === 'Glitch' && normalizeGuid(row.data?.ContextId) === activity &&
        row.data?.glitchTypeString === 'CpGlitchEvent::SERVER_INPUT_STARVATION');
      const counted = inWindow.filter(row => row.qpc >= start && row.qpc <= end);
      arms[arm] = {
        verdict:'Pass',
        session_guid:guid,
        activity_id:activity,
        stream_create_rows:streamCreates.length,
        attributed_starvation_in_window:counted.length,
        attributed_starvation_total:inWindow.length,
        window_qpc:{start,end},
        first_glitch_qpc:counted[0]?.qpc ?? null,
        last_glitch_qpc:counted.at(-1)?.qpc ?? null,
      };
    }
  }

  let verdict, reasons;
  const missing = ARMS.filter(arm => !arms[arm]);
  if (control.verdict !== 'Pass') {
    verdict = 'NotRun';
    reasons = [`the bounded private-stream attribution control did not pass (${control.verdict}); zero glitches in measured arms are not inferred`];
  } else if (negativeMatches !== 0) {
    verdict = 'NotRun';
    reasons = ['the predeclared absent-session negative lookup matched a SessionCreated payload; attribution is not trustworthy'];
  } else if (missing.length) {
    verdict = 'NotRun';
    reasons = [`missing measured arm rows: ${missing.join(',')}`];
  } else if (ARMS.some(arm => arms[arm].verdict !== 'Pass')) {
    verdict = 'NotRun';
    reasons = ARMS.filter(arm => arms[arm].verdict !== 'Pass')
      .map(arm => `${arm}: ${arms[arm].reasons.join('; ')}`);
  } else {
    const count = arm => arms[arm].attributed_starvation_in_window;
    const limit = Math.min(count('closed'),count('floating'));
    if (count(CANDIDATE) <= limit) {
      verdict = 'Pass';
      reasons = [`${CANDIDATE} attributed starvation ${count(CANDIDATE)} <= min(closed ${count('closed')}, floating ${count('floating')}) within the oracle scope`];
    } else {
      verdict = 'Fail';
      reasons = [`${CANDIDATE} attributed starvation ${count(CANDIDATE)} exceeds min(closed ${count('closed')}, floating ${count('floating')})`];
    }
    if (!ARMS.every(arm => arms[arm].stream_create_rows >= 1))
      problems.push('one or more arm activities did not resolve through a service stream creation row; counts remain activity-scoped');
  }

  return {
    oracle:'rf1735-device-xrun-oracle-v1',
    verdict,
    reasons,
    warnings:problems,
    positive_control:{
      kind:'bounded private-stream starvation attribution control',
      verdict:control.verdict,
      pass:control.verdict === 'Pass',
    },
    negative_control:{
      kind:'absent-session GUID negative lookup',
      matches:negativeMatches,
      pass:negativeMatches === 0,
    },
    arms,
    scope:verdict === 'Pass' || verdict === 'Fail' ?
      'session-attributed SERVER_INPUT_STARVATION counts inside each measured arm window; shared-mode endpoint events are not physical output xrun coverage, and unobserved kinds remain unobserved' :
      'session-attributed device xrun observation is not established; zero glitches are not inferred',
  };
}

function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1735-device-xruns.mjs <evidence-dir>');
    process.exitCode = 64;
    return;
  }
  try {
    const report = auditDeviceXruns(resolve(dir));
    writeFileSync(join(resolve(dir),'device-xrun-oracle.json'),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify(report,null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 1;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) main();
