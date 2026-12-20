import { execFile } from "node:child_process";
import { isAbsolute } from "node:path";
import { promisify } from "node:util";

const exec = promisify(execFile);

// This writer is intentionally not used by PRs. Their read-only daemon is
// started separately and does not export the service token to Cargo.
export async function startFullCompilerCache(core, { env = process.env, run = exec } = {}) {
  if (env.GITHUB_EVENT_NAME !== "workflow_dispatch" ||
      env.GITHUB_REF !== "refs/heads/main" ||
      env.CI_SCCACHE_DISABLE === "1") return;

  const { stdout } = await run("mise", ["which", "sccache"], { timeout: 10000 });
  const bin = stdout.trim().replace(/\\/g, "/");
  if (!isAbsolute(bin)) throw new Error("Expected an absolute sccache path.");
  await run(bin, ["--version"], { timeout: 10000 });

  const url = env.ACTIONS_RESULTS_URL;
  const token = env.ACTIONS_RUNTIME_TOKEN;
  if (url && token) {
    core.exportVariable("ACTIONS_RESULTS_URL", url);
    core.exportVariable("ACTIONS_RUNTIME_TOKEN", token);
    core.exportVariable("ACTIONS_CACHE_SERVICE_V2", "on");
    core.exportVariable("SCCACHE_GHA_ENABLED", "on");
    core.exportVariable("SCCACHE_GHA_VERSION", "ruviform-v1-" + env.RUNNER_OS);
  }
  core.exportVariable("RUSTC_WRAPPER", bin);
  core.info(url && token ? "Using the Full CI compiler cache." : "Cache service unavailable; using local sccache.");
}
