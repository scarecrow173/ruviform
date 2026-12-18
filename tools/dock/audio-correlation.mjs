// Shared export helpers for the RF#1733 audio session-attribution chain.
import { createHash } from 'node:crypto';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  AUDIO_CLIENT_PROVIDER,
  AUDIO_CROSSPROCESS_PROVIDER,
  AUDIO_GLITCH_KEYWORD,
  AUDIO_PROVIDER,
  AUDIO_SERVICE_PROVIDER,
  exportXml,
  parseXmlEvents,
  sha256File,
  writeJson,
  writeJsonl,
} from './etw.mjs';

export const AUDIO_CORRELATION_ALL_KEYWORDS = '0xffffffffffffffff';
export const AUDIO_CORRELATION_PROVIDER_SPECS = Object.freeze([
  {label:'glitch',provider:AUDIO_PROVIDER,keyword:AUDIO_GLITCH_KEYWORD},
  {label:'client',provider:AUDIO_CLIENT_PROVIDER,keyword:AUDIO_CORRELATION_ALL_KEYWORDS},
  {label:'service',provider:AUDIO_SERVICE_PROVIDER,keyword:AUDIO_CORRELATION_ALL_KEYWORDS},
  {label:'crossprocess',provider:AUDIO_CROSSPROCESS_PROVIDER,keyword:AUDIO_CORRELATION_ALL_KEYWORDS},
]);

function exportTrace(trace) {
  const xml = trace.etl.replace(/\.etl$/i,'.xml');
  exportXml(trace,xml);
  const events = parseXmlEvents(xml);
  const rows = events.filter(event => event.provider === trace.provider.toUpperCase()).map(event => ({
    schema:'rf1733-audio-correlation-event-v1',
    capture:trace.label,
    provider:event.provider,
    event_id:event.event_id,
    version:event.version,
    opcode:event.opcode,
    task:event.task,
    task_name:event.task_name,
    keywords:event.keywords,
    activity_id:event.activity_id,
    qpc:event.qpc,
    pid:event.pid,
    tid:event.tid,
    data:event.data,
  }));
  const header = events.find(event => event.data.EventsLost != null || event.data.BuffersLost != null);
  const xmlSha256 = sha256File(xml);
  rmSync(xml,{force:true});
  return {
    rows,
    capture:{
      label:trace.label,
      provider:trace.provider,
      keyword:trace.keyword,
      session:trace.name,
      qpc_clock:'perf',
      etl_file:trace.etl,
      etl_sha256:sha256File(trace.etl),
      xml_sha256:xmlSha256,
      tracerpt_xml_deleted:true,
      event_rows:rows.length,
      events_lost:header?.data.EventsLost ?? null,
      buffers_lost:header?.data.BuffersLost ?? null,
      stop_status:trace.stop?.status ?? null,
    },
  };
}

export function exportAudioCorrelationTraces(traces) {
  const rows = [];
  const captures = [];
  for (const trace of traces) {
    const exported = exportTrace(trace);
    rows.push(...exported.rows);
    captures.push(exported.capture);
  }
  rows.sort((a,b) => a.qpc - b.qpc || a.capture.localeCompare(b.capture));
  return {rows,captures};
}

function writeControl(out,control) {
  writeFileSync(join(out,'audio-correlation-control.stdout.txt'),control?.stdout ?? '',{flag:'wx'});
  writeFileSync(join(out,'audio-correlation-control.stderr.txt'),control?.stderr ?? '',{flag:'wx'});
  try {
    writeJson(join(out,'audio-correlation-control.json'),JSON.parse(control?.stdout ?? ''));
  } catch {
    writeJson(join(out,'audio-correlation-control.json'),{parse_error:true});
  }
}

export function writeAudioCorrelationArtifacts(out,traces,control,executable,scope) {
  writeControl(out,control);
  const {rows,captures} = exportAudioCorrelationTraces(traces);
  const rowsFile = join(out,'audio-correlation-events.jsonl');
  writeJsonl(rowsFile,rows);
  writeJson(join(out,'audio-correlation-etw.json'),{
    schema:'rf1733-audio-correlation-etw-v1',
    events_file:'audio-correlation-events.jsonl',
    events_sha256:sha256File(rowsFile),
    event_rows:rows.length,
    captures,
    control:{
      executable_sha256:sha256File(executable),
      pid:control?.pid ?? null,
      status:control?.status ?? null,
      signal:control?.signal ?? null,
      timed_out:control?.error?.code === 'ETIMEDOUT',
      stdout_sha256:createHash('sha256').update(control?.stdout ?? '').digest('hex'),
      stderr_sha256:createHash('sha256').update(control?.stderr ?? '').digest('hex'),
    },
    scope,
  });
  return {event_rows:rows.length,captures};
}
