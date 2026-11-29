# rf1070: plugin-originated state permission denial

## 目的

VST3/CLAP fixture plugin が非 RT state save/restore に対して permission/capability refusal を起こし、production host path がそれを `HostError::PermissionDenied` として保存する。RT process fault law、既存 fault band、既存 wire tag は変更しない。

## HostError と wire

`HostError::PermissionDenied` は plugin 自身が state operation を permission/capability 上拒否したことを示す。host/OS/filesystem 側の保存先 denial、capability 不在の `Unsupported`、理由不明の ABI 失敗 `PluginFailed` とは区別する。wire version は 10、host-error tag は 11。tag 0-10 と command/reply tag は変更しない。

## fault trigger

`test_fault` の `Fault` range を `[0.0, 9.0]` に拡張する。既存 band は維持し、exact plain `8.0` は従来どおり `invalid`。`(8.0, 9.0]` が permission trigger で、processing は pass-through のまま非 RT state save/restore だけを拒否する。normalized trigger の代表値は `8.5 / 9.0`。VST3 stepCount は 8（9 modes）。

## fixture/adapter signal contract

標準 ABI failure だけから permission を推測しない。VST3 `kResultFalse` と CLAP state boolean failure は、単独では `PluginFailed` のままである。permission は fixture-private な versioned diagnostic seam でだけ通知する。

### CLAP

extension id は `ruviform.state-permission`。vtable は `contract_version(plugin) -> u32` と `state_rejection(plugin) -> u64`。version 1 では diagnostic の high 32 bit が generation、low 32 bit が code。code 1 は permission denial、2 は generic state rejection。

### VST3

fixture-private interface `IRvfStatePermission`、TUID `RVFSTATEPERM0001`。vtable は `FUnknown` に続き `contract_version(this, reserved0, reserved1) -> u32`、`state_rejection(this, reserved0, reserved1) -> u32`。reserved は version 1 で 0。diagnostic の bit 16-31 が generation、bit 0-15 が code。state surface のない class は version 0 を返し、adapter は seam を無視する。

### freshness rule

adapter は serialized state verb の前に diagnostic を snapshot し、verb 失敗後に再読する。generation が変化し code が 1 のときだけ `PermissionDenied`。seam absent、version mismatch、stale diagnostic、code 2、または generic ABI failure は `PluginFailed`。`kNotImplemented` / extension absent は従来どおり `Unsupported`。

generation は各 rejection で increment するため、input blob marker や boolean failure と違い、plugin がその serialized verb 中に記録した rejection であることを区別できる。host/store 側の stream・filesystem・permission failure は plugin-owned generation を進められないため、常に `PluginFailed` などの従来分類に留まり、plugin-originated `PermissionDenied` へ再分類しない。host 側特殊ケース、環境変数、argv、fixture 名判定、mock 置換は使わない。

## unarmed state contract

`test_fault` は unarmed 時に full state roundtrip を提供する。blob は 20 byte の `RFFD` v1: magic、version、armed plain `f64`、checksum。VST3 では component payload が plain value、controller payload が normalized value。CLAP は state extension が同じ codec を使う。malformed blob は generic state rejectionとして `PluginFailed` に留まり、状態を変更しない。

## retry semantics

`PermissionDenied` は instance terminal failure を意味しない。trigger 解除後の command は fixture law に従って継続する。現行 supervisor retry accounting は `Unsupported` だけを budget 対象外とする既存契約であり、本変更はその挙動を変えない。policy-like denial の retry 扱いを変える場合は supervisor 所有領域の別変更として扱う。
