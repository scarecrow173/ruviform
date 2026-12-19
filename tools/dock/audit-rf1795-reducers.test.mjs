import assert from 'node:assert/strict';
import test from 'node:test';
import {
  handleAttributionRows,
  positionReduction,
  tailClasses,
} from './audit-rf1795-production-matrix.mjs';
import { evaluateCallbackStability } from './audit-rf1795-soak.mjs';

function report(closed,floating,prod) {
  const arm = p99 => ({callback_mean:p99,callback_ticks:{p50:p99,p99}});
  return {audio:{measured:{
    closed:arm(closed),floating:arm(floating),'prod-l1-direct':arm(prod),
  }}};
}

test('rf1795 tail classes use the predeclared strict integer 10 percent boundary', () => {
  assert.equal(tailClasses(report(1000,1100,1100)).class,'no-tail-excess');
  const prodOnly = tailClasses(report(1000,1100,1101));
  assert.equal(prodOnly.class,'prod-specific-excess');
  assert.equal(prodOnly.prod_tail_excess,true);
  assert.equal(prodOnly.floating_tail_excess,false);
  assert.equal(tailClasses(report(1000,1101,1101)).class,'baseline-common-excess');
  assert.equal(tailClasses(report(1000,1101,1000)).class,'floating-only-excess');
});

test('rf1795 positional reduction groups each arm only at its sequence position', () => {
  const entry = (sequence,values) => ({
    sequence,
    report:report(values.closed,values.floating,values['prod-l1-direct']),
  });
  const reduction = positionReduction([
    entry(['closed','floating','prod-l1-direct'],{closed:100,floating:200,'prod-l1-direct':300}),
    entry(['prod-l1-direct','floating','closed'],{closed:110,floating:210,'prod-l1-direct':310}),
  ]);
  assert.equal(reduction.closed.mean.positions[0].mean,100);
  assert.equal(reduction.closed.mean.positions[2].mean,110);
  assert.equal(reduction.closed.mean.positional_spread,10);
  assert.equal(reduction.floating.mean.positions[1].n,2);
  assert.equal(reduction['prod-l1-direct'].mean.positions[0].mean,310);
  assert.equal(reduction['prod-l1-direct'].mean.positions[2].mean,300);
});

test('rf1795 handle attribution reports process candidate and resolution inside the noise band', () => {
  const hz = 10;
  const post = 1000;
  const make = (phase,qpc,handles,host,child) => ({
    run_id:'run',arm:'floating',phase,qpc,read_end_qpc:qpc + 1,qpc_hz:hz,
    cpu_100ns:0,private_bytes:1000,handles,hwnds:2,
    processes:[{pid:1,handles:host},{pid:2,handles:child}],
  });
  const result = handleAttributionRows([
    {kind:'arm',arm:'floating',run_id:'run',qpc_hz:hz,pid:2,host_pid:1,post_close_qpc:post},
  ],[
    make('before',post - 100,100,50,40),
    make('after_close',post + 10,124,60,54),
    make('after_close',post + 30,103,51,42),
  ]);
  assert.equal(result.verdict,'Pass');
  assert.equal(result.owner_candidate_at_plus_1s,'child-artifact-runner-process');
  assert.equal(result.at_plus_1s.handles_delta,24);
  assert.equal(result.at_plus_1s.host_handles_delta,10);
  assert.equal(result.at_plus_1s.child_handles_delta,14);
  assert.equal(result.first_resolved_second,3);
  assert.equal(result.state,'resolves-within-11s');
});

test('rf1795 soak stability uses inclusive predeclared ratio boundaries and increasing loss counts', () => {
  const segment = (index,value,missing = 0,p99 = value) => ({metrics:{
    mean:value,p50:value,p99,late:0,Missing:missing,SubmitDropped:0,
  }});
  const boundary = [0,1,2,3].map(index => segment(index,100))
    .concat([4,5,6,7].map(index => segment(index,105,0,110)));
  assert.deepEqual(evaluateCallbackStability(boundary).failures,[]);
  const drift = [0,1,2,3].map(index => segment(index,100))
    .concat([4,5,6,7].map(index => segment(index,111)));
  assert.ok(evaluateCallbackStability(drift).failures.some(reason => reason.includes('mean')));
  const loss = [0,1,2,3].map(index => segment(index,100,0))
    .concat([4,5,6,7].map(index => segment(index,100,1)));
  assert.ok(evaluateCallbackStability(loss).failures.includes('Missing count increased in the second half'));
});
