# ruviform-ui-gpui

`ruviform-ui` の driver-neutral Window/Host 契約(`ruviform_ui::driver`、
Issue #386)に対する GPUI 標準 Driver 実装。`gpui` 型は
crate 内 `mod gpui_driver` に封じ込め、公開面は中立型のみ —
`GpuiDriver`(`WindowDriver` 実装)と `IntentSink`(view 側 typed
Rust action ingress)。

## 責務

- `GpuiDriver`(`mod gpui_driver`・feature `gpui`): gpui
  `Application` イベントループ上で中立 `WindowDriver` を実装。
  `create_window` は `WindowId` を即時払い出し、OS 生成は
  deferred op として loop 内 drain で適用。close flow は
  `on_window_should_close` で veto 化し unanswered は対象 window
  のみ `Approve`。`Destroyed` は `on_window_closed` +
  `sweep_destroyed` で全経路到達。`Resized`/`Moved`/
  `ScaleFactorChanged`/`Focused` は差分観測で合成。
- `IntentSink`: GPUI view が Rust から `Intent` を emit する
  `Action` ingress。
- 最小 root view `RvfRoot`: fixture 表示面(RF388/RF389 が差替する
  拡張 seam)。

## 窓をまたぐタブ操作

`DockRelocator::with_interaction` で通常 View を投影する。Windows と対応する EWMH X11 では、
ウィンドウが1つの時点から毎 Tick、`GpuiDriver::refresh_dock_desktop` に独立ウィンドウの
雛形を渡す。操作中の候補は `dock_preview` で確認できる。計測に成功したら、同じ driver と
coordinator で `begin_dock_drop` → `mount` → Ready → `queue_dock_commit` と進む。
外部でワークスペースを所有する場合も同じ計測を使い、`begin_external_dock_drop` と
`queue_external_dock_commit` で移動を処理する。空窓の扱いはアプリが決める。

アプリが計測する場合は、全 Ready 窓のクライアント実座標と縮尺を
`GpuiDriver::set_dock_desktop` に渡す。移動・サイズ・DPI・窓構成の変更時は再測定し、
取得不能・遮蔽・最小化の際は `None` を渡す。X11 の PID だけでは複数窓を識別できない。
空白への切り離しは `DockWorkArea` に正確な物理範囲と論理原点を渡せるときだけ有効にする。
[実行例](tests/dock_relocation.rs) の GPUI 模擬入力では OS のキャプチャ継続や実画面を検証できない。

## feature

- `gpui`(非 default): `gpui` 依存と Driver 実装を有効化。
  feature なしでは `version()` のみコンパイルされ、
  `cargo check --workspace` は headless のまま維持される。

## capability 宣言

`resize`/`focus`/`scale_factor`/`multi_window` = Supported、
`native_surface_slot` はコンテナ実装のある OS のみ Supported。
`ime` は Unsupported。`focus(false)` は OS レベルの非アクティブ化を
行わず `UiError::Unsupported` を返す。

既知の近似: `PlatformDisplay` は logical bounds のみで per-display
scale API が無いため、monitor の physical 寸法は live window の
scale factor で推定(#388 の拡張点)。

通常の `GpuiGuiTest::new()` は `VisualCapture` を宣言せず、
`VisualGuiTest::capture_frame` は target の pin を検証後に `Unsupported` を返す。
`GpuiObserver::drawn()` は描画計画であり実画素ではない。

`gpui-test` の [継続セッション例](tests/live_observer.rs) は同じ
`GpuiGuiTest` で `resolve_target` → `observer_mut().inspect_frame` →
`simulate` → `settle` → `drain_intents` を繰り返す。各入力前に最新の
描画を再取得する。`simulate` が成功しても、操作結果は別途検証する。
実OSや実画素、意味操作へのフォールバックは使わない。

[遅延更新のテスト](tests/live_observer/clock.rs) は `supports_gpui_test_clock`
で GPUI テスト時計の有無を確認し、`schedule_after` のチケットを保ったまま
`advance_clock` / `settle_until` で時刻を進める。大きなジャンプでは
途中の期限をすべて到着時に処理する。OS・Audio・MIDI・外部タスクは進めない。

## 層・許可依存

- 層: Optional platform adapter(利用側層)。
- 許可依存: `ruviform-ui` のみ(foundations への下向き強制・
  adapter→adapter 依存は作らない)。

## RT 契約

非 RT 専用。ウィンドウ/イベントループ/UI スレッド処理であり
RT パスからは呼ばない。

## 利用・検証

```sh
# 最小 Window fixture(実 OS session でのみ実行 — manual 検証入口)
mise run example-ui-gpui-minimal
```

検証タスク(feature 有効 lane):
`mise run check-ui-gpui` / `lint-ui-gpui` / `test-ui-gpui`。
実 OS Window 表示/入力は `example-ui-gpui-minimal` による manual
検証であり、headless の green を実機受入 Pass とは区別する。

### Dock Workbench

```sh
mise run build -- ruviform-ui-gpui --features gpui --example dock_workbench
target/debug/examples/dock_workbench
```

Windows では起動直後に Analyzer などのタブを全 Dock ウィンドウの外へドラッグし、
作業領域で離すと独立ウィンドウが開く。`Esc` でキャンセルできる。ウィンドウが
重なっている場合は離してから、タブをメインのペインへドラッグして戻す。
独立ウィンドウを閉じると残ったビューもメインに戻る。Mixer の
`Raise gain` で移動前後の値を確認できる。EWMH X11 は `--cross-window` を指定する。
[対応する画面構成と操作例](examples/dock_workbench.rs)を参照。

### 実機 lifecycle（manual・CI 対象外。Issue #431）

2 window の生成・Dock 2-phase move（commit/abort）・detach/reattach・inspector の defer→approve・
main の approve を実行し、trace 照合で exit 0 を返す。OS close の送り方は次のどちらか。

```sh
# (a) 手動: 起動し、inspector の close ボタンを 2 回・main の close ボタンを 1 回押す
mise run example-ui-gpui-lifecycle

# (b) 自動: exe を起動して WM_CLOSE（close ボタンと同じメッセージ）を順に送る
powershell -NoProfile -ExecutionPolicy Bypass -File tools/gpui/wm-close.ps1 \
  -Exe target/debug/examples/real_window_lifecycle.exe -Steps "inspector,inspector,main"
```

## 関連

- 共通契約: [`ruviform-ui`](../ruviform-ui/README.md) `driver` module
- test fake: [`ruviform-ui-test`](../ruviform-ui-test/README.md) `FakeDriver`
- [#465 移行先](../ruviform-ui/README.md)

## 実ウィンドウなしの画素テスト

`gpui-offscreen-test` の `render_offscreen(ViewMount, width, height)` は、本番の View 描画を
GPUI のオフスクリーンターゲットから読み出す。Xvfb の X11 窓でも、通常の
`gpui-test` の描画計画でもない。Linux の検証経路は Vulkan（lavapipe 可）、macOS の実装は Metal。
Windows ではこの方式を Unsupported とし、OS capture や合成画像には切り替えない。

Linux ではディスプレイ環境変数を外して実行する。

```sh
env -u DISPLAY -u WAYLAND_DISPLAY cargo test --locked -p ruviform-ui-gpui --features gpui-offscreen-test --test offscreen -- --include-ignored --test-threads=1 --nocapture
```

macOS では Metal デバイスと Xcode の Metal toolchain を用意し、専用の
`main` から単発描画・入力前後の比較・テーマと倍率の変更の3件を実行する。

```sh
cargo test --locked -p ruviform-ui-gpui --features gpui-offscreen-test --test offscreen_metal_main
```

現行 pin の `current_platform(true)` は text system の取得にプロセスのメインスレッドを要する。
macOS では単発描画もセッションの作成から破棄までもメインスレッドで行う。
通常の Rust test worker からの初期化は `OffscreenError::Backend` を返す。
`--test-threads=1` は並列度だけを変更する。Metal 用の Golden は Linux と分ける。

`GpuiGuiTest::offscreen()?` または `GpuiObserver::offscreen()?` では同じ Window を保ったまま
操作と撮影を繰り返せる。通常どおり mount → settle 後、`set_offscreen_viewport(id, size, scale)?` で
論理サイズ（各辺 1–2048）と模擬 scale（1–2）を指定する。固定テーマは `set_offscreen_theme` で更新できる。
`capture_offscreen(id)?` の `frame.image` は全体、`component_image(&key)?` は同じ描画の可視範囲。
`VisualGuiTest::capture_frame` も Window / Component 指定に対応する。
撮影自体が再描画なので、入力チケットは撮影**後**に `inspect_frame` で取り直す。

`BaselineStore` には `OffscreenFrame::DRIVER_CLASS` と `CAPTURE_PATH` を使い、実窓と分離する。
論理 viewport、実 scale、テーマ ID とトークン revision（mode だけでは不足）、
フォント環境、OS、GPU/renderer を固定して比較する。模擬入力は OS 入力の証明ではない。

The same Workbench has a separate, test-only AUT for the named-scenario
control path. It uses GPUI's simulated toolkit events on the measured
button, not semantic command injection, desktop input, or framebuffer capture.

```sh
cargo build --locked -p ruviform-ui-test --bin rvf-ctl
cargo build --locked -p ruviform-ui-gpui --features gpui-test --bin dock_workbench_aut
target/debug/rvf-ctl drive --app target/debug/dock_workbench_aut scenario.list \
  'scenario.run={"scenario":"workbench","case":"raise"}' \
  'scenario.run={"scenario":"workbench","case":"redock"}'
```

The initial gain is 0 dB. `raise` must apply one real widget action and
display +1 dB. `redock` requires that state in the same session: it undocks
the Mixer with the ordinary button, observes +1 dB in the floating window
and again after docking it back, and verifies the old target and temporary
window are gone. The JSON evidence is `gpui-simulated` and label draw
plans, not pixels. A fresh process cannot run `redock` first. A `visual`
request is explicitly unsupported and exits nonzero.
