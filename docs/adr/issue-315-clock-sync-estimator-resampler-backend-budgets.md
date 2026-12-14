---
id: "ADR-Kd8mQ2vLp9RwTd4YsN8bF3x"
type: "adr"
status: "proposed"
title: "issue-315 clock sync estimator・resampler backend・budget 決定（RF-CLK-F01 Slice 1-4 PoC）"
created: "2026-12-11"
updated: "2026-12-14"
owners: ["scarecrow173"]
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/315"
  changes:
    added:
      - "crates/ruviform-media-core/src/clock_sync.rs"
      - "crates/ruviform-media-io/src/derived.rs"
      - "crates/ruviform-audio-test/src/clock_sync.rs"
      - "crates/ruviform-audio-test/src/clock_fit.rs"
      - "crates/ruviform-audio-test/src/clock_intervals.rs"
      - "crates/ruviform-audio-test/tests/resample_compare.rs"
    modified:
      - "crates/ruviform-media-core/src/lib.rs"
      - "crates/ruviform-media-io/src/lib.rs"
      - "crates/ruviform-audio-core/src/device.rs"
      - "crates/ruviform-audio-test/src/lib.rs"
      - "crates/ruviform-audio-test/Cargo.toml"
      - "crates/ruviform-numeric/src/resample.rs"
      - "crates/ruviform-numeric/src/lib.rs"
    deleted: []
    renamed: []
    moved: []
    generated: []
  implements: []
  implemented-by: []
  depends-on:
    - "realtime-contract-and-verification-policy.md"
    - "public-enum-non-exhaustive-policy.md"
    - "issue-187-input-port-surface-shape-same-clock-duplex-via-clock-domain-correlatio.md"
    - "issue-309-probe-time-context-placement-and-alignment-contract.md"
  blocks: []
  supersedes: []
  superseded-by: []
  related:
    - "docs/designs/issue-315-multi-device-clock-drift-resampling-design.md"
  refines: []
  refined-by: []
  derives-from: []
  derived-by: []
  verifies: []
  verified-by: []
  references:
    - "https://github.com/scarecrow173/ruviform/issues/187"
    - "https://github.com/scarecrow173/ruviform/issues/251"
    - "https://github.com/scarecrow173/ruviform/issues/309"
  defers:
    - "https://github.com/scarecrow173/ruviform/issues/315"
  deferred-by: []
metadata:
  adr:
    decision-makers: ["scarecrow173"]
    consulted: []
    informed: []
---

# issue-315 clock sync estimator・resampler backend・budget 決定（RF-CLK-F01 Slice 1-4 PoC）

## Context and Problem Statement

Issue #315（RF-CLK-F01 Multi-device Audio Clock / Drift・Resampling Generic Capability）は 2026-12-11 改訂で旧 Activation Gate を廃止し、設計だけでなく PoC・予算策定・ADR・実装・検証を Issue 内で進めることを要求する。本 ADR はその最初の詳細塊 — 決定的 2 Clock Domain シナリオ、clock 推定・resampler 候補の PoC 比較、誤差/Latency/CPU/Memory 予算、契約骨格 — の**計測に基づく決定記録（ドラフト）**である。

前提となる契約骨格は本 Slice で additive に実装済み:

- `media-core::clock_sync` — `ClockRelation{Aligned/Estimated/Incomparable, evidence}`、`ClockRateModel`（`DeclaredRatio`/`Tracked` 有理数モデル）、`ClockSyncCapability`、`SyncResourceBudget`、`SyncDegradationPolicy{FailStop/DegradeWithExplicitConsent}`、`SyncVerdict`、および非 RT 照会（`ClockSyncStatus`/`ClockGap`/`SyncConfidence`）。
- `media-io::derived` — `DerivedStreamProvenance{sources, transforms, clock_relation, error_budget, provenance}`。
- `audio-core` — `InputStream`/`OutputStream` に `clock_sync_capability()` default method（`unreported_for_domain`）。
- `audio-test::clock_sync` — 決定的 scenario rig（`catalog()` 9 scenario: same-domain control・rate mismatch・drift pair・jitter・clock jump・epoch reset・observation gap・overload・±2000 ppm stress）。
- `audio-test::clock_fit` — 推定器 PoC（`Endpoint`/`LeastSquares`/`Windowed`/`AlphaBeta`）と `relation_from_fit`（f64 fit → `ClockRateModel::Tracked` + `ClockRelation::Estimated` への厳密有理数変換）。
- `audio-test/tests/resample_compare.rs` — resampler 候補の実測比較。

設計文書 `docs/designs/issue-315-multi-device-clock-drift-resampling-design.md` の Deferred Design Concerns にあった「採用 Backend・PLL/Resampler アルゴリズム・最大 Drift・Time Domain/FP 精度・Latency Budget」は、本 Slice の計測で一部が決定可能になった。残る未決は本 ADR でも「未決・要実測」として明示する。

## Decision Drivers

* 既存同 Clock 契約（#187 `timed_input`/`same_clock_domain`・#251 実 backend・#309 `Alignment`）を破壊しない additive 性
* Raw Native PCM/Format/Timestamp は不変保持。変換は Derived Stream + Provenance で分離し、f64 fidelity を native/derived 境界で維持する
* RT 契約（alloc 0・非ブロッキング・有界）を resampler/hand-off 経路で維持する
* 「報告不能」「未測定」「未対応」を `Option`/`Unsupported`/`Unknown`/`Incomparable{reason}` で型表現し、推定値・黙った補完で埋めない
* 推定器・resampler の選択は**実測値**に基づく — 設計文書の「未計測 drift の補正成功を主張しない」原則を維持し、本 ADR の数値は全て `cargo test` で再現可能

## Considered Options

### Clock 推定器（`clock_fit` PoC、scenario catalog 9 件 × 4 手法）

48 kHz 参照グリッド・1 ms ステップ・4.8 s の決定的系列に対し、`drift_ppm_est`（真値との ppm 誤差）と `max_residual_frames` を計測:

| 手法 | clean ±drift | jitter (3 tick, +30 ppm) | clock jump / epoch reset またぎ | 判定 |
| --- | --- | --- | --- | --- |
| Endpoint（先頭/末尾のみ） | ±2000 ppm で ~3 ppm 誤差 | 26.05（真値 30、残差 5.9 frame） | **+208 377 ppm / −499 670 ppm の破綻** | 棄却 |
| LeastSquares（全区間 batch） | <1 ppm（±2000 ppm も 2000.00） | 29.16（誤差 0.84 ppm） | 同様に破綻（連続区間を跨ぐと無効） | **採用（offline/較正）** |
| Windowed LSQ | window 依存 — clean drift では w256 で ~0.4 ppm、±2000 ppm でも全 window <0.8 ppm | **window 長に対し非単調・未証明**（後述 sweep） | trailing window が jump 後のみなら 0.00 で正しく回復 | **条件付き採用（clean/低 jitter のみ）** |
| AlphaBeta (α=0.1, β=5e-4) | 短 horizon では ~0.2 ppm | 75.04（真値 30 から 45 ppm 誤差） | max_residual 47 997 frame で破綻 | **棄却（要再設計）** |
| Online LSQ λ=1.0（累積・O(1) state、Slice 3） | batch LSQ と全 scenario で一致（±2000 ppm も 2000.00） | 29.16（batch と同一・誤差 0.84 ppm） | batch と同じく破綻（区間分割必須） | **採用（streaming 参照実装）** |
| Online LSQ forgetting λ<1（実効 ~1/(1−λ) pairs、Slice 3） | clean/高 drift で eff~512 以上が ~1 ppm 未満 | **実効 memory に対し滑らかだが非単調 — 最適 λ は scenario 依存**（後述 sweep） | batch と同じく区間またぎは破綻 | **条件付き採用（streaming jitter 耐性第一候補・λ 選択は要 sweep）** |

Windowed LSQ の window sweep 実測（`windowed_window_sweep_report`、`cargo test -p ruviform-audio-test --lib windowed_window_sweep_report -- --nocapture` で再現）:

| scenario（真値） | w256 | w512 | w1024 | w2048 | w4096 |
| --- | --- | --- | --- | --- | --- |
| jitter_pair d0（+30 ppm, jitter 3 tick/64 frame） | 25.97 | **−5.74** | 24.07 | 25.13 | 29.19 |
| overload d0（−40 ppm, jitter 8 tick/32 frame） | −21.95 | −46.07 | −39.26 | −42.69 | −39.44 |
| drift_pair d0（+120 ppm, clean） | 120.40 | 124.41 | 120.89 | 120.04 | 119.97 |
| drift_stress d0（+2000 ppm, clean） | 2000.72 | 2000.15 | 2000.10 | 2000.01 | 2000.00 |

jitter 下の windowed 誤差は window 長に対し**単調でなく振動する**（jitter が周期的なため window 長と周期の位置合わせで結果が変わる）。jitter_pair では w512 が −5.74（真値 30 から 35 ppm 誤差）に破綻する一方 w4096 は 29.19（誤差 0.8 ppm）まで戻るが、overload では w1024/w4096 が ~0.6 ppm なのに w2048 が 2.7 ppm 誤差 — **「window≥N で jitter に耐える」という閾値は存在しない**。したがって Windowed LSQ は clean/低 jitter regime の streaming 候補に留め、jitter 耐性は未解決として次 Slice に送る。jitter 下で実証済みの streaming 相当手法は現状なく、batch LSQ（連続区間全体）のみが jitter_pair で 0.84 ppm を記録した。

Slice 3 で online weighted LSQ（`EstimatorKind::Online`/`OnlineLeastSquares` — West-style 再帰の重み付き十分統計量・O(1) state）を追加し、forgetting sweep を計測した（`forgetting_lambda_sweep_report`、`cargo test -p ruviform-audio-test --lib forgetting_lambda_sweep_report -- --nocapture` で再現）。`lambda = 1.0`（累積）は batch LSQ と全 9 scenario で `drift_ppm_est` が一致 — O(1) state の streaming 参照実装として jitter 耐性は batch と同一。`lambda < 1` は古い pair の重みを push ごとに `lambda` 倍する指数減衰で、実効 memory は約 `1/(1−lambda)` pairs。以下は `drift_ppm_est`（真値は表題）:

| scenario（真値） | eff~256 | eff~512 | eff~1024 | eff~2048 | eff~4096 | eff~8192 | cumulative |
| --- | --- | --- | --- | --- | --- | --- | --- |
| jitter_pair d0（+30, jitter 3t/64f） | 19.20 | 24.63 | 27.79 | 28.77 | 29.04 | 29.11 | 29.16 |
| overload d0（−40, jitter 8t/32f） | −37.39 | −40.93 | −40.88 | −39.70 | −38.95 | −38.56 | −38.16 |
| drift_stress d0（+2000, clean） | 1999.99 | 2000.00 | 2000.00 | 2000.00 | 2000.00 | 2000.00 | 2000.00 |
| drift_pair d0（+120, offset clamp） | 121.21 | 120.32 | 119.42 | 118.15 | 117.11 | 116.45 | 115.66 |
| drift_pair d1（−80, clean） | −83.44 | −80.85 | −80.23 | −80.07 | −80.00 | −79.97 | −79.94 |

真値との絶対誤差に直すと、**最適な実効 memory は scenario ごとに異なり、長 memory 側で悪化する系列もある**: jitter_pair d0（+30）は eff~8192/cumulative までほぼ単調に改善して ~0.84 ppm に漸近（eff256→10.8・eff1024→2.2・eff2048→1.2 ppm）。overload d0（−40）は eff~2048 で最小 0.30 ppm を記録した後、eff~8192→1.44・cumulative→1.84 ppm と**悪化に転じる**。drift_pair d0（+120、clamp plateau）は逆に eff~512 の 0.32 ppm が最良で、memory を伸ばすほど悪化（cumulative 4.34 ppm）— plateau の影響が長い履歴ほど強く残るため。drift_pair d1（−80, clean）は eff~2048-4096 で ~0.0-0.07 ppm とほぼ飽和。clean の drift_stress は全 λ で ≤0.01 ppm。同 memory 帯の windowed（w512: jitter_pair 誤差 35.7 ppm・overload 6.1 ppm・drift_pair d1 10.3 ppm）と比べると、forgetting は同等以上の精度を**より滑らかな memory-誤差曲線**で達するが、万能の λ は存在しない。

計測から判明した Slice 3 の事実:

5. **forgetting の誤差は実効 memory に対し滑らかだが単調ではない — λ は scenario 依存の調整項**: この計測 sweep（VirtualClock の単一の決定的 jitter 実現 × eff~256-8192+cumulative の有限 λ grid）では、一様窓のような window/jitter 周期共振による壊滅的破綻（windowed w512 の drift_ppm_est −5.74 vs 真値 +30）は**観測されなかった** — 誤差は memory に対し滑らかに変化した。ただしこれは 1 実現・有限 grid での観測であり、aliasing が構造的に起きない証明ではない。最適点は scenario ごとに異なる — jitter_pair は最長 memory が最良（~0.84 ppm 床）、overload は eff~2048 が最小 0.30 ppm でそれ以降悪化（cumulative 1.84 ppm）、drift_pair d0 は eff~512 が最小 0.32 ppm で長 memory ほど悪化（cumulative 4.34 ppm — clamp plateau の履歴が効く）。したがって λ=1.0（=batch）を参照既定としつつ、bounded memory が必要な場合は対象 jitter/履歴特性での sweep が前提 — この sweep の範囲では windowed のような「window 長の位置合わせ」での破綻は見られなかったが、「適切な λ」を推測で決めることもできない。
6. **jitter 耐性の下限は観測 span — 符号が正しくなるまで ~0.5-1 s、~1 ppm 級まで ~4-5 s**: `online_convergence_report`（`cargo test -p ruviform-audio-test --lib online_convergence_report -- --nocapture`）で prefix 誤差を計測すると、jitter_pair d0（真値 +30）は n=256 で −33.4 ppm・n=512 で −2.2 ppm と**逆符号**を返し、n=1024 で 23.8（誤差 6.2）とようやく正符号、n=4096 で 29.59（誤差 0.41）・n=4800 で 29.16（誤差 0.84）に漸近する。overload d0（真値 −40）は n=256 で +79.6 ppm（逆符号）→ n=512 で −13.5（正符号）→ n=4800 で cumulative −38.16（誤差 1.84、なお改善途中）・forgetting λ=0.9995 で −39.73（誤差 0.27）。clean の drift_stress は n=256 で既に誤差 ≤0.4 ppm。つまり catalog jitter（±3-8 tick・1 ms 観測）では (a) 符号すら保証されるのは ~512-1024 pairs（0.5-1 s）以降、(b) ~1 ppm 級は ~4-5k pairs（4-5 s）を要し、(c) 重い jitter では cumulative が catalog 長内で ~1 ppm に届かない場合がある（overload cum は 1.84 ppm — bounded memory の方が良い結果を出しうる）。必要 span の単一の数値は jitter 振幅・推定器・目標精度の関数であり、「~2-4k pairs → ~1 ppm」という単純な閾値は実測で支持されない。
7. **forgetting は履歴の病的領域の影響も減衰させる — ただしこれは長 memory での悪化の裏返し**: drift_pair d0 のゼロ clamp plateau（offset −300 tick で序盤 ~7 step が tick=0 に張り付き、batch LSQ を ~4.3 ppm 悪化させる既知 artifact）に対し、eff~512 の forgetting は 120.32（誤差 +0.32 ppm）まで回復 — 有限 memory は古い外れ値の影響を構造的に限定する。同じ機構が長 memory 側の悪化（cumulative 4.34 ppm）を生む — 事実 5 の非単調性の一例。代償として古いデータを捨てるため drift 変化への追従特性が変わるが、契約上 drift 変化は discontinuity=新 interval 扱いなので、この性質は consumer が interval 境界を正しく引く限り利点になりうる。
8. **discontinuity またぎは online 系でも同様に破綻**: clock_jump d1 / epoch_reset d1 の online fit も batch と同じオーダーの破綻値を返す — Slice 2 の区間分割が推定器選択と独立に必須であることを再確認。`fit_intervals` への `EstimatorKind::Online` 適用は `online_estimator_composes_with_interval_splitting` で 2 区間 clean 分割を確認済み。

計測から判明した構造的事実:

1. **量子化限界**: stamp tick は整数（1 tick = 20.8 µs @48 kHz）。drift 信号が window 時間 × drift × rate で 1 tick を超えるまで分解不能 — 120 ppm では ~174 ms（≈170 step）が下限。clean drift では w256（0.26 s）で既に ~0.4 ppm に達し、量子化限界の見積もりと整合する。
1b. **jitter 下の windowed は閾値を持たない**: 上記 sweep のとおり、周期 jitter に対し windowed 誤差は window 長と非単調 — 「十分長い window で解決」という単純な閾値則は実測で否定された。jitter 耐性には jitter をモデル化する推定（重み付け・周期推定・より長い実効平均化）か batch LSQ 相当の全区間情報が必要 — Slice 3 の online weighted LSQ がこの問いに部分的に答えた（事実 5-8: forgetting は滑らかだが最適 λ は scenario 依存・単調収束ではなく、観測 span が精度の下限）。
2. **固定 gain α-β servo は収束しない**: tick 量子化ののこぎり波残差が `vel` をランダムウォークさせ、長 horizon で ±数十 ppm をさまよう（gain を変えても解消せず）。適応 gain か真の PLL 再設計、あるいは sub-tick 時刻分解能がない限り本 stamp 形では使えない。
3. **不連続を跨ぐ単一モデルは必ず破綻する**: jump/epoch reset を含む系列への batch fit は ppm オーダーの破綻値を返す（実測: clock_jump d1 LSQ +312 500 ppm・max_res 18 280 frame、epoch_reset d1 LSQ −749 349 ppm・max_res 229 530 frame）。**fit 前の区間分割（`ClockGap` 駆動）が必須** — これは契約側の `ClockGap`/`SyncConfidence`/validity window が担うべき責務として裏付けられ、Slice 2 で `clock_intervals` パイプラインとして実装済み（後述）。
4. **Endpoint は offset clamp でも破綻**: `drift_pair` d0（offset −300 tick、立ち上がり ~7 step が tick=0 に clamp）で −976 ppm を返した。ゼロ近傍 offset を持つ実 clock で起きうる。

### Resampler 候補（`tests/resample_compare.rs` 実測、44.1 kHz→48 kHz・1 s 多音 sine）

| 候補 | 精度（ideal 比 RMSE） | latency | 状態メモリ | 時間変動比 |
| --- | --- | --- | --- | --- |
| `dsp::resample::LinearResampler`（f32 streaming） | **−31.2 dBFS**（RMSE 2.7e-2） | ~1 入力 sample | 16 B | 固定 step のみ |
| `numeric::resample::ResamplePlan`（f64 polyphase、`resample_into` は RT-suitable/alloc 無し） | **−116.4 dBFS**（RMSE 1.5e-6） | group delay ≈ radius 32 入力 sample ≈ 0.73 ms @44.1 kHz |係数表 83 200 B（65 taps × 160 相）+ 履歴 | 有理数比のみ（u32 rate 由来） |

計測から判明した構造的事実:

5. **drift（任意 ppm）を polyphase 係数表で表現すると破綻する**: +120 ppm = 比 1.00012 を整数 rate で表すには 25 MHz 帯域の rate 対が必要で、係数表は **13 001 560 B（約 13 MB）** に膨張する（実測 `memory_bytes()`）。整数 rate 近似（48000→48006）は +125 ppm となり 5 ppm の系統誤差 — 10 分で ~1.4 ms のドリフト誤差に相当し採用不可。
6. **LinearResampler は f32 かつ −31 dBFS** — derived path の f64 fidelity 要件と品質の両方で不適。監視/プレビュー等の非 derived 用途にのみ残る。
7. **現行 2 候補とも時間変動比を扱えない**: drift 追従には (a) variable-step resampler 新設、(b) 定期 re-plan + crossfade、(c) 整数有理 polyphase + fractional-delay の 2 段構成、のいずれかが必要 — 次 Slice の設計課題。

## Decision Drivers（数値予算の根拠）

* `SyncResourceBudget`/`ClockSyncRequest` は既に `max_drift_ppm`/`max_buffer_frames`/`max_latency_frames`/`max_error_frames` の型を持つ — 本 ADR はその**値の根拠**を与える
* error budget は `relation_from_fit` が「有理数モデル自身の fitted window 内最大残差 + 1 tick」で正直に算出する方式を採用済み — 推定器の自己申告を信用しない
* 未計測の項目（実 backend での timestamp 分解能・CPU 実時間・真の latency）は推測で埋めず「未決・要実測」とする

## Decision

### D1: Clock 推定 — offline 較正は Batch LSQ、streaming 第一候補は Online weighted LSQ（λ は scenario 依存・製品化未決）、Windowed LSQ は clean/低 jitter の副次候補、Endpoint/AlphaBeta は棄却

* **Batch LSQ**（`EstimatorKind::LeastSquares`）を anchor 較正・offline 評価の既定とする。連続区間全体を 1 モデルで fit し、`ClockRelation::estimated` + `ClockEvidence::Measurement` に写す。jitter_pair で 0.84 ppm を記録した jitter 耐性の参照値 — `EstimatorKind::Online { lambda: 1.0 }` が O(1) state で同一結果を再現する。
* **Windowed LSQ** は **clean/低 jitter regime の副次 streaming 候補**とする。clean drift では w256 で ~0.4 ppm・±2000 ppm でも全 window <0.8 ppm を記録するが、**周期 jitter 下では window 長に対し非単調で閾値則を持たない**（sweep 実測: jitter_pair w512→−5.74 / w4096→29.19、overload w1024→−39.26 / w2048→−42.69）。jitter 耐性は windowed 自体には解決しない — Slice 3 の online weighted LSQ が計測済みの代替候補（後述）。`max_buffer_frames` の値は実 backend jitter 実測を依然待つ。
* **Online weighted LSQ（Slice 3 追加・計測済み）— streaming jitter 耐性の第一候補**: `OnlineLeastSquares`（`EstimatorKind::Online`）は O(1) state の streaming 推定器 — `lambda = 1.0` で batch LSQ と全 scenario 一致、`lambda < 1` の指数 forgetting は実効 memory ~`1/(1−lambda)` pairs。この計測 sweep（単一 jitter 実現・有限 λ grid）では windowed のような window/jitter 周期 aliasing による壊滅的破綻は観測されず誤差曲線は滑らかだったが、**単調収束ではなく最適 λ は scenario 依存**（jitter_pair は最長 memory が最良 ~0.84 ppm、overload は eff~2048 が最小 0.30 ppm→cumulative 1.84 ppm に悪化、drift_pair d0 は eff~512 が最小 0.32 ppm→cumulative 4.34 ppm — clamp plateau の履歴が長いほど効く）。また jitter 耐性の下限は観測 span — catalog jitter で正符号は ~0.5-1 s・~1 ppm 級は ~4-5 s を要し、重い jitter では ~1 ppm 未達もありうる。全計測は VirtualClock の**単一の決定的 jitter 実現**（period 固定・振幅 ±3/±8 tick）に基づく — jitter スペクトル一般への保証ではない。製品化（media-core 昇格・λ 既定値/適応・選択規則・forgetting の validity window 意味論）は未決のまま次 Slice 以降の判断。
* **Endpoint は棄却**（clamp/jitter/不連続に脆弱、計測で破綻を確認）。**AlphaBeta 固定 gain は棄却**（定常 wander、計測で確認）。再検討は適応 gain/PLL 再設計 + sub-tick 時刻が前提。
* **不連続処理**: `ClockGap`/`observe_timing` の `discontinuities` で系列を区間分割してから fit する。単一モデルで jump/epoch reset を跨がない — `ClockRelation::Estimated` の `valid_from`/`valid_until` が区間を保証する。**Slice 2 で実装済み**: `ruviform-audio-test::clock_intervals` の `detect_gaps`（記録済み `ClockGap` + `observe_timing` discontinuities の 2 系統を同一 cut index 空間に解決）→ `fit_intervals`（gap-free 区間ごとに `fit_samples`+`relation_from_fit`）。実測（`interval_catalog_report`、`cargo test -p ruviform-audio-test --lib clock_intervals::tests::interval_catalog_report -- --nocapture` で再現）: clock_jump d1 は全区間 LSQ +312 500 ppm/最大残差 18 280 frame → 区間分割後 2 区間とも 0.00 ppm・`error_budget=1`。epoch_reset d1 は −749 349 ppm/229 530 frame → 同様に 0.00 ppm・`error_budget=1`。observation_gap/overload d1 は drift=0 の clean clock のため全区間 fit でも勾配は壊れないが、分割により validity window が gap を跨がなくなり honesty が構造的に保証される（`opened_by` が区間を開いた `ClockGap` を保持）。ただしこの保証には3つの限定がある: (a) anchor（`at_source_ticks`）が観測 tick に一致しない記録 gap は cut を出さず fit が hole を跨ぎうる残存 miss リスクがある（module doc に明記、runner は最後に emit した sample tick を anchor に使うことで自らの記録では回避）; (b) `observe_timing` は interval ≥ 2×median または負のみを discontinuity とするため、median 以上 2×median 未満を含む前方跳躍は timing cut にならない; (c) `ClockRateModel::Tracked` の `valid_from`/`valid_until` は数値 tick window であり epoch 識別子を持たない — epoch reset で再利用される tick 値は区間を跨いで見分けられず、epoch 同一性の判断は consumer が `ClockSyncStatus::epoch` で行う責務である。

### D2: Resampler backend — derived path は f64 polyphase（`ResamplePlan`）を静的有理比に採用、有限区間の variable-step は D8

* 静的レート変換（例: 44.1 k↔48 k、デバイス native rate ↔ engine rate）には **`ResamplePlan`（f64 polyphase）を採用**する。`resample_into` は RT-suitable（alloc 無し・有界）、f64 で native fidelity を維持し、−116 dBFS の品質は LinearResampler（−31 dBFS, f32）を大きく上回る。係数表は plan 共有で per-stream コストを抑えられる。
* **`LinearResampler`（f32）は derived/fidelity path から除外**する。f32 量子化と線形補間の品質が Issue の f64 fidelity 要件を満たさない。既存 dsp primitive としての存続は妨げない。
* 任意 ppm の静的 polyphase 係数表は ~13 MB に膨張し、整数 rate 近似は誤差を持つ。区間単位で有理数の入力位相を引き継ぐ方式は D8。
* streaming 化のため `ResamplePlan` の block-wise `resample_into` には overlap/history 管理が必要 — per-stream の履歴バッファは `radius` 入力 frame + block 端処理で有界（D5 参照）。**Slice 4 で実装済み**: `ruviform-numeric::resample::StreamingResampler`（`ResamplePlan::streaming(max_input_block)` は `Result` 返し — 履歴容量の checked 算術と `Vec` 確保上限を超える引数は `Error::InvalidValue` で拒否、`push`/`finish`/`reset` は RT-suitable API）。履歴は `[f(next_out) − radius, seen)` に有界（quiescent 時 `≤ 2·radius`、push 中は `+ max_input_block`）、alloc なしで `assert_no_alloc` lane に登録済み。同一入力列の block 分割出力は one-shot `resample_into` と **bit 単位で一致**する（係数表・位相計算・積和順・両端ゼロ拡張規則が共通 helper に集約され、`to_bits` 比較で検証 — 6 rate 対 × 10 系列長 × 5 block サイズの有限検証で確認、一般の block 分割・長さへの証明ではない）。debug profile・単一実行の計測（44.1k→48k・1 s・512 sample block・87 push）では one-shot 93.0 ms / streaming 81.5 ms（ratio 0.876）・max history 64 sample（512 B）・履歴 capacity 584 sample — **debug・単一実行の指標値であり RT 予算の証拠ではない**。

### D3: Time domain — 参照グリッド上の engine frame を権威とし、device tick → engine frame を `ClockRateModel` で写像

* 観測は shared reference grid（engine frames @ `reference_rate`）上の `(engine_frame, InputStamp)` 対。`fit_samples` は `(reference_seconds, device_seconds)` に変換して fit し、`slope`（device-sec per ref-sec）から `drift_ppm = (1/slope − 1)·1e6` を導出 — `VirtualClock` の `drift_ppm`（tick 進行方向）と符号が逆になるのは写像側の補正だからで、`relation_from_fit` の変換は実測 error_budget ≤ 8 frame で検証済み。
* `ClockRateModel::Tracked` の `valid_from`/`valid_until` は fit に使った stamp 範囲をそのまま引く — window 外への外挿を型で禁止する。

### D4: FP 精度 — 契約型は厳密有理数（i128/u64）、f64 は非 RT 計測専用、resampler は f64

* `ClockRateModel`/`ClockRelation`/`DerivedStreamProvenance` は全て厳密有理数・`i128` で保持し、f64 を契約境界に持ち込まない。
* f64 は `clock_fit`（非 RT・alloc 許容）と `ResamplePlan`（f64 polyphase）に限定する。`relation_from_fit` は f64 fit を有理数へ量子化（drift 1e-6 ppm 刻み、offset 整数 tick 丸め）し、**error_budget は有理数モデル自身の残差で再計測**する — f64 の自己申告精度を信用しない。
* `LinearResampler` の f32 は derived path で使わない（D2）。

### D5: RT bounded buffer — resampler 履歴と jitter 吸収 buffer の上限を型と予算で規定

* polyphase の per-stream RT 状態 = 履歴 `radius` 入力 frame（44.1/48 k で 32 frame ≈ 0.73 ms）+ 現在 block。`resample_into` は呼出側確保済み buffer に書くだけで alloc しない — **Slice 4 で `StreamingResampler` として実装済み**: `push`/`finish`/`reset` は alloc なし・有界（構築のみ non-RT で `Result` 返し）、履歴は構造的に `2·radius`（quiescent）+ `max_input_block`（push 中）に抑えられ、実測でも max history 64 sample（44.1→48k・512 block、debug 単一実行）を確認した。状態は `O(radius + block)` に有界。
* jitter 吸収・drift 残差のバッファリングは `SyncResourceBudget::max_buffer_frames`/`max_latency_frames` で宣言制にする。**値は未確定・要実測** — Slice 3 で推定器側の観測要件は計測済みとなった（catalog jitter ±3-8 tick/64-32 frame・1 ms 観測で、正符号は ~0.5-1 s・~1 ppm 級は ~4-5 s の観測を要し、重い jitter では ~1 ppm 未達もありうる — 単一の必要 span 数は存在しない）。ただし実 backend の timestamp 分解能・delivery ジッタ・真の latency は未計測のまま — buffer 下限は実 2-Device scenario の実測を待って確定する。

### D6: 最大 Drift — `max_drift_ppm` 既定 2000、超過は `Incomparable`/degrade

* PoC で LSQ/Windowed は **±2000 ppm を誤差 <0.75 ppm で捕捉**（drift_stress scenario、clean・jitter 無し）。`SyncResourceBudget::max_drift_ppm` の既定提案値を **2000** とし、超過時は `evaluate_sync` が budget 違反として `DegradeWithExplicitConsent` または `FailStop` に落とす（実装済みの判定経路）。
* ±2000 ppm 超の真のドリフト特性は未計測 — `Incomparable` が正直な答えになる範囲を広げないよう、backend の `drift_observability` capability と併せて次 Slice で再評価。

## Budgets（本 Slice で確定した値と未決項目）

| 予算 | 値 / 状態 | 根拠 |
| --- | --- | --- |
| error budget（clock 写像） | `relation_from_fit` が fitted window 内最大残差 + 1 tick を `error_budget` に記録。実測: LSQ ~0.5 frame、Windowed w512 ~0.3–9 frame（jitter 依存） | `clock_fit` テスト・catalog report |
| 推定 drift 精度 | batch LSQ/online λ=1.0 <1 ppm（clean）、jitter 下 ~0.8 ppm（jitter_pair）。forgetting は実効 memory ~1/(1−λ) pairs に対し滑らかだが**非単調** — scenario 別の最適: jitter_pair は最長 memory ~0.84 ppm、overload は eff~2048 で 0.30 ppm（cumulative 1.84 に悪化）、drift_pair d0 は eff~512 で 0.32 ppm（cumulative 4.34 に悪化）。正符号は ~0.5-1 s・~1 ppm 級は ~4-5 s の観測が catalog jitter での目安（単一の必要 span 数は存在しない） | catalog report + window/forgetting sweep + convergence 実測 |
| resampler 品質 | polyphase −116.4 dBFS vs linear −31.2 dBFS（44.1→48k、多音 sine） | `resample_compare` 実測 |
| resampler latency | polyphase group delay ≈0.73 ms @44.1 k（radius 32）+ block 端処理。streaming 経路（Slice 4 `StreamingResampler`）は emit 可能分のみ逐次出力 — lookahead は radius 分の入力待ちで group delay と同程度。RT block size は未決 | `resample_compare` 実測 + `streaming_reports_cost_and_bounds`（debug 単一実行） |
| resampler memory | 静的 plan 83 200 B（44.1↔48k）。drift 任意 ppm だと ~13 MB で非現実的。streaming 履歴は `max_input_block + 2·radius + 8` sample に有界（44.1→48k・512 block で capacity 584 sample ≈ 4.7 kB、実測 max history 64 sample） | `memory_bytes()` 実測 + `history_len`/`push_capacity` |
| estimator CPU | O(n) per fit（非 RT）。streaming は window あたり O(w)。RT 内では走らせない | 設計（非 RT 経路） |
| resampler CPU（streaming） | Slice 4 `StreamingResampler` — push/finish は同一 FIR 仕事 + O(block) drain。debug 単一実行で one-shot 93.0 ms / streaming 81.5 ms（44.1k→48k・1 s・512 block、ratio 0.876）— **debug・単一実行の指標値で RT 予算の証拠ではない** | `streaming_reports_cost_and_bounds`（`--nocapture` で再現） |
| max drift | `max_drift_ppm = 2000` 提案（実測 ±2000 で <0.75 ppm、clean） | drift_stress 実測 |
| buffer/latency 予算 | **未確定・要実測** — 推定器側の観測要件は計測済み（catalog jitter で正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s、単一の必要 span 数は存在しない）だが、実 backend の timestamp 分解能・delivery ジッタ・真の latency は未計測で buffer 下限は確定できない | 実 2-Device scenario |
| 採用 backend（cross-device clock evidence を報告できる backend） | **未決・要実測** — capability 型は実装済みだが、どの backend が `domain_identification`/`timestamp_reporting`/`drift_observability`/`cross_clock_evidence` を報告できるかは未計測 | 実 2-Device scenario（次 Slice） |
| drift resampling 実装 | 有限区間の f64 variable-step は D8。実機の動的な再計画は別途必要 | #1327 |

## Consequences

* 契約骨格（`ClockRelation`/`Capability`/`Budget`/`FailStop`/`DegradeWithExplicitConsent`/非 RT `Epoch`/`Gap`/`Confidence`/`Latency` 照会）は additive に着地済みで、本 ADR の数値はその `SyncResourceBudget`/`error_budget`/`validity window` を実測で裏付ける。
* streaming 推定の jitter 耐性候補として Slice 3 の Online weighted LSQ（λ=1.0= batch 等価の O(1)-state 参照 / λ<1= 指数 forgetting）を計測した — この計測 sweep では windowed の aliasing による壊滅的破綻は観測されなかったが（単一 jitter 実現・有限 λ grid の範囲での観測）、誤差は実効 memory に対し滑らかであるものの**単調ではなく最適 λ は scenario 依存**（overload・clamp plateau 系列では長 memory が悪化）。観測 span が精度の下限（catalog jitter で正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s）であり、buffer 予算の確定は実 backend 実測を依然待つ。
* 静的変換の係数・stable ID はそのままに、時間変動比の入力だけを明示的に別経路で扱う（D8）。
* alpha-beta/Endpoint の棄却は「固定 gain servo・端点比は本 stamp 形（整数 tick・1 ms 間隔）では使えない」という再現可能な負の結果として記録され、将来 sub-tick 時刻や適応 gain を導入する際の比較基準になる。
* Slice 2 で `ClockGap` 駆動の区間分割パイプライン（`clock_intervals`）が実装され、検出された不連続は区間ごとの `Estimated` relation（各々の validity window 内のみ有効）に分解され、記録 gap と tick 系列観測の 2 系統の証拠が `opened_by`/`cuts` に残る。ただし区間保証は検出された cut に限る — anchor 不一致の記録 gap（残存 miss）や 2×median 未満の前方跳躍（median 以上を含む）は timing cut を経ず区間を跨ぎうる。また `Tracked` の validity window は数値 tick 範囲のみで epoch を区別しないため、epoch reset で tick 値が再利用される場合の epoch 同一性は consumer の `ClockSyncStatus::epoch` 照合に委ねられる。残る未解決は jitter 耐性推定器の製品化判断と、区間分割の製品化判断（現状は PoC/reference 実装）。
* Slice 3 で jitter 耐性 streaming 推定器（`OnlineLeastSquares`/`EstimatorKind::Online`）を PoC 実装・計測: λ=1.0 は batch LSQ の O(1)-state 等価（全 scenario で一致）、指数 forgetting（λ<1）は実効 memory ~1/(1−λ) pairs に対し滑らかな誤差曲線を持ち、この計測 sweep では windowed の aliasing による壊滅的破綻は観測されなかったが（単一 jitter 実現の範囲）、**最適 λ は scenario 依存で単調収束ではない**（jitter_pair は最長 memory が最良 ~0.84 ppm、overload は eff~2048→0.30 ppm の後 cumulative 1.84 ppm に悪化、drift_pair d0 は eff~512→0.32 ppm の後 cumulative 4.34 ppm に悪化）。観測 span の下限は prefix 計測で判明（正符号 ~0.5-1 s・~1 ppm 級 ~4-5 s、重い jitter では ~1 ppm 未達もありうる）し、`max_buffer_frames` の確定は実 backend jitter 実測待ちのまま。忘却による病的領域の減衰は長所でもあり短所（事実 7）— 製品化（media-core 昇格・λ 既定値/選択規則・validity 意味論）は未決。
* Slice 4 で `ResamplePlan` の streaming overlap 管理を `ruviform-numeric::resample::StreamingResampler` として実装: `push`/`finish`/`reset` は alloc なし・有界の RT-suitable API で `assert_no_alloc` lane に登録済み（構築 `ResamplePlan::streaming` は `Result` 返しの non-RT — 履歴容量の checked 算術と `Vec` 確保上限超過を `Error::InvalidValue` で拒否）、履歴は `2·radius`（quiescent）+ `max_input_block`（push 中）に構造的に有界（実測 max history 64 sample @44.1→48k・512 block）。one-shot との等価は係数・位相・積和順・ゼロ拡張規則を共通 helper に集約したことで保証し、6 rate 対 × 10 系列長 × 5 block サイズで `to_bits` の bit 単位一致を確認（有限検証・一般証明ではない）。**残る注意**: `StreamingResampler` は静的有理比のみを扱い、drift 追従（時間変動比）は依然として未実装 — 次 Slice の variable-step/2 段構成設計がこの型を土台にする。

## Leftover（次 Slice 以降）

1. 実 2-Device scenario での backend capability 実測（`clock_sync_capability` が `Unsupported`/`Unknown` に留まるかを実機で確認）→ `max_buffer_frames`/`max_latency_frames`/`max_drift_ppm` の確定値。
2. drift 追従の実機時刻・遅延予算を検証し、有限の比率列（D8）の再計画を評価する。
3. ~~`ResamplePlan` block-wise → streaming overlap 管理の RT 経路実装（bounded history の実測 CPU/latency）~~ → **Slice 4 で実装済み**: `ruviform-numeric::resample::StreamingResampler` — `push`/`finish`/`reset` の RT-suitable API（alloc なし・有界、`assert_no_alloc` lane 登録済み）、構築は `Result` 返しで容量算術 overflow・確保上限超過を `Error::InvalidValue` 拒否、履歴 `≤ 2·radius`（quiescent）+ `max_input_block`（push 中）に構造的に有界、one-shot との `to_bits` bit 一致を 6 rate 対 × 10 系列長 × 5 block サイズで確認。CPU/履歴の実測値は Budgets 表に記録（debug 単一実行の指標値 — RT 予算の確定には release/実機計測が別途必要）。
4. ~~jitter 耐性を持つ streaming 推定器の設計~~ → **Slice 3 で計測済み・ただし λ 選択は未解決**: `OnlineLeastSquares`（`EstimatorKind::Online`）— λ=1.0 は batch LSQ の O(1)-state 等価、λ<1 の指数 forgetting は滑らかな誤差曲線を持ち、この計測 sweep では windowed の aliasing による壊滅的破綻は観測されなかったが（単一 jitter 実現の範囲）、最適 λ は scenario 依存（jitter_pair は最長 memory・overload は eff~2048・drift_pair d0 は eff~512 が各々最良）で単調収束ではない。残るのは製品化・選択規則の判断: media-core への昇格形（contract 型に online estimator を持ち込むか consumer/engine 責務のままか）、λ の既定値・適応/選択規則（対象 jitter/履歴特性での sweep 前提）、forgetting の validity window 意味論（`used_range` は全区間を主張するが実効重みは末尾 ~1/(1−λ) pairs）、実 backend jitter での再評価、および Windowed LSQ の適応 window・区間分割 fit の製品化判断。

~~旧 Leftover 4（`observe_timing` discontinuities → `ClockGap` 区間分割パイプライン）は Slice 2 で `ruviform-audio-test::clock_intervals` として実装済み~~ — `detect_gaps`/`fit_intervals`、9 scenario catalog での区間分割実測（`interval_catalog_report`）を含む。

### D7 (#1328): 有限の観測窓と失効

D1 の選択保留は有限窓について解消。`ruviform_audio::clock_sync::calibrate` は前半だけで累積 LSQ（λ=1）・batch・λ=511/512・2047/2048 を学習する。後半を含む全点で連続予測と整数写像の両方が上限内の候補から最大誤差最小を選び、同点は列挙順。窓外へは延長しない。絶対 tick の f64 変換は 2^63 近傍で傾きを壊すため、整数原点を引いてから秒へ変換する。合成9シナリオと大原点の対照は `clock_fit_anchor`、許可と区間・資源の反例は `clock_sync_gate`。同点域 1e-9 frame は候補間の選択用であり、許容残差に足さない。時計推定・同意判定は非RT。既知の連続軸が失われたら、補間履歴を含む計画は再較正まで再利用しない。

仮想経路の同一rate・時刻の近さは共通epochの証拠ではない。初回稼働中の正の callback 間隔最小値と、前ブロック長÷公称rate（ns切上げ）からの最大絶対差を記録する。各方向では初回callbackを原点に `max |(t_ns−t0_ns)×rate−先行frame累計×10^9|`（10⁻⁹ frame単位）も記録する。エラー・時刻逆行/停滞・既知の入力位置飛び/ドメイン変更・算術範囲外では値を破棄する。これは公称rateと到着時刻の差であって異時計の同期残差ではない。収録ハンドオフ最大保持量はデバイスキュー占有ではない。Windows実機・物理2時計は今回 NotRun。分解能・対応点・独立性・遅延の未観測値は未確定とし、±2000 ppm や合成64 frameの検査値を製品の既定保証には採用しない。

仮想 mono 44.1→48 kHz の有限区間に限る採用値（`rt_virtual_drift_budget_keeps_the_prepared_f64_path_bounded`）：128 入力を 64 ずつ渡し、±120 ppm、誤差上限 2 frame、遅延上限 64 frame、保持上限 128 frame とする。後二者は注入値であり 65 / 129 なら停止する。実測の端点遅延ではない。非 RT で準備した 1 区間の係数・履歴・比率表は 1025×64×8 + 64×8 + 32 = 525344 byte 以下、入出力領域は別。先読み 32 入力、各 push / finish は最大 128 出力×64 tap = 8192 項と有限の検査・コピー。無割当、出力 35 + 70 + 35、位相、原音不変を検査する。これは演算量上限であり、壁時計時間や物理バックエンドの採用予算ではない。

### D8 (#1327): 有限の比率列を f64 で直接補間

`VariableResampler` は出力境界で「入力/出力」の正の有理 step を変更し、現在位相で出力してから加算する。初期位相と区間の既約分母の LCM は u64、終端位相は u128 に収まることを事前検査する。step は [1/2, 2]、区間数 1..=4096、最大入力ブロックは 2^20 以下。44.1→48 kHz、入力 88,200、出力各 48,000 で写像 +120→−120 ppm のとき、次位相は 7875000000000/89285713。整数 frame に丸めてはいけない。

Linux x86_64 Rust 1.99、`cargo test --locked --release -p ruviform-audio-test --test resample_compare -- --nocapture`。2 秒 mono、440/5000/15000 Hz、0/±120/±2000 ppm、1 秒で符号反転、両端各 128 frame を誤差対象外とする。以下は +120→−120 の RMSE / 最大誤差 / 処理 µs（準備を除く単発値、保証ではない）。

| kHz | 直接 | 静的 polyphase + 可変 delay |
|---|---|---|
| 44.1→48 | 1.495730e−6 / 4.310561e−6 / 124456 | 2.674793e−6 / 7.805951e−6 / 135535 |
| 48→48 | 1.274612e−6 / 3.567385e−6 / 114973 | 1.274612e−6 / 3.567385e−6 / 110568 |
| 48→44.1、23.5 kHz 折返し | 1.055952e−4 / 2.107486e−4 / 86188 | 6.984557e−5 / 1.098024e−4 / 99142 |

両候補の分割一致を前提に、誤差、先読み、CPU の順に比較。44.1→48 では直接補間の誤差が小さく先読みは入力 32 frame（2段は入力32 + 中間32）。使用量は係数 1025×64×8 + 履歴 64×8 + 区間 2×32 = 525376 B 対 608576 B（比較用の中間 PCM 768000 B は別）。48→48 は静的段が恒等なので誤差は同じ。これらの可変比には直接補間を採用する。折返し例では2段が優位で、任意の帯域や downsample の品質は保証しない。実機の経路選択・予算は未確定。
