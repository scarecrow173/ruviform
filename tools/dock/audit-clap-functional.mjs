// Read-only C5 audit. No VST3 receipts, screenshot files, or C4 budgets are used.
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, inputDeviceMatches, natural, positive, records } from './native-common.mjs';

const INIT = '5243453100000000ffffffff';
const MARK = '5243453110325476efcdab89';
const D = 0x44, P = 0x50, DOWN = 0x201, UP = 0x202, MOVE = 0x200, KD = 0x100, KU = 0x101;
const editors = [
  ['control-down', DOWN, false], ['control-up', UP, false],
  ['focus', null, true, 2, 7],
  ['click-down', DOWN, true], ['click-up', UP, true],
  ['drag-down', DOWN, true], ['drag-move', MOVE, true], ['drag-up', UP, true],
  ['key-down', KD, true, 1, 0, D], ['key-up', KU, true, 0, 0, D],
  ['popup-key-down', KD, true, 1, 0, P], ['popup-key-up', KU, true, 0, 0, P],
  ['popup-open', null, true, 2, 0], ['popup-close', null, true, 2, 0],
  ['bookmark', null, true, 2, 0], ['reopen'],
  ['resized-down', DOWN, true], ['resized-up', UP, true], ['restore', null, true, 2, 0]
];
const keys = ['identity','baseline',...editors.map(x=>x[0]),'wasapi','teardown','cleanup'];
const noPromotion = o => o && !o.mock && !o.simulated && !o.synthetic && !o.fallback && !o.native_dock_pass && !o.docked;
const tuple = (v,n) => Array.isArray(v) && v.length===n && v.every(natural);
const same = (expected, observed) => expected && observed &&
  Object.keys(expected).length === Object.keys(observed).length &&
  Object.entries(expected).every(([k,v])=>observed[k]===v);
const ptr = wm => wm===DOWN || wm===MOVE || wm===UP;

export function functional(rows, audio, child) {
  check(rows.length === keys.length && rows.every((r,i)=>noPromotion(r) && noPromotion(r.metrics)
    && r.case === 'CLAP' && r.sub === keys[i] && r.requirement === 'Required'
    && r.verdict === (r.sub === 'wasapi' ? 'NotRun' : 'Pass')), 'wrong ABI, missing, duplicate or failed record');
  const by = Object.fromEntries(rows.map(r=>[r.sub,r.metrics]));
  const id = by.identity, base = by.baseline;
  const artifact = [id.fixture_sha256,id.runner_sha256,id.exe_sha256];
  check(id.abi==='clap' && id.fixture_id==='org.ruviform-test.clap-test-editor'
    && id.editor_class==='RuviformClapTestEditor' && id.native_dock_pass===false
    && artifact.every(digest) && new Set(artifact).size===3 && positive(id.host_pid)
    && positive(base.pid) && base.pid!==id.host_pid && natural(base.handle_slot)
    && natural(base.handle_generation) && base.initial===INIT && positive(base.wire),
  'wrong or ambiguous dedicated CLAP fixture');
  function token(m) {
    const t=m.wgc, s=m.display;
    check(positive(m.editor) && positive(m.container) && m.editor!==m.container && m.pid===base.pid
      && noPromotion(t) && noPromotion(s) && t.child===m.editor && positive(t.generation)
      && positive(t.seq) && natural(t.event) && [0,1,2,3].includes(t.kind)
      && (t.event===0)===(t.kind===0) && positive(t.qpc) && same(t,s.token)
      && positive(s.dock) && positive(s.pid) && s.pid!==id.host_pid && s.pid!==base.pid
      && s.source==='independent-screen-pixels' && positive(s.qpc) && s.qpc>=t.qpc
      && positive(m.wgc_route) && positive(m.wgc_seq), 'unbound, stale or non-independent CLAP pixels');
    return t;
  }
  const initial=token(base);
  check(initial.event===0 && typeof base.gui==='string' && base.gui.length>0, 'non-initial CLAP receipt');
  let t=initial, e=base, childIndex=0, inputStamp=0, lastStamp=0;
  for (const [name,wm,relay,explicit,childMsg,vk] of editors) {
    const m=by[name], n=token(m);
    check(n.qpc>t.qpc && m.display.qpc>e.display.qpc, 'stale QPC '+name);
    if (name==='reopen') {
      check(n.event===0 && n.generation>t.generation && m.wgc_route!==e.wgc_route
        && m.gui!==base.gui && m.saved===MARK && m.stale_wgc===1 && m.stale_keys===2
        && m.size?.join(',')==='704,512', 'no fresh resized CLAP editor with nondefault state');
    } else {
      const s=m.stimulus, raw=child[childIndex];
      const kind=explicit ?? (relay && ptr(wm) ? 3 : 0);
      check(m.editor===e.editor && m.container===e.container && m.display.dock===e.display.dock
        && m.handle_slot===base.handle_slot && m.handle_generation===base.handle_generation
        && n.generation===t.generation && m.wgc_route===e.wgc_route
        && m.wgc_seq>e.wgc_seq && n.seq>t.seq
        && n.event===t.event+Number(kind!==0) && n.kind===(kind || t.kind), 'old or wrong CLAP route '+name);
      if (wm!==null) {
        check(s.hardware===false && s.input_origin==='injected-sendinput' && s.origin_id===2 &&
          inputDeviceMatches(wm,s.device_type) && s.relay===relay && s.wm===wm && s.vk===(vk ?? 0)
          && positive(s.qpc) && s.qpc>inputStamp && s.qpc<=n.qpc, 'not an injected operation '+name);
        inputStamp=s.qpc;
        if (vk) {
          const key=vk===D ? '0064:0044:0000' : '0070:0050:0000';
          const wanted='kd:'+key+(wm===KU ? ',ku:'+key : '');
          check(typeof s.child_title==='string' && s.child_title.includes(wanted), 'CLAP key not in child window state '+name);
        }
      }
      if (kind) {
        check(same(raw,m.child) && noPromotion(raw) && raw.pid===base.pid && raw.hwnd===m.editor
          && raw.generation===n.generation && raw.event===n.event && raw.kind===kind
          && raw.msg===(ptr(wm)?wm:childMsg) && positive(raw.qpc) && raw.qpc>lastStamp && raw.qpc<=n.qpc
          && raw.qpc>=inputStamp, 'missing or mismatched raw child receipt '+name);
        lastStamp=raw.qpc;
        ++childIndex;
      } else {
        check(m.child===null, 'child changed without a new accepted event '+name);
      }
      if (ptr(wm)) {
        check(tuple(s.client,2) && tuple(s.container_client,2) && tuple(s.editor_client,2)
          && s.editor_client.every(x=>x<=0xffff), 'absent or invalid pointer geometry '+name);
        if (relay) {
          const lp=s.editor_client[0]+s.editor_client[1]*65536;
          check(s.child_lparam===lp && raw.lp===lp && raw.wp===Number(wm!==UP), 'wrong CLAP delivered coordinates/mask '+name);
        }
      }
    }
    t=n; e=m;
  }
  check(child.length===childIndex && by.focus.stimulus.click_qpc===by['click-down'].stimulus.qpc
    && by.focus.child.qpc>=by.focus.stimulus.click_qpc
    && by['drag-move'].stimulus.client[0]-by['drag-down'].stimulus.client[0]>=32
    && by['resized-down'].stimulus.editor_client[0]>=640,
  'unexplained child receipt, missing focus trigger, drag, or post-resize click');
  const pop=by['popup-open'], shut=by['popup-close'];
  check(positive(pop.stimulus.hwnd) && pop.stimulus.hwnd===shut.stimulus.hwnd
    && pop.stimulus.hwnd!==pop.editor && pop.stimulus.hwnd!==pop.container
    && pop.stimulus.key_qpc===by['popup-key-down'].stimulus.qpc && pop.stimulus.size?.join(',')==='200,100'
    && shut.stimulus.gone===true && pop.display.popup==='open' && shut.display.popup==='closed'
    && tuple(pop.display.popup_point,2) && tuple(shut.display.popup_point,2)
    && pop.display.popup_point.join(',')===shut.display.popup_point.join(',')
    && by.bookmark.stimulus.saved===MARK && by.restore.stimulus.saved===INIT,
  'no independent CLAP popup or exact state round trip');
  check(by.teardown.endpoint_returned===true && by.teardown.wgc_stopped===true && by.teardown.windows_gone===true
    && by.teardown.registered===2 && by.teardown.released===2
    && by.cleanup.pid===base.pid && by.cleanup.destroyed===true && by.cleanup.pid_gone===true
    && by.cleanup.old_handle_rejected===true && by.cleanup.wgc_clean===true, 'unrecovered CLAP ownership');
  const info=by.wasapi, period=info.period_frames;
  check(info.pid===base.pid && info.handle_slot===base.handle_slot && info.handle_generation===base.handle_generation
    && info.samples_file==='audio.jsonl' && info.reason==='cancelled' && info.sample_count===audio.length
    && audio.length>8 && positive(period) && period>=256 && period<=512, 'incomplete same-instance audio capture');
  let end=0;
  for (const [i,a] of audio.entries()) {
    const leg=a.legs?.[0];
    check(noPromotion(a) && a.legs?.length===1 && a.seq===i && a.frames===period && a.submitted===i*period
      && positive(a.start_qpc) && a.start_qpc>end && positive(a.end_qpc) && a.end_qpc>=a.start_qpc
      && leg?.status==='Observed' && leg.stimulus==='primary' && leg.output==='primary'
      && leg.stimulus_block===i+8 && leg.output_block===i+6, 'unmatched, substituted or missing CLAP callback '+i);
    end=a.end_qpc;
  }
  check(audio[0].start_qpc<initial.qpc && end>=by.restore.display.qpc, 'CLAP audio does not bracket the UI');
  return {verdict:'ClapFunctionalControlsObserved', injected_operations:13, callbacks:audio.length,
    device_xrun:'NotRun', native_dock_pass:false};
}

async function bounded(file,max,hash) {
  const result=[];
  for await (const r of records(file,false,hash)) {
    check(result.length<max, 'unbounded or unexpected data: '+file);
    result.push(r);
  }
  return result;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3, 'usage: node tools/dock/audit-clap-functional.mjs OUTPUT_DIR');
    const out=process.argv[2], hash=createHash('sha256');
    const rows=await bounded(join(out,'functional-clap.jsonl'),keys.length);
    const audio=await bounded(join(out,'audio.jsonl'),25000,hash);
    const child=await bounded(join(out,'child-input.jsonl'),64);
    check(hash.digest('hex')===rows.find(r=>r.sub==='wasapi')?.metrics.samples_sha256,'wrong CLAP audio digest');
    console.log(JSON.stringify(functional(rows,audio,child)));
  } catch(e) {
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false,problem:e.message}));
    process.exitCode=1;
  }
}
