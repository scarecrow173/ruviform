# RF#1795 production tail/soak 測定前固定: 反復・全順序・長時間 soak

作成日: 2026-12-19
状態: **測定前に固定**。この文書の run 構成、閾値、分類規則は観測結果を見て緩和しない。観測できなかった項目は Pass に読み替えず NotRun / Unsupported とする。

## 1. 目的と非目的

目的は Issue #1795 の vst3 reverse series で観測された callback p99 tail 超過について、prod-dock 固有の structural 問題を新たに立証することではなく、次を定量することである。

1. reverse series での tail 超過の再現率と、floating baseline 共通か prod-l1-direct 固有かの分離
2. production 3 arm の全順序による順序効果の大きさ
3. oracle が成立している production `prod-l1-direct` arm の長時間安定性
4. floating baseline が close+1 秒で残す handle 増分がその後解消するか、host/child のどちらに残るかの帰属

RT 実処理・production コード・既存の RF#1735 閾値は変更しない。ここで追加するのは測定 harness、observer、独立 auditor と evidence だけである。

## 2. 共通測定条件

| 項目 | 固定条件 |
| --- | --- |
| OS/架构 | Windows x64 interactive desktop、release build |
| ABI | VST3 のみ。Issue の対象観測が vst3 reverse であり、CLAP へ結果を転用しない |
| fixture/runner | RF#1735 production suite と同じく、3 arm とも同一 fixture artifact・同一 production generic artifact runner・同一 orchestrator executable・同一 plugin instance |
| workload | canonical workload `keys` byte-exact。SHA-256 `9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455` |
| 入力 | host-wire `SendGuiKey` down+up pair。物理入力・SendInput は使わない |
| 短時間 arm | 1 arm 60 秒。閾値は RF#1735 production pre-measurement の値を緩和せず適用する |
| close 後観測 | production run では editor close 後 11 秒まで観測窓を延長する。close+1 秒の従来判定は変えず、+2〜+11 秒は帰属用の追加観測とする |
| observer | 独立 observer process が host+child process group の CPU・handle・private bytes・working set・HWND 数と、利用できる場合は PDH GPU host-scope を読む。post-close は +1 秒以降も 1 Hz で記録する |
| 証拠 | `evidence/rf1795/...` の新規 directory のみ。既存 evidence を上書きしない |

## 3. 反復 series と tail 再現率

### 3.1 run 構成

production suite の reverse order `prod-l1-direct → floating → closed` を、matrix 内の 1 回を含めて合計 6 回実行する。tail 超過の有無は run ごとに独立 auditor が raw rows から再構成する。runner や artifact の verdict 欄は使わない。

reverse run のうち audio positive/negative control が成立し、closed/floating/prod-l1-direct の callback p99 がそろったものだけを分母に入れる。control 不成立・observer gap・audio 欠損の run は NotRun として数え、成功扱いにも失敗扱いにもしない。

### 3.2 tail 超過の固定定義

run 内で次を計算する。単位は QPC tick、ratio は floating point の表示用であり、判定は整数の 10/11 倍比較で行う。

- `prod_tail_excess`: `prod-l1-direct.callback_p99 > closed.callback_p99 × 1.10`
- `floating_tail_excess`: `floating.callback_p99 > closed.callback_p99 × 1.10`

run は次のどれか 1 つに分類する。

| 分類 | 条件 |
| --- | --- |
| `prod-specific-excess` | prod のみ超過 |
| `baseline-common-excess` | prod と floating の両方が超過 |
| `floating-only-excess` | floating のみ超過 |
| `no-tail-excess` | どちらも超過しない |

再現率はそれぞれ `件数 / 有効 reverse run 数` として報告する。母集団の統計的有意性は主張しない。mean/p50/p99 の raw delta も併記し、mean がノイズ級でも tail だけが残るかを分離する。

## 4. 全順序 series と順序効果

### 4.1 固定順序

production 3 arm の 3! = 6 順序を 1 回ずつ実行する。順序名と arm sequence は次の通り。

| order | sequence |
| --- | --- |
| `forward` | `closed → floating → prod-l1-direct` |
| `reverse` | `prod-l1-direct → floating → closed` |
| `closed-prod-floating` | `closed → prod-l1-direct → floating` |
| `floating-closed-prod` | `floating → closed → prod-l1-direct` |
| `floating-prod-closed` | `floating → prod-l1-direct → closed` |
| `prod-closed-floating` | `prod-l1-direct → closed → floating` |

run の実行日程は時間 drift と reverse 反復を分離するため、次の 11 run に固定する。`R0` は全順序 matrix に入る reverse、`R1`〜`R5` は再現率専用の reverse 反復である。

1. `reverse`（matrix、R0）
2. `forward`（matrix）
3. `reverse`（R1）
4. `closed-prod-floating`（matrix）
5. `reverse`（R2）
6. `floating-closed-prod`（matrix）
7. `reverse`（R3）
8. `floating-prod-closed`（matrix）
9. `reverse`（R4）
10. `prod-closed-floating`（matrix）
11. `reverse`（R5）

追加 reverse 反復は全順序 matrix の位置別集計には入れない。matrix では各 arm が各 sequence position にちょうど 2 回ずつ現れる。

### 4.2 定量項目

独立 matrix reducer は run ごとに `prod-l1-direct - closed` と `prod-l1-direct - floating` の callback mean/p50/p99 raw delta を出す。さらに arm × sequence position ごとに mean/p50/p99 を集め、次を報告する。

- 各 position の値、平均、最小、最大、観測数
- `positional_spread = max(position mean) - min(position mean)` を arm × metric ごとに報告
- sequence position 1, 2, 3 の分布だけを比較し、run 実行順やマシン drift の因果証明とは呼ばない

観測数が小さいため有意性検定や因果推定は行わない。NotRun の run は該当 position の分母から外し、欠損を 0 で埋めない。

## 5. production soak

### 5.1 構成

- 対象: VST3 production `prod-l1-direct` 1 arm
- 長さ: 1800 秒 × 8 segment = 14,400 秒（4 時間）
- editor は 8 segment を通して開いたままにする。音声 capture と host-wire input は segment ごとに独立に開始・完了し、各 segment の raw audio/activity rows をその場で flush する
- segment 境界で pinned 60 秒 workload の key cadence を最初から繰り返す。音声 endpoint と plugin instance は再利用し、attach sequence が変わらないことを evidence に残す
- soak では machine-wide ETW を 4 時間回さない。device xrun / physical output は soak lane では NotRun とし、0 に読み替えない。短時間 production series では従来通り bounded ETW と positive/negative control を実行する
- soak は可能な限り単独時間帯に実行する。並行 worker やユーザー操作の気配があった場合は evidence summary に記録し、推定で補正しない

### 5.2 安定性閾値

segment ごとに独立に reconstruct した callback distribution を使う。`early` は segment 0〜3 の中央値、`late` は segment 4〜7 の中央値とする。偶数個の中央値は中央 2 値の平均とする。complete な 8 segment がそろわない場合、長時間安定性の verdict は Pass/Fail にせず NotRun とし、完了した segment の raw evidence だけを残す。

| 指標 | 固定閾値 |
| --- | --- |
| callback mean drift | `late <= early × 1.05` |
| callback p50 drift | `late <= early × 1.05` |
| callback p99 drift | `late <= early × 1.10` |
| deadline miss 総数 | segment 4〜7 の合計 <= segment 0〜3 の合計 |
| Missing 総数 | segment 4〜7 の合計 <= segment 0〜3 の合計 |
| SubmitDropped 総数 | segment 4〜7 の合計 <= segment 0〜3 の合計 |

resource stability は observer の steady rows から segment ごとの central value を取り、segment 0 と segment 7 を比較する。

| 指標 | 固定閾値 |
| --- | --- |
| private bytes growth | `segment7 median - segment0 median <= +64 MiB` かつ `<= +5%` |
| handle growth | `segment7 median - segment0 median <= +5%` |
| HWND growth | `segment7 median - segment0 median <= 0` |

close 時退役は従来閾値を変えない。before-open と post-close+1 秒で private bytes ±32 MiB、handles ±5%、HWND 増分 0。soak では 1 回の open/close だけを対象とし、長時間保持後の退役として記録する。

これらは leak/性能合格の証明ではなく、事前固定した長時間安定性 screen である。遅い方向だけを Fail とし、速い方向への変動は Fail にしない。

### 5.3 visual oracle

soak の各 segment で host-wire input→desktop token correlation を独立 observer から再構成する。各 segment の全 scheduled input が対応し、p95 <= 100 ms なら visual lane Pass。desktop duplication、DPI、occlusion、token attribution が成立しない segment は NotRun とし、欠損 input を推定で補わない。8 segment そろわない場合の visual lane 総合 verdict は NotRun とする。

## 6. floating handle 保持の帰属

短時間 production series の floating arm について、before-open、post-close+1 秒、+2〜+11 秒の observer rows を使う。

- close+1 秒の既存判定は RF#1735 と同じく handles ±5%
- +1 秒時点で正の handle delta がある場合、+2〜+11 秒のどこで handle delta が before-open 比 ±4 以内に戻るかを記録する。戻らなければ `unresolved-within-11s` とする。±4 は退役判定ではなく、+20〜+24 の保持傾向を追うための記録用 noise band であり、close+1 秒の従来 ±5% 判定を置き換えない
- host process と child artifact-runner process の per-process handle delta を併記し、+1 秒時点で増分の大きい側を process-level owner 候補として記録する
- handle の kernel object type までは observer が attribution できない。type-level attribution は Unsupported とし、process-level attribution をそれ以上の意味に使わない

## 7. positive / negative control

- 短時間 production series では RF#1735 の audio positive control、visual positive control、device xrun positive control、auditor negative control を変更せず使う
- negative control は raw rows を変更せず auditor 内で複製を悪化させ、必ず Fail を検出する
- soak では machine-wide ETW と device xrun positive controlを実行しないため、device xrun positive/negative controlは NotRun とする。callback signal positive control（Observed が 0 より多く sample digest/chronology が一致）と input→visual positive controlは各 segmentで必要とする。stability auditor は raw rows を変更せず、in-memory copy の後半 callback distribution と Missing count を悪化させた synthetic negative control が必ず Fail になることを確認する

## 8. NotRun / Unsupported

- observer gap、sample 欠損、input receipt 欠損、process group attribution 不成立は推定で埋めず NotRun
- DPI 96 以外、rotated/clipped primary display、occlusion など desktop attribution 不成立は visual NotRun
- GPU detail、texture/lease lifetime、physical output、handle object type は観測できない限り Unsupported/NotRun とし、0 や Pass にしない
- 途中失敗した soak は 4 時間安定性を NotRun とするが、flush 済みの segment rows を消さない
