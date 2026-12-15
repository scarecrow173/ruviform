// Offline check for the dedicated CLAP source-window exposure comparison.
// A manual shell observation is never replaced by a window-style prediction.
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { check, digest, positive, records } from './native-common.mjs';

const subs = ['identity','direct','concealed','minimized','restored','dock-cleanup','cleanup'];
export function exposure(rows) {
  check(rows.length === subs.length && rows.every((row,i) => row.case === 'C1.4' && row.sub === subs[i] &&
    row.requirement === 'Required' && row.verdict === 'Pass' && row.metrics &&
    [row,row.metrics].every(x=>!x.mock && !x.simulated && !x.synthetic && !x.docked && !x.native_dock_pass)),
  'failed, missing, reordered or promoted evidence');
  const [id,d,c,m,r,dock,end]=rows.map(x=>x.metrics);
  const hashes=[id.exe_sha256,id.fixture_sha256,id.runner_sha256];
  check(id.abi==='clap' && id.fixture==='org.ruviform-test.clap-test-editor' &&
    id.native_dock_pass===false && positive(id.pid) && positive(id.host_pid) &&
    id.pid!==id.host_pid && hashes.every(digest) && new Set(hashes).size===3,
  'ambiguous or foreign fixture');
  check([d,c,m,r,end].every(x=>x.pid===id.pid) && positive(d.container) &&
    [c,m,r].every(x=>x.container===d.container) && positive(d.editor) &&
    d.editor!==d.container && [c,r].every(x=>x.editor===d.editor) &&
    positive(c.dock) && ![d.editor,d.container].includes(c.dock), 'source ownership changed');
  check(d.source_points_blue===true && d.prediction_taskbar_alt_tab===true &&
    d.taskbar==='visible' && d.alt_tab==='visible' && d.shell_oracle==='operator-observed' &&
    c.source_points_covered===true && c.prediction_taskbar_alt_tab===false &&
    c.taskbar==='absent' && c.alt_tab==='absent' && c.shell_oracle==='operator-observed' &&
    c.source_visible===true && c.source_toolwindow===true && positive(c.capture_seq),
  'missing direct/covered contrast or actual shell observation');
  check(m.iconic===true && m.explicit_retirement===true && m.frame_cleared===true &&
    r.fresh_capture===true && positive(r.capture_seq),
  'minimized source produced stale output or missing fresh restoration');
  check(dock.registered===1 && dock.released===1 && end.child_gone===true &&
    end.windows_gone===true && end.wgc_stopped===true, 'unbalanced teardown');
  return {verdict:'ClapExposureObserved',shell_observations:2,shell_oracle:'operator-observed',
    native_dock_pass:false,device_audio:'NotRun'};
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    check(process.argv.length===3,'usage: node tools/dock/audit-clap-exposure.mjs TRIAL_DIRECTORY');
    const rows=[];
    for await (const row of records(join(process.argv[2],'clap-exposure.jsonl'))) {
      check(rows.length<subs.length,'too many records');
      rows.push(row);
    }
    console.log(JSON.stringify(exposure(rows)));
  } catch {
    // Neither paths nor operator input are reported.
    console.log(JSON.stringify({verdict:'InvalidOrIncomplete',native_dock_pass:false}));
    process.exitCode=1;
  }
}
