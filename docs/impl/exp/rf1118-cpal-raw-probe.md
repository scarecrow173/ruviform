---
id: "IMPLEXP-Rf1118CpalRawProbe01"
type: "impl-exp"
status: "proposed"
title: "rf#1118 CPAL raw scheduling probe 実験記録"
created: "2026-12-03"
updated: "2026-12-03"
owners:
  - "scarecrow173"
relations:
  verifies:
    - "docs/test-specs/rf1118-cpal-raw-probe.md"
  references:
    - "docs/impl/ir/rf1118-cpal-raw-probe.md"
metadata:
  issue: 1118
---

# rf#1118 CPAL raw scheduling probe 実験記録

## ローカル実行の観測

開発 worktree には virtual render endpoint が provisioned されていないため、manual ignored test の実走は行っていない。endpoint 不在時は Native probe と同様に harness が `NotRun` で終了する設計であり、欠測を正常扱いしない。provisioned runner の manual workflow 実行がこの slice の EXT-L3 証拠入口である。

## ローカルで確認したこと

- vendored CPAL が feature off/on 両方で compile できること（補助証拠、canonical = mise）。
- feature unification により `rf1118-diagnostics` が test build graph にのみ適用されること（`cargo tree -e features -i cpal`、補助証拠）。
- probe test target が compile され、非 ignored test 4 件が pass すること（canonical: `mise run test ruviform-audio-test`）。
- workflow YAML が actionlint を通過すること。

## 判定に使えないこと

ローカルでは stream が開かれていないため、burst trigger、raw QPC regression、説明モデル残差、IAudioClock2 の結果、CPAL/adapter 対応付けについて何も結論できない。これらは provisioned endpoint での workflow 実行を待つ。
