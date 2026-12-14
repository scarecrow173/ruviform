# ruviform-ui

Ruviform の再利用可能なデスクトップ GUI 基盤の WebView 非依存コア:
ホスト抽象・IPC スキーマ・サービス/ジョブランタイム・有界バイナリ転送・
アセット供給・描画責務契約を提供する。`wry`/`tao`/`wgpu` 等の
プラットフォーム GUI 依存は持たず、headless(CLI)経路から同一の
`Service` を駆動できる(Issue #156)。

## #465 移行先（破壊的変更）

- 新しいウィンドウは `WindowSpec` と `WindowDriver` で作成。
  [標準 Driver](../ruviform-ui-gpui/README.md) の `gpui` を明示的に有効化し、
  `GpuiDriver::run` と `IntentSink` から `UiRuntime::dispatch_window_intent` へ渡す。
- `WindowConfig` の `url` / `devtools` は削除し、`HostEvent::Ready` は引数なし。
  `HostHandle` / `WindowHandle` の `eval` を `post_event` に置換し、
  スクリプトではなく `&Event` を渡す。ウィンドウ毎の宛先・有界保留・破棄後の drop を保つ。
- 旧 WebView 専用 crate・JS bridge・`RenderTier` は撤去。
  [影響範囲と移行順序](../../docs/discovery/issue-465-legacy-webview-inventory.md)。

## 責務

- driver-neutral Window/Host 契約(`driver` モジュール・Issue #386):
  backend 非依存の `WindowSpec`/`WindowLifecycle`/`DriverEvent`/
  `WindowDriver`/`WindowCapabilities`。gpui/DOM/`wry`/OS handle を
  含まない。`Action(Intent)` が `Message(String)` の typed 後継、
  `UiError::Unsupported` + capability 宣言で silent degrade を禁止。
  実装は `ruviform-ui-gpui`(標準)・
  `ruviform-ui-test::FakeDriver`(test)。
- ホスト抽象(`event` モジュール): `HostEvent`(Tick/Focus/Resize/Close 等)と
  `HostHandle` による adapter 非依存の UI ライフサイクル通知。
- IPC v1(`ipc` モジュール): `rvf.ipc.v1` 版付き JSON エンベロープ。
  Intent(呼出)/即時 Result/Job 開始/進捗 Event/cancel/終端 Error/
  notification を `id` 相関で扱う。`sys.*` はランタイム組込み op 予約域。
  - `state:"progress"` の `job` Event は optional の `detail`
    文字列(stage 名・処理中項目名)を添付できる(Issue #172)。
    `Service` job は `JobContext::progress_detail(done,total,detail)`
    で report 単位に付与する。detail は per-report で後続 report に
    持ち越されず、detail を持たない report は `detail` キー自体を
    emit しない(additive 拡張 — detail 非対応の consumer は
    従来どおり動作する)。latest-wins 合体では最新 report の
    detail が残る。
- サービス/ジョブ(`service`・`runtime` モジュール): `Service` trait +
  `UiRuntime` が intent 振り分け・ワーカースレッド実行・有界 job
  メールボックス(進捗は輻輳時 drop、終端信号は必達)・
  `CancellationToken` 連携を担う。
- 有界バイナリ(`data` モジュール): 名前付き不変 `DataSource` を
  `DataRegistry` 経由で range pull。1 読出上限 `max_chunk`(既定 16 MiB)、
  未登録名・不正オフセット・traversal 名は拒否。大容量データを
  JSON IPC に乗せないための境界。
  - 解放契約(Issue #171): `unregister(name)` で個別解放、
    `clear()` で全解放、`max_sources` 上限(LRU 追い出し)で
    連番名が増殖する長時間 session でも登録数を有界化できる
    (`with_max_sources`/`with_limits`)。解放・追い出し後の pull は
    `NotFound`。メモリは最後の `Arc` clone が
    drop した時点で解放されるため、進行中の pull は完了する。
- アセット(`assets` モジュール): `AssetSource` 抽象 +
  `MapAssetSource`。パストラバーサル・バックスラッシュ・制御文字を拒否。
- 隣接 native surface は `SurfaceId`・`SurfaceRegion`・`NativeSurfaceHost` で表現。
- バックエンド報告(`detect` モジュール): `BackendReport`/`BackendState`
  の型のみ。検出は adapter が行う。
- Dock 基盤(`dock` モジュール, Issue #182): ウィンドウ毎の Dock Tree
  (`Split(axis,ratio,children)` + `Tabs(views,active)`)、論理
  `ViewInstanceId` の全ウィンドウ横断で唯一の owner 検証、2 相 move
  (`begin_move` で view を transfer ロック → 宛先 window 準備 →
  `commit_move` で atomic に owner 切替、失敗は元 dock へ rollback)、
  detached pool、consumer 選択の window-close disposition
  (`DetachViews`/`RelocateTo`/`ReleaseViews`)、versioned
  `LayoutSnapshot`(geometry + monitor signature + trees + detached pool)
  の保存/復元と off-screen・monitor 消失の補正。view state の
  save/restore は consumer 側。
- Native Surface Slot(`native_slot` モジュール, Issue #388):
  driver-neutral なネイティブ埋込領域の契約 —
  `SurfaceSlotId`(`{index,generation}` の stale 検出可能 ID)、
  `SlotLease`(opaque・generation-bound・同時 1 lease/slot の
  parent lease)、`SurfaceSlotRegistry`(mint/validate/revoke/
  generation recycle を行う headless 純粋モデル)、GUI driver が
  実装する `NativeSurfaceSlot` port。`HWND`/`NSView`/X11/GPUI 型は
  持ち込まない。native dock 埋込の正本は本モジュール。
- デモ(`demo` モジュール): `DemoService` — synthesize/sleep/fail/panic/
  peaks を提供し、`demo_cli` から headless に検証する。

## 層・許可依存

- 層: 利用側層(engine と同順位・engine ではない)。
- 許可依存: `ruviform-exec`・`ruviform-rt`(Primitives のみ)。
  domain foundations・adapter への依存は持たない。
- OS 固有の窓・GPU 型は Driver 内だけで扱う。

## RT 契約

非 RT 専用。UI イベント処理・IPC・バイナリ転送を RT スレッドから
呼ばないこと。`Service` の job ワーカーは非 RT スレッドで実行される。

## 利用

```sh
# headless デモ(DemoService)
cargo run -p ruviform-ui --example demo_cli

# headless Dock デモ(dock/move/rollback/detach/restore のナレーション)
cargo run -p ruviform-ui --example demo_dock
```

## 関連

- 設計: docs/designs/issue-156-gui-host-foundation.md
- 棚卸し: docs/discovery/issue-156-gui-host-foundation-inventory.md
- UI ADR: [#465](../../docs/adr/issue-465-legacy-webview-retirement-status.md)
- Dock 基盤(Issue #182): docs/specs/issue-182-dock-tree.md,
  docs/designs/issue-182-dock-tree.md,
  docs/adr/issue-182-dock-tree-placement-move-contract-and-persistence.md
- Native Surface Slot(Issue #388): docs/specs/issue-388-native-surface-slot.md,
  docs/designs/issue-388-native-surface-slot.md
