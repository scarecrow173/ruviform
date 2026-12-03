---
id: "DESIGN-Rf1034CloseoutReassessment01"
type: "design"
status: "proposed"
title: "rf#1034 closeout evidence reassessment 設計"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  implements:
    - "docs/specs/rf1034-closeout-reassessment.md"
  references:
    - "docs/designs/rf1118-output-callback-timestamp-fix.md"
    - "docs/designs/rf1118-input-callback-timestamp-fix.md"
    - "evidence/rf1034/closeout-reassessment.md"
metadata:
  issue: 1034
---

# rf#1034 closeout evidence reassessment 設計

## 評価設計

本評価は evidence audit であり、新しい測定ではない。一次情報として、Issue #1034 本文とコメント、merged PR #1143/#1147/#1149/#1151、rf1034 baseline evidence、WMI/driver attribution evidence、rf1118 direct attribution evidence、workflow run artifact を使う。

判定は POLICIES.md に従い、要求状態と実行結果を分ける。複合受入条件は子項目ごとに事実を残し、必要な検証を実行していない場合は `NotRun` とする。artifact の取得成功や workflow conclusion を case-level Pass に読み替えない。

## rf1118 evidence の移し方

rf#1118 の output fix は、rf#1034 の render output callback timestamp と同じ公開契約を修正する。ただし close 判定には rf#1118 の verdict を転用しない。rf#1034 の baseline case に対応する RunMetadata `run-metadata-rf1034-audio-virtual-endpoint-render-timestamp-baseline.json` を post-fix run から照合し、case result、callbacks、raw/effective/playback regressions を記録する。

input path の修正は rf#1034 render-only baseline の直接要件ではない。input live attribution 後の run は追加確認として扱い、output fix 後の連続 2 run と区別する。

## 原因層の解釈

direct attribution は run `46988650530` の同一 event correlation である。旧 rf1034 event には write window がないため、旧 event への適用は pattern correlation と明記する。この区別を保ったまま、backward jump class の first broken layer は adapter chunk timestamp synthesis と判定する。driver/WMI attribution の未解決部分は、direct attribution 済みの backward jump class を覆す evidence ではない。

## target SHA の解釈

`f9985c4c` の Full CI/consumer verify は参照 evidence として記録する。`f9985c4c..15a2d0ca` に production diff がないことも記録するが、target-SHA 検証の代替にしない。rf#1118 closeout reassessment と同じ基準で、close 対象 HEAD `15a2d0ca` に対する canonical CI/mise lane evidence は `NotRun` とする。

## close 判定の扱い

strict close は行わない。最小 blocking row は close 対象 SHA に対する canonical mise/CI lane evidence の `NotRun` とする。追加 provisioned baseline は AC4 を満たしているため必須にしない。最終 SHA provenance を揃える任意確認を行う場合は 1 回の `virtual-audio-driver-probe` run で足りる。
