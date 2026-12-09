// evidence.test.mjs — Issue #294 cross-consumer tuple evidence contract
// tests. Every branch of the status-derivation matrix is pinned so a
// wrong-pass, wrong-skip, or tuple-mismatch laundering cannot ship silently.
// All tests are offline and deterministic (pure functions + tmp files).

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

import {
  classifyRef,
  makeLaneRecord,
  deriveStatus,
  buildEvidence,
  buildCrossConsumerAggregate,
  markdownSummary,
  crossConsumerMarkdownSummary,
  verdictFromOutcome,
  ownerRoutingForCase,
  coverage,
  CONTRACT,
  SCHEMA_VERSION,
  AGGREGATE_SCHEMA_VERSION,
  LEVELS,
  ENVIRONMENT_KINDS,
  REQUIREMENTS,
} from "../evidence.mjs";

const SCRIPT = fileURLToPath(new URL("../evidence.mjs", import.meta.url));
const SHA_A = "a".repeat(40);
const SHA_B = "b".repeat(40);
const SHA_C = "c".repeat(40);

function baseEnv(overrides = {}) {
  return {
    RUVIFORM_REV: SHA_A,
    CONSUMER_NAME: "synvelis",
    CONSUMER_REPO: "scarecrow173/synvelis",
    REQUESTED_REF: "main",
    RESOLVED_SHA: SHA_B,
    EXPECTED_SHA: "",
    GATE: "run",
    ...overrides,
  };
}

const CASE = {
  caseId: "test-case",
  level: "OS-L1",
  environmentKind: "deterministic-backend",
  requirement: "Required",
};

const lane = (outcome, extra = {}) =>
  makeLaneRecord({ name: `lane-${outcome}`, outcome, ...CASE, ...extra });

// ---------------------------------------------------------------------------
// classify-ref
// ---------------------------------------------------------------------------

test("classify-ref: 40-hex is sha", () => {
  assert.equal(classifyRef(SHA_A), "sha");
  assert.equal(classifyRef("0123456789abcdef0123456789abcdef01234567"), "sha");
});

test("classify-ref: branch/tag names are ref", () => {
  for (const r of ["main", "feature/x", "v1.2.3", "release/2026-11", "a-b_c.d"]) {
    assert.equal(classifyRef(r), "ref", r);
  }
});

test("classify-ref: rejects invalid refs", () => {
  for (const bad of [
    "",
    "..",
    "../x",
    "/abs",
    "trail/",
    "tag.lock",
    "white space",
    "-starts-with-dash",
    "semi;colon",
    "a b",
  ]) {
    assert.equal(classifyRef(bad), "invalid", bad);
  }
  // A 39-hex string is not a sha but is still a legal branch-name shape.
  assert.equal(classifyRef(SHA_A.slice(0, 39)), "ref");
  // A 40-hex string with an uppercase char is not a sha (lowercase only).
  assert.equal(classifyRef("A" + SHA_A.slice(1)), "ref");
});

// ---------------------------------------------------------------------------
// lane record validation
// ---------------------------------------------------------------------------

test("lane record: requires name and a known outcome", () => {
  assert.throws(() => makeLaneRecord({ name: "", outcome: "pass", ...CASE }), /name/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "green", ...CASE }), /outcome/);
  const rec = makeLaneRecord({ name: "x", outcome: "unsupported", reason: "real-window host", ...CASE });
  assert.equal(rec.outcome, "unsupported");
  assert.equal(rec.reason, "real-window host");
  assert.equal(rec.command, "-");
});

// ---------------------------------------------------------------------------
// Case schema v2 (Issue #294 first slice — #627 contract §2)
// ---------------------------------------------------------------------------

test("schema v2: SCHEMA_VERSION=2 and CONTRACT is consumer-verify-tuple/v2 (Issue #720)", () => {
  assert.equal(SCHEMA_VERSION, 2);
  assert.equal(CONTRACT, "consumer-verify-tuple/v2");
});

test("case schema: required fields land as snake_case record keys", () => {
  const rec = makeLaneRecord({
    name: "x",
    outcome: "pass",
    caseId: "al-check",
    level: "GUI-L2",
    environmentKind: "real-window",
    requirement: "Deferred",
  });
  assert.equal(rec.case_id, "al-check");
  assert.equal(rec.level, "GUI-L2");
  assert.equal(rec.environment_kind, "real-window");
  assert.equal(rec.requirement, "Deferred");
  assert.equal(rec.outcome, "pass");
});

test("case schema: missing required case fields fail closed", () => {
  for (const [field, pattern] of [
    ["caseId", /case-id/],
    ["level", /level/],
    ["environmentKind", /environment-kind/],
    ["requirement", /requirement/],
  ]) {
    const input = { name: "x", outcome: "pass", ...CASE };
    delete input[field];
    assert.throws(() => makeLaneRecord(input), pattern, field);
  }
});

test("case schema: closed vocabularies reject unknown values", () => {
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, level: "L9" }), /level/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, environmentKind: "vm" }), /environment-kind/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, requirement: "optional" }), /requirement/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, requirement: "NotRequired" }), /requirement/);
  // exported vocabularies match the #627 contract exactly
  assert.deepEqual(LEVELS, ["OS-L1", "GUI-L2", "EXT-L3"]);
  assert.deepEqual(ENVIRONMENT_KINDS, [
    "deterministic-backend",
    "virtual-os-endpoint",
    "test-plugin",
    "real-window",
    "physical-device",
  ]);
  assert.deepEqual(REQUIREMENTS, ["Required", "Deferred", "NotApplicable"]);
});

test("case schema: requirement is orthogonal to outcome", () => {
  // Deferred + pass and NotApplicable + fail are legal combinations —
  // requirement never launders or blocks the result axis.
  for (const [requirement, outcome] of [
    ["Required", "pass"],
    ["Deferred", "pass"],
    ["NotApplicable", "fail"],
    ["NotApplicable", "not_run"],
  ]) {
    const rec = makeLaneRecord({ name: "x", outcome, ...CASE, requirement });
    assert.equal(rec.requirement, requirement);
    assert.equal(rec.outcome, outcome);
  }
});

test("case schema: optional fields are string-or-null and snake_cased", () => {
  const rec = makeLaneRecord({
    name: "x",
    outcome: "pass",
    ...CASE,
    oracle: "independent-snapshot",
    fixtureVersion: "fx-2026-11",
    expected: "exp",
    observed: "obs",
    device: "dev",
    endpoint: "ep",
    plugin: "pl",
    abi: "abi",
    sdk: "sdk",
    arch: "x86_64",
    osVer: "Windows-11",
  });
  assert.equal(rec.oracle, "independent-snapshot");
  assert.equal(rec.fixture_version, "fx-2026-11");
  assert.equal(rec.expected, "exp");
  assert.equal(rec.observed, "obs");
  assert.equal(rec.device, "dev");
  assert.equal(rec.endpoint, "ep");
  assert.equal(rec.plugin, "pl");
  assert.equal(rec.abi, "abi");
  assert.equal(rec.sdk, "sdk");
  assert.equal(rec.arch, "x86_64");
  assert.equal(rec.os_ver, "Windows-11");
  // omitted optionals serialize as null, never undefined
  const bare = makeLaneRecord({ name: "x", outcome: "pass", ...CASE });
  assert.equal(bare.oracle, null);
  assert.equal(bare.resolved_ruviform_sha, null);
});

test("case schema: optional fields reject non-string values", () => {
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, oracle: 42 }), /oracle/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, device: {} }), /device/);
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, arch: true }), /arch/);
});

test("case schema: resolved_ruviform_sha must be a 40-hex SHA or null", () => {
  const ok = makeLaneRecord({ name: "x", outcome: "pass", ...CASE, resolvedRuviformSha: SHA_A });
  assert.equal(ok.resolved_ruviform_sha, SHA_A);
  const empty = makeLaneRecord({ name: "x", outcome: "pass", ...CASE, resolvedRuviformSha: "" });
  assert.equal(empty.resolved_ruviform_sha, null);
  for (const bad of ["abc", SHA_A.toUpperCase(), "g".repeat(40), "main"]) {
    assert.throws(
      () => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, resolvedRuviformSha: bad }),
      /resolved-ruviform-sha/,
      bad,
    );
  }
});

test("case schema: unknown lane options are rejected", () => {
  assert.throws(() => makeLaneRecord({ name: "x", outcome: "pass", ...CASE, bogusField: "x" }), /unknown option/);
});

// ---------------------------------------------------------------------------
// status derivation matrix
// ---------------------------------------------------------------------------

test("status: gate=blocked -> fail (preflight_failed)", () => {
  const r = deriveStatus({ gate: "blocked", lanes: [], shaMatch: null });
  assert.equal(r.status, "fail");
  assert.equal(r.statusReason, "preflight_failed");
});

test("status: gate=not_run -> not_run even if lanes exist", () => {
  const r = deriveStatus({ gate: "not_run", gateReason: "no_access_path", lanes: [lane("pass")], shaMatch: null });
  assert.equal(r.status, "not_run");
  assert.equal(r.statusReason, "no_access_path");
});

test("status: shaMatch=false -> fail tuple_mismatch before lane evaluation", () => {
  const r = deriveStatus({ gate: "run", lanes: [lane("pass"), lane("pass")], shaMatch: false });
  assert.equal(r.status, "fail");
  assert.equal(r.statusReason, "tuple_mismatch");
});

test("status: any lane fail -> fail", () => {
  const r = deriveStatus({ gate: "run", lanes: [lane("pass"), lane("fail", { name: "test-ci" })], shaMatch: null });
  assert.equal(r.status, "fail");
  assert.match(r.statusReason, /test-ci/);
});

test("status: all pass -> pass", () => {
  const r = deriveStatus({ gate: "run", lanes: [lane("pass"), lane("pass")], shaMatch: true });
  assert.equal(r.status, "pass");
});

test("status: pass + unsupported/not_run/skipped lanes -> pass with coverage", () => {
  const lanes = [lane("pass"), lane("unsupported"), lane("not_run"), lane("skipped")];
  const r = deriveStatus({ gate: "run", lanes, shaMatch: null });
  assert.equal(r.status, "pass");
  const c = coverage(lanes);
  assert.deepEqual(c, { pass: 1, fail: 0, notRun: 1, unsupported: 1, skipped: 1 });
});

test("status: only unsupported lanes -> unsupported (neither pass nor fail)", () => {
  const r = deriveStatus({ gate: "run", lanes: [lane("unsupported"), lane("unsupported")], shaMatch: null });
  assert.equal(r.status, "unsupported");
});

test("status: empty / only not_run / only skipped -> not_run", () => {
  for (const lanes of [[], [lane("not_run")], [lane("skipped")], [lane("not_run"), lane("skipped")]]) {
    const r = deriveStatus({ gate: "run", lanes, shaMatch: null });
    assert.equal(r.status, "not_run", JSON.stringify(lanes));
  }
});

test("status: skipped can never launder to pass without a pass lane", () => {
  const r = deriveStatus({ gate: "run", lanes: [lane("skipped"), lane("unsupported")], shaMatch: null });
  assert.equal(r.status, "unsupported");
});

// ---------------------------------------------------------------------------
// buildEvidence: tuple + schema + fail-closed validation
// ---------------------------------------------------------------------------

test("evidence: requires 40-hex ruviform rev and consumer identity", () => {
  assert.throws(() => buildEvidence({ env: baseEnv({ RUVIFORM_REV: "abc" }), lanes: [], now: "t" }), /40-hex/);
  assert.throws(() => buildEvidence({ env: baseEnv({ CONSUMER_NAME: "" }), lanes: [], now: "t" }), /required/);
  assert.throws(() => buildEvidence({ env: baseEnv({ RESOLVED_SHA: "zzz" }), lanes: [], now: "t" }), /40-hex/);
  assert.throws(() => buildEvidence({ env: baseEnv({ EXPECTED_SHA: "123" }), lanes: [], now: "t" }), /40-hex/);
});

test("evidence: blocked/not_run paths tolerate an invalid candidate rev (evidence of what was attempted)", () => {
  const ev = buildEvidence({
    env: baseEnv({ GATE: "blocked", RUVIFORM_REV: "not-a-sha", RESOLVED_SHA: "" }),
    lanes: [],
    now: "t",
  });
  assert.equal(ev.candidate.ruviformRev, "not-a-sha");
  assert.equal(ev.status, "fail");
  const ev2 = buildEvidence({
    env: baseEnv({ GATE: "not_run", RUVIFORM_REV: "bogus", RESOLVED_SHA: "" }),
    lanes: [],
    now: "t",
  });
  assert.equal(ev2.status, "not_run");
});

test("evidence: shaMatch tri-state (null when no expected sha)", () => {
  const ev1 = buildEvidence({ env: baseEnv(), lanes: [lane("pass")], now: "2026-11-07T00:00:00Z" });
  assert.equal(ev1.consumer.shaMatch, null);
  const ev2 = buildEvidence({ env: baseEnv({ EXPECTED_SHA: SHA_B }), lanes: [lane("pass")], now: "t" });
  assert.equal(ev2.consumer.shaMatch, true);
  const ev3 = buildEvidence({ env: baseEnv({ EXPECTED_SHA: SHA_C }), lanes: [lane("pass")], now: "t" });
  assert.equal(ev3.consumer.shaMatch, false);
  assert.equal(ev3.status, "fail");
  assert.equal(ev3.statusReason, "tuple_mismatch");
});

test("evidence: resolved sha missing while expected provided -> fail-closed mismatch", () => {
  const ev = buildEvidence({ env: baseEnv({ EXPECTED_SHA: SHA_B, RESOLVED_SHA: "" }), lanes: [], now: "t" });
  assert.equal(ev.consumer.resolvedSha, null);
  assert.equal(ev.consumer.shaMatch, false);
  assert.equal(ev.status, "fail");
});

test("evidence: schema shape and contract identifier", () => {
  const ev = buildEvidence({
    env: baseEnv({
      GITHUB_RUN_ID: "123",
      GITHUB_RUN_ATTEMPT: "2",
      GITHUB_REPOSITORY: "scarecrow173/ruviform",
      GITHUB_SERVER_URL: "https://github.com",
      GITHUB_EVENT_NAME: "workflow_dispatch",
      ACCESS_MODE: "anonymous",
    }),
    lanes: [lane("pass"), lane("unsupported", { name: "webview", reason: "real-window" })],
    now: "2026-11-07T00:00:00Z",
  });
  assert.equal(ev.schemaVersion, SCHEMA_VERSION);
  assert.equal(ev.kind, "consumer-verify-evidence");
  assert.equal(ev.contract, CONTRACT);
  assert.equal(ev.tuple.ruviformRev, SHA_A);
  assert.equal(ev.tuple.consumerResolvedSha, SHA_B);
  assert.equal(ev.tuple.contract, CONTRACT);
  assert.equal(ev.run.runUrl, "https://github.com/scarecrow173/ruviform/actions/runs/123");
  assert.equal(ev.status, "pass");
  assert.deepEqual(ev.coverage, { pass: 1, fail: 0, notRun: 0, unsupported: 1, skipped: 0 });
  assert.equal(ev.generatedAt, "2026-11-07T00:00:00Z");
});

test("evidence: secret-shaped env values are not copied into output", () => {
  const env = baseEnv({
    CROSS_REPO_DEPLOY_KEY: "-----BEGIN OPENSSH " + "PRIVATE KEY-----xyz",
    GITHUB_TOKEN: "ghp_secret",
    ACCESS_MODE: "deploy_key",
  });
  const ev = buildEvidence({ env, lanes: [lane("pass")], now: "t" });
  const raw = JSON.stringify(ev);
  assert.ok(!raw.includes("PRIVATE KEY"));
  assert.ok(!raw.includes("ghp_secret"));
});

// ---------------------------------------------------------------------------
// cross-consumer aggregate (Issue #281 / OBS-06)
// ---------------------------------------------------------------------------

function crossConsumerFixture() {
  const runEnv = {
    GITHUB_RUN_ID: "12345",
    GITHUB_RUN_ATTEMPT: "1",
    GITHUB_REPOSITORY: "scarecrow173/ruviform",
    GITHUB_SERVER_URL: "https://github.com",
    GITHUB_EVENT_NAME: "workflow_dispatch",
  };
  const audiolens = buildEvidence({
    env: baseEnv({
      ...runEnv,
      CONSUMER_NAME: "audiolens",
      CONSUMER_REPO: "scarecrow173/audio-lens",
      RESOLVED_SHA: SHA_B,
      EXPECTED_SHA: SHA_B,
    }),
    lanes: [
      lane("pass", {
        caseId: "audiolens-obs-logging-oracle",
        oracle: "observability",
        fixtureVersion: null,
        resolvedRuviformSha: SHA_A,
        os: "ubuntu-latest",
        arch: "x86_64",
        osVer: "Ubuntu 24.04",
      }),
      lane("unsupported", {
        caseId: "audiolens-gui-real-window",
        level: "GUI-L2",
        environmentKind: "real-window",
        reason: "ubuntu headless capability absent",
      }),
    ],
    now: "2026-12-09T00:00:00Z",
  });
  const synvelis = buildEvidence({
    env: baseEnv({
      ...runEnv,
      CONSUMER_NAME: "synvelis",
      CONSUMER_REPO: "scarecrow173/synvelis",
      RESOLVED_SHA: SHA_C,
      EXPECTED_SHA: SHA_C,
    }),
    lanes: [
      lane("pass", {
        caseId: "synvelis-obs-noninterference-oracle",
        oracle: "obs_noninterference",
        fixtureVersion: "ruviform-audio-test-0.1.0@" + SHA_A,
        resolvedRuviformSha: SHA_A,
        os: "ubuntu-latest",
        arch: "x86_64",
        osVer: "Ubuntu 24.04",
      }),
      lane("not_run", {
        caseId: "synvelis-gui-consumer-side",
        reason: "consumer fixture missing",
      }),
    ],
    now: "2026-12-09T00:00:01Z",
  });
  return { audiolens, synvelis };
}

test("aggregate verdict: outcome vocabulary maps without laundering skipped rows", () => {
  assert.equal(verdictFromOutcome("pass"), "Pass");
  assert.equal(verdictFromOutcome("fail"), "Fail");
  assert.equal(verdictFromOutcome("not_run"), "NotRun");
  assert.equal(verdictFromOutcome("skipped"), "NotRun");
  assert.equal(verdictFromOutcome("unsupported"), "Unsupported");
  assert.throws(() => verdictFromOutcome("green"), /outcome/);
});

test("aggregate owner routing: closed #294/#219 are historical, not current tuple owners", () => {
  const obs = ownerRoutingForCase("audiolens", "audiolens-obs-logging-oracle");
  assert.equal(obs.owner, "scarecrow173/audio-lens#127");
  assert.equal(obs.ownerType, "issue");
  const infra = ownerRoutingForCase("synvelis", "synvelis-manifest-pin");
  assert.equal(infra.ownerType, "mechanism");
  assert.match(infra.owner, /consumer-verify\.yml/);
  assert.match(infra.reverification, /re-dispatch/);
  const realWindow = ownerRoutingForCase("synvelis", "synvelis-gui-real-window");
  assert.deepEqual(realWindow.additionalOwners, ["scarecrow173/ruviform#631"]);
  const nativeDock = ownerRoutingForCase("synvelis", "synvelis-plugin-native-dock");
  assert.deepEqual(nativeDock.additionalOwners, ["scarecrow173/ruviform#630"]);
});

test("aggregate evidence: candidate tuple, fixture, OS/arch, case verdicts stay consumer-separated", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const agg = buildCrossConsumerAggregate({ audiolens, synvelis, now: "2026-12-09T00:00:02Z" });
  assert.equal(agg.schemaVersion, AGGREGATE_SCHEMA_VERSION);
  assert.equal(agg.kind, "consumer-verify-cross-consumer-aggregate");
  assert.equal(agg.contract, CONTRACT);
  assert.equal(agg.tuple.ruviformRev, SHA_A);
  assert.equal(agg.tuple.complete, true);
  assert.equal(agg.tuple.consumers.audiolens.resolvedSha, SHA_B);
  assert.equal(agg.tuple.consumers.synvelis.resolvedSha, SHA_C);
  assert.deepEqual(agg.caseVerdicts.audiolens, { Pass: 1, Fail: 0, NotRun: 0, Unsupported: 1 });
  assert.deepEqual(agg.caseVerdicts.synvelis, { Pass: 1, Fail: 0, NotRun: 1, Unsupported: 0 });
  assert.equal(agg.cases.length, 4);

  const alObs = agg.cases.find((c) => c.key.case_id === "audiolens-obs-logging-oracle");
  assert.equal(alObs.key.candidate_tuple.ruviform_rev, SHA_A);
  assert.equal(alObs.key.candidate_tuple.consumer_resolved_sha, SHA_B);
  assert.equal(alObs.key.fixture_version, null);
  assert.equal(alObs.key.os, "ubuntu-latest");
  assert.equal(alObs.key.arch, "x86_64");
  assert.equal(alObs.key.os_ver, "Ubuntu 24.04");
  assert.equal(alObs.verdict, "Pass");
  assert.equal(alObs.owner_routing.owner, "scarecrow173/audio-lens#127");

  const svObs = agg.cases.find((c) => c.key.case_id === "synvelis-obs-noninterference-oracle");
  assert.equal(svObs.key.fixture_version, "ruviform-audio-test-0.1.0@" + SHA_A);
  assert.equal(svObs.owner_routing.owner, "scarecrow173/synvelis#28");
  assert.equal(svObs.run.runUrl, "https://github.com/scarecrow173/ruviform/actions/runs/12345");

  assert.deepEqual(
    agg.ownerRouting.historicalOwners.map((o) => o.ref),
    ["scarecrow173/ruviform#294", "scarecrow173/ruviform#219"],
  );
  assert.match(agg.ownerRouting.current.tupleMechanism, /consumer-verify\.yml/);
  assert.match(agg.ownerRouting.current.schedulingMechanism, /daily-ci\.yml/);
});

test("aggregate evidence: rejects mixed runs, mixed candidates, and duplicate case ids", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const wrongCandidate = structuredClone(synvelis);
  wrongCandidate.tuple.ruviformRev = SHA_C;
  assert.throws(
    () => buildCrossConsumerAggregate({ audiolens, synvelis: wrongCandidate, now: "t" }),
    /same ruviform candidate/,
  );
  const wrongRun = structuredClone(synvelis);
  wrongRun.run.runId = "99999";
  assert.throws(
    () => buildCrossConsumerAggregate({ audiolens, synvelis: wrongRun, now: "t" }),
    /same workflow run/,
  );
  const wrongContract = structuredClone(synvelis);
  wrongContract.contract = "consumer-verify-tuple/v1";
  assert.throws(
    () => buildCrossConsumerAggregate({ audiolens, synvelis: wrongContract, now: "t" }),
    /contract/,
  );
  const duplicate = structuredClone(synvelis);
  duplicate.lanes.push(duplicate.lanes[0]);
  assert.throws(
    () => buildCrossConsumerAggregate({ audiolens, synvelis: duplicate, now: "t" }),
    /duplicate case_id/,
  );
});

test("aggregate evidence: multi extra task input passes with distinct stable case ids", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const multiTask = structuredClone(synvelis);
  multiTask.lanes = [
    lane("pass", {
      caseId: "synvelis-extra-task-test-core",
      name: "extra: mise run test-core",
      command: "mise run test-core",
    }),
    lane("fail", {
      caseId: "synvelis-extra-task-smoke_ui",
      name: "extra: mise run smoke_ui",
      command: "mise run smoke_ui",
      reason: "exit code 1",
    }),
  ];
  const agg = buildCrossConsumerAggregate({ audiolens, synvelis: multiTask, now: "t" });
  const extraRows = agg.cases.filter((row) => row.key.case_id.startsWith("synvelis-extra-task-"));
  assert.deepEqual(
    extraRows.map((row) => row.key.case_id),
    ["synvelis-extra-task-test-core", "synvelis-extra-task-smoke_ui"],
  );
  assert.deepEqual(extraRows.map((row) => row.verdict), ["Pass", "Fail"]);
  assert.equal(agg.caseVerdicts.synvelis.Pass, 1);
  assert.equal(agg.caseVerdicts.synvelis.Fail, 1);
});

test("aggregate evidence: repeated extra task case id remains a true duplicate", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const repeatedTask = structuredClone(synvelis);
  repeatedTask.lanes = [
    lane("pass", {
      caseId: "synvelis-extra-task-test-core",
      name: "extra: mise run test-core",
      command: "mise run test-core",
    }),
    lane("pass", {
      caseId: "synvelis-extra-task-test-core",
      name: "extra: mise run test-core",
      command: "mise run test-core",
    }),
  ];
  assert.throws(
    () => buildCrossConsumerAggregate({ audiolens, synvelis: repeatedTask, now: "t" }),
    /duplicate case_id synvelis-extra-task-test-core/,
  );
});

test("aggregate evidence: missing fixture/os metadata stays explicit null and incomplete tuple stays visible", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const incomplete = structuredClone(synvelis);
  incomplete.consumer.resolvedSha = null;
  incomplete.consumer.shaMatch = false;
  incomplete.tuple.consumerResolvedSha = null;
  const agg = buildCrossConsumerAggregate({ audiolens, synvelis: incomplete, now: "t" });
  assert.equal(agg.tuple.complete, false);
  assert.equal(agg.tuple.consumers.synvelis.resolvedSha, null);
  const gui = agg.cases.find((c) => c.key.case_id === "synvelis-gui-consumer-side");
  assert.equal(gui.key.fixture_version, null);
  assert.equal(gui.key.arch, null);
  assert.equal(gui.verdict, "NotRun");
});

test("aggregate markdown: counts are per consumer and status=pass is not called a case Pass", () => {
  const { audiolens, synvelis } = crossConsumerFixture();
  const agg = buildCrossConsumerAggregate({ audiolens, synvelis, now: "t" });
  const md = crossConsumerMarkdownSummary(agg);
  assert.match(md, /Cross-consumer case verdict aggregate/);
  assert.match(md, /\| audiolens \| 1 \| 0 \| 0 \| 1 \|/);
  assert.match(md, /\| synvelis \| 1 \| 0 \| 1 \| 0 \|/);
  assert.match(md, /workflow status は job 集約値であり case verdict ではない/);
  assert.match(md, /synvelis-gui-consumer-side/);
});

// ---------------------------------------------------------------------------
// markdown summary
// ---------------------------------------------------------------------------

test("summary: tuple table + lane table + mismatch marker", () => {
  const ev = buildEvidence({
    env: baseEnv({ EXPECTED_SHA: SHA_C }),
    lanes: [lane("fail", { name: "tuple-guard", reason: "tuple_mismatch: expected c..., resolved b..." })],
    now: "t",
  });
  const md = markdownSummary(ev);
  assert.match(md, /## Synvelis — ruviform a{40}/);
  assert.match(md, /\| expected sha \| c{40} \|/);
  assert.match(md, /\| sha match \| \*\*MISMATCH\*\* \|/);
  assert.match(md, /tuple-guard/);
  assert.match(md, /\| lane \| OS \| feature \| ruviform revision \| 結果 \|/);
});

test("summary: empty lanes emits status row, not an empty table", () => {
  const ev = buildEvidence({ env: baseEnv({ GATE: "not_run", GATE_REASON: "no access path", RESOLVED_SHA: "" }), lanes: [], now: "t" });
  const md = markdownSummary(ev);
  assert.equal(ev.status, "not_run");
  assert.match(md, /not_run \(no access path\)/);
});

// ---------------------------------------------------------------------------
// CLI end-to-end (lane append + finalize + status-out)
// ---------------------------------------------------------------------------

test("cli: lane appends JSONL and finalize emits JSON/summary/status", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-evidence-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    const out = join(dir, "evidence.json");
    const summary = join(dir, "summary.md");
    const statusOut = join(dir, "status.txt");
    execFileSync(process.execPath, [
      SCRIPT, "lane", "--file", lanesFile, "--name", "mise run check",
      "--command", "mise run check", "--os", "ubuntu-latest", "--outcome", "pass",
      "--case-id", "synvelis-check", "--level", "OS-L1",
      "--environment-kind", "deterministic-backend", "--requirement", "Required",
      "--resolved-ruviform-sha", SHA_A, "--oracle", "fixture-diff",
    ]);
    execFileSync(process.execPath, [
      SCRIPT, "lane", "--file", lanesFile, "--name", "webview lanes",
      "--outcome", "unsupported", "--reason", "real-window host",
      "--case-id", "synvelis-gui-real-window", "--level", "GUI-L2",
      "--environment-kind", "real-window", "--requirement", "Required",
    ]);
    execFileSync(process.execPath, [
      SCRIPT, "finalize", "--file", lanesFile, "--out", out,
      "--summary", summary, "--status-out", statusOut,
    ], {
      env: {
        ...process.env,
        ...baseEnv({ ACCESS_MODE: "anonymous" }),
      },
    });
    const ev = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(ev.status, "pass");
    assert.equal(ev.schemaVersion, 2);
    assert.equal(ev.contract, "consumer-verify-tuple/v2");
    assert.equal(ev.lanes.length, 2);
    assert.equal(ev.lanes[0].case_id, "synvelis-check");
    assert.equal(ev.lanes[0].level, "OS-L1");
    assert.equal(ev.lanes[0].environment_kind, "deterministic-backend");
    assert.equal(ev.lanes[0].requirement, "Required");
    assert.equal(ev.lanes[0].resolved_ruviform_sha, SHA_A);
    assert.equal(ev.lanes[0].oracle, "fixture-diff");
    assert.equal(ev.lanes[1].level, "GUI-L2");
    assert.equal(ev.lanes[1].environment_kind, "real-window");
    assert.equal(readFileSync(statusOut, "utf8").trim(), "status=pass");
    const md = readFileSync(summary, "utf8");
    assert.match(md, /mise run check/);
    assert.match(md, /unsupported \(real-window host\)/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: aggregate reads both consumer artifacts and emits JSON plus summary", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-aggregate-"));
  try {
    const { audiolens, synvelis } = crossConsumerFixture();
    const alFile = join(dir, "consumer-evidence-audiolens.json");
    const svFile = join(dir, "consumer-evidence-synvelis.json");
    const out = join(dir, "consumer-evidence-cross-consumer-aggregate.json");
    const summary = join(dir, "summary.md");
    writeFileSync(alFile, JSON.stringify(audiolens));
    writeFileSync(svFile, JSON.stringify(synvelis));
    execFileSync(process.execPath, [
      SCRIPT, "aggregate",
      "--audiolens", alFile,
      "--synvelis", svFile,
      "--out", out,
      "--summary", summary,
    ]);
    const agg = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(agg.kind, "consumer-verify-cross-consumer-aggregate");
    assert.equal(agg.cases.length, 4);
    assert.equal(agg.caseVerdicts.audiolens.Pass, 1);
    assert.equal(agg.caseVerdicts.synvelis.NotRun, 1);
    const md = readFileSync(summary, "utf8");
    assert.match(md, /Cross-consumer case verdict aggregate/);
    assert.match(md, /scarecrow173\/ruviform#294/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: aggregate fails closed on forged or mixed input artifacts", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-aggregate-"));
  try {
    const { audiolens, synvelis } = crossConsumerFixture();
    const alFile = join(dir, "al.json");
    const svFile = join(dir, "sv.json");
    writeFileSync(alFile, JSON.stringify(audiolens));
    const forged = structuredClone(synvelis);
    forged.lanes[0].outcome = "green";
    writeFileSync(svFile, JSON.stringify(forged));
    assert.throws(() =>
      execFileSync(process.execPath, [
        SCRIPT, "aggregate", "--audiolens", alFile, "--synvelis", svFile, "--out", join(dir, "out.json"),
      ]),
      /lane record schema|outcome/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: OBS emitter artifact positive control reaches evidence and aggregate without verdict promotion", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-obs-ingest-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    const artifact = fileURLToPath(new URL("./fixtures/obs-case-results-positive.jsonl", import.meta.url));
    const svOut = join(dir, "consumer-evidence-synvelis.json");
    const alOut = join(dir, "consumer-evidence-audiolens.json");
    const aggregateOut = join(dir, "aggregate.json");
    execFileSync(process.execPath, [
      SCRIPT, "lane", "--file", lanesFile, "--name", "mise run test synvelis-app --test obs_noninterference",
      "--command", "mise run test synvelis-app --test obs_noninterference", "--outcome", "pass",
      "--case-id", "synvelis-obs-noninterference-oracle", "--level", "OS-L1",
      "--environment-kind", "deterministic-backend", "--requirement", "Required",
      "--oracle", "obs_noninterference", "--resolved-ruviform-sha", SHA_A,
      "--os", "ubuntu-latest", "--arch", "x86_64", "--os-ver", "Ubuntu 24.04",
    ]);
    const env = baseEnv({
      RESOLVED_SHA: SHA_C,
      EXPECTED_SHA: SHA_C,
      GITHUB_RUN_ID: "12345",
      GITHUB_RUN_ATTEMPT: "1",
    });
    execFileSync(process.execPath, [
      SCRIPT, "finalize", "--file", lanesFile, "--out", svOut,
      "--obs-cases", `synvelis-obs-noninterference-oracle=${artifact}`,
    ], { env: { ...process.env, ...env } });
    const sv = JSON.parse(readFileSync(svOut, "utf8"));
    assert.equal(sv.status, "pass");
    assert.equal(sv.lanes[0].outcome, "pass");
    assert.equal(sv.lanes[0].expected, null);
    assert.equal(sv.lanes[0].observed, null);
    assert.equal(sv.lanes[0].fixture_version, null);
    assert.equal(sv.lanes[0].case_results.length, 2);
    assert.deepEqual(sv.lanes[0].case_results[0], {
      case_id: "pcm-media-bytes-equal",
      oracle: "obs_noninterference",
      fixture_version: "ruviform-audio-test-0.1.0@" + SHA_A,
      expected: { equal_to_logging_off: true, bytes_sha256: "aa11" },
      observed: { "scoped-on": true, "degraded-file-sink": true, bytes_sha256: "aa11" },
      emitter_result: "pass",
    });

    const { audiolens } = crossConsumerFixture();
    writeFileSync(alOut, JSON.stringify(audiolens));
    execFileSync(process.execPath, [
      SCRIPT, "aggregate", "--audiolens", alOut, "--synvelis", svOut, "--out", aggregateOut,
    ]);
    const agg = JSON.parse(readFileSync(aggregateOut, "utf8"));
    assert.equal(agg.obsCases.length, 2);
    const pcm = agg.obsCases.find((c) => c.key.case_id === "pcm-media-bytes-equal");
    assert.equal(pcm.key.consumer, "synvelis");
    assert.equal(pcm.key.lane_case_id, "synvelis-obs-noninterference-oracle");
    assert.equal(pcm.key.fixture_version, "ruviform-audio-test-0.1.0@" + SHA_A);
    assert.deepEqual(pcm.expected, { equal_to_logging_off: true, bytes_sha256: "aa11" });
    assert.deepEqual(pcm.observed, { "scoped-on": true, "degraded-file-sink": true, bytes_sha256: "aa11" });
    assert.equal(pcm.run.runId, "12345");
    assert.equal(pcm.run.runAttempt, "1");
    // Per-case rows are evidence, not acceptance verdicts: lane counts remain unchanged.
    assert.equal(agg.caseVerdicts.synvelis.Pass, 1);
    assert.equal(agg.caseVerdicts.synvelis.Fail, 0);
    assert.equal(agg.cases.filter((c) => c.key.consumer === "synvelis").length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: OBS emitter artifact absent leaves values null instead of inferring from lane outcome", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-obs-ingest-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    const out = join(dir, "evidence.json");
    writeFileSync(lanesFile, JSON.stringify(makeLaneRecord({
      name: "obs lane",
      outcome: "pass",
      caseId: "synvelis-obs-logging-oracle",
      level: "OS-L1",
      environmentKind: "deterministic-backend",
      requirement: "Required",
      oracle: "logging",
    })) + "\n");
    execFileSync(process.execPath, [
      SCRIPT, "finalize", "--file", lanesFile, "--out", out,
      "--obs-cases", `synvelis-obs-logging-oracle=${join(dir, "missing.jsonl")}`,
    ], { env: { ...process.env, ...baseEnv() } });
    const ev = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(ev.lanes[0].outcome, "pass");
    assert.equal(ev.lanes[0].expected, null);
    assert.equal(ev.lanes[0].observed, null);
    assert.equal(ev.lanes[0].fixture_version, null);
    assert.equal(ev.lanes[0].case_results, undefined);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: OBS emitter malformed or identity-mismatched artifact fails closed", () => {
  const positive = readFileSync(fileURLToPath(new URL("./fixtures/obs-case-results-positive.jsonl", import.meta.url)), "utf8")
    .trim().split("\n").map((line) => JSON.parse(line));
  const variants = [
    ["malformed emitter output", "not-json\n", /not valid JSON/],
    ["tuple identity mismatch", (rows) => { rows[0].tuple.ruviformRev = SHA_B; }, /tuple identity/],
    ["run identity mismatch", (rows) => { rows[0].run.runId = "99999"; }, /run\/attempt identity/],
    ["case identity mismatch", (rows) => { rows[0].lane_case_id = "synvelis-obs-logging-oracle"; }, /lane case identity/],
    ["consumer identity mismatch", (rows) => { rows[0].consumer = "audiolens"; }, /consumer identity/],
    ["schema incompatibility", (rows) => { rows[0].schemaVersion = 2; }, /schemaVersion/],
    ["duplicate case identity", (rows) => { rows[1].case_id = rows[0].case_id; }, /duplicate case_id/],
    ["unknown emitter field", (rows) => { rows[0].extra = true; }, /unexpected field/],
    ["unknown run metadata field", (rows) => { rows[0].run.extra = true; }, /unexpected run field/],
    ["missing expected value", (rows) => { delete rows[0].expected; }, /missing expected/],
  ];
  for (const [label, variant, pattern] of variants) {
    const dir = mkdtempSync(join(tmpdir(), "cv-obs-ingest-"));
    try {
      const artifact = join(dir, "cases.jsonl");
      const text = typeof variant === "string"
        ? variant
        : (() => {
            const rows = structuredClone(positive);
            variant(rows);
            return rows.map((row) => JSON.stringify(row)).join("\n") + "\n";
          })();
      writeFileSync(artifact, text);
      const lanesFile = join(dir, "lanes.jsonl");
      writeFileSync(lanesFile, JSON.stringify(makeLaneRecord({
        name: "obs lane",
        outcome: "pass",
        caseId: "synvelis-obs-noninterference-oracle",
        level: "OS-L1",
        environmentKind: "deterministic-backend",
        requirement: "Required",
        oracle: "obs_noninterference",
      })) + "\n");
      assert.throws(() =>
        execFileSync(process.execPath, [
          SCRIPT, "finalize", "--file", lanesFile, "--out", join(dir, "evidence.json"),
          "--obs-cases", `synvelis-obs-noninterference-oracle=${artifact}`,
        ], {
          env: {
            ...process.env,
            ...baseEnv({
              RESOLVED_SHA: SHA_C,
              EXPECTED_SHA: SHA_C,
              GITHUB_RUN_ID: "12345",
              GITHUB_RUN_ATTEMPT: "1",
            }),
          },
        }),
        (error) => {
          assert.match(String(error.stderr ?? ""), pattern, label);
          return true;
        },
        label,
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
});

test("cli: classify-ref prints the class", () => {
  const out = execFileSync(process.execPath, [SCRIPT, "classify-ref", SHA_A]).toString().trim();
  assert.equal(out, "sha");
});

test("cli: finalize fails closed on bad env", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-evidence-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    assert.throws(() =>
      execFileSync(process.execPath, [
        SCRIPT, "finalize", "--file", lanesFile, "--out", join(dir, "e.json"),
      ], { env: { ...process.env, RUVIFORM_REV: "not-a-sha", CONSUMER_NAME: "x", CONSUMER_REPO: "y", REQUESTED_REF: "main", GATE: "run" } })
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: finalize rejects forged lane rows (unknown outcome/schema)", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-evidence-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    writeFileSync(lanesFile, JSON.stringify({ name: "x", outcome: "green" }) + "\n");
    assert.throws(
      () =>
        execFileSync(process.execPath, [
          SCRIPT, "finalize", "--file", lanesFile, "--out", join(dir, "e.json"),
        ], { env: { ...process.env, ...baseEnv() } }),
      /schema/,
    );
    writeFileSync(lanesFile, '"just a string"\n');
    assert.throws(
      () =>
        execFileSync(process.execPath, [
          SCRIPT, "finalize", "--file", lanesFile, "--out", join(dir, "e.json"),
        ], { env: { ...process.env, ...baseEnv() } }),
      /schema/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: finalize rejects schema-v1 lane rows missing case fields", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-evidence-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    const out = join(dir, "e.json");
    const env = { ...process.env, ...baseEnv() };
    // v1 row: valid name/outcome but no case_id/level/environment_kind/requirement
    writeFileSync(lanesFile, JSON.stringify({ name: "x", outcome: "pass" }) + "\n");
    assert.throws(
      () => execFileSync(process.execPath, [SCRIPT, "finalize", "--file", lanesFile, "--out", out], { env }),
      /case_id/,
    );
    // unknown enum value must not count toward status
    writeFileSync(
      lanesFile,
      JSON.stringify({ name: "x", outcome: "pass", case_id: "c", level: "OS-L9", environment_kind: "deterministic-backend", requirement: "Required" }) + "\n",
    );
    assert.throws(
      () => execFileSync(process.execPath, [SCRIPT, "finalize", "--file", lanesFile, "--out", out], { env }),
      /level/,
    );
    // malformed resolved_ruviform_sha on a hand-written row
    writeFileSync(
      lanesFile,
      JSON.stringify({ name: "x", outcome: "pass", case_id: "c", level: "OS-L1", environment_kind: "deterministic-backend", requirement: "Required", resolved_ruviform_sha: "notasha" }) + "\n",
    );
    assert.throws(
      () => execFileSync(process.execPath, [SCRIPT, "finalize", "--file", lanesFile, "--out", out], { env }),
      /resolved_ruviform_sha/,
    );
    // non-string optional field
    writeFileSync(
      lanesFile,
      JSON.stringify({ name: "x", outcome: "pass", case_id: "c", level: "OS-L1", environment_kind: "deterministic-backend", requirement: "Required", oracle: 7 }) + "\n",
    );
    assert.throws(
      () => execFileSync(process.execPath, [SCRIPT, "finalize", "--file", lanesFile, "--out", out], { env }),
      /oracle/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("cli: lane rejects missing case flags and bad enums before appending", () => {
  const dir = mkdtempSync(join(tmpdir(), "cv-evidence-"));
  try {
    const lanesFile = join(dir, "lanes.jsonl");
    assert.throws(() =>
      execFileSync(process.execPath, [
        SCRIPT, "lane", "--file", lanesFile, "--name", "x", "--outcome", "pass",
      ]), /case-id/);
    assert.throws(() =>
      execFileSync(process.execPath, [
        SCRIPT, "lane", "--file", lanesFile, "--name", "x", "--outcome", "pass",
        "--case-id", "c", "--level", "OS-L1", "--environment-kind", "deterministic-backend",
        "--requirement", "bogus",
      ]), /requirement/);
    assert.throws(() =>
      execFileSync(process.execPath, [
        SCRIPT, "lane", "--file", lanesFile, "--name", "x", "--outcome", "pass",
        "--case-id", "c", "--level", "OS-L1", "--environment-kind", "deterministic-backend",
        "--requirement", "Required", "--resolved-ruviform-sha", "xyz",
      ]), /resolved-ruviform-sha/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("evidence: blocked path tolerates non-hex EXPECTED_SHA (records raw input)", () => {
  const ev = buildEvidence({
    env: baseEnv({ GATE: "blocked", EXPECTED_SHA: "garbage", RESOLVED_SHA: "" }),
    lanes: [],
    now: "t",
  });
  assert.equal(ev.status, "fail");
  assert.equal(ev.consumer.expectedSha, "garbage");
  // run path still strict
  assert.throws(
    () => buildEvidence({ env: baseEnv({ EXPECTED_SHA: "garbage" }), lanes: [], now: "t" }),
    /40-hex/,
  );
});
