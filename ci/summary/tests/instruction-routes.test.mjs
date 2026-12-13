import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { posix as path } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const read = (p) => readFileSync(path.join(root, p), "utf8");

test("agent router stays thin and does not duplicate the workspace inventory", () => {
  assert.ok(Buffer.byteLength(read("AGENTS.md")) <= 2048);
  for (const file of ["AGENTS.md", "README.md", "crates/README.md"]) {
    assert.doesNotMatch(read(file), /(?:現行(?:ワークスペースは)?|計)\s*\d+\s*(?:crate|クレート)/i, file);
  }
});

test("reachable local links lead to rules, decisions and verification recipes", () => {
  const reachable = new Set(["README.md", "AGENTS.md"]);
  for (const source of reachable) {
    if (!source.endsWith(".md")) continue;
    for (const [, href] of read(source).matchAll(/\]\(([^)\s<>"]+)\)/g)) {
      if (/^(?:[a-z]+:|#|\/)/i.test(href)) continue;
      const target = path.join(path.dirname(source), decodeURIComponent(href.split(/[?#]/)[0]));
      assert.ok(!target.startsWith("../"), source + ": " + href);
      const full = path.join(root, target);
      assert.ok(existsSync(full), source + ": " + href);
      if (statSync(full).isDirectory()) {
        if (existsSync(path.join(full, "README.md"))) reachable.add(path.join(target, "README.md"));
      } else {
        reachable.add(target);
      }
    }
  }
  for (const name of ["POLICIES.md", "docs/specs/formal-verification.md", "ci/check-doc-paths.sh"]) {
    assert.ok(reachable.has(name), name);
  }
  for (const dir of ["docs", ".agents/skills/verify-ruviform"]) {
    for (const file of readdirSync(path.join(root, dir), { recursive: true })) {
      const local = path.join(dir, file.replaceAll("\\", "/"));
      if (!local.endsWith(".md")) continue;
      if (local.startsWith("docs/adr/") || dir !== "docs" ||
          /(?:policy|rules?|glossary|guidelines?|dictionary|用語集)/i.test(path.basename(local))) {
        assert.ok(reachable.has(local), local + " has no route from README.md or AGENTS.md");
      }
    }
  }
});
