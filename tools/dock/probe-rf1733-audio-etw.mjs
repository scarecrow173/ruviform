// Bounded Microsoft-Windows-Audio glitch ETW positive-control probe.
// It captures only while the private throwaway WASAPI stream runs and leaves
// raw ETL plus normalized rows for the independent oracle audit.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { AUDIO_GLITCH_KEYWORD, AUDIO_PROVIDER, exportXml, parseXmlEvents, sha256File, startTrace, stopTrace, writeJson, writeJsonl } from './etw.mjs';

const sha256 = value => createHash('sha256').update(value).digest('hex');

function fail(message, code = 1) {
  console.error(message);
  process.exitCode = code;
}

async function main() {
  const [binaryArg,outArg] = process.argv.slice(2);
  if (!binaryArg || !outArg) {
    fail('usage: node tools/dock/probe-rf1733-audio-etw.mjs <plugin-dock-b0-perf-rf1733.exe> <fresh-output-dir>');
    return;
  }
  const binary = resolve(binaryArg), out = resolve(outArg);
  if (!existsSync(binary)) return fail(`binary missing: ${binary}`);
  if (existsSync(out)) return fail(`output exists: ${out}`);
  mkdirSync(out);

  const sessionName = `rf1733-audio-${process.pid}-${Date.now().toString(36)}`;
  const etl = join(out,'audio-glitch.etl');
  let trace = null;
  let control = null;
  try {
    trace = startTrace({name:sessionName,provider:AUDIO_PROVIDER,keyword:AUDIO_GLITCH_KEYWORD,etl});
    control = spawnSync(binary,['--audio-glitch-control'],{encoding:'utf8',timeout:10_000});
    writeFileSync(join(out,'audio-glitch-control.stdout.txt'),control.stdout ?? '',{flag:'wx'});
    writeFileSync(join(out,'audio-glitch-control.stderr.txt'),control.stderr ?? '',{flag:'wx'});
    try {
      writeJson(join(out,'audio-glitch-control.json'),JSON.parse(control.stdout));
    } catch {
      writeJson(join(out,'audio-glitch-control.json'),{parse_error:true});
    }
  } finally {
    if (trace) trace = stopTrace(trace);
  }

  const xml = etl.replace(/\.etl$/i,'.xml');
  exportXml(trace,xml);
  const events = parseXmlEvents(xml);
  const rows = events.filter(event => event.provider === AUDIO_PROVIDER.toUpperCase()).map(event => ({
    schema:'rf1733-audio-glitch-event-v1',
    qpc:event.qpc,pid:event.pid,tid:event.tid,event_id:event.event_id,version:event.version,
    opcode:event.opcode,task:event.task,keywords:event.keywords,data:event.data,
  }));
  const rowsFile = join(out,'audio-glitch-events.jsonl');
  writeJsonl(rowsFile,rows);
  const header = events.find(event => event.data.EventsLost != null || event.data.BuffersLost != null);
  writeJson(join(out,'audio-glitch-etw.json'),{
    schema:'rf1733-audio-glitch-etw-v1',
    provider:AUDIO_PROVIDER,
    keyword:AUDIO_GLITCH_KEYWORD,
    session:sessionName,
    qpc_clock:'perf',
    etl_file:etl,
    etl_sha256:sha256File(etl),
    xml_sha256:sha256File(xml),
    events_file:'audio-glitch-events.jsonl',
    events_sha256:sha256File(rowsFile),
    event_rows:rows.length,
    events_lost:header?.data.EventsLost ?? null,
    buffers_lost:header?.data.BuffersLost ?? null,
    tracerpt_xml_deleted:true,
    stop_status:trace.stop?.status ?? null,
    control:{
      executable_sha256:sha256File(binary),
      pid:control?.pid ?? null,
      status:control?.status ?? null,
      signal:control?.signal ?? null,
      timed_out:control?.error?.code === 'ETIMEDOUT',
      stdout_sha256:sha256(control?.stdout ?? ''),
      stderr_sha256:sha256(control?.stderr ?? ''),
    },
    scope:'all Microsoft-Windows-Audio GlitchKeyword events emitted during the bounded private-stream control; no machine-wide input or priority manipulation',
  });
  rmSync(xml,{force:true});
  if (control?.error) return fail(`audio glitch control failed to complete: ${control.error.message}`);
  if (control?.status !== 0) return fail(`audio glitch control exited ${control?.status}`);
}

main().catch(error => fail(error instanceof Error ? error.message : String(error)));
