#!/usr/bin/env node
// evidence.mjs — Issue #294 cross-consumer candidate-tuple evidence tool.
//
// The consumer-verify workflow uses this script as the single authority
// for four jobs that must not drift between the audio-lens and synvelis
// lanes or between bash reimplementations:
//
//   1. classify-ref   — decide whether a consumer ref input is a 40-hex
//      commit SHA, a branch/tag name, or invalid (preflight validation and
//      the unified fetch+FETCH_HEAD checkout share this rule).
//   2. lane           — append one lane outcome record to a JSONL file.
//   3. finalize       — read the lane JSONL plus the tuple environment,
//      derive the consumer status fail-closed, and emit the structured
//      evidence JSON, the Job Summary markdown, and a `status=` line for
//      GITHUB_OUTPUT.
//   4. aggregate      — read both per-consumer evidence JSONs from the same
//      run/attempt/candidate, validate the shared tuple fail-closed, and emit
//      consumer-separated case verdicts plus successor owner routing.
//
// Status derivation (fail-closed, priority order):
//   GATE=blocked                       -> fail     (preflight_failed)
//   GATE=not_run                       -> not_run  (gate reason, e.g. no access path)
//   expectedSha provided && resolved   -> fail     (tuple_mismatch — a run that
//     != expectedSha                             tested a different tuple must
//                                                not be recorded as the
//                                                expected tuple's evidence)
//   any lane outcome=fail              -> fail
//   >=1 lane pass, none fail           -> pass     (not_run/unsupported/skipped
//                                                lanes never count as pass but
//                                                are recorded in coverage)
//   lanes are only unsupported (>=1)   -> unsupported (capability-absent, e.g.
//                                        real-window host or macOS lanes that
//                                        cannot run on ubuntu-latest — honest
//                                        record, neither pass nor fail)
//   otherwise (empty / only not_run or -> not_run
//   skipped lanes)
//
// `unsupported` and `skipped` are produced only by statically-declared lane
// rows (capability-absent placeholders, or steps GitHub marked skipped
// because an upstream step in the same job failed). A lane that ran and
// failed is `fail` — failures are never reclassified as unsupported.
//
// Only an allowlist of environment variables is read (tuple, gate, run
// metadata). Secrets are never copied into evidence or output.
//
// Usage:
//   node ci/consumer-verify/evidence.mjs classify-ref <input>
//   node ci/consumer-verify/evidence.mjs lane --file lanes.jsonl \
//       --name "mise run check-ci" [--command "mise run check-ci"] \
//       [--feature workspace] [--os ubuntu-latest] \
//       --outcome pass|fail|not_run|unsupported|skipped [--reason ...]
//   node ci/consumer-verify/evidence.mjs finalize --file lanes.jsonl \
//       --out consumer-evidence-audiolens.json \
//       [--summary "$GITHUB_STEP_SUMMARY"] [--status-out "$GITHUB_OUTPUT"]
//   node ci/consumer-verify/evidence.mjs aggregate \
//       --audiolens consumer-evidence-audiolens.json \
//       --synvelis consumer-evidence-synvelis.json \
//       --out consumer-evidence-cross-consumer-aggregate.json \
//       [--summary "$GITHUB_STEP_SUMMARY"]
//
// Exit codes: 0 success, 1 error (bad env/IO), 2 usage.

import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

export const SHA_RE = /^[0-9a-f]{40}$/;
export const REF_RE = /^[A-Za-z0-9][A-Za-z0-9._/-]*$/;
export const REF_REJECT_RE = /(\.\.|^\/|\/$|\.lock$)/;
export const OUTCOMES = ["pass", "fail", "not_run", "unsupported", "skipped"];
// Tuple contract id (Issue #720): v2 reflects the Case schema v2 evidence
// vocabulary already emitted under schemaVersion 2. decide.mjs matches this
// string exactly — the bump is a hard cutover with no dual-accept window,
// so evidence emitted under v1 is a proven different tuple (non-target).
export const CONTRACT = "consumer-verify-tuple/v2";
export const SCHEMA_VERSION = 2;
export const AGGREGATE_SCHEMA_VERSION = 1;
// OBS per-case emitter artifact schema (Issue #281 follow-on slice). This is
// versioned independently from consumer evidence schema v2: validated additive
// `case_results` keep existing tuple/v2 readers compatible while malformed or
// identity-mismatched emitter input is rejected fail-closed at finalize.
export const OBS_CASE_RESULT_KIND = "consumer-obs-case-result";
export const OBS_CASE_RESULT_SCHEMA_VERSION = 1;
// Case schema v2 (Issue #294 first slice / #627 contract §2): the result
// axis stays `outcome` (requirement is orthogonal — never folded into one
// field). `skipped` remains a lane-vocabulary-only derived outcome.
export const LEVELS = ["OS-L1", "GUI-L2", "EXT-L3"];
export const ENVIRONMENT_KINDS = [
  "deterministic-backend",
  "virtual-os-endpoint",
  "test-plugin",
  "real-window",
  "physical-device",
];
export const REQUIREMENTS = ["Required", "Deferred", "NotApplicable"];
// Optional case-record fields (camelCase option keys; serialized snake_case):
// string-or-null; resolved_ruviform_sha must be a real 40-hex SHA when
// present (resolved value, not a declared one).
export const OPTIONAL_LANE_FIELDS = [
  "oracle",
  "fixtureVersion",
  "resolvedRuviformSha",
  "expected",
  "observed",
  "device",
  "endpoint",
  "plugin",
  "abi",
  "sdk",
  "arch",
  "osVer",
];

// ---------------------------------------------------------------------------
// classify-ref (pure)
// ---------------------------------------------------------------------------

export function classifyRef(input) {
  if (typeof input !== "string" || input.length === 0) return "invalid";
  if (SHA_RE.test(input)) return "sha";
  if (REF_RE.test(input) && !REF_REJECT_RE.test(input)) return "ref";
  return "invalid";
}

// ---------------------------------------------------------------------------
// lane record (pure validation + JSONL append in cmd)
// ---------------------------------------------------------------------------

function requireEnum(value, allowed, flag) {
  if (!allowed.includes(value)) {
    throw new Error(`${flag} must be one of ${allowed.join("/")} (got: ${value})`);
  }
}

function optionalString(value, key) {
  if (value == null) return null;
  if (typeof value !== "string") {
    throw new Error(`lane ${key} must be a string or null (got: ${typeof value})`);
  }
  return value;
}

export function makeLaneRecord({
  name,
  command,
  feature,
  os,
  outcome,
  reason,
  caseId,
  level,
  environmentKind,
  requirement,
  ...optional
}) {
  if (typeof name !== "string" || name.length === 0) {
    throw new Error("lane --name is required");
  }
  if (!OUTCOMES.includes(outcome)) {
    throw new Error(`lane --outcome must be one of ${OUTCOMES.join("/")} (got: ${outcome})`);
  }
  if (typeof caseId !== "string" || caseId.length === 0) {
    throw new Error("lane --case-id is required");
  }
  requireEnum(level, LEVELS, "lane --level");
  requireEnum(environmentKind, ENVIRONMENT_KINDS, "lane --environment-kind");
  requireEnum(requirement, REQUIREMENTS, "lane --requirement");
  const rec = {
    name,
    command: command ?? "-",
    feature: feature ?? "-",
    os: os ?? "-",
    outcome,
    reason: reason ?? null,
    case_id: caseId,
    level,
    environment_kind: environmentKind,
    requirement,
  };
  for (const key of OPTIONAL_LANE_FIELDS) {
    const snake = key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
    let value = optionalString(optional[key], `--${snake.replace(/_/g, "-")}`);
    if (value === "") value = null;
    if (snake === "resolved_ruviform_sha" && value !== null && !SHA_RE.test(value)) {
      throw new Error(`lane --resolved-ruviform-sha must be a 40-hex SHA or empty (got: ${value})`);
    }
    rec[snake] = value;
  }
  for (const key of Object.keys(optional)) {
    if (!OPTIONAL_LANE_FIELDS.includes(key)) {
      throw new Error(`lane: unknown option --${key.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`);
    }
  }
  return rec;
}

// ---------------------------------------------------------------------------
// status derivation (pure)
// ---------------------------------------------------------------------------

export function deriveStatus({ gate, gateReason, lanes, shaMatch }) {
  if (gate === "blocked") {
    return { status: "fail", statusReason: gateReason ?? "preflight_failed" };
  }
  if (gate === "not_run") {
    return { status: "not_run", statusReason: gateReason ?? "not_run" };
  }
  if (shaMatch === false) {
    return { status: "fail", statusReason: "tuple_mismatch" };
  }
  const has = (o) => lanes.some((l) => l.outcome === o);
  if (has("fail")) {
    const first = lanes.find((l) => l.outcome === "fail");
    return {
      status: "fail",
      statusReason: first.reason ? `lane_fail: ${first.name} — ${first.reason}` : `lane_fail: ${first.name}`,
    };
  }
  if (has("pass")) return { status: "pass", statusReason: null };
  if (has("unsupported")) return { status: "unsupported", statusReason: "all lanes capability-unsupported" };
  return { status: "not_run", statusReason: "no lane produced evidence" };
}

export function coverage(lanes) {
  const c = { pass: 0, fail: 0, notRun: 0, unsupported: 0, skipped: 0 };
  for (const l of lanes) {
    if (l.outcome === "not_run") c.notRun += 1;
    else if (l.outcome in c) c[l.outcome] += 1;
  }
  return c;
}

// ---------------------------------------------------------------------------
// evidence assembly (pure)
// ---------------------------------------------------------------------------

export function buildEvidence({ env, lanes, now }) {
  const gate = env.GATE ?? "run";
  if (!["run", "not_run", "blocked"].includes(gate)) {
    throw new Error(`GATE must be run|not_run|blocked (got: ${gate})`);
  }
  const ruviformRev = env.RUVIFORM_REV ?? "";
  // On the run path the candidate identity must be a real SHA. On blocked /
  // not_run terminal paths (e.g. preflight rejected the input itself) the raw
  // value is still recorded — evidence of what was attempted, never dropped.
  if (gate === "run" && !SHA_RE.test(ruviformRev)) {
    throw new Error(`RUVIFORM_REV must be a 40-hex SHA (got: ${ruviformRev})`);
  }
  const name = env.CONSUMER_NAME ?? "";
  const repo = env.CONSUMER_REPO ?? "";
  const requestedRef = env.REQUESTED_REF ?? "";
  if (!name || !repo || !requestedRef) {
    throw new Error("CONSUMER_NAME, CONSUMER_REPO and REQUESTED_REF are required");
  }
  const resolvedSha = (env.RESOLVED_SHA ?? "") || null;
  if (gate === "run" && resolvedSha !== null && !SHA_RE.test(resolvedSha)) {
    throw new Error(`RESOLVED_SHA must be a 40-hex SHA or empty (got: ${env.RESOLVED_SHA})`);
  }
  const expectedSha = (env.EXPECTED_SHA ?? "") || null;
  if (gate === "run" && expectedSha !== null && !SHA_RE.test(expectedSha)) {
    throw new Error(`EXPECTED_SHA must be a 40-hex SHA or empty (got: ${env.EXPECTED_SHA})`);
  }
  // shaMatch: null when no expectation was supplied — "no check" is not a pass.
  const shaMatch = expectedSha === null ? null : resolvedSha === expectedSha;
  const { status, statusReason } = deriveStatus({ gate, gateReason: env.GATE_REASON ?? null, shaMatch, lanes });
  const server = env.GITHUB_SERVER_URL ?? "https://github.com";
  const repository = env.GITHUB_REPOSITORY ?? null;
  const runId = env.GITHUB_RUN_ID ?? null;
  const runUrl =
    server && repository && runId ? `${server}/${repository}/actions/runs/${runId}` : null;
  return {
    schemaVersion: SCHEMA_VERSION,
    kind: "consumer-verify-evidence",
    contract: CONTRACT,
    run: {
      workflow: env.GITHUB_WORKFLOW ?? "consumer-verify",
      runId,
      runAttempt: env.GITHUB_RUN_ATTEMPT ?? null,
      runUrl,
      event: env.GITHUB_EVENT_NAME ?? null,
      repository,
    },
    candidate: { ruviformRev },
    consumer: {
      name,
      repo,
      requestedRef,
      resolvedSha,
      expectedSha,
      shaMatch,
    },
    accessMode: env.ACCESS_MODE ?? "none",
    tuple: {
      ruviformRev,
      consumerResolvedSha: resolvedSha,
      contract: CONTRACT,
    },
    lanes,
    status,
    statusReason,
    coverage: coverage(lanes),
    generatedAt: now,
  };
}

// ---------------------------------------------------------------------------
// OBS per-case emitter artifact ingest (pure)
// ---------------------------------------------------------------------------

const OBS_CASE_ID_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;
const OBS_CASE_RESULT_KEYS = new Set([
  "kind", "schemaVersion", "consumer", "lane_case_id", "case_id", "oracle",
  "fixture_version", "expected", "observed", "result", "run", "tuple",
]);
const OBS_CASE_EMITTER_RESULTS = ["pass", "fail", "not_run", "unsupported"];

function own(obj, key) {
  return Object.prototype.hasOwnProperty.call(obj, key);
}

function assertObsIdentity(identity) {
  for (const key of ["consumer", "laneCaseId", "oracle", "ruviformRev", "consumerResolvedSha", "runId", "runAttempt"]) {
    if (typeof identity?.[key] !== "string" || identity[key] === "") {
      throw new Error(`OBS case result identity environment is incomplete (${key})`);
    }
  }
}

// Parse one JSONL artifact written by a consumer-owned OBS oracle emitter. The
// workflow never treats arbitrary stdout as evidence: only this strict artifact
// shape is ingested. Every line carries the full identity tuple so a stale file,
// wrong lane, wrong consumer, wrong run/attempt, or wrong candidate tuple cannot
// contaminate evidence.
export function parseObsCaseResults(text, identity) {
  assertObsIdentity(identity);
  if (typeof text !== "string") throw new Error("OBS case artifact must be text");
  const lines = text.split(/\r?\n/).filter((line) => line.trim().length > 0);
  if (lines.length === 0) throw new Error("OBS case artifact has no case result lines");
  const seen = new Set();
  return lines.map((line, index) => {
    const bad = (what) => {
      throw new Error(`OBS case artifact line ${index + 1} fails schema (${what})`);
    };
    let row;
    try {
      row = JSON.parse(line);
    } catch {
      bad("not valid JSON");
    }
    if (row === null || typeof row !== "object" || Array.isArray(row)) bad("not an object");
    for (const key of Object.keys(row)) {
      if (!OBS_CASE_RESULT_KEYS.has(key)) bad(`unexpected field ${key}`);
    }
    for (const key of ["kind", "schemaVersion", "consumer", "lane_case_id", "case_id", "oracle", "fixture_version", "expected", "observed", "run", "tuple"]) {
      if (!own(row, key)) bad(`missing ${key}`);
    }
    if (row.kind !== OBS_CASE_RESULT_KIND) bad("kind");
    if (row.schemaVersion !== OBS_CASE_RESULT_SCHEMA_VERSION) bad("schemaVersion");
    if (row.consumer !== identity.consumer) bad("consumer identity mismatch");
    if (row.lane_case_id !== identity.laneCaseId) bad("lane case identity mismatch");
    if (!OBS_CASE_ID_RE.test(row.case_id ?? "")) bad("case_id");
    if (row.oracle !== identity.oracle) bad("oracle identity mismatch");
    if (row.fixture_version !== null && (typeof row.fixture_version !== "string" || row.fixture_version === "")) bad("fixture_version");
    if (row.result !== undefined && !OBS_CASE_EMITTER_RESULTS.includes(row.result)) bad("result");
    if (row.run === null || typeof row.run !== "object" || Array.isArray(row.run)) bad("run");
    for (const key of Object.keys(row.run)) {
      if (!["runId", "runAttempt"].includes(key)) bad(`unexpected run field ${key}`);
    }
    if (row.run.runId !== identity.runId || row.run.runAttempt !== identity.runAttempt) {
      bad("run/attempt identity mismatch");
    }
    if (row.tuple === null || typeof row.tuple !== "object" || Array.isArray(row.tuple)) bad("tuple");
    for (const key of Object.keys(row.tuple)) {
      if (!["ruviformRev", "consumerResolvedSha", "contract"].includes(key)) bad(`unexpected tuple field ${key}`);
    }
    if (
      row.tuple.ruviformRev !== identity.ruviformRev ||
      row.tuple.consumerResolvedSha !== identity.consumerResolvedSha ||
      row.tuple.contract !== CONTRACT
    ) {
      bad("tuple identity mismatch");
    }
    if (seen.has(row.case_id)) bad(`duplicate case_id ${row.case_id}`);
    seen.add(row.case_id);
    return {
      case_id: row.case_id,
      oracle: row.oracle,
      fixture_version: row.fixture_version,
      expected: row.expected,
      observed: row.observed,
      emitter_result: row.result ?? null,
    };
  });
}

// Attach validated emitter rows to their one canonical lane. This additive
// extension leaves lane outcome and lane-level expected/observed/fixture_version
// untouched, so ingest cannot promote lane, consumer, or overall acceptance.
export function attachObsCaseResults({ lanes, artifacts, identity }) {
  const out = lanes.map((lane) => ({ ...lane }));
  for (const [laneCaseId, text] of artifacts.entries()) {
    const matches = out.filter((lane) => lane.case_id === laneCaseId);
    if (matches.length !== 1) {
      throw new Error(`OBS case artifact lane case identity mismatch (${laneCaseId})`);
    }
    const lane = matches[0];
    lane.case_results = parseObsCaseResults(text, { ...identity, laneCaseId, oracle: lane.oracle ?? "" });
  }
  return out;
}

// ---------------------------------------------------------------------------
// cross-consumer aggregate (pure)
// ---------------------------------------------------------------------------

export const CASE_VERDICTS = ["Pass", "Fail", "NotRun", "Unsupported"];

const CONSUMER_OWNERS = {
  audiolens: {
    product: "scarecrow173/audio-lens#127",
    recordingOracle: "scarecrow173/audio-lens#127",
    gui: "scarecrow173/audio-lens#127",
  },
  synvelis: {
    product: "scarecrow173/synvelis#28",
    recordingOracle: "scarecrow173/synvelis#115",
    gui: "scarecrow173/synvelis#176 / scarecrow173/synvelis#177",
  },
};

export function verdictFromOutcome(outcome) {
  if (!OUTCOMES.includes(outcome)) {
    throw new Error(`outcome must be one of ${OUTCOMES.join("/")} (got: ${outcome})`);
  }
  if (outcome === "pass") return "Pass";
  if (outcome === "fail") return "Fail";
  if (outcome === "unsupported") return "Unsupported";
  return "NotRun";
}

function consumerOwnerSet(name) {
  const owners = CONSUMER_OWNERS[name];
  if (!owners) throw new Error(`unknown consumer for owner routing: ${name}`);
  return owners;
}

export function ownerRoutingForCase(consumerName, caseId) {
  const owners = consumerOwnerSet(consumerName);
  const redispatch = "re-dispatch consumer-verify with the same candidate tuple after the owning consumer or ruviform change lands";
  if (caseId.includes("-obs-logging-oracle") || caseId.includes("-obs-noninterference-oracle")) {
    return {
      owner: owners.product,
      ownerType: "issue",
      additionalOwners: [],
      responsibility: "consumer OBS oracle",
      reverification: `${redispatch}; the consumer ref must contain the canonical OBS oracle file`,
    };
  }
  if (caseId.includes("-rf628-oracle")) {
    return {
      owner: owners.recordingOracle,
      ownerType: "issue",
      additionalOwners: ["scarecrow173/ruviform#628"],
      responsibility: "consumer deterministic recording oracle",
      reverification: `${redispatch}; the consumer ref must contain the canonical rf628 oracle file`,
    };
  }
  if (caseId.includes("-gui-real-window")) {
    return {
      owner: owners.gui,
      ownerType: "issue",
      additionalOwners: ["scarecrow173/ruviform#631"],
      responsibility: "consumer GUI real-window acceptance",
      reverification: "run the owning consumer GUI real-window acceptance lane with the ruviform real-window runner, then re-dispatch consumer-verify for the candidate tuple",
    };
  }
  if (caseId.includes("-plugin-native-dock")) {
    return {
      owner: owners.gui,
      ownerType: "issue",
      additionalOwners: ["scarecrow173/ruviform#630"],
      responsibility: "consumer plugin/native-dock acceptance",
      reverification: "run the owning consumer plugin/native-dock acceptance lane with the ruviform ABI plugin lane, then re-dispatch consumer-verify for the candidate tuple",
    };
  }
  if (caseId.includes("-gui-consumer-side")) {
    return {
      owner: owners.gui,
      ownerType: "issue",
      additionalOwners: [],
      responsibility: "consumer GUI headless acceptance",
      reverification: "implement or fix the consumer GUI headless fixture, then re-dispatch consumer-verify for the candidate tuple",
    };
  }
  if (caseId.includes("-gui-boundary") || caseId.includes("-gui-semantic")) {
    return {
      owner: ".github/workflows/consumer-verify.yml candidate GUI contract lane",
      ownerType: "mechanism",
      additionalOwners: [],
      responsibility: "ruviform candidate GUI driver contract",
      reverification: "fix the ruviform candidate GUI contract or the consumer wiring, then re-dispatch consumer-verify for the candidate tuple",
    };
  }
  if (caseId.includes("-macos-os")) {
    return {
      owner: owners.product,
      ownerType: "issue",
      additionalOwners: [],
      responsibility: "consumer macOS OS-L1 acceptance",
      reverification: "run the consumer-owned macOS CI lane for the exact consumer SHA, then re-dispatch consumer-verify if the tuple changes",
    };
  }
  if (
    caseId.includes("-preflight") ||
    caseId.includes("-dep-access") ||
    caseId.includes("-manifest-pin") ||
    caseId.includes("-manifest-fetch") ||
    caseId.includes("-lock-check") ||
    caseId.includes("-head-drift")
  ) {
    return {
      owner: ".github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify",
      ownerType: "mechanism",
      additionalOwners: [],
      responsibility: "candidate tuple wiring and evidence transport",
      reverification: redispatch,
    };
  }
  return {
    owner: owners.product,
    ownerType: "issue",
    additionalOwners: [],
    responsibility: "consumer compatibility lane",
    reverification: redispatch,
  };
}

export function aggregateOwnerRouting() {
  return {
    historicalOwners: [
      {
        ref: "scarecrow173/ruviform#294",
        closedAs: "COVERED",
        role: "historical candidate-tuple implementation owner",
        successor: ".github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify",
      },
      {
        ref: "scarecrow173/ruviform#219",
        closedAs: "COVERED",
        role: "historical cross-repo contract tracker",
        successor: ".github/workflows/consumer-verify.yml + .github/workflows/daily-ci.yml decide-consumer-verify",
      },
    ],
    current: {
      tupleMechanism: ".github/workflows/consumer-verify.yml",
      schedulingMechanism: ".github/workflows/daily-ci.yml decide-consumer-verify",
      aggregationMechanism: "ci/consumer-verify/evidence.mjs aggregate",
    },
    obsEvidenceContext: "scarecrow173/ruviform#281",
    consumerOwners: CONSUMER_OWNERS,
    notes: [
      "The closed ruviform issues #294/#219 are provenance, not current owners.",
      "A consumer Pass is never copied to the other consumer or to overall acceptance.",
    ],
  };
}

function assertAggregateInput(ev, expectedConsumer, label) {
  const bad = (what) => {
    throw new Error(`${label} fails consumer evidence schema (${what})`);
  };
  if (ev === null || typeof ev !== "object" || Array.isArray(ev)) bad("not an object");
  if (ev.schemaVersion !== SCHEMA_VERSION) bad("schemaVersion");
  if (ev.kind !== "consumer-verify-evidence") bad("kind");
  if (ev.contract !== CONTRACT) bad("contract");
  if (!ev.consumer || ev.consumer.name !== expectedConsumer) bad("consumer");
  if (!ev.tuple || !SHA_RE.test(ev.tuple.ruviformRev ?? "")) bad("tuple.ruviformRev");
  if (!Array.isArray(ev.lanes)) bad("lanes");
  const seen = new Set();
  for (const [i, lane] of ev.lanes.entries()) {
    assertLaneRecord(lane, `${label} lane ${i + 1}`);
    if (seen.has(lane.case_id)) bad(`duplicate case_id ${lane.case_id}`);
    seen.add(lane.case_id);
  }
}

function assertSameRunAndCandidate(audiolens, synvelis) {
  if (audiolens.tuple.ruviformRev !== synvelis.tuple.ruviformRev) {
    throw new Error("aggregate inputs must share the same ruviform candidate");
  }
  const alRun = audiolens.run?.runId;
  const svRun = synvelis.run?.runId;
  if (!alRun || !svRun || alRun !== svRun) {
    throw new Error("aggregate inputs must come from the same workflow run");
  }
  const alAttempt = audiolens.run?.runAttempt;
  const svAttempt = synvelis.run?.runAttempt;
  if (!alAttempt || !svAttempt || alAttempt !== svAttempt) {
    throw new Error("aggregate inputs must come from the same workflow run attempt");
  }
}

function artifactName(ev) {
  const attempt = ev.run?.runAttempt;
  return attempt ? `consumer-evidence-${ev.consumer.name}-attempt-${attempt}` : null;
}

function caseRow(ev, lane) {
  const consumer = ev.consumer.name;
  return {
    key: {
      consumer,
      case_id: lane.case_id,
      candidate_tuple: {
        ruviform_rev: ev.tuple.ruviformRev,
        consumer_resolved_sha: ev.consumer.resolvedSha ?? null,
        contract: ev.contract,
      },
      fixture_version: lane.fixture_version ?? null,
      os: lane.os ?? null,
      arch: lane.arch ?? null,
      os_ver: lane.os_ver ?? null,
    },
    name: lane.name,
    command: lane.command ?? null,
    feature: lane.feature ?? null,
    level: lane.level,
    environment_kind: lane.environment_kind,
    requirement: lane.requirement,
    outcome: lane.outcome,
    verdict: verdictFromOutcome(lane.outcome),
    reason: lane.reason ?? null,
    oracle: lane.oracle ?? null,
    expected: lane.expected ?? null,
    observed: lane.observed ?? null,
    resolved_ruviform_sha: lane.resolved_ruviform_sha ?? null,
    device: lane.device ?? null,
    endpoint: lane.endpoint ?? null,
    plugin: lane.plugin ?? null,
    abi: lane.abi ?? null,
    sdk: lane.sdk ?? null,
    run: {
      runId: ev.run?.runId ?? null,
      runAttempt: ev.run?.runAttempt ?? null,
      runUrl: ev.run?.runUrl ?? null,
    },
    evidence: { artifact: artifactName(ev) },
    owner_routing: ownerRoutingForCase(consumer, lane.case_id),
  };
}

function verdictCounts(rows) {
  const counts = Object.fromEntries(CASE_VERDICTS.map((verdict) => [verdict, 0]));
  for (const row of rows) counts[row.verdict] += 1;
  return counts;
}

function consumerTupleSummary(ev) {
  return {
    repo: ev.consumer.repo,
    requestedRef: ev.consumer.requestedRef,
    expectedSha: ev.consumer.expectedSha ?? null,
    resolvedSha: ev.consumer.resolvedSha ?? null,
    shaMatch: ev.consumer.shaMatch ?? null,
    workflowStatus: ev.status,
    workflowStatusReason: ev.statusReason ?? null,
    evidenceArtifact: artifactName(ev),
  };
}

function obsCaseRows(ev, lane) {
  return (lane.case_results ?? []).map((row) => ({
    key: {
      consumer: ev.consumer.name,
      lane_case_id: lane.case_id,
      case_id: row.case_id,
      candidate_tuple: {
        ruviform_rev: ev.tuple.ruviformRev,
        consumer_resolved_sha: ev.consumer.resolvedSha ?? null,
        contract: ev.contract,
      },
      fixture_version: row.fixture_version ?? null,
      os: lane.os ?? null,
      arch: lane.arch ?? null,
      os_ver: lane.os_ver ?? null,
    },
    oracle: row.oracle,
    expected: row.expected,
    observed: row.observed,
    emitter_result: row.emitter_result ?? null,
    run: {
      runId: ev.run?.runId ?? null,
      runAttempt: ev.run?.runAttempt ?? null,
      runUrl: ev.run?.runUrl ?? null,
    },
    evidence: { artifact: artifactName(ev) },
    owner_routing: ownerRoutingForCase(ev.consumer.name, lane.case_id),
  }));
}

export function buildCrossConsumerAggregate({ audiolens, synvelis, now }) {
  assertAggregateInput(audiolens, "audiolens", "audiolens evidence");
  assertAggregateInput(synvelis, "synvelis", "synvelis evidence");
  assertSameRunAndCandidate(audiolens, synvelis);
  const alRows = audiolens.lanes.map((lane) => caseRow(audiolens, lane));
  const svRows = synvelis.lanes.map((lane) => caseRow(synvelis, lane));
  const obsRows = [
    ...audiolens.lanes.flatMap((lane) => obsCaseRows(audiolens, lane)),
    ...synvelis.lanes.flatMap((lane) => obsCaseRows(synvelis, lane)),
  ];
  return {
    schemaVersion: AGGREGATE_SCHEMA_VERSION,
    kind: "consumer-verify-cross-consumer-aggregate",
    contract: CONTRACT,
    run: {
      workflow: audiolens.run?.workflow ?? "consumer-verify",
      runId: audiolens.run?.runId ?? null,
      runAttempt: audiolens.run?.runAttempt ?? null,
      runUrl: audiolens.run?.runUrl ?? null,
      event: audiolens.run?.event ?? null,
      repository: audiolens.run?.repository ?? null,
    },
    tuple: {
      ruviformRev: audiolens.tuple.ruviformRev,
      contract: CONTRACT,
      complete: SHA_RE.test(audiolens.consumer.resolvedSha ?? "") && SHA_RE.test(synvelis.consumer.resolvedSha ?? ""),
      consumers: {
        audiolens: consumerTupleSummary(audiolens),
        synvelis: consumerTupleSummary(synvelis),
      },
    },
    ownerRouting: aggregateOwnerRouting(),
    caseVerdicts: {
      audiolens: verdictCounts(alRows),
      synvelis: verdictCounts(svRows),
    },
    cases: [...alRows, ...svRows],
    // Machine-readable OBS case rows are evidence only. They stay outside
    // `cases`/`caseVerdicts` so emitter ingest cannot promote acceptance.
    obsCases: obsRows,
    generatedAt: now,
  };
}

export function crossConsumerMarkdownSummary(aggregate) {
  const lines = [
    `## Cross-consumer case verdict aggregate — ruviform ${aggregate.tuple.ruviformRev}`,
    "",
    "workflow status は job 集約値であり case verdict ではない。consumer 間で verdict を移譲しない。",
    "",
    "| consumer | Pass | Fail | NotRun | Unsupported |",
    "|---|---:|---:|---:|---:|",
  ];
  for (const consumer of ["audiolens", "synvelis"]) {
    const c = aggregate.caseVerdicts[consumer];
    lines.push(`| ${consumer} | ${c.Pass} | ${c.Fail} | ${c.NotRun} | ${c.Unsupported} |`);
  }
  lines.push(
    "",
    "### Gap rows",
    "",
    "| consumer | case | verdict | owner |",
    "|---|---|---|---|",
  );
  const gaps = aggregate.cases.filter((c) => c.verdict !== "Pass");
  for (const row of gaps) {
    lines.push(`| ${row.key.consumer} | ${row.key.case_id} | ${row.verdict} | ${row.owner_routing.owner} |`);
  }
  if (gaps.length === 0) lines.push("| - | - | - | - |");
  lines.push(
    "",
    "### OBS per-case emitter rows",
    "",
    `machine-readable rows: ${aggregate.obsCases?.length ?? 0}（evidence rows only。case verdict / overall acceptance には昇格しない）`,
    "",
    "### Successor routing",
    "",
    "- scarecrow173/ruviform#294 and scarecrow173/ruviform#219 are closed historical owners, not current tuple owners.",
    `- current tuple mechanism: ${aggregate.ownerRouting.current.tupleMechanism}`,
    `- scheduling mechanism: ${aggregate.ownerRouting.current.schedulingMechanism}`,
    `- aggregation mechanism: ${aggregate.ownerRouting.current.aggregationMechanism}`,
  );
  return lines.join("\n") + "\n";
}

// ---------------------------------------------------------------------------
// markdown summary (pure)
// ---------------------------------------------------------------------------

const esc = (v) => (v == null ? "-" : String(v));

export function markdownSummary(evidence) {
  const c = evidence.consumer;
  const match =
    c.shaMatch === null ? "(no expected sha)" : c.shaMatch ? "match" : "**MISMATCH**";
  const title = c.name === "audiolens" ? "AudioLens" : c.name === "synvelis" ? "Synvelis" : c.name;
  const lines = [
    `## ${title} — ruviform ${evidence.candidate.ruviformRev} (access: ${evidence.accessMode})`,
    "",
    "| tuple element | value |",
    "|---|---|",
    `| requested ref | ${c.requestedRef} |`,
    `| expected sha | ${esc(c.expectedSha)} |`,
    `| resolved sha | ${esc(c.resolvedSha)} |`,
    `| sha match | ${match} |`,
    `| status | ${evidence.status}${evidence.statusReason ? ` (${evidence.statusReason})` : ""} |`,
    "",
    "| lane | OS | feature | ruviform revision | 結果 | 許容例外 | Rollback |",
    "|---|---|---|---|---|---|---|",
  ];
  for (const l of evidence.lanes) {
    const res = l.reason ? `${l.outcome} (${l.reason})` : l.outcome;
    lines.push(`| ${l.name} | ${l.os} | ${l.feature} | ${evidence.candidate.ruviformRev} | ${res} | - | pin を旧 SHA へ revert |`);
  }
  if (evidence.lanes.length === 0) {
    lines.push(`| all | - | - | ${evidence.candidate.ruviformRev} | ${evidence.status}${evidence.statusReason ? ` (${evidence.statusReason})` : ""} | - | - |`);
  }
  return lines.join("\n") + "\n";
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function parseArgs(argv) {
  const args = { _: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a.startsWith("--")) {
      const key = a.slice(2);
      const next = argv[i + 1];
      if (next === undefined || next.startsWith("--")) {
        args[key] = true;
      } else {
        if (key === "obs-cases" && args[key] !== undefined) {
          if (Array.isArray(args[key])) args[key].push(next);
          else args[key] = [args[key], next];
        } else {
          args[key] = next;
        }
        i += 1;
      }
    } else {
      args._.push(a);
    }
  }
  return args;
}

// Fail-closed lane-record schema check shared by readLanes: rows written
// outside the `lane` command must satisfy the same vocabulary — a
// forged/unknown value must not count toward status.
function assertLaneRecord(rec, ctx) {
  const bad = (what) => {
    throw new Error(`lanes file ${ctx} fails lane record schema (${what})`);
  };
  if (rec === null || typeof rec !== "object" || Array.isArray(rec)) bad("not an object");
  if (typeof rec.name !== "string" || rec.name.length === 0) bad("name");
  if (!OUTCOMES.includes(rec.outcome)) bad("outcome");
  if (typeof rec.case_id !== "string" || rec.case_id.length === 0) bad("case_id");
  if (!LEVELS.includes(rec.level)) bad("level");
  if (!ENVIRONMENT_KINDS.includes(rec.environment_kind)) bad("environment_kind");
  if (!REQUIREMENTS.includes(rec.requirement)) bad("requirement");
  for (const snake of OPTIONAL_LANE_FIELDS.map((k) =>
    k.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`),
  )) {
    const v = rec[snake];
    if (v !== undefined && v !== null && typeof v !== "string") bad(snake);
    if (snake === "resolved_ruviform_sha" && typeof v === "string" && !SHA_RE.test(v)) {
      bad("resolved_ruviform_sha");
    }
  }
  if (rec.case_results !== undefined) {
    if (!Array.isArray(rec.case_results)) bad("case_results");
    const seenCases = new Set();
    for (const [caseIndex, row] of rec.case_results.entries()) {
      const rowCtx = `case_results[${caseIndex}]`;
      if (row === null || typeof row !== "object" || Array.isArray(row)) bad(`${rowCtx} not an object`);
      for (const key of Object.keys(row)) {
        if (!["case_id", "oracle", "fixture_version", "expected", "observed", "emitter_result"].includes(key)) {
          bad(`${rowCtx} unexpected field ${key}`);
        }
      }
      for (const key of ["case_id", "oracle", "fixture_version", "expected", "observed", "emitter_result"]) {
        if (!own(row, key)) bad(`${rowCtx} missing ${key}`);
      }
      if (!OBS_CASE_ID_RE.test(row.case_id ?? "")) bad(`${rowCtx} case_id`);
      if (row.oracle !== rec.oracle) bad(`${rowCtx} oracle`);
      if (row.fixture_version !== null && typeof row.fixture_version !== "string") bad(`${rowCtx} fixture_version`);
      if (row.emitter_result !== null && !OBS_CASE_EMITTER_RESULTS.includes(row.emitter_result)) bad(`${rowCtx} emitter_result`);
      if (seenCases.has(row.case_id)) bad(`${rowCtx} duplicate case_id ${row.case_id}`);
      seenCases.add(row.case_id);
    }
  }
}

function readLanes(file) {
  if (!existsSync(file)) return [];
  return readFileSync(file, "utf8")
    .split("\n")
    .filter((l) => l.trim().length > 0)
    .map((l, i) => {
      let rec;
      try {
        rec = JSON.parse(l);
      } catch {
        throw new Error(`lanes file ${file} line ${i + 1} is not valid JSON`);
      }
      try {
        assertLaneRecord(rec, `${file} line ${i + 1}`);
      } catch (e) {
        throw e;
      }
      return rec;
    });
}

function readConsumerEvidence(file) {
  let parsed;
  try {
    parsed = JSON.parse(readFileSync(file, "utf8"));
  } catch (e) {
    throw new Error(`consumer evidence ${file} is not valid JSON: ${e.message}`);
  }
  return parsed;
}

function parseObsCaseArgs(raw) {
  if (raw === undefined) return [];
  const values = Array.isArray(raw) ? raw : [raw];
  return values.map((value) => {
    const eq = typeof value === "string" ? value.indexOf("=") : -1;
    if (eq <= 0) throw new Error("--obs-cases must be <lane-case-id>=<jsonl-path>");
    return { laneCaseId: value.slice(0, eq), file: value.slice(eq + 1) };
  });
}

function readObsCaseArtifacts(entries) {
  const artifacts = new Map();
  for (const { laneCaseId, file } of entries) {
    if (!OBS_CASE_ID_RE.test(laneCaseId)) {
      throw new Error(`--obs-cases lane case id is invalid (${laneCaseId})`);
    }
    if (artifacts.has(laneCaseId)) {
      throw new Error(`duplicate --obs-cases lane case id (${laneCaseId})`);
    }
    // Absence is not an error: current consumer emitters may not implement the
    // artifact yet. Only an existing artifact is authoritative input, and it is
    // then validated strictly below.
    if (existsSync(file)) artifacts.set(laneCaseId, readFileSync(file, "utf8"));
  }
  return artifacts;
}

async function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const args = parseArgs(rest);

  if (cmd === "classify-ref") {
    const input = args._[0];
    if (input === undefined) {
      console.error("usage: evidence.mjs classify-ref <input>");
      process.exit(2);
    }
    process.stdout.write(classifyRef(input) + "\n");
    process.exit(0);
  }

  if (cmd === "lane") {
    try {
      const rec = makeLaneRecord({
        name: args.name,
        command: args.command,
        feature: args.feature,
        os: args.os,
        outcome: args.outcome,
        reason: args.reason,
        caseId: args["case-id"],
        level: args.level,
        environmentKind: args["environment-kind"],
        requirement: args.requirement,
        oracle: args.oracle,
        fixtureVersion: args["fixture-version"],
        resolvedRuviformSha: args["resolved-ruviform-sha"],
        expected: args.expected,
        observed: args.observed,
        device: args.device,
        endpoint: args.endpoint,
        plugin: args.plugin,
        abi: args.abi,
        sdk: args.sdk,
        arch: args.arch,
        osVer: args["os-ver"],
      });
      if (!args.file) {
        console.error("usage: lane --file <jsonl> --name <n> --outcome <o>");
        process.exit(2);
      }
      appendFileSync(args.file, JSON.stringify(rec) + "\n");
      process.exit(0);
    } catch (e) {
      console.error(`error: ${e.message}`);
      process.exit(1);
    }
    return;
  }

  if (cmd === "aggregate") {
    if (!args.audiolens || !args.synvelis || !args.out) {
      console.error("usage: aggregate --audiolens <json> --synvelis <json> --out <json> [--summary md]");
      process.exit(2);
    }
    try {
      const aggregate = buildCrossConsumerAggregate({
        audiolens: readConsumerEvidence(args.audiolens),
        synvelis: readConsumerEvidence(args.synvelis),
        now: new Date().toISOString(),
      });
      writeFileSync(args.out, JSON.stringify(aggregate, null, 2) + "\n");
      if (args.summary) appendFileSync(args.summary, crossConsumerMarkdownSummary(aggregate));
      process.stdout.write(`cases=${aggregate.cases.length}\n`);
      process.exit(0);
    } catch (e) {
      console.error(`error: ${e.message}`);
      process.exit(1);
    }
    return;
  }

  if (cmd === "finalize") {
    if (!args.file || !args.out) {
      console.error("usage: finalize --file <jsonl> --out <json> [--obs-cases <case>=<jsonl>]... [--summary md] [--status-out f]");
      process.exit(2);
    }
    try {
      let lanes = readLanes(args.file);
      const artifacts = readObsCaseArtifacts(parseObsCaseArgs(args["obs-cases"]));
      if (artifacts.size > 0) {
        lanes = attachObsCaseResults({
          lanes,
          artifacts,
          identity: {
            consumer: process.env.CONSUMER_NAME ?? "",
            ruviformRev: process.env.RUVIFORM_REV ?? "",
            consumerResolvedSha: process.env.RESOLVED_SHA ?? "",
            runId: process.env.GITHUB_RUN_ID ?? "",
            runAttempt: process.env.GITHUB_RUN_ATTEMPT ?? "",
          },
        });
      }
      const evidence = buildEvidence({ env: process.env, lanes, now: new Date().toISOString() });
      writeFileSync(args.out, JSON.stringify(evidence, null, 2) + "\n");
      if (args.summary) appendFileSync(args.summary, markdownSummary(evidence));
      if (args["status-out"]) {
        appendFileSync(args["status-out"], `status=${evidence.status}\n`);
      }
      process.stdout.write(`status=${evidence.status}\n`);
      process.exit(0);
    } catch (e) {
      console.error(`error: ${e.message}`);
      process.exit(1);
    }
    return;
  }

  console.error("usage: evidence.mjs classify-ref|lane|finalize ...");
  process.exit(2);
}

const isMain =
  process.argv[1] != null &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href;
if (isMain) {
  await main();
}
