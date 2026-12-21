// Shared by the existing Daily and Issue Tracker entrypoints. Names are the
// Jobs API names, including each actual matrix leg. This is not a report job.
// The marker identifies the workflow inventory, not the shared Action version.
export const CHECKOUT_STEP_V1 = "Verify actual checkout SHA (v1)";
export const CHECKOUT_STEP = "Verify actual checkout SHA (v2)";
export const CHECKOUT_STEP_V3 = "Verify actual checkout SHA (v3)";
const COMMON_VERIFY_STEPS = [
  "Test workspace (mise run test-full)",
  "Check observability feature matrix (mise run check-observability)",
  "Test observability feature matrix (mise run test-observability)",
  "Lint observability feature matrix (mise run lint-observability)",
  "Run real-plugin L1 lane (mise run test-l1-real-plugin)",
];
const COMMON_GPUI_STEPS = [
  "Fetch locked cargo dependencies",
  "Driver boundary guard (mise run check-ui-driver-boundary)",
  "Driver contract fixtures (mise run test-ui-driver-contract)",
  "Driver parity fixtures (mise run test-ui-parity)",
  "Native slot contract (mise run test-ui-native-slot)",
  "Component/view fixtures (mise run test-ui-component-view)",
  "Golden core (mise run test-ui-golden)",
  "Scenario contract (mise run test-ui-scenario-contract)",
  "Check GPUI feature (mise run check-ui-gpui)",
  "Test GPUI feature (mise run test-ui-gpui)",
  "Consumer observation seam (mise run test-ui-consumer-observation)",
];
// Packed lanes must attest the actual old validations, not a synthetic
// summary or an unconditional marker. Keep these public Jobs API names
// when moving the producer steps, including their OS-specific conditions.
export const PACKED_REQUIRED_STEPS = Object.freeze({
  "verify (ubuntu-latest)": Object.freeze([
    ...COMMON_VERIFY_STEPS,
    "Check config files with prek (Linux hygiene)",
    "Check repository instructions, routes and frozen baselines (Linux)",
    "Check Dock callback comparison controls (Linux; no native measurement)",
    "Check formatting (Linux rustfmt)",
    "Lint workspace (Linux; mise run lint-full)",
    "Require non-empty RT contract test selection",
    "Run RT contract tests (mise run test-rt)",
    "Test video-proc icc feature (mise run test-video-proc-icc)",
    "Lint video-proc icc feature (mise run lint-video-proc-icc)",
    "Check io-compression feature matrix (mise run check-io-compression)",
    "Test io-compression feature matrix (mise run test-io-compression)",
    "Lint io-compression feature matrix (mise run lint-io-compression)",
    "Check io-structured feature matrix (mise run check-io-structured)",
    "Test io-structured feature matrix (mise run test-io-structured)",
    "Lint io-structured feature matrix (mise run lint-io-structured)",
    "Lint host feature (mise run lint-l1-real-plugin)",
    "Smoke-test benchmarks (mise run bench-smoke)",
  ]),
  "verify (windows-latest)": Object.freeze([
    ...COMMON_VERIFY_STEPS,
    "Type-check workspace (Windows; mise run check-full)",
    "Build/link workspace (Windows; mise run build-full)",
    "Type-check host feature (Windows; all targets)",
    "Run dedicated c3/c5 fixture L1 lane (mise run test-l1-c3-c5-fixtures)",
  ]),
  "ui-gpui-verify (ubuntu-latest)": Object.freeze([
    ...COMMON_GPUI_STEPS,
    "Lint GPUI feature (mise run lint-ui-gpui)",
    "Run offscreen golden lane (mise run test-ui-offscreen-xvfb)",
    "Upload offscreen evidence",
  ]),
  "ui-gpui-verify (windows-latest)": Object.freeze([...COMMON_GPUI_STEPS]),
  "msrv-verify": Object.freeze([
    "Test plugin-core/OFX on MSRV (mise run test-ofx-msrv)",
    "Test ruviform-ui-test on MSRV (mise run test-ui-test-msrv)",
    "Test ruviform-observability on MSRV (mise run test-observability-msrv)",
    "Test IO crates on MSRV (mise run test-io-msrv)",
    "Record lane evidence",
  ]),
});
export const PACKED_REQUIRED_JOBS = Object.freeze(Object.keys(PACKED_REQUIRED_STEPS));
export const MACOS_OBSERVED_JOB = "verify-macos";
const MATRIX_LANES = ["verify", "observability-verify", "ui-gpui-verify", "l1-real-verify"];
const MATRIX_LANES_V1 = ["verify", "observability-verify", "ui-verify", "ui-gpui-verify", "l1-real-verify"];
const OPTIONAL_MAC = new Set(MATRIX_LANES_V1.map((name) => name + "-macos"));
const inventory = (lanes) => [
  ...lanes.flatMap((name) => [name + " (ubuntu-latest)", name + " (windows-latest)", name + "-macos"]),
  "rt-verify", "icc-verify", "compression-verify", "io-structured-verify",
  "ui-gpui-offscreen-verify", "bench", "msrv-verify",
];
export const FULL_CI_JOBS_V1 = inventory(MATRIX_LANES_V1);
export const FULL_CI_JOBS = inventory(MATRIX_LANES);

function checkoutMarkers(rows) {
  const markers = new Set();
  for (const job of rows) {
    for (const step of job.steps) {
      if ([CHECKOUT_STEP_V3, CHECKOUT_STEP, CHECKOUT_STEP_V1].includes(step?.name)) markers.add(step.name);
    }
  }
  return markers;
}

const SHA_RE = /^[0-9a-f]{40}$/;
const PER_PAGE = 100;

function validId(id) {
  return Number.isSafeInteger(id) && id > 0;
}

function jobKey(job) {
  return job.run_attempt + ":" + job.name;
}

// Compare the same attempt via the attempt endpoint and the all-attempt
// list before accepting earlier, unaffected jobs of a partial rerun.
function sameJob(a, b) {
  const steps = (job) => job.steps.map((s) => [s?.name, s?.status, s?.conclusion, s?.number]);
  return a != null && a.id === b.id && a.status === b.status && a.conclusion === b.conclusion &&
    JSON.stringify(steps(a)) === JSON.stringify(steps(b));
}

async function readJobs(requestPage, path) {
  const rows = [];
  const seen = new Set();
  let total = null;
  for (let page = 1; page <= 10; page++) {
    const response = await requestPage(path + (path.includes("?") ? "&" : "?") + "per_page=" + PER_PAGE + "&page=" + page);
    if (!Array.isArray(response?.jobs) || !Number.isSafeInteger(response.total_count) ||
        response.total_count < 0 || (total != null && total !== response.total_count)) {
      throw new Error("Full CI Jobs API response malformed or changed while paginating");
    }
    total = response.total_count;
    if (response.jobs.length !== Math.min(PER_PAGE, total - rows.length) || rows.length > total) {
      throw new Error("Full CI Jobs API returned an incomplete page");
    }
    for (const row of response.jobs) {
      if (!validId(row?.id) || seen.has(row.id)) throw new Error("Full CI Jobs API job IDs are missing or duplicated");
      seen.add(row.id);
      rows.push(row);
    }
    if (rows.length === total) return rows;
  }
  throw new Error("Full CI Jobs API exceeded the pagination bound");
}

function verifyScope(rows, run, exactAttempt) {
  const keys = new Set();
  for (const job of rows) {
    if (job.run_id !== run.id || job.head_sha !== run.sha || !validId(job.run_attempt) ||
        job.run_attempt > run.attempt || (exactAttempt && job.run_attempt !== run.attempt) ||
        typeof job.name !== "string" || job.name.length === 0 ||
        job.status !== "completed" || typeof job.conclusion !== "string" ||
        !Array.isArray(job.steps) || keys.has(jobKey(job))) {
      throw new Error("Full CI job evidence is ambiguous or belongs to a different run, attempt or SHA");
    }
    keys.add(jobKey(job));
  }
}

export async function readFullCiAttempt(requestPage, repo, run) {
  if (!validId(run.id) || !validId(run.attempt) || !SHA_RE.test(run.sha ?? "")) {
    throw new Error("Full CI run has no usable identity");
  }
  const path = "/repos/" + repo + "/actions/runs/" + run.id;
  const exact = await readJobs(requestPage, path + "/attempts/" + run.attempt + "/jobs");
  verifyScope(exact, run, true);
  if (!exact.length) throw new Error("Full CI attempt has no visible jobs");
  let result = exact;
  // A complete rerun can still hide conflicting checkout generations.
  // Verify the complete attempt history before using any retry as proof.
  if (run.attempt > 1) {
    const all = await readJobs(requestPage, path + "/jobs?filter=all");
    verifyScope(all, run, false);
    const current = new Map(all.filter((j) => j.run_attempt === run.attempt).map((j) => [j.name, j]));
    if (current.size !== exact.length || exact.some((j) => !sameJob(current.get(j.name), j))) {
      throw new Error("Full CI attempt and all-attempt views disagree");
    }
    // Scope checks guarantee positive attempt numbers bounded by the current
    // attempt; an equal count therefore proves every attempt is represented.
    if (new Set(all.map((row) => row.run_attempt)).size !== run.attempt) {
      throw new Error("Full CI inventory lacks a prior attempt");
    }
    result = all;
  }
  const currentRun = await requestPage(path);
  if (currentRun?.id !== run.id || currentRun.run_attempt !== run.attempt ||
      currentRun.head_sha !== run.sha || currentRun.status !== "completed" ||
      currentRun.conclusion !== run.conclusion || currentRun.head_repository?.full_name !== repo ||
      currentRun.head_branch !== run.branch || currentRun.path?.split("@")[0] !== ".github/workflows/ci.yml") {
    throw new Error("Full CI run changed while its attempt was being checked");
  }
  return result;
}

const isMacNotRun = (job) => OPTIONAL_MAC.has(job.name) && ["cancelled", "abandoned"].includes(job.conclusion);
const actualStepFailure = (job) => job.steps.some((s) => ["failure", "timed_out"].includes(s?.conclusion));

function stepPassed(job, name) {
  const proof = job.steps.filter((step) => step?.name === name);
  return proof.length === 1 && proof[0].status === "completed" && proof[0].conclusion === "success";
}

// Input is the complete, scope-checked Jobs view for a single run. Do not
// use this to infer which inventory applies. The caller must select its own
// generation using trusted checkout markers first.
export function assessObservedLeg(rows, { name, checkoutStep }) {
  let latest;
  for (const row of rows) {
    if (row.name === name && (latest == null || row.run_attempt > latest.run_attempt)) latest = row;
  }
  const reportedConclusion = latest?.conclusion ?? null;
  let conclusion = "unverified";
  if (latest == null) {
    conclusion = "missing";
  } else if (latest.status === "completed") {
    if (reportedConclusion === "success") {
      // A continue-on-error job can expose a red underlying step.
      if (latest.steps.some((s) => s?.conclusion === "failure")) conclusion = "failure";
      else if (latest.steps.some((s) => s?.conclusion === "timed_out")) conclusion = "timed_out";
      else if (!latest.steps.some((s) => s?.conclusion === "startup_failure") && stepPassed(latest, checkoutStep)) {
        conclusion = "success";
      }
    } else if (["failure", "timed_out", "cancelled", "skipped", "abandoned"].includes(reportedConclusion)) {
      conclusion = reportedConclusion;
    }
  }
  return { name, conclusion, reportedConclusion, runAttempt: latest?.run_attempt ?? null };
}

export function observedLegExplainsWorkflowFailure(leg, currentAttempt) {
  // Only a concrete failure in this attempt explains a red aggregate.
  // A previous observer failure, missing result, skip or cancellation
  // does not establish why this attempt as a whole failed.
  return validId(currentAttempt) && leg?.runAttempt === currentAttempt &&
    leg.conclusion === leg.reportedConclusion && ["failure", "timed_out"].includes(leg.conclusion);
}

function assessPackedRun(run, latest, jobs) {
  const reasons = [];
  for (const name of PACKED_REQUIRED_JOBS) {
    const job = latest.get(name);
    if (job == null) {
      reasons.push(name + ": required lane missing");
    } else if (job.conclusion !== "success") {
      reasons.push(name + ": " + job.conclusion);
    } else if (actualStepFailure(job) || job.steps.some((s) => s?.conclusion === "startup_failure")) {
      reasons.push(name + ": step failure");
    } else if (!stepPassed(job, CHECKOUT_STEP_V3)) {
      reasons.push(name + ": successful checkout proof missing");
    } else {
      for (const step of PACKED_REQUIRED_STEPS[name]) {
        if (!stepPassed(job, step)) reasons.push(name + ": required step not successful: " + step);
      }
    }
  }
  for (const job of jobs) {
    if (!PACKED_REQUIRED_JOBS.includes(job.name) && job.name !== MACOS_OBSERVED_JOB) {
      reasons.push(job.name + ": unexpected Full CI lane");
    }
  }
  const observedLeg = assessObservedLeg(jobs, { name: MACOS_OBSERVED_JOB, checkoutStep: CHECKOUT_STEP_V3 });
  const result = (outcome) => ({ outcome, reasons, jobs, generation: 3, observedLeg });
  if (reasons.length) return result("failure");
  if (run.conclusion === "success" ||
      (run.conclusion === "failure" && observedLegExplainsWorkflowFailure(observedLeg, run.attempt))) return result("verified");
  reasons.push("workflow conclusion is not explained by the observed leg: " + run.conclusion);
  return result("unverified");
}

export function assessFullCiRun(run, rows) {
  // Do not infer success from a legacy or missing proof, including the name
  // of the removed summary job. An unverified old run cannot close an issue.
  const latest = new Map();
  for (const job of rows) {
    const prior = latest.get(job.name);
    if (prior == null || job.run_attempt > prior.run_attempt) latest.set(job.name, job);
  }
  const jobs = [...latest.values()];
  const markers = checkoutMarkers(rows);
  if (markers.size > 1) {
    return { outcome: "unverified", reasons: ["conflicting Full CI checkout generations"], jobs,
      ...(markers.has(CHECKOUT_STEP_V3) ? { generation: 3 } : {}) };
  }
  if (markers.has(CHECKOUT_STEP_V3)) return assessPackedRun(run, latest, jobs);
  const checkoutStep = markers.has(CHECKOUT_STEP) ? CHECKOUT_STEP : CHECKOUT_STEP_V1;
  const expectedJobs = checkoutStep === CHECKOUT_STEP ? FULL_CI_JOBS : FULL_CI_JOBS_V1;
  if (!markers.size) {
    // A raw conclusion (or a red legacy summary) alone is not proof of a
    // product failure. An explicitly failed/skipped required job is direct
    // negative evidence even if no checkout step could run anywhere.
    const reasons = jobs.filter((j) => expectedJobs.includes(j.name) &&
      (actualStepFailure(j) || (!isMacNotRun(j) &&
        ["failure", "skipped", "cancelled", "abandoned", "timed_out", "startup_failure"].includes(j.conclusion))))
      .map((j) => j.name + ": " + (actualStepFailure(j) ? "step failure" : j.conclusion));
    if (reasons.length) return { outcome: "failure", reasons, jobs };
    if (!latest.has("ci-summary") && FULL_CI_JOBS.every((name) => latest.has(name))) {
      return { outcome: "failure", reasons: ["all Full CI checkout guards are missing"], jobs };
    }
    return { outcome: "unverified", reasons: ["checkout proof unavailable"], jobs };
  }
  const notRun = [];
  const reasons = [];
  for (const name of expectedJobs) {
    const job = latest.get(name);
    if (job == null) {
      reasons.push(name + ": required lane missing");
      continue;
    }
    if (isMacNotRun(job)) {
      // A detected step failure, including a failed checkout check, is never
      // converted to NotRun by a subsequent cancellation of the same lane.
      const knownFailure = rows.filter((j) => j.name === name && j.run_attempt <= job.run_attempt)
        .sort((a, b) => b.run_attempt - a.run_attempt)
        .find((j) => !isMacNotRun(j) || actualStepFailure(j));
      if (knownFailure != null && (knownFailure.conclusion !== "success" || actualStepFailure(knownFailure))) {
        reasons.push(name + ": failure before cancellation");
      } else {
        notRun.push(name);
      }
      continue;
    }
    if (job.conclusion !== "success" || actualStepFailure(job)) {
      reasons.push(name + ": " + (job.conclusion === "success" ? "step failure" : job.conclusion));
      continue;
    }
    const proof = job.steps.filter((s) => s?.name === checkoutStep);
    if (proof.length !== 1 || proof[0].status !== "completed" || proof[0].conclusion !== "success") {
      reasons.push(name + ": successful checkout proof missing");
    }
  }
  for (const job of jobs) {
    if (!expectedJobs.includes(job.name)) reasons.push(job.name + ": unexpected Full CI lane");
  }
  if (reasons.length) return { outcome: "failure", reasons, notRun, jobs };
  if (run.conclusion === "failure" && notRun.length) {
    return { outcome: "mac-not-run", reasons, notRun, jobs };
  }
  return {
    outcome: run.conclusion === "success" ? "verified" : "unverified",
    reasons, notRun, jobs,
  };
}
