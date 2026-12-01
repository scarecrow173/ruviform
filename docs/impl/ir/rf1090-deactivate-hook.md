---
id: "IMPL-rf1090deactivatehook"
type: "impl"
status: "completed"
title: "rf#1090 audio deactivate hook と実 ABI の stale write 検証"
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
    - "docs/impl/ir/rf1090-stale-write-negative-matrix.md"
metadata:
  experiments:
    adopted: []
    rejected: []
---

# Audio deactivate hook と実 ABI の stale write 検証

## ライフサイクル

既存の audio `Deactivate` はホストの状態だけを `Initialized` に戻していたため、ABI 側は active のままだった。`Plugin::deactivate` と `ErasedPlugin::deactivate` に既定で何もしない non-RT hook を追加した。L0 の直接呼び出しと共有セル、および L1 runner は、`Activated` からの遷移を検証し、hook 成功後に `Initialized` へ遷移する。共有セルと runner は activation のフレーム上限も解除する。hook が失敗した場合は遷移しないため、L1 proxy と runner は同じ状態を保持する。既存の wire command、バージョン、共有メモリと RT callback は変更していない。

CLAP は停止済みの processor を `PluginInstance::deactivate` に渡す。インスタンスが active の間は引き続き再走査を拒否する。VST3 は `setProcessing(false)` の成功後、`setActive(false)` に成功した場合だけ非 active に戻る。両 adapter は activation 用のバッファを解放し、インスタンスを破棄せずに再 activate できる。再走査の結果は次の activation 用の event routing に反映する。静的な discovery 用の `params()` は変更しない。

## PCM 検証

同じ `test_dynamic_params` インスタンスを `Processing` で graph に attach して、構成 A の id 1 token を発行する。B/C への変更時は毎回、Stop → Deactivate → RFDP restore → notice drain → 再列挙 → Activate → Start の順で実行する。bridge は host の `Invalidated` と新しい snapshot を観測する。generation と revision は A/B/C でそれぞれ 1/2/3 となる。

Windows x64 の `mise run test-l1-real-plugin`（exit 0）で、両 ABI の N1–N5 と、この行列に対応する AC3/AC4 の実 ABI 部分を確認した。B では同名 id 2 を実際に操作してから旧 id 1 の write を `ParamRemoved` として拒否し、PCM の倍率が 2.0 のままであることを確認する。C では再追加された id 1 に旧 token を使うと `CapabilityGenerationMismatch` となり、新 token を使うと倍率が 2.0 から 2.5 に変わる。id 99 は token 発行時に `UnknownParam`、raw ID だけの plan は `NoTokenForParam` となり、倍率は変わらない。判定には L1 子プロセスから実際に返ったステレオ PCM を使い、起動直後や underrun の代替出力は数えない。

[機械可読の行列とコマンド結果](../../../evidence/rf1090/postattach-pcm.json) はローカル検証の記録であり、統合受入は merge 後の対象 SHA の CI で判定する。VST3 の結果は fixture-private fault injection に対する stale rejection の証拠に限る。標準 VST3 の動的削除は `Unsupported` のままとし、市販 plugin の互換性を示すものではない。CLAP も能力マトリクスの `Verified` には昇格しない。

## 未対応の作業

N6–N10、RT direct runtime proof の拡張、consumer migration、merge 後の CI による統合受入と Issue close は対象外。docs index は Coordinator が統合時に整備する。形式検証は未実施であり、PCM 回帰試験を形式証明とは扱わない。
