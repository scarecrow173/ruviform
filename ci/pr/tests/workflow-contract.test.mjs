import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const raw=readFileSync(new URL("../../../.github/workflows/pr-fast-check.yml",import.meta.url),"utf8");
const stage=raw.split(/^      - name: /m).slice(1);
const scoped=prefix=>{const hits=stage.filter(s=>s.startsWith(prefix+"\n"));assert.equal(hits.length,1,prefix);return hits[0];};

test("both entry events share one trusted checkout, no credentials, and exact precheck ancestry", () => {
  assert.match(raw,/^on:\n  pull_request:\n    branches: \[main\]\n    types: \[opened, reopened, synchronize, ready_for_review\]\n  merge_group:\n    types: \[checks_requested\]/m);
  assert.match(raw,/^jobs:\n  pr-fast-check:\n    name: pr-fast-check/m);
  assert.match(raw,/vars\.PR_FAST_CHECK_DISABLED != '1'/);
  assert.match(raw,/github\.event\.pull_request\.head\.repo\.full_name == github\.repository/);
  assert.match(raw,/!github\.event\.pull_request\.draft/);
  assert.ok(raw.includes("github.event.merge_group.base_ref == 'refs/heads/main'"));
  const checkout=scoped("Check out target commit");
  assert.match(checkout,/refs?:?\s+\$\{\{ github\.sha \}\}/);
  assert.match(checkout,/fetch-depth: \$\{\{ github\.event_name == 'pull_request' && '0' \|\| '2' \}\}/);
  assert.match(checkout,/persist-credentials: false/);
  const proof=scoped("Verify actual checkout SHA");
  assert.ok(stage.indexOf(proof)<stage.indexOf(scoped("Precheck verified PR diff and test size")));
  assert.match(proof,/event-sha: \$\{\{ github\.sha \}\}/);
  assert.ok(proof.includes("expected-sha: ${{ github.event_name == 'merge_group' && github.event.merge_group.head_sha || '' }}"));
  assert.ok(proof.includes("expected-required: ${{ github.event_name == 'merge_group' }}"));
  assert.doesNotMatch(raw,/pull_request_target|workflow_dispatch|\bsecrets\b|ACTIONS_RUNTIME_TOKEN/);
});

test("docs-only stays real but lightweight, and all heavyweight steps respect the precheck", () => {
  const docs=scoped("Check docs-only structure without a Rust toolchain");
  assert.match(docs,/if: steps\.precheck\.outputs\.skip == 'true'/);
  assert.match(docs,/node --test ci\/summary\/tests\/instruction-routes.test.mjs ci\/summary\/tests\/doc-paths.test.mjs/);
  const names=[
    "Set up locked Rust and GNU Nextest","Check locked GNU cargo-nextest","Start read-only compiler cache",
    "Resolve impacted Ruviform crates","Check structural contracts on full scope","Install GPUI Ubuntu dependencies when needed","Install SDK audio and linker dependencies","Verify selected Ruviform SDK targets",
  ];
  for (const name of names) assert.match(scoped(name),/if: steps\.precheck\.outputs\.skip != 'true'/,name);
  assert.match(scoped("Set up locked Rust and GNU Nextest"),/cache_save: "false"/);
  assert.match(scoped("Start read-only compiler cache"),/mode: read-only/);
  assert.match(scoped("Install GPUI Ubuntu dependencies when needed"),/outputs\.need_gpui == 'true'/);
  assert.match(scoped("Install GPUI Ubuntu dependencies when needed"),/'headless' \|\| 'build'/);
  assert.match(scoped("Install SDK audio and linker dependencies"),/binutils lld/);
  assert.match(scoped("Verify selected Ruviform SDK targets"),/run: mise run verify-pr-fast/);
});

test("metadata fallback still runs Full structural, GPUI, and ABI gates", () => {
  const loaded = scoped("Resolve impacted Ruviform crates");
  const structural = scoped("Check structural contracts on full scope");
  assert.ok(stage.indexOf(loaded) < stage.indexOf(structural));
  assert.match(structural, /steps\.scope\.outputs\.mode != 'adaptive'/);
  assert.match(structural, /run: mise run test-ci-static/);
  const verify = scoped("Verify selected Ruviform SDK targets");
  assert.match(verify, /VERIFY_MODE: \$\{\{ steps\.scope\.outputs\.mode \}\}/);
  assert.match(verify, /NEED_PLUGIN_ABI: \$\{\{ steps\.scope\.outputs\.need_plugin_abi \}\}/);
});
