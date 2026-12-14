# ruviform-audio

新しいルーティングには [`typed`](src/typed/mod.rs) を使います。
[準備、実行、回収の責務](src/lib.rs)は処理の種類で異なります。

- **リアルタイム**：計画のコンパイルと公開は非 RT で行います。公開はコールバックが
  新しい計画を使い始めたことを意味しません。処理は `RtRuntime` の所有者に任せ、
  使い終えた資源は制御側で回収します。
- **オフライン**：状態を引き継ぐ処理は [`render::PreparedRender`](src/render.rs)
  で順番に進めます。並列化は[独立して処理できる解析窓](../ruviform-cli-sample/examples/spectrum_recipe.rs)
  などに限ります。レンダリングの進捗と出力ファイルの公開完了は別です。
- **従来の pull 経路**：`Session` は `Graph`、`GraphPlan`、`PlanSwap` を使います。
  typed への自動移行も、typed が失敗したときの pull への自動切り替えもありません。
  従来の経路はロックフリーではありません。

デバイスは [`ruviform-audio-core` のポート](../ruviform-audio-core/src/device.rs)
を介して扱います。音声コールバックには確保、待機、OS 呼び出しを持ち込みません。
