# ruviform-plugin-ofx

OpenFX Image Effect ホストアダプタ — 中立 `VideoPluginInstance` 契約の裏側で、
実 foreign ABI 経路（pinned upstream OpenFX headers + 実 DLL/SO/dylib ロード）
により L0 same-process 同期ホスティングを行う（Issue #98）。

## 層・許可依存

- 層: 拡張層（adapter — engine と同じ利用側層）
- 許可依存: `ruviform-plugin-core`（中立契約）・`ruviform-video-core`・
  `ruviform-media-core`・`libloading`（ネイティブロード）のみ。
  `cc` は build/dev 依存のみ（C bridge・fixture コンパイル）。SDK/外部クレートの
  型・エラー・feature 名を公開 API に露出しない。

## RT 契約

全操作 NONRT（`render` を含む）— 制御プレーン同期呼び出し。
audio `process` 系の RT 保証とは別経路。

## 現状

`OfxHost::load_library` が実 OFX DLL を admission（`Load`/`Describe`/
`DescribeInContext`）し、C bridge 経由で `CreateInstance`〜`Destroy`・
パラメータ・clip preferences・Rgba8 の単一フレーム同期描画を行う。
描画時刻はエフェクト開始を 0 とする `MediaTime`。出力 fps で端数を保持して
フレーム時刻に変換し、Begin/End の範囲を同じ時刻、step を 1 とする。
全 action 成功後のみ画素・出力 PTS（指定時刻）・入力の duration と色を反映する。

## L1（out-of-process）境界

video 専用の `run_video` とフレーム共有メモリは #118 の実装を使用する。
`cargo test -p ruviform-plugin-ofx --features l1-fixture --test l1_fixture`
は別プロセス内でビルド済みの OpenFX C fixture を実 ABI で開き、親側から
lifecycle、パラメータ、RGBA8 の画素、時刻、終了を検証する。
この runner はテスト専用で、任意の OFX プラグインの探索・ロードや
音声用の L1 経路は提供しない。

## 関連

- vendored pinned headers: `vendor/openfx/`（`manifest.json` に sha256 記録）
