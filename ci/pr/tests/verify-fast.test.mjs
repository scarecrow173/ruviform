import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { mkdtempInTestTmp } from "../../../tools/test-tmp.mjs";

const script = fileURLToPath(new URL("../verify-fast.sh", import.meta.url));

function run(t, env) {
  const dir = mkdtempInTestTmp("pr-command-");
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const log = join(dir, "argv");
  writeFileSync(log, "");
  writeFileSync(join(dir, "mise"), '#!/bin/bash\nprintf "%s\\n" "mise $*" >> "$VERIFY_ARGV"\nexit "${VERIFY_FMT_STATUS:-0}"\n', {mode: 0o755});
  writeFileSync(join(dir, "cargo"), '#!/bin/bash\nprintf "%s\\n" "cargo $*" >> "$VERIFY_ARGV"\n', {mode: 0o755});
  writeFileSync(join(dir, "nm"), '#!/bin/bash\nprintf "%s\\n" "nm $*" >> "$VERIFY_ARGV"\nprintf "%s\\n" "T clap_entry" "T GetPluginFactory"\n', {mode: 0o755});
  writeFileSync(join(dir, "uname"), '#!/bin/bash\nprintf "%s\n" "$VERIFY_TEST_OS"\n', {mode: 0o755});
  const result = spawnSync("bash", [script], {
    env: {...process.env, GITHUB_ACTIONS: "false", VERIFY_TEST_OS: "Linux", ...env, PATH: dir + ":" + process.env.PATH, VERIFY_ARGV: log, CARGO_TARGET_DIR: "target"},
    encoding: "utf8",
  });
  return {result, calls: readFileSync(log, "utf8").split("\n").filter(Boolean)};
}

test("full retains SDK lint, four ABI symbol probes and all established tests", (t) => {
  const {result, calls} = run(t, {VERIFY_MODE: "full"});
  assert.equal(result.status, 0, result.stderr);
  assert.equal(calls[0], "mise run fmt-check");
  assert.match(calls[1], /cargo clippy --locked --workspace --all-targets --profile ci --features .*ruviform\/plugin-clap.*ruviform-ui-gpui\/gpui.* -- -D warnings$/);
  assert.equal(calls.filter(v => v.startsWith("nm ")).length, 4);
  assert.ok(calls.includes("cargo nextest run --locked --workspace --lib --cargo-profile ci --no-tests=fail"));
  assert.ok(calls.includes("cargo test --locked --workspace --doc --profile ci"));
});

test("formatting failure stops verification before Cargo", (t) => {
  const {result, calls} = run(t, {VERIFY_MODE: "full", VERIFY_FMT_STATUS: "17"});
  assert.equal(result.status, 17, result.stderr);
  assert.deepEqual(calls, ["mise run fmt-check"]);
});

test("retired and unknown verification modes fail before invoking Cargo", (t) => {
  for (const mode of ["mq-full", "unknown"]) {
    const {result, calls} = run(t, {VERIFY_MODE: mode});
    assert.equal(result.status, 2);
    assert.match(result.stderr, /Unknown verification mode/);
    assert.deepEqual(calls, []);
  }
});

test("adaptive verification runs only selected package test/lint args and keeps needed features", (t) => {
  const {result, calls} = run(t, {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "-p ruviform-video-proc -p ruviform-io-symphonia", NEED_PLUGIN_ABI: "false"});
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(calls, [
    "mise run fmt-check",
    "cargo clippy --locked -p ruviform-video-proc -p ruviform-io-symphonia --all-targets --profile ci --features ruviform-io-symphonia/mp4,ruviform-io-symphonia/aac -- -D warnings",
    "cargo nextest run --locked -p ruviform-video-proc -p ruviform-io-symphonia --cargo-profile ci --no-tests=fail --features ruviform-io-symphonia/mp4,ruviform-io-symphonia/aac",
  ]);
});

test("invalid adaptive scope fails before invoking Cargo; plugin adaptive keeps actual links", (t) => {
  const bad = run(t, {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "--workspace", NEED_PLUGIN_ABI: "true"});
  assert.equal(bad.result.status, 2);
  assert.equal(bad.calls.length, 0);
  const ok = run(t, {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "-p ruviform-plugin-clap", NEED_PLUGIN_ABI: "true"});
  assert.equal(ok.result.status, 0, ok.result.stderr);
  assert.equal(ok.calls.filter(v => v.startsWith("nm ")).length, 4);
  assert.ok(ok.calls.includes("cargo nextest run --locked -p ruviform-plugin-clap --cargo-profile ci --no-tests=fail --features ruviform-plugin-clap/host"));
});

test("adaptive plugin-host builds both export runners before running integration targets", (t) => {
  const runner = "cargo build --locked --profile ci -p ruviform-plugin-export --bin ruviform-plugin-l1-runner --bin ruviform-plugin-l1-video-runner";
  const adaptive = run(t, {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "-p ruviform-plugin-host -p ruviform-plugin-clap", NEED_PLUGIN_ABI: "true"});
  assert.equal(adaptive.result.status, 0, adaptive.result.stderr);
  const runIndex = adaptive.calls.findIndex(v => v.startsWith("cargo nextest run "));
  const buildIndex = adaptive.calls.indexOf(runner);
  assert.ok(buildIndex >= 0 && buildIndex < runIndex, adaptive.calls.join(", "));
  const onlyClap = run(t, {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "-p ruviform-plugin-clap", NEED_PLUGIN_ABI: "true"});
  assert.equal(onlyClap.result.status, 0, onlyClap.result.stderr);
  assert.ok(!onlyClap.calls.includes(runner));
  assert.ok(!run(t, {VERIFY_MODE: "full"}).calls.includes(runner));
});

test("non-Linux local preflight retains native builds but never reports Linux ELF inspection", (t) => {
  const config = {VERIFY_MODE: "adaptive", PACKAGE_ARGS: "-p ruviform-plugin-clap", NEED_PLUGIN_ABI: "true",
    RVF_PREFLIGHT_LOCAL: "1", VERIFY_TEST_OS: "MINGW64_NT"};
  const local = run(t, config);
  assert.equal(local.result.status, 0);
  assert.equal(local.calls.filter(v => v.startsWith("cargo build --locked")).length, 2);
  assert.equal(local.calls.filter(v => v.startsWith("nm ")).length, 0);
  assert.match(local.result.stdout, /Linux ELF ABI export inspection: NotRun/);
  const hosted = run(t, {...config, GITHUB_ACTIONS: "true"});
  assert.equal(hosted.result.status, 0);
  assert.equal(hosted.calls.filter(v => v.startsWith("nm ")).length, 4);
});
