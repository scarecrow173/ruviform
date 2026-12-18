// Independent RF#1733 GPUI-surface texture-retirement oracle. The auditor
// reconstructs per-object Texture2D lifetimes from the D3D11 Resources stream
// (create event 12/opcode 1, destroy event 13/opcode 2, identity =
// pID3D11Resource) and tests them against the control's QPC markers: exact-size
// textures of the controlled GPUI surface must be created after surface
// creation and destroyed within one second of the close request. Rows are
// evidence, never verdicts; this file owns Pass/Fail/NotRun/Unsupported.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const TEXTURE_CREATE_EVENT = 12;
const TEXTURE_DESTROY_EVENT = 13;
const OPCODE_START = 1;
const OPCODE_STOP = 2;
const RETIREMENT_WINDOW_SECONDS = 1;

function readJsonl(file) {
  return readFileSync(file,'utf8').split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line));
}

function validQpc(row) {
  return Number.isSafeInteger(row.qpc) && row.qpc > 0;
}

function isTextureRow(row,eventId,opcode) {
  return row.event_id === eventId && row.opcode === opcode && row.task_name === 'Texture2D';
}

function sizeOf(row) {
  return [Number(row.data?.Width),Number(row.data?.Height)];
}

export function auditGpuiSurface(dir) {
  const metaPath = join(dir,'gpui-surface-etw.json');
  const rowsPath = join(dir,'gpui-surface-events.jsonl');
  const controlPath = join(dir,'gpui-surface-control.json');
  for (const file of [metaPath,rowsPath,controlPath])
    if (!existsSync(file)) throw Error(`missing GPUI surface artifact: ${file}`);
  const meta = JSON.parse(readFileSync(metaPath,'utf8'));
  const control = JSON.parse(readFileSync(controlPath,'utf8'));
  const rows = readJsonl(rowsPath);
  const rowsHash = createHash('sha256').update(readFileSync(rowsPath)).digest('hex');
  if (meta.schema !== 'rf1733-gpui-surface-etw-v1' || rowsHash !== meta.events_sha256 ||
    rows.length !== meta.event_rows) throw Error('GPUI surface artifact hash/count mismatch');

  const captures = Array.isArray(meta.captures) ? meta.captures : [];
  const incomplete = captures.filter(capture =>
    Number(capture.events_lost ?? 1) !== 0 || Number(capture.buffers_lost ?? 1) !== 0 ||
    capture.stop_status !== 0);
  const labels = new Set(captures.map(capture => capture.label));
  const controlPid = control.host_pid;
  const controlStatus = meta.control?.status;

  for (const [index,row] of rows.entries()) {
    if (row.schema !== 'rf1733-gpui-surface-event-v1' || !validQpc(row) ||
      typeof row.capture !== 'string' || typeof row.provider !== 'string')
      throw Error(`malformed GPUI surface event ${index}`);
  }

  const hz = Number(control.qpc_hz);
  const beforeCreate = Number(control.before_create_qpc);
  const beforeClose = Number(control.before_close_request_qpc);
  const markersValid = Number.isSafeInteger(hz) && hz > 0 &&
    Number.isSafeInteger(beforeCreate) && Number.isSafeInteger(beforeClose) &&
    beforeClose > beforeCreate;
  const physical = Array.isArray(control.physical_size) ? control.physical_size : null;
  const logical = Array.isArray(control.logical_size) ? control.logical_size : null;
  const expected = physical ?? logical;
  const expectedValid = Array.isArray(expected) && expected.length === 2 &&
    expected.every(value => Number.isSafeInteger(Number(value)) && Number(value) > 0);

  const d3dRows = rows.filter(row => row.capture === 'd3d11' && row.pid === controlPid);
  const [w,h] = expectedValid ? expected.map(Number) : [0,0];
  const negativeW = w - 1, negativeH = h + 1;
  const inWindow = markersValid && expectedValid;
  const creates = inWindow ? d3dRows.filter(row =>
    isTextureRow(row,TEXTURE_CREATE_EVENT,OPCODE_START) &&
    row.qpc >= beforeCreate && row.qpc < beforeClose &&
    sizeOf(row)[0] === w && sizeOf(row)[1] === h) : [];
  const negativeCreates = inWindow ? d3dRows.filter(row =>
    isTextureRow(row,TEXTURE_CREATE_EVENT,OPCODE_START) &&
    sizeOf(row)[0] === negativeW && sizeOf(row)[1] === negativeH) : [];
  const destroys = d3dRows.filter(row => isTextureRow(row,TEXTURE_DESTROY_EVENT,OPCODE_STOP));

  const objects = new Map();
  for (const create of creates) {
    const pointer = String(create.data?.pID3D11Resource ?? '');
    if (pointer && !objects.has(pointer)) objects.set(pointer,{create,destroy:null});
  }
  for (const object of objects.values()) {
    object.destroy = destroys.find(row =>
      String(row.data?.pID3D11Resource ?? '') === String(object.create.data?.pID3D11Resource)) ?? null;
  }
  const objectList = [...objects.values()];
  const preCloseRetired = objectList.filter(object => object.destroy && object.destroy.qpc < beforeClose);
  const timely = objectList.filter(object => object.destroy &&
    object.destroy.qpc >= beforeClose &&
    object.destroy.qpc <= beforeClose + hz * RETIREMENT_WINDOW_SECONDS);
  const late = objectList.filter(object => object.destroy &&
    object.destroy.qpc > beforeClose + hz * RETIREMENT_WINDOW_SECONDS);
  const leaking = objectList.filter(object => !object.destroy);
  const ambientCreates = inWindow ? d3dRows.filter(row =>
    isTextureRow(row,TEXTURE_CREATE_EVENT,OPCODE_START) &&
    (sizeOf(row)[0] !== w || sizeOf(row)[1] !== h)).length : 0;

  let verdict, reasons;
  if (!['d3d11','dxgi'].every(label => labels.has(label))) {
    verdict = 'NotRun';
    reasons = ['one or more required ETW captures are absent'];
  } else if (incomplete.length || controlStatus !== 0 || control.parse_error) {
    verdict = 'NotRun';
    reasons = [`capture/control incomplete: captures=${incomplete.map(capture => capture.label).join(',') || 'complete'}, control=${controlStatus}`];
  } else if (!markersValid || !expectedValid) {
    verdict = 'NotRun';
    reasons = ['the GPUI surface control did not produce valid QPC markers or an expected surface size'];
  } else if (control.schema !== 'rf1733-gpui-surface-control-v1') {
    verdict = 'NotRun';
    reasons = [`unexpected control schema: ${control.schema ?? 'missing'}`];
  } else if (negativeCreates.length) {
    verdict = 'NotRun';
    reasons = ['the predeclared absent-size negative lookup unexpectedly matched texture create rows; dimension matching is contaminated'];
  } else if (!objectList.length) {
    verdict = 'Unsupported';
    reasons = [`no Texture2D create event for the controlled ${w}x${h} GPUI surface appears in the D3D11 Resources stream; the ETW layer exposes nothing to correlate at surface granularity`];
  } else if (preCloseRetired.length) {
    verdict = 'NotRun';
    reasons = [`${preCloseRetired.length} controlled-surface texture object(s) retired before the close request; close-time retirement cannot be assessed`];
  } else if (!late.length && !leaking.length && timely.length === objectList.length) {
    verdict = 'Pass';
    reasons = [`all ${objectList.length} exact-size Texture2D object(s) of the controlled GPUI surface were created inside the lifetime window and retired within ${RETIREMENT_WINDOW_SECONDS}s of the close request`];
  } else {
    verdict = 'Fail';
    reasons = [
      ...(leaking.length ? [`${leaking.length} exact-size Texture2D object(s) have no destroy event before capture end`] : []),
      ...(late.length ? [`${late.length} exact-size Texture2D object(s) retired later than ${RETIREMENT_WINDOW_SECONDS}s after the close request`] : []),
    ];
  }

  const destroyQpcs = timely.map(object => object.destroy.qpc);
  return {
    oracle:'rf1733-gpui-surface-texture-oracle-v1',
    verdict,
    reasons,
    evidence:{
      event_rows:rows.length,
      expected_size:[w,h],
      exact_size_create_rows:creates.length,
      exact_size_objects:objectList.length,
      negative_size_create_rows:negativeCreates.length,
      ambient_create_rows:ambientCreates,
      pre_close_retired_objects:preCloseRetired.length,
      timely_retired_objects:timely.length,
      late_retired_objects:late.length,
      leaking_objects:leaking.length,
      objects:objectList.map(object => ({
        pointer:object.create.data.pID3D11Resource,
        format:object.create.data.Format ?? null,
        bind_flags:object.create.data.BindFlags ?? null,
        create_qpc:object.create.qpc,
        destroy_qpc:object.destroy?.qpc ?? null,
        retirement_delay_ms:object.destroy ?
          Math.round(((object.destroy.qpc - beforeClose) / hz) * 100_000) / 100 : null,
      })),
      first_timely_destroy_qpc:destroyQpcs.length ? Math.min(...destroyQpcs) : null,
      last_timely_destroy_qpc:destroyQpcs.length ? Math.max(...destroyQpcs) : null,
      control:{
        pid:controlPid,
        surface_window:control.surface_window ?? null,
        before_create_qpc:control.before_create_qpc ?? null,
        ready_qpc:control.ready_qpc ?? null,
        before_close_request_qpc:control.before_close_request_qpc ?? null,
        after_close_wait_qpc:control.after_close_wait_qpc ?? null,
      },
      captures:Object.fromEntries(captures.map(capture => [capture.label,{
        event_rows:capture.event_rows,
        events_lost:capture.events_lost,
        buffers_lost:capture.buffers_lost,
        stop_status:capture.stop_status,
      }])),
    },
    scope:verdict === 'Pass' ?
      'test-only positive control: D3D11 Texture2D object lifetimes are observable at GPUI surface granularity when the surface owns GPU resources; native Win32 child-HWND editors own no such resources (see texture-native-etw evidence), so editor-surface granularity requires the editor or its host integration to allocate GPU objects' :
      verdict === 'Unsupported' ?
        'the D3D11 Resources ETW stream exposes no texture objects for the controlled GPU-rendered surface; texture retirement cannot be observed at this layer' :
        'GPUI surface texture retirement is not confirmed; zero or late retirement is not inferred as Pass',
  };
}

function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node tools/dock/audit-rf1733-gpui-surface.mjs <probe-output-dir>');
    process.exitCode = 64;
    return;
  }
  try {
    const report = auditGpuiSurface(resolve(dir));
    writeFileSync(join(resolve(dir),'gpui-surface-oracle.json'),JSON.stringify(report,null,2) + '\n',{flag:'wx'});
    console.log(JSON.stringify(report,null,2));
    process.exitCode = report.verdict === 'Pass' ? 0 : report.verdict === 'NotRun' ? 2 : 3;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) main();
