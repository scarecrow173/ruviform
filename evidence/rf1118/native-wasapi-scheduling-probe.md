# rf#1118 Native WASAPI scheduling-controlled probe evidence

## この evidence の意味境界

本書は rf#1118 Phase 1 diagnostic slice の実装・ローカル検証証跡である。provisioned endpoint 上の EXT-L3 観測、原因層確定、production 修正の証拠ではない。CPAL 生値比較と upstream SysVAD 比較は後続 slice の `NotRun/Deferred` である。

## 事前宣言

case matrix、固定条件、反復数、停止条件は `docs/test-specs/rf1118-native-scheduling-probe.md` に記録した。合計 14 stream は R01 control、R02 delay sweep、R03 post-burst timing、R04 phase sweep、R08-native snapshot からなる。trigger status は `Burst`/`NoTrigger`/`Unsupported` で、`NoTrigger` を反証とみなさない。

## artifact schema

case ごとに次を出力する。

- `native-wasapi-events-<case>.jsonl`: lifecycle、wait、delay、write chunk の bounded event series
- `native-wasapi-summary-<case>.json`: schema `rf1118-native-wasapi-case-summary/v1`、fixed conditions、facts、trigger/regression analysis、model residual、deferred comparison

write chunk event には host QPC/frequency、padding、buffer/available frames、raw stream position/correlated QPC、device position/correlated QPC、GetBuffer/ReleaseBuffer status、累積供給 frames、API 呼出前後 host QPCが含まれる。API は順次観測であり atomic snapshot ではない。欠測・`S_FALSE`・error・unavailable・overflow は区別する。

## ローカル補助実行（endpoint 不在）

2026-12-03 の開発 worktree で補助証拠として manual ignored test を実行した。endpoint が provisioned されていないため、14 case はすべて stream open 前に `endpoint-absent` を記録し、RunMetadata は `result=not-run` だった。生成物は 14 event series、14 summary、1 RunMetadataで、PowerShell controller は 29 ファイルを copy し、copy failure は 0 だった。

この結果は harness の NotRun 経路と artifact 集約経路を確認する。trigger 非発生、条件付き逆行、説明モデル残差についての証拠ではない。

## workflow lane

`virtual-audio-driver-probe.yml` の独立 stage `native-wasapi-scheduling-probe` は、cargo exit、14 artifact line、14 summary、14 event series、1 RunMetadata、copy failure、metadata identity/result を確認する。既存 os-endpoint baseline/roundtrip/MIDI/fault legs の oracle や stage 判定は変更していない。
