import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { baselines, read, verifyDspReceipts, verifyMeasurements, verifyPromotion } from "../frozen-provenance.mjs";

for (const spec of baselines) {
  const pin = read(spec.path);
  const candidate = read(spec.source);

  test(spec.name + ": check actual source, never treat an unverified pair as approved", () => {
    verifyPromotion(spec, pin, candidate);
  });

  test(spec.name + ": reject wrong roles, dates, missing source and incomplete data", () => {
    assert.throws(() => verifyPromotion(spec, candidate, pin), /no approval/);
    assert.throws(() => verifyPromotion(spec, pin, pin), /candidate must be unapproved/);
    for (const approval of [{}, { ...pin.approval, promoted_from: "other.json" },
      { ...pin.approval, promoted_from: spec.source },
      { promoted_from: spec.origin }, { ...pin.approval, promoted_on: "2026-02-30" }]) {
      assert.throws(() => verifyPromotion(spec, { ...pin, approval }, candidate));
    }
    assert.throws(() => read("ci/summary/fixtures/frozen/nonexistent.candidate.json"), { code: "ENOENT" });
    assert.throws(() => verifyPromotion(spec, { ...pin, cells: {} }, candidate), /empty measurement/);
    assert.throws(() => verifyPromotion(spec, pin, { ...candidate, cells: {} }), /promotion mismatch/);
    const invalid = structuredClone(pin);
    Object.values(invalid.cells)[0].errors = 1;
    assert.throws(() => verifyPromotion(spec, invalid, candidate), /nonzero measurement errors/);
  });

  test(spec.name + ": reject one-cell threshold, timing and non-cell mutations", () => {
    // In-memory positive control starts with measured candidate data, never the pin.
    const control = { ...candidate, approval: { promoted_from: spec.origin, promoted_on: "2000-01-01" } };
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

for (const spec of baselines) {
  test(spec.name + ": equality cannot promote two equally incomplete files", () => {
    const source = read(spec.source);
    const approve = (candidate) => verifyPromotion(spec,
      { ...candidate, approval: { promoted_from: spec.origin, promoted_on: "2000-01-01" } }, candidate);
    const [key] = Object.keys(source.cells);
    const malformed = (mutate) => {
      const candidate = structuredClone(source);
      mutate(candidate, candidate.cells[key]);
      assert.throws(() => approve(candidate));
    };
    approve(source);
    malformed(x => delete x.cells[key]);
    malformed(x => { x.cells.extra = x.cells[key]; });
    malformed(x => delete x.limiter[key]);
    malformed(x => { x.measured_env = { os: "windows" }; });
    malformed(x => { x.measured_env.repo_sha = "unknown"; });
    malformed(x => { x.measured_env.cores = 0; });
    malformed(x => { x.threshold_rule = " "; });
    for (const field of Object.keys(source.cells[key])) {
      malformed((_, cell) => delete cell[field]);
    }
    if (spec.name === "dsp") {
      malformed((_, cell) => { cell.min_ratio = Infinity; });
      malformed((_, cell) => { cell.measured_ratio = 0; });
      malformed(x => delete x.measured_env.detected_level);
    } else {
      malformed((_, cell) => { cell.expected_digest = "0xDEAD"; });
      malformed((_, cell) => { cell.measured_ref_median_ns = -1; });
      malformed((_, cell) => { cell.max_norm_ratio = "3.97"; });
    }
  });
}

// The first JSONL run wrote this separate, still-unapproved candidate.
// Never pool the later normal/selftest runs or count a write as a gate pass.
test("#1425: Linux DSP candidate is traceable to its own write receipt, not the #811 pin", () => {
  const stem = "dsp-linux-cloud-335ab5e67c54-20261214T014934Z";
  const base = "ci/summary/fixtures/frozen/" + stem;
  const path = base + ".candidate.json";
  const spec = baselines.find(item => item.name === "dsp");
  const raw = file => readFileSync(new URL("../../../" + file, import.meta.url), "utf8");
  const candidate = read(path);
  const records = raw(base + ".jsonl").trim().split(/\r?\n/).map(line => JSON.parse(line));
  // In particular protect the threshold, which Rust computed before rounding
  // for the log. A checksum is a drift guard, not a signature or an approval.
  assert.equal(createHash("sha256").update(raw(path)).digest("hex"),
    "bfc77ab8f0cd876a34224413505a76d1327e12b0976cfa5886d37a30508fb2ae");
  assert.equal(candidate.approval, null);
  verifyMeasurements(spec, candidate);

  const checkReceipt = ([run, ...rows]) => {
    const receipt = rows.pop();
    const { detected_level, ...env } = candidate.measured_env;
    assert.deepEqual(run, { type: "run", schema: "rvf.dsp-frozen.run/v1", lane: "bench-frozen",
      tool: "dsp_frozen", mode: "write-baseline", ...env, a: candidate.a, b: candidate.b,
      b_level: detected_level, reps: 7, baseline: null, injected: null });
    assert.deepEqual(receipt, { type: "baseline_candidate",
      path: "evidence/rf1425/" + stem + ".candidate.json", cells: spec.keys.length, verdict: "written", approval: null });
    assert.deepEqual(rows.map(row => row.key).sort(), spec.keys);
    for (const row of rows) {
      const cell = candidate.cells[row.key];
      assert.equal(row.type, "cell");
      assert.equal(row.key, row.kernel + "/" + row.len);
      assert.equal(row.verdict, "not_run");
      assert.equal(row.reason, "write_baseline_mode");
      assert.equal(row.min_ratio, null);
      assert.equal(row.ratio, cell.measured_ratio);
      assert.equal(row.work_count, cell.work_count);
      assert.equal(row.limiter, candidate.limiter[row.key]);
      assert.equal(row.errors_a, 0);
      assert.equal(row.errors_b, 0);
      assert.equal(row.a.median_ns, cell.measured_a_median_ns);
      assert.equal(row.b.median_ns, cell.measured_b_median_ns);
      assert.equal(row.a.reps, run.reps);
      assert.equal(row.b.reps, run.reps);
      assert.equal(row.a.level, "fallback");
      assert.equal(row.b.level, run.b_level);
    }
  };
  const first = records.slice(0, spec.keys.length + 2);
  checkReceipt(first);
  for (const mutate of [
    r => { r[0].repo_sha = "other"; },
    r => { r[1] = r[2]; },
    r => { r[1].verdict = "pass"; },
    r => { r[2].a.median_ns++; },
    r => { r.at(-1).path = spec.source; },
    r => { r.pop(); },
  ]) {
    const invalid = structuredClone(first);
    mutate(invalid);
    assert.throws(() => checkReceipt(invalid));
  }
});

test("#1425: re-certification cannot silently re-fit the minima or choose another run", () => {
  const spec = baselines.find(item => item.name === "dsp");
  const source = read(spec.source);
  const { approval } = read(spec.path);
  for (const mutate of [
    x => { x.cells["dot/4096"].min_ratio = 1.2; },
    x => { x.cells["fir/256"].measured_a_median_ns++; },
    x => { x.cells["dot/256"].measured_ratio = 1.805; }, // run 2
    x => { x.cells["fir/1024"].work_count++; },
    x => { x.measured_env.os = "windows"; },
    x => { x.threshold_rule = "recalculated"; },
    x => { x.limiter["fir/256"] = "other"; },
  ]) {
    // A pure equality check would accept the same corruption on both sides.
    const candidate = structuredClone(source);
    mutate(candidate);
    assert.throws(() => verifyPromotion(spec, { ...candidate, approval }, candidate));
  }
});

test("#1425: reject a stale, incomplete, relabelled or contradictory receipt", () => {
  const spec = baselines.find(item => item.name === "dsp");
  const candidate = read(spec.source);
  const previous = read(spec.previous);
  const rows = readFileSync(new URL("../../../" + spec.receipt, import.meta.url), "utf8")
    .trim().split(/\r?\n/).map(line => JSON.parse(line));
  const check = records => verifyDspReceipts(spec, candidate, previous, records);
  check(rows);
  for (const mutate of [
    r => { r[0].repo_sha = "0".repeat(40); },
    r => { r[1] = r[2]; },
    r => { r[3].min_ratio = 1.2; },
    r => { r[7].verdict = "fail"; },
    r => { r[10].errors_a++; },
    r => { r[18].ratio = 1; },
    r => { r[24].injected = null; },
    r => { r[25].reason = "output_mismatch"; },
    r => { r.pop(); },
  ]) {
    const invalid = structuredClone(rows);
    mutate(invalid);
    assert.throws(() => check(invalid));
  }
});

test("#1425: the old Windows pair is still a negative control, not a restored source", () => {
  const dsp = baselines.find(item => item.name === "dsp");
  const old = { ...dsp, origin: "evidence/rf807/dsp_baseline.candidate.json",
    source: "ci/summary/fixtures/frozen/dsp_baseline.candidate.json" };
  const previous = read(dsp.previous);
  const recorded = read(old.source);
  assert.throws(() => verifyPromotion(old, previous, recorded), /promotion mismatch: cells/);
  for (const key of dsp.keys) {
    assert.notEqual(previous.cells[key].min_ratio, recorded.cells[key].min_ratio);
  }
});
