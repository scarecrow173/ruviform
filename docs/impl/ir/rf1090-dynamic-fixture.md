---
id: "IMPL-rf1090dynamicfixture"
type: "impl"
status: "completed"
title: "rf#1090 RFDP パラメータ構成変更 fixture"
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
    - "docs/impl/ir/rf1090-adapter-scan.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# RFDP パラメータ構成変更 fixture

## レイアウトと状態形式

VST3 と CLAP の `test_dynamic_params` は、状態復元で列挙対象を変えるテスト専用プラグインである。
既存 fixture の末尾に登録し、各 ABI の `dynamic.rs` でレイアウトと処理を独立に定義する。

| レイアウト | ID 0 | ID 1 | ID 2 |
| --- | --- | --- | --- |
| A（初期状態） | `Gain` | `Removable` | なし |
| B（削除） | `Gain` | なし | `Removable` |
| C（同一 ID の再追加） | `Gain` | `Removable` | `Removable` |

各パラメータの範囲は `[0, 1]`。既定値は ID 0 が `1`、ID 1 と 2 が `0` である。
入力サンプルに `v0 + 2*v1 + 4*v2` を掛ける。ID 1 と 2 は同名だが係数が異なるため、
同じ値を設定しても試験で出力を区別できる。追加・削除により所属が変わった ID は既定値に戻し、
残った ID の値は保持する。

RFDP v1 は `RFDP`（ASCII 4 バイト）、version（1 バイト、`1`）、
layout ID（1 バイト、A=`1`、B=`2`、C=`3`）、mode（1 バイト）の計 7 バイトである。
mode `0` は通常の復元、その他は失敗注入として拒否する。長さ違い・不明な version や layout ID も、
状態を変更する前に拒否する。保存対象はレイアウトだけであり、DSP 係数は blob に含めない。
VST3 には 7 バイトを raw component state として渡せる。ホストの `SaveState` で取得する場合は、
既存の VST3 state framing に RFDP payload が入る。

## ABI 通知と snapshot

CLAP は非 active のときに変更を適用し、削除した ID と再利用した ID の `clear(ALL)` の後に
`rescan(ALL)` を通知する。active 中は `request_restart` を呼んで復元を拒否する。
復元は非 active の状態で改めて要求する。現行 audio host の `Deactivate` は CLAP の
`deactivate` を呼ばないため、L1 は一度も activate していない `Initialized` で実行する。

VST3 は単一の component/controller で構成し、`Initialized` で変更を適用して
`restartComponent(kParamTitlesChanged)` を通知する。初期化後の削除は標準外の障害注入
（`fault_injection=true`）であり、標準準拠の動的再列挙や市販プラグインとの互換性を示さない。

L1 は実バイナリを読み込む runner に対し、A の snapshot を取得してから B と C を順に復元する。
通知の drain 前は直前の snapshot が返り、drain 後は旧 generation を持つ `Invalidated` が返る。
明示的な `ReenumerateParameters` で初めて新しい行が公開され、generation と revision が進む。
同じ構成をもう一度走査した場合は revision だけが進む。失敗注入で通知や公開済み snapshot が
変わらないことも確認する。正規入口は `mise run test-l1-real-plugin` で、runner や fixture の欠落は失敗とする。

## 後続の検証

この差分では stale token / raw ID に対する型付き拒否、PCM による誤配送なしの判定、
RT callback の直接計測、最終 `evidence/rf1090/` を扱わない。
ホスト契約は [設計文書](../../designs/rf1090-postattach-param-contract.md) に従う。
