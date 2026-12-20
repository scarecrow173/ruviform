// Issue #326 / #365 contract: neither a PR nor a main push starts Full CI.
// Allow only the non-required Linux SDK check to subscribe to pull_request.
// The guard still forbids push and pull_request_target everywhere. It is
// deliberately textual (stdlib only, no yaml dep): it extracts each file's
// `on:` block and inspects ONLY the direct children of `on` — map keys
// (`  push:`) and sequence items (`  - push`) at the first indented level —
// plus any scalar/list/flow value on the `on:` line itself. Nested keys
// (e.g. a workflow_dispatch input named `push`) are never treated as
// triggers, and comment lines/tails are stripped so a `# pull_request:`
// mention can neither satisfy nor violate the contract.
//
// It also guards the contracts that must SURVIVE the removal:
//   - ci.yml's direct-child triggers are exactly {workflow_dispatch} —
//     an allowlist, so `schedule:`/`merge_group:`/`workflow_call:` or any
//     other trigger that would bypass the daily decide+dispatch contract
//     fails loudly, not just the three retired names
//   - ci.yml keeps the `expected_sha` input (daily-ci's dispatch contract)
//   - ci-issue-tracker.yml keeps `workflow_run` (the event entry)

import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { CHECKOUT_STEP, FULL_CI_JOBS } from "../../provenance/full-ci.mjs";

const WORKFLOWS_DIR = fileURLToPath(
  new URL("../../../.github/workflows/", import.meta.url),
);

function workflowFiles() {
  return readdirSync(WORKFLOWS_DIR)
    .filter((f) => f.endsWith(".yml") || f.endsWith(".yaml"))
    .sort();
}

function readWorkflow(name) {
  return readFileSync(join(WORKFLOWS_DIR, name), "utf8").replace(/^﻿/, ""); // strip UTF-8 BOM
}

function ciJob(ci, id) {
  const start = ci.indexOf("\n  " + id + ":\n");
  assert.ok(start >= 0, "missing CI job " + id);
  const rest = ci.slice(start + 1);
  const next = rest.slice(1).search(/\n  [A-Za-z][\w-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

const stripComment = (line) => line.replace(/(^|\s)#.*$/, "");
const unquote = (s) => s.trim().replace(/^['"]|['"]$/g, "");

// Locate the top-level `on:` key (bare, single-, or double-quoted) and the
// exclusive end of its block: the next top-level key. Returns the block's
// raw lines, the inline value on the `on:` line, or null when absent.
export function onBlock(yamlText) {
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

// Direct children of `on`: either map keys `  <name>:` or block-sequence
// items `  - <name>` at the minimum indentation present in the block
// (deeper lines — branch filters, input declarations — are never children).
// The `on:` line's own inline value covers `on: push`, `on: [push, fork]`,
// `on: {push: …}`, and quoted scalars like `on: 'push'`.
// Split a flow collection's contents on top-level commas only — nested
// `[`/`{`/`(` groups stay inside their item so inner keys are never
// mistaken for triggers.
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

export function directTriggers(block) {
  if (!block) return null;
  const triggers = [];
  let inline = block.first.replace(/^\s*['"]?on['"]?\s*:\s*/, "");
  // A multi-line flow form (`on: [\n push,\n fork]`) continues into the
  // body — join stripped lines until brackets balance.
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
  // Direct children sit at the block's minimum indentation — including
  // indent 0: YAML permits block-sequence items at the parent key's column
  // (`on:`\n`- push` is legal and triggers a real run).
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

const BANNED = ["pull_request_target", "push"];
const PR_FAST_CHECK = "pr-fast-check.yml";

test("every workflow file declares an `on:` block (no vacuous scan)", () => {
  for (const file of workflowFiles()) {
    assert.notEqual(
      onBlock(readWorkflow(file)),
      null,
      `${file} has no top-level on: block`,
    );
  }
});

for (const trigger of BANNED) {
  test(`contract: no workflow declares a \`${trigger}\` trigger`, () => {
    for (const file of workflowFiles()) {
      const triggers = directTriggers(onBlock(readWorkflow(file))) ?? [];
      assert.ok(
        !triggers.includes(trigger),
        `${file} declares ${trigger} trigger`,
      );
    }
  });
}

test("contract: only the dedicated read-only Linux check handles PRs", () => {
  const pr = readWorkflow(PR_FAST_CHECK);
  for (const file of workflowFiles()) {
    const triggers = directTriggers(onBlock(readWorkflow(file))) ?? [];
    assert.equal(triggers.includes("pull_request"), file === PR_FAST_CHECK, file);
  }
  assert.deepEqual(directTriggers(onBlock(pr)), ["pull_request"]);
  assert.match(pr, /\n  pull_request:\n    branches: \[main\]\n    types: \[opened, reopened, synchronize\]/);
  assert.match(pr, /\npermissions:\n  contents: read\n(?:\n)*\S/);
  assert.equal((pr.match(/^ *permissions:/gm) ?? []).length, 1);
  assert.match(pr, /cancel-in-progress: true/);
  assert.ok(pr.includes("github.event.pull_request.number"));
  assert.ok(pr.includes("github.event.pull_request.head.repo.full_name == github.repository"));
  assert.match(pr, /\n    runs-on: ubuntu-latest\n/);
  assert.match(pr, /\n          persist-credentials: false\n/);
  assert.match(pr, /\n          cache: true\n/);
  assert.match(pr, /\n          cache_save: false\n/);
  assert.match(pr, /\n          persist_github_token: false\n/);
  assert.match(pr, /\n          MISE_ENABLE_TOOLS: rust,sccache\n/);
  assert.match(pr, /install_args: --locked rust sccache/);
  assert.match(pr, /mise which sccache/);
  assert.match(pr, /printf 'RUSTC_WRAPPER=%s\\n' "\$sccache_bin" >> "\$GITHUB_ENV"/);
  assert.doesNotMatch(pr, /RUSTC_WRAPPER: sccache/);
  assert.match(pr, /uses: scarecrow173\/actions\/actions\/setup-gpui-linux-deps@[0-9a-f]{40}\n        with:\n          profile: build/);
  assert.match(pr, /binutils lld libasound2-dev libudev-dev/);
  assert.doesNotMatch(pr, /\b(?:SCCACHE_CACHE_SIZE|secrets|track-ci|workflow_dispatch|pull_request_target)\b/);
  assert.doesNotMatch(pr, /uses: actions\/cache(?:@|\/save@)/);
  const start = pr.indexOf("      - name: Start the Full CI sccache reader");
  const end = pr.indexOf("      - name: Strict Clippy", start);
  assert.ok(start >= 0 && end > start);
  const daemon = pr.slice(start, end);
  const credential = /ACTIONS_RUNTIME_TOKEN|ACTIONS_RESULTS_URL|SCCACHE_GHA_RW_MODE/;
  assert.doesNotMatch(pr.slice(0, start) + pr.slice(end), credential);
  assert.match(daemon, /SCCACHE_GHA_VERSION: 'ruviform-v1-Linux'/);
  assert.match(daemon, /SCCACHE_GHA_RW_MODE: 'READ_ONLY'/);
  assert.match(daemon, /\['--start-server'\], \{ env: daemonEnv,/);
  assert.doesNotMatch(daemon, /core\.exportVariable\((?!'PR_SCCACHE_REMOTE')/);
  assert.match(pr, /effective_cache_mode == "ReadOnly" and \.stats\.cache_writes == 0/);
  assert.match(pr, /cargo clippy --locked --workspace --all-targets --profile ci --features "\$SDK_FEATURES" -- -D warnings/);
  for (const feature of ["ruviform/plugin-clap", "ruviform/plugin-vst3", "ruviform/codec-aac", "ruviform/codec-rf64-read", "ruviform-ui-gpui/gpui", "ruviform-observability/logging"]) {
    assert.ok(pr.includes(feature), "missing consumer feature " + feature);
  }
  assert.match(pr, /cargo nextest run --locked --workspace --lib --cargo-profile ci --no-tests=fail/);
  assert.match(pr, /cargo test --locked --workspace --doc --profile ci/);
  assert.match(pr, /cargo build --locked --profile ci --lib -p ruviform-plugin-clap -p ruviform-plugin-vst3 --features host/);
  assert.match(pr, /for suffix in "" "test_"; do/);
  assert.match(pr, /cargo build --locked --profile ci --lib -p ruviform-plugin-test-clap -p ruviform-plugin-test-vst3/);
  assert.match(pr, /nm -D --defined-only .*clap_entry/);
  assert.match(pr, /nm -D --defined-only .*GetPluginFactory/);
});

test("PR sccache bootstrap hands the scoped credential only to the read-only daemon", async () => {
  const pr = readWorkflow(PR_FAST_CHECK);
  const code = pr.split(/\n      - name: /).find((b) => b.startsWith("Start the Full CI sccache reader"))
    .split("            const token")[1];
  const script = ("const token" + code).replace(/^ {12}/gm, "");
  const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
  const execute = new AsyncFunction("core", "process", "require", script);
  async function simulate(token, mode, { startupFails = false } = {}) {
    const calls = [], exports = [], failures = [], warnings = [];
    const core = {
      exportVariable: (...args) => exports.push(args),
      setFailed: (reason) => failures.push(reason),
      warning: (reason) => warnings.push(reason),
      info() {},
    };
    let activeMode = null;
    let remoteActive = false;
    const run = async (bin, args, options) => {
      calls.push({ bin, args, options });
      assert.ok(options.env, "stats and all launches must be given explicit env");
      const command = args[0];
      if (command === "--start-server") {
        remoteActive = Boolean(options.env.ACTIONS_RUNTIME_TOKEN);
        activeMode = remoteActive ? mode : "ReadWrite";
        if (remoteActive && startupFails) throw new Error("simulated partial startup");
      }
      if (command === "--stop-server") {
        activeMode = null;
        remoteActive = false;
      }
      return { stdout: JSON.stringify({
        effective_cache_mode: activeMode,
        cache_location: remoteActive ? "ghac, name: fixture" : "Local disk: fixture",
      }) };
    };
    const env = {
      ACTIONS_RUNTIME_TOKEN: token,
      ACTIONS_RESULTS_URL: "https://example.invalid/cache/",
      RUSTC_WRAPPER: "/trusted/mise/sccache",
      HOME: "/ephemeral/runner",
      UNRELATED_SECRET: "not-forwarded",
    };
    await execute(core, { env }, (name) => {
      if (name === "node:child_process") return { execFile: run };
      if (name === "node:util") return { promisify: (f) => f };
      throw new Error("unexpected import: " + name);
    });
    return { calls, exports, failures, warnings };
  }

  const remote = await simulate("fixture-token", "ReadOnly");
  assert.deepEqual(remote.failures, []);
  assert.deepEqual(remote.exports, [["PR_SCCACHE_REMOTE", "1"]]);
  assert.equal(remote.calls.length, 2);
  assert.deepEqual(remote.calls[0].args, ["--start-server"]);
  assert.equal(remote.calls[0].bin, "/trusted/mise/sccache");
  assert.equal(remote.calls[0].options.env.ACTIONS_RUNTIME_TOKEN, "fixture-token");
  assert.equal(remote.calls[0].options.env.SCCACHE_GHA_RW_MODE, "READ_ONLY");
  assert.ok(!Object.hasOwn(remote.calls[0].options.env, "UNRELATED_SECRET"));
  assert.deepEqual(remote.calls[1].options.env, { HOME: "/ephemeral/runner" });

  const unavailable = await simulate(undefined, "ReadOnly");
  assert.equal(unavailable.warnings.length, 1);
  assert.deepEqual(unavailable.calls, []);
  assert.deepEqual(unavailable.exports, []);

  const badMode = await simulate("fixture-token", "ReadWrite");
  assert.equal(badMode.failures.length, 1);
  assert.deepEqual(badMode.exports, []);
  assert.equal(badMode.calls[2].args[0], "--stop-server");
  const fallback = await simulate("fixture-token", "ReadOnly", { startupFails: true });
  assert.deepEqual(fallback.exports, []);
  assert.deepEqual(fallback.failures, []);
  assert.equal(fallback.warnings.length, 1);
  assert.deepEqual(fallback.calls.map((c) => c.args[0]),
    ["--start-server", "--stop-server", "--show-adv-stats", "--start-server", "--show-adv-stats"]);
  for (const { options } of fallback.calls.slice(1)) {
    assert.deepEqual(options.env, { HOME: "/ephemeral/runner" });
  }

});

test("contract: standard mise cache is seeded only on main and read by PRs", () => {
  const ci = readWorkflow("ci.yml");
  const pr = readWorkflow(PR_FAST_CHECK);
  const trusted = "github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main'";
  const fullBlocks = ci.split(/\n      - name: /).slice(1);
  const blockNamed = (workflow, name) => workflow.split(/\n      - name: /)
    .find((block) => block.startsWith(name + "\n"));
  const mozilla = fullBlocks.filter((b) => b.includes("uses: mozilla-actions/sccache-action@"));
  const exporters = fullBlocks.filter((b) => b.startsWith("Export sccache GHA backend env"));
  assert.equal(mozilla.length, 5);
  assert.equal(exporters.length, 5);
  for (const block of [...mozilla, ...exporters]) {
    assert.ok(block.includes(trusted + " && vars.CI_SCCACHE_DISABLE != '1'"));
  }
  const mise = fullBlocks.filter((b) => b.includes("uses: jdx/mise-action@"));
  assert.ok(mise.length > 0);
  for (const block of mise) {
    assert.ok(block.includes("cache_save: ${{ " + trusted + " }}") ||
      block.includes("cache: false\n          cache_save: false"));
  }
  for (const file of ["daily-ci.yml", "virtual-audio-driver-probe.yml"]) {
    const actions = readWorkflow(file).split(/\n      - name: /).filter((b) => b.includes("uses: jdx/mise-action@"));
    assert.ok(actions.length > 0);
    for (const block of actions) {
      assert.ok(block.includes("cache_save: ${{ github.ref == 'refs/heads/main' }}"));
    }
  }
  const name = "Install locked Rust and sccache with mise";
  const producer = blockNamed(ci, name);
  const reader = blockNamed(pr, name);
  assert.match(producer, /if: runner.os == 'Linux'/);
  assert.ok(producer.includes("cache_save: ${{ " + trusted + " }}"));
  assert.match(reader, /cache_save: false/);
  assert.match(reader, /if: vars\.CI_SCCACHE_DISABLE != '1'/);
  assert.match(reader, /continue-on-error: true/);
  const prFallback = blockNamed(pr, "Install locked PR Rust without sccache");
  assert.match(prFallback, /steps\.pr-primary-mise\.outcome != 'success'/);
  assert.match(prFallback, /install_args: --locked rust\n/);
  assert.match(prFallback, /cache: false\n          cache_save: false/);
  for (const name of ["Select the job-local sccache executable", "Start the Full CI sccache reader"]) {
    assert.match(blockNamed(pr, name), /steps\.pr-primary-mise\.outcome == 'success'/);
  }
  const field = (block, key) => block.match(new RegExp("^ +?" + key + ": (.*)$", "m"))?.[1];
  for (const key of ["uses", "MISE_ENABLE_TOOLS", "install", "install_args", "cache", "mise_dir", "cache_key_prefix", "persist_github_token"]) {
    assert.ok(field(reader, key));
    assert.equal(field(reader, key), field(producer, key));
  }
  assert.equal(field(reader, "cache_key_prefix"), "ruviform-mise-tools-v1");
  assert.doesNotMatch(reader + producer, /\n          cache_key:/);
  assert.ok(producer.includes(trusted + " && vars.CI_SCCACHE_DISABLE != '1'"));
  assert.match(producer, /continue-on-error: true/);
  const fallback = blockNamed(ci, "Install locked Linux Rust without sccache");
  assert.match(fallback, /steps\.linux-primary-mise\.outcome != 'success'/);
  assert.match(fallback, /install_args: --locked rust\n/);
  assert.match(fallback, /cache: false\n          cache_save: false/);
  assert.match(exporters[0], /exportVariable\('ACTIONS_CACHE_SERVICE_V2', 'on'\)/);
  assert.match(producer, /install: true/);
  assert.match(producer, /install_args: --locked rust sccache/);
  const extra = blockNamed(ci, "Install the remaining Linux CI tools");
  assert.match(extra, /install_args: --locked prek actionlint node/);
  assert.match(extra, /cache: false\n          cache_save: false/);
  assert.equal(field(extra, "mise_dir"), field(producer, "mise_dir"));
  assert.ok(ci.indexOf(producer) < ci.indexOf(extra));
  assert.doesNotMatch(ci + pr, /downloads-cas|cache_save_post|uses: actions\/cache\/save@/);
});

test("contract: ci.yml direct triggers are exactly {workflow_dispatch}", () => {
  const triggers = new Set(directTriggers(onBlock(readWorkflow("ci.yml"))));
  assert.deepEqual(
    triggers,
    new Set(["workflow_dispatch"]),
    "ci.yml must stay dispatch-only — any other trigger bypasses the daily decide+dispatch contract",
  );
});

test("contract: ci.yml keeps the expected_sha dispatch input", () => {
  const block = onBlock(readWorkflow("ci.yml"));
  const body = block.body.map(stripComment);
  const wd = body.findIndex((l) => /^\s*workflow_dispatch\s*:/.test(l));
  const inputs = body.findIndex(
    (l, i) => i > wd && /^\s*inputs\s*:/.test(l),
  );
  assert.ok(inputs >= 0, "ci.yml lost the workflow_dispatch inputs block");
  assert.ok(
    body.slice(inputs).some((l) => /^\s*expected_sha\s*:/.test(l)),
    "ci.yml lost the expected_sha input (daily dispatch contract)",
  );
});

test("contract: ci-issue-tracker.yml keeps the workflow_run entry", () => {
  const triggers = directTriggers(onBlock(readWorkflow("ci-issue-tracker.yml")));
  assert.ok(triggers.includes("workflow_run"), "tracker lost workflow_run");
});

// The scan itself must not be a tautology: every legal `on:` shape that
// could smuggle a banned trigger back is exercised against a fixture, and
// comment/nested decoys prove the direct-child boundary holds.
test("self-check: block-map, block-sequence, inline and flow forms detected", () => {
  const blockMap = directTriggers(
    onBlock(["on:", "  pull_request:", "    branches: [main]", "  # push: decoy", "jobs: {}"].join("\n")),
  );
  assert.deepEqual(blockMap, ["pull_request"]);

  const blockSeq = directTriggers(onBlock("on:\n  - push\n  - workflow_dispatch\njobs: {}"));
  assert.deepEqual(blockSeq, ["push", "workflow_dispatch"]);

  const inlineScalar = directTriggers(onBlock("on: push\njobs: {}"));
  assert.deepEqual(inlineScalar, ["push"]);
  const quotedScalar = directTriggers(onBlock("on: 'push'\njobs: {}"));
  assert.deepEqual(quotedScalar, ["push"]);

  const flowList = directTriggers(onBlock("on: [push, workflow_dispatch]\njobs: {}"));
  assert.deepEqual(flowList, ["push", "workflow_dispatch"]);
  const flowMap = directTriggers(onBlock("on: {push: {branches: [main]}}\njobs: {}"));
  assert.deepEqual(flowMap, ["push"]);

  const quotedKey = directTriggers(onBlock('on:\n  "push":\njobs: {}'));
  assert.deepEqual(quotedKey, ["push"]);

  const colZeroSeq = directTriggers(onBlock("on:\n- push\njobs: {}"));
  assert.deepEqual(colZeroSeq, ["push"], "YAML allows block seq at parent indent");

  const multiLineFlow = directTriggers(
    onBlock("on: [\n  push,\n  workflow_dispatch]\njobs: {}"),
  );
  assert.deepEqual(multiLineFlow, ["push", "workflow_dispatch"]);
});

test("self-check: nested keys and comments are not triggers", () => {
  const nestedInput = directTriggers(
    onBlock(
      [
        "on:",
        "  workflow_dispatch:",
        "    inputs:",
        "      push: # legal input name, not a trigger",
        "        type: boolean",
        "jobs: {}",
      ].join("\n"),
    ),
  );
  assert.deepEqual(nestedInput, ["workflow_dispatch"]);

  const seqFilter = directTriggers(
    onBlock(
      ["on:", "  push:", "    branches:", "      - not-a-trigger", "jobs: {}"].join("\n"),
    ),
  );
  assert.deepEqual(seqFilter, ["push"]);
});


// Scope contract: shared static lint/format runs once on Linux; cross-OS
// native build/link and feature execution must remain independently gated.
test("CI: Linux owns shared lint; Windows/macOS retain OS-L1 checks", () => {
  const ci = readWorkflow("ci.yml");
  const job = (id) => ciJob(ci, id);
  const verify = job("verify");
  const mac = job("verify-macos");
  assert.ok(verify.includes("MISE_ENABLE_TOOLS: rust,prek,actionlint,node"),
    "verify lane must activate node for the fmt-check helper");
  assert.ok(verify.includes("mise install --locked rust prek actionlint node\n"),
    "verify lane must install node for the fmt-check helper");
  for (const command of ["mise exec -- prek run --all-files", "mise run fmt-check", "mise run lint-full"]) {
    assert.ok(verify.includes("if: matrix.os == 'ubuntu-latest'\n        run: " + command),
      command + " must be Linux-only");
    assert.ok(!mac.includes("run: " + command), command + " repeated on macOS");
  }
  for (const command of ["mise run check-full", "mise run build-full"]) {
    assert.ok(verify.includes("if: matrix.os == 'windows-latest'\n        run: " + command),
      command + " missing on Windows");
    assert.ok(mac.includes("run: " + command), command + " missing on macOS");
  }
  for (const [matrixJob, macJob, lintTask] of [
    ["ui-gpui-verify", "ui-gpui-verify-macos", "lint-ui-gpui"],
    ["l1-real-verify", "l1-real-verify-macos", "lint-l1-real-plugin"],
  ]) {
    const linuxWindows = job(matrixJob);
    assert.ok(linuxWindows.includes("if: matrix.os == 'ubuntu-latest'\n        run: mise run " + lintTask),
      matrixJob + ": Clippy must be Linux-only");
    assert.ok(!job(macJob).includes("run: mise run " + lintTask),
      macJob + ": duplicate macOS lint");
  }
  assert.ok(job("l1-real-verify").includes("run: mise run check-l1-real-plugin"));
  assert.ok(job("l1-real-verify-macos").includes("run: mise run check-l1-real-plugin"));
  for (const j of ["verify", "verify-macos",
    "ui-gpui-verify", "ui-gpui-verify-macos", "l1-real-verify", "l1-real-verify-macos"]) {
    assert.ok(/\brun: mise run test-/.test(job(j)), j + ": no native test");
  }
});

test("CI: native GPUI stays; retired Web SDK lanes, tasks and packages stay absent", () => {
  const ci = readWorkflow("ci.yml");
  assert.doesNotMatch(ci, /^  ui-verify(?:-macos)?:/m);
  const mise = readFileSync(new URL("../../../mise.toml", import.meta.url), "utf8");
  for (const text of [ci, mise]) {
    assert.doesNotMatch(text, /(?:-ui-webview|ruviform-ui-webview|libwebkit2gtk|libjavascriptcoregtk)/i);
  }
  const retiredUiTask = /(?:install-ui-(?:core|components|viz|binding|guitest)|setup-ui|(?:check|test|build)-ui-(?:headless|components|viz|binding|guitest))\b/;
  assert.doesNotMatch(ci, retiredUiTask);
  assert.doesNotMatch(mise, retiredUiTask);
  for (const pkg of ["core", "components", "viz", "binding", "guitest"]) {
    assert.throws(() => readFileSync(new URL("../../../ui/" + pkg + "/package.json", import.meta.url)), { code: "ENOENT" });
  }
  const retiredNeedles = [
    ["install-ui-", "showcase"],
    ["install-ui-", "browser-", "test"],
    ["install-ui-", "browser-", "chromium"],
    ["check-ui-", "showcase"],
    ["test-ui-", "showcase"],
    ["build-ui-", "showcase"],
    ["check-ui-", "browser-", "test"],
    ["test-ui-", "browser"],
    ["ui-browser-", "evidence-"],
    ["PLAYWRIGHT_", "BROWSERS_PATH"],
    ["ui/", "browser-test"],
    ["ui/", "showcase"],
    ["Install Playwright ", "browser system deps"],
    ["Read Playwright ", "browser version/revision"],
    ["Restore Playwright ", "Chromium cache"],
    ["Prepare Playwright ", "Chromium"],
    ["Validate Playwright ", "Chromium launch"],
    ["Run UI ", "browser tests"],
  ].map((parts) => parts.join(""));
  for (const retired of retiredNeedles) {
    assert.ok(!ci.includes(retired), retired + " returned to ci.yml");
  }
});

test("CI: MSRV install and all four task sets use the workspace minimum", () => {
  const read = (name) => readFileSync(new URL("../../../" + name, import.meta.url), "utf8");
  const minimum = read("Cargo.toml").match(/^rust-version\s*=\s*"(\d+\.\d+(?:\.\d+)?)"/m)?.[1];
  assert.ok(minimum, "missing workspace rust-version");
  const version = minimum.split(".").length === 2 ? minimum + ".0" : minimum;
  const job = ciJob(readWorkflow("ci.yml"), "msrv-verify");
  assert.ok(job.includes("run: mise install rust@" + version + "\n"));
  const mise = read("mise.toml").replaceAll("\r\n", "\n");
  for (const [name, count] of [["ofx", 1], ["ui-test", 1], ["observability", 1], ["io", 2]]) {
    const task = "test-" + name + "-msrv";
    assert.ok(job.includes("run: mise run " + task + "\n"), task);
    const section = mise.split("[tasks." + task + "]\n")[1]?.split("\n[")[0] ?? "";
    const pins = [...section.matchAll(/^mise exec rust@([^ ]+) -- cargo test /gm)];
    assert.deepEqual(pins.map(match => match[1]), Array(count).fill(version), task);
  }
});

test("contract: every Full CI job uses the same unconditional actual-checkout guard; no aggregate", () => {
  const ci = readWorkflow("ci.yml");
  const ids = [...ci.matchAll(/^  ([\w-]+):$/gm)].map((m) => m[1]).slice(ci.split("\njobs:")[0].match(/^  ([\w-]+):$/gm)?.length ?? 0);
  const expanded = [];
  for (const id of ids) {
    const job = ciJob(ci, id);
    const name = /^    name: (.+)$/m.exec(job)[1];
    if (name.includes("matrix.os")) {
      const os = /^        os: \[([^\]]+)\]/m.exec(job)[1].split(",").map((s) => s.trim());
      expanded.push(...os.map((runner) => id + " (" + runner + ")"));
    } else {
      expanded.push(name);
    }
    const start = job.indexOf("      - name: " + CHECKOUT_STEP + "\n");
    assert.ok(start >= 0, id + " checkout guard");
    const guard = job.slice(start).split("\n      - ")[0];
    assert.match(job.slice(0, start), /ref: \$\{\{ github.sha \}\}/);
    // Reject drifting refs and any change to case/empty-SHA/working-directory policy.
    assert.equal(job.split("\n").filter(line => line === "      - name: " + CHECKOUT_STEP).length, 1);
    assert.deepEqual(guard.trimEnd().split("\n").slice(1), [
      "        uses: scarecrow173/actions/actions/verify-checkout@5ba588fb775872704349a9bc9fa64fa353f0e487",
      "        with:",
      "          event-sha: ${{ github.sha }}",
      "          expected-sha: ${{ inputs.expected_sha }}",
    ]);
    assert.doesNotMatch(guard, /\n\s+(?:if|continue-on-error):/);
  }
  assert.deepEqual(expanded.sort(), [...FULL_CI_JOBS].sort());
  assert.match(ciJob(ci, "verify"), /run: mise run test-ci-static/);
  assert.doesNotMatch(ci, /^  ci-summary:|ci-summary-report/m);
});

test("Windows virtual driver validation keeps one opt-in entry with exclusive device and comparison modes", () => {
  const name = "virtual-audio-driver-probe.yml";
  const y = readWorkflow(name);
  assert.doesNotMatch(workflowFiles().join("\n"), /^(upstream-sysvad-comparison|virtual-endpoint-probe|virtual-driver-install-probe)\.yml$/m);
  assert.deepEqual(directTriggers(onBlock(y)), ["workflow_dispatch"]);
  assert.match(y, /^name: virtual-audio-driver-probe\n/m);
  assert.match(y, /default: device\n        options:\n          - device\n          - upstream-comparison/);
  const device = ciJob(y, "probe");
  const comparison = ciJob(y, "compare");
  assert.match(device, /^    if: \$\{\{ \(inputs\.mode \|\| 'device'\) == 'device' \}\}$/m);
  assert.match(comparison, /^    if: \$\{\{ inputs\.mode == 'upstream-comparison' \}\}$/m);
  assert.doesNotMatch(device, /Invoke-UpstreamSysVadComparison|Invoke-RvfCpalControlLeg/);
  assert.match(device, /timeout-minutes: 90/);
  assert.match(comparison, /timeout-minutes: 120/);
  assert.match(device, /virtual-audio-driver-probe-\$\{\{ matrix\.os \}\}-attempt-/);
  assert.match(comparison, /upstream-sysvad-comparison-\$\{\{ matrix\.os \}\}-attempt-/);
  assert.match(comparison, /- name: Upload comparison evidence\n        if: always\(\)/);
  assert.match(comparison, /rf1118-\$env:GITHUB_RUN_ID-\$env:GITHUB_RUN_ATTEMPT/);
  assert.ok(comparison.indexOf("Invoke-RvfCpalControlLeg.ps1") < comparison.indexOf("Get-RvfSysVadHandoff"));
  assert.ok(comparison.indexOf("-Stage upstream-sysvad-comparison -Status not_run") < comparison.indexOf("Invoke-UpstreamSysVadComparison.ps1"));
  assert.match(comparison, /if \(\$decision\.contract_error\) \{ exit 2 \}\n            exit 0/);
  assert.ok(comparison.indexOf("Get-RvfSysVadResidue") < comparison.indexOf("Invoke-UpstreamSysVadComparison.ps1"));
  assert.match(comparison, /if \(-not \$decision\.ready -or \$observation\.status -cne 'clear'\)/);
  assert.match(comparison, /rvf-control-evidence\/post-unprovision-residue\.json/);
  assert.match(comparison, /Get-RvfUpstreamCleanupObservation/);
});
