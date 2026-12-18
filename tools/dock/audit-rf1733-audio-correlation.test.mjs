import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { auditAudioCorrelation } from './audit-rf1733-audio-correlation.mjs';

const SESSION = 'BDFD898C-53F4-4651-A5B3-122CEC73F78E';
const ACTIVITY = '2B55D282-178E-4B0C-B02C-A532B21587E4';
const PID = 1234;
const STREAM = 1302;
const sha256 = text => createHash('sha256').update(text).digest('hex');
const jsonl = rows => rows.map(row => JSON.stringify(row)).join('\n') + (rows.length ? '\n' : '');
const guid = value => `{${value.toLowerCase()}}`;

function row(capture,taskName,data,extra={}) {
  return {
    schema:'rf1733-audio-correlation-event-v1',
    capture,
    provider:`{00000000-0000-0000-0000-00000000000${capture.length}}`,
    event_id:0,
    version:0,
    opcode:0,
    task:0,
    task_name:taskName,
    keywords:'0x2',
    activity_id:guid(extra.activity ?? ACTIVITY),
    qpc:extra.qpc ?? 100,
    pid:extra.pid ?? PID,
    tid:99,
    data,
  };
}

function chain({glitches=1,sessionGuid=SESSION,activity=ACTIVITY,stream=STREAM}={}) {
  const sessionId = `{0.0.0.00000000}.{endpoint}|C:\\probe.exe%b{${sessionGuid}}|1%b${PID}`;
  const rows = [
    row('service','SessionCreated',{SessionInstanceId:sessionId,ProcessId:PID,SessionOptions:'0XA'},{activity,qpc:90,pid:4280}),
    row('service','CreatingAudioStream',{ClientProcessId:PID,Type:0,StreamId:stream,Category:0},{activity,qpc:91,pid:4280}),
    row('client','AudioClientInitialize',{AudioClientGuidId:guid(activity),StreamId:stream,EndpointId:'{0.0.0.00000000}.{endpoint}'},{activity,qpc:92}),
  ];
  for (let index = 0; index < glitches; index += 1) {
    rows.push(row('crossprocess','Glitch',{
      ContextId:guid(activity),glitchTypeEnum:5,
      glitchTypeString:'CpGlitchEvent::SERVER_INPUT_STARVATION',numGlitches:1,
    },{qpc:120+index,pid:45340}));
  }
  rows.push(row('glitch',null,{BufferSize:8448},{qpc:120,pid:45340,activity:'00000000-0000-0000-0000-000000000000'}));
  return rows;
}

function fixture(rows,{captures=['glitch','client','service','crossprocess'],control={}}={}) {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-audio-correlation-'));
  const text = jsonl(rows);
  writeFileSync(join(dir,'audio-correlation-events.jsonl'),text);
  writeFileSync(join(dir,'audio-correlation-control.json'),JSON.stringify({
    host_pid:PID,
    session_guid:SESSION,
    start_qpc:90,
    load_start_qpc:100,
    load_end_qpc:150,
    end_qpc:200,
    ...control,
  }));
  writeFileSync(join(dir,'audio-correlation-etw.json'),JSON.stringify({
    schema:'rf1733-audio-correlation-etw-v1',
    events_sha256:sha256(text),
    event_rows:rows.length,
    captures:captures.map(label => ({
      label,provider:'{00000000-0000-0000-0000-000000000000}',keyword:'0x0',session:label,
      qpc_clock:'perf',etl_file:`${label}.etl`,etl_sha256:'0'.repeat(64),xml_sha256:'0'.repeat(64),
      tracerpt_xml_deleted:true,event_rows:rows.filter(row => row.capture === label).length,
      events_lost:0,buffers_lost:0,stop_status:0,
    })),
    control:{pid:PID,status:0},
  }));
  return dir;
}

test('audio correlation oracle passes only through the exact session/stream/glitch chain', () => {
  const report = auditAudioCorrelation(fixture(chain()));
  assert.equal(report.verdict,'Pass');
  assert.equal(report.evidence.positive_session_rows,1);
  assert.equal(report.evidence.attributed_starvation_rows,1);
  assert.equal(report.evidence.link.stream_ids[0],STREAM);
});

test('audio correlation oracle stays unsupported when the exact session never appears', () => {
  const rows = chain().filter(row => row.task_name !== 'SessionCreated');
  const report = auditAudioCorrelation(fixture(rows));
  assert.equal(report.verdict,'Unsupported');
  assert.equal(report.evidence.positive_session_rows,0);
});

test('audio correlation oracle never infers zero from a starvation-free control window', () => {
  const report = auditAudioCorrelation(fixture(chain({glitches:0})));
  assert.equal(report.verdict,'NotRun');
  assert.equal(report.evidence.attributed_starvation_rows,0);
});

test('audio correlation oracle rejects ambiguous exact-session activities', () => {
  const rows = chain();
  rows.push(row('service','SessionCreated',{
    SessionInstanceId:`{0.0.0.00000000}.{endpoint}|C:\\probe.exe%b{${SESSION}}|1%b${PID}`,
    ProcessId:PID,
  },{activity:'AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA',qpc:93,pid:4280}));
  const report = auditAudioCorrelation(fixture(rows));
  assert.equal(report.verdict,'Unsupported');
  assert.equal(report.evidence.positive_activities,2);
});
