// Read-only audit of the bounded VST3 functional controls, not a C4 oracle.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceMatches, natural, positive, records } from './native-common.mjs';

const plan = [
  [0x201, false, 0, 0], [0x202, false, 0, 0],
  [0x201, true, 1, 3], [0x202, true, 2, 3],
  [0x201, true, 3, 3], [0x200, true, 4, 3], [0x202, true, 5, 3],
  [0x100, true, 6, 1], [0x101, true, 6, 1],
];

const injectedInput = (e,wm) => e?.hardware === false && e.input_origin === 'injected-sendinput' &&
  e.origin_id === 2 && inputDeviceMatches(wm,e.device_type);

const keys = ['identity', 'baseline', ...plan.map((_, i) => 'op-' + (i + 1)),
  'reopen', 'wasapi', 'function-end', 'cleanup'];

function noPromotion(row) {
  return row && !row.mock && !row.simulated && !row.synthetic && !row.fallback &&
    !row.native_dock_pass && !row.docked;
}

function token(m, host) {
  const t = m.wgc, s = m.display, o = s?.token;
  check(noPromotion(m) && noPromotion(s) &&
    s.source === 'independent-screen-pixels' && positive(s.pid) &&
    s.pid !== host && s.pid !== m.pid && positive(s.dock) && s.qpc >= t?.qpc &&
    positive(t?.seq) && positive(t.child) && positive(t.generation) && positive(t.qpc) &&
    natural(t.event) && [0,1,3].includes(t.kind) && (t.event === 0) === (t.kind === 0) &&
    o && Object.keys(t).every(key => t[key] === o[key]),
  'unbound, stale or non-independent pixels');
  return t;
}

export function functional(rows, audio) {
  check(rows.length === keys.length && rows.every((r,i) =>
    noPromotion(r) && r.case === 'VST3' && r.sub === keys[i] && r.requirement === 'Required' &&
    r.verdict === (r.sub === 'wasapi' ? 'NotRun' : 'Pass')), 'missing, failed or duplicate functional evidence');
  const [id, base, ...rest] = rows.map(r => r.metrics);
  const end = rest.at(-2), cleanup = rest.at(-1), info = rest.at(-3), reopen = rest.at(-4);
  check(id.abi === 'vst3' && positive(id.host_pid) && positive(base.pid) && base.pid !== id.host_pid &&
    new Set([id.fixture_sha256,id.runner_sha256,id.exe_sha256]).size === 3 &&
    [id.fixture_sha256,id.runner_sha256,id.exe_sha256].every(digest) && id.native_dock_pass === false,
  'fixture identity');
  check(natural(base.session?.slot) && natural(base.session?.generation), 'missing initial session');
  const first = token(base,id.host_pid);
  check(first.child === base.editor && first.event === 0 && base.container !== base.editor &&
    positive(base.container) && natural(base.handle?.slot) && natural(base.handle?.generation),
  'baseline');

  let last = first, stamp = 0, lastWgc = 0, childSeq = -1, generation;
  for (const [i,[wm,relay,event,kind]] of plan.entries()) {
    const m = rest[i];
    const t = token(m,id.host_pid);
    generation ??= m.wgc_generation;
    check(m.operation === i+1 && injectedInput(m,wm) && m.wm === wm && m.relay === relay &&
      m.pid === base.pid && m.gui_session?.slot === base.session?.slot &&
      m.gui_session?.generation === base.session?.generation &&
      positive(m.wgc_generation) && m.wgc_generation === generation &&
      positive(m.wgc_seq) && m.wgc_seq > lastWgc &&
      t.child === first.child && t.generation === first.generation &&
      t.seq > last.seq && t.qpc > last.qpc && t.qpc >= m.received_qpc &&
      t.event === event && t.kind === kind && m.received_qpc > stamp &&
      m.display.dock === base.display.dock,
    'stale, synthetic or misrouted operation ' + (i+1));
    if (wm >= 0x200) {
      check([m.client,m.container_client].every(x => Array.isArray(x) &&
        x.length===2 && x.every(natural)), 'missing pointer geometry');
      const c = m.child_pointer;
      check(relay ? natural(c?.seq) && c.seq > childSeq && natural(c.x) && natural(c.y) &&
        c.held === (wm !== 0x202) : c === null, 'wrong child pointer coordinates or state');
      if (relay) childSeq = c.seq;
    }
    stamp=m.received_qpc;
    last=t;
    lastWgc=m.wgc_seq;
  }
  check(rest[5].client[0] - rest[4].client[0] >= 32, 'drag did not move');

  const fresh = token(reopen,id.host_pid);
  check(reopen.pid === base.pid && fresh.generation > last.generation && fresh.event === 0 &&
    fresh.qpc > last.qpc && natural(reopen.new_session?.slot) && natural(reopen.new_session?.generation) && (reopen.new_session?.slot !== base.session?.slot ||
      reopen.new_session?.generation !== base.session?.generation) &&
    reopen.editor_size?.join(',') === '704,512' && reopen.stale_frames_rejected === 1 &&
    reopen.stale_keys_rejected === 2 && digest(reopen.baseline_sha256) &&
    digest(reopen.reopened_sha256), 'missing reopened state, size or stale control');
  const c = cleanup.cleanup;
  check(c?.closed_once === true && c.destroyed === true && c.lease_retired === true && c.pid_gone === true,
    'incomplete teardown');
  check(natural(end.end_qpc) && end.end_qpc >= reopen.display.qpc &&
    info.samples_file === 'audio.jsonl' && info.reason === 'cancelled' &&
    info.sample_count === audio.length && audio.length > 8, 'missing continuous WASAPI recording');

  const period = info.period_frames;
  check(positive(period) && period >= 256 && period <= 512, 'invalid device period');
  let previous = 0;
  for (const [i,a] of audio.entries()) {
    const leg = a.legs?.[0];
    check(noPromotion(a) && a.legs?.length === 1 && a.seq === i && a.frames === period &&
      a.submitted === period*i && a.start_qpc > previous && a.end_qpc >= a.start_qpc &&
      leg?.status === 'Observed' && leg.stimulus === 'primary' && leg.output === 'primary' &&
      leg.stimulus_block === i+8 && leg.output_block === i+6,
    'missing, substituted or out-of-order audio callback ' + i);
    previous = a.end_qpc;
  }
  check(audio[0].start_qpc < first.qpc && previous >= reopen.display.qpc,
    'audio does not bracket functional observations');
  return {verdict:'FunctionalControlsObserved', operations:plan.length, callbacks:audio.length,
    device_xrun:'NotRun', native_dock_pass:false};
}

async function command(dir) {
  const rows = [], audio = [], hash = createHash('sha256');
  for await (const r of records(join(dir,'functional.jsonl'))) {
    check(rows.length < keys.length, 'unexpected additional functional record');
    rows.push(r);
  }
  for await (const r of records(join(dir,'audio.jsonl'),false,hash)) {
    check(audio.length < 25000, 'unbounded functional audio input');
    audio.push(r);
  }
  check(hash.digest('hex') === rows.find(r=>r.sub==='wasapi')?.metrics?.samples_sha256,
    'wrong audio evidence digest');
  return functional(rows,audio);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length === 3, 'usage: node tools/dock/audit-functional.mjs OUTPUT_DIR');
    console.log(JSON.stringify(await command(process.argv[2])));
  } catch (error) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete', native_dock_pass:false, problem:error.message}));
    process.exitCode = 1;
  }
}
