# ruviform

```toml
[dependencies]
ruviform = { path = "../ruviform", default-features = false, features = ["audio-analysis", "numeric"] }
```

[機能ごとの再公開元](src/lib.rs) は元の型そのもの。既定は空。未収載型は所有クレートから直接利用できる。

- [解析例](tests/analysis_headless.rs): `audio-analysis` は f32 表示経路、`numeric` は f64。相互変換しない。解析器の初期化は非 RT。
- [編集例](tests/daw_headless.rs): `music` の transport と `media-reader` の座標は異なる。`audio-engine` は typed graph。`plugin-host` は未登録から始まり、ABI やデバイスを起動しない。
- `media-time`、`audio-core`、`media-io` は基本型・抽象。Reader と `media-writer` は codec 非選択。`codec-avi`、`codec-symphonia`、`codec-wav` を明示選択する。
- `ui` と `visualization` は独立。GPUI が必要ならアプリだけで `ruviform-ui-gpui = { path = "../ruviform-ui-gpui", features = ["gpui"] }` を選択。`script` は中立契約で、Luau は `script-luau`。
- [独自の列挙実装](tests/neutral_devices.rs) は `audio-device-port` または `midi-device-port` だけでよい。OS の実装は従来の `audio-device` / `midi-device` で追加する。
- [復号例](tests/codec_selection.rs): `codec-mp4` はコンテナ、`codec-aac` は MP4 と AAC 復号を選ぶ。`codec-opus` は明示的な未トリムの 48 kHz Canonical 復号器のみで、通常の `capabilities()` に Opus を追加しない。ビルドには CMake と C コンパイラを用意し、配布条件は各形式・ライブラリごとに別途確認する。
- [Adapter の選択例](tests/feature_ports.rs): `audio-device`、`midi-device`、`plugin-clap`、`plugin-vst3` は個別選択。`mise run test-sdk-ports` で11構成の実行数を確認（Windows の記録には `--windows` 必須）。利用可能性は機器の動作証明ではない。Library の明示ロードは同一プロセス内であり隔離実行を意味しない。

## 入口と所有元

依存の前提は [features](Cargo.toml) で解決される。所有元は `ruviform-` 接頭辞を省略。

| feature | 公開先 | 所有元 |
| --- | --- | --- |
| media-time | media::time | media-core |
| audio-core | audio | audio-core |
| audio-analysis | audio::analysis / audio::dsp | audio-analysis / dsp |
| numeric | numeric::fft / numeric::Error | numeric |
| media-io | media::io | media-io、StreamId は media-core |
| media-reader | media::reader | media-reader |
| media-writer | media::writer | media-io |
| codec-avi / codec-symphonia / codec-wav | media::codec::{avi,symphonia,wav} | io-avi / io-symphonia / io-wav |
| codec-mp4 / codec-aac / codec-opus | media::codec::symphonia | io-symphonia |
| music | music::time / music::transport | media-core |
| audio-engine | audio::graph / audio::engine | graph / audio::typed |
| plugin-host | plugin::host | plugin-host |
| ui | ui::view / ui::window / ui::docking | ui |
| visualization | ui::visualization | viz |
| script / script-luau | script / adapters::luau | script / script-luau |
| audio-device-port / midi-device-port | audio::device / music::midi | audio-core |
| audio-device / midi-device | 対応する port + adapters::audio / adapters::midi | audio-device / midi-device |
| plugin-clap / plugin-vst3 | adapters::clap / adapters::vst3 | plugin-clap::host / plugin-vst3::host |
