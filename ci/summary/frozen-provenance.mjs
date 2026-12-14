import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

export const baselines = [
  {
    name: "dsp",
    path: "crates/ruviform-math/benches/frozen/dsp_baseline.json",
    source: "evidence/rf807/dsp_baseline.candidate.json",
    schema: "rvf.dsp-frozen-baseline/v1",
  },
  {
    name: "e2e",
    path: "crates/ruviform-audio-test/benches/frozen/pipeline_baseline.json",
    source: "evidence/rf807/e2e_baseline.candidate.json",
    schema: "rvf.e2e-frozen-baseline/v1",
  },
];

export function read(path) {
  return JSON.parse(readFileSync(new URL("../../" + path, import.meta.url), "utf8"));
}

// Read the reviewed source path, not an arbitrary file chosen by the input.
export function verifyPromotion(spec, pin, candidate) {
  assert.equal(pin.schema, spec.schema, "wrong schema");
  assert.ok(pin.approval && typeof pin.approval === "object" && !Array.isArray(pin.approval),
    "pin has no approval");
  assert.equal(pin.approval.promoted_from, spec.source, "wrong promotion source");
  const date = pin.approval.promoted_on;
  assert.match(date, /^\d{4}-\d\d-\d\d$/, "missing or malformed promotion date");
  assert.equal(new Date(date).toISOString().slice(0, 10), date, "invalid promotion date");
  assert.equal(candidate.approval, null, "candidate must be unapproved");
  assert.ok(pin.measured_env && Object.keys(pin.measured_env).length > 0, "missing measurement environment");
  assert.ok(Object.keys(pin.cells).length > 0, "empty measurement set");
  for (const cell of Object.values(pin.cells)) {
    assert.equal(cell.errors, 0, "nonzero measurement errors");
    assert.ok(Number.isSafeInteger(cell.work_count) && cell.work_count > 0, "missing measured work");
  }
  const actual = { ...pin, approval: null };
  const original = candidate;
  const fields = [...new Set([...Object.keys(actual), ...Object.keys(original)])]
    .filter(key => !isDeepStrictEqual(actual[key], original[key])).sort();
  const cells = [...new Set([...Object.keys(actual.cells), ...Object.keys(original.cells)])]
    .filter(key => !isDeepStrictEqual(actual.cells[key], original.cells[key])).sort();
  assert.deepEqual(actual, original,
    "promotion mismatch: " + fields.join(", ") + (cells.length ? " / " + cells.join(", ") : ""));
}

if (import.meta.main) {
  for (const spec of baselines) {
    try {
      verifyPromotion(spec, read(spec.path), read(spec.source));
      console.log("PASS", spec.name, spec.source);
    } catch (error) {
      console.error("FAIL", spec.name, spec.source, error.message);
      process.exitCode = 1;
    }
  }
}
