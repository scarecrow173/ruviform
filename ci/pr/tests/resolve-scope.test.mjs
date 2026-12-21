import assert from "node:assert/strict";
import { resolve } from "node:path";
import test from "node:test";
import { resolveScope } from "../resolve-scope.mjs";

const root = resolve("scope-fixture");
const pkgDir = name => resolve(root, "crates", name);
const pkg = (name, deps = [], external = []) => ({
  id: "path:" + name, name, manifest_path: resolve(pkgDir(name), "Cargo.toml"),
  dependencies: [...deps.map(name => ({name, path: pkgDir(name), kind: "dev", optional: true})),
    ...external.map(name => ({name, path: null}))],
});
const fixture = () => {
  const packages = [pkg("dsp"), pkg("middle", ["dsp"]), pkg("consumer", ["middle"]), pkg("unused"),
    pkg("plugin", ["ruviform-plugin-clap"]), pkg("ruviform-plugin-clap"),
    pkg("ui", ["ruviform-ui-gpui"]), pkg("ruviform-ui-gpui", [], ["gpui"]),
    pkg("audio", [], ["cpal"]), pkg("example")];
  return {workspace_root: root, packages, workspace_members: packages.map(p => p.id)};
};
const scoped = (name, metadata = fixture()) => resolveScope({mode: "adaptive", metadata, changedFiles: [name]});

test("follows reverse optional/dev/path dependencies, including indirect consumers", () => {
  const scope = scoped("crates/dsp/src/lib.rs");
  assert.deepEqual(scope.packages, ["consumer", "dsp", "middle"]);
  assert.equal(scope.mode, "adaptive");
  assert.equal(scope.needLinuxAudio || scope.needPluginAbi || scope.needGpui, false);
  assert.equal(scoped("crates/ui/src/lib.rs").needGpui, true);
  assert.equal(scoped("crates/plugin/src/lib.rs").needPluginAbi, true);
  assert.equal(scoped("crates/audio/src/lib.rs").needLinuxAudio, true);
});

test("unknown, embedded docs, native fixture, broad and malformed inputs fail toward Full", () => {
  for (const file of ["Cargo.toml", "Cargo.lock", "mise.toml", "mise.lock", "mise.ci.toml", "mise.ci.lock", "crates/dsp/README.md", "crates/dsp/tests/golden.wav", "vendor/foo/src/lib.rs",
    "crates/dsp/../../Cargo.toml", "crates/absent/src/lib.rs", "/crates/dsp/src/lib.rs"]) {
    assert.equal(scoped(file).mode, "full", file);
  }
  const metadata = fixture();
  assert.equal(scoped("crates/dsp/src/lib.rs", {...metadata, workspace_members: ["path:missing"]}).mode, "full");
  metadata.packages.at(-1).dependencies.push({name: "dsp", path: pkgDir("dsp")});
  for (const pkg of metadata.packages.slice(3, 6)) pkg.dependencies.push({name: "dsp", path: pkgDir("dsp")});
  assert.equal(scoped("crates/dsp/src/lib.rs", metadata).reason, "broad-reverse-dependencies");
});

test("registry packages never accidentally become workspace reverse edges", () => {
  const metadata = fixture();
  metadata.packages.at(-1).dependencies = [{ name: "dsp", path: null }];
  assert.ok(!scoped("crates/dsp/src/lib.rs", metadata).packages.includes("example"));
});

test("full and unsupported inputs both keep the complete required scope", () => {
  for (const [mode, reason] of [["full", "explicit-full"], ["mq-full", "ambiguous-diff"], ["unknown", "ambiguous-diff"]]) {
    const scope = resolveScope({mode, metadata: null, changedFiles: []});
    assert.equal(scope.mode, "full");
    assert.equal(scope.reason, reason);
    assert.ok(scope.needGpui && scope.needLinuxAudio && scope.needPluginAbi);
  }
});
