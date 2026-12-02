# rf1125 診断記録 — Windows l1-real attach MIDI note-off silence 間欠失敗

## 観測

Full CI run `46862783111` / job `143396158272`（`l1-real-verify (windows-latest)`）では、CLAP 側 `attach_integration::attach_midi_note_off_releases_to_silence` だけが次で失敗した。同じ lane の他 13 件は pass だった。

```text
assertion `left == right` failed: note-on at offset 0 → voice frame 0 at sample 0
  left: 1047010144
 right: 3212836864
test result: FAILED. 13 passed; 1 failed
```

bit pattern を little-endian `f32` へ復元すると次の意味になる。

- `right = 3212836864 = 0xbf800000 = -1.0` — note-on 直後の voice frame 0 に対する期待値。
- `left = 1047010144 = 0x3e681b60 = 0.22666692733764648` — fixture の 440 Hz triangle voice を 48 kHz で 512 frame 進めた値と一致する。

`0.22666692733764648` は 1 ブロック 512 frame ちょうど後の位相なので、最初に非無音として観測されたブロックは voice 先頭ではなく source block 1 の先頭だったと読める。もし MIDI event 自体が 1 ブロック遅れて配置されただけなら、そのブロック先頭は voice frame 0 の `-1.0` になるはずであり、この観測値とは矛盾する。

## production contract の確認

最初に崩れた期待は production の event frame contract ではなく test oracle の前提だった。

- L1 設計は `expected = seq - lookahead` まで result を drain し、`< expected` を stale 破棄し、一致しなければ pass-through へ進むことを定義している。child 遅延に別の wall-clock timeout はなく、間に合わない result は underrun 機構で処理する（`docs/designs/plugin-l1-out-of-process.md` 144-149 行）。
- public contract も、answer が到着しない場合は error ではなく、直前受信 block か無音の pass-through を返すと定義する（`crates/ruviform-plugin-host/src/composite.rs` 408-414 行）。
- 実装は `next_block` を submit 試行前に消費し（`crates/ruviform-plugin-host/src/l1/data.rs` 702-708 行）、`block - lookahead` の完全一致だけを child output としてコピーし（同 735-765 行）、stale seq を破棄する（同 869-905 行）。
- したがって seq 0 が child で処理されていても、出力 call 2 までに result が見えなければ call 2 は無音 pass-through になり、後から届いた seq 0 は stale として捨てられる。seq 1 が call 3 で matched すると、その先頭は voice frame 512 になる。これは CI の bit pattern と完全一致する。
- submit drop は seq を巻き戻さないので、matched output call `c` は常に source call `c - 2` に帰属する。今回の観測は event ordering や CLAP MIDI offset のずれではなく、「最初に音が見えた block が source 0 である」という test 側の暗黙前提が contract に反していたことを示す。

test harness 自身も、初回 round-trip が lookahead を超えると result が stale 破棄され call 0 output を失うことを注記していた。しかし note-off test は単発 note-on だけを送り、最初の非無音 block の sample 0 が必ず voice frame 0 と仮定していた。Windows CI では複数 test が並行して out-of-process child を起動するため、この scheduling race が表面化した。

## 修正の根拠

修正は production ではなく test oracle の owning layer に入れた。CLAP/VST3 両 mirror で同じ欠陥だったため、両方へ同じ変更を入れた。

- note-on を block 0..=9 の各先頭で retrigger する。これは fixture の defined voice law（同 key の NoteOn は retrigger）に従う bounded な setup であり、retry や assertion 緩和ではない。同じ output-loss contract に直面する direct-host `real_test_plugin_l1_instrument_note_off_releases_to_silence` も、最初の確立区間を retrigger 可能な設計にしている。
- note-off は従来どおり block 2..=9 の offset 476 に置く。block 2..=9 では note-on が同じ block 内の先頭にあるが、event は block submit 単位で land/drop するため、後方の note-on だけが note-off なしで届く経路はない。したがって最後に landed した note-off が引き続き最終 release を開始する。
- これにより、初期 render の output が定義どおり失われても、後で landed/matched した retrigger window 内の各 block は voice frame 0 から始まる。sample 0 の `-1.0` 検査は、その frame-0 attack が実際に観測可能な matched retrigger-window block にだけ適用する。全 setup output が stale 破棄された場合は観測対象自体が存在しないため、defined output loss を event displacement と誤判定しない。dual mono、release 後の exact silence、matched-block 分類、最低 2 block の tail verification は緩めていない。
- onset の厳密な single-event offset 検証は、引き続き `attach_midi_note_on_lands_at_stamped_frame_offset` が担う。今回の変更は note-off test の発声 setup を L1 の output-loss contract に整合させたもので、event mapping の検証を削除したものではない。

## 再現試行の記録

- 修正前 canonical `mise run test-l1-real-plugin` 1 回は pass した（`prefix-canonical-run1.log`）。間欠失敗なので、これは反証にはならない。
- 修正前補助証拠として direct cargo で `l1_real_test_plugin_e2e` 両 crate 10 反復を実行し、全て pass した（`prefix-aux-repeat10.log`。canonical = mise lane）。
- 修正前補助証拠として両 test binary 並行 40 反復を実行した。対象 test は再現しなかったが、iteration 7 の CLAP binary で `real_test_plugin_l1_instrument_note_lifecycle` が `the L1 pipeline barely delivered — 3 blocks` に失敗し、並行負荷下で matched delivery が欠損し得ることは観測した（`prefix-concurrent-iter7-clap-note-lifecycle.log`）。
- 対象 test そのものはローカルでは再現しなかった。一次証拠は CI log の assertion と bit pattern であり、その値が voice frame 512 と一致すること、production contract、test oracle の前提から機構を特定した。
