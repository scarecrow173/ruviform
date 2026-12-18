// RF #1242: strict checks for the native trial. Do not coerce absent metrics to zero.
import { createReadStream } from 'node:fs';
import { lstat } from 'node:fs/promises';
import { createInterface } from 'node:readline';

export const arms = ['closed', 'floating', 'composed', 'resize', 'keys', 'closed2', 'floating2', 'pair'];
export const two = arm => ['closed2', 'floating2', 'pair'].includes(arm);
export const positive = n => Number.isSafeInteger(n) && n > 0;
export const natural = n => Number.isSafeInteger(n) && n >= 0;
export const IMDT_KEYBOARD = 1;
export const IMDT_MOUSE = 2;
export const inputDeviceType = wm =>
  wm === 0x100 || wm === 0x101 ? IMDT_KEYBOARD :
  wm >= 0x200 && wm <= 0x20e ? IMDT_MOUSE : null;
export const inputDeviceMatches = (wm,deviceType) =>
  inputDeviceType(wm) !== null && deviceType === inputDeviceType(wm);
export const named = s => typeof s === 'string' && s.trim().length > 0;
export const digest = s => typeof s === 'string' && /^[a-f0-9]{64}$/.test(s);
export function check(valid, why) {
  if (!valid) throw new Error(why);
}
export function actual(row, abi = 'vst3') {
  check(row && typeof row === 'object' && !Array.isArray(row), 'expected JSON object');
  check(!row.synthetic && !row.mock && (row.abi == null || row.abi === abi) && !row.simulated && !row.native_dock_pass &&
    row.verdict !== 'Pass' && row.pass !== true, 'synthetic input or precomputed pass');
}

// Limit memory to a row plus compact percentile samples, even for the 30 min trial.
export async function* records(file, optional = false, hash = null) {
  try {
    check((await lstat(file)).isFile(), 'not a regular evidence file: ' + file);
  } catch (e) {
    if (optional && e.code === 'ENOENT') return;
    throw e;
  }
  const input = createReadStream(file);
  if (hash) input.on('data', data => hash.update(data));
  const lines = createInterface({input, crlfDelay: Infinity});
  let n = 0;
  try {
    for await (const line of lines) {
      ++n;
      let row;
      try { row = JSON.parse(line); }
      catch { throw new Error(file + ':' + n + ': invalid JSON'); }
      check(row && typeof row === 'object' && !Array.isArray(row), file + ':' + n + ': not a record');
      yield row;
    }
    check(optional || n > 0, 'empty evidence file: ' + file);
  } finally {
    lines.close();
    input.destroy();
  }
}

export function quantiles(values) {
  const n = values.length;
  if (!n) return null;
  values.sort((a,b) => a-b);
  const at = p => values[Math.ceil(p * n / 100) - 1];
  return {n, p5: at(5), p50: at(50), p95: at(95), p99: at(99), max: values[n - 1]};
}

export function findings() {
  const failed = new Set(), missing = new Set();
  return {
    fail(reason) { failed.add(reason); },
    gap(reason) { missing.add(reason); },
    result() {
      return {verdict: failed.size ? 'Fail' : missing.size ? 'NotRun' : 'Pass',
        failures: [...failed], not_run: [...missing]};
    },
  };
}
