---
title: "rf#1009 positive overflow redefinition evidence"
status: draft
created: 2026-12-02
updated: 2026-12-02
issue: 1009
---

# positive overflow redefinition evidence

## 対象

- branch: `feature/issue-1009-overflow-redefine`
- base: `8c1db4a30af5190730aa67efac5379e19ffd167b`（fetch 後の `origin/main`）
- OS: Microsoft Windows（local worker）
- 本 evidence は positive `capture-overflow-drop-input` の正式 Unsupported 再定義 slice の記録である。provisioned 実走、driver/OS 挙動の新規検証、AC3 の充足宣言、Issue close の証拠ではない。

## 再分類の記録

positive `capture-overflow-drop-input` は、non-notification shared-mode capture では正式な Unsupported に再分類した。根拠は [NN3](../../docs/designs/issue-1009-non-notification-capture-xrun.md) の反証表と run `46441303988` attempt 1 の実測である。実測では workflow job と driver build が成功しても、typed `DeviceError::Xrun`=0、`ClockDiscontinuity`=0、forward frame-position gap=0 だった。workflow success は case Pass の根拠にしない。

negative `capture-content-gap-input-negative` は同じ run で Pass 済みである。`sample_gap_detected=true`、typed `DeviceError::Xrun`=0、`ClockDiscontinuity`=0、forward frame-position gap=0、stream 継続を確認した。この Pass は content gap negative control の evidence であり、positive overflow evidence へ転用しない。

capability matrix は [runbook](../../docs/designs/issue-629-provisioning-runbook.md) の input capture overflow 行を Fail から Unsupported へ更新した。設計の正本は [positive overflow の再定義](../../docs/designs/issue-1009-positive-overflow-redefinition.md) である。

## AC3 解釈変更の Issue コメント文案

次の文案は Coordinator が Issue へ投稿するためのものである。Worker は投稿していない。

```text
AC3 の解釈を明示します。条文にある「drop/gap/underrun の evidence」は、すべての種類が typed Pass evidence を持つことではなく、実行可能な case では provisioned 実走の Pass/Fail evidence を、公開契約上成立しない case では Unsupported とその反証根拠を区別して記録すること、と解釈します。

現時点の対応づけは次のとおりです。negative `capture-content-gap-input-negative` は run `46441303988` attempt 1 で Pass です。positive `capture-overflow-drop-input` は、non-notification shared-mode capture の公開契約では position-ring-timestamp correlation を破らずに drop を表現できないため、調査済みの正式 Unsupported です。output render underrun も現行 cpal/shared-mode WASAPI output contract では typed output xrun oracle を構成できないため、調査済みの正式 Unsupported です。

この再分類は typed positive evidence の取得を断念する受入条件の解釈変更です。negative gap の Pass を positive drop の evidence に転用せず、adapter mapping 層の property test を OS 配送層の evidence に転用しません。production で自然に起こり得る shared-mode capture overrun が forward device-position gap または `DATA_DISCONTINUITY` として WASAPI から観測できるかは、決定的注入が不能なため未検証の OS 挙動として残ります。

このコメントは AC3 の充足宣言や Issue close ではありません。最終的な受入判定は別途行います。
```

## adapter mapping 層の検証

`crates/ruviform-audio-device` の dev-dependencies に proptest を追加し、`src/wasapi_input.rs` の in-file test module に property-based 検証を追加した。対象は private seam の `PositionTracker::classify_and_reanchor` と `handle_packet` で、production コードの挙動変更はない。

確認する性質は次のとおりである。

1. contiguous、forward gap、backward jump、reset、random、zero-width、`u64` 境界を含む position 系列で、分類が expected position との大小関係に一致する。
2. forward gap では `DeviceError::Xrun` が `DeviceError::ClockDiscontinuity` より先に通知される。
3. tracker 起因と flag 起因の `ClockDiscontinuity` は重複しない。
4. mismatch 後に新 epoch へ re-anchor され、後続の contiguous packet が再び boundary として報告されない。
5. 任意入力で panic せず、expected position は `u64` 境界で saturating する。

この検証は WASAPI の下・公開契約の内側にある adapter mapping 層だけを対象にする。driver→OS→adapter の実経路、shared-mode OS 配送層で overrun が forward device-position gap または `DATA_DISCONTINUITY` として観測できるか、provisioned endpoint で typed positive evidence が得られるかは検証しない。テストコメントにも同じ境界を明記した。

## 残余の未知

production の shared-mode capture overrun が実際に起きたとき、WASAPI が forward device-position gap または `DATA_DISCONTINUITY` を返すかは未検証である。rf#1002 run `45575005948` の `xrun_probe` では、active stream callbacks=423 に bounded user-mode starvation を与えても typed xrun、clock discontinuity、stream invalidation、その他 error はすべて 0 だった。決定的注入が不能なため、この slice では OS 挙動を検証しない。統計的 soak 検証も AC3 の根拠にしない。

## 変更範囲

- `crates/ruviform-audio-device/src/wasapi_input.rs` — `#[cfg(test)]` test module への追加のみ。production コードの挙動変更なし。
- `crates/ruviform-audio-device/Cargo.toml` — dev-dependencies への proptest 追加のみ。
- `Cargo.lock` — proptest dev-dependency の lockfile 反映のみ。proptest 自体は既存 lock 済みの 1.12.0 で、新規 package 追加なし。
- `docs/designs/issue-1009-positive-overflow-redefinition.md` — 新規。
- `docs/designs/issue-1009-non-notification-capture-xrun.md`、`docs/designs/issue-1009-virtual-xrun-injection.md`、`docs/designs/issue-629-provisioning-runbook.md` — positive Unsupported 再定義への同期。
- `evidence/rf1009/positive-overflow-redefinition.md` — 本記録。

driver、workflow、schema、controller、harness、adapter public contract、docs index は変更していない。branch-ref `virtual-audio-driver-probe.yml` の新規実走と artifact 採取は行っていない。

## ローカル検証

| コマンド | OS | exit | 判定 | 要点 |
| --- | --- | ---: | --- | --- |
| `mise run fmt-check` | Windows | 0 | Pass | rustfmt check pass |
| `mise run check ruviform-audio-device` | Windows | 0 | Pass | cargo check `--locked --all-targets` pass |
| `mise run lint ruviform-audio-device` | Windows | 0 | Pass | clippy `-D warnings` pass |
| `mise run test ruviform-audio-device` | Windows | 0 | Pass | 88 unit tests、16 integration tests、6 doctests pass。property tests 3 件を含む |
| `mise run lint-audio-real-input` | Windows | 0 | Pass | real-device feature 込み clippy `-D warnings` pass |
| `mise run test-ci-daily` | Windows | 0 | Pass | ci/daily contract tests pass |
| `mise run test-ci-tracker` | Windows | 0 | Pass | 108 tests pass |
| `mise exec -- prek run --all-files` | Windows | 0 | Pass | whitespace/EOF/YAML/TOML/actionlint hooks pass |

補助証拠として `mise exec -- cargo check -p ruviform-audio-device --all-targets` を実行し、exit 0 を確認した。canonical 検証は mise タスクである。

provisioned workflow、driver build、virtual endpoint runtime、real-device runtime はこの slice の予算外で NotRun。positive case は正式 Unsupported のため、これらの未実施は acceptance の失敗ではない。統合検証は merge 後の main SHA に対する必須 CI で別途確認する。
