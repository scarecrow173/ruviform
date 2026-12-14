import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import { baselines, read, verifyPromotion } from "../frozen-provenance.mjs";

for (const spec of baselines) {
  const pin = read(spec.path);
  const candidate = read(spec.source);

  test(spec.name + ": check actual source, never treat an unverified pair as approved", t => {
    // #1425: the historical DSP pair already differed in #811. It must be
    // rejected. No other mismatch (or future change to either file) is exempt.
    const fingerprint = createHash("sha256").update(JSON.stringify([pin, candidate])).digest("hex");
    if (spec.name === "dsp" && fingerprint === "492e963138ba1e65f0ffbde01afdab37ebb5e4639c5441d8d9f10ba3f0f2a68c") {
      assert.throws(() => verifyPromotion(spec, pin, candidate), /promotion mismatch: cells \/ dot\/1024/);
      t.diagnostic("#1425: historical DSP provenance REJECTED; use node ci/summary/frozen-provenance.mjs");
      return;
    }
    verifyPromotion(spec, pin, candidate);
  });

  test(spec.name + ": reject wrong roles, dates, missing source and incomplete data", () => {
    assert.throws(() => verifyPromotion(spec, candidate, pin), /no approval/);
    assert.throws(() => verifyPromotion(spec, pin, pin), /candidate must be unapproved/);
    for (const approval of [{}, { ...pin.approval, promoted_from: "other.json" },
      { promoted_from: spec.source }, { ...pin.approval, promoted_on: "2026-02-30" }]) {
      assert.throws(() => verifyPromotion(spec, { ...pin, approval }, candidate));
    }
    assert.throws(() => read("evidence/rf807/nonexistent.candidate.json"), { code: "ENOENT" });
    assert.throws(() => verifyPromotion(spec, { ...pin, cells: {} }, candidate), /empty measurement/);
    assert.throws(() => verifyPromotion(spec, pin, { ...candidate, cells: {} }), /promotion mismatch/);
    const invalid = structuredClone(pin);
    Object.values(invalid.cells)[0].errors = 1;
    assert.throws(() => verifyPromotion(spec, invalid, candidate), /nonzero measurement errors/);
  });

  test(spec.name + ": reject one-cell threshold, timing and non-cell mutations", () => {
    // In-memory positive control starts with measured candidate data, never the pin.
    const control = { ...candidate, approval: { promoted_from: spec.source, promoted_on: "2000-01-01" } };
    verifyPromotion(spec, control, candidate);
    const fields = spec.name === "dsp"
      ? ["min_ratio", "measured_ratio", "measured_a_median_ns", "measured_b_median_ns"]
      : ["max_norm_ratio", "measured_norm", "measured_median_ns", "expected_digest"];
    for (const field of fields) {
      const changed = structuredClone(control);
      const cell = Object.values(changed.cells)[0];
      assert.ok(Object.hasOwn(cell, field));
      cell[field] = field === "expected_digest" ? "0x0000000000000000" : cell[field] + 0.125;
      assert.throws(() => verifyPromotion(spec, changed, candidate), /promotion mismatch: cells/);
    }
    assert.throws(() => verifyPromotion(spec, control,
      { ...candidate, threshold_rule: "other" }), /promotion mismatch: threshold_rule/);
    assert.throws(() => verifyPromotion(spec, control,
      { ...candidate, measured_env: { ...candidate.measured_env, os: "other" } }), /promotion mismatch: measured_env/);
  });
}
