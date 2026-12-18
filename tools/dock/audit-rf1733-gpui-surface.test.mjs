import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { auditGpuiSurface } from './audit-rf1733-gpui-surface.mjs';

const PID = 4321;
const HZ = 10_000_000;
const BEFORE_CREATE = 1_000;
const BEFORE_CLOSE = 5_000_000;
const sha256 = text => createHash('sha256').update(text).digest('hex');
const jsonl = rows => rows.map(row => JSON.stringify(row)).join('\n') + (rows.length ? '\n' : '');

function textureRow(eventId,opcode,pointer,width,height,qpc,pid=PID) {
  return {
    schema:'rf1733-gpui-surface-event-v1',
    capture:'d3d11',
    provider:'{DB6F6DDB-AC77-4E88-8253-819DF9BBF140}',
    event_id:eventId,
    version:0,
    opcode,
    task:6,
    task_name:'Texture2D',
    keywords:'0x8000000000000004',
    activity_id:'{00000000-0000-0000-0000-000000000000}',
    qpc,
    pid,
    tid:99,
    data:{pID3D11Resource:pointer,Width:width,Height:height,Format:87,BindFlags:32},
  };
}

function passRows() {
  return [
    textureRow(12,1,'0XAAAA',320,240,BEFORE_CREATE+500),
    textureRow(12,1,'0XBBBB',320,240,BEFORE_CREATE+900),
    textureRow(12,1,'0XCCCC',1,1,BEFORE_CREATE+200),
    textureRow(13,2,'0XAAAA',320,240,BEFORE_CLOSE+1000),
    textureRow(13,2,'0XBBBB',320,240,BEFORE_CLOSE+1500),
    {
      schema:'rf1733-gpui-surface-event-v1',capture:'dxgi',
      provider:'{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}',event_id:178,version:0,opcode:1,
      task:80,task_name:'IDXGISwapChain_Present',keywords:'0x1',
      activity_id:'{00000000-0000-0000-0000-000000000000}',
      qpc:BEFORE_CREATE+1200,pid:PID,tid:99,data:{pIDXGISwapChain:'0X1'},
    },
  ];
}

function fixture(rows,{captures=['d3d11','dxgi'],control={},meta={}}={}) {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-gpui-surface-'));
  const text = jsonl(rows);
  writeFileSync(join(dir,'gpui-surface-events.jsonl'),text);
  writeFileSync(join(dir,'gpui-surface-control.json'),JSON.stringify({
    schema:'rf1733-gpui-surface-control-v1',
    qpc_hz:HZ,
    host_pid:PID,
    surface_window:2,
    logical_size:[320,240],
    physical_size:[320,240],
    before_create_qpc:BEFORE_CREATE,
    after_create_qpc:BEFORE_CREATE+10,
    ready_qpc:BEFORE_CREATE+2000,
    before_close_request_qpc:BEFORE_CLOSE,
    after_close_request_qpc:BEFORE_CLOSE+5,
    after_close_wait_qpc:BEFORE_CLOSE+3000,
    ...control,
  }));
  writeFileSync(join(dir,'gpui-surface-etw.json'),JSON.stringify({
    schema:'rf1733-gpui-surface-etw-v1',
    events_sha256:sha256(text),
    event_rows:rows.length,
    captures:captures.map(label => ({
      label,provider:'{00000000-0000-0000-0000-000000000000}',keyword:'0x0',session:label,
      qpc_clock:'perf',etl_file:`${label}.etl`,etl_sha256:'0'.repeat(64),xml_sha256:'0'.repeat(64),
      tracerpt_xml_deleted:true,event_rows:rows.filter(row => row.capture === label).length,
      events_lost:0,buffers_lost:0,stop_status:0,
    })),
    control:{pid:PID,status:0},
    ...meta,
  }));
  return dir;
}

test('gpui surface oracle passes when every exact-size object retires within one second of close', () => {
  const report = auditGpuiSurface(fixture(passRows()));
  assert.equal(report.verdict,'Pass');
  assert.equal(report.evidence.exact_size_objects,2);
  assert.equal(report.evidence.timely_retired_objects,2);
  assert.equal(report.evidence.ambient_create_rows,1);
});

test('gpui surface oracle fails when a created object never emits a destroy event', () => {
  const rows = passRows().filter(row => !(row.event_id === 13 && row.data.pID3D11Resource === '0XBBBB'));
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'Fail');
  assert.equal(report.evidence.leaking_objects,1);
  assert.equal(report.evidence.timely_retired_objects,1);
});

test('gpui surface oracle fails when retirement is later than one second', () => {
  const rows = passRows().map(row => row.event_id === 13 ?
    {...row,qpc:BEFORE_CLOSE + 2*HZ} : row);
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'Fail');
  assert.equal(report.evidence.late_retired_objects,2);
});

test('gpui surface oracle is unsupported when no exact-size create event exists', () => {
  const rows = passRows().filter(row => !(row.event_id === 12 && row.data.Width === 320));
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'Unsupported');
  assert.equal(report.evidence.exact_size_objects,0);
});

test('gpui surface oracle is not run when events were lost in capture', () => {
  const rows = passRows();
  const dir = mkdtempSync(join(tmpdir(),'rf1733-gpui-surface-'));
  const text = jsonl(rows);
  writeFileSync(join(dir,'gpui-surface-events.jsonl'),text);
  writeFileSync(join(dir,'gpui-surface-control.json'),JSON.stringify({
    schema:'rf1733-gpui-surface-control-v1',qpc_hz:HZ,host_pid:PID,surface_window:2,
    logical_size:[320,240],physical_size:[320,240],
    before_create_qpc:BEFORE_CREATE,before_close_request_qpc:BEFORE_CLOSE,
  }));
  writeFileSync(join(dir,'gpui-surface-etw.json'),JSON.stringify({
    schema:'rf1733-gpui-surface-etw-v1',events_sha256:sha256(text),event_rows:rows.length,
    captures:['d3d11','dxgi'].map(label => ({
      label,provider:'{00000000-0000-0000-0000-000000000000}',keyword:'0x0',session:label,
      qpc_clock:'perf',etl_file:`${label}.etl`,etl_sha256:'0'.repeat(64),xml_sha256:'0'.repeat(64),
      tracerpt_xml_deleted:true,event_rows:0,
      events_lost:label === 'd3d11' ? 3 : 0,buffers_lost:0,stop_status:0,
    })),
    control:{pid:PID,status:0},
  }));
  const report = auditGpuiSurface(dir);
  assert.equal(report.verdict,'NotRun');
});

test('gpui surface oracle is not run when the absent-size negative lookup matches', () => {
  const rows = [...passRows(),textureRow(12,1,'0XDDDD',319,241,BEFORE_CREATE+700)];
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'NotRun');
  assert.equal(report.evidence.negative_size_create_rows,1);
});

test('gpui surface oracle is not run when an object retires before the close request', () => {
  const rows = passRows().map(row => row.event_id === 13 && row.data.pID3D11Resource === '0XAAAA' ?
    {...row,qpc:BEFORE_CLOSE-100} : row);
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'NotRun');
  assert.equal(report.evidence.pre_close_retired_objects,1);
});

test('gpui surface oracle is not run when a required capture is absent', () => {
  const report = auditGpuiSurface(fixture(passRows(),{captures:['d3d11']}));
  assert.equal(report.verdict,'NotRun');
});

test('gpui surface oracle ignores creates outside the lifetime window', () => {
  const rows = [...passRows(),textureRow(12,1,'0XEEEE',320,240,BEFORE_CLOSE+100)];
  const report = auditGpuiSurface(fixture(rows));
  assert.equal(report.verdict,'Pass');
  assert.equal(report.evidence.exact_size_objects,2);
});
