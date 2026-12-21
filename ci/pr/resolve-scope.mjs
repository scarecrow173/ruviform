#!/usr/bin/env node
// Workspace identity comes from Cargo metadata, not directory/package
// naming conventions. Optional, build, target and dev path edges all
// widen the conservative set; never exclude consumers because of cfg.
import { spawnSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const isName = (value) => typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$/.test(value);
const inside = (root, path) => {
  const rel = relative(root, path);
  return !isAbsolute(rel) && rel !== ".." && !rel.startsWith(".." + sep);
};
const full = (mode, reason) => ({
  mode, reason, packages: [], needGpui: true, needLinuxAudio: true, needPluginAbi: true,
});
const relativeGitPath = (name) => typeof name === "string" && name.length > 0 && name.length <= 2000 &&
  !name.startsWith("/") && !/[\\:\u0000-\u001f\u007f]/.test(name) &&
  name.split("/").every(part => part !== "" && part !== "." && part !== "..");

function graph(metadata) {
  if (metadata == null || !isAbsolute(metadata.workspace_root ?? "") ||
      !Array.isArray(metadata.workspace_members) || !Array.isArray(metadata.packages) ||
      metadata.workspace_members.length === 0 || metadata.workspace_members.length > 200) return null;
  const root = resolve(metadata.workspace_root);
  const byId = new Map();
  const names = new Set();
  const dirs = new Map();
  const members = new Set(metadata.workspace_members);
  if (members.size !== metadata.workspace_members.length || [...members].some(id => typeof id !== "string")) return null;
  for (const pkg of metadata.packages) {
    if (!members.has(pkg?.id)) continue;
    if (!isName(pkg.name) || byId.has(pkg.id) || names.has(pkg.name) ||
        typeof pkg.manifest_path !== "string" || !isAbsolute(pkg.manifest_path) || !Array.isArray(pkg.dependencies)) return null;
    const dir = dirname(resolve(pkg.manifest_path));
    if (dir === root || !inside(root, dir) || dirs.has(dir)) return null;
    const member = { name: pkg.name, dir, dependencies: pkg.dependencies, forward: new Set(), reverse: new Set() };
    names.add(pkg.name);
    dirs.set(dir, member);
    byId.set(pkg.id, member);
  }
  if (byId.size !== members.size) return null;
  for (const member of byId.values()) {
    for (const dep of member.dependencies) {
      if (!isName(dep?.name) || (dep.path != null && (typeof dep.path !== "string" || !isAbsolute(dep.path)))) return null;
      const other = dep.path == null ? undefined : dirs.get(resolve(dep.path));
      if (other) {
        if (dep.name !== other.name) return null;
        member.forward.add(other);
        other.reverse.add(member);
      }
    }
  }
  return { root, members: [...byId.values()] };
}

function closure(start, edge) {
  const found = new Set(start);
  for (const member of found) for (const next of member[edge]) found.add(next);
  return found;
}

export function resolveScope({ mode, metadata, changedFiles }) {
  if (mode === "mq-full" || mode === "full") return full(mode, "explicit-full");
  if (mode === "skip") return {mode, packages: [], reason: "prose-only", needGpui: false, needLinuxAudio: false, needPluginAbi: false};
  if (mode !== "adaptive" || !Array.isArray(changedFiles) || !changedFiles.length || changedFiles.length > 3000 ||
      !changedFiles.every(relativeGitPath)) return full("full", "ambiguous-diff");
  // Full Rustdoc coverage is required for READMEs embedded by include_str!;
  // likewise no adaptive execution for unknown fixtures or build inputs.
  if (changedFiles.some(file => !/^crates\/[^/]+\/.+\.rs$/.test(file) || /(?:^|\/)(?:build\.rs|fixtures?|goldens?|tools|ci|\.cargo|\.github)(?:\/|$)/.test(file))) return full("full", "non-source-diff");
  const plan = graph(metadata);
  if (plan == null) return full("full", "ambiguous-workspace");
  const touched = new Set();
  for (const name of changedFiles) {
    const absolute = resolve(plan.root, name);
    const owners = plan.members.filter(member => inside(member.dir, absolute)).sort((a, b) => b.dir.length - a.dir.length);
    const owner = owners[0];
    if (!owner) return full("full", "unowned-source");
    touched.add(owner);
  }
  const affected = closure(touched, "reverse");
  if (affected.size * 2 > plan.members.length) return full("full", "broad-reverse-dependencies");
  const dependencies = [...closure(affected, "forward")];
  const external = new Set(dependencies.flatMap(member => member.dependencies.map(dep => dep.name)));
  return {
    mode: "adaptive", reason: "scoped-reverse-dependencies", packages: [...affected].map(p => p.name).sort(),
    needGpui: dependencies.some(member => member.name === "ruviform-ui-gpui") || external.has("gpui") || external.has("gpui_platform"),
    needLinuxAudio: ["alsa", "alsa-sys", "cpal", "midir", "udev", "libudev"].some(dep => external.has(dep)),
    needPluginAbi: dependencies.some(member => member.name.startsWith("ruviform-plugin-") || member.name === "ruviform-audio-plugin-bridge"),
  };
}

export function cargoMetadata(cwd = process.cwd()) {
  const result = spawnSync("cargo", ["metadata", "--no-deps", "--locked", "--offline", "--format-version", "1"], {
    cwd, encoding: "utf8", maxBuffer: 16 * 1024 * 1024, timeout: 15_000,
  });
  if (result.status !== 0) return null;
  try {
    const metadata = JSON.parse(result.stdout);
    return relative(cwd, metadata.workspace_root) === "" ? metadata : null;
  } catch { return null; }
}

function main() {
  const mode = process.env.PRECHECK_MODE;
  let changedFiles;
  if (mode === "adaptive") {
    try { changedFiles = JSON.parse(process.env.CHANGED_FILES ?? "null"); }
    catch { changedFiles = null; }
  }
  const result = resolveScope({ mode, changedFiles, metadata: mode === "adaptive" ? cargoMetadata() : null });
  const output = {
    mode: result.mode, package_args: result.packages.map(name => "-p " + name).join(" "),
    need_gpui: result.needGpui, need_linux_audio: result.needLinuxAudio, need_plugin_abi: result.needPluginAbi,
    reason: result.reason,
  };
  if (process.env.GITHUB_OUTPUT) {
    appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(output).map(([key, value]) => key + "=" + value + "\n").join(""));
  }
  console.log(JSON.stringify(result));
}

if (process.argv[1] != null && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) main();
