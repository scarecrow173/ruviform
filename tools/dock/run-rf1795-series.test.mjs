import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { SERIES_SCHEDULE, planSeries, writeSeriesPlan } from './run-rf1795-series.mjs';

test('rf1795 series preflight fixes the interleaved full-order/repetition design before launch', () => {
  const dir = mkdtempSync(join(tmpdir(),'rf1795-plan-'));
  try {
    const env = {RVF_C4_MACHINE:'Windows x64 lab; CPU; GPU; driver; display'};
    const out = join(dir,'nested','new-series');
    assert.throws(() => planSeries(['--abi','vst3',out],env,'linux','x64'), /NotRun/);
    assert.throws(() => planSeries(['--abi','clap',out],env,'win32','x64'), /usage/);
    assert.throws(() => planSeries(['--abi','vst3',out],{RVF_C4_MACHINE:'synthetic'},'win32','x64'));
    const plan = planSeries(['--abi','vst3',out],env,'win32','x64');
    assert.equal(plan.abi,'vst3');
    assert.equal(plan.schedule,SERIES_SCHEDULE);
    assert.equal(plan.schedule.length,11);
    assert.equal(plan.schedule.filter(item => item.matrix).length,6);
    assert.equal(plan.schedule.filter(item => item.order === 'reverse').length,6);
    assert.deepEqual([...new Set(plan.schedule.filter(item => item.matrix).map(item => item.order))].sort(),[
      'closed-prod-floating','floating-closed-prod','floating-prod-closed','forward','prod-closed-floating','reverse',
    ]);
    assert.deepEqual(plan.schedule.map(item => item.order),[
      'reverse','forward','reverse','closed-prod-floating','reverse','floating-closed-prod',
      'reverse','floating-prod-closed','reverse','prod-closed-floating','reverse',
    ]);
    assert.throws(() => planSeries(['--abi','vst3',dir],env,'win32','x64'), /overwrite/);
    writeSeriesPlan(plan);
    assert.equal(existsSync(join(out,'series-plan.json')),true);
    const written = JSON.parse(readFileSync(join(out,'series-plan.json'),'utf8'));
    assert.equal(written.machine,env.RVF_C4_MACHINE);
    assert.match(written.thresholds_sha256,/^[0-9a-f]{64}$/);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});
