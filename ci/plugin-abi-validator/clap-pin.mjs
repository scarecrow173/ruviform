// #867. The release and both commit builds print the same --version.
// Bind each local binary to the source used by this explicit build step.
// This is a reproducibility receipt, not a signature from upstream.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const CLAP_PIN = Object.freeze({
  schema: "rf867-clap-validator-build/1",
  source: "https://github.com/free-audio/clap-validator",
  commit: "7596871984e669823a90a71ff5823131a978df57",
  tree: "02add5ccc6744ccc1aa4dedf735ebffe0491ea27",
  cargoLockSha256: "2e616d93bf75676667e235649fecb259744d32ffd5749d5fb8ae49532f081764",
  version: "0.4.1",
});

const digest = bytes => createHash("sha256").update(bytes).digest("hex");

export function checkClapPin(binary) {
  const result = { path: binary, sha256: null, verified: false, expectedCommit: CLAP_PIN.commit };
  try {
    result.sha256 = digest(readFileSync(binary));
    const receipt = JSON.parse(readFileSync(binary + ".pin.json", "utf8"));
    for (const [key, value] of Object.entries({ ...CLAP_PIN, sha256: result.sha256 })) {
      if (receipt?.[key] !== value) return { ...result, reason: "receipt mismatch: " + key };
    }
    return { ...result, ...CLAP_PIN, verified: true };
  } catch {
    return { ...result, reason: "missing or unreadable binary / .pin.json receipt" };
  }
}

export function checkSource(cwd) {
  const git = (...args) => execFileSync("git", args, { cwd });
  if (git("rev-parse", "HEAD").toString().trim() !== CLAP_PIN.commit ||
      git("rev-parse", "HEAD^{tree}").toString().trim() !== CLAP_PIN.tree ||
      digest(git("show", "HEAD:Cargo.lock")) !== CLAP_PIN.cargoLockSha256 ||
      git("status", "--porcelain", "--untracked-files=all").length !== 0) {
    throw new Error("Expected a clean upstream checkout at " + CLAP_PIN.commit);
  }
}

function build(cwd, target) {
  checkSource(cwd);
  const args = ["build", "--locked", "--release", "-p", "clap-validator",
    "--bin", "clap-validator", "--message-format=json-render-diagnostics"];
  if (target) args.push("--target", target);
  const output = execFileSync("cargo", args,
    { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 16 * 1024 * 1024 });
  const artifacts = output.trim().split("\n").map(line => JSON.parse(line))
    .filter(row => row.reason === "compiler-artifact" &&
      row.target.name === "clap-validator" && row.executable);
  if (artifacts.length !== 1) throw new Error("Expected exactly one clap-validator binary");
  checkSource(cwd);
  const binary = artifacts[0].executable;
  const receipt = { ...CLAP_PIN, sha256: digest(readFileSync(binary)) };
  writeFileSync(binary + ".pin.json", JSON.stringify(receipt, null, 2) + "\n");
  console.log(binary);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , source, target, ...rest] = process.argv;
  if (!source || rest.length || (target && !/^[a-z0-9_]+(-[a-z0-9_]+)+$/.test(target))) {
    throw new Error("Usage: node clap-pin.mjs <clean upstream checkout> [rust-target]");
  }
  build(resolve(source), target);
}
