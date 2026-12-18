# RF#1733 分離測定: 測定前固定設計

状態: **測定前固定**。この文書の条件と判定規則は観測後に緩和しない。raw evidence に Pass/Fail を書かず、独立 auditor が再構成する。

## 1. canonical workload との関係

- workload は `tools/dock/rf1733-workload-keys.json` を byte-exact に使う。SHA-256 は `9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455`。
- key 種別・間隔・60 秒長・WASAPI geometry・closed 非入力・host-wire `SendGuiKey` 限定は canonical workload のまま変更しない。
- 分離用の追加 arm は workload を変えず、editor open 後・測定開始前に同じ host-wire `SetGuiSize` で editor surface だけを 320x240 logical px へそろえる。これは canonical comparison の arm ではなく、帰属分離用の対照条件である。
- canonical の audio/visual/resource 閾値は PR #1787 と同じく `b0-keys` を `closed`・`floating` と比較する規則を維持し、緩和しない。

## 2. arm 行列

| arm | topology | open 要求 | open 後の正規化 | 役割 |
| --- | --- | --- | --- | --- |
| `closed` | editor なし | なし | なし | canonical no-GUI baseline |
| `floating` | L1 floating | 400x300 | なし | canonical floating baseline |
| `floating-320x240` | L1 floating | 400x300 | `SetGuiSize(320,240)` | 固定サイズ floating 対照 |
| `b0-keys` | B0 direct docked | 400x300 | なし | canonical candidate |
| `b0-320x240` | B0 direct docked | 400x300 | `SetGuiSize(320,240)` | 固定サイズ B0 対照 |

320x240 は両 topology の自然サイズより小さく、既存 test-only resize lane が host-wire で成立を確認しているサイズである。自然サイズは観測値であり、ここでは事前に仮定しない。

固定サイズ arm は、desktop-duplication observer が記録した editor surface のうち 95% 以上が 320x240 でなければ NotRun とする。DPI/scale を推定で補正しない。正規化自体の API 失敗、editor rect 不成立、input receipt 欠損も推定で埋めない。

## 3. arm 順

1 series は同一 ABI・同一 fixture/runner/orchestrator artifact・同一 plugin instance で次の 5 arm を実行する。

- forward: `closed → floating → floating-320x240 → b0-keys → b0-320x240`
- reverse: 上の厳密な逆順 `b0-320x240 → b0-keys → floating-320x240 → floating → closed`

VST3 と CLAP それぞれ forward/reverse を独立に実行する。途中失敗した run は欠損を補わず NotRun とし、別 series の値を転用しない。reverse で `closed` が最後になるのは意図的であり、温存状態・close 後 carry-over を順序効果として観測するためである。

## 4. 分離の読み方

 auditor は raw audio rows から次の差分を run ごとに再構成する。主要統計は callback duration mean、副次統計は p50/p99 と deadline miss/Missing/SubmitDropped とする。

- canonical paired delta: `b0-keys - floating`
- topology-at-fixed-size: `b0-320x240 - floating-320x240`
- B0 size effect: `b0-keys - b0-320x240`
- floating size effect: `floating - floating-320x240`

判定語は性能合格ではなく帰属の記録である。

- `topology-independent-positive`: 同じ ABI で forward/reverse の両方で topology-at-fixed-size mean delta が +5 QPC ticks を超える。
- `surface-collapse`: topology-at-fixed-size mean delta の絶対値が 5 QPC ticks 以下、または canonical paired mean delta の 25% 以下。
- `order-dependent`: 同じ ABI で forward/reverse の mean delta の符号が異なる、または小さい側の絶対値が 5 ticks 以下で大きい側がその 2 倍を超える。
- 上記が衝突する、片方の series が NotRun、または positive control が不成立なら `inconclusive`。結果を Pass と呼ばない。

この規則は 1 回ずつの series に対する記録規則であり、母集団の統計的有意性を主張しない。再現性は複数 series の値を並べて示す。

## 5. 既存 oracle の維持

- audio positive control、visual positive control、audio negative control は PR #1787 と同じく必須。
- negative control は auditor 内で raw rows を変更せず複製し、candidate callback p99・deadline miss・Missing/SubmitDropped を悪化させて必ず Fail を検出する。
- canonical `b0-keys` の callback p99、deadline miss、Missing/SubmitDropped、CPU/memory/retirement の閾値は緩和しない。
- 追加 arm は同じ raw-row validation と visual latency 観測を受けるが、canonical candidate 閾値の適用対象にはしない。

## 6. GPU / texture oracle

### 6.1 PDH process counters

observer は host+child process group の PDH GPU rows を raw key つきで保存する。row 不在を 0 に読み替えない。utilization/memory の差分は、host process row が両条件で存在するときだけ **host-scope** の観測として計算する。child row 不在は `unobserved-child`、DWM や他 process の GPU work は対象外として明示する。shared GPU memory は重複計上を分離できないため差分閾値に使わない。dedicated bytes だけを host-scope の補助観測に使う。

この host-scope oracle は editor surface 全体の GPU attribution ではない。したがって host row が観測できても、child/DWM 側を性能合格の根拠にしない。

### 6.2 Direct3D11 object lifetime

測定中に `Microsoft-Windows-Direct3D11` provider、keyword `Resources` (`0x4`) を QPC timestamp (`-ct perf`) で short-lived ETW session に記録する。session 名は run 一意、出力はその run の evidence 内だけ、終了時に session を停止・削除する。

oracle が成立したと呼ぶには次をすべて満たす。

1. tracerpt が event loss 0 の XML を出力する。
2. `Texture2DStart`/`Texture2DStop` 相当の event が process ID、`pID3D11Resource`、width、height、QPC 相当 timestamp を持つ。
3. host/child PID で filter した event について、object identity 単位の Start/Stop 対応を再構成できる。
4. 320x240 対照 arm で 320x240 texture の Start が open 後に現れ、close 後 1 秒以内に同じ object identity の Stop へ対応づく positive control が成立する。

いずれか欠ければ texture retirement は `Unsupported` または `NotRun` であり、0・Pass・退役成功に読み替えない。object が direct editor surface ではなく host compositor/cache の texture である可能性が残る場合は、その scope を明記する。

## 7. device xrun oracle

測定中に `Microsoft-Windows-Audio` provider、GlitchDetection keyword `0x0400000000000000` を QPC timestamp (`-ct perf`) で short-lived ETW session に記録する。session 名は run 一意、出力はその run の evidence 内だけ、終了時に停止・削除する。Performance Log Users 権限で開始できない場合は elevation で回避せず、阻害理由を記録して NotRun とする。

oracle 成立条件は次の通り。

1. tracerpt が event loss 0 の XML を出力する。
2. glitch event が process/thread、QPC 相当 timestamp、audio session GUID を持ち、canonical acquisition が発行した `session_guid` と照合できる。
3. 測定後に実行する `DeviceArm::control` が、自分専用の throwaway stream だけを bounded CPU busy で starvation させ、その `session_guid` と load window に対応する glitch event が少なくとも 1 件観測される。
4. 同じ trace で、存在しない GUID に対する negative lookup が 0 件である。
5. イベント種別だけを数え、意味不明な operational event を underrun と呼ばない。event opcode/task を raw evidence に保存する。

positive control が不成立なら、arm で event がなくても device xrun 0 と推定しない。成立した場合でも WASAPI shared mode の glitch event が物理出力の全 xrun を網羅するかは別問題なので、physical output oracle は引き続き対象外とする。

## 8. Windows lane 制約

- 物理入力・SendInput を使わない。GUI 入力は host-wire `SendGuiKey`、window 操作は既存 harness の PostMessageW/window-message 配線だけ。
- 可視窓は測定 process tree 内に限定し、run ごとに tree-scoped cleanup と residual process check を行う。
- 1 arm 60 秒、長時間 soak は対象外。ETW session は run 内 bounded で、system-wide persistent data collector を残さない。
- evidence は新規の `evidence/rf1733-sep/<series>/<run>/` にだけ書く。既存 evidence を上書きしない。
