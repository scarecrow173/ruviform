// Shared by the existing Daily and Issue Tracker entrypoints. Names are the
// Jobs API names, including each actual matrix leg. This is not a report job.
// The marker identifies the workflow inventory, not the shared Action version.
export const CHECKOUT_STEP_V1 = "Verify actual checkout SHA (v1)";
export const CHECKOUT_STEP = "Verify actual checkout SHA (v2)";
export const CHECKOUT_STEP_V3 = "Verify actual checkout SHA (v3)";
export const CHECKOUT_STEP_V4 = "Verify actual checkout SHA (v4)";

const TEST_WORKSPACE_STEP = "Test workspace (mise run test-full)";
const CHECK_OBSERVABILITY_STEP = "Check observability feature matrix (mise run check-observability)";
const TEST_OBSERVABILITY_STEP = "Test observability feature matrix (mise run test-observability)";
const LINT_OBSERVABILITY_STEP = "Lint observability feature matrix (mise run lint-observability)";
const TEST_L1_REAL_STEP = "Run real-plugin L1 lane (mise run test-l1-real-plugin)";
const CHECK_IO_COMPRESSION_STEP = "Check io-compression feature matrix (mise run check-io-compression)";
const TEST_IO_COMPRESSION_STEP = "Test io-compression feature matrix (mise run test-io-compression)";
const LINT_IO_COMPRESSION_STEP = "Lint io-compression feature matrix (mise run lint-io-compression)";
const CHECK_IO_STRUCTURED_STEP = "Check io-structured feature matrix (mise run check-io-structured)";
const TEST_IO_STRUCTURED_STEP = "Test io-structured feature matrix (mise run test-io-structured)";
const LINT_IO_STRUCTURED_STEP = "Lint io-structured feature matrix (mise run lint-io-structured)";
const CHECK_GPUI_STEP = "Check GPUI feature (mise run check-ui-gpui)";
const TEST_GPUI_STEP = "Test GPUI feature (mise run test-ui-gpui)";

const VERIFY_STEPS_WITH_CHECK = [
  TEST_WORKSPACE_STEP,
  CHECK_OBSERVABILITY_STEP,
  TEST_OBSERVABILITY_STEP,
  LINT_OBSERVABILITY_STEP,
  TEST_L1_REAL_STEP,
];
const VERIFY_STEPS_CLIPPY_COVERED = [
  TEST_WORKSPACE_STEP,
  TEST_OBSERVABILITY_STEP,
  LINT_OBSERVABILITY_STEP,
  TEST_L1_REAL_STEP,
];
const GPUI_STEPS_WITH_CHECK = [
  "Fetch locked cargo dependencies",
  "Driver boundary guard (mise run check-ui-driver-boundary)",
  "Driver contract fixtures (mise run test-ui-driver-contract)",
  "Driver parity fixtures (mise run test-ui-parity)",
  "Native slot contract (mise run test-ui-native-slot)",
  "Component/view fixtures (mise run test-ui-component-view)",
  "Golden core (mise run test-ui-golden)",
  "Scenario contract (mise run test-ui-scenario-contract)",
  CHECK_GPUI_STEP,
  TEST_GPUI_STEP,
  "Consumer observation seam (mise run test-ui-consumer-observation)",
];
const GPUI_STEPS_CLIPPY_COVERED = [
  "Fetch locked cargo dependencies",
  "Driver boundary guard (mise run check-ui-driver-boundary)",
  "Driver contract fixtures (mise run test-ui-driver-contract)",
  "Driver parity fixtures (mise run test-ui-parity)",
  "Native slot contract (mise run test-ui-native-slot)",
  "Component/view fixtures (mise run test-ui-component-view)",
  "Golden core (mise run test-ui-golden)",
  "Scenario contract (mise run test-ui-scenario-contract)",
  TEST_GPUI_STEP,
  "Consumer observation seam (mise run test-ui-consumer-observation)",
];

// Packed lanes must attest the actual old validations, not a synthetic
// summary or an unconditional marker. Keep these public Jobs API names
// when moving the producer steps, including their OS-specific conditions.
// v3 remains frozen for historical runs. v4 removes only Linux type-check
// evidence that is already contained in the same lane's Clippy invocation;
// Windows retains its independent check steps.
export const PACKED_REQUIRED_STEPS_V3 = Object.freeze({
  "verify (ubuntu-latest)": Object.freeze([
    ...VERIFY_STEPS_WITH_CHECK,
    "Check config files with prek (Linux hygiene)",
    "Check repository instructions, routes and frozen baselines (Linux)",
    "Check Dock callback comparison controls (Linux; no native measurement)",
    "Check formatting (Linux rustfmt)",
    "Lint workspace (Linux; mise run lint-full)",
    "Require non-empty RT contract test selection",
    "Run RT contract tests (mise run test-rt)",
    "Test video-proc icc feature (mise run test-video-proc-icc)",
    "Lint video-proc icc feature (mise run lint-video-proc-icc)",
    CHECK_IO_COMPRESSION_STEP,
    TEST_IO_COMPRESSION_STEP,
    LINT_IO_COMPRESSION_STEP,
    CHECK_IO_STRUCTURED_STEP,
    TEST_IO_STRUCTURED_STEP,
    LINT_IO_STRUCTURED_STEP,
    "Lint host feature (mise run lint-l1-real-plugin)",
    "Smoke-test benchmarks (mise run bench-smoke)",
  ]),
  "verify (windows-latest)": Object.freeze([
    ...VERIFY_STEPS_WITH_CHECK,
    "Type-check workspace (Windows; mise run check-full)",
    "Build/link workspace (Windows; mise run build-full)",
    "Type-check host feature (Windows; all targets)",
    "Run dedicated c3/c5 fixture L1 lane (mise run test-l1-c3-c5-fixtures)",
  ]),
  "ui-gpui-verify (ubuntu-latest)": Object.freeze([
    ...GPUI_STEPS_WITH_CHECK,
    "Lint GPUI feature (mise run lint-ui-gpui)",
    "Run offscreen golden lane (mise run test-ui-offscreen-xvfb)",
    "Upload offscreen evidence",
  ]),
  "ui-gpui-verify (windows-latest)": Object.freeze([...GPUI_STEPS_WITH_CHECK]),
  "msrv-verify": Object.freeze([
    "Test plugin-core/OFX on MSRV (mise run test-ofx-msrv)",
    "Test ruviform-ui-test on MSRV (mise run test-ui-test-msrv)",
    "Test ruviform-observability on MSRV (mise run test-observability-msrv)",
    "Test IO crates on MSRV (mise run test-io-msrv)",
    "Record lane evidence",
  ]),
});
export const PACKED_REQUIRED_STEPS_V4 = Object.freeze({
  "verify (ubuntu-latest)": Object.freeze([
    ...VERIFY_STEPS_CLIPPY_COVERED,
    "Check config files with prek (Linux hygiene)",
    "Check repository instructions, routes and frozen baselines (Linux)",
    "Check Dock callback comparison controls (Linux; no native measurement)",
    "Check formatting (Linux rustfmt)",
    "Lint workspace (Linux; mise run lint-full)",
    "Require non-empty RT contract test selection",
    "Run RT contract tests (mise run test-rt)",
    "Test video-proc icc feature (mise run test-video-proc-icc)",
    "Lint video-proc icc feature (mise run lint-video-proc-icc)",
    TEST_IO_COMPRESSION_STEP,
    LINT_IO_COMPRESSION_STEP,
    TEST_IO_STRUCTURED_STEP,
    LINT_IO_STRUCTURED_STEP,
    "Lint host feature (mise run lint-l1-real-plugin)",
    "Smoke-test benchmarks (mise run bench-smoke)",
  ]),
  "verify (windows-latest)": Object.freeze([
    ...VERIFY_STEPS_WITH_CHECK,
    "Type-check workspace (Windows; mise run check-full)",
    "Build/link workspace (Windows; mise run build-full)",
    "Type-check host feature (Windows; all targets)",
  ]),
  "ui-gpui-verify (ubuntu-latest)": Object.freeze([
    ...GPUI_STEPS_CLIPPY_COVERED,
    "Lint GPUI feature (mise run lint-ui-gpui)",
    "Run offscreen golden lane (mise run test-ui-offscreen-xvfb)",
    "Upload offscreen evidence",
  ]),
  "ui-gpui-verify (windows-latest)": Object.freeze([...GPUI_STEPS_WITH_CHECK]),
  "msrv-verify": Object.freeze([
    "Test plugin-core/OFX on MSRV (mise run test-ofx-msrv)",
    "Test ruviform-ui-test on MSRV (mise run test-ui-test-msrv)",
    "Test ruviform-observability on MSRV (mise run test-observability-msrv)",
    "Test IO crates on MSRV (mise run test-io-msrv)",
    "Record lane evidence",
  ]),
});
export const PACKED_REQUIRED_STEPS = PACKED_REQUIRED_STEPS_V4;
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

const validText = (value) => typeof value === "string" && value.length > 0 && value.length <= 250 &&
  value.trim() === value && !/[\u0000-\u001f\u007f]/.test(value);
const plainObject = (value) => value !== null && typeof value === "object" &&
  (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);

// The track-ci packed evaluator treats these step conclusions as failures in
// an otherwise green required lane. Products may add stricter conclusions
// locally, but cannot remove this baseline.
export const DEFAULT_PACKED_STEP_FAILURES = Object.freeze(["failure", "timed_out", "startup_failure"]);
const EXTRA_STEP_FAILURES = ["cancelled", "skipped", "abandoned", "action_required"];

// A packed inventory is data, not executable policy supplied by a run. The
// local shape keeps the per-job step map needed by products that evaluate
// several packed generations locally.
export function createPackedInventory(raw) {
  const keyCount = plainObject(raw) ? Reflect.ownKeys(raw).length : 0;
  if (!plainObject(raw) || ![4, 5].includes(keyCount) ||
      !["generation", "checkoutStep", "requiredSteps", "observedJob"].every((key) => Object.hasOwn(raw, key)) ||
      (keyCount === 5 && !Object.hasOwn(raw, "stepFailures"))) {
    throw new TypeError("invalid packed inventory fields");
  }
  const { generation, checkoutStep, requiredSteps, observedJob } = raw;
  if (typeof generation !== "string" || !/^v[1-9][0-9]{0,8}$/.test(generation) ||
      !validText(checkoutStep) || !validText(observedJob) || !plainObject(requiredSteps)) {
    throw new TypeError("invalid packed inventory identity");
  }
  const requiredJobs = Object.keys(requiredSteps);
  if (!requiredJobs.length || requiredJobs.length > 250 || requiredJobs.some((name) => !validText(name)) ||
      requiredJobs.includes(observedJob)) {
    throw new TypeError("invalid packed inventory job roles");
  }
  const stepFailures = raw.stepFailures ?? DEFAULT_PACKED_STEP_FAILURES;
  if (!Array.isArray(stepFailures) || stepFailures.length > DEFAULT_PACKED_STEP_FAILURES.length + EXTRA_STEP_FAILURES.length ||
      new Set(stepFailures).size !== stepFailures.length ||
      stepFailures.some((conclusion) => ![...DEFAULT_PACKED_STEP_FAILURES, ...EXTRA_STEP_FAILURES].includes(conclusion)) ||
      DEFAULT_PACKED_STEP_FAILURES.some((conclusion) => !stepFailures.includes(conclusion))) {
    throw new TypeError("invalid packed inventory step failures");
  }
  const stepsByJob = [];
  let markerCount = 0;
  for (const job of requiredJobs) {
    const steps = requiredSteps[job];
    if (!Array.isArray(steps) || !steps.length || steps.length > 250 ||
        steps.some((step) => !validText(step) || step === checkoutStep) || new Set(steps).size !== steps.length) {
      throw new TypeError("invalid packed inventory required steps");
    }
    markerCount += steps.length;
    if (markerCount > 1000) throw new TypeError("packed inventory exceeds the marker bound");
    stepsByJob.push([job, Object.freeze([...steps])]);
  }
  return Object.freeze({
    generation, checkoutStep, observedJob,
    requiredJobs: Object.freeze([...requiredJobs]),
    requiredSteps: Object.freeze(Object.fromEntries(stepsByJob)),
    stepFailures: Object.freeze([...stepFailures]),
  });
}

// Import the serializable track-ci profile shape used by downstream packed
// proofs. `stepFailures` is a local extension and is never emitted back into
// the Action profile unless the Action schema learns to represent it.
export function createPackedInventoryFromProfile(raw) {
  const keyCount = plainObject(raw) ? Reflect.ownKeys(raw).length : 0;
  if (!plainObject(raw) || ![5, 6].includes(keyCount) ||
      !["generation", "checkoutStep", "requiredJobs", "observedJob", "markers"].every((key) => Object.hasOwn(raw, key)) ||
      (keyCount === 6 && !Object.hasOwn(raw, "stepFailures"))) {
    throw new TypeError("invalid packed inventory profile fields");
  }
  const { generation, checkoutStep, requiredJobs, observedJob, markers } = raw;
  if (!Array.isArray(requiredJobs) || !requiredJobs.length || requiredJobs.length > 250 ||
      requiredJobs.some((name) => !validText(name)) || new Set(requiredJobs).size !== requiredJobs.length ||
      !Array.isArray(markers) || markers.length < requiredJobs.length || markers.length > 1000) {
    throw new TypeError("invalid packed inventory profile jobs");
  }
  const stepsByJob = new Map(requiredJobs.map((job) => [job, []]));
  for (const marker of markers) {
    if (!plainObject(marker) || Reflect.ownKeys(marker).length !== 2 ||
        !Object.hasOwn(marker, "job") || !Object.hasOwn(marker, "step") ||
        !validText(marker.job) || !stepsByJob.has(marker.job) || !validText(marker.step)) {
      throw new TypeError("invalid packed inventory profile marker");
    }
    stepsByJob.get(marker.job).push(marker.step);
  }
  const input = {
    generation, checkoutStep, observedJob,
    requiredSteps: Object.fromEntries(stepsByJob),
  };
  if (Object.hasOwn(raw, "stepFailures")) input.stepFailures = raw.stepFailures;
  return createPackedInventory(input);
}

function canonicalPackedInventory(inventory) {
  const inventoryKeys = ["generation", "checkoutStep", "requiredSteps", "observedJob", "requiredJobs", "stepFailures"];
  if (!plainObject(inventory) || Reflect.ownKeys(inventory).length !== inventoryKeys.length ||
      !inventoryKeys.every((key) => Object.hasOwn(inventory, key))) {
    return null;
  }
  let canonical;
  try {
    canonical = createPackedInventory({
      generation: inventory.generation,
      checkoutStep: inventory.checkoutStep,
      requiredSteps: inventory.requiredSteps,
      observedJob: inventory.observedJob,
      stepFailures: inventory.stepFailures,
    });
  } catch {
    return null;
  }
  return Array.isArray(inventory.requiredJobs) &&
    inventory.requiredJobs.length === canonical.requiredJobs.length &&
    inventory.requiredJobs.every((name, index) => name === canonical.requiredJobs[index])
    ? canonical
    : null;
}

// Exact serializable observedCheckoutInventory object accepted by track-ci.
// The extra per-job map stays local to the shared evaluator and is not part
// of the Action's wire schema. The wire schema also fixes the baseline step
// failure set, so a stricter local extension cannot be silently downgraded.
export function packedInventoryProfile(rawInventory) {
  const inventory = canonicalPackedInventory(rawInventory);
  if (inventory == null) throw new TypeError("invalid packed inventory");
  if (inventory.stepFailures.length !== DEFAULT_PACKED_STEP_FAILURES.length ||
      DEFAULT_PACKED_STEP_FAILURES.some((conclusion) => !inventory.stepFailures.includes(conclusion))) {
    throw new TypeError("track-ci cannot represent this packed inventory's step failures");
  }
  return Object.freeze({
    generation: inventory.generation,
    checkoutStep: inventory.checkoutStep,
    requiredJobs: Object.freeze([...inventory.requiredJobs]),
    observedJob: inventory.observedJob,
    markers: Object.freeze(inventory.requiredJobs.flatMap((job) =>
      inventory.requiredSteps[job].map((step) => Object.freeze({ job, step })))),
  });
}

export const PACKED_INVENTORY_V3 = createPackedInventory({
  generation: "v3",
  checkoutStep: CHECKOUT_STEP_V3,
  requiredSteps: PACKED_REQUIRED_STEPS_V3,
  observedJob: MACOS_OBSERVED_JOB,
});
export const PACKED_INVENTORY_V4 = createPackedInventory({
  generation: "v4",
  checkoutStep: CHECKOUT_STEP_V4,
  requiredSteps: PACKED_REQUIRED_STEPS_V4,
  observedJob: MACOS_OBSERVED_JOB,
});
export const PACKED_OBSERVED_CHECKOUT_INVENTORY = packedInventoryProfile(PACKED_INVENTORY_V4);
// Retired packed generations stay verifiable through the track-ci
// `priorObservedCheckoutInventories` history list, newest first. Never edit a
// retired entry: it is the exact contract historical runs are judged against.
export const PACKED_PRIOR_OBSERVED_CHECKOUT_INVENTORIES = Object.freeze([
  packedInventoryProfile(PACKED_INVENTORY_V3),
]);

function checkoutMarkers(rows, knownSteps) {
  const markers = new Set();
  for (const job of rows) {
    for (const step of job.steps) {
      if (knownSteps.includes(step?.name)) markers.add(step.name);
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

function latestJobs(rows) {
  const latest = new Map();
  for (const job of rows) {
    const prior = latest.get(job.name);
    if (prior == null || job.run_attempt > prior.run_attempt) latest.set(job.name, job);
  }
  return latest;
}

function assessPackedRun(run, latest, jobs, inventory) {
  const reasons = [];
  for (const name of inventory.requiredJobs) {
    const job = latest.get(name);
    if (job == null) {
      reasons.push(name + ": required lane missing");
    } else if (job.conclusion !== "success") {
      reasons.push(name + ": " + job.conclusion);
    } else if (job.steps.some((step) => inventory.stepFailures.includes(step?.conclusion))) {
      reasons.push(name + ": step failure");
    } else if (!stepPassed(job, inventory.checkoutStep)) {
      reasons.push(name + ": successful checkout proof missing");
    } else {
      for (const step of inventory.requiredSteps[name]) {
        if (!stepPassed(job, step)) reasons.push(name + ": required step not successful: " + step);
      }
    }
  }
  for (const job of jobs) {
    if (!inventory.requiredJobs.includes(job.name) && job.name !== inventory.observedJob) {
      reasons.push(job.name + ": unexpected Full CI lane");
    }
  }
  const observedLeg = assessObservedLeg(jobs, { name: inventory.observedJob, checkoutStep: inventory.checkoutStep });
  const result = (outcome) => ({ outcome, reasons, jobs, generation: inventory.generation, observedLeg });
  if (reasons.length) return result("failure");
  if (run.conclusion === "success" ||
      (run.conclusion === "failure" && observedLegExplainsWorkflowFailure(observedLeg, run.attempt))) return result("verified");
  reasons.push("workflow conclusion is not explained by the observed leg: " + run.conclusion);
  return result("unverified");
}

function validatedPackedSet(inventories, legacyCheckoutSteps) {
  if (!Array.isArray(inventories) || !inventories.length || inventories.length > 64 ||
      !Array.isArray(legacyCheckoutSteps) || legacyCheckoutSteps.length > 64 ||
      legacyCheckoutSteps.some((step) => !validText(step)) ||
      new Set(legacyCheckoutSteps).size !== legacyCheckoutSteps.length) {
    throw new TypeError("invalid packed inventory generation set");
  }
  const generations = new Set();
  const checkoutSteps = new Set(legacyCheckoutSteps);
  const validated = [];
  for (const inventory of inventories) {
    const canonical = canonicalPackedInventory(inventory);
    if (canonical == null) throw new TypeError("invalid packed inventory");
    if (generations.has(canonical.generation) || checkoutSteps.has(canonical.checkoutStep)) {
      throw new TypeError("packed inventory generations are not distinct");
    }
    generations.add(canonical.generation);
    checkoutSteps.add(canonical.checkoutStep);
    validated.push(canonical);
  }
  return { inventories: validated, checkoutSteps: [...checkoutSteps] };
}

// Evaluate one selected packed generation without weakening older ones.
// `inventories` should put the current generation first; every known older
// packed inventory is still accepted on its own exact required-step map.
// Legacy non-packed checkout markers are conflict signals only; callers must
// declare that list explicitly, even when it is empty. The return is undefined
// when no packed generation marker is visible, so a caller can apply its own
// older-inventory evaluator.
export function assessPackedCiRun(run, rows, inventories, options) {
  if (!plainObject(options) || Reflect.ownKeys(options).length !== 1 || !Object.hasOwn(options, "legacyCheckoutSteps")) {
    throw new TypeError("packed inventory legacy checkout steps must be explicit");
  }
  const validated = validatedPackedSet(inventories, options.legacyCheckoutSteps);
  const latest = latestJobs(rows);
  const jobs = [...latest.values()];
  const markers = checkoutMarkers(rows, validated.checkoutSteps);
  const selected = validated.inventories.find((inventory) => markers.has(inventory.checkoutStep));
  if (markers.size > 1) {
    return { outcome: "unverified", reasons: ["conflicting Full CI checkout generations"], jobs,
      ...(selected ? { generation: selected.generation } : {}) };
  }
  if (selected == null) return undefined;
  return assessPackedRun(run, latest, jobs, selected);
}

export function assessFullCiRun(run, rows) {
  // Do not infer success from a legacy or missing proof, including the name
  // of the removed summary job. An unverified old run cannot close an issue.
  const packed = assessPackedCiRun(run, rows, [PACKED_INVENTORY_V4, PACKED_INVENTORY_V3], {
    legacyCheckoutSteps: [CHECKOUT_STEP, CHECKOUT_STEP_V1],
  });
  if (packed) return packed;
  const latest = latestJobs(rows);
  const jobs = [...latest.values()];
  const checkoutStep = checkoutMarkers(rows, [CHECKOUT_STEP]).size ? CHECKOUT_STEP : CHECKOUT_STEP_V1;
  const expectedJobs = checkoutStep === CHECKOUT_STEP ? FULL_CI_JOBS : FULL_CI_JOBS_V1;
  if (!checkoutMarkers(rows, [CHECKOUT_STEP, CHECKOUT_STEP_V1]).size) {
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
