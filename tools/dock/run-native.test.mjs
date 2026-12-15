import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmdirSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { observe, plan } from './run-native.mjs';

test('preflight isolates outputs, duration, fixtures and platform before any child launch', () => {
  const dir = mkdtempSync(join(tmpdir(),'rf1242-'));
  try {
    const env = {RVF_C4_MACHINE:'lab'};
    const arg = [join(dir,'new')];
    const run = override => plan(arg,{...env,...override},'win32','x64');
    assert.throws(() => plan(arg,env,'linux','x64'), /NotRun/);
    assert.throws(() => plan([dir],env,'win32','x64'), /overwrite/);
    for (const bad of [{RVF_C4_SECONDS:'59'},{RVF_C4_MACHINE:' '},
      {RUVIFORM_L1_REAL_PLUGIN_DIR:'elsewhere'},{RVF_C4_ETW_CONTROL:'on'},
      {RVF_C4_RESIZE_P99_CONTINUE:'yes'}])
      assert.throws(() => run(bad));
    run({RVF_C4_RESIZE_P99_CONTINUE:'1'});
    const {builds} = run({RVF_C4_SECONDS:'1800'});
    assert.ok(builds.every(b => ['--locked','--release','x86_64-pc-windows-msvc'].every(f=>b.includes(f))));
    assert.ok(builds[0].includes('c3-fixture') && builds[1].includes('c4-device'));
    assert.ok(builds[2].includes('tools/dock/observer/Cargo.toml'));
    assert.ok(!builds.flat().includes('c5-clap'));
    const other = plan(['--clap',...arg],env,'win32','x64');
    assert.ok(other.clap && other.builds[0].includes('c5-fixture') && other.builds[1].includes('c5-clap'));
    assert.ok(!other.builds.flat().includes('c4-device'));
  } finally { rmdirSync(dir); }
});

function fake() {
  return Object.assign(new EventEmitter(),{pid:1,exitCode:null,signalCode:null,killed:false,
    kill() { this.killed=true; }});
}

test('record failure and observer stalls stop only the owned observer', async () => {
  const a=fake(), b=fake();
  await assert.rejects(observe(a,()=>{throw Error('record failed');}), /record failed/);
  await assert.rejects(observe(b,()=>{},5), /timeout/);
  assert.ok(a.killed && b.killed);
});

test('observer exit and spawn errors never turn into successful acquisition', async () => {
  const a=fake(), b=fake(), c=fake();
  await assert.rejects(observe(a,()=>a.emit('error',Error('no observer'))), /no observer/);
  await assert.rejects(observe(b,()=>{b.exitCode=1;b.emit('exit',1);}), /exit: 1/);
  await observe(c,()=>{c.exitCode=0;c.emit('exit',0);});
  assert.ok(!b.killed && !c.killed);
});
