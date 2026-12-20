import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import test from "node:test";

const base = new URL("../../../.agents/skills/verify-ruviform/features/", import.meta.url);
const read = (file) => readFileSync(new URL(file, base), "utf8").replaceAll("\r\n", "\n");

function checkMap(index, entries) {
  const links = [...index.matchAll(/\]\(\.\/([^/()]+\.md)\)/g)].map((match) => match[1]);
  assert.ok(entries.size, "empty feature map");
  assert.deepEqual(links.sort(), [...entries.keys()].sort(), "missing, extra or duplicate feature link");
  for (const [file, text] of entries) {
    const [intro, ...sections] = text.split(/^## /m);
    assert.match(intro.trim(), /^# [^\n]+\n\n[^#\s]/, file);
    assert.equal([...text.matchAll(/^# /gm)].length, 1, file);
    assert.equal(sections.length, 4, file);
    assert.match(sections[0], /^Sub-features\n\s*\S/, file);
    assert.match(sections[1], /^How to get to it \(user POV\)\n\s*\S/, file);
    assert.match(sections[2], /^Driving it with \S[^\n]*\n\s*Preconditions:\s*\S/, file);
    assert.match(sections[3], /^Gotchas\n\s*\S/, file);
  }
}

test("verify-ruviform: all feature recipes are linked and navigable", () => {
  const files = readdirSync(base).filter((p) => p !== "README.md" && p.endsWith(".md"));
  const entries = new Map(files.map((file) => [file, read(file)]));
  const index = read("README.md");
  checkMap(index, entries);
  const [file, recipe] = entries.entries().next().value;
  for (const broken of [index.replace("(./" + file + ")", "(./missing.md)"), index + "\n[x](./" + file + ")"]) {
    assert.throws(() => checkMap(broken, entries));
  }
  for (const token of ["# ", "## Sub-features", "## How to get to it", "## Driving it with", "Preconditions:", "## Gotchas"]) {
    const changed = new Map(entries);
    changed.set(file, recipe.replace(token, ""));
    assert.throws(() => checkMap(index, changed), token);
  }
});

// The recipes point to mise rather than maintaining copies of cargo argv.
// These two sets of selectors are literal, single-line entries in mise.toml.
const mise = read("../../../../mise.toml");

function verifyRoutes(config, docs) {
  const tasks = new Map();
  for (const block of config.split(/(?=^\[tasks\.)/m)) {
    const name = /^\[tasks\.([\w-]+)\]$/m.exec(block)?.[1];
    if (name) tasks.set(name, block.split("\n"));
  }
  for (const [file, text] of docs) {
    const commands = [...text.matchAll(/`(?:mise\s+run\s+([\w-]+)(?=[\s`])|((?:check|test|bench)-[\w-]+)`)/g)];
    assert.ok(commands.length, file + ": missing task reference");
    for (const [, explicit, short] of commands) {
      const task = explicit ?? short;
      assert.ok(tasks.has(task), file + ": unknown task " + task);
    }
  }
  for (const [lane, target] of Object.entries({
    "test-ui-driver-contract": "driver_contract", "test-ui-component-view": "component_view",
    "test-ui-parity": "driver_parity", "test-ui-native-slot": "native_slot_contract",
  })) {
    const command = "cargo test -p ruviform-ui-test --test " + target;
    assert.ok(tasks.get(lane)?.some((line) => line.trim() === command || line.trim() === 'run = "' + command + '"'), lane);
    assert.ok(read("../../../../crates/ruviform-ui-test/tests/" + target + ".rs").length, target);
  }
  const windowed = tasks.get("test-ui-windowed-uitest");
  assert.ok(windowed?.includes('env = { RVF_WINDOWED_UITEST = "1" }'), "explicit opt-in required");
  const windowedCommand = "cargo test -p ruviform-ui-gpui --features uitest --test windowed_uitest -- --ignored --test-threads=1";
  assert.ok(windowed.some((line) => line.trim() === windowedCommand || line.trim() === 'run = "' + windowedCommand + '"'),
    "windowed selector must actually run ignored tests serially");
  const dock = docs.get("plugin-dock-real.md");
  assert.match(dock, /real_catalog\.rs\)/);
  assert.doesNotMatch(dock + "\n" + docs.get("README.md"),
    /\b\d+\s+(?:catalog cases|real-window dock cases|`case` rows)/i, "do not duplicate catalog size");
  const recipe = docs.get("windowed-uitest.md");
  assert.match(recipe, /mise run test-ui-windowed-uitest/);
  assert.doesNotMatch(recipe, /cargo\s+test\b|test body is a no-op/, "obsolete windowed recipe");
}

test("verification recipes name real tasks; driver-lab and windowed selectors stay executable", () => {
  const files = ["../SKILL.md", ...readdirSync(base).filter(file => file.endsWith(".md"))];
  const docs = new Map(files.map(file => [file, read(file)]));
  verifyRoutes(mise, docs);
  for (const [from, to] of [
    ["--test windowed_uitest -- --ignored", "--test windowed_uitest --"],
    ["--ignored --test-threads=1", "--ignored --test-threads=2"],
    ['env = { RVF_WINDOWED_UITEST = "1" }', 'env = { RVF_WINDOWED_UITEST = "0" }'],
    ["cargo test -p ruviform-ui-test --test driver_contract", "cargo test -p ruviform-ui-test --test driver_parity"],
    ["[tasks.test-ui-plugin-dock-real-headless]", "[tasks.unrelated]"],
  ]) {
    assert.throws(() => verifyRoutes(mise.replaceAll(from, to), docs), from);
  }
  const stale = new Map(docs);
  stale.set("plugin-dock-real.md", stale.get("plugin-dock-real.md") + "\n22 catalog cases");
  assert.throws(() => verifyRoutes(mise, stale), /catalog size/);
  for (const bad of ["`mise run\n missing-task`", "`test-ui-stale`", "`cargo test -p ruviform-ui-gpui`"]) {
    const changed = new Map(docs);
    changed.set("windowed-uitest.md", changed.get("windowed-uitest.md") + "\n" + bad);
    assert.throws(() => verifyRoutes(mise, changed), bad);
  }
});
