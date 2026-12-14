import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

export const baselines = [
  {
    name: "dsp",
    keys: ["dot/1024", "dot/256", "dot/4096", "fir/1024", "fir/256", "fir/4096"],
    measurements: ["min_ratio", "measured_ratio", "measured_a_median_ns", "measured_b_median_ns"],
    path: "crates/ruviform-math/benches/frozen/dsp_baseline.json",
    source: "evidence/rf807/dsp_baseline.candidate.json",
    schema: "rvf.dsp-frozen-baseline/v1",
  },
  {
    name: "e2e",
    keys: ["input/typed-rt", "output/session"],
    measurements: ["max_norm_ratio", "measured_norm", "measured_median_ns", "measured_ref_median_ns"],
    path: "crates/ruviform-audio-test/benches/frozen/pipeline_baseline.json",
    source: "evidence/rf807/e2e_baseline.candidate.json",
    schema: "rvf.e2e-frozen-baseline/v1",
  },
];

export function read(path) {
  return JSON.parse(readFileSync(new URL("../../" + path, import.meta.url), "utf8"));
}

// The v1 writers in dsp_frozen.rs and pipeline_frozen.rs emit fixed sets.
// Equality alone cannot detect the same omission in both files. Do not
// recompute the gate from rounded values or infer human approval here.
export function verifyMeasurements(spec, data) {
  assert.equal(data.schema, spec.schema, "wrong schema");
  const env = data.measured_env;
  for (const field of ["os", "arch", "cpu", "rustc"]) assert.match(env[field], /\S/, field);
  assert.match(env.repo_sha, /^[a-f0-9]{40}$/, "missing measured revision");
  assert.ok(Number.isSafeInteger(env.cores) && env.cores > 0, "invalid core count");
  if (spec.name === "dsp") assert.match(env.detected_level, /\S/, "missing SIMD level");
  assert.match(data.threshold_rule, /\S/, "missing threshold rule");
  assert.deepEqual(Object.keys(data.cells).sort(), spec.keys, "empty measurement set or wrong keys");
  assert.deepEqual(Object.keys(data.limiter).sort(), spec.keys, "wrong limiter keys");
  for (const key of spec.keys) {
    const cell = data.cells[key];
    assert.match(data.limiter[key], /\S/, key + " missing limiter");
    assert.equal(cell.errors, 0, "nonzero measurement errors");
    assert.ok(Number.isSafeInteger(cell.work_count) && cell.work_count > 0, "missing measured work");
    for (const field of spec.measurements) {
      assert.ok(Number.isFinite(cell[field]) && cell[field] > 0, key + " invalid " + field);
    }
    if (spec.name === "e2e") assert.match(cell.expected_digest, /^0x[a-f0-9]{16}$/, key + " digest");
  }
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
  verifyMeasurements(spec, pin);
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
