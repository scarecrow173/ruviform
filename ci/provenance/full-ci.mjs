// Shared by the existing Daily and Issue Tracker entrypoints. Names are the
// Jobs API names, including each actual matrix leg. This is not a report job.
// The marker identifies the workflow inventory, not the shared Action version.
export const CHECKOUT_STEP_V1 = "Verify actual checkout SHA (v1)";
export const CHECKOUT_STEP = "Verify actual checkout SHA (v2)";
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
      if (step?.name === CHECKOUT_STEP || step?.name === CHECKOUT_STEP_V1) markers.add(step.name);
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
    return { outcome: "unverified", reasons: ["conflicting Full CI checkout generations"], jobs };
  }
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
