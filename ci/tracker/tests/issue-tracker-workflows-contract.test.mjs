// Static wiring contracts for the Full CI failure tracker.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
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

const EVENT_YML = readWorkflow("ci-issue-tracker.yml");
const RECONCILE_YML = readWorkflow("ci-issue-tracker-reconcile.yml");

test("contract: the event tracker watches completed Full CI on main only", () => {
  const on = onBlock(EVENT_YML);
  assert.deepEqual(directTriggers(on), ["workflow_run"]);
  assert.match(on.body.join("\n"), /workflows:\s*\[ci\]/);
  assert.match(on.body.join("\n"), /types:\s*\[completed\]/);
  assert.match(on.body.join("\n"), /branches:\s*\[main\]/);
  assert.deepEqual(jobNames(EVENT_YML), ["track"]);
  const job = jobBlock(EVENT_YML, "track").join("\n");
  assert.match(job, /if:\s*github\.event\.workflow_run\.name == 'ci'/);
  assert.doesNotMatch(job, /--workflow(\s|=)/);
  assert.match(job, /TRACKER_EVENT_PATH: \$\{\{ github\.event_path \}\}/);
  assert.match(job, /contents: read/);
  assert.match(job, /actions: read/);
  assert.match(job, /issues: write/);
  const self = job.indexOf("run: mise run test-ci-tracker");
  const run = job.indexOf("node ci/tracker/tracker.mjs --report");
  assert.ok(self >= 0 && run > self, "self-test before issue writes");
  assert.match(job, /ci-issue-tracker-report-attempt-\$\{\{ github\.run_attempt \}\}/);
});

test("contract: the reconcile entry resumes only the same Full CI scope", () => {
  const on = onBlock(RECONCILE_YML);
  assert.deepEqual(directTriggers(on), ["schedule", "workflow_dispatch"]);
  assert.match(on.body.join("\n"), /cron: "23 \*\/6 \* \* \*"/);
  assert.deepEqual(jobNames(RECONCILE_YML), ["reconcile"]);
  const job = jobBlock(RECONCILE_YML, "reconcile").join("\n");
  assert.equal([...job.matchAll(/node ci\/tracker\/tracker\.mjs/g)].length, 1);
  assert.match(job, /--reconcile --report ci-issue-tracker-report\.json/);
  assert.doesNotMatch(job, /^\s*TRACKER_EVENT_PATH:|--workflow\s|report-consumer-verify/m);
  assert.match(job, /ref: \$\{\{ github\.event\.repository\.default_branch \|\| 'main' \}\}/);
  assert.match(job, /path: ci-issue-tracker-report\.json/);
  assert.match(job, /issues: write/);
  for (const yaml of [EVENT_YML, RECONCILE_YML]) {
    assert.match(yaml, /group: ci-issue-tracker-\$\{\{ github\.repository \}\}/);
    assert.match(yaml, /cancel-in-progress: false/);
  }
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
  for (const file of readdirSync(WORKFLOWS_DIR).filter((f) => f.endsWith(".yml"))) {
    if (file === "ci-issue-tracker.yml") continue;
    const triggers = directTriggers(onBlock(readWorkflow(file))) ?? [];
    assert.ok(
      !triggers.includes("workflow_run"),
      `${file} unexpectedly declares workflow_run`,
    );
  }
});
