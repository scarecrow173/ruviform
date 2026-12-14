# ruviform-io-symphonia

[コンテナの分離と音声の復号](src/lib.rs)を行う非 RT 用バックエンドです。
コンテナやコーデックを識別できても、そのストリームを復号できるとは限りません。
出力用のエンコーダーとマルチプレクサーは提供しません。

## 復号経路の選択

- 通常の [`SymphoniaDemuxer`](src/demuxer.rs) では、再生用の planar f32 に
  `make_decoder`、元の尺度を保つインターリーブした f64 に `make_native_decoder` を使います。
  [要求したモード](../ruviform-media-io/src/decode.rs)に対応しない場合は
  `Unsupported` で、別の精度に自動で切り替えません。
- [機能 `mp4` と `aac`](Cargo.toml)：`mp4` はコンテナの分離を有効にします。
  AAC の復号には `aac` が必要で、こちらは `mp4` も有効にします。
- **`opus-decode`** はネイティブの libopus を使う[専用経路](src/opus_decoder.rs)です。
  通常の `capabilities()` に Opus は追加されません。`UntrimmedOpusDemuxer` で
  選択した 1 トラックを、48 kHz・モノまたはステレオの Canonical f32 として復号します。
  出力には先頭と末尾の余分なサンプルも含まれます。提示用の区間はコンテナの情報で
  一度だけ切り出し、生のサンプル位置をそのまま提示時刻にしないでください。

## 入力の所有権

`open_demuxer` は入力を所有します。借用した `Read + Seek` には
[`with_borrowed_demuxer`](src/borrowed.rs) を使います。呼び出し元が読み出しを担当し、
クロージャーは別スレッドで動きます。そこで呼び出し元の作業完了を待つとデッドロックします。
