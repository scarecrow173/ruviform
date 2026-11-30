---
id: "IMPL-rf1090adapterscan"
type: "impl"
status: "completed"
title: "rf#1090 VST3・CLAP の初期 parameter snapshot"
created: "2026-12-01"
updated: "2026-12-01"
owners: []
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1090"
  implements:
    - "docs/designs/rf1090-postattach-param-contract.md"
  verified-by:
    - "docs/test-specs/rf1090-postattach-param-contract.md"
  depends-on:
    - "docs/impl/ir/rf1090-host-wire-snapshot.md"
    - "docs/impl/ir/rf1090-bridge-generation-validation.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# VST3・CLAP の初期 parameter snapshot

## 初期化と公開

`Initialize` 成功後、host は初期化したインスタンスの `Plugin::enumerate_parameters` を呼ぶ。adapter は `ParamInfoOwned` の全行を返し、host の tracker が generation 1 として公開する。`GetParameterSnapshot` は registry の読取りだけで、初期化後に再走査するのは明示的な `ReenumerateParameters` だけである。RT callback、event apply、render には走査を追加していない。

`Plugin::params()` は従来どおり load 時の discovery 用テーブルを返す。再走査ではこのテーブルを参照・更新せず、名前と単位を行ごとの `String` に格納する。上限を超えた件数、読めない行、重複 ID、不正な範囲や既定値は `PluginFailed` とし、読めた部分だけを返す方法は採らない。初回の失敗では registry は `Unknown` のまま、明示的な再走査の失敗では直前の状態・世代・revision を保持する。scan hook を持たない plugin の `Unsupported` と初回の static fallback は変更していない。

## ABI ごとの境界

- **CLAP:** `!Send` の `PluginInstance` から main-thread handle を取得し、実インスタンスが非 active のときだけ `clap.params` を走査する。拡張がないインスタンスの parameter は 0 件。拡張を問い合わせる関数や拡張の `count` が欠けた場合は、正常な 0 件とは区別して失敗にする。CLAP に unit フィールドはないため単位は空文字列とする。
- **CLAP の再開制約:** 現行 audio host の `Deactivate` は中立 lifecycle を戻すが、CLAP の `deactivate` はインスタンスの破棄時まで呼ばれない。`stop_processing` 後や host 側の状態名だけを根拠に再走査を許可しない。activate 後の動的変更・restart 対応を実証したものではない。
- **VST3:** 初期化済みの `IEditController` から全行を取得する。range と default は controller の plain 値に変換し、`flags` と `stepCount` を中立 flags に写す。`kParamTitlesChanged` は flags・default・stepCount の変更も通知するため、既存の `INFO` に `ALL` を併記する。通知を drain すると既存の host 判定で snapshot は `Invalidated` になり、明示的に再公開するまで current として使えない。VST3 の動的な追加・削除を対応能力には含めない。

## 回帰検証

Windows の正規 lane は `mise run fmt-check`、`mise run {check,lint,test} ruviform-plugin-{core,host}`、`mise run {check,lint,test}-l1-real-plugin`。両形式の `test_gain_static_snapshot` は単一行の Gain PoC ではなく、L1 子プロセスが実 ABI で読み込んだ `test_gain` の `Gain` と `ReadOnlyMeter` について、全フィールド、初期 generation/revision `1/1`、再問い合わせ時の `1/1`、再走査時の `1/2` を照合する。CLAP では active 中の失敗後も同じ snapshot を取得できること、VST3 の controller 単体試験では 2 行目の取得失敗で 1 行目だけを返さないことを確認する。query が hook を呼ばないことは既存の host 呼出回数テストで区別する。

実行結果と再試行は PR の Verification に記録する。ローカルの結果は変更範囲の検証であり、統合検証は merge 後の main SHA の CI で行う。

## 残件

boundary 5 の dynamic fixture、removal 後の stale write と誤配送を区別する両 ABI の negative matrix、RT の direct runtime proof、`evidence/rf1090/`、consumer migration は未実施である。wire schema/version/tag/bit、host command、event payload、shm data plane は変更していない。市販 plugin の互換性は検証していない。docs index は Coordinator が統合時に整備する。
