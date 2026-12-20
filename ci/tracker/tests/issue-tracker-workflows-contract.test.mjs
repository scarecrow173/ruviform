// Static wiring contracts for the Full CI failure tracker.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { CHECKOUT_STEP, FULL_CI_JOBS } from "../../provenance/full-ci.mjs";
import { FAILURE_CONCLUSIONS, kindOfConclusion } from "../tracker.mjs";

const WORKFLOWS_DIR = fileURLToPath(
  new URL("../../../.github/workflows/", import.meta.url),
);

function readWorkflow(name) {
  return readFileSync(join(WORKFLOWS_DIR, name), "utf8").replace(/^﻿/, "");
}

const stripComment = (line) => line.replace(/(^|\s)#.*$/, "");
const unquote = (s) => s.trim().replace(/^['"]|['"]$/g, "");

function onBlock(yamlText) {
  const lines = yamlText.split("\n");
  const start = lines.findIndex((l) => /^\s*['"]?on['"]?\s*:/.test(l));
  if (start < 0) return null;
  const end = lines.findIndex(
    (l, i) =>
      i > start && /^['"]?[A-Za-z][\w-]*['"]?\s*:/.test(l) && !/^\s/.test(l),
  );
  return {
    first: stripComment(lines[start]),
    body: lines.slice(start + 1, end < 0 ? lines.length : end),
  };
}

function topLevelItems(inner) {
  const parts = [];
  let depth = 0;
  let seg = "";
  for (const ch of inner) {
    if ("[{(".includes(ch)) depth++;
    if ("}])".includes(ch)) depth--;
    if (ch === "," && depth === 0) {
      parts.push(seg);
      seg = "";
      continue;
    }
    seg += ch;
  }
  if (seg.trim()) parts.push(seg);
  return parts;
}

const KEY_RE = /^\s*([\w-]+|'[^']+'|"[^"]+")\s*:/;

function directTriggers(block) {
  if (!block) return null;
  const triggers = [];
  let inline = block.first.replace(/^\s*['"]?on['"]?\s*:\s*/, "");
  const opens = (s) => (s.match(/[[{]/g) ?? []).length;
  const closes = (s) => (s.match(/[\]}]/g) ?? []).length;
  if (opens(inline) > closes(inline)) {
    for (const l of block.body) {
      inline += " " + stripComment(l).trim();
      if (opens(inline) <= closes(inline)) break;
    }
  }
  if (inline && inline !== "|" && inline !== ">") {
    if (inline.startsWith("[") || inline.startsWith("{")) {
      const inner = inline.slice(1, inline.lastIndexOf(inline[0] === "[" ? "]" : "}"));
      for (const item of topLevelItems(inner)) {
        const k = item.match(KEY_RE);
        triggers.push(unquote(k ? k[1] : item));
      }
    } else {
      triggers.push(unquote(inline));
    }
  }
  const content = block.body
    .map(stripComment)
    .filter((l) => /\S/.test(l));
  const indents = content.map((l) => l.match(/^ */)[0].length);
  const min = indents.length ? Math.min(...indents) : Infinity;
  for (const l of content) {
    if (l.match(/^ */)[0].length !== min) continue;
    const seq = l.match(/^\s*-\s*(\S+)/);
    if (seq) {
      triggers.push(unquote(seq[1]));
      continue;
    }
    const key = l.match(KEY_RE);
    if (key) triggers.push(unquote(key[1]));
  }
  return triggers;
}

// Extract the `jobs:` section and return job names at the `  <name>:` level.
function jobNames(yamlText) {
  const lines = yamlText.split("\n");
  const jobsStart = lines.findIndex((l) => /^jobs:\s*$/.test(l));
  if (jobsStart < 0) return [];
  const names = [];
  for (let i = jobsStart + 1; i < lines.length; i++) {
    const l = lines[i];
    if (/^\S/.test(l) && l.trim() !== "") break; // next top-level key
    const m = l.match(/^ {2}([\w-]+):\s*$/);
    if (m) names.push(m[1]);
  }
  return names;
}

// Return the raw lines of one job's block (from `  <name>:` to the next
// job or top-level key) with comments stripped for assertion.
function jobBlock(yamlText, name) {
  const lines = yamlText.split("\n");
  const jobsStart = lines.findIndex((l) => /^jobs:\s*$/.test(l));
  const start = lines.findIndex(
    (l, i) => i > jobsStart && l === `  ${name}:`,
  );
  if (start < 0) return null;
  const end = lines.findIndex(
    (l, i) => i > start && (/^ {2}[\w-]+:\s*$/.test(l) || /^\S/.test(l)),
  );
  return lines.slice(start, end < 0 ? lines.length : end);
}

const TRACKER = readWorkflow("ci-issue-tracker.yml");
const JOB = jobBlock(TRACKER, "track").map(stripComment).join("\n");

test("contract: one workflow accepts only completed Full CI on main, cron and input-free dispatch", () => {
  const on = onBlock(TRACKER);
  assert.deepEqual(directTriggers(on), ["workflow_run", "schedule", "workflow_dispatch"]);
  assert.deepEqual(on.body.map(stripComment).map(l => l.trim()).filter(Boolean), [
    "workflow_run:", "workflows: [ci]", "types: [completed]", "branches: [main]",
    "schedule:", '- cron: "23 */6 * * *"', "workflow_dispatch:",
  ]);
  assert.deepEqual(jobNames(TRACKER), ["track", "shared-shadow"]);
  assert.ok(!readdirSync(WORKFLOWS_DIR).includes("ci-issue-tracker-reconcile.yml"));
});

test("contract: only authorized events select the shared writer, never a tag named main", () => {
  const condition = JOB.match(/^    if: >-\n((?:      [^\n]+\n)+)/m)?.[1];
  assert.equal(condition?.trim().replace(/\s+/g, " "),
    "(github.event_name == 'workflow_run' && github.event.workflow_run.name == 'ci') || " +
    "github.event_name == 'schedule' || " +
    "(github.event_name == 'workflow_dispatch' && github.ref == format('refs/heads/{0}', github.event.repository.default_branch))");
  assert.match(JOB, /ref: \$\{\{ github\.event_name == 'workflow_run' && github\.sha \|\| github\.event\.repository\.default_branch \|\| 'main' \}\}/);
  assert.doesNotMatch(JOB, /workflow_run\.head_|actions\/download-artifact/);
  assert.match(JOB, /timeout-minutes: \$\{\{ github\.event_name == 'workflow_run' && 360 \|\| 15 \}\}/);
  assert.match(JOB, /permissions:\n      contents: read\n      actions: read\n      issues: write\n    steps:/);
  assert.match(TRACKER, /group: ci-issue-tracker-\$\{\{ github\.repository \}\}/);
  assert.match(TRACKER, /cancel-in-progress: false/);
});

test("contract: self-test precedes mutually exclusive native calls; only the event writer gets the payload", () => {
  const steps = JOB.split(/^      - name: /m).slice(1);
  const calls = steps.filter(step => /node ci\/tracker\/tracker\.mjs/.test(step));
  assert.equal(calls.length, 2);
  const self = steps.findIndex(step => step.includes("run: mise run test-ci-tracker"));
  assert.ok(self >= 0 && calls.every(call => steps.indexOf(call) > self));
  const expected = [
    ["github.event_name == 'workflow_run'", "", true],
    ["github.event_name == 'schedule' || github.event_name == 'workflow_dispatch'", "--reconcile ", false],
  ];
  for (const [i, [condition, flags, payload]] of expected.entries()) {
    const lines = calls[i].trim().split("\n").map(line => line.trim());
    assert.ok(lines.includes("if: " + condition));
    assert.ok(lines.includes("GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}"));
    assert.ok(lines.includes("run: mise exec -- node ci/tracker/tracker.mjs " + flags + "--report ci-issue-tracker-report.json"));
    assert.equal(lines.includes("TRACKER_EVENT_PATH: ${{ github.event_path }}"), payload);
  }
  assert.equal((JOB.match(/TRACKER_EVENT_PATH:/g) ?? []).length, 1);
  assert.equal((JOB.match(/GH_TOKEN:/g) ?? []).length, 2);
  assert.match(JOB, /name: \$\{\{ github\.event_name == 'workflow_run' && 'ci-issue-tracker-report' \|\| 'ci-issue-tracker-reconcile-report' \}\}-attempt-\$\{\{ github\.run_attempt \}\}/);
  assert.match(JOB, /if: always\(\)\n        uses: actions\/upload-artifact@/);
  assert.match(JOB, /path: ci-issue-tracker-report\.json/);
});

test("contract: tracker conclusion matrix keeps operational ≠ failure", () => {
  // The raw workflow conclusion is classified before evidence checks. `cancelled`, `skipped`,
  // `neutral`, etc. are operational — never failure evidence, never a
  // pass that could close an issue.
  for (const c of FAILURE_CONCLUSIONS) {
    assert.equal(kindOfConclusion(c), "failure", `${c} must be failure`);
  }
  for (const c of ["cancelled", "skipped", "neutral", "stale", "action_required", null]) {
    assert.equal(kindOfConclusion(c), "operational", `${c} must be operational`);
    assert.notEqual(kindOfConclusion(c), "success");
    assert.notEqual(kindOfConclusion(c), "failure");
  }
  assert.equal(kindOfConclusion("success"), "success");
});

test("contract: no other workflow file gained a tracker trigger", () => {
  // The tracker entry must stay the ONLY workflow_run consumer of these
  // scopes — a second watcher would double-file issues.
  for (const file of readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f))) {
    if (file === "ci-issue-tracker.yml") continue;
    const workflow = readWorkflow(file);
    assert.doesNotMatch(workflow, /node ci\/tracker\/tracker\.mjs/, file + " contains a second writer");
    const triggers = directTriggers(onBlock(workflow)) ?? [];
    assert.ok(
      !triggers.includes("workflow_run"),
      `${file} unexpectedly declares workflow_run`,
    );
  }
});

test("shared shadow cannot write, uses the native scope and publishes a separate report", () => {
  const shadow = jobBlock(TRACKER, "shared-shadow").map(stripComment).join("\n");
  const condition = text => text.match(/^    if: >-\n((?:      [^\n]+\n)+)/m)?.[1];
  assert.equal(condition(shadow), condition(JOB));
  assert.match(shadow, /permissions:\n      contents: read\n      actions: read\n      issues: read\n    steps:/);
  assert.doesNotMatch(shadow, /secrets\.|GH_TOKEN|token:|run: [^']|checkout@|download-artifact|issues: write/);
  assert.equal((shadow.match(/uses:/g) || []).length, 2);
  assert.match(shadow, /id: shadow\n        uses: scarecrow173\/actions\/actions\/track-ci@[0-9a-f]{40}\n/);
  assert.match(shadow, /workflow-name: ci\n          issue-subject: Full CI\n          issue-label: ci-failure\n          allowed-events: workflow_dispatch,push\n          dry-run: 'true'/);
  const cfg = JSON.parse(shadow.match(/          profile: \|-\n([\s\S]*?)\n      - name:/)[1]);
  const optional = FULL_CI_JOBS.filter(name => name.endsWith("-macos"));
  assert.deepEqual(cfg, { workflowFile: "ci.yml", checkoutStep: CHECKOUT_STEP,
    requiredJobs: FULL_CI_JOBS.filter(name => !optional.includes(name)), optionalJobs: optional,
    optionalNotRunConclusions: ["cancelled", "abandoned"], legacySummaryJobs: ["ci-summary"], successfulJobStartupFailure: "hold" });
  assert.match(shadow, /name: ci-issue-tracker-shared-shadow-\$\{\{ github\.event_name \}\}-attempt-\$\{\{ github\.run_attempt \}\}/);
  assert.match(shadow, /path: \$\{\{ steps\.shadow\.outputs\.report-path \}\}\n          if-no-files-found: error/);
});
