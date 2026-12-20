import assert from "node:assert/strict";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { mkdtempInTestTmp, testTmpDir, testTmpPath } from "./test-tmp.mjs";

function withEnv(value, body) {
  const original = process.env.RUVIFORM_TEST_TMP;
  try {
    if (value === undefined) {
      delete process.env.RUVIFORM_TEST_TMP;
    } else {
      process.env.RUVIFORM_TEST_TMP = value;
    }
    return body();
  } finally {
    if (original === undefined) {
      delete process.env.RUVIFORM_TEST_TMP;
    } else {
      process.env.RUVIFORM_TEST_TMP = original;
    }
  }
}

test("node helper falls back to os tmpdir when unset or empty", () => {
  withEnv(undefined, () => assert.equal(testTmpDir(), tmpdir()));
  withEnv("", () => assert.equal(testTmpDir(), tmpdir()));
});

test("node helper recursively creates a fresh configured root", () => {
  withEnv(undefined, () => {
    const outer = join(testTmpDir(), `rf-node-helper-${process.pid}-${Date.now()}`);
    mkdirSync(outer, { recursive: true });
    const configured = join(outer, "nested", "root");
    try {
      withEnv(configured, () => {
        assert.equal(testTmpDir(), resolve(configured));
        assert.ok(existsSync(configured));
        writeFileSync(testTmpPath("fixture.txt"), "fixture");
        assert.ok(existsSync(join(configured, "fixture.txt")));
      });
    } finally {
      rmSync(outer, { recursive: true, force: true });
    }
  });
});

test("node helper resolves relative configured roots against the process cwd", () => {
  const relative = join("target", `rf-node-relative-${process.pid}-${Date.now()}`);
  const absolute = resolve(relative);
  try {
    withEnv(relative, () => {
      assert.equal(testTmpDir(), absolute);
      assert.ok(existsSync(absolute));
    });
  } finally {
    rmSync(absolute, { recursive: true, force: true });
  }
});

test("node mkdtemp helper creates prefixed dirs under the configured root", () => {
  const outer = join(testTmpDir(), `rf-node-mkdtemp-${process.pid}-${Date.now()}`);
  mkdirSync(outer, { recursive: true });
  try {
    withEnv(outer, () => {
      const dir = mkdtempInTestTmp("rf-node-");
      assert.equal(resolve(dir).startsWith(resolve(outer)), true);
      assert.ok(existsSync(dir));
    });
  } finally {
    rmSync(outer, { recursive: true, force: true });
  }
});
