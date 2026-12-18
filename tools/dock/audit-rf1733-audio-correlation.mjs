// Independent RF#1733 audio-attribution oracle. The original GlitchKeyword
// payload oracle remains unchanged; this auditor tests the separate provider
// chain SessionCreated -> CreatingAudioStream -> AudioClientInitialize ->
// CrossProcess Glitch without renaming unlabelled operational events as xruns.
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

function sessionIdentityMatches(value,guid,pid) {
  const text = String(value ?? '').toUpperCase();
  return text.includes(`%B{${guid}}|1%B${pid}`);
}

function validQpc(row) {
  return Number.isSafeInteger(row.qpc) && row.qpc > 0;
}

export function auditAudioCorrelation(dir) {
  const metaPath = join(dir,'audio-correlation-etw.json');
  const rowsPath = join(dir,'audio-correlation-events.jsonl');
  const controlPath = join(dir,'audio-correlation-control.json');
  for (const file of [metaPath,rowsPath,controlPath])
    if (!existsSync(file)) throw Error(`missing audio correlation artifact: ${file}`);
  const meta = JSON.parse(readFileSync(metaPath,'utf8'));
  const control = JSON.parse(readFileSync(controlPath,'utf8'));
  const rows = readJsonl(rowsPath);
  const rowsHash = createHash('sha256').update(readFileSync(rowsPath)).digest('hex');
  if (meta.schema !== 'rf1733-audio-correlation-etw-v1' || rowsHash !== meta.events_sha256 ||
    rows.length !== meta.event_rows) throw Error('audio correlation artifact hash/count mismatch');

  const captures = Array.isArray(meta.captures) ? meta.captures : [];
  const incomplete = captures.filter(capture =>
    Number(capture.events_lost ?? 1) !== 0 || Number(capture.buffers_lost ?? 1) !== 0 ||
    capture.stop_status !== 0);
  const labels = new Set(captures.map(capture => capture.label));
  const controlPid = meta.control?.pid ?? control.host_pid;
  const controlStatus = meta.control?.status;
  const start = Number(control.load_start_qpc ?? control.start_qpc);
  const end = Number(control.end_qpc);
  const inWindow = Number.isSafeInteger(start) && Number.isSafeInteger(end) && end >= start;
  const sessionGuid = normalizeGuid(control.session_guid);
  const absentGuid = '00000000-0000-0000-0000-000000000001';

  for (const [index,row] of rows.entries()) {
    if (row.schema !== 'rf1733-audio-correlation-event-v1' || !validQpc(row) ||
      typeof row.capture !== 'string' || typeof row.provider !== 'string')
      throw Error(`malformed audio correlation event ${index}`);
  }

  const serviceRows = rows.filter(row => row.capture === 'service');
  const clientRows = rows.filter(row => row.capture === 'client');
  const crossRows = rows.filter(row => row.capture === 'crossprocess');
  const manifestRows = rows.filter(row => row.capture === 'glitch' && inWindow &&
    row.qpc >= start && row.qpc <= end);
  const sessionRows = serviceRows.filter(row => row.task_name === 'SessionCreated');
  const positiveSessions = sessionRows.filter(row =>
    Number(row.data?.ProcessId) === controlPid &&
    sessionIdentityMatches(row.data?.SessionInstanceId,sessionGuid,controlPid));
  const negativeSessions = sessionRows.filter(row =>
    sessionIdentityMatches(row.data?.SessionInstanceId,absentGuid,controlPid));
  const positiveActivities = [...new Set(positiveSessions.map(row => normalizeGuid(row.activity_id)).filter(Boolean))];
  const activity = positiveActivities.length === 1 ? positiveActivities[0] : null;

  const streamCreates = activity ? serviceRows.filter(row =>
    row.task_name === 'CreatingAudioStream' && normalizeGuid(row.activity_id) === activity &&
    Number(row.data?.ClientProcessId) === controlPid && Number.isSafeInteger(Number(row.data?.StreamId))) : [];
  const streamIds = [...new Set(streamCreates.map(row => Number(row.data.StreamId)))];
  const clientInitializes = activity ? clientRows.filter(row =>
    row.task_name === 'AudioClientInitialize' && normalizeGuid(row.activity_id) === activity &&
    normalizeGuid(row.data?.AudioClientGuidId) === activity && row.pid === controlPid &&
    streamIds.includes(Number(row.data?.StreamId))) : [];
  const glitches = activity && inWindow ? crossRows.filter(row =>
    row.task_name === 'Glitch' && normalizeGuid(row.data?.ContextId) === activity &&
    row.data?.glitchTypeString === 'CpGlitchEvent::SERVER_INPUT_STARVATION' &&
    row.qpc >= start && row.qpc <= end) : [];
  const foreignWindowGlitches = inWindow ? crossRows.filter(row =>
    row.task_name === 'Glitch' && row.qpc >= start && row.qpc <= end &&
    normalizeGuid(row.data?.ContextId) !== activity) : [];

  let verdict, reasons;
  if (!['glitch','client','service','crossprocess'].every(label => labels.has(label))) {
    verdict = 'NotRun';
    reasons = ['one or more required audio provider captures are absent'];
  } else if (incomplete.length || controlStatus !== 0 || control.parse_error) {
    verdict = 'NotRun';
    reasons = [`capture/control incomplete: captures=${incomplete.map(capture => capture.label).join(',') || 'complete'}, control=${controlStatus}`];
  } else if (!inWindow) {
    verdict = 'NotRun';
    reasons = ['the bounded private-stream control did not produce a valid QPC load window'];
  } else if (!positiveSessions.length) {
    verdict = 'Unsupported';
    reasons = ['no Microsoft.Windows.Audio.Service SessionCreated event exactly matches the controlled WASAPI session GUID and process'];
  } else if (negativeSessions.length) {
    verdict = 'NotRun';
    reasons = ['the predeclared absent-session negative lookup unexpectedly matched a SessionCreated payload'];
  } else if (positiveActivities.length !== 1) {
    verdict = 'Unsupported';
    reasons = [`controlled session identity is ambiguous: ${positiveActivities.length} correlation activities matched`];
  } else if (!streamCreates.length || streamIds.length !== 1 || !clientInitializes.length) {
    verdict = 'Unsupported';
    reasons = ['the session activity does not resolve through exactly one service stream ID and one client AudioClientInitialize event'];
  } else if (!glitches.length) {
    verdict = 'NotRun';
    reasons = ['the bounded private-stream control produced no starvation glitch in its load window; zero glitches are not inferred'];
  } else {
    verdict = 'Pass';
    reasons = ['the exact controlled session GUID resolves through one correlation activity and stream ID to in-window SERVER_INPUT_STARVATION events'];
  }

  return {
    oracle:'rf1733-audio-correlation-oracle-v1',
    verdict,
    reasons,
    evidence:{
      event_rows:rows.length,
      control_window_manifest_glitch_rows:manifestRows.length,
      positive_session_rows:positiveSessions.length,
      absent_guid_negative_matches:negativeSessions.length,
      positive_activities:positiveActivities.length,
      service_stream_create_rows:streamCreates.length,
      client_initialize_rows:clientInitializes.length,
      attributed_starvation_rows:glitches.length,
      foreign_window_glitch_rows:foreignWindowGlitches.length,
      link:activity ? {
        activity_id:activity,
        stream_ids:streamIds,
        first_glitch_qpc:glitches[0]?.qpc ?? null,
        last_glitch_qpc:glitches.at(-1)?.qpc ?? null,
      } : null,
      control:{
        pid:controlPid,
        session_guid:control.session_guid ?? null,
        start_qpc:control.start_qpc ?? null,
        load_start_qpc:control.load_start_qpc ?? null,
        load_end_qpc:control.load_end_qpc ?? null,
        end_qpc:control.end_qpc ?? null,
      },
      captures:Object.fromEntries(captures.map(capture => [capture.label,{
        event_rows:capture.event_rows,
        events_lost:capture.events_lost,
        buffers_lost:capture.buffers_lost,
        stop_status:capture.stop_status,
      }])),
    },
    scope:verdict === 'Pass' ?
      'test-only feasibility of exact session attribution for WASAPI shared-mode SERVER_INPUT_STARVATION; physical output xrun coverage remains out of scope' :
      'session-attributed device xrun/glitch observation is not established; zero glitches are not inferred',
  };
}

function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1733-audio-correlation.mjs <probe-output-dir>');
    process.exitCode = 64;
    return;
  }
  try {
    const report = auditAudioCorrelation(resolve(dir));
    writeFileSync(join(resolve(dir),'audio-correlation-oracle.json'),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify(report,null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 3;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) main();
