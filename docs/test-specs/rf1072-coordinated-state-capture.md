---
id: "TSPEC-rf1072coordinatedcapture"
type: "test-spec"
status: "proposed"
title: "rf#1072 coordinated state capture agreement foundation test spec"
created: "2026-11-29"
updated: "2026-11-29"
owners: []
relations:
  source:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
  verifies:
    - "docs/specs/rf1072-coordinated-state-capture.md"
    - "docs/designs/rf1072-coordinated-state-capture.md"
  defers:
    - "real ABI fixture negative matrix"
    - "production runner positive pass-through tests"
---

# rf#1072 — coordinated state capture agreement foundation test spec

## canonical lanes

- `mise run test ruviform-plugin-core`
- `mise run test ruviform-plugin-host`
- `mise run test ruviform-audio-plugin-bridge`
- downstream nonbreakage: `mise run check/lint/test ruviform-plugin-export`, `check/test ruviform-plugin-vst3`, `check/test ruviform-plugin-clap`

## required test matrix

| case | expected | implementation |
| --- | --- | --- |
| token begin at stable boundary + exact echo capture | Pass, `VerifiedAgreement` | host fixture tests |
| consumed token reuse | Pass, `InvalidValue` | core issuer/L0/L1 tests |
| mismatched or unknown token | Pass, `InvalidValue` | core issuer/L0 tests |
| restore after begin | Pass, prior token stale | L0/L1 tests |
| processing boundary | Pass, agreement begin/capture fail closed | core/L0 tests |
| default byte-only plugin | Pass, `Unsupported`, no implicit coordination | L0 fixture tests |
| ad-hoc stable capture | Pass, `HostStableBoundary`, not verified | L0/L1 tests |
| ad-hoc processing capture | Pass if bytes succeed but `Unverified` | provenance rule/unit coverage |
| wire v11 command/reply roundtrip | Pass | wire tests |
| unknown capture scope/mode/provenance discriminant | Pass, decode `Malformed` | wire tests |
| L1 test-worker propagation | Pass, metadata lossless | `l1_proxy_e2e` composite test |
| production runner without capture bit | Pass, defined `Unsupported` | composite runner test when runner artifact exists |
| bridge matrix separation | Pass, independent dimension | cap unit and bridge e2e tests |
| real ABI VST3/CLAP fixture positive | NotRun/out of scope | evidence must say so |
| production positive pass-through | Unsupported/out of scope | evidence must say so |

## evidence rule

Passは実際に実行しexit 0だったlaneだけに付ける。artifact不在・時間・環境で実行できないlaneはNotRun/Failとし、補助的な直接cargo実行は「補助証拠（canonical = mise）」と明記する。merge後CIが統合検証であり、local passをintegration acceptanceへ転用しない。
