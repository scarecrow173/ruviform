// Shared export helpers for the RF#1733 GPUI-surface texture-lifetime chain.
// The D3D11 Resources keyword exposes Texture2D create (event 12, opcode 1)
// and destroy (event 13, opcode 2) rows keyed by the pID3D11Resource object
// pointer; DXGI supplies the swapchain context. Neither stream is a verdict:
// the auditor in audit-rf1733-gpui-surface.mjs owns Pass/Fail/NotRun.
import { createHash } from 'node:crypto';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  D3D11_PROVIDER,
  D3D11_RESOURCES_KEYWORD,
  exportXml,
  parseXmlEvents,
  sha256File,
  writeJson,
  writeJsonl,
} from './etw.mjs';

export const DXGI_PROVIDER = '{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}';
export const GPUI_SURFACE_ALL_KEYWORDS = '0xffffffffffffffff';
export const GPUI_SURFACE_PROVIDER_SPECS = Object.freeze([
  {label:'d3d11',provider:D3D11_PROVIDER,keyword:D3D11_RESOURCES_KEYWORD},
  {label:'dxgi',provider:DXGI_PROVIDER,keyword:GPUI_SURFACE_ALL_KEYWORDS},
]);

function exportTrace(trace) {
  const xml = trace.etl.replace(/\.etl$/i,'.xml');
  exportXml(trace,xml);
  const events = parseXmlEvents(xml);
  const rows = events.filter(event => event.provider === trace.provider.toUpperCase()).map(event => ({
    schema:'rf1733-gpui-surface-event-v1',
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

export function exportGpuiSurfaceTraces(traces) {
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
  writeFileSync(join(out,'gpui-surface-control.stdout.txt'),control?.stdout ?? '',{flag:'wx'});
  writeFileSync(join(out,'gpui-surface-control.stderr.txt'),control?.stderr ?? '',{flag:'wx'});
  try {
    writeJson(join(out,'gpui-surface-control.json'),JSON.parse(control?.stdout ?? ''));
  } catch {
    writeJson(join(out,'gpui-surface-control.json'),{parse_error:true});
  }
}

export function writeGpuiSurfaceArtifacts(out,traces,control,executable,scope) {
  writeControl(out,control);
  const {rows,captures} = exportGpuiSurfaceTraces(traces);
  const rowsFile = join(out,'gpui-surface-events.jsonl');
  writeJsonl(rowsFile,rows);
  writeJson(join(out,'gpui-surface-etw.json'),{
    schema:'rf1733-gpui-surface-etw-v1',
    events_file:'gpui-surface-events.jsonl',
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
