# rf1118 の音声 endpoint と HRESULT の観測

## 事前登録

`scarecrow173/ruviform` の `test/1118-device-loss-hresult-attribution` の実装 head で、`virtual-audio-driver-probe.yml` を Windows Server 2025 x64 に 1 回 dispatch する。同時実行は 1 本。再試行は明確なインフラ障害の場合に限り最大 1 回。注入未成立と oracle の結果は再試行理由にしない。

1. 入出力 callback が稼働していることを確認し、既存の disable を試す。拒否された場合は remove/recreate を 1 回使う。
2. `fault-device-loss-timeline-windows-2025.txt` で PnP 操作、元 endpoint の `GetDevice` / `GetState`、MMDevice 通知、同一 capture stream の `GetNextPacketSize` / `GetBuffer` / `ReleaseBuffer`、CPAL のエラー、adapter callback と control 戻り値、復元を UTC マイクロ秒で照合する。
3. 元 endpoint は provision 時の ID と実際に開く候補の ID が一致した場合だけ採取する。capture の HRESULT は COM vtable の戻り値、packet flags・device position・packet QPC はデータのある成功呼び出しの出力。CPAL は adapter 到達時の ErrorKind と message を保持する。内部 HRESULT の欠測は残す。
4. 記録なし、通知登録エラー、timeline の欠損は欠測とする。capture の `dropped` と MMDevice 通知の `dropped_notifications` を確認する。endpoint の state は約 100 ms 間隔のサンプルで、短い遷移の検出は通知に依存する。記録の時刻は取得側で採り、伝送や flush 後の順番から因果を推定しない。
5. 同じ run で xrun probe、negative oracle、permission、MIDI、rf1034 baseline、roundtrip、cleanup を確認する。rf1009 positive は typed xrun、clock discontinuity、forward gap、callback 再開の四条件をそのまま使い、注入成立は ETW で独立に判断する。

前回は PnP remove が成功した後も、ハンドル解放後の列挙で両方の元 endpoint が active だった。稼働中の GetState と通知、HRESULT は欠測だった。capture adapter は WASAPI の device invalidation を `StreamInvalidated` に分類する。CPAL から来る render の `DeviceNotAvailable` も error callback では同じ型に分類する。今回は操作後に endpoint 失効や API エラーが届くかを観測し、型変換の時点と区別する。[前回の証拠](../xrun-device-loss-observation/README.md)

Microsoft の仕様では `GetBuffer` の `AUDCLNT_S_BUFFER_EMPTY` は成功ステータス。通常の Rust の `Result<()>` では成功コードの区別が消えるため、観測を有効にした呼び出しで変換前の HRESULT を保存する。[Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)
