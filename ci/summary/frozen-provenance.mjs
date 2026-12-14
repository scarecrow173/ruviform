import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

// origin is part of the signed-off approval record. Only source is read from disk.
export const baselines = [
  {
    name: "dsp",
    keys: ["dot/1024", "dot/256", "dot/4096", "fir/1024", "fir/256", "fir/4096"],
    measurements: ["min_ratio", "measured_ratio", "measured_a_median_ns", "measured_b_median_ns"],
    path: "crates/ruviform-math/benches/frozen/dsp_baseline.json",
    origin: "evidence/rf1425/dsp-linux-c4965b6fc9b4-20261214T044048Z.candidate.json",
    source: "ci/summary/fixtures/frozen/dsp-linux-c4965b6fc9b4-20261214T044048Z.candidate.json",
    previous: "ci/summary/fixtures/frozen/dsp-windows-462539e2.prior-pin.json",
    receipt: "ci/summary/fixtures/frozen/dsp-linux-c4965b6fc9b4-20261214T044048Z.jsonl",
    revision: "c4965b6fc9b409951117d495783d173be5d4c17f",
    schema: "rvf.dsp-frozen-baseline/v1",
  },
  {
    name: "e2e",
    keys: ["input/typed-rt", "output/session"],
    measurements: ["max_norm_ratio", "measured_norm", "measured_median_ns", "measured_ref_median_ns"],
    path: "crates/ruviform-audio-test/benches/frozen/pipeline_baseline.json",
    origin: "evidence/rf807/e2e_baseline.candidate.json",
    source: "ci/summary/fixtures/frozen/e2e_baseline.candidate.json",
    schema: "rvf.e2e-frozen-baseline/v1",
  },
];

// Check immutable reviewed bytes, not a digest supplied by the candidate.
function checkedText(path, digest) {
  const bytes = readFileSync(new URL("../../" + path, import.meta.url));
  assert.equal(createHash("sha256").update(bytes).digest("hex"), digest, "evidence drift: " + path);
  return bytes.toString("utf8");
}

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
  assert.equal(pin.approval.promoted_from, spec.origin, "wrong promotion source");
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
  if (spec.name === "dsp") {
    const previous = checkedText(spec.previous, "5c58d7450fb72222de4d85f385d1154b1f968e47829d32437076aba42ee3a7d7");
    const receipt = checkedText(spec.receipt, "d184e969d77a7c7104d79acad4135f8724c25485cb759c738c15e04063f96b6b");
    verifyDspReceipts(spec, candidate, JSON.parse(previous),
      receipt.trim().split(/\r?\n/).map(line => JSON.parse(line)));
  }
}

// #1425: these values were re-certified, not tuned to the new host. The
// predecessor is escrow for the six minima ONLY, not a valid #811 candidate.
export function verifyDspReceipts(spec, candidate, previous, records) {
  assert.equal(candidate.threshold_rule, "Retain the six #811 Windows minima unchanged; #1425 uses the first of three consecutive passing Linux runs, not a new half-advantage fit.");
  assert.equal(candidate.issue, previous.issue);
  assert.equal(candidate.metric, previous.metric);
  assert.equal(candidate.a, previous.a);
  assert.equal(candidate.b, previous.b);
  assert.equal(candidate.measured_env.repo_sha, spec.revision);
  const { detected_level, ...env } = candidate.measured_env;
  const size = spec.keys.length + 2;
  assert.equal(records.length, 4 * size, "expected three normal runs and one selftest");
  for (let i = 0; i < 4; i++) {
    const [head, ...cells] = records.slice(i * size, (i + 1) * size);
    const gate = cells.pop();
    const injected = i === 3;
    const verdict = injected ? "fail" : "pass";
    const level = injected ? "fallback" : detected_level;
    assert.deepEqual(head, { type: "run", schema: "rvf.dsp-frozen.run/v1", lane: "bench-frozen",
      tool: "dsp_frozen", mode: injected ? "selftest" : "run", ...env, a: candidate.a,
      b: injected ? candidate.a : candidate.b, b_level: level, reps: 7, baseline: spec.path,
      injected: injected ? { kind: "b_forced_fallback",
        detail: "B side timed with SimdToken::force_fallback() — simulates dispatch degraded to scalar" } : null });
    assert.deepEqual(gate, { type: "gate", gate_mode: "fail_closed", baseline: spec.path,
      baseline_status: "ok", cells: 6, pass: injected ? 0 : 6, fail: injected ? 6 : 0,
      unsupported: 0, not_run: 0, errors: 0, verdict });
    assert.deepEqual(cells.map(c => c.key).sort(), spec.keys);
    for (const c of cells) {
      assert.equal(c.type, "cell");
      assert.ok(Number.isSafeInteger(c.work_count) && c.work_count > 0);
      assert.equal(c.key, c.kernel + "/" + c.len);
      assert.equal(c.a.level, "fallback");
      assert.equal(c.b.level, level);
      assert.equal(c.a.reps, head.reps);
      assert.equal(c.b.reps, head.reps);
      assert.equal(c.errors_a, 0);
      assert.equal(c.errors_b, 0);
      assert.equal(c.min_ratio, previous.cells[c.key].min_ratio, "changed #811 minimum " + c.key);
      assert.equal(c.verdict, verdict);
      assert.ok(Number.isFinite(c.ratio) && c.ratio > 0);
      // This recorded control series is unambiguous even after rounding.
      if (injected) {
        assert.match(c.reason, /^ratio_below_threshold /);
        assert.ok(c.ratio < c.min_ratio);
      } else {
        assert.equal(c.reason, null);
        assert.ok(c.ratio >= c.min_ratio);
      }
      if (i === 0) {
        assert.deepEqual(candidate.cells[c.key], {
          min_ratio: c.min_ratio, measured_ratio: c.ratio, measured_a_median_ns: c.a.median_ns,
          measured_b_median_ns: c.b.median_ns, errors: 0, work_count: c.work_count,
        }, "first run mismatch " + c.key);
        assert.equal(candidate.limiter[c.key], c.limiter);
      }
    }
  }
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
