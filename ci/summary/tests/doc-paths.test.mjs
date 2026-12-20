import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { mkdtempInTestTmp } from "../../../tools/test-tmp.mjs";
import test from "node:test";

const guard = ["-c", "alias.guard-docs=!bash ci/check-doc-paths.sh", "guard-docs"];

function fixture(t) {
  const cwd = mkdtempInTestTmp("rf-doc-paths-");
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env };
  for (const key of ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"]) {
    delete env[key];
  }
  const options = { cwd, env, encoding: "utf8" };
  const git = (...args) => execFileSync("git", args, options);
  git("init", "-q");
  mkdirSync(join(cwd, "ci"));
  copyFileSync(new URL("../../check-doc-paths.sh", import.meta.url), join(cwd, "ci/check-doc-paths.sh"));
  const write = (path) => {
    mkdirSync(dirname(join(cwd, path)), { recursive: true });
    writeFileSync(join(cwd, path), "fixture\n");
  };
  const check = () => spawnSync("git", guard, options);
  return { git, write, check, cwd };
}

for (const path of [
  "notes/implementation-plans/story.md", "docs/ARCHIVE-2027/x", "plans/a.md", "docs/archive/a.zip", "Docs/PlAnS/notes.json", "notes/Archived/shot.png",
  "docs/計画/a.md", ".agents/アーカイブ/shot.png", "docs/roadmaps/a.md", "docs/archive_2026-12/a.json",
  ".agents/tasks/fix.md", "docs/実装計画/next.md", "notes/plans-20261214/d.md",
  "a space/.planning/note", "crates/my-lib/src/plan/note.md", ".agents/ARCHIVES/file",
]) {
  test("reject tracked " + path, (t) => {
    const { git, write, check } = fixture(t);
    write(path);
    assert.equal(check().status, 0, "untracked files are not in scope");
    git("add", "--", path);
    const result = check();
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Keep plans and archives out of Git/);
    git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "fixture");
    assert.equal(check().status, 1, "committed violations fail on a clean checkout");
    git("rm", "--cached", "-q", "--", path);
    assert.equal(check().status, 0, "staged removal is enough");
  });
}

test("allows source modules and similar names but detects a staged rename", (t) => {
  const { git, write, check, cwd } = fixture(t);
  for (const path of ["crates/io/src/archive/mod.rs", "ui/core/src/plan/a.ts", "docs/planet/plan.md", "crates/task/src/tasks/mod.rs", "docs/計画法/a.md", "ui/example/src/roadmap/x.ts"]) {
    write(path);
    git("add", "--", path);
  }
  assert.equal(check().status, 0);
  mkdirSync(join(cwd, "docs/plan"));
  git("mv", "docs/planet/plan.md", "docs/plan/note.md");
  assert.equal(check().status, 1);
});

test("rejects tracked run output even if forced; permits real test fixtures", (t) => {
  const { git, write, check } = fixture(t);
  for (const path of ["ci/fixtures/input.jsonl", "crates/a/src/evidence/mod.rs"]) {
    write(path);
    git("add", "--", path);
  }
  assert.equal(check().status, 0);
  for (const path of ["evidence/run.jsonl", "Evidence/screen.png"]) {
    write(path);
    assert.equal(check().status, 0);
    git("add", "-f", "--", path);
    const result = check();
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Keep generated evidence out of Git/);
    git("rm", "--cached", "-q", "--", path);
    assert.equal(check().status, 0);
  }
});
