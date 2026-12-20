# ruviform-io-wav

音声を WAV に書き出すための非 RT 用クレートです。
[既定の形式と量子化規則](src/lib.rs)は、すべての入出力経路の仕様ではありません。

- **通常の書き出し**：`WavEncoder` は planar f32 を受け取ります。
  [`WavMuxer::new`](src/muxer.rs) は 1 ストリームの RIFF/WAVE を書き、
  容量を超えても自動で RF64 に切り替えません。
- **長尺・開始時刻・制限付きメタデータ**：[`plan_wav`](src/size.rs) でサイズを確認し、
  RF64 には `WavMuxer::with_options` と `WavWriteOptions::rf64()` を使います。
  `with_bext_time_reference` は `bext` に
  [午前 0 時からのサンプルフレーム数](src/bext.rs)を記録し、u64 の生値を
  24 時間の内外にかかわらず保存します。すでに承認済み metadata を持つ chain では
  全 field を保ち、reference だけを更新します。持たない chain では reference 以外を
  zero-fill した v0 を作ります。`with_bext_metadata` は検証済みの
  [`BextMetadata`](src/bext.rs) を 1 個の `bext` として書きます。未検証の生 chunk、
  loudness、一般の BWF 対応ではありません。
- **f64 の保持**：[`NativeF64WavWriter`](src/native_f64.rs) はインターリーブした
  f64 を f32 に変換せず、ビット列のまま RIFF に保存します。記録するのは
  チャンネル数であり、スピーカー配置ではありません。
- **RF64 の読み込み**：[機能 `rf64-read`](Cargo.toml) で
  [`Rf64PcmReader`](src/rf64_reader.rs) を選べます。返すのは生パケットで、復号はしません。

書き出し完了の確認には、muxer の `finalize()` または f64 writer の `finish()` が返す
`WavReceipt` を使います。`Drop` は完了を保証しません。
[ファイルの公開と復旧](../ruviform-io-file/README.md)は別の処理です。

## 移行メモ

- Issue #1837 以降、`bext` の time reference を 24 時間未満に制限する書き出し側の
  検証はありません。この拒否に依存する呼び出し側は、options を作る前に
  [`BextTimeReference::within_day`](src/bext.rs) で strict な日界契約を検査してください。
- `WavWriteOptions` は可変長の承認済みメタデータを保持するため `Copy` ではなくなり、
  メタデータを付ける builder も `const fn` ではありません。再利用する場合は `clone()` してください。
