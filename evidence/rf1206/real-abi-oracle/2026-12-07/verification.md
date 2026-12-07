# rf#1206 impl-s5 production real ABI tiny-edge oracle verification

## 対象と SHA 連鎖

- verification target implementation HEAD: `80346d4ce8f8388460f1ee874656bdc60b73d411`
- implementation HEAD tree: `0245ceab9ea690af8991f34e5439f3e2545b6724`
- base / merge-base `origin/main`: `66f923f520d64e06bdbeda8936a65f181c1d71ee`
- evidence generated UTC: `2026-12-07T01:44:48Z`
- OS/Arch: Windows 11 / x86_64（Orca worktree `G:/orca/workspaces/ruviform/rf1206-real-abi-oracle`）
- tools: mise `2026.11.2 windows-x64`、node `v26.12.1`、rustc `1.99.1 (58cf8f9c3 2026-10-13)`
- 注意: 本 evidence 自体は implementation HEAD の後に commit される evidence-only 差分である。oracle row が記録する `head_sha` は implementation HEAD を指し、evidence commit 後の最終 PR HEAD とは 1 commit ずれる。最終 PR HEAD/tree は PR 本文へ記録する。

## machine-readable artifacts

| artifact | SHA-256 |
| --- | --- |
| `rows.jsonl` | `ea4780cc0e89b296e4918def09fa23325dbabb5c29d0a2d8a3fc54cf25298217` |
| `matrix.json` | `a66fd88c2acb10a7cd70a8ddc9f3b3bfd8fcd11b24a717875326aae70b87a310` |
| `manifest.json` | `ff15f3fa8c662cc2939c145f145a8934937de217912e23a0ebd9c911e9217e96` |

artifact identity は各行の `fixture_cdylib_sha256`、`runner_sha256`、`adapter_revision` に入っている。VST3 fixture `c94528fbcfc9be0ec955cd83d2c041e8382664718f11a98f32e6a6619b20251d` / runner `2c0107cdd67eda388294f50133b7302f130b9570569e129f5e3797692a18adf9`、CLAP fixture `85f0cc7d44db61675d2f12f5014aaad69a0249490c3c610f4440cad38d7f2e2b` / runner `1554617b150e8f29491bc012e7fa8d98afb4ca1f5c19c54707981a44505830c2`。

## oracle matrix verdict

positive control を含む 14/14 rows が Pass。全 row で click match、observed split proof、measurement fallback/drop/result failure/outcome loss/report overflow/endpoint error zero、detach receipt Success を確認した。

### VST3

| case | verdict | expected output/observed click | physical split proof | counters | row / SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `W128/B100` | Pass | `356` / `356` | Observed split `100+28` | 0/no-loss | `rows/vst3-W128-B100.json` / `837b61c9b16459eeb5a13cab242c91052e053cd3504211bafffe5b0c6ffdfc99` |
| `W128/B1` | Pass | `257` / `257` | Observed split `1+127` | 0/no-loss | `rows/vst3-W128-B1.json` / `6171454e624edb7a456454e4b05def75389ba97e25e95e2b65a17024fb2c2ebe` |
| `W128/B127` | Pass | `383` / `383` | Observed split `127+1` | 0/no-loss | `rows/vst3-W128-B127.json` / `d60f2710323369de995966df773ff2fff57dc8e36eee52a6c94729526ac84307` |
| `W100/B1` | Pass | `201` / `201` | Observed split `1+99` | 0/no-loss | `rows/vst3-W100-B1.json` / `f349f20b1cb339ff1ae512c44a240bf830cee9126574ab58e844fff8bf0231ea` |
| `W100/B99` | Pass | `299` / `299` | Observed split `99+1` | 0/no-loss | `rows/vst3-W100-B99.json` / `0d055c1ac4d4b09b26ab62cf85c9e630be372d7147e1747774b407414cd52ea2` |
| `W256/B1` | Pass | `513` / `513` | Observed split `1+255` | 0/no-loss | `rows/vst3-W256-B1.json` / `54b8d1502224d5e95fd422e5e336f597fef4ecea7f42bb31b3827f7f24ee5fa6` |
| `W256/B255` | Pass | `767` / `767` | Observed split `255+1` | 0/no-loss | `rows/vst3-W256-B255.json` / `124416fd8f4d3574374431c93bb4f66d564e763f7b4c3b7e0b7486fe1817ea71` |

### CLAP

| case | verdict | expected output/observed click | physical split proof | counters | row / SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `W128/B100` | Pass | `356` / `356` | Observed split `100+28` | 0/no-loss | `rows/clap-W128-B100.json` / `5a45c794935a9671187075fcb65e16caca9e6f029f3ddf9a79f179efe1c537f2` |
| `W128/B1` | Pass | `257` / `257` | Observed split `1+127` | 0/no-loss | `rows/clap-W128-B1.json` / `3d43cfb670ac83083a28819a7c84edf71a65ba375a6271155660ca26270cc91d` |
| `W128/B127` | Pass | `383` / `383` | Observed split `127+1` | 0/no-loss | `rows/clap-W128-B127.json` / `f652cbddb086bae7d84ff202a5d351f97001231337973fc0306b466ac91f22d6` |
| `W100/B1` | Pass | `201` / `201` | Observed split `1+99` | 0/no-loss | `rows/clap-W100-B1.json` / `b86f43253eebd76615ff33f7ac3861e90572e7074809fcd6158d27426d86e309` |
| `W100/B99` | Pass | `299` / `299` | Observed split `99+1` | 0/no-loss | `rows/clap-W100-B99.json` / `fc467b744daebe3fd1e90ea44d5effafcfc29c7def9d3ea21f3f8f7dcdbe89de` |
| `W256/B1` | Pass | `513` / `513` | Observed split `1+255` | 0/no-loss | `rows/clap-W256-B1.json` / `17d2b84557b3214b5bcc3a9942931c4e4f03e52fc4c7e12297e6dd62c0c5c15a` |
| `W256/B255` | Pass | `767` / `767` | Observed split `255+1` | 0/no-loss | `rows/clap-W256-B255.json` / `6c4f6089d5b3ba4db33bef6578524457e601d380c77e4faddf427fe1a68769f2` |

## canonical lane results

| lane | exit | result | raw log | log SHA-256 |
| --- | ---: | --- | --- | --- |
| `mise run fmt-check` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/fmt-check.txt` | `845243e7854e1e87a9378bb045f51e15771386351a3e96f3422a7fbfcf41e109` |
| `mise run check-l1-real-plugin` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/check-l1-real-plugin.txt` | `0c9b8d3bf39b08a5e5fe946717a661b33056afefde166c0a0549040deb7224b4` |
| `mise run lint-l1-real-plugin` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/lint-l1-real-plugin.txt` | `1996683ab8c136ad065e17d50d36505aaf77042ce396f4f55d6d12211f323240` |
| `mise run test-l1-real-plugin` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-l1-real-plugin.txt` | `d1986957cd0ec785c603c16a02cd8f1cc039b38df30506236becea4380c81a18` |
| `mise run check ruviform-plugin-host` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/check-ruviform-plugin-host.txt` | `41134a035a33ca826e6ec2c58bb31e0dafb665933f2923c325e87952ff82262c` |
| `mise run lint ruviform-plugin-host` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/lint-ruviform-plugin-host.txt` | `870f140deeb07492fab3a2416166f4834a2ce8cf57287bc323ed0425491946fb` |
| `mise run test ruviform-plugin-host` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-ruviform-plugin-host-retry-final.txt` | `c918e6ef4965c0fa2996e10d3c025f332a90408e2efc707a07095c19653ab5ed` |
| `mise run check ruviform-audio-plugin-bridge` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/check-ruviform-audio-plugin-bridge.txt` | `bac0353d171aece36fae92ff4b4c83e2251f702f5730fed1eed8ddc6ecaf6202` |
| `mise run lint ruviform-audio-plugin-bridge` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/lint-ruviform-audio-plugin-bridge.txt` | `8f7012df41a949efe271ab8504e0e363ab871f5300ccfc35e3278742e194c1f0` |
| `mise run test ruviform-audio-plugin-bridge` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-ruviform-audio-plugin-bridge-retry-final.txt` | `ec34ca7f504d74b80c42bf12718406479bdf3e80a8cebb454793f813fb1816b8` |
| `mise run test-rt` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-rt.txt` | `51d6e998b047ba0959e2c6a904efed19bdb0978ffc8c44fd5234abcd1a94f46e` |
| `mise run test-ci-daily` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-ci-daily.txt` | `65244dcca2083e4546214bd75e74e6b8cb175e3a0674c34fa5d50cffe3b8b190` |
| `mise run test-ci-tracker` | 0 | Pass | `evidence/rf1206/real-abi-oracle/2026-12-07/raw/test-ci-tracker.txt` | `919ffe7a3308917220611ed07b2f721fa23ade3cc2cb742fc7507c36410cc45d` |

`test-ruviform-plugin-host` の初回実行では `ruviform-plugin-l1-runner` helper binary が未 build で 5 件が fixture setup で失敗した（product logic 未到達、InfrastructureFailure）。初回 raw log を `raw/test-ruviform-plugin-host-initial-infrastructure-failure.txt` に残し、`mise run build ruviform-plugin-export --bin ruviform-plugin-l1-runner`（fixture preparation evidence: `raw/setup-l1-reference-runner-mise.txt`、exit 0）で precondition を整えた後、同じ canonical command を再実行して exit 0 を確認した（final log: `raw/test-ruviform-plugin-host-retry-final.txt`）。この build は検証 verdict ではなく canonical mise 経路による fixture preparation である。開発中に先立って実行した direct cargo build の log も `raw/setup-l1-reference-runner.txt` として残しているが、これは補助証跡であり canonical verdict には使っていない。

`test-ruviform-audio-plugin-bridge` の final implementation HEAD 初回実行では、production 変更を含まない既存 test `production_attach_exposes_l1_detach_token_and_node_drop_completes_it` が `SpawnFailed` / cause `Transport` で fixture child を起動できず exit 101 だった。初回 raw log を `raw/test-ruviform-audio-plugin-bridge-initial-spawnfailure.txt` に残し、同じ canonical command の retry は exit 0 だった（final log: `raw/test-ruviform-audio-plugin-bridge-retry-final.txt`）。症状は child process spawn/transport の一時失敗であり、oracle failure や bridge production defect とは判断しなかったが、flaky 候補として残件に記録する。

`lint-l1-real-plugin` は開発中の初回実行で `format_push_string` 等により exit 101 だった。初回 raw log を `raw/lint-l1-real-plugin-initial-failure.txt` として残し、lint 修正後の final implementation HEAD 実行は exit 0 である。row schema に outcome/report overflow の before/after/while-draining evidence を追加するため、schema 追加前の `test-rt` 実行を中断した。さらに adapter revision を production `ADAPTER_REVISION` へそろえる修正でも再実行が必要になり、その partial log も残した。中断時点の log は `raw/test-rt-aborted-pre-schema-amend.txt` と `raw/test-rt-aborted-pre-adapter-revision-amend.txt` にあり、final implementation HEAD で全 lane を再実行した。oracle failure や production defect fix はなかった。

## 判定と残件

- production real ABI tiny-edge oracle: Pass（VST3 7/7、CLAP 7/7）。direct cargo 実行は開発中の補助証拠であり、canonical verdict は `mise run test-l1-real-plugin` の final implementation HEAD 実行である。
- production invariant defect fix: NotApplicable。oracle failure がなかったため production file は変更していない。
- deterministic negative/RT hardening: NotRun（impl-s5b）。
- formal/model verification: NotRun。
- offline render positive oracle: NotRun。
- RuntimeVerified attestation actual issuance / capability `Verified`: NotRun。impl-s5 Pass を昇格しない。
- consumer migration、GUI-L2、3OS manual、commercial plugin matrix: NotRun/NotApplicable。
- ledger verdict と raw log/`.exit` の一致: Pass。本ファイル生成時に全 lane の `.exit` を機械的に読み、0 以外があれば生成を失敗させた。raw `test-l1-real-plugin.txt` から 14 rows を機械抽出し、pass/click/split/counter zero を検査した。
