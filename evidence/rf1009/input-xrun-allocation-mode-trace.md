# Issue #1009 input xrun allocation-mode trace / driver-internal cause-isolation 証跡

## 対象と範囲

- 対象 Issue: `scarecrow173/ruviform#1009`
- branch: `test/1009-xrun-allocation-mode-trace`
- 対象 SHA: 作業中。最終記録では branch head SHA を記載する
- OS: local canonical lane は Windows、provisioned lane は GitHub-hosted windows-2025
- 実施者: Orca worker `orca_session_id:6512a8b1-64bc-4691-afb7-f6a1c14c5072`
- slice: AC3 driver-internal cause-isolation / remediation-design slice。Issue #1009 全体の close ではない

本書は run `46307782111` attempt 1 で残った input xrun positive/negative Fail に対する driver 内部原因切り分けを記録する。typed Xrun、forward frame-position gap、`ClockDiscontinuity`、negative sample gap の oracle は緩めない。diagnostic event、trace capture、workflow success、registry write/readback、cleanup success は typed xrun oracle の代替にしない。

## 出発点（run `46307782111` attempt 1 の確定済み事実）

- positive `capture-overflow-drop-input` は typed xrun 0、`ClockDiscontinuity` 0、forward gap 0/max gap 0、input callbacks 299、output callbacks 302 で **Fail**。
- negative `capture-content-gap-input-negative` は sample gap false、input callbacks 298、output callbacks 303 で **Fail**。
- trace capture/decode は成立し、`EventsLost=0`、`BuffersLost=0`。両 case で `0x1001` scenario snapshot は decode できたが、`0x1002`-`0x1005` はなかった。
- H1 registry/snapshot/load timing と H2 target pin mismatch は reject、H3 suppression window/completion index は confirm、H4 OS packet skip と H6 zero-fill/detector alignment は unresolved。
- output render underrun は正式 Unsupported であり、input Fail の補完には使わない。

## 実装前の静的分析（base `c6cee58f516e285abdc043413eb0516a6132c3eb`）

行番号は実装前 base SHA `c6cee58f516e285abdc043413eb0516a6132c3eb` の `drivers/rvf-virtual-audio/EndpointsCommon/minwavertstream.cpp` に対するものであり、run `46307782111` の head SHA `49f55690a37f16d1425cf07d2c28fee7a8f04294` と混同しない。

- `AllocateBufferWithNotification` では buffer map 後に `m_ulNotificationsPerBuffer = NotificationCount_` を設定し、同じ場所でだけ `m_ullXrunZeroStartByte` / `m_ullXrunZeroEndByte` を計算して `0x1002` を emit していた（base lines 700-715）。`m_ulNotificationIntervalMs` も同関数内でだけ設定されていた（base lines 719-720）。
- `AllocateAudioBuffer` では `m_ulDmaBufferSize` を設定する一方、`m_ulNotificationsPerBuffer = 0` に固定し、zero range と notification interval を計算していなかった（base lines 968-972）。
- timer は `KSSTATE_RUN` で `m_ulNotificationIntervalMs > 0` の場合だけ arm されていた（base lines 1547-1560）。completion index と packet counter は `TimerNotifyRT` でだけ進み、notification suppression も同じ completion path にだけあった（base lines 2072-2115, 2117-2120）。
- したがって、もし実 stream が non-notification の `AllocateAudioBuffer` path なら、notification interval は 0、timer は arm されず、completion index は進まず、現行 capture-overflow-drop notification suppression は構造的に発火しない。content gap についても zero range が未初期化のままなら zero-fill boundary へ到達しない。
- ただし run `46307782111` の artifact には allocation path を直接示す event がない。上記は static analysis に基づく strong suspect であり、allocation path が non-notification だったと確定扱いしない。本 slice の新しい bounded diagnostic event で confirm/reject するまで remediation design を固定しない。

## 新 diagnostic event

実測前に remediation を固定しないため、allocation mode、notification registration、timer arm/interval、completion/packet/position progression、zero-range derivation skip reason を additive な bounded diagnostic event として追加する。event id、payload layout、emit cap、decode summary、実測結果は provisioned run 後にこの節へ確定値を記録する。

## provisioned run

NotRun。branch-ref provisioned run 実施後に run id、attempt、head SHA、artifact、case JSON、driver trace decode、cleanup provenance を記録する。

## allocation mode 実測と remediation 判断

NotRun。provisioned run の新 diagnostic event を確認するまで、(a) notification mode を正しく有効化できるか、(b) shared-mode/non-notification capture 向けに position-accounting ベース等へ redesign すべきか、(c) content gap zero-range を notification-independent quantum/byte contract に分離できるかは確定しない。

## realtime path invariant static review

実装後に記録する。allocation-free、bounded、DISPATCH_LEVEL で floating point を使わないことを code review 根拠付きで記録し、formal proof と混同しない。

## capability matrix/runbook 更新

NotRun。最新 provisioned run の evidence 取得後に `docs/designs/issue-629-provisioning-runbook.md` の input positive/negative 行を更新する。Fail が残れば Fail のまま記録し、output Unsupported と historical starvation Unsupported は維持する。

## 検証記録

実施後に canonical lane ごとのコマンド、OS、exit code、verdict、要点を記録する。未実施/不合格を Pass と書かず、NotRun/Unsupported/Deferred/Fail の理由と後続を書く。

## 変更禁止範囲の確認

rf#1034 protected paths、docs index、`.github/workflows/**`、ルート `Cargo.toml`、`Cargo.lock`、`crates/**` は変更しない。占有外変更が必要になった場合は Coordinator へ ask する。

## 次 slice への残件

provisioned run と remediation 判断後に記録する。
