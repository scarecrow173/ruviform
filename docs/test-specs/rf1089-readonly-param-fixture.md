---
id: "TSPEC-rf1089readonlyparam"
type: "test-spec"
status: "proposed"
title: "rf#1089 read-only parameter fixture test spec"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "docs/specs/rf1089-readonly-param-fixture.md"
    - "docs/designs/rf1089-readonly-param-fixture.md"
  verifies:
    - "docs/specs/rf1089-readonly-param-fixture.md"
    - "docs/designs/rf1089-readonly-param-fixture.md"
---

# rf#1089 — read-only parameter fixture test spec

## canonical lanes

- `mise run fmt-check`
- `mise run check ruviform-plugin-test-vst3` / `lint` / `test`
- `mise run check ruviform-plugin-test-clap` / `lint` / `test`
- `mise run check ruviform-plugin-host` / `lint` / `test`（host 側は編集しないが、real host 経路の downstream 検証として実行）
- `mise run check-l1-real-plugin` / `lint-l1-real-plugin` / `test-l1-real-plugin`

`test-l1-real-plugin` は fixture cdylib と runner binary を build し、`#[ignore]`-gated の real-test-plugin e2e を明示選択する正規 lane。missing artifact は Pass ではなく assertion failure。cargo 直接実行は補助証拠（canonical = mise）と明記する。

## test matrix

### L0（`tests/host_path.rs`、両 ABI）

| test | 観測点 |
| --- | --- |
| `reports_gain_param_in_plain_domain`（更新） | production ABI 列挙が 2 件。id 0 `Gain` `[0,2]` default 1、id 1 `ReadOnlyMeter` `[0,1]` default 1 |
| `readonly_param_typed_reject_positive_control_and_isolation`（新規） | 下記の複合 oracle |
| `processes_audio_with_sample_accurate_gain_events`（既存） | writable regression — 変更なしで通ること |

複合 oracle の構成:

1. production ABI 列挙の `ParamInfo` に対する typed reject matrix（`TimedEvent`/`BlockBoundary` → `ReadOnly`、`Immediate` → `UnsupportedMeans`、gain は `Ok`）。
2. `ParamTargetTable` への両 target の bind と generation pin。reject された write が transport plan に入らず、`ParamDispatchLedger` に readonly target の entry がないこと、writable target だけが `Scheduled` で記録されること。
3. writable positive control が real ABI process 経路で PCM に反映されること（frame 8 以降 ×1.5、bit-exact）。
4. rogue direct event（read-only id、normalized 0.0）を注入しても ×1.5 出力が持続すること — 誤配送なら無音に落ちるため negative isolation の証拠。
5. 第2 instance が unity gain law を描く instance isolation。
6. reject 後に `resolve_pin` が元 generation で解決し、descriptor/parameter enumeration が bit-identical であること。

### L1（`tests/l1_real_test_plugin_e2e.rs`、両 ABI、`#[ignore]` + `l1-runner` feature）

| test | 観測点 |
| --- | --- |
| `real_test_plugin_l1_readonly_typed_reject_and_positive_control`（新規） | 下記 |

1. 同一 binary の production ABI 列挙（in-process probe — L1 wire に metadata query がないため design で規定した構成）に対する typed reject。
2. plan/ledger oracle（L0 と同一）。
3. out-of-process child を spawn して `Processing` まで駆動し、constant input `0.5/-0.25` に対して accepted gain write（normalized 0.75）と rogue read-only event を全 call で送出。matched block（`passthrough_submits` delta 0）が bit-exact に unity または ×1.5 のいずれかであること、×1.5 を一度観測した後に unity へ regress しないこと、delivered ≥ 8、scaled を実際に観測すること。
4. session 後に pinned generation が解決し、fresh な production 列挙が同一であること。

### 既存 regression

- 両 crate の unit test / host_path test 全体、`ruviform-plugin-host` の test が無変更で通ること。`test_gain` 以外の fixture（fault/stateful/instrument/editor/single）の parameter surface は不変。

## NotRun/Unsupported の扱い

skip、missing artifact、不足権限、unsupported environment は Pass とみなさない。実行できない lane は evidence と PR 本文に NotRun/Unsupported と理由・後続を記録する。
