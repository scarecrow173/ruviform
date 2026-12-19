import { test } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { mkdtempSync, rmdirSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { observe, plan } from './run-rf1733.mjs';

test('rf1733 preflight isolates ABI, artifacts, machine identity and output before launch', () => {
  const dir = mkdtempSync(join(tmpdir(),'rf1733-plan-'));
  try {
    const env = {RVF_C4_MACHINE:'Windows x64 lab; CPU; GPU; driver; display'};
    const fresh = join(dir,'new');
    const vst3Args = ['--abi','vst3',fresh];
    const run = override => plan(vst3Args,{...env,...override},'win32','x64');
    assert.throws(() => plan(vst3Args,env,'linux','x64'), /NotRun/);
    assert.throws(() => plan(['--abi','vst3',dir],env,'win32','x64'), /overwrite/);
    for (const bad of [{RVF_C4_MACHINE:' '},{RVF_C4_MACHINE:'synthetic machine'},
      {RUVIFORM_L1_REAL_PLUGIN_DIR:'elsewhere'},{RUVIFORM_PLUGIN_DOCK_TEST_VST3:'fixture.dll'},
      {RUVIFORM_PLUGIN_DOCK_TEST_CLAP:'fixture.dll'}])
      assert.throws(() => run(bad));
    const vst3 = run({});
    assert.equal(vst3.abi,'vst3');
    assert.ok(vst3.builds.every(b => b.includes('--locked') && b.includes('--release') &&
      b.includes('x86_64-pc-windows-msvc')));
    assert.ok(vst3.builds[0].includes('ruviform-plugin-test-vst3') && vst3.builds[0].includes('c3-fixture'));
    assert.ok(vst3.builds[1].includes('ruviform-plugin-dock-test') && vst3.builds[1].includes('b0-poc,c4-device'));
    assert.ok(vst3.builds[2].includes('tools/dock/observer/Cargo.toml'));
    const clap = plan(['--abi','clap',fresh],env,'win32','x64');
    assert.ok(clap.builds[0].includes('ruviform-plugin-test-clap') && clap.builds[0].includes('c5-fixture'));
    const separation = plan([...vst3Args,'--suite','separation','--order','reverse'],env,'win32','x64');
    assert.equal(separation.suite,'separation');
    assert.equal(separation.order,'reverse');
    assert.throws(() => plan([...vst3Args,'--suite','separation','--order','random'],env,'win32','x64'), /order/);
    assert.throws(() => plan([...vst3Args,'--suite','canonical','--order','reverse'],env,'win32','x64'), /only --suite separation/);
    const production = plan([...vst3Args,'--suite','production','--order','reverse'],env,'win32','x64');
    assert.equal(production.suite,'production');
    assert.equal(production.order,'reverse');
    assert.equal(production.builds.length,4);
    const prodBuild = production.builds[3];
    assert.ok(prodBuild.includes('ruviform-plugin-vst3') && prodBuild.includes('host') &&
      prodBuild.includes('ruviform-plugin-vst3-artifact-runner'));
    const prodClap = plan(['--abi','clap',fresh,'--suite','production','--order','forward'],env,'win32','x64');
    assert.ok(prodClap.builds[3].includes('ruviform-plugin-clap') &&
      prodClap.builds[3].includes('ruviform-plugin-clap-artifact-runner'));
    for (const order of ['closed-prod-floating','floating-closed-prod','floating-prod-closed','prod-closed-floating'])
      assert.equal(plan([...vst3Args,'--suite','production','--order',order],env,'win32','x64').order,order);
    assert.throws(() => plan([...vst3Args,'--suite','production','--order','random'],env,'win32','x64'), /not predeclared/);
    const soak = plan([...vst3Args,'--suite','production-soak','--order','forward'],env,'win32','x64');
    assert.equal(soak.suite,'production-soak');
    assert.equal(soak.builds.length,4);
    assert.throws(() => plan([...vst3Args,'--suite','production-soak','--order','reverse'],env,'win32','x64'), /not predeclared/);
  } finally { rmdirSync(dir); }
});

function fake() {
  return Object.assign(new EventEmitter(),{pid:1,exitCode:null,signalCode:null,killed:false,
    kill() { this.killed=true; }});
}

test('rf1733 observer failures never become successful acquisition', async () => {
  const a=fake(), b=fake(), c=fake(), d=fake();
  await assert.rejects(observe(a,()=>{throw Error('record failed');}), /record failed/);
  await assert.rejects(observe(b,()=>{},5), /timeout/);
  await assert.rejects(observe(c,()=>{c.exitCode=1;c.emit('exit',1);}), /exit: 1/);
  await observe(d,()=>{d.exitCode=0;d.emit('exit',0);});
  assert.ok(a.killed && b.killed && !c.killed && !d.killed);
});
