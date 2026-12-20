// Shared node-side test fixture root. Mirrors ruviform-test-support:
// RUVIFORM_TEST_TMP wins when non-empty, otherwise os.tmpdir() is used.
import { mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

export function testTmpDir() {
  const configured = process.env.RUVIFORM_TEST_TMP;
  const root = configured ? resolve(configured) : tmpdir();
  mkdirSync(root, { recursive: true });
  return root;
}

export function testTmpPath(...segments) {
  return join(testTmpDir(), ...segments);
}

export function mkdtempInTestTmp(prefix) {
  return mkdtempSync(join(testTmpDir(), prefix));
}
