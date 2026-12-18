import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { auditAudioEtw } from './audit-rf1733-audio-etw.mjs';

const SESSION = 'BDFD898C-53F4-4651-A5B3-122CEC73F78E';
const sha256 = text => createHash('sha256').update(text).digest('hex');
const jsonl = rows => rows.map(row => JSON.stringify(row)).join('\n') + (rows.length ? '\n' : '');

function fixture(rows) {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-audio-etw-'));
  const text = jsonl(rows);
  writeFileSync(join(dir,'audio-glitch-events.jsonl'),text);
  writeFileSync(join(dir,'audio-glitch-control.json'),JSON.stringify({
    session_guid:SESSION,
    endpoint_hash:'bafff02f6ccd56b8bfdac4447a16711a66270ddf87ef55e3eeb21bdb34f2b430',
    start_qpc:90,
    load_start_qpc:100,
    load_end_qpc:150,
    end_qpc:200,
  }));
  writeFileSync(join(dir,'audio-glitch-etw.json'),JSON.stringify({
    schema:'rf1733-audio-glitch-etw-v1',
    events_sha256:sha256(text),
    event_rows:rows.length,
    events_lost:0,
    buffers_lost:0,
    stop_status:0,
    control:{pid:123,status:0},
  }));
  return dir;
}

const event = data => ({schema:'rf1733-audio-glitch-event-v1', qpc:120, pid:123, tid:456,
  event_id:1, version:1, opcode:1, task:1, keywords:'0x0400000000000000', data});

test('audio glitch oracle passes only with an exact session GUID payload match', () => {
  const report = auditAudioEtw(fixture([event({SessionGuid:SESSION})]));
  assert.equal(report.verdict,'Pass');
  assert.equal(report.evidence.session_guid_exact_matches,1);
  assert.equal(report.evidence.absent_guid_negative_matches,0);
});

test('audio glitch oracle does not attribute unlabelled shared-endpoint glitch events', () => {
  const report = auditAudioEtw(fixture([event({BufferSize:1056})]));
  assert.equal(report.verdict,'Unsupported');
  assert.equal(report.evidence.session_guid_exact_matches,0);
});

test('audio glitch oracle never infers zero from an empty capture', () => {
  const report = auditAudioEtw(fixture([]));
  assert.equal(report.verdict,'NotRun');
  assert.match(report.reasons[0],/no provider events/);
});
