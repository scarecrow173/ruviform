// Read-only second check for the original nine-step VST3 run (#1242).
// Supply receipts recorded separately at acquisition. Hashing an untrusted
// directory now and passing those hashes back cannot establish provenance.
import { createHash } from 'node:crypto';
import { lstat } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { functional } from './audit-functional.mjs';
import { actual, check, digest, natural, positive, records } from './native-common.mjs';

const files = [
  ['functional.jsonl', 15, 4],
  ['child-input.jsonl', 16384, 4],
  ['audio.jsonl', 25000, 32],
];

// Never echo a local path, a window title or malformed input into a report.
async function source(dir, [name, limit, mib], expected) {
  const file = join(dir, name);
  const rows = [], hash = createHash('sha256');
  try {
    const stat = await lstat(file);
    check(stat.isFile() && stat.size <= mib * 1024 ** 2, 'source bounds');
    for await (const row of records(file, false, hash)) {
      check(rows.length < limit, 'too many records');
      rows.push(row);
    }
  } catch {
    throw Error(name + ': missing, malformed or out-of-bounds source');
  }
  check(hash.digest('hex') === expected, name + ': external digest mismatch');
  return rows;
}

const hex = (n, width) => '0x' + n.toString(16).padStart(width, '0');
const messages = ['WM_MOUSEMOVE', 'WM_LBUTTONDOWN', 'WM_LBUTTONUP'];
// Incidental child window traffic is not a pointer or keyboard receipt.
const incidental = new Map([[6,'WM_ACTIVATE'], [7,'WM_SETFOCUS'], [8,'WM_KILLFOCUS'],
  [28,'WM_ACTIVATEAPP'], [32,'WM_SETCURSOR'], [132,'WM_NCHITTEST'],
  [135,'WM_GETDLGCODE'], [533,'WM_CAPTURECHANGED']]);

function pointers(rows, raw) {
  const editor = rows[1].metrics.editor;
  const expected = rows.slice(4,9).map(r => r.metrics); // op-3 through op-7
  let count = 0, offsets;
  for (const [i, r] of raw.entries()) {
    actual(r);
    const id = Number(r.msg_id);
    check(r.seq === i && Number.isInteger(id) && r.msg_id === hex(id,4) &&
      positive(r.hwnd) && positive(r.t_ms), 'invalid child record or sequence');
    if (incidental.has(id) && incidental.get(id) === r.msg) continue;
    const op = expected[count++];
    check(op && r.hwnd === editor && op.wm === id && r.msg === messages[id - 0x200],
      'extra, foreign or misordered child input');
    const p = op.child_pointer;
    check(p.seq === r.seq && p.x <= 65535 && p.y <= 65535 &&
      r.wp === hex(Number(p.held),8) && r.lp === hex(p.x + 65536 * p.y,8),
    'child LPARAM, button or sequence mismatch');
    // The baseline marker and both coordinate origins stay fixed until
    // reopen. Compare deltas, not an invented absolute DPI translation.
    const here = [op.client[0] - p.x, op.client[1] - p.y,
      op.container_client[0] - p.x, op.container_client[1] - p.y];
    offsets ??= here;
    check(here.every((v,k) => v === offsets[k]), 'changed pointer coordinate mapping');
  }
  check(count === expected.length, 'missing child pointer events');
  return count;
}

export async function auditSource(dir, anchors) {
  const hashes = anchors.map(v => typeof v === 'string' ? v.toLowerCase() : null);
  check(dir && hashes.length === files.length && hashes.every(digest),
    'usage: audit-functional-source.mjs DIR FUNCTIONAL_SHA256 CHILD_INPUT_SHA256 AUDIO_SHA256');
  const [rows, child, audio] = await Promise.all(files.map((file,i) => source(dir,file,hashes[i])));
  // Reuse every original control, including the GUI session, WGC/screen
  // identity and per-callback provenance. Never reclassify the original run.
  const result = functional(rows,audio);
  const id = rows[0].metrics, reopened = rows[11].metrics, info = rows[12].metrics;
  check(info.samples_sha256 === hashes[2] && info.host_pid === id.host_pid &&
    info.backend === 'wasapi-shared' && info.rate === 48000 && info.channels === 2 &&
    info.requested_frames === info.period_frames && info.warmup === 8 &&
    info.complete === false && info.device_xruns === null && info.underruns === null,
  'unbound or promoted WASAPI source');
  let screen = 0;
  for (const row of rows.slice(1,12)) {
    const m = row.metrics;
    for (const observation of [m.wgc,m.display.token]) actual(observation);
    check(row.runtime === 'Attached' && positive(m.display.qpc) &&
      m.display.qpc > screen, 'screen order or runtime mismatch');
    screen = m.display.qpc;
  }
  for (const row of rows.slice(9,11)) {
    const m = row.metrics;
    check(m.child_pointer === null && m.client === null && m.container_client === null,
      'spurious pointer in keyboard receipt');
  }
  // The runner hashes the initial and pre-close snapshots. Equality does
  // not demonstrate a state mutation; inequality alone is not a failure.
  return {verdict:'SourceReceiptsConsistent', operations:result.operations,
    callbacks:result.callbacks, pointer_receipts:pointers(rows,child),
    initial_equals_saved:reopened.baseline_sha256 === reopened.reopened_sha256,
    device_xrun:'NotRun', native_dock_pass:false};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    console.log(JSON.stringify(await auditSource(process.argv[2],process.argv.slice(3))));
  } catch (e) {
    const problem = e instanceof TypeError ? 'invalid source shape' : e.message;
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete', native_dock_pass:false, problem}));
    process.exitCode = 1;
  }
}
