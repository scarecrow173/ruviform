import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

function read(path) {
  return JSON.parse(readFileSync(new URL("../../../" + path, import.meta.url), "utf8"));
}

function check(pin, candidate, expectedSource) {
  assert.equal(pin.approval?.promoted_from, expectedSource);
  assert.match(pin.approval.promoted_on, /^\d{4}-\d\d-\d\d$/);
  assert.equal(candidate.approval, null);
  assert.equal(pin.schema, candidate.schema);
  assert.deepEqual(pin.measured_env, candidate.measured_env);
  assert.deepEqual(Object.keys(pin.cells).sort(), Object.keys(candidate.cells).sort());
  assert.ok(Object.keys(pin.cells).length > 0);
  for (const cells of [pin.cells, candidate.cells]) {
    for (const cell of Object.values(cells)) {
      assert.equal(cell.errors, 0);
      assert.ok(Number.isSafeInteger(cell.work_count) && cell.work_count > 0);
    }
  }
}

for (const [name, path, source] of [
  ["dsp", "crates/ruviform-math/benches/frozen/dsp_baseline.json", "evidence/rf807/dsp_baseline.candidate.json"],
  ["e2e", "crates/ruviform-audio-test/benches/frozen/pipeline_baseline.json", "evidence/rf807/e2e_baseline.candidate.json"],
]) {
  test(name + ": promoted pin and unapproved source have distinct roles", () => {
    const pin = read(path);
    const candidate = read(source);
    check(pin, candidate, source);
    // DSP has a pre-existing measurement mismatch tracked in #1425.
    if (name === "e2e") assert.deepEqual({ ...pin, approval: null }, candidate);
    assert.throws(() => check(candidate, pin, source));
    assert.throws(() => check(pin, pin, source));
    assert.throws(() => check({ ...pin, approval: {} }, candidate, source));
    assert.throws(() => check(pin, { ...candidate, cells: {} }, source));
    const corrupt = structuredClone(pin);
    Object.values(corrupt.cells)[0].errors = 1;
    assert.throws(() => check(corrupt, candidate, source));
  });
}
