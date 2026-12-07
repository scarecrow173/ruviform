# rf#1217 dynamic transport oracle verification ledger

この ledger は `rf1217-s1-dynamic-transport-oracle` の canonical lane evidenceである。正本は machine-readable row、raw lane log、`.exit` であり、この表はそれらから機械的に生成した。失敗・再試行を削除していない。

## Fixed-point / SHA chain

- base SHA: `073c0624bd9f957b9c26e7fb5e74b27a06cdd99c`
- measurement head SHA: `656de01305d1c9b32fc3e1a3ed6f3e447ff13ee8`
- measurement head tree SHA: `099835f2da3dcd46977b9e882a7d403d5eed680d`
- OS/Arch: Windows_NT x86_64（lane `.meta` が正本）
- lane は measurement head `656de013` で実行した。その後の docs/evidence commit は measurement surface（`crates/**`、`mise.toml`、`Cargo.lock`）を変更しない。最終 HEAD までの `git diff --name-only 656de01305d1c9b32fc3e1a3ed6f3e447ff13ee8..HEAD -- crates/ mise.toml Cargo.lock` の出力は PR 本文に記録する。diff が空でない場合は影響 lane再実行が必要である。

## Artifact manifest

| ABI | fixture SHA-256 | runner SHA-256 | adapter revision |
| --- | --- | --- | --- |
| clap | `bfd763781b35222c61b3d51cf319ddbdb327aa7cf2bc1a41c05a23465c8c1c40` | `713ceb343d10e50169d17d50de559701ec2cd1fe46b393cccf9e9f0119698759` | `0.1.0` |
| vst3 | `77e06d8b1c038171f4e48ee6812f77374c05b1ac436876ea1020e4ed41bb6377` | `d63c94d3ad2ab938e660477feb375782b820bea3d089aac84bd00c9883407b2a` | `0.1.0` |

## Dynamic oracle matrix

| ABI | case | verdict | receipt exact | split exact | click expected/observed | counters/loss | sensitivity |
| --- | --- | --- | --- | --- | --- | --- | --- |
| clap | `W128/B100` | **pass** | true | true | `612`/`612` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W128/B1` | **pass** | true | true | `513`/`513` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W128/B127` | **pass** | true | true | `639`/`639` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W100/B1` | **pass** | true | true | `401`/`401` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W100/B99` | **pass** | true | true | `499`/`499` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W256/B1` | **pass** | true | true | `1025`/`1025` | zero=true | pass (+1 fail/-1 fail) |
| clap | `W256/B255` | **pass** | true | true | `1279`/`1279` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W128/B100` | **pass** | true | true | `612`/`612` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W128/B1` | **pass** | true | true | `513`/`513` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W128/B127` | **pass** | true | true | `639`/`639` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W100/B1` | **pass** | true | true | `401`/`401` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W100/B99` | **pass** | true | true | `499`/`499` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W256/B1` | **pass** | true | true | `1025`/`1025` | zero=true | pass (+1 fail/-1 fail) |
| vst3 | `W256/B255` | **pass** | true | true | `1279`/`1279` | zero=true | pass (+1 fail/-1 fail) |

ABI verdict: `clap=upstream_not_reproduced`, `vst3=upstream_not_reproduced`。overall verdict は `upstream_not_reproduced`。これは upstream invariant がこの oracle 観測範囲で保たれたことを示し、consumer 側欠陥の確定ではない。

upstream で証明された invariant は、same-frame FIFO `Stop→Seek→Play` receipt exactness、measurement callback の exact `B`/`W-B` physical split、measurement区間の Observed outcome、zero fallback/drop/result failure/outcome loss/report loss/endpoint error、independent click output frame一致である。残る consumer-side hypothesis は absolute-frame construction、musical position conversion、measurement alignment であり、`scarecrow173/synvelis#127` 側の evidence と照合する必要がある。

## Canonical lanes

| lane | command | verdict | exit | raw log SHA-256 | .exit SHA-256 |
| --- | --- | --- | --- | --- | --- |
| `fmt-check` | `mise run fmt-check` | **Pass** | 0 | `d9e30b38ec3f2bb2561f7d67fe2080be9bc7db4e4d6053fb11b0302d36847184` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `check-l1-real-plugin` | `mise run check-l1-real-plugin` | **Pass** | 0 | `56ebedb93a77fc00a6fc5814c659676c48f5b61b70c3ac9890b31eb95b7861d7` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `lint-l1-real-plugin` | `mise run lint-l1-real-plugin` | **Pass** | 0 | `e3abd91c4f879b3e5ef8938f8f6ecf1df843379cdd4244c035b6e8954f91b6d9` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test-l1-real-plugin` | `mise run test-l1-real-plugin` | **Pass** | 0 | `ed1c80ea4f1ec989a5136afb47060b23d3f62a9cf419afaf80a34dce6d3a5fa5` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `check ruviform-plugin-test-vst3` | `mise run check ruviform-plugin-test-vst3` | **Pass** | 0 | `b18b1e98bd6a66f0066163470fa85f9fe2f5af288f235283acb6550c0722bcee` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `lint ruviform-plugin-test-vst3` | `mise run lint ruviform-plugin-test-vst3` | **Pass** | 0 | `45e2b4f6521f2b4e947fd70d7ab6fdca92c3e97e8ac74de1bad15ce0f7820a1c` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test ruviform-plugin-test-vst3` | `mise run test ruviform-plugin-test-vst3` | **Pass** | 0 | `78806f23b9730b3e8fa463190c9e481def49d3435dfcd24e2ee8ca2da6f80358` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `check ruviform-plugin-test-clap` | `mise run check ruviform-plugin-test-clap` | **Pass** | 0 | `51ac6e5ac29eb7e368710147507aea3afec632559a3b01c0b8c755b0ef85d77d` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `lint ruviform-plugin-test-clap` | `mise run lint ruviform-plugin-test-clap` | **Pass** | 0 | `a7611dc7ba32c0209082c923a14f6329a6ef99a8c028f6386f218727fc366c20` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test ruviform-plugin-test-clap` | `mise run test ruviform-plugin-test-clap` | **Pass** | 0 | `b166b71cf3e7fc4b34528bd6eea462949781f7f277bb00eee859c43f228f41aa` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `check ruviform-audio-plugin-bridge` | `mise run check ruviform-audio-plugin-bridge` | **Pass** | 0 | `84ee99b162b7f5babb70f08d7c3d25edda11c5193f012760a65e77195eacf6f1` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `lint ruviform-audio-plugin-bridge` | `mise run lint ruviform-audio-plugin-bridge` | **Pass** | 0 | `255a52714ffb0d4f2bde4217eacfcbc9f012e0377327cee3407573ca165b8e36` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test ruviform-audio-plugin-bridge` | `mise run test ruviform-audio-plugin-bridge` | **Pass** | 0 | `db2314bcb3b2174aac52cdf6108e263b00439cff29df0145da35407012630ffa` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `check ruviform-plugin-host` | `mise run check ruviform-plugin-host` | **Pass** | 0 | `d97255f28ff15d192abf0a249624279667c39d58e24ceb8171f719d5829c8ca4` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `lint ruviform-plugin-host` | `mise run lint ruviform-plugin-host` | **Pass** | 0 | `1315f2ec59a1c5715c292ae9994b4e0b29d99162b63fbb4dba21ed223785ae91` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test ruviform-plugin-host` | `mise run test ruviform-plugin-host` | **Pass** | 0 | `c93df7d0d3f020ddd1ecc269f9be9d28855ebd1f53b79daf3866f5d76c730631` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test-rt` | `mise run test-rt` | **Pass** | 0 | `c520b53e84e015a59d5de84f978ba711bf918aba7219ab8e623c11e2b747d734` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test-ci-daily` | `mise run test-ci-daily` | **Pass** | 0 | `fd98458e7101ef94302e6dda6b748e1ca027c8c081ad8f314f15a9db4266de7d` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |
| `test-ci-tracker` | `mise run test-ci-tracker` | **Pass** | 0 | `fa59b0c6d9f736f8ffdfd6a031cb55c0e03e2aab61991498c7442aaeaa4cdcd0` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |

### ruviform-plugin-host の初回失敗と再試行

| attempt | exit | 分類 | raw log SHA-256 | 理由 |
| --- | --- | --- | --- | --- |
| initial | 101 | InfrastructureFailure | `69f4137c47d6f6374015f83bf549b6a25d9cabd3a64fb810ce08dba4975bd38c` | `ruviform-plugin-l1-runner` artifact 不在。product failure ではなく artifact provisioning failure。 |
| retry | 101 | InfrastructureFailure | `273f5106613dadc72716236ada36235f57262f6fa4b04700b296d3e5bfaa8765` | runner を補助 build した後、test が明示する pre-`Live` timeout environment failure に到達。 |
| final | 0 | Pass | `c93df7d0d3f020ddd1ecc269f9be9d28855ebd1f53b79daf3866f5d76c730631` | 同一 canonical command を再実行し Pass。初回/retry raw log は上書きしていない。 |

`provision-plugin-l1-runner.txt` / `.exit` は `cargo build -p ruviform-plugin-export --bin ruviform-plugin-l1-runner` の補助 provisioning evidence であり、canonical lane と混同しない。

## Machine-readable evidence files

| file | SHA-256 |
| --- | --- |
| `rows-clap.jsonl` | `2bfd7893b11cb8e47ae1ca6845257e308f1400321056318c54a4bb1e39247794` |
| `rows-vst3.jsonl` | `d6e5d7eb6d9892b45387b4eac3c5714dd1b14069a488e80d0c6efb73ebc32e08` |
| `summaries.jsonl` | `393b6611393c85b7569fed48c07f850c4ce227a064345ee7e76d0918b227a340` |
| `artifact-manifest.json` | `339a45bbce94a8c49051f7abf7fffc022d99c34d44768bc801b90eabd63f17d1` |
| `lane-runner.txt` | `37c439e687d7bcea7716624c27f292adb85ed8410f19a6bfcf8ccc8bca906962` |
| `lanes/test-l1-real-plugin.txt` | `ed1c80ea4f1ec989a5136afb47060b23d3f62a9cf419afaf80a34dce6d3a5fa5` |
| `lanes/test-l1-real-plugin.exit` | `9a271f2a916b0b6ee6cecb2426f0b3206ef074578be55d9bc94f6f3fe3ab86aa` |

## Pass laundering 防止メモ

- dynamic oracle test の exit status は matrix completeness/schema/positive-control sensitivity の gateであり、non-control product verdictそのものではない。product verdictは row/summaryに固定され、本 ledgerでは lane exitと分離している。
- mock/fake/headless/test-worker outputは positive evidenceに使っていない。観測は real cdylib、`l1-runner`、production bridge/node、production `ProcessOutcomeReport` 経路である。
- warmup `Substituted(LatencyWarmup)` は各 row 2件として記録し、measurement区間の Observed rowsと分離した。
- Runtime Verification complete、Formal Verification、offline render oracle、capability `Verified`、consumer migration readiness は本 sliceで実施していない。
