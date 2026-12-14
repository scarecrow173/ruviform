// Validate one pretty libtest stream, not a Cargo exit status or an oracle value.
import { once } from "node:events";
import { pathToFileURL } from "node:url";

const running = /^running (\d+) tests?$/;
const summary = /^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;(?: finished in \d+(?:\.\d+)?s)?$/;
const limit = 64 * 1024;

export async function check(input, output) {
  const line = Buffer.alloc(limit);
  let size = 0, invalid = false, count = null, done = false;
  function flush() {
    const text = line.toString("utf8", 0, size).replace(/\r$/, "");
    size = 0;
    if (text.startsWith("running ")) {
      const n = running.exec(text);
      if (count !== null || !n) invalid = true;
      else {
        count = Number(n[1]);
        if (!Number.isSafeInteger(count) || count <= 0) invalid = true;
      }
    } else if (text.startsWith("test result:")) {
      const result = summary.exec(text);
      if (!result || done || count === null) invalid = true;
      else {
        const [p, f, i, m, k] = result.slice(1).map(Number);
        if (p !== count || f !== 0 || i !== 0 || m !== 0 || k !== 0) invalid = true;
      }
      done = true;
    }
  }
  for await (const chunk of input) {
    if (!output.write(chunk)) await once(output, "drain");
    for (const byte of chunk) {
      if (byte === 10) flush();
      else if (size < limit) line[size++] = byte;
      else invalid = true;
    }
  }
  if (size) flush();
  return done && !invalid;
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  if (!await check(process.stdin, process.stdout).catch(() => false)) {
    console.error("RF628: 必要な実行証拠なし");
    process.exitCode = 1;
  }
}
