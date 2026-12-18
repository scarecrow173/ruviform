import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { discoverEvidenceDirs, summarizeRuns } from './analyze-rf1733-triage.mjs';
import { parse } from './triage-rf1733-runs.mjs';

test('rf1733 triage series arguments require a fresh bounded plan', () => {
  assert.throws(() => parse([],), /usage/);
  assert.throws(() => parse(['--root','x','--pairs','0']), /usage/);
  assert.throws(() => parse(['--root','x','--pairs','1','--timeout-ms','1000']), /usage/);
  const plan = parse(['--root','x','--pairs','2','--label','smoke','--timeout-ms','60000']);
  assert.equal(plan.pairs,2);
  assert.equal(plan.label,'smoke');
  assert.equal(plan.timeout,60_000);
});

function fakeRun(abi,ratio,detected = true) {
  const make = p99 => ({callback_ticks:{p99,p50:p99 / 2},late:0,legs:[{Missing:0,SubmitDropped:0}]});
  return {
    abi,
    audit:{negative_control_detected:detected},
    ratios:{b0_closed_p99:ratio},
    measured:{closed:make(100),floating:make(100),'b0-keys':make(100 * ratio)},
  };
}

test('rf1733 triage distribution keeps intermittent noise distinct from stable excess', () => {
  const stable = summarizeRuns([fakeRun('vst3',1.2),fakeRun('vst3',1.3)]);
  assert.equal(stable.vst3.threshold_failures,2);
  assert.match(stable.vst3.classification,/stable/);
  assert.deepEqual(stable.vst3.paired_deltas.b0_minus_floating.p99_ticks,{n:2,min:20,median:20,max:30,mean:25});
  assert.deepEqual(stable.vst3.paired_deltas.b0_minus_floating.p50_ticks,{n:2,min:10,median:10,max:15,mean:12.5});
  const intermittent = summarizeRuns([fakeRun('vst3',1.2),fakeRun('vst3',1.0)]);
  assert.equal(intermittent.vst3.threshold_failures,1);
  assert.match(intermittent.vst3.classification,/intermittent/);
  const missing = summarizeRuns([fakeRun('clap',1.0,false)]);
  assert.equal(missing.clap.negative_control_missing,1);
});

test('rf1733 triage evidence discovery accepts only complete run roots', () => {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-triage-test-'));
  try {
    const complete = join(dir,'outer','run');
    mkdirSync(join(complete,'vst3'),{recursive:true});
    writeFileSync(join(complete,'audit.json'),'{}');
    writeFileSync(join(complete,'vst3','run.jsonl'),'{}\n');
    mkdirSync(join(dir,'incomplete','clap'),{recursive:true});
    assert.deepEqual(discoverEvidenceDirs(dir),[complete]);
  } finally { rmSync(dir,{recursive:true,force:true}); }
});
