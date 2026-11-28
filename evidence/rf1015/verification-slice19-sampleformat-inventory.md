# rf1015 slice 19 — SampleFormat canonical inventory 検証証跡

## Sync state

| 項目 | 値 |
| --- | --- |
| base SHA | `e3f650167712da00d2849a09479c2a950a127f8f` |
| 検証対象 SHA / verified Sync Commit | `2617f2d4122d17789e867492abdd138b2b3f9958` |
| 対象 group | `WAV-SAMPLE-CONVERT`、`WAV-DECL-GATE`（membership domain のみ） |
| canonical selective lane | `mise run test-formal-kani wav-sample-convert` / `mise run test-formal-kani wav-decl-gate` |

`2617f2d4` は canonical inventory/probe、WAV conversion/declaration enumeration migration、selective lane を含む最後の製品/proof/mise 変更 commit である。後続 commit は docs/skill/evidence の同期に限定し、verified Sync Commit を動かさない。最終 PR head SHA は evidence が自分自身を固定点として書けないため PR 本文で記録する。

## 境界と保証

`SampleFormat::ALL` は `ruviform-audio-core` の additive public associated constant であり、既存 variant・`bits_per_sample`/`is_float`/`is_integer`/`is_unsigned` semantics・RT contract・public re-export shape を変更しない。inventory と private exhaustive-match probe は同一の variant list から生成される。variant 追加時に list へ追加されなければ probe が non-exhaustive となり compile error になる。probe は public API ではない。

WAV conversion proof `write_sample_documented_policy` は手動 `%10` selection を廃止し、canonical inventory の symbolic index を使う。index に対する `kani::assume(index < SampleFormat::ALL.len())` は canonical slice domain への入力域制限であり、`f32` 値や slice が表す format 値を狭めるものではない。proof は symbolic `f32`、wire format exact byte count、documented NaN/clamp/round/F32 bit-verbatim policy、non-wire no-op を維持し、Unwinding Assertions を無効化しない。

WAV declaration membership proof も canonical inventory の symbolic index へ移行した。`EXPECTED_WIRE_FORMATS` / `EXPECTED_NON_WIRE_FORMATS` は production capability slice から独立した oracle であり、canonical variant がどちらにも分類されなければ silent pass しない。`WIRE_FORMATS`、`format_tag`、`wire_declaration_decision`、`Wire::new`、diagnostics、`ErrorKind`、byte layout、sample conversion semantics は変更していない。

Kani Pass に含めない領域は従前どおり、shell-core connection as Kani proof、diagnostic exact text、`io::Error` 表現、Vec/header write、`SampleRate::new` normalization、symbolic rate interior、任意 sink/任意 layout serialization、serde/parser shells、consumer compatibility である。consumer compatibility は最終 PR head に対する外部 consumer-verify run で評価し、Kani Pass へ転用しない。

## 実行環境とコスト

canonical verdict は WSL2 (`Ubuntu`) 経路の mise lane で取得した。補助計測（canonical ではない）は同一 selector を WSL2 内で `/usr/bin/time -v` 付きに実行した結果である。

| 項目 | `wav-sample-convert` | `wav-decl-gate` |
| --- | ---: | ---: |
| OS/Arch | WSL2 Ubuntu, Linux x86_64 | WSL2 Ubuntu, Linux x86_64 |
| Kani | Kani Rust Verifier 0.68.0 (cargo plugin) | Kani Rust Verifier 0.68.0 (cargo plugin) |
| CBMC | 6.11.0 | 6.11.0 |
| canonical lane wall clock | 18.727 s | 77.461 s |
| canonical harness verification time 合計 | 2.940532 s | 53.59238263 s |
| auxiliary CPU time | user 9.47 s + system 2.03 s = 11.50 s（0.192 CPU-min） | user 68.13 s + system 6.17 s = 74.30 s（1.238 CPU-min） |
| auxiliary wall clock | 18.54 s | 74.84 s |
| auxiliary peak memory | 511,552 KiB | 1,234,264 KiB |
| 事前予算 | 5 CPU-min / 1 GiB | 20 CPU-min / 4 GiB |
| 判定 | 予算内 | 予算内 |

`wav-decl-gate` の verification time 合計は slice 18 の 39.330 s から 53.592 s へ増えた。dominant cost は canonical inventory migration 後も fmt/header serialization matrix であり、membership domain 移行による増分を含めても事前予算内である。入力域 narrowing や Unwinding Assertions 無効化で cost を合わせていない。

### `wav-sample-convert` harness

| harness | verdict | verification time |
| --- | --- | ---: |
| `convert::proofs::write_sample_documented_policy` | `SUCCESSFUL`、0/487 failed（7 unreachable） | 2.940532 s |

### `wav-decl-gate` harness

| harness | verdict | verification time | cover |
| --- | --- | ---: | --- |
| `wav::proofs::wav_decl_gate_fmt_and_header_layout` | `SUCCESSFUL`、0/3897 failed（311 unreachable） | 45.718597 s | cover なし |
| `wav::proofs::wav_decl_gate_byte_rate_boundary_large_align` | `SUCCESSFUL`、0/181 failed（1 unreachable） | 1.6442524 s | 1/1 satisfied |
| `wav::proofs::wav_decl_gate_byte_rate_boundary_mid_align` | `SUCCESSFUL`、0/181 failed（1 unreachable） | 1.4627905 s | 1/1 satisfied |
| `wav::proofs::wav_decl_gate_byte_rate_boundary_small_align` | `SUCCESSFUL`、0/189 failed（1 unreachable） | 2.1744912 s | 2/2 satisfied |
| `wav::proofs::wav_decl_gate_width_exactness` | `SUCCESSFUL`、0/44 failed | 0.47207573 s | 4/4 satisfied |
| `wav::proofs::wav_decl_gate_membership_exactness` | `SUCCESSFUL`、0/119 failed（1 unreachable） | 2.1201758 s | 2/2 satisfied |

## Mutation / Able to Fail

transient mutant はいずれも commit せず、実行後に byte-for-byte で復元した（`cmp` 一致）。

1. WAV declaration membership: `format_tag(SampleFormat::F64)` を supported に見せる mutant。`mise run test-formal-kani wav-decl-gate` は exit 1、lane verdict `fail`。`wav_decl_gate_membership_exactness` が `format_tag(format).is_some() == oracle_wire` assertion failure（1/119 failed）を検出した。fmt/header non-regression を含む他 5 harnessは Passだった。完全復元後に同 selective lane exit 0 / Pass。
2. WAV sample conversion inventory coverage: non-wire `SampleFormat::F64` が `write_sample` で 1 byte を emit する mutant。`mise run test-formal-kani wav-sample-convert` は exit 1、lane verdict `fail`。`out.is_empty()` assertion failure（1/487 failed）を検出した。完全復元後に同 selective lane exit 0 / Pass。
3. compile-time inventory probe: macro inventory から `S32` を一時的に省略する mutant。`mise run check ruviform-audio-core` は exit 101、`error[E0004]: non-exhaustive patterns: SampleFormat::S32 not covered` を検出した。完全復元後に同 check exit 0 / Pass。

mutation run の fail は検出成功であり、lane regression とは区別する。既存 round→trunc proptest mutation 検出履歴も `WAV-SAMPLE-CONVERT` の検出能力証跡として維持する。

## 正規検証

| コマンド | exit | 結果 |
| --- | ---: | --- |
| `mise run fmt-check` | 0 | Pass |
| `mise run check ruviform-audio-core` | 0 | Pass |
| `mise run lint ruviform-audio-core` | 0 | Pass |
| `mise run test ruviform-audio-core` | 0 | Pass（unit 69、compile-fail doctest 37、doc 2） |
| `mise run check ruviform-io-wav` | 0 | Pass |
| `mise run lint ruviform-io-wav` | 0 | Pass |
| `mise run test ruviform-io-wav` | 0 | Pass（unit 7、contract 19、formal 11、roundtrip 9、doctest 3） |
| `mise run test-formal` | 0 | Pass（formal_wav 11/11 を含む） |
| `mise run test-formal-kani wav-sample-convert` | 0 | Pass（1/1 harness） |
| `mise run test-formal-kani wav-decl-gate` | 0 | Pass（6/6 harness） |
| `mise run test-formal-kani invalid-selector` | 2 | 期待どおり Kani 実行前の usage error |
| controlled mutation → selective Kani / check | 1 / 1 / 101 | 検出成功（semantic failure / compile-time non-exhaustive failure） |
| post-revert selective Kani / check | 0 / 0 / 0 | Pass |
| `mise exec -- prek run --all-files` | 0 | Pass |

`cargo check --locked --all-targets -p ruviform-io-wav` と `cargo doc` は補助証拠（canonical = mise）として実行し、いずれも成功した。`SampleFormat::ALL` は生成 rustdoc に現れる。

## branch CI

`gh workflow run ci.yml --repo scarecrow173/ruviform --ref test/1015-sampleformat-inventory` で manual dispatchし、run <https://github.com/scarecrow173/ruviform/actions/runs/46173454015> を foreground `gh run watch --exit-status` で追跡した。target headは evidence commit `e7ed36915788fa0f29d6128d129c5788dbe9b3ec`、createdAt `2026-11-28T18:00:15Z`、最終 status `completed`、conclusion `success`、23/23 job success（`ci-summary` を含む）、updatedAt `2026-11-28T18:13:32Z` である。

初回 attempt では `l1-real-verify (windows-latest)` が `ruviform-plugin-test-clap` の real-plugin attach integration 2件（`attach_midi_note_off_releases_to_silence`、`attach_transport_clicks_follow_production_plan_musical_handoff`）で failし、`ci-summary` も failだった。この laneは本 sliceの lease外 plugin/real-time attach経路であり、失敗は compile errorではなく runtime timing/evidence assertionだった。`gh run rerun --failed` で同じ runの failed jobだけを再実行したところ同 laneは passし、run全体は successへ収束した。初回 failureと rerun passを区別して記録し、flaky と断定はしない。

branch CI は対象 branch headの検証であり、Proof Passや consumer互換 Passへ転用しない。merge後 main統合検証の代用でもない。

## Consumer impact assessment（repo 内 baseline）

最終 PR head に対する consumer verdict は、SHA 関係を壊さないため repo 内 evidence に後追い commit せず、GitHub Actions artifact/Job Summary と PR 本文を正本とする。ここには checkout 時点の影響調査だけを記録する。

| consumer | checkout SHA | 影響調査 |
| --- | --- | --- |
| audio-lens | `0f1a1aac86336bff98df8bab1162e23bf5c36672` | `ruviform-audio-core` dependency はあるが、`SampleFormat::ALL` use なし。`ruviform_audio_core::SampleFormat` ではなく audio-lens 独自 `al_media::SampleFormat` が主たる使用であり、additive associated constant による破壊的影響は見えない |
| synvelis | `240aaf0f262b13c27d62030f82a3843412f0cc37` | `ruviform_audio_core::SampleFormat` variants、`WavOutputSpec`、`make_encoder`、`open_muxer` の使用あり。`SampleFormat::ALL` use なし。既存 variant/semanticsを変更しない additive API のため source compatible 見込みだが、最終 PR head の consumer-verify run が必要 |

consumer-verify は Ubuntu 中心の candidate evidence であり、3OS/main 統合検証の代用ではない。片側 lane の結果を他側へ転用しない。既存 consumer 不具合や環境 NotRun は ruviform 製品回帰と切り分け、判断できないものは unknown とする。

## 残る未証明領域

- symbolic `SampleRate` interior、shell-core connection as Kani proof、arbitrary Write+Seek sink、任意 layout serialization、frame/body transport、archive upper composition、serde/parser shells。
- WAV muxer/header additional proofs、`open_muxer` Err-direction composite proof。
- consumer-specific contracts、精度・RT・互換性の最終 acceptance。これらは consumer-verify lane と Coordinator acceptance に残る。
- `W-IPC-SERDE` independent proof、`W-FRM-OVERSIZE` independent proof は Deferred のまま。
