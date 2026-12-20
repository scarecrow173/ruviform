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
import { startFullCompilerCache } from "../../compiler-cache.mjs";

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
  assert.match(pr, /MISE_ENABLE_TOOLS: .*rust,sccache.*rust/);
  assert.match(pr, /install_args: --locked .*rust sccache.*rust/);
  assert.doesNotMatch(pr, /RUSTC_WRAPPER: sccache/);
  assert.match(pr, /uses: scarecrow173\/actions\/actions\/setup-gpui-linux-deps@[0-9a-f]{40}\n        with:\n          profile: build/);
  assert.match(pr, /binutils lld libasound2-dev libudev-dev/);
  assert.doesNotMatch(pr, /\b(?:SCCACHE_CACHE_SIZE|secrets|track-ci|workflow_dispatch|pull_request_target)\b/);
  assert.doesNotMatch(pr, /uses: actions\/cache(?:@|\/save@)/);
  const start = pr.indexOf("      - name: Start compiler cache");
  const end = pr.indexOf("      - name: Strict Clippy", start);
  assert.ok(start >= 0 && end > start);
  const daemon = pr.slice(start, end);
  const credential = /ACTIONS_RUNTIME_TOKEN|ACTIONS_RESULTS_URL|SCCACHE_GHA_RW_MODE/;
  assert.doesNotMatch(pr.slice(0, start) + pr.slice(end), credential);
  assert.match(daemon, /SCCACHE_GHA_VERSION: 'ruviform-v1-Linux'/);
  assert.match(daemon, /SCCACHE_GHA_RW_MODE: 'READ_ONLY'/);
  assert.match(daemon, /\['--start-server'\], \{ env: daemonEnv,/);
  assert.doesNotMatch(daemon, /core\.exportVariable\((?!'(?:PR_SCCACHE_REMOTE|RUSTC_WRAPPER)')/);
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

test("PR sccache passes credentials only to a verified read-only daemon", async () => {
  const pr = readWorkflow(PR_FAST_CHECK);
  const script = pr.split(/\n      - name: /).find((b) => b.startsWith("Start compiler cache\n"))
    .split("          script: |\n")[1].replace(/^ {12}/gm, "");
  const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
  const execute = new AsyncFunction("core", "process", "require", script);
  async function simulate(token, mode, { startupFails = false, trustPath = "/verified/checkout" } = {}) {
    const calls = [], exports = [], failures = [], warnings = [];
    const core = {
      exportVariable: (...args) => exports.push(args),
      setFailed: (reason) => failures.push(reason),
      warning: (reason) => warnings.push(reason),
      info() {},
    };
    let activeMode = null, remoteActive = false;
    const run = async (bin, args, options) => {
      calls.push({ bin, args, options });
      assert.ok(options.env, "all subprocesses require explicit env");
      if (bin === "mise") {
        if (options.env.MISE_TRUSTED_CONFIG_PATHS !== "/verified/checkout") throw new Error("mise config not trusted");
        return { stdout: "/trusted/mise/sccache\n" };
      }
      assert.ok(!("MISE_TRUSTED_CONFIG_PATHS" in options.env));
      if (args[0] === "--start-server") {
        remoteActive = Boolean(options.env.ACTIONS_RUNTIME_TOKEN);
        activeMode = remoteActive ? mode : "ReadWrite";
        if (remoteActive && startupFails) throw new Error("simulated partial startup");
      }
      if (args[0] === "--stop-server") {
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
      HOME: "/ephemeral/runner",
      GITHUB_WORKSPACE: "/verified/checkout",
      MISE_TRUSTED_CONFIG_PATHS: trustPath,
      UNRELATED_SECRET: "not-forwarded",
    };
    await execute(core, { env }, (name) => {
      if (name === "node:child_process") return { execFile: run };
      if (name === "node:util") return { promisify: (f) => f };
      if (name === "node:path") return { isAbsolute: (path) => path.startsWith("/") };
      throw new Error("unexpected import: " + name);
    });
    for (const { args, options } of calls) {
      if (args[0] !== "--start-server") assert.ok(!("ACTIONS_RUNTIME_TOKEN" in options.env));
      assert.ok(!("UNRELATED_SECRET" in options.env));
    }
    return { calls, exports, failures, warnings };
  }

  await assert.rejects(simulate("fixture-token", "ReadOnly", { trustPath: "/unrelated/config" }), /mise config not trusted/);
  const wrapper = ["RUSTC_WRAPPER", "/trusted/mise/sccache"];
  const remote = await simulate("fixture-token", "ReadOnly");
  assert.deepEqual(remote.failures, []);
  assert.deepEqual(remote.exports, [wrapper, ["PR_SCCACHE_REMOTE", "1"]]);
  const start = remote.calls.find((call) => call.args[0] === "--start-server");
  assert.equal(start.bin, wrapper[1]);
  assert.equal(start.options.env.ACTIONS_RUNTIME_TOKEN, "fixture-token");
  assert.equal(start.options.env.SCCACHE_GHA_RW_MODE, "READ_ONLY");

  const unavailable = await simulate(undefined, "ReadOnly");
  assert.equal(unavailable.warnings.length, 1);
  assert.ok(!unavailable.calls.some((call) => call.args[0] === "--start-server"));
  assert.deepEqual(unavailable.exports, [wrapper]);

  const badMode = await simulate("fixture-token", "ReadWrite");
  assert.equal(badMode.failures.length, 1);
  assert.deepEqual(badMode.exports, []);
  assert.ok(badMode.calls.some((call) => call.args[0] === "--stop-server"));

  const fallback = await simulate("fixture-token", "ReadOnly", { startupFails: true });
  assert.deepEqual(fallback.exports, [wrapper]);
  assert.deepEqual(fallback.failures, []);
  assert.equal(fallback.warnings.length, 1);
  assert.deepEqual(fallback.calls.filter((c) => c.args[0] === "--start-server").map((c) => Boolean(c.options.env.ACTIONS_RUNTIME_TOKEN)), [true, false]);
});

test("Full cache selects only trusted dispatch/main and preserves V2", async () => {
  const calls = [], exported = new Map();
  const core = { exportVariable: (key, value) => exported.set(key, value), info() {} };
  const env = {
    GITHUB_EVENT_NAME: "workflow_dispatch",
    GITHUB_REF: "refs/heads/main",
    RUNNER_OS: "Linux",
    ACTIONS_RESULTS_URL: "https://example.invalid/cache/",
    ACTIONS_RUNTIME_TOKEN: "fixture-token",
  };
  const run = async (bin, args) => {
    calls.push([bin, args]);
    return { stdout: "/trusted/mise/sccache\n" };
  };
  for (const bad of [
    { GITHUB_REF: "refs/tags/main" }, { GITHUB_REF: "refs/heads/debug" },
    { GITHUB_EVENT_NAME: "pull_request" }, { CI_SCCACHE_DISABLE: "1" },
  ]) {
    await startFullCompilerCache(core, { env: { ...env, ...bad }, run });
  }
  assert.deepEqual(calls, []);
  assert.equal(exported.size, 0);
  await startFullCompilerCache(core, { env, run });
  assert.deepEqual(calls, [["mise", ["which", "sccache"]], ["/trusted/mise/sccache", ["--version"]]]);
  assert.equal(exported.get("RUSTC_WRAPPER"), "/trusted/mise/sccache");
  assert.equal(exported.get("ACTIONS_CACHE_SERVICE_V2"), "on");
  assert.equal(exported.get("SCCACHE_GHA_VERSION"), "ruviform-v1-Linux");
  exported.clear();
  await startFullCompilerCache(core, { env: { ...env, ACTIONS_RUNTIME_TOKEN: "" }, run });
  assert.deepEqual([...exported.keys()], ["RUSTC_WRAPPER"]);
});

test("one standard locked mise setup per job, with cache producers only in main verify", () => {
  const main = "github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main'";
  const key = "mise-ci-v1-{{platform}}-" + "$" + "{{ hashFiles('mise.toml', 'mise.lock', 'mise.ci.toml', 'mise.ci.lock') }}";
  for (const filename of ["ci.yml", PR_FAST_CHECK, "daily-ci.yml"]) {
    const workflow = readWorkflow(filename);
    assert.doesNotMatch(workflow, /mozilla-actions\/sccache-action|mise_dir:|cache_key_prefix:|cache_save_post:|add_shims_to_path:|mise trust|run: mise install/);
    for (const job of workflow.split("\njobs:\n")[1].split(/(?=\n  [\w-]+:\n)/).filter((j) => j.includes("\n    steps:\n"))) {
      const steps = job.split(/\n      - name: /).slice(1);
      const setup = steps.filter((b) => b.includes("uses: jdx/mise-action@"));
      const guard = steps.findIndex((b) => b.includes("actions/verify-checkout@"));
      assert.equal(setup.length, 1);
      assert.ok(guard >= 0);
      assert.equal(steps[guard + 1], setup[0], "locked action must immediately follow checkout proof");
      assert.match(setup[0], /jdx\/mise-action@[0-9a-f]{40}/);
      assert.match(setup[0], /install: true\n          install_args: --locked /);
      assert.ok(setup[0].includes(key), "same root/CI lock inputs and runner-aware key");
      const write = filename === "ci.yml" && /^\s*(?:verify|verify-macos):/.test(job);
      assert.ok(setup[0].includes("cache_save: " + (write ? "$" + "{{ " + main + " }}" : "false")));
      assert.doesNotMatch(setup[0], /continue-on-error:/);
    }
  }
  const ci = readWorkflow("ci.yml");
  const starts = ci.split(/\n      - name: /).filter((b) => b.startsWith("Start compiler cache\n"));
  assert.equal(starts.length, 5);
  for (const start of starts) {
    assert.ok(start.includes("if: " + main + " && vars.CI_SCCACHE_DISABLE != '1'"));
    assert.match(start, /continue-on-error: true/);
    assert.match(start, /ci\/compiler-cache\.mjs/);
  }
  const reader = readWorkflow(PR_FAST_CHECK).split(/\n      - name: /).find((b) => b.startsWith("Start compiler cache\n"));
  assert.match(reader, /if: vars\.CI_SCCACHE_DISABLE != '1'/);
  assert.match(reader, /continue-on-error: true/);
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
  assert.ok(verify.includes("rust,sccache,prek,actionlint,node"),
    "verify lane must activate node for the fmt-check helper");
  assert.ok(verify.includes("rust sccache prek actionlint node"),
    "verify lane must install node for the fmt-check helper");
  for (const command of ["prek run --all-files", "mise run fmt-check", "mise run lint-full"]) {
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
  assert.ok(job.includes("install_args: --locked rust@" + version + "\n"));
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
