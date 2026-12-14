import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { check } from "../rf628-run.mjs";

const script = fileURLToPath(new URL("../rf628-run.mjs", import.meta.url));
const log = (n = 1, p = n, f = 0, i = 0, m = 0, k = 0) =>
  "running " + n + (n === 1 ? " test" : " tests") + "\n" +
  "test result: ok. " + p + " passed; " + f + " failed; " + i +
  " ignored; " + m + " measured; " + k + " filtered out; finished in 0.00s";

async function verify(parts, expected) {
  const bytes = parts.map((p) => Buffer.from(p));
  const out = [];
  assert.equal(await check(bytes, { write(b) { out.push(Buffer.from(b)); return true; } }), expected);
  assert.deepEqual(Buffer.concat(out), Buffer.concat(bytes));
}

test("RF628: one, many, CR/LF in distinct chunks, final line without newline", async () => {
  await verify([log()], true);
  await verify([log(2) + "\n"], true);
  await verify(["running 2 tests\r", "\n", log(2).split("\n")[1] + "\r", "\n"], true);
  await verify([log().replace(" finished in 0.00s", "")], true);
});

test("RF628: counts, truncation, duplicates, ordering and malformed summaries", async () => {
  for (const input of ["", log(0), log(0, 0, 0, 0, 0, 39), log(1, 0, 0, 1),
    log(2, 1, 0, 1), log(2, 1, 1), log(2, 1, 0, 0, 1), log(1, 1, 0, 0, 0, 1),
    log(2, 1), log(2 ** 53), "running 1 test", log().split("\n")[1],
    log() + "\n" + log(), log() + "\n" + log().split("\n")[1],
    log().split("\n").reverse().join("\n"), log() + " ignored", log() + "\nrunning 1 test",
    log().replace("ok.", "FAILED.")]) await verify([input], false);
});

test("RF628: 64KiB is a byte limit; reject overflow but continue forwarding", async () => {
  const line = "あ".repeat(21845) + "x";
  await verify([line, "\n", log()], true);
  await verify([line, "x\n", log()], false);
});

test("RF628: consumer failure or missing producer cannot be masked by validator", (t) => {
  if (process.platform === "win32") return t.skip("workflow uses Bash on Linux");
  const run = (producer, input = log()) => spawnSync("bash", ["-o", "pipefail", "-c",
    producer + ' | "$1" "$2"', "rf628", process.execPath, script], { encoding: "utf8", input });
  const ok = run("cat");
  assert.equal(ok.status, 0);
  assert.equal(ok.stdout, log());
  assert.equal(run("(cat; exit 42)").status, 42);
  assert.notEqual(run("rf628_test_absent_cmd").status, 0);
  const empty = run("cat", log(0));
  assert.equal(empty.status, 1);
  assert.equal(empty.stderr.trim(), "RF628: 必要な実行証拠なし");
});
