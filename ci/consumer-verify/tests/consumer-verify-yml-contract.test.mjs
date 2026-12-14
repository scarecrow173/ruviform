// Issue #294 contract test: .github/workflows/consumer-verify.yml must keep
// the candidate-tuple evidence contract structurally intact. Textual checks
// (stdlib only, no yaml dep) — actionlint covers YAML validity; this file
// pins the semantics that must not silently regress:
//
//   - dispatch-only trigger (scheduler cadence lives in #367, not here)
//   - tuple inputs: refs accept branch/tag/SHA; optional expected SHAs and
//     per-consumer extra-task inputs exist
//   - both verify jobs capture `git rev-parse HEAD` (resolved consumer SHA),
//     record lanes via evidence.mjs, emit the JSON artifact on EVERY
//     terminal path (`if: always()` on record + upload), and declare the
//     capability-absent `unsupported` fixed rows
//   - unified fetch+FETCH_HEAD checkout (branch/tag/SHA in one path)
//   - preflight self-tests the evaluator before any lane uses it
//   - artifact names are attempt-unique (`-attempt-${{ github.run_attempt }}`)
//   - concurrency serializes without cancelling in-flight evidence runs
//   - summary keeps the not-run-is-not-pass enforcement

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const YML = fileURLToPath(
  new URL("../../../.github/workflows/consumer-verify.yml", import.meta.url),
);
const src = readFileSync(YML, "utf8");
const MISE_TOML = fileURLToPath(new URL("../../../mise.toml", import.meta.url));
const miseSrc = readFileSync(MISE_TOML, "utf8");
const OBS_SPEC_MD = fileURLToPath(
  new URL("../../../docs/specs/issue-281-obs-consumer-oracle-lanes.md", import.meta.url),
);

// Slice the text of one job block (from `  <name>:` at jobs-level indent to
// the next same-indent key or EOF) so per-job assertions can't drift.
function jobBlock(name) {
  const start = src.indexOf(`\n  ${name}:`);
  assert.notEqual(start, -1, `job ${name} missing`);
  const rest = src.slice(start + 1);
  const next = rest.slice(1).search(/\n  [a-zA-Z][\w-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

const audiolens = jobBlock("verify-audiolens");
const synvelis = jobBlock("verify-synvelis");
const preflight = jobBlock("preflight");
const summary = jobBlock("summary");

test("contract: trigger is workflow_dispatch only", () => {
  const on = src.slice(src.indexOf("\non:"), src.indexOf("\npermissions:"));
  assert.ok(/workflow_dispatch:/.test(on));
  for (const banned of ["pull_request", "push:", "schedule:", "workflow_run:"]) {
    assert.ok(!new RegExp(`\\n\\s{2}${banned}`).test(on), `banned trigger ${banned}`);
  }
});

test("contract: tuple + extra-task dispatch inputs exist", () => {
  for (const input of [
    "ruviform_rev",
    "audiolens_ref",
    "synvelis_ref",
    "audiolens_expected_sha",
    "synvelis_expected_sha",
    "audiolens_extra_tasks",
    "synvelis_extra_tasks",
  ]) {
    assert.ok(new RegExp(`\\n\\s{6}${input}:`).test(src), `missing input ${input}`);
  }
});

test("contract: concurrency serializes without cancelling in-flight runs", () => {
  assert.ok(/concurrency:/.test(src));
  assert.ok(/cancel-in-progress:\s*false/.test(src));
});

test("contract: preflight validates inputs and self-tests the evaluator", () => {
  assert.ok(/classify-ref/.test(preflight), "preflight lost classify-ref validation");
  assert.ok(/test-ci-consumer-verify/.test(preflight), "preflight lost evaluator self-test");
  // self-test must come before the credential probe (evaluator checked before use)
  const selfTest = preflight.indexOf("test-ci-consumer-verify");
  const probe = preflight.indexOf("id: probe");
  assert.ok(selfTest >= 0 && probe >= 0 && selfTest < probe);
});

// Step ids that intentionally never appear in a `rec` line: `gate` (its
// outcome IS the gate), `presence` (covered via the absent branch and via
// resolution's rev-parse fail row when the embedded clone fails),
// `resolution` (self-records its own fail/tuple_mismatch rows), `result`
// (is the recorder itself), `probe` (preflight-side). Everything else with
// an id MUST surface its outcome in the record step — an unrecorded failing
// step yields only `skipped` rows and launders `fail` into
// `unsupported`/`not_run` (the exact lie the contract exists to prevent).
const SELF_HANDLING = new Set(["gate", "probe", "presence", "resolution", "result"]);

for (const [name, job] of [
  ["verify-audiolens", audiolens],
  ["verify-synvelis", synvelis],
]) {
  test(`contract: ${name} captures resolved consumer SHA via rev-parse`, () => {
    assert.ok(/git -C "\$CONSUMER_DIR" rev-parse HEAD/.test(job), "rev-parse capture missing");
    assert.ok(/resolved_sha=/.test(job), "resolved_sha output missing");
    assert.ok(/resolved_sha: \$\{\{ steps\.resolution\.outputs\.resolved_sha \}\}/.test(job),
      "job outputs must expose resolved_sha from the resolution step");
  });

  test(`contract: ${name} uses unified fetch + detached FETCH_HEAD checkout`, () => {
    assert.ok(/git -C "\$CONSUMER_DIR" fetch -q --depth 1 origin "\$REQUESTED_REF"/.test(job));
    assert.ok(/git -C "\$CONSUMER_DIR" checkout -q --detach FETCH_HEAD/.test(job));
    assert.ok(!/--branch/.test(job), "branch-only clone would reject SHA refs");
  });

  test(`contract: ${name} emits evidence + artifact on every terminal path`, () => {
    assert.ok(/"\$EV" finalize/.test(job), "finalize call missing");
    // record step and upload step must both be if: always()
    const record = job.slice(job.indexOf("Record evidence"));
    assert.ok(/id: result\n\s+if: always\(\)/.test(record), "record step must run always()");
    const upload = job.slice(job.indexOf("Upload evidence"));
    assert.ok(/if: always\(\)/.test(upload.slice(0, 300)), "upload step must run always()");
    assert.ok(/if-no-files-found: error/.test(upload), "missing evidence file must fail the upload");
    // finalize failure must still leave a minimal evidence artifact
    assert.ok(/evidence_finalize_error/.test(record), "degraded-path minimal evidence missing");
  });

  test(`contract: ${name} resolution runs always() to capture clone failures`, () => {
    const res = job.slice(job.indexOf("id: resolution"));
    assert.ok(/if: always\(\) && steps\.gate\.outputs\.gate == 'run'/.test(res.slice(0, 300)),
      "resolution must run even when the clone step itself failed");
  });

  test(`contract: ${name} every recorded-capable step id maps to a lane row`, () => {
    const ids = [...job.matchAll(/^\s+id: (\w+)$/gm)].map((m) => m[1]);
    const record = job.slice(job.indexOf("Record evidence"));
    for (const id of ids) {
      if (SELF_HANDLING.has(id)) continue;
      assert.ok(
        record.includes(`steps.${id}.outcome`),
        `step id '${id}' has no rec row — its failure would be recorded as 'skipped' rows only`,
      );
    }
  });

  test(`contract: ${name} lane steps gate on tuple_ok`, () => {
    // every lane step after resolution must refuse to run on tuple mismatch
    const laneSteps = [...job.matchAll(/if: steps\.gate\.outputs\.gate == 'run' && steps\.resolution\.outputs\.tuple_ok == 'true'/g)];
    assert.ok(laneSteps.length >= 8, `expected >=8 tuple_ok-gated steps, got ${laneSteps.length}`);
  });

  test(`contract: ${name} manifest pin uses the shared workspace-aware helper`, () => {
    // Issue #1064: nested workspace members may declare direct ruviform git
    // dependencies (Synvelis synvelis-player / synvelis-script-luau). The
    // workflow must not reimplement root-only sed rules in each lane.
    const pin = job.slice(job.indexOf("id: pin"), job.indexOf("id: fetch"));
    assert.ok(pin.includes("ci/consumer-verify/pin-ruviform-rev.mjs"), "shared pin helper call missing");
    assert.ok(pin.includes('--repo "$CONSUMER_DIR"'), "helper must target the consumer scratch checkout");
    assert.ok(pin.includes('--rev "$RUVIFORM_REV"'), "helper must pin the candidate revision");
    assert.ok(!/sed -i -E/.test(pin), "root-only sed rewrite must not remain in the pin step");
    assert.ok(/git diff >> "\$GITHUB_STEP_SUMMARY"/.test(pin), "manifest diff evidence must include every helper-rewritten file");
  });

  test(`contract: ${name} lanes file is truncated before recording`, () => {
    assert.ok(/: > "\$RUNNER_TEMP\/\w+-lanes\.jsonl"/.test(job),
      "stale JSONL rows on persistent runners could fabricate pass");
  });

  test(`contract: ${name} lane rows carry execution OS version and architecture`, () => {
    assert.ok(/RUNNER_ARCH=\$\(uname -m\)/.test(job), "lane path env must capture uname -m");
    assert.ok(/runner_osver=/.test(job) && /\/etc\/os-release/.test(job) && /RUNNER_OSVER=\$runner_osver/.test(job),
      "lane path env must capture the execution OS version");
    const record = job.slice(job.indexOf("Record evidence"), job.indexOf("Upload evidence"));
    assert.ok(/--os "ubuntu-latest" --arch "\$RUNNER_ARCH" --os-ver "\$RUNNER_OSVER" --outcome/.test(record),
      "rec() must write os/arch/os_ver on every lane row");
    assert.ok(!/--os "ubuntu-latest" --outcome/.test(job),
      "no lane row may omit arch/os_ver");
  });

  test(`contract: ${name} extra-task step outcome is backstop-recorded`, () => {
    const record = job.slice(job.indexOf("Record evidence"));
    assert.ok(/extra tasks \(aggregate\).*"extra dispatch input" "\$\(o '\$\{\{ steps\.extra\.outcome \}\}'\)"/.test(record),
      "a mid-loop kill of the extra step must still produce a fail row");
  });

  test(`contract: ${name} result step pins tuple env against GITHUB_ENV forgery`, () => {
    const record = job.slice(job.indexOf("Record evidence"), job.indexOf("Upload evidence"));
    // daily tuple recovery (decide.mjs --mode tuple) trusts tuple.ruviformRev
    // and tuple.consumerResolvedSha — both must come from pinned inputs /
    // step outputs, never from a consumer task's $GITHUB_ENV write.
    for (const key of ["RUVIFORM_REV", "RESOLVED_SHA", "EXPECTED_SHA", "REQUESTED_REF", "CONSUMER_NAME", "CONSUMER_REPO"]) {
      assert.ok(new RegExp(`${key}: `).test(record), `result env must pin ${key}`);
    }
  });

  test(`contract: ${name} artifact name is attempt-unique and consumer-exact`, () => {
    // decide.mjs tuple recovery selects artifacts by the literal name
    // consumer-evidence-<consumer>-attempt-<run_attempt> — a renamed or
    // re-patterned artifact makes every historical run unverifiable.
    const consumer = name.replace(/^verify-/, "");
    assert.ok(
      job.includes(`consumer-evidence-${consumer}-attempt-\${{ github.run_attempt }}`),
      `artifact name must be exactly consumer-evidence-${consumer}-attempt-\${{ github.run_attempt }}`,
    );
  });

  test(`contract: ${name} declares >=2 static unsupported rows and a job timeout`, () => {
    const count = (job.match(/"unsupported" /g) ?? []).length;
    assert.ok(count >= 2, `expected >=2 static unsupported rows, got ${count}`);
    assert.ok(/timeout-minutes:/.test(job), "extra tasks are unbounded without a job timeout");
  });

  test(`contract: ${name} GUI contract lanes evaluate the candidate tree (guard + fake semantic)`, () => {
    // A-1 更新: GUI-CONTRACT boundary guard と GUI-SEMANTIC fake driver
    // contract は ruviform 候補 tree（RUVIFORM_REV）上で実行され、別 step・
    // 別 lane 行として outcome が記録される。候補に task がない場合は owner
    // 付き not_run（dispatch ref checkout の task では代用しない — 偽 pass
    // 禁止）。実 window/plugin 必須 lane は unsupported 固定行のまま。
    const record = job.slice(job.indexOf("Record evidence"));
    for (const id of ["gui_candidate", "gui_boundary", "gui_semantic"]) {
      assert.ok(new RegExp(`\\n\\s+id: ${id}\\n`).test(job), `step id ${id} missing`);
      assert.ok(record.includes(`steps.${id}.outcome`), `${id} outcome must map to a lane row`);
    }
    // 候補 fetch は dep step の url.insteadOf rewrite（deploy_key mode）に
    // 依存するため、gui_candidate は dep より後に置く。
    assert.ok(job.indexOf("id: dep") < job.indexOf("id: gui_candidate"),
      "gui_candidate must run after the dep access step");
    // 候補 checkout は Consumer clone と同一の統一 fetch 経路で候補 SHA を
    // 取得し、rev-parse HEAD を候補 SHA と照合してから評価に使う。
    assert.ok(/git -C "\$cand" fetch -q --depth 1 origin "\$RUVIFORM_REV"/.test(job),
      "candidate checkout must fetch the candidate SHA");
    assert.ok(/git -C "\$cand" rev-parse HEAD/.test(job) && /"\$head" != "\$RUVIFORM_REV"/.test(job),
      "candidate checkout must verify rev-parse HEAD == RUVIFORM_REV");
    // probe outputs は mise install 成功後にのみ出る — 先出しに戻すと install
    // 失敗時に lane skipped + pass-with-coverage 化する不誠実経路に戻る
    // （else 分岐の gui_candidate.outcome=fail 行へ落とす整合の pin）。
    const guiCand = job.slice(job.indexOf("id: gui_candidate"), job.indexOf("id: gui_boundary"));
    const installPos = guiCand.indexOf("mise install --locked rust");
    assert.ok(installPos >= 0, "gui_candidate must install the rust toolchain when tasks exist");
    assert.ok(guiCand.indexOf('echo "boundary=') > installPos,
      "probe outputs must be published only after mise install succeeds");
    assert.ok(!/GITHUB_OUTPUT/.test(guiCand.slice(0, installPos)),
      "no output may be published before the install block");
    // task probe — 候補 mise.toml の task 存在で実行可否を判定
    for (const task of ["check-ui-driver-boundary", "test-ui-driver-contract"]) {
      assert.ok(new RegExp(`\\[tasks\\\\\\.${task.replace(/-/g, "\\-")}\\\\\\]`).test(job),
        `candidate mise.toml probe for ${task} missing`);
      assert.ok(new RegExp(`mise run ${task.replace(/-/g, "\\-")}`).test(job),
        `lane step must run mise run ${task}`);
    }
    // lane step は候補 checkout dir を working-directory に持つ
    assert.equal(
      (job.match(/working-directory: \$\{\{ runner\.temp \}\}\/ruviform-candidate/g) ?? []).length >= 2,
      true, "GUI lane steps must run inside the candidate checkout");
    // task 不在時の not_run 行は RF #390 を歴史的 owner と区別し、現行 owner + 再実行条件 + 代用禁止を保持
    assert.ok(/GUI-CONTRACT boundary guard[^\n]*"not_run" "[^"]*RF #390 は歴史的 owner[^"]*consumer-verify candidate selection/.test(job),
      "task-absent not_run row missing for boundary guard");
    assert.ok(/GUI-SEMANTIC fake driver contract[^\n]*"not_run" "[^"]*RF #390 は歴史的 owner[^"]*consumer-verify candidate selection/.test(job),
      "task-absent not_run row missing for fake driver contract");
    // Consumer 側通常 View/Domain headless は未接続のまま owner 付き not_run。
    // owner の issue 番号は #629-#631 系の実走で更新され得るため、pin するのは
    // 「owner 帰属（#<issue> 参照）を持つ not_run 行であること」までとする
    // （70b48304 の owner 修正で #166/#175→#127/#176/#177 へ変わり、旧 pin
    // `#1(66|75)` が main 上で stale 化していた — Issue #720 で修復）。
    assert.ok(/GUI-CONTRACT consumer-side[^\n]*"not_run" "[^"]*#[0-9]+/.test(job),
      "consumer-side GUI contract must stay a not_run row with owners");
    // capability-absent 固定行は維持 — Case schema v2 では実 window capability
    // を GUI-L2|real-window|Required と正直に分類する（outcome は unsupported のまま）
    const visual = job.match(
      /rec "\$\{CONSUMER_NAME\}-gui-real-window\|GUI-L2\|real-window\|Required" "GUI visual\/OS \+ 実 window lanes" "[^"]*" "[^"]*" "(\w+)"/,
    );
    assert.ok(visual && visual[1] === "unsupported", "visual/OS real-window must stay unsupported");
    // 混同していた旧行名が残っていないこと
    assert.ok(!job.includes("contract/semantic/visual-OS/dock"), "conflated capability row must be removed");
    // 未接続時代の固定 not_run 行名は置換済みであること（同じ行名の再利用は不可）
    assert.ok(!job.includes('rec "GUI-CONTRACT checks'), "fixed not_run GUI-CONTRACT row must be replaced");
    assert.ok(!job.includes('rec "GUI semantic/fake-oracle checks'), "fixed not_run semantic row must be replaced");
  });

  test(`contract: ${name} candidate dep fetch fills the whole-workspace cache before probe outputs`, () => {
    // run42348131128 の実障害: 候補の GUI task は内部で `cargo metadata
    // --offline` を全 workspace（dev-dep 含む、例 criterion→alloca）に掛けるが、
    // Consumer clone の cargo fetch cache は ruviform 全依存を覆わない。候補
    // checkout で候補自身の lock（--locked）による `mise exec -- cargo fetch` を
    // toolchain 解決後・probe outputs 公開前に置く。fetch 失敗は step fail →
    // outputs 空 → record else 分岐の fail 行（not_run/pass 化しない）。
    const guiCand = job.slice(job.indexOf("id: gui_candidate"), job.indexOf("id: gui_boundary"));
    const installPos = guiCand.indexOf("mise install --locked rust");
    const fetchPos = guiCand.indexOf("mise exec -- cargo fetch");
    // install/fetch は task 存在分岐の中でのみ行う — task 不在候補で実行して
    // その失敗を fail 化しない（owner 付き not_run のまま）
    assert.ok(/if \[ "\$boundary" = "1" \] \|\| \[ "\$contract" = "1" \]/.test(guiCand),
      "install+fetch must stay inside the task-present branch");
    assert.ok(/set -euo pipefail/.test(guiCand), "step must keep fail-fast shell flags");
    assert.ok(installPos >= 0, "gui_candidate must install the rust toolchain when tasks exist");
    assert.ok(fetchPos > installPos,
      "candidate cargo fetch must run after the pinned toolchain install");
    // fetch 失敗が step fail になるよう、fetch は subshell の `&&` 末端である
    // こと（`|| true`・`;` 継続・コメント化は失敗を隠蔽して outputs 公開へ進む）
    assert.ok(/&& mise exec -- cargo fetch --locked\s*\)/.test(guiCand),
      "fetch must be the &&-chained tail so its failure fails the step");
    // 両 output とも fetch 成功後にのみ公開（partial early-publish は else
    // fail 行を迂回して lane 実行へ進ませる）
    for (const out of ["boundary", "contract"]) {
      assert.ok(fetchPos < guiCand.indexOf(`echo "${out}=`),
        `probe output '${out}' must be published only after the candidate fetch succeeds`);
    }
    assert.ok(
      /cd "\$cand"[^)]*mise exec -- cargo fetch --locked/.test(guiCand),
      "fetch must run inside the candidate checkout via mise exec on the candidate's own lockfile",
    );
    // 依存取得失敗が record 側の fail 行へ落ちる経路（boundary/semantic 両
    // else 分岐の理由に依存取得を含む — 片側だけ残す修正は行名偽装）
    const record = job.slice(job.indexOf("Record evidence"));
    assert.ok((record.match(/steps\.gui_candidate\.outcome[^\n]*依存取得/g) ?? []).length >= 2,
      "both gui_candidate failure rows must name dependency fetch in their reason");
  });

  test(`contract: ${name} consumer oracle lanes probe canonical files and record oracle fields`, () => {
    // Issue #294 oracle slice (RF #628): both verify jobs run the consumer
    // repo's merged rf628_oracle tests via probe→run→record at file
    // granularity. Canonical paths/commands are pinned — a moved or renamed
    // target is canonical-unexecutable and must stay an honest not_run,
    // never a substitute pass on another crate or the dispatch ref.
    const runIds = name === "verify-audiolens" ? ["oracle"] : ["oracle", "oracle_rt"];
    for (const id of ["oracle_probe", ...runIds]) {
      assert.ok(new RegExp(`\\n\\s+id: ${id}\\n`).test(job), `step id ${id} missing`);
    }
    const record = job.slice(job.indexOf("Record evidence"));
    for (const id of ["oracle_probe", ...runIds]) {
      assert.ok(record.includes(`steps.${id}.outcome`), `${id} outcome must map to a lane row`);
    }
    // probe inspects the canonical consumer test files (file-level presence)
    const canonical = name === "verify-audiolens"
      ? ["crates/al-analysis/tests/rf628_oracle.rs"]
      : ["crates/synvelis-recording/tests/rf628_oracle.rs",
         "crates/synvelis-recording/tests/rf628_oracle_rt_alloc.rs"];
    for (const p of canonical) {
      assert.ok(job.includes(`$CONSUMER_DIR/${p}`), `probe must check canonical path ${p}`);
    }
    // run steps use the canonical mise commands — one step per file so a
    // single file's failure cannot be buried inside a combined --test run
    const commands = name === "verify-audiolens"
      ? ["mise run test al-analysis --test rf628_oracle"]
      : ["mise run test synvelis-recording --test rf628_oracle",
         "mise run test synvelis-recording --test rf628_oracle_rt_alloc"];
    for (const cmd of commands) {
      assert.ok(job.includes(cmd), `canonical oracle command missing: ${cmd}`);
    }
    for (const [i, id] of runIds.entries()) {
      const section = job.split("\n        id: " + id + "\n")[1].split("\n      - name:")[0];
      assert.ok(section.includes("set -euo pipefail"));
      assert.equal(section.split("\n").filter(line => line.trim() === commands[i] +
        ' -- -- --color never --format pretty | node "$GITHUB_WORKSPACE/ci/consumer-verify/rf628-run.mjs"').length, 1);
      const key = "steps.oracle_probe.outputs." + id;
      const block = record.slice(record.indexOf(key)).split("\n            fi")[0];
      assert.ok(block.includes("steps.oracle_probe.outcome"));
      assert.ok(block.includes("steps." + id + ".outcome"));
      assert.ok(block.includes("テスト失敗または実行証拠不足。個別ログを確認"));
      assert.ok(block.includes("probe 出力不正"));
    }
    // run steps gate on fetch success + probe output only — never on the
    // check/test lane outcomes (the oracle verdict is independent)
    const oracleIfs = [...job.matchAll(
      /if: steps\.gate\.outputs\.gate == 'run' &&[^\n]*oracle_probe\.outputs\.oracle[^\n]*/g,
    )].map((m) => m[0]);
    assert.equal(oracleIfs.length, runIds.length,
      `expected ${runIds.length} oracle run if-conditions, got ${oracleIfs.length}`);
    for (const cond of oracleIfs) {
      assert.ok(cond.includes("steps.fetch.outcome == 'success'"),
        "oracle run must gate on fetch success (toolchain+deps resolved)");
      assert.ok(!cond.includes("steps.check.outcome") && !cond.includes("steps.test.outcome"),
        "oracle run must not depend on check/test lane outcomes");
    }
    // target-absent rows stay owner-attributed not_run with rerun condition
    const owner = name === "verify-audiolens" ? "#127" : "#115";
    assert.ok(
      new RegExp(`rf628 oracle[^\\n]*"not_run" "[^"]*${owner}`).test(job),
      `oracle not_run row missing owner ${owner} and rerun condition`,
    );
    // spec tail pins oracle id + fixture_version per file
    const specs = name === "verify-audiolens"
      ? ["-rf628-oracle|$DEF|$RUVIFORM_REV|rf628_oracle|$FIXTURE_VER"]
      : ["-rf628-oracle|$DEF|$RUVIFORM_REV|rf628_oracle|$FIXTURE_VER",
         "-rf628-oracle-rt-alloc|$DEF|$RUVIFORM_REV|rf628_oracle_rt_alloc|$FIXTURE_VER"];
    for (const spec of specs) {
      assert.ok(job.includes(spec), `oracle spec tail missing: ${spec}`);
    }
    // fixture_version is derived from the resolved consumer Cargo.lock —
    // never a declared constant; extraction failure omits the flag
    assert.ok(/ruviform-audio-test/.test(job) && /\$CONSUMER_DIR\/Cargo\.lock/.test(job)
      && /FIXTURE_VER="ruviform-audio-test-/.test(job),
      "fixture_version must be extracted from consumer Cargo.lock ruviform-audio-test");
    // rec() maps spec fields 6/7 to the --oracle/--fixture-version flags
    assert.ok(/of=\(--oracle "\$oracle"\)/.test(job) && /ff=\(--fixture-version "\$fixture_ver"\)/.test(job),
      "rec() must map oracle/fixture spec fields to lane flags");
  });

  test(`contract: ${name} OBS oracle lanes use canonical probe/run/record wiring`, () => {
    // Issue #281 / OBS-06: OBS consumer oracle lanes are independent from the
    // rf628 oracle. Canonical files/commands are pinned; absent files stay
    // owner-attributed not_run and broad lanes are never a substitute pass.
    const lanes = name === "verify-audiolens"
      ? [
          {
            slug: "obs-logging-oracle",
            path: "crates/al-cli/tests/observability.rs",
            command: "mise run test al-cli --test observability",
            oracle: "observability",
            probe: "obs_logging",
            runId: "obs_al_logging",
            owner: "scarecrow173/audio-lens#127",
          },
          {
            slug: "obs-noninterference-oracle",
            path: "crates/al-cli/tests/obs_noninterference.rs",
            command: "mise run test al-cli --test obs_noninterference",
            oracle: "obs_noninterference",
            probe: "obs_noninterference",
            runId: "obs_al_noninterference",
            owner: "scarecrow173/audio-lens#127",
          },
        ]
      : [
          {
            slug: "obs-logging-oracle",
            path: "crates/synvelis-app/tests/logging.rs",
            command: "mise run test synvelis-app --test logging",
            oracle: "logging",
            probe: "obs_logging",
            runId: "obs_sv_logging",
            owner: "scarecrow173/synvelis#28",
          },
          {
            slug: "obs-noninterference-oracle",
            path: "crates/synvelis-app/tests/obs_noninterference.rs",
            command: "mise run test synvelis-app --test obs_noninterference",
            oracle: "obs_noninterference",
            probe: "obs_noninterference",
            runId: "obs_sv_noninterference",
            owner: "scarecrow173/synvelis#28",
          },
        ];
    const record = job.slice(job.indexOf("Record evidence"));
    const presence = name === "verify-synvelis" ? " && steps.presence.outputs.presence == 'present'" : "";
    assert.ok(job.includes("id: obs_oracle_probe"), "OBS probe step missing");
    assert.ok(record.includes("steps.obs_oracle_probe.outcome"),
      "OBS probe outcome must map to lane rows");
    for (const lane of lanes) {
      assert.ok(job.includes(`[ -f "$CONSUMER_DIR/${lane.path}" ] && ${lane.probe}=1`),
        `OBS probe must check canonical path ${lane.path}`);
      assert.ok(job.includes(`id: ${lane.runId}`), `OBS run step ${lane.runId} missing`);
      assert.ok(job.includes(lane.command), `OBS canonical command missing: ${lane.command}`);
      const expectedIf = `if: steps.gate.outputs.gate == 'run' && steps.resolution.outputs.tuple_ok == 'true'${presence} && steps.fetch.outcome == 'success' && steps.obs_oracle_probe.outputs.${lane.probe} == '1'`;
      assert.ok(job.includes(expectedIf), `OBS run gate for ${lane.runId} must be fetch+probe only`);
      assert.ok(!expectedIf.includes("steps.check.outcome") && !expectedIf.includes("steps.test.outcome"),
        "OBS oracle run must not depend on check/test lane outcomes");
      assert.ok(record.includes(`steps.${lane.runId}.outcome`),
        `${lane.runId} outcome must map to a lane row`);
      const specTail = `-${lane.slug}|$DEF|$RUVIFORM_REV|${lane.oracle}`;
      assert.equal(record.split(specTail).length - 1, 3,
        `${lane.slug} must have probe-run-record 3 branches with resolved sha + oracle and no inherited fixture_version`);
      const consumer = name === "verify-audiolens" ? "audiolens" : "synvelis";
      const artifact = `${consumer}-${lane.slug}-cases.jsonl`;
      assert.ok(job.includes(`RUVIFORM_OBS_CASE_RESULTS_OUT: \${{ runner.temp }}/${artifact}`),
        `${lane.runId} must expose the machine-readable emitter artifact path`);
      assert.ok(job.includes(`RUVIFORM_OBS_CONSUMER_NAME: ${consumer}`),
        `${lane.runId} must pin consumer identity for the emitter`);
      assert.ok(job.includes(`RUVIFORM_OBS_LANE_CASE_ID: ${consumer}-${lane.slug}`),
        `${lane.runId} must pin lane case identity for the emitter`);
      assert.ok(job.includes(`RUVIFORM_OBS_ORACLE: ${lane.oracle}`),
        `${lane.runId} must pin oracle identity for the emitter`);
      assert.ok(job.includes("RUVIFORM_OBS_TUPLE_CONTRACT: consumer-verify-tuple/v2"),
        `${lane.runId} must pin tuple contract identity for the emitter`);
      assert.ok(job.includes("RUVIFORM_OBS_RUN_ID: ${{ github.run_id }}"),
        `${lane.runId} must pin workflow run identity for the emitter`);
      assert.ok(record.includes(`--obs-cases "${consumer}-${lane.slug}=$RUNNER_TEMP/${artifact}"`),
        `finalize must ingest only the strict artifact for ${lane.slug}`);
      assert.ok(record.includes(`（${lane.owner} Owner`),
        `${lane.slug} target-absent row must keep owner ${lane.owner}`);
      const absentRows = record.split("\n").filter((line) =>
        line.includes(`-${lane.slug}|`) && line.includes('"not_run"'));
      assert.equal(absentRows.length, 1,
        `${lane.slug} must have exactly one target-absent not_run row`);
      assert.ok(absentRows[0].includes("代用の偽 pass 禁止"),
        `${lane.slug} target-absent row must forbid substitute lanes`);
      assert.ok(record.includes("OBS oracle probe 未完了（consumer checkout/tuple 未確立）"),
        `${lane.slug} probe-incomplete branch missing`);
    }
    if (name === "verify-synvelis") {
      assert.ok(record.includes("rf628_oracle/rf628_oracle_rt_alloc/test-rt/test-full 代用の偽 pass 禁止"),
        "SV non-interference target-absent row must forbid broad/rt substitute lanes");
      assert.ok(!record.includes('"OBS PCM/RT/Project non-interference oracle" "-"'),
        "SV non-interference oracle must not remain a static command-less row");
      assert.ok(!record.includes("canonical test file/command 未定義"),
        "SV non-interference oracle must not keep the stale undefined-canonical reason");
    }
  });
}

test("contract: OBS canonical map matches doc chain and honest evidence boundary", () => {
  const spec = readFileSync(OBS_SPEC_MD, "utf8");
  for (const text of [
    "crates/al-cli/tests/observability.rs",
    "mise run test al-cli --test observability",
    "crates/al-cli/tests/obs_noninterference.rs",
    "mise run test al-cli --test obs_noninterference",
    "crates/synvelis-app/tests/logging.rs",
    "mise run test synvelis-app --test logging",
    "crates/synvelis-app/tests/obs_noninterference.rs",
    "mise run test synvelis-app --test obs_noninterference",
    "obs-logging-oracle",
    "obs-noninterference-oracle",
    "scarecrow173/audio-lens#127",
    "scarecrow173/synvelis#28",
  ]) {
    assert.ok(spec.includes(text), `OBS spec canonical map missing: ${text}`);
  }
  for (const text of [
    "lane outcome や通常 stdout から推測して埋めない",
    "consumer Cargo.lock の rf628 版情報から転用しない",
    "`obsCases` は `cases` / `caseVerdicts` / workflow status / overall acceptance に昇格しない",
    "local contract test green は実 lane Pass ではない",
  ]) {
    assert.ok(spec.includes(text), `OBS spec honest-evidence boundary missing: ${text}`);
  }
});

test("contract: boundary guard task stays --offline (fetch, not online relaxation)", () => {
  // run42348131128 の修復は guard の offline 契約を緩めない — 欠落依存の取得は
  // 候補 fetch 側で行う。`--offline` を落とすと fresh-cache 条件の退行が
  // online 化で隠れ、guard の別契約（online 許容）へすり替わる。
  const begin = miseSrc.indexOf("[tasks.check-ui-driver-boundary]");
  const end = miseSrc.indexOf("[tasks.test-ui-driver-contract]");
  assert.notEqual(begin, -1, "check-ui-driver-boundary task missing from mise.toml");
  assert.notEqual(end, -1, "test-ui-driver-contract task missing from mise.toml");
  const task = miseSrc.slice(begin, end);
  assert.ok(/gui-boundary-guard -- --offline/.test(task),
    "check-ui-driver-boundary must keep the --offline guard contract");
});

test("contract: concurrency group keys on the full tuple, not just refs", () => {
  // B-1: group が RF SHA + Consumer ref のみだと、同 ref・別 expected SHA /
  // extra tasks の run が pending 置換で証拠なく cancel される。tuple の全
  // 要素を key に含める。
  const group = src.match(/group: (consumer-verify-.+)\n/);
  assert.ok(group, "concurrency group missing");
  for (const part of [
    "inputs.ruviform_rev || github.sha",
    "inputs.audiolens_ref",
    "inputs.synvelis_ref",
    "inputs.audiolens_expected_sha",
    "inputs.synvelis_expected_sha",
    "inputs.audiolens_extra_tasks",
    "inputs.synvelis_extra_tasks",
  ]) {
    assert.ok(group[1].includes(`\${{ ${part} }}`), `concurrency group must include ${part}`);
  }
  assert.ok(/cancel-in-progress: false/.test(src));
});

test("contract: expected-SHA guard is fail-closed in both lanes", () => {
  assert.equal((src.match(/tuple_mismatch/g) ?? []).length >= 2, true);
  assert.equal((src.match(/EXPECTED_SHA/g) ?? []).length >= 4, true);
});

test("contract: dispatch inputs never interpolate into run: scripts", () => {
  // ${{ inputs.* }} inside a run: block executes before validation can reject
  // it — all inputs must reach bash via env instead.
  const runs = [...src.matchAll(/run: \|([\s\S]*?)(?=\n\s{6}- name:|\n\s{2}\w|\n\w|$)/g)].map((m) => m[1]);
  for (const [i, body] of runs.entries()) {
    assert.ok(!/\$\{\{ inputs\./.test(body), `inputs.* interpolated into run: script #${i}`);
  }
});

test("contract: UI headless lanes wired on both consumers", () => {
  for (const lane of ["sync-ui-deps", "setup-ui", "check-ui", "test-ui"]) {
    assert.ok(audiolens.includes(`mise run ${lane}`), `audiolens lost ${lane}`);
    assert.ok(synvelis.includes(`mise run ${lane}`), `synvelis lost ${lane}`);
  }
  assert.ok(audiolens.includes("check-ruviform-rev.mjs --require-vendor"));
  assert.ok(synvelis.includes("check-ruviform-rev.mjs --require-vendor"));
  // synvelis post-build manifest leg must run after build-ui (vacuous before)
  const build = synvelis.indexOf("mise run build-ui");
  const post = synvelis.lastIndexOf("check-ruviform-rev.mjs --require-vendor");
  assert.ok(build >= 0 && post > build, "synvelis require-vendor must follow build-ui");
});

test("contract: extra tasks are validated and per-task recorded", () => {
  for (const job of [audiolens, synvelis]) {
    assert.ok(/IFS=',' read -ra tasks/.test(job), "extra task loop missing");
    assert.ok(/extra: mise run \$t/.test(job), "extra task lane record missing");
    const taskCaseIds = job.split('--case-id "${CONSUMER_NAME}-extra-task-${t}"').length - 1;
    assert.equal(taskCaseIds, 2, "pass/fail extra task records must both use the stable task-name suffix");
    assert.ok(!job.includes('--case-id "${CONSUMER_NAME}-extra-task"'),
      "fixed extra task case_id collides across multi-task input");
    assert.ok(/env\.EXTRA_TASKS != ''/.test(job), "extra step must gate on input presence");
  }
  assert.ok(/\^A-Za-z0-9\]\[A-Za-z0-9_-\]\*\$/.test(preflight) || /A-Za-z0-9_-\]\*\$/.test(preflight));
  assert.ok(/max 8|too many extra tasks/.test(preflight));
});

test("contract: summary keeps not-run-is-not-pass enforcement + tuple table", () => {
  assert.ok(/all not_run\/unsupported|no consumer lane produced evidence/.test(summary));
  assert.ok(/unsupported/.test(summary), "unknown/unsupported statuses must not pass");
  assert.ok(/resolved_sha/.test(summary), "tuple table lost resolved sha");
  assert.ok(/consumer-verify-tuple\/v2/.test(summary), "contract id missing from summary");
});

test("contract: summary aggregates both consumer evidence artifacts into case verdict evidence", () => {
  assert.ok(/actions\/download-artifact@/.test(summary), "summary must download per-consumer evidence artifacts");
  assert.ok(/pattern: consumer-evidence-\*-attempt-\$\{\{ github\.run_attempt \}\}/.test(summary), "download pattern must select both per-consumer evidence artifacts");
  assert.ok(/merge-multiple:\s*true/.test(summary), "artifact download must merge both evidence files into one directory");
  assert.ok(/"\$EV" aggregate/.test(summary), "summary must invoke evidence.mjs aggregate");
  assert.ok(/--audiolens "\$ARTIFACT_DIR\/consumer-evidence-audiolens\.json"/.test(summary),
    "aggregate must read the AudioLens artifact");
  assert.ok(/--synvelis "\$ARTIFACT_DIR\/consumer-evidence-synvelis\.json"/.test(summary),
    "aggregate must read the Synvelis artifact");
  assert.ok(/consumer-evidence-cross-consumer-aggregate-attempt-\$\{\{ github\.run_attempt \}\}/.test(summary),
    "aggregate artifact name must be attempt-unique");
  assert.ok(/if-no-files-found: error/.test(summary), "missing aggregate artifact must fail closed");
});

test("contract: evidence.mjs checkout is the dispatch ref (no candidate ref)", () => {
  const checkouts = [...src.matchAll(/uses: actions\/checkout@[\w.]+/g)];
  assert.ok(checkouts.length >= 3, "preflight + both verify jobs need ruviform checkout");
  assert.ok(!/with:\s*\n\s+ref: \$RUVIFORM_REV/.test(src) && !/ref: \$\{\{ env\.RUVIFORM_REV \}\}/.test(src),
    "script source must be the dispatch ref, not the candidate SHA");
});

// ---------------------------------------------------------------------------
// Case schema v2 (Issue #294 first slice — #627 contract §2)
// ---------------------------------------------------------------------------

// Every rec() first argument must be a Case spec:
//   "${CONSUMER_NAME}-<slug>|<level>|<environment_kind>|<requirement>[|<resolved_sha>[|<oracle>[|<fixture_version>]]]"
// where the classification tail is either the shared $DEF default
// (OS-L1|deterministic-backend|Required) or an explicit honest literal for
// non-default depths. The optional oracle+fixture_version pair is only
// meaningful together with a resolved sha (candidate-bound oracle rows).
// Old-style `rec "<name>" ...` calls (no spec) are a contract violation —
// evidence.mjs lane would reject them at runtime.
const CASE_SPEC_RE =
  /^"\$\{CONSUMER_NAME\}-[a-z0-9-]+\|(?:\$DEF|OS-L1\|deterministic-backend\|Required|GUI-L2\|real-window\|Required|EXT-L3\|test-plugin\|Required|OS-L1\|physical-device\|Required)(?:\|\$RUVIFORM_REV(?:\|[a-z0-9_]+\|\$FIXTURE_VER)?)?"$/;

// OBS oracle rows (Issue #281) intentionally omit fixture_version: unlike the
// rf628 oracle rows, their canonical tests do not consume the versioned
// ruviform-audio-test fixture. The schema tail is therefore
// |resolved_sha|oracle (no trailing fixture field) and is pinned exactly here
// instead of widening the rf628 oracle+fixture contract above.
function isCaseSpec(spec) {
  if (CASE_SPEC_RE.test(spec)) return true;
  for (const slug of ["obs-logging-oracle", "obs-noninterference-oracle"]) {
    for (const oracle of ["observability", "obs_noninterference", "logging"]) {
      if (spec === '"${CONSUMER_NAME}-' + slug + '|$DEF|$RUVIFORM_REV|' + oracle + '"') return true;
    }
  }
  return false;
}

for (const [name, job] of [
  ["verify-audiolens", audiolens],
  ["verify-synvelis", synvelis],
]) {
  test(`contract: ${name} every rec() call carries a Case schema spec`, () => {
    const specs = [...job.matchAll(/rec "([^"]+)"/g)].map((m) => `"${m[1]}"`);
    assert.ok(specs.length >= 15, `expected >=15 lane rows, got ${specs.length}`);
    for (const spec of specs) {
      assert.ok(isCaseSpec(spec), `rec spec must be a Case declaration: ${spec}`);
    }
    // default classification constant exists and is the headless/infra default
    assert.ok(/DEF="OS-L1\|deterministic-backend\|Required"/.test(job), "DEF default classification missing");
    // resolved_ruviform_sha is bound only on candidate-bound rows. The count
    // is derived from record branches, not lane count: GUI boundary/semantic
    // rows (2 lanes x 3 branches = 6), rf628 oracle file rows (AL 1 file x 3
    // branches = 3; SV 2 files x 3 branches = 6), and OBS oracle file rows
    // (AL logging+non-interference 2 files x 3 branches = 6; SV
    // logging+non-interference 2 files x 3 branches = 6). OBS rows omit
    // fixture_version honestly.
    const rshaRows = specs.filter((s) => s.includes("$RUVIFORM_REV"));
    const expectedRsha = name === "verify-audiolens" ? 15 : 18;
    assert.ok(rshaRows.length === expectedRsha,
      `expected ${expectedRsha} candidate-bound rows (gui 6 + rf628 file rows + OBS file rows), got ${rshaRows.length}`);
    for (const s of rshaRows) {
      assert.ok(/-(gui-(boundary|semantic)|rf628-oracle(-rt-alloc)?)\|/.test(s)
        || s.includes("-obs-logging-oracle|") || s.includes("-obs-noninterference-oracle|"),
        `resolved sha only on gui/oracle rows: ${s}`);
    }
    // oracle rows carry oracle id + fixture_version as a required pair —
    // one row per 3-branch record call (AL 1 file, SV 2 files)
    const oracleRows = specs.filter((s) => s.includes("$FIXTURE_VER"));
    const expectedOracle = name === "verify-audiolens" ? 3 : 6;
    assert.ok(oracleRows.length === expectedOracle,
      `expected ${expectedOracle} oracle rows (3 branches per file), got ${oracleRows.length}`);
    for (const s of oracleRows) {
      assert.ok(/\|rf628_oracle(_rt_alloc)?\|\$FIXTURE_VER"$/.test(s),
        `oracle row missing oracle+fixture tail: ${s}`);
    }
  });

  test(`contract: ${name} direct lane calls declare all required Case fields`, () => {
    // lane invocations outside rec() (resolution tuple rows, extra-task loop)
    // must pass the same required flags — a row missing them fails finalize.
    // every `lane --file` call site inside this job must contain the flags
    const segments = job.split('node "$EV" lane --file "$LANES_FILE"').slice(1);
    for (const seg of segments) {
      const head = seg.slice(0, 600);
      for (const flag of ["--case-id", "--level", "--environment-kind", "--requirement"]) {
        assert.ok(head.includes(flag), `direct lane call missing ${flag}: ${head.slice(0, 120)}`);
      }
    }
    assert.ok(segments.length >= 5, `expected >=5 direct lane call sites, got ${segments.length}`);
  });

  test(`contract: ${name} fallback evidence uses schemaVersion 2 + contract v2`, () => {
    assert.ok(/"schemaVersion":2,"kind":"consumer-verify-evidence","contract":"consumer-verify-tuple\/v2"/.test(job),
      "finalize-failure fallback must emit schemaVersion 2 with contract v2");
    assert.ok(!/"schemaVersion":1/.test(job), "stale schemaVersion 1 fallback remains");
  });
}

test("contract: non-default Case classifications are honest (no new pass)", () => {
  // GUI-L2 real-window rows stay `unsupported`; EXT-L3 test-plugin stays
  // `unsupported`; macOS real-OS stays `unsupported`. None may gain a pass.
  for (const [name, job] of [
    ["verify-audiolens", audiolens],
    ["verify-synvelis", synvelis],
  ]) {
    assert.ok(/gui-real-window\|GUI-L2\|real-window\|Required" "GUI visual\/OS \+ 実 window lanes" "-" "real-window host" "unsupported"/.test(job),
      `${name}: real-window row must stay unsupported`);
    assert.ok(/macos-os\|OS-L1\|physical-device\|Required" "macOS\/実 OS lanes" "-" "os-specific" "unsupported"/.test(job),
      `${name}: macOS real-OS row must stay unsupported`);
  }
  // synvelis plugin dock is the only EXT-L3 row and stays unsupported
  assert.ok(/plugin-native-dock\|EXT-L3\|test-plugin\|Required" "PLUGIN-NATIVE-DOCK \(実 plugin binary\)" "-" "real-plugin" "unsupported"/.test(synvelis),
    "synvelis plugin-native-dock must stay unsupported");
  assert.ok(!/EXT-L3/.test(audiolens), "audiolens has no plugin-dock lane — no EXT-L3 row expected");
});
