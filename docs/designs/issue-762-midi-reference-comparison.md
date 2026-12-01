# MIDI ループバック比較の設計（rf762）

[比較仕様](../specs/issue-762-midi-reference-comparison.md)に従い、両 runner は同じ Rust 統合テストを使う。比較時にだけポート名を設定し、入力・出力とも完全一致が 1 件の場合に実行する。通常の `mise run test-midi-virtual-endpoint` の候補選択と判定は変えない。名前だけで仮想ポートの出所を断定せず、対象名の導入前の不在、プロビジョニング、および削除後の再列挙を別々に記録する。

## プロビジョニングと後処理

- `windows-2025` は rf1002 と同じドライバー provision/unprovision primitive を使う。ビルド元と計測元は dispatch SHA に固定する。
- `windows-11-arm` は[先行プローブ](https://github.com/scarecrow173/ruviform/blob/250c0beb/evidence/rf762-bloop-probe/verdict-arm.md)と同じ ARM64 Tools/Transports を使う。両方の SHA-256 と Authenticode を検証し、quiet/no-restart で導入する。起動したサービスに CLI から BLOOP を作成する。ARM64 と x64 は同じ端点を順に測る。
- x64 の実行前に Rust の最小 x64 バイナリをビルド・起動する。リンクまたは実行が成立しない場合は、その runner とツールチェーンの `unsupported` としてログを残す。依存取得の失敗やポート不在は非対応の根拠にしない。
- 後処理は `finally` で実行し、BLOOP を association ID で削除する。ドライバーについては Full unprovision と残留チェックを実行する。いずれも利用可能だったテスト対象でポートを再列挙する。WMS バンドルや Developer Mode の残りは使い捨て runner の破棄に委ねる。強制終了で後処理が記録されなければ確認済みとはしない。

## 証拠と比較

Rust テストは観測イベントごとに固定 oracle のインデックス（対象外は `-1`）、生 tick、domain、provenance、time base を出力する。PowerShell は列挙とテスト終了を独立に記録し、同じ domain/time base のイベント間に限り tick 差を計算する。domain ID の数値自体はプロセス間で比較しない。

集約は同じ SHA・Run ID・attempt の leg JSON だけを使用する。足りない leg は未確認とし、JSON と Markdown の主表・補助表を同じデータから生成する。比較は実 WinMM のこの経路に限定し、WMS SDK、物理機材、性能、他の OS ビルドの動作は判定しない。
