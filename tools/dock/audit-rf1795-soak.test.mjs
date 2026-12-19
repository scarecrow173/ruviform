import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { auditRf1795Soak, RF1795_SOAK_SCHEMA, soakStabilityNegativeControl } from './audit-rf1795-soak.mjs';
import { RF1733_WORKLOAD_SHA256 } from './audit-rf1733.mjs';

const hex = ch => ch.repeat(64);

function incompleteFixture() {
  const dir = mkdtempSync(join(tmpdir(),'rf1795-soak-audit-'));
  const header = {
    kind:'run',schema:RF1795_SOAK_SCHEMA,method:'PROD',workload:'keys',
    workload_sha256:RF1733_WORKLOAD_SHA256,abi:'vst3',suite:'production-soak',
    arm_order:'forward',arm_sequence:['prod-l1-direct'],machine:'contract-test-machine',
    os:'windows',release:true,seconds:14_400,segment_seconds:1800,segment_count:8,
    host_pid:10,qpc_hz:10_000_000,fixture_sha256:hex('a'),runner_sha256:hex('b'),
    executable_sha256:hex('c'),run_id:'rf1795-soak-test',
  };
  writeFileSync(join(dir,'run.jsonl'),JSON.stringify(header) + '\n');
  return dir;
}

test('rf1795 soak audit keeps an interrupted or incomplete acquisition NotRun rather than Fail', async () => {
  const report = await auditRf1795Soak(incompleteFixture());
  assert.equal(report.completed_segments,0);
  assert.equal(report.verdict,'NotRun');
  assert.equal(report.failures.length,0);
  assert.ok(report.not_run.some(reason => reason.includes('completed soak segments')));
  assert.ok(report.not_run.some(reason => reason.includes('soak-close row is missing')));
});

test('rf1795 soak stability negative control still fails when early Missing counts are high', () => {
  const measured = Array.from({length:8},(_,segment_index) => ({
    segment_index,
    metrics:{
      mean:segment_index < 4 ? 220 : 170,
      p50:segment_index < 4 ? 184 : 150,
      p99:segment_index < 4 ? 620 : 460,
      late:0,
      Missing:segment_index < 4 ? 80 : 0,
      SubmitDropped:segment_index < 4 ? 80 : 0,
      Observed:180_000,
    },
  }));
  const negative = soakStabilityNegativeControl(measured);
  assert.equal(negative.detected,true);
  assert.ok(negative.failures.some(reason => reason.includes('callback mean')));
  assert.ok(negative.failures.some(reason => reason.includes('callback p50')));
  assert.ok(negative.failures.some(reason => reason.includes('callback p99')));
  assert.ok(negative.failures.some(reason => reason.includes('Missing count')));
});
