// The Ruviform Daily job only dispatches its own Full CI, after self-testing.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const yml = new URL("../../../.github/workflows/daily-ci.yml", import.meta.url);
const src = readFileSync(yml, "utf8").split("\n").map((l) => l.replace(/(^|\s)#.*$/, "")).join("\n");
const jobs = src.slice(src.indexOf("\njobs:\n"));
const trigger = src.slice(src.indexOf("\non:\n"), src.indexOf("\npermissions:"));

test("Daily schedules only Ruviform Full CI, with the manual dry-run entry intact", () => {
  assert.deepEqual([...jobs.matchAll(/^  ([\w-]+):$/gm)].map((m) => m[1]), ["decide"]);
  assert.deepEqual([...trigger.matchAll(/^  ([\w-]+):$/gm)].map((m) => m[1]), ["schedule", "workflow_dispatch"]);
  assert.match(trigger, /cron: "17 21 \* \* \*"/);
  assert.match(jobs, /DRY_RUN: \$\{\{ inputs\.dry_run \}\}/);
  assert.match(jobs, /DAILY_TARGET_WORKFLOW: ci\.yml/);
  assert.match(jobs, /DAILY_MAIN_REF: main/);
  assert.match(jobs, /DAILY_MAX_AUTO_DISPATCHES: "2"/);
  assert.doesNotMatch(jobs, /consumer-verify|DAILY_MODE|DAILY_TUPLE|DAILY_CONSUMER/);
  assert.equal(existsSync(new URL("./consumer-verify.yml", yml)), false);
});

test("Daily preserves bounded permissions, self-test, and attempt-specific report", () => {
  const testAt = jobs.indexOf("run: mise run test-ci-daily");
  const decideAt = jobs.indexOf("node ci/daily/decide.mjs --report daily-ci-report.json");
  assert.ok(testAt >= 0 && decideAt > testAt);
  const permissions = jobs.slice(jobs.indexOf("permissions:"), jobs.indexOf("steps:"));
  assert.match(permissions, /contents: read/);
  assert.match(permissions, /actions: write/);
  assert.doesNotMatch(permissions, /contents: write|pull-requests:/);
  assert.match(jobs, /daily-ci-report-attempt-\$\{\{ github\.run_attempt \}\}/);
});
