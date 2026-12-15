import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { auditHwReuse, verifyHwReuse } from './audit-hwnd-reuse.mjs';

const base = () => ({
  verdict:'HwndOwnerReuseObserved', probe:'plugin-dock-recovery', fixture_cleanup:true,
  native_dock_pass:false, artifact_sha256:'a'.repeat(64), limit:65536, attempts:150,
  old:{hwnd:205,pid:100,gen:1}, new:{hwnd:205,pid:200,gen:3},
  sibling:{hwnd:250,pid:300,gen:2}, old_hwnd_absent_before_reuse:true,
  route_control_only:true, rejected_per_route:{frames:1,keys:2},
});

test('synthetic valid owner receipt validates its scope', () => {
  assert.equal(verifyHwReuse(base()), 'HwndOwnerReuseObserved');
});
for (const [label, mutate] of Object.entries({
  'same PID': r => r.new.pid = r.old.pid,
  'different HWND': r => r.new.hwnd++,
  'distinct sibling': r => r.sibling.hwnd = r.old.hwnd,
  'no absence': r => r.old_hwnd_absent_before_reuse = false,
  'same generation': r => r.new.gen = r.old.gen,
  'post-destruction older generation': r => r.old.gen = r.new.gen + 1,
  'missing rejected frame': r => r.rejected_per_route.frames = 0,
  'missing rejected key': r => r.rejected_per_route.keys = 1,
  'unbounded allocation': r => r.attempts = 65537,
  'not scoped to own fixture': r => r.fixture_cleanup = false,
  'mock promoted': r => r.mock = true,
  'native dock promoted': r => r.native_dock_pass = true,
})) {
  test(label, () => {
    const row = base();
    mutate(row);
    assert.throws(() => verifyHwReuse(row));
  });
}
test('budget exhausts as NotRun, not success', () => {
  const {old,probe,fixture_cleanup,artifact_sha256,native_dock_pass,limit,attempts} = base();
  const r = {old,probe,fixture_cleanup,artifact_sha256,native_dock_pass,limit,attempts,
    verdict:'NotRun', reason:'not reassigned within bounded owned allocations'};
  assert.equal(verifyHwReuse(r), 'NotRun');
  assert.throws(() => verifyHwReuse({...r,new:base().new}));
});
test('empty and duplicate JSONL not accepted', async () => {
  const dir = await mkdtemp(join(tmpdir(),'rf1242-hwnd-'));
  const out = join(dir, 'result.jsonl');
  try {
    const good = JSON.stringify(base())+'\n';
    await writeFile(out,'');
    await assert.rejects(auditHwReuse(out));
    await writeFile(out,good+good);
    await assert.rejects(auditHwReuse(out));
    await writeFile(out,good);
    assert.equal(await auditHwReuse(out),'HwndOwnerReuseObserved');
  } finally {
    await rm(dir,{recursive:true,force:true});
  }
});
