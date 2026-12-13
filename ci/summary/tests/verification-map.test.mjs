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
