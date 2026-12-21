import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { mkdtempInTestTmp } from "../../../tools/test-tmp.mjs";
import test from "node:test";
import {
  assessFullCiRun, assessObservedLeg, assessPackedCiRun, CHECKOUT_STEP, CHECKOUT_STEP_V1,
  CHECKOUT_STEP_V4, createPackedInventory, createPackedInventoryFromProfile, DEFAULT_PACKED_STEP_FAILURES, FULL_CI_JOBS, FULL_CI_JOBS_V1, MACOS_OBSERVED_JOB,
  PACKED_INVENTORY_V3, PACKED_INVENTORY_V4, PACKED_REQUIRED_JOBS, PACKED_REQUIRED_STEPS,
  PACKED_REQUIRED_STEPS_V3, packedInventoryProfile, readFullCiAttempt,
} from "../full-ci.mjs";

const SHA = "a".repeat(40);
const RUN = { id: 100, attempt: 1, branch: "main", sha: SHA, conclusion: "success" };
const mac = "ui-gpui-verify-macos";
const required = "verify (windows-latest)";
const goodSteps = (marker = CHECKOUT_STEP) => [{ name: marker, status: "completed", conclusion: "success" }];
const jobRows = (run = RUN, legacy = false) => (legacy ? FULL_CI_JOBS_V1 : FULL_CI_JOBS).map((name, n) => ({
  name, id: 1000 * run.attempt + n + 1, run_id: run.id, run_attempt: run.attempt, head_sha: run.sha,
  status: "completed", conclusion: "success", steps: goodSteps(legacy ? CHECKOUT_STEP_V1 : CHECKOUT_STEP),
}));
const byName = (jobs, name) => jobs.find((job) => job.name === name);
const apiRun = (r) => ({ id: r.id, run_attempt: r.attempt, head_sha: r.sha, status: "completed", conclusion: r.conclusion, head_branch: r.branch,
  path: ".github/workflows/ci.yml", head_repository: { full_name: "test/repo" } });

test("the existing local git checkout is compared to event SHA and explicit expected SHA", (t) => {
  const dir = mkdtempInTestTmp("full-ci-sha-");
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q");
  git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-qm", "snapshot");
  const head = git("rev-parse", "HEAD");
  const cmd = fileURLToPath(new URL("../check-full-ci-checkout.sh", import.meta.url)).replaceAll("\\", "/");
  const run = (event, expected) => spawnSync("bash", [cmd], {
    cwd: dir, env: { ...process.env, CI_EVENT_SHA: event, CI_EXPECTED_SHA: expected }, encoding: "utf8",
  });
  assert.equal(run(head, "").status, 0);
  assert.equal(run(head, head).status, 0);
  assert.match(run(head, head).stdout, new RegExp(head));
  assert.equal(run(SHA, head).status, 1);
  assert.equal(run(head, SHA).status, 1);
  assert.equal(run("", head).status, 1);
});

test("only a completed success with every required lane and SHA guard proves the run", () => {
  const jobs = jobRows();
  assert.equal(assessFullCiRun(RUN, jobs).outcome, "verified");
  for (const conclusion of ["cancelled", "timed_out", "startup_failure", "failure"]) {
    assert.notEqual(assessFullCiRun({ ...RUN, conclusion }, jobs).outcome, "verified");
  }
  assert.equal(assessFullCiRun(RUN, jobs.filter((j) => j.name !== required)).outcome, "failure");
  for (const conclusion of ["failure", "skipped", "cancelled"]) {
    const control = jobRows();
    byName(control, required).steps[0].conclusion = conclusion;
    assert.equal(assessFullCiRun(RUN, control).outcome, "failure");
  }
  const legacy = jobs.map((j) => ({ ...j, steps: [] }));
  legacy.push({ name: "ci-summary", conclusion: "success", steps: [] });
  assert.equal(assessFullCiRun(RUN, legacy).outcome, "unverified");
});

test("v1 and v2 prove only their exact inventory; unmarked and mixed runs cannot prove success", () => {
  const past = jobRows(RUN, true);
  const current = jobRows();
  assert.equal(past.length, 22);
  assert.equal(current.length, 19);
  assert.deepEqual(past.filter(j => !current.some(c => c.name === j.name)).map(j => j.name), [
    "ui-verify (ubuntu-latest)", "ui-verify (windows-latest)", "ui-verify-macos",
  ]);
  assert.equal(assessFullCiRun(RUN, past).outcome, "verified");
  const truncatedV1 = past.filter(j => !j.name.startsWith("ui-verify"));
  assert.match(assessFullCiRun(RUN, truncatedV1).reasons.join(), /ui-verify.*required lane missing/);
  assert.equal(assessFullCiRun(RUN, current).outcome, "verified");
  assert.match(assessFullCiRun(RUN, [...current, { ...byName(past, "ui-verify-macos"), steps: goodSteps() }]).reasons.join(), /unexpected/);
  assert.match(assessFullCiRun(RUN, [...current, byName(past, "ui-verify-macos")]).reasons.join(), /conflicting/);
  assert.equal(assessFullCiRun(RUN, current.map(j => ({ ...j, steps: [] }))).outcome, "failure");
});

test("retired Web SDK macOS interruptions still use the v1 optional policy", () => {
  const run = { ...RUN, conclusion: "failure" };
  const rows = jobRows(run, true);
  Object.assign(byName(rows, "ui-verify-macos"), { conclusion: "abandoned", steps: [] });
  assert.equal(assessFullCiRun(run, rows).outcome, "mac-not-run");
  assert.deepEqual(assessFullCiRun(run, rows).notRun, ["ui-verify-macos"]);
  Object.assign(byName(rows, "ui-verify-macos"), { conclusion: "failure" });
  assert.equal(assessFullCiRun(run, rows).outcome, "failure");
});

for (const legacy of [false, true]) {
  test("same-generation " + (legacy ? "v1" : "v2") + " partial rerun uses original inventory", async () => {
    const run = { ...RUN, attempt: 2 };
    const first = jobRows(RUN, legacy);
    const exact = [jobRows(run, legacy)[0]];
    const request = async (path) => {
      const rows = path.includes("filter=all") ? [...first, ...exact] : exact;
      return path.endsWith("/100") ? apiRun(run) : { total_count: rows.length, jobs: rows };
    };
    assert.equal(assessFullCiRun(run, await readFullCiAttempt(request, "test/repo", run)).outcome, "verified");
  });
}

test("only known Mac cancellations are optional; preserve the actual status and past failed attempt", () => {
  const jobs = jobRows();
  Object.assign(byName(jobs, mac), { conclusion: "cancelled", steps: [] });
  assert.deepEqual(assessFullCiRun(RUN, jobs).notRun, [mac]);
  assert.equal(assessFullCiRun(RUN, jobs).outcome, "verified");
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, jobs).outcome, "mac-not-run");
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "cancelled" }, jobs).outcome, "unverified");

  for (const conclusion of ["failure", "skipped"]) {
    const control = jobRows();
    byName(control, mac).conclusion = conclusion;
    assert.equal(assessFullCiRun(RUN, control).outcome, "failure");
  }
  const previousFailure = jobRows();
  byName(previousFailure, mac).conclusion = "failure";
  const cancelledRerun = { ...byName(jobs, mac), run_attempt: 2 };
  assert.equal(assessFullCiRun({ ...RUN, attempt: 2 }, [...previousFailure, cancelledRerun]).outcome, "failure");

  byName(jobs, required).conclusion = "failure";
  assert.equal(assessFullCiRun(RUN, jobs).outcome, "failure");
  byName(jobs, mac).steps = [{ ...goodSteps()[0], conclusion: "failure" }];
  assert.match(assessFullCiRun(RUN, jobs).reasons.join("; "), /failure before cancellation/);
});

test("attempt endpoint and all-attempt view prove a valid partial rerun", async () => {
  const run = { ...RUN, attempt: 2 };
  const previous = jobRows();
  const latest = [jobRows(run)[0]];
  const calls = [];
  const result = await readFullCiAttempt(async (path) => {
    calls.push(path);
    if (path.endsWith("/100")) return apiRun(run);
    const jobs = path.includes("filter=all") ? [...previous, ...latest] : latest;
    return { total_count: jobs.length, jobs };
  }, "test/repo", run);
  assert.deepEqual(calls, [
    "/repos/test/repo/actions/runs/100/attempts/2/jobs?per_page=100&page=1",
    "/repos/test/repo/actions/runs/100/jobs?filter=all&per_page=100&page=1",
    "/repos/test/repo/actions/runs/100",
  ]);
  assert.equal(assessFullCiRun(run, result).outcome, "verified");
});

test("a complete rerun still checks prior attempts for a conflicting inventory", async () => {
  const run = { ...RUN, attempt: 2 };
  const exact = jobRows(run);
  const request = (older) => async (path) => {
    if (path.endsWith("/100")) return apiRun(run);
    const jobs = path.includes("filter=all") ? [...older, ...exact] : exact;
    return { total_count: jobs.length, jobs };
  };
  const mixed = await readFullCiAttempt(request(jobRows(RUN, true)), "test/repo", run);
  assert.deepEqual(assessFullCiRun(run, mixed).reasons, ["conflicting Full CI checkout generations"]);
  const complete = await readFullCiAttempt(request(jobRows()), "test/repo", run);
  assert.equal(assessFullCiRun(run, complete).outcome, "verified");
  await assert.rejects(readFullCiAttempt(request([]), "test/repo", run), /lacks a prior attempt/);
});

test("a complete rerun cannot verify when intermediate attempt evidence is omitted", async () => {
  const run = { ...RUN, attempt: 3 };
  const exact = jobRows(run);
  await assert.rejects(readFullCiAttempt(async (path) => {
    if (path.endsWith("/100")) return apiRun(run);
    const jobs = path.includes("filter=all") ? [...jobRows(), ...exact] : exact;
    return { total_count: jobs.length, jobs };
  }, "test/repo", run), /lacks a prior attempt/);
});

test("partial, wrong-SHA, wrong-attempt and changed-run API evidence never count as verified", async () => {
  const rows = jobRows();
  for (const bad of [
    { total_count: rows.length + 1, jobs: rows },
    { total_count: rows.length, jobs: rows.map((j, i) => i === 0 ? { ...j, head_sha: "b".repeat(40) } : j) },
    { total_count: rows.length, jobs: rows.map((j, i) => i === 0 ? { ...j, run_attempt: 2 } : j) },
    { total_count: rows.length, jobs: [rows[1], ...rows.slice(1)] },
  ]) {
    await assert.rejects(readFullCiAttempt(async () => bad, "test/repo", RUN), /Full CI/);
  }
  await assert.rejects(readFullCiAttempt(async (p) => p.endsWith("/100")
    ? apiRun({ ...RUN, attempt: 2 })
    : { total_count: rows.length, jobs: rows }, "test/repo", RUN), /changed/);
  await assert.rejects(readFullCiAttempt(async () => { throw new Error("HTTP 429"); }, "test/repo", RUN), /429/);
});

test("full pagination is required even when all current jobs look successful", async () => {
  const run = { ...RUN, attempt: 7 };
  const current = jobRows(run);
  const all = [...Array.from({ length: 6 }, (_, i) => jobRows({ ...RUN, attempt: i + 1 })).flat(), ...current];
  const first = { total_count: all.length, jobs: all.slice(0, 100) };
  const second = { total_count: all.length, jobs: all.slice(100) };
  const request = (missing) => async (path) => path.endsWith("/100") ? apiRun(run)
    : !path.includes("filter=all") ? { total_count: current.length, jobs: current }
    : path.endsWith("page=1") ? first : missing ? { ...second, jobs: [] } : second;
  assert.equal(assessFullCiRun(run, await readFullCiAttempt(request(false), "test/repo", run)).outcome, "verified");
  await assert.rejects(readFullCiAttempt(request(true), "test/repo", run), /incomplete page/);
});

test("no guard anywhere cannot hide actual skips/failures or mint legacy verification", () => {
  const withoutGuard = jobRows().map((j) => ({ ...j, steps: [] }));
  const skipped = withoutGuard.map((j) => ({ ...j, conclusion: "skipped" }));
  const s = assessFullCiRun(RUN, skipped);
  assert.equal(s.outcome, "failure");
  assert.ok(s.reasons.includes(required + ": skipped"));
  assert.deepEqual(assessFullCiRun(RUN, withoutGuard).reasons, ["all Full CI checkout guards are missing"]);
  byName(withoutGuard, mac).conclusion = "cancelled";
  withoutGuard.push({ name: "ci-summary", conclusion: "failure", steps: [] });
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, withoutGuard).outcome, "unverified");
  byName(withoutGuard, mac).conclusion = "failure";
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, withoutGuard).outcome, "failure");
});


const packedRows = (run = RUN, inventory = PACKED_INVENTORY_V4) => [...inventory.requiredJobs, inventory.observedJob].map((name, n) => ({
  name, id: 1000 * run.attempt + n + 1, run_id: run.id, run_attempt: run.attempt, head_sha: run.sha,
  status: "completed", conclusion: "success",
  steps: [inventory.checkoutStep, ...(inventory.requiredSteps[name] ?? [])].flatMap(goodSteps),
}));

test("packed inventory input is bounded, explicit and serializable for track-ci", () => {
  const base = {
    generation: "v9",
    checkoutStep: "Attest packed checkout",
    requiredSteps: { build: ["Build and test"] },
    observedJob: "observe",
  };
  for (const change of [
    { generation: "v0" }, { generation: "mixed" }, { observedJob: "build" },
    { requiredSteps: { build: [] } }, { requiredSteps: { build: ["Attest packed checkout"] } },
    { requiredSteps: { build: ["Build and test", "Build and test"] } }, { extra: true },
    { stepFailures: [] }, { stepFailures: ["failure", "timed_out"] },
    { stepFailures: [...DEFAULT_PACKED_STEP_FAILURES, "neutral"] },
    { stepFailures: [...DEFAULT_PACKED_STEP_FAILURES, "cancelled", "cancelled"] },
  ]) {
    const input = { ...base, ...change };
    if (change.requiredSteps == null) delete input.requiredSteps;
    assert.throws(() => createPackedInventory(input), TypeError);
  }
  const inventory = createPackedInventory(base);
  assert.throws(() => packedInventoryProfile({ ...inventory, requiredJobs: [] }), TypeError);
  const profile = {
    generation: "v9", checkoutStep: "Attest packed checkout", requiredJobs: ["build"], observedJob: "observe",
    markers: [{ job: "build", step: "Build and test" }],
  };
  assert.deepEqual(packedInventoryProfile(inventory), profile);
  const imported = createPackedInventoryFromProfile(profile);
  assert.deepEqual(packedInventoryProfile(imported), profile);
  assert.deepEqual(
    createPackedInventoryFromProfile({ ...profile, stepFailures: [...DEFAULT_PACKED_STEP_FAILURES, "cancelled"] }).stepFailures,
    [...DEFAULT_PACKED_STEP_FAILURES, "cancelled"],
  );
  for (const change of [
    { requiredJobs: ["build", "build"] }, { markers: [] },
    { markers: [{ job: "other", step: "Build and test" }] },
    { markers: [{ job: "build", step: "Build and test", extra: true }] },
    { markers: [{ job: "build", step: "Attest packed checkout" }] },
  ]) {
    assert.throws(() => createPackedInventoryFromProfile({ ...profile, ...change }), TypeError);
  }
  const duplicate = createPackedInventory({ ...base, generation: "v8", checkoutStep: "Prior packed checkout" });
  assert.throws(() => assessPackedCiRun(RUN, [], [inventory]), TypeError);
  assert.throws(() => assessPackedCiRun(RUN, [], [inventory, inventory], { legacyCheckoutSteps: [] }), TypeError);
  assert.throws(() => assessPackedCiRun(RUN, [], [inventory, duplicate], { legacyCheckoutSteps: ["Attest packed checkout"] }), TypeError);
  assert.throws(() => assessPackedCiRun(RUN, [], [{ ...inventory, stepFailures: ["failure"] }], { legacyCheckoutSteps: [] }), TypeError);
});

test("the shared packed evaluator preserves consumer-specific step strictness", () => {
  const input = {
    generation: "v7",
    checkoutStep: "Verify actual checkout SHA (v7)",
    requiredJobs: ["verify (ubuntu-latest)", "verify (windows-latest)"],
    observedJob: "verify-macos",
    markers: [
      { job: "verify (ubuntu-latest)", step: "Run packed verification" },
      { job: "verify (ubuntu-latest)", step: "Check repository hygiene" },
      { job: "verify (ubuntu-latest)", step: "Record real-GUI gate as not run" },
      { job: "verify (windows-latest)", step: "Run packed verification" },
    ],
  };
  const strict = createPackedInventoryFromProfile({ ...input, stepFailures: [...DEFAULT_PACKED_STEP_FAILURES, "cancelled"] });
  const rowsFor = (inventory) => [...inventory.requiredJobs, inventory.observedJob].map((name, n) => ({
    name, id: n + 1, run_id: RUN.id, run_attempt: RUN.attempt, head_sha: RUN.sha,
    status: "completed", conclusion: "success",
    steps: [
      ...goodSteps(inventory.checkoutStep),
      ...(inventory.requiredSteps[name] ?? []).flatMap(goodSteps),
      ...(name === "verify (ubuntu-latest)" ? [{ name: "cancelled auxiliary step", conclusion: "cancelled" }] : []),
    ],
  }));
  assert.equal(assessPackedCiRun(RUN, rowsFor(strict), [strict], { legacyCheckoutSteps: [] }).outcome, "failure");
  const baseline = createPackedInventoryFromProfile(input);
  assert.equal(assessPackedCiRun(RUN, rowsFor(baseline), [baseline], { legacyCheckoutSteps: [] }).outcome, "verified");
  assert.throws(() => packedInventoryProfile(strict), /step failures/);
});

test("the frozen v3 inventory still proves its exact historical steps", () => {
  const rows = packedRows(RUN, PACKED_INVENTORY_V3);
  const result = assessFullCiRun(RUN, rows);
  assert.equal(result.outcome, "verified");
  assert.equal(result.generation, "v3");
  assert.ok(PACKED_REQUIRED_STEPS_V3["verify (ubuntu-latest)"].includes("Check io-compression feature matrix (mise run check-io-compression)"));
  const linux = byName(rows, "verify (ubuntu-latest)");
  const missingV3Check = rows.map((job) => job === linux
    ? { ...job, steps: job.steps.filter((step) => step.name !== "Check io-compression feature matrix (mise run check-io-compression)") }
    : job);
  assert.equal(assessFullCiRun(RUN, missingV3Check).outcome, "failure");
});

test("packed generations cannot be mixed across attempts", () => {
  const first = packedRows(RUN, PACKED_INVENTORY_V3);
  const rerun = packedRows({ ...RUN, attempt: 2 }, PACKED_INVENTORY_V4);
  const mixed = assessFullCiRun({ ...RUN, attempt: 2 }, [...first, ...rerun]);
  assert.equal(mixed.outcome, "unverified");
  assert.deepEqual(mixed.reasons, ["conflicting Full CI checkout generations"]);
  assert.equal(mixed.generation, "v4");
});

test("the v4 inventory removes only Linux checks covered by same-lane Clippy", () => {
  const linuxVerify = PACKED_REQUIRED_STEPS["verify (ubuntu-latest)"];
  const windowsVerify = PACKED_REQUIRED_STEPS["verify (windows-latest)"];
  const linuxGpui = PACKED_REQUIRED_STEPS["ui-gpui-verify (ubuntu-latest)"];
  const windowsGpui = PACKED_REQUIRED_STEPS["ui-gpui-verify (windows-latest)"];
  const verifyChecks = [
    "Check io-compression feature matrix (mise run check-io-compression)",
    "Check io-structured feature matrix (mise run check-io-structured)",
    "Check observability feature matrix (mise run check-observability)",
  ];
  const without = (steps, removed) => steps.filter((step) => !removed.includes(step));
  assert.deepEqual(linuxVerify, without(PACKED_REQUIRED_STEPS_V3["verify (ubuntu-latest)"], verifyChecks));
  assert.deepEqual(linuxGpui, without(PACKED_REQUIRED_STEPS_V3["ui-gpui-verify (ubuntu-latest)"], [
    "Check GPUI feature (mise run check-ui-gpui)",
  ]));
  assert.deepEqual(windowsVerify, [
    ...PACKED_REQUIRED_STEPS_V3["verify (windows-latest)"],
    "Run dedicated c3/c5 fixture L1 lane (mise run test-l1-c3-c5-fixtures)",
  ]);
  assert.deepEqual(windowsGpui, PACKED_REQUIRED_STEPS_V3["ui-gpui-verify (windows-latest)"]);
  assert.deepEqual(PACKED_REQUIRED_STEPS["msrv-verify"], PACKED_REQUIRED_STEPS_V3["msrv-verify"]);
  assert.ok(linuxVerify.includes("Lint io-compression feature matrix (mise run lint-io-compression)"));
  assert.ok(linuxVerify.includes("Lint io-structured feature matrix (mise run lint-io-structured)"));
  assert.ok(linuxVerify.includes("Lint observability feature matrix (mise run lint-observability)"));
  assert.ok(linuxGpui.includes("Lint GPUI feature (mise run lint-ui-gpui)"));
});

test("packed CI has five exact required runners and records an independently observed Mac", () => {
  assert.deepEqual(PACKED_REQUIRED_JOBS, [
    "verify (ubuntu-latest)", "verify (windows-latest)", "ui-gpui-verify (ubuntu-latest)",
    "ui-gpui-verify (windows-latest)", "msrv-verify",
  ]);
  const options = { name: MACOS_OBSERVED_JOB, checkoutStep: CHECKOUT_STEP_V4 };
  const rows = packedRows();
  assert.equal(assessFullCiRun(RUN, rows).generation, "v4");
  const observer = byName(rows, MACOS_OBSERVED_JOB);
  assert.deepEqual(assessObservedLeg(rows, options), {
    name: MACOS_OBSERVED_JOB, conclusion: "success", reportedConclusion: "success", runAttempt: 1,
  });
  for (const variant of ["failure", "timed_out", "cancelled", "skipped", "abandoned"]) {
    Object.assign(observer, { conclusion: variant, steps: [] });
    const pass = assessFullCiRun(RUN, rows);
    assert.equal(pass.outcome, "verified", variant);
    assert.equal(pass.observedLeg.conclusion, variant);
    assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, rows).outcome,
      ["failure", "timed_out"].includes(variant) ? "verified" : "unverified", variant);
  }
  const noObserver = rows.filter(j => j !== observer);
  assert.equal(assessFullCiRun(RUN, noObserver).observedLeg.conclusion, "missing");
  assert.equal(assessFullCiRun(RUN, noObserver).outcome, "verified");
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, noObserver).outcome, "unverified");
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "cancelled" }, rows).outcome, "unverified");
});

test("an observed soft failure stays visible, but a green Mac needs its own proof", () => {
  const options = { name: MACOS_OBSERVED_JOB, checkoutStep: CHECKOUT_STEP_V4 };
  const rows = packedRows();
  const observer = byName(rows, MACOS_OBSERVED_JOB);
  observer.steps = [];
  assert.equal(assessObservedLeg(rows, options).conclusion, "unverified");
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, rows).outcome, "unverified");
  observer.steps = [...goodSteps(CHECKOUT_STEP_V4), { name: "macOS tests", conclusion: "failure" }];
  assert.deepEqual(assessObservedLeg(rows, options), {
    name: MACOS_OBSERVED_JOB, conclusion: "failure", reportedConclusion: "success", runAttempt: 1,
  });
  assert.equal(assessFullCiRun({ ...RUN, conclusion: "failure" }, rows).outcome, "unverified");
});

test("macOS cannot compensate for missing, skipped, false-green, stale or mixed required proof", async () => {
  const rows = packedRows();
  const windows = byName(rows, required);
  for (const conclusion of ["failure", "cancelled", "timed_out", "skipped"]) {
    assert.equal(assessFullCiRun(RUN, rows.map(j => j === windows ? { ...j, conclusion } : j)).outcome, "failure");
  }
  for (const conclusion of ["failure", "timed_out", "startup_failure"]) {
    assert.equal(assessFullCiRun(RUN, rows.map(j => j === windows
      ? { ...j, steps: [...j.steps, { name: "required test", conclusion }] } : j)).outcome, "failure");
  }
  const missing = assessFullCiRun(RUN, rows.filter(j => j !== windows));
  assert.deepEqual(missing.reasons, [required + ": required lane missing"]);
  assert.equal(assessFullCiRun(RUN, rows.map(j => j === windows ? { ...j, steps: [] } : j)).outcome, "failure");
  assert.notEqual(assessFullCiRun(RUN, rows.map(j => ({ ...j, steps: [] }))).outcome, "verified");
  assert.match(assessFullCiRun(RUN, [...rows, { ...windows, name: "unknown-job" }]).reasons.join(), /unexpected/);

  const run = { ...RUN, attempt: 2 };
  const exact = packedRows(run);
  const request = (prev) => async (path) => {
    if (path.endsWith("/100")) return apiRun(run);
    const jobs = path.includes("filter=all") ? [...prev, ...exact] : exact;
    return { total_count: jobs.length, jobs };
  };
  for (const old of [jobRows(RUN, true), jobRows()]) {
    const mixed = assessFullCiRun(run, await readFullCiAttempt(request(old), "test/repo", run));
    assert.equal(mixed.outcome, "unverified");
    assert.deepEqual(mixed.reasons, ["conflicting Full CI checkout generations"]);
  }
  assert.equal(assessFullCiRun(run, await readFullCiAttempt(request(rows), "test/repo", run)).outcome, "verified");
});

test("a stale observation cannot explain a later inconclusive red attempt", () => {
  const first = packedRows();
  byName(first, MACOS_OBSERVED_JOB).conclusion = "failure";
  const second = { ...RUN, attempt: 2, conclusion: "failure" };
  const onlyRequiredRerun = packedRows(second).filter(j => j.name !== MACOS_OBSERVED_JOB);
  const rows = [...first, ...onlyRequiredRerun];
  const red = assessFullCiRun(second, rows);
  assert.equal(red.outcome, "unverified");
  assert.equal(red.observedLeg.runAttempt, 1);
  assert.equal(assessFullCiRun({ ...second, conclusion: "success" }, rows).outcome, "verified");
});

test("packed verification never accepts skipped, missing or duplicated product checks", () => {
  const controls = [
    ["verify (ubuntu-latest)", /non-empty RT/],
    ["verify (ubuntu-latest)", /video-proc icc feature/],
    ["verify (ubuntu-latest)", /io-compression feature/],
    ["verify (ubuntu-latest)", /io-structured feature/],
    ["verify (windows-latest)", /Build\/link workspace/],
    ["verify (windows-latest)", /Run real-plugin/],
    ["verify (windows-latest)", /dedicated c3\/c5 fixture/],
    ["verify (windows-latest)", /observability feature/],
    ["ui-gpui-verify (ubuntu-latest)", /Run offscreen golden/],
    ["ui-gpui-verify (windows-latest)", /Driver parity/],
    ["msrv-verify", /Test IO crates on MSRV/],
  ];
  for (const [jobName, stepPattern] of controls) {
    const rows = packedRows();
    const job = byName(rows, jobName);
    const target = job.steps.find(s => stepPattern.test(s.name));
    assert.ok(target, String(stepPattern));
    const assessment = (steps) => assessFullCiRun(RUN, rows.map(j => j === job ? { ...job, steps } : j));
    assert.equal(assessment(job.steps.filter(s => s !== target)).outcome, "failure");
    assert.equal(assessment(job.steps.map(s => s === target ? { ...s, conclusion: "skipped" } : s)).outcome, "failure");
    assert.equal(assessment([...job.steps, target]).outcome, "failure");
  }
});
