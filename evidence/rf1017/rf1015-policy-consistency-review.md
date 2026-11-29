# rf#1015 最終成果と POLICIES.md §6 の整合レビュー

## 目的と確認範囲

この証跡は、rf#1017 で `docs/specs/formal-verification.md` を現行 Verification Specification へ再構成するにあたり、close 済みの rf#1015 最終成果と現行 [POLICIES.md](../../POLICIES.md) §6 の整合を確認した範囲と判断を記録する。proof、Property Test、製品実装、mise lane は再実行していない。ここでの確認は文書移行の前提レビューであり、個別 proof を再検証するものではない。

確認した入力:

- `evidence/rf1015/property-ledger.md`（Property catalog、独立軸、soundness audit、mutation matrix、sync state）
- `evidence/rf1015/runs.jsonl` と `evidence/rf1015/verification-slice*.md`
- `evidence/rf1015/verification.md`（slice 1 の coverage 確認と 5 件の意思決定）
- `evidence/rf1015/verification-slice18-consumer-regression-closeout.md`（代表 important Property の closeout assessment）
- `POLICIES.md` §3、§5、§6（特に §6.1〜§6.6）
- GitHub 上の Issue / Actions 状態

## GitHub 状態の確認

rf#1017 作業中に次の読み取りを実行した。これらはローカル proof 再実行ではなく、close 済み状態と統合証跡の所在確認である。

| 確認 | 結果 |
| --- | --- |
| `gh issue view 1015 -R scarecrow173/ruviform --json state,closedAt,title,url` | state `CLOSED`、closedAt `2026-11-28T19:41:07Z` |
| `gh run view 46175125070` | workflow `consumer-verify`、head SHA `e3f650167712da00d2849a09479c2a950a127f8f`、status `completed`、conclusion `success`、createdAt `2026-11-28T18:18:21Z` |
| `gh run view 46179349081` | workflow `ci`、head SHA `d3565506eb0ff3bfbea7afefcc749497bda6e746`、status `completed`、conclusion `success`、createdAt `2026-11-28T19:05:43Z` |
| `git rev-parse origin/main` | `d3565506eb0ff3bfbea7afefcc749497bda6e746` |

rf#1015 の ledger slice 19 では、base SHA が `e3f650167712da00d2849a09479c2a950a127f8f`、検証対象 SHA / verified Sync Commit が `2617f2d4122d17789e867492abdd138b2b3f9958` と記録されている。merge commit / 現在 main の base は `d3565506eb0ff3bfbea7afefcc749497bda6e746` である。rf#1017 はこれらの SHA を変更しない。

## rf#1015 closeout の確認

`verification-slice18-consumer-regression-closeout.md` は、代表 important Property として `W-IPC-OP`、`W-FRM-READCLASS`、`ARC-IDX-LIMIT`、`ARC-PAYLOAD-LIMIT` を選び、次の判断を記録している。

- 代表 important Property の再設計 proof は、定義された decision-core 境界内で事前予算内に `Pass` へ到達した。
- parser shell、shell-core 接続、複数 entry composition、実 I/O、UTF-8 validation 本体、decompression、CRC、error priority、consumer 互換性までを bounded exhaustive に証明した意味ではない。
- `W-FRM-READCLASS` の `stream_len <= 32` は入力域分割であり、32 byte 超の window と実 transport は未証明領域に残る。
- `ARC-PAYLOAD-LIMIT` の 6 proof は union であり、TAR streaming composition 全体や archive composition 全体の証明ではない。

この判断は POLICIES.md §6.3 の「局所 proof と統合テストだけで上位契約を証明済みとしない」、§6.5 の独立軸管理と整合する。rf#1017 の仕様書でも同じ区別を維持した。

## POLICIES.md §6 との整合レビュー

| POLICIES.md §6 の要求 | rf#1015 最終成果の状態 | rf#1017 での反映 |
| --- | --- | --- |
| §6.1 Property First / Risk Driven / Assurance Driven | ledger §3 が Property group ごとに risk、必要保証、現行保証、保証差を保持する。harness inventory の機械的な写し直しではない | 新仕様書 §3 は ledger §3 を正本参照とし、Property 単位の索引を保持した |
| §6.2 検証粒度・境界 | ledger が入力/状態領域、依存、仮定、Bound、抽象化、除外、補完検証を group ごとに記録する。Harness 分割と Input Domain 分割を混同していない | 新仕様書 §4 で production pure decision core と shell/parser/transport/consumer 側の補完検証を分離した |
| §6.3 手法選定・契約分解 | pure decision core への分解、proptest/deterministic regression との併用、上位契約の未証明領域が明示されている。固定昇格路は採用していない | 新仕様書では共通原則を複製せず、手法選定は POLICIES.md §6 を正本参照とした |
| §6.4 健全性・検証可能性 | D-1/D-2 で structured `--no-unwinding-checks` と WAV `cfg(kani)` diagnostic substitution を撤廃し、旧結果を legacy-exception result として会計している。A-1〜A-3 の soundness audit が残る | 新仕様書 §4.1 と §5 で legacy exception を履歴と現行 Pass から分けた |
| §6.5 コスト・証跡・同期 | ledger §3/§6/§7 が verdict、requirement、sync、failure cause、予算、実測コスト、選択再実行、Sync Commit を独立に記録する。Timeout/OOM/exit 0/CI green を Proof Pass にしていない | 新仕様書 §5〜§8 で同じ独立軸と evidence 参照を維持した。再検証していない Sync Commit は更新していない |
| §6.6 管理場所・責務 | POLICIES.md を方法論正本、verify skill を対象固有手順、formal spec を Property/検証仕様、mise を実行入口、evidence を証跡とする責務が示されている | 新仕様書 §1/§6/§7/§8 と skill `## Formal` をこの責務に合わせた。操作手順は skill 側へ集約した |

## 判断と残る限界

- rf#1015 の最終成果は、現行 POLICIES.md §6 の方法論と矛盾しない形で Property 起点化、保証差の明示、legacy exception の会計、選択再実行、同期状態管理へ移行していると判断した。
- rf#1017 はこの判断を仕様書へ反映しただけであり、保証強度や製品契約を再決定していない。
- `consumer-verify` run `46175125070` と merge 後 main CI run `46179349081` の success は統合・互換の証拠であり、個別 proof の保証範囲を広げない。仕様書ではその区別を明記した。
- `docs/specs/README.md` の index は rf#1017 の lease 外であり未編集である。index 上の旧題名/status は統合時に Coordinator が整備する。
- 本レビューは rf#1015 の全 evidence を再計算したものではない。close 済み根拠、代表 important Property、consumer-verify run、merge 後 main CI run、merge/base SHA、ledger の独立軸と soundness audit を確認した範囲の文書整合レビューである。
