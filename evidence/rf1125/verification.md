# rf1125 検証記録

検証場所: Windows ローカル worktree `rf1125-l1real-noteoff`。canonical 入口は mise。direct cargo は補助証拠として区別する。merge 後 main SHA に対する CI は統合検証であり、この記録はローカル検証の証拠である。

## 修正前

| 実行 | 結果 | 記録 |
| --- | --- | --- |
| `mise run test-l1-real-plugin` 1 回 | Pass（間欠失敗の反証にはならない） | `prefix-canonical-run1.txt` |
| direct cargo `l1_real_test_plugin_e2e` 両 crate 10 反復 | 10/10 Pass（補助証拠） | `prefix-aux-repeat10.txt` |
| direct test binary 並行 40 反復 | 対象 test は未再現。iteration 7 CLAP で別 test `real_test_plugin_l1_instrument_note_lifecycle` が `barely delivered — 3 blocks` に失敗し、負荷下の delivery 欠損を観測（補助証拠） | `prefix-aux-concurrent-loop40-summary.txt`, `prefix-concurrent-iter7-clap-note-lifecycle.txt` |
| Full CI run `46862783111` / job `143396158272` | 対象 test が `left=1047010144`, `right=3212836864` で失敗 | `ci-failure-excerpt.txt` |

## 修正後

まず対象 test だけを direct cargo で両 crate 1 回ずつ実行した。これは canonical ではなく補助証拠である。

```text
mise exec -- cargo test -p ruviform-plugin-test-vst3 -p ruviform-plugin-test-clap --features l1-runner --test l1_real_test_plugin_e2e -- --ignored attach_integration::attach_midi_note_off_releases_to_silence --exact
```

結果: exit code 0。CLAP/VST3 それぞれ `1 passed; 0 failed`。

canonical 検証は最新 `origin/main` `57b9f7ac178aa3df4ca26fb952ee83a34c6b8b36` を取り込んだ worktreeで `postfix-canonical-verification.txt` に連続実行した。全て exit code 0。

| canonical command | 結果 |
| --- | --- |
| `mise run fmt-check` | Pass |
| `mise run check ruviform-plugin-test-clap` | Pass |
| `mise run lint ruviform-plugin-test-clap` | Pass |
| `mise run test ruviform-plugin-test-clap` | Pass（unit/integration 含む既存 suite） |
| `mise run check ruviform-plugin-test-vst3` | Pass |
| `mise run lint ruviform-plugin-test-vst3` | Pass |
| `mise run test ruviform-plugin-test-vst3` | Pass（unit/integration 含む既存 suite） |
| `mise run test-l1-real-plugin` post-fix run 1 | Pass（CLAP/VST3 ignored E2E 各 `14 passed; 0 failed`、関連 dynamic/stateful/offline/fault suites も pass） |
| `mise run test-l1-real-plugin` post-fix run 2 | Pass（同上。連続 2 回目） |

## 未実施 / 統合検証

- Full CI または対象 branch CI の `l1-real-verify (windows-latest)` は、PR 作成後の CI/merge 後 main SHA で確認する統合検証であり、このローカル記録作成時点では NotRun。
- 今回の変更は `ruviform-plugin-test-clap` / `ruviform-plugin-test-vst3` の test oracle に限定され、production plugin/host path には及ばない。
