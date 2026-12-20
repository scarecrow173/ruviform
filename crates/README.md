# crates/

Ruviform ワークスペースのクレート別資料。メンバーは [workspace.members](../Cargo.toml) を参照。
各クレートの責務・許可依存層・RT 制約・実装 Issue の詳細は各クレートの
`README.md` と crate-level doc（`src/lib.rs`）を参照。
宣言依存の一覧は `mise run render-workspace-index` で生成できます。

## SDK

| クレート | 責務 |
| --- | --- |
| [`ruviform`](ruviform/README.md) | 本番用の選択的な再公開 |
| [`ruviform-test`](ruviform-test/README.md) | dev-dependencies 専用のテスト入口 |

## 基盤・観測

| クレート | 責務 |
| --- | --- |
| [`ruviform-math`](ruviform-math/README.md) | SIMD dispatch カーネル層（`math::dsp`） |
| [`ruviform-numeric`](ruviform-numeric/README.md) | 高精度 `f64` オフライン数値・DSP プリミティブ（`fft`/`window`/`vec`/`resample`/`conv`/`linalg`/`corr`/`stft`/`bands`/`xspec`、Issue #150・#152・#153） |
| [`ruviform-rt`](ruviform-rt/README.md) | RT 基盤（`Processor`/`RtProcessor`・`RtContext`・`MasterClock`・SPSC・retire channel・スナップショット交換） |
| [`ruviform-media-core`](ruviform-media-core/README.md) | 規格中立メディアデータモデル（時間・transport・音楽時間・`Error`） |
| [`ruviform-exec`](ruviform-exec/README.md) | 非 RT 実行基盤（スレッド優先度機構・`OfflineDriver`） |
| [`ruviform-vcs`](ruviform-vcs/README.md) | 安定キーの差分走査・3-way 競合分類・オブジェクト名の検証（非 RT、std のみ） |
| [`ruviform-observability`](ruviform-observability/README.md) | 共有観測基盤（core: `Counter`/`Gauge`/`Histogram` writer-reader ペア + source: 登録ポート・Descriptor・`SourceId`/Generation・寿命契約 + record: `ClockContext`/`Correlation`/`EventRecord` + `rt_bridge`: RT→非RT 固定長 Record Bridge — Issue #101 候補・#121 初消費者・#277 OBS-02・#280 OBS-05。`ruviform-rt`/`ruviform-media-core` への一方向依存） |

## Domain foundations

| クレート | 責務 |
| --- | --- |
| [`ruviform-audio-core`](ruviform-audio-core/README.md) | オーディオデータモデル（`SampleRate`・planar buffer view・device ポート trait） |
| [`ruviform-video-core`](ruviform-video-core/README.md) | ビデオデータモデル（フレーム・ピクセル形式） |
| [`ruviform-video-proc`](ruviform-video-proc/README.md) | ビデオ処理カーネル（色変換・`RgbaF32` linear working space 色管理・コンポジット/遷移・feature `icc` で ICC 変換） |
| [`ruviform-dsp`](ruviform-dsp/README.md) | ドメイン型付き audio DSP カーネル（`Window`・`Biquad`・`FirFilter`・`Fft`・`LinearResampler`） |
| [`ruviform-audio-analysis`](ruviform-audio-analysis/README.md) | 解析層（`LevelMeter`・`SpectrumAnalyzer`・`WaveformPeaks`） |

## 汎用ファイル I/O（非 RT 専用）

| クレート | 責務 |
| --- | --- |
| [`ruviform-io-file`](ruviform-io-file/README.md) | staged file publish 型状態・分類済み publish 契約（`StagedFile`/`SealedFile`・`PublishReceipt`/`PublishFailure`・recovery handle — Issue #295。実 OS backend は IO-IMP-02 / Issue #296 で実装済み）+ rooted read capability（handle 相対 no-follow traversal の `rooted` module・内部共有 `vfs` — Issue #304 関連） |
| [`ruviform-io-archive`](ruviform-io-archive/README.md) | アーカイブ基盤 scaffold（共通 Entry/Errors/Limits/Receipts）+ ZIP indexed Reader/Writer・CRC/中央 Directory 検証 + TAR streaming Reader/Writer・USTAR/GNU/PAX・Pending 回復 + extract モジュール（SafeRelativePath・隔離 staging・identity 検証 cleanup・Recovery Handle。IO-IMP-08 / #302・IO-IMP-09 / #303・IO-IMP-10 / #304） |

## 構造化ドキュメント I/O（非 RT 専用）

| クレート | 責務 |
| --- | --- |
| [`ruviform-io-structured`](ruviform-io-structured/README.md) | Serde 型付き構造化ドキュメント I/O（JSON/YAML/TOML `from_reader`/`to_writer`・CSV streaming `CsvReader`/`CsvWriter`・XML streaming `XmlEventReader`/`XmlEventBuffer`・Strict EOF・byte budget・正規化 `DocumentError`・`file` feature で StagedFile publish — Issue #297/#298/#299） |

## 汎用圧縮 I/O（非 RT 専用）

| クレート | 責務 |
| --- | --- |
| [`ruviform-io-compression`](ruviform-io-compression/README.md) | バイトストリーム圧縮（借用 `Encoder`/`Decoder`・明示 `finish`・VerifiedEnd・累積 budget。feature `gzip`/`deflate`/`zstd` — Issues #300/#301） |

## メディア I/O（非 RT 専用）

| クレート | 責務 |
| --- | --- |
| [`ruviform-media-io`](ruviform-media-io/README.md) | メディア I/O 抽象境界（demux/mux・decode/encode の4系統 trait） |
| [`ruviform-io-symphonia`](ruviform-io-symphonia/README.md) | コンテナ分離と音声復号。`mp4` 単独では AAC を有効にせず、`opus-decode` は未トリムの専用経路 |
| [`ruviform-io-avi`](ruviform-io-avi/README.md) | pure-Rust AVI バックエンド（RIFF/AVI demux + PCM audio + DIB video decode） |
| [`ruviform-io-sf2`](ruviform-io-sf2/README.md) | 同一バイト列を検証して SoundFont のプリセットを厳密選択 |
| [`ruviform-io-smf`](ruviform-io-smf/README.md) | SMF の制限付き読取・原本保持・編集書出し |
| [`ruviform-io-wav`](ruviform-io-wav/README.md) | 既定の RIFF/WAVE 出力、明示的な RF64 出力、独立した f64 出力。`rf64-read` は生パケット入力 |

## メディア Reader / Prefetch（mixed-RT）

| クレート | 責務 |
| --- | --- |
| [`ruviform-media-reader`](ruviform-media-reader/README.md) | 汎用メディア Reader・source-frame decode・bounded prefetch・RT 消費境界（Issue #197） |

## Optional platform adapters

| クレート | 責務 |
| --- | --- |
| [`ruviform-audio-device`](ruviform-audio-device/README.md) | cpal アダプタ（`audio-core` device ポートの `Box<dyn>` 実装） |
| [`ruviform-midi-device`](ruviform-midi-device/README.md) | OS MIDI 入出力。Windows は既定で WinMM、隔離した仮想ペア用の Windows MIDI Services は明示選択 |

## 拡張層（Plugin）

| クレート | 責務 |
| --- | --- |
| [`ruviform-plugin-core`](ruviform-plugin-core/README.md) | 規格中立プラグイン基盤（音声 RT・動画 NONRT 契約、typed plain 制御） |
| [`ruviform-plugin-ofx`](ruviform-plugin-ofx/README.md) | OpenFX Image Effect ホストアダプタ（実 foreign ABI・NONRT L0） |
| [`ruviform-plugin-clap`](ruviform-plugin-clap/README.md) | CLAP 薄アダプタ + feature `host` で規格 host-side bridge・L1 runner bin（Issue #114・opt-in lane `mise run test-l1-real-plugin`） |
| [`ruviform-plugin-vst3`](ruviform-plugin-vst3/README.md) | VST3 アダプタ（ABI-only）+ feature `host` で規格 host-side bridge・L1 runner bin（Issue #114・opt-in lane `mise run test-l1-real-plugin`） |
| [`ruviform-plugin-export`](ruviform-plugin-export/README.md) | プラグイン側 L1 薄ランナー（子プロセスエントリ `run(factories)`/`run_video(factories)` + 参照 runner bin `ruviform-plugin-l1-runner`/`-l1-video-runner`） |

## Host 層

| クレート | 責務 |
| --- | --- |
| [`ruviform-plugin-host`](ruviform-plugin-host/README.md) | 規格中立プラグインホスト境界（L0 インプロセス + L1 アウトプロセス — `PluginHost` コンポジットが登録時ルーティング・`PluginHost::video()` が NONRT video L1 別面を貸す — Issue #118） |

## 構造層（engine 消費者に先立つ Graph IR）

| クレート | 責務 |
| --- | --- |
| [`ruviform-graph`](ruviform-graph/README.md) | 型付き複数 Bus・Port 接続の Graph IR + 非 RT Validator + `GraphProject`/`StableHandleMap`（全 API 非 RT — Issue #184 / Migration M1） |

## Engines

| クレート | 責務 |
| --- | --- |
| [`ruviform-audio`](ruviform-audio/README.md) | 新規ルーティングは `typed`、状態を引き継ぐ逐次レンダリングは `render`。`Session` は従来の pull 経路 |
| [`ruviform-video`](ruviform-video/README.md) | ビデオエンジン（`FramePipeline`・A/V sync・seek 仲介） |

## 利用側層（engine と同順位・engine ではない）

| クレート | 責務 |
| --- | --- |
| [`ruviform-edit`](ruviform-edit/README.md) | NLE 非破壊編集データモデル + 評価射影（全 API 非 RT） |
| [`ruviform-ui`](ruviform-ui/README.md) | WebView 非依存の GUI 基盤コア（host 抽象・IPC v1・service/job ランタイム・bounded data・assets・描画責務契約 — Issue #156） |
| [`ruviform-ui-gpui`](ruviform-ui-gpui/README.md) | GPUI の標準 Driver adapter（feature `gpui` で driver-neutral Window/Host 実装・最小 Window fixture — Issue #386） |
| [`ruviform-ui-theme`](ruviform-ui-theme/README.md) | Driver 非依存 DTCG design-token interpreter（`rvf-dtcg-profile.v1` の parse/validate/alias/mode/override → 型付き不変 `ResolvedTheme`。serde/serde_json のみ依存 — Issue #385） |
| [`ruviform-test-support`](ruviform-test-support/README.md) | テスト専用の fixture 出力先解決（`RUVIFORM_TEST_TMP`・未設定時は OS 一時ディレクトリ。本番クレートは本クレートに依存しない） |
| [`ruviform-ui-test`](ruviform-ui-test/README.md) | テスト専用 GUI Host 制御基盤（`rvf.uitest.v1` 制御ポート・stdio/loopback TCP・FakeHost・fixture/clock/fault/観測 — Issue #312。本番クレートは本クレートに依存しない） |
| [`ruviform-audio-test`](ruviform-audio-test/README.md) | テスト専用決定論的 Audio/MIDI test runtime（VirtualClock・PCM fixture・MIDI trace・scripted port-trait backend・pipeline wiring・独立 oracle・JSON run metadata — Issue #628 deterministic core + scripted backend + pipeline wiring + close-out。本番クレートは本クレートに依存しない） |
| [`ruviform-io-e2e`](ruviform-io-e2e/README.md) | 汎用 I/O 合成 E2E 試験専用クレート（StagedFile/Structured/Compression/Archive/WAV の層横断境界試験 — Issue #306 / IO-IMP-12。公開 API なし・本番クレートは本クレートに依存しない） |
| [`ruviform-cli-sample`](ruviform-cli-sample/README.md) | Issue #155 headless CLI 利用例 — 共有実行サービスの外側アダプタ（probe + オフライン run・JSON/JSONL・Ctrl-C cancel） |
| [`ruviform-viz`](ruviform-viz/README.md) | 汎用インタラクティブ可視化プリミティブ（波形 LOD・STFT スペクトログラム・タイムライン座標変換・表示 quantization・RVBW/RVST binary transfer — Issue #157。GUI/WebView 非依存） |
| [`ruviform-audio-plugin-bridge`](ruviform-audio-plugin-bridge/README.md) | ホストプラグイン → typed multi-bus グラフのアダプタ（bus→port 射影・logical span→physical call 分割・process-start 相対 EventList・`PluginNodeControl`/`PluginNodeFactory` — Issue #196 / Migration M4） |
| [`ruviform-poc-native-dock`](ruviform-poc-native-dock/README.md) | Native Dock PoC harness（`GpuiSurfaceAdapter`↔`PluginEditorSession` 結線の composition root・probe plugin 実 native editor を real GPUI window へ attach — Issue #388/#389。手動検証入口、本番 API なし） |
| [`ruviform-plugin-test-vst3`](ruviform-plugin-test-vst3/README.md) | テスト専用 VST3 test_gain プラグイン（実 VST3 バイナリを生成し本番 host path `Vst3Library::load` で検証 — Issue #630 first slice。本番クレートは本クレートに依存しない） |
| [`ruviform-plugin-test-clap`](ruviform-plugin-test-clap/README.md) | テスト専用 CLAP test_gain プラグイン（実 `.clap` cdylib を生成し本番 host path `ClapLibrary::load` で検証 — Issue #630 CLAP slice。本番クレートは本クレートに依存しない） |
| [`ruviform-plugin-test-input`](ruviform-plugin-test-input/README.md) | テスト専用 Windows 入力計測プリミティブ（TSF context probe・空 context control・IMM32 observability。本番クレートは本クレートに依存しない） |
| [`ruviform-plugin-dock-test`](ruviform-plugin-dock-test/README.md) | テスト専用 Plugin Native Dock scenario harness（実 plugin artifact の digest 証拠と正直な verdict 記録 — Issue #631 skeleton。本番クレートは本クレートに依存しない） |
| [`ruviform-script`](ruviform-script/README.md) | 言語非依存 Script/Analyzer 中立契約 port（RF-SCRIPT-00 — backend/analyzer registry fail-closed resolve・`ScriptValue` 値モデル・canonical digest・`$rv` codec・host surface 記述子。headless・vendor 型/unsafe/実 VM/FFI 非含有 — Issue #692 first slice） |
| [`ruviform-script-luau`](ruviform-script-luau/README.md) | 実 Luau backend（RF-SCRIPT-03 — `ruviform-script` C5 `ScriptAnalyzer` を vendored Luau.Analysis 0.740 + 狭小 C ABI shim で、C2 `ScriptBackend`/`ScriptSession`（eval/budget/artifact）を mlua 0.12.2 Rust API で実装。unsafe/vendor 型は crate 内部に閉じ、公開 API は中立契約型のみ — Issue #692 s2 + #716。依存選定: analyzer=native bridge / runtime=mlua） |
