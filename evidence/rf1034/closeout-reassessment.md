---
id: "EVIDENCE-Rf1034CloseoutReassessment01"
type: "evidence"
status: "proposed"
title: "rf#1034 closeout evidence reassessment"
created: "2026-12-04"
updated: "2026-12-04"
owners:
  - "scarecrow173"
relations:
  source:
    - "https://github.com/scarecrow173/ruviform/issues/1034"
  references:
    - "docs/specs/issue-1034-render-timestamp-contract.md"
    - "evidence/rf1034/render-timestamp-contract-baseline.md"
    - "evidence/rf1034/render-timestamp-layer-isolation.md"
    - "evidence/rf1034/roundtrip-output-diagnostics.md"
    - "evidence/rf1034/portcls-wmi-control-probe.md"
    - "evidence/rf1118/adapter-chunk-attribution.md"
    - "evidence/rf1118/output-callback-timestamp-fix.md"
    - "evidence/rf1118/input-callback-timestamp-fix.md"
    - "evidence/rf1118/input-live-attribution.md"
    - "docs/specs/rf1034-closeout-reassessment.md"
    - "docs/designs/rf1034-closeout-reassessment.md"
    - "docs/test-specs/rf1034-closeout-reassessment.md"
metadata:
  issue: 1034
  evaluation-kind: closeout-evidence-reassessment
---

# rf#1034 closeout evidence reassessment

## 1. 目的と境界

本 evidence は Issue `scarecrow173/ruviform#1034` の closeout 判定材料を再評価した記録である。rf#1118 で確定した output/input callback timestamp の adapter 原因と修正、修正後の provisioned run、既存の rf1034 baseline/WMI/driver attribution evidence を現行 main `15a2d0ca4f597f5d7a53f7a7cf74bcaf56b4f21c` に照合した。新しい provisioned run、production 修正、consumer test、Issue close は行っていない。

verdict は POLICIES.md の語彙を使う。`Pass` は必要な evidence が取得済みであること、`NotRun` は必要な検証を実行していないこと、`Deferred` は明示的な後続扱い、`Unsupported` は現行観測手段では技術的に成立しないことを意味する。`Partial` は正式 verdict にしない。

## 2. 照合した一次 evidence

| evidence | run / PR | SHA / artifact | 役割 |
| --- | --- | --- | --- |
| timestamp contract | `docs/specs/issue-1034-render-timestamp-contract.md` | status `approved` | 単調性、epoch、startup grace、frame position/capture timestamp、責務分担 |
| baseline reproduction | run `45851204401` | SHA `193b52e3348e2540f16f9ecfa290f75298226de5`、artifact `15134213163` digest `sha256:83cd902241bc8a5035e47b2a7348b7a90cd0c2409d725bf65c99ede85bd59401` | rf1034 baseline case `fail`、raw 3 / effective 1、idx `[3,4,250]` |
| layer isolation non-reproduction | run `45865926990` | SHA `5843719861fa8ca6da5c963a3f63c3b32047c4ff`、artifact `15141201857` digest `sha256:8b65b371bba6ba2629c9b7eaa9f3f6f5d183e3799659f90d0d198efeb00cacd1` | rf1034 baseline case `pass`、raw 2 / effective 0。修正証拠ではない |
| roundtrip reproduction | run `45952355037` | SHA `d2b7397494880c4bbfae14dac0b85278de456408`、artifact `15177014850` digest `sha256:2043f3653ba95c76e6af4c28a8ab7acb38d61f745bb2256cc23df0ecbfc44931` | rf629 audio roundtrip `fail`、output effective regressions 2、idx `[3,145,201]` |
| WMI/driver formal repro | runs `46705258895` / `46712402863` | SHA `6f77f3df55caae62a4175ba47562dfe613411e7c`、artifacts `15519500921` / `15521628871` | 第 1 run 非再現、第 2 run baseline `fail`、idx 155/285、effective 2。間欠性の正式再検証 |
| adapter direct attribution | run `46988650530` / PR #1142 | SHA `00df0933ac1c60b84d361c015a4fe043965a3d37`、artifact `15663388268` digest `sha256:6e59bc989b100d1505007232cb0b61ce427cbe08f2669ca1f2f42cb08f539016` | raw CPAL/QPC/position 単調、adapter callback のみ逆行。write window と supply cursor の直接対応 |
| output callback fix | PR #1143 | merge `68d89b6a9278003658c12850b59a25dabbd99424` | split output chunk は backend invocation instant を共有し、`playback` だけを進める修正 |
| input attribution/fix/live evidence | PR #1147/#1149/#1151 | merge `f3885ff19fabe812b40656de219294bf079da13d`、`e207e245ad9250b5563d62a3b9f12efb6f186bf0`、`037ecff7e4a9e111824f857048e2dbf5d0acfb84` | input 同型問題の measured attribution、production fix、live attribution |
| post-fix EXT-L3 runs | runs `47023326737` / `47024616213` | SHA `68d89b6a`、artifacts `15680522152` / `15681456410` | output fix 直後の rf1034 baseline 連続 2 run |
| post-input-live EXT-L3 runs | runs `47046795838` / `47050204797` | SHA `7937f6962e29c20724fcfa288d081b6cf7d12d1d`、artifacts `15692330130` / `15691654073` | input live attribution 後の rf1034 baseline 連続 2 run |
| Full CI / consumer verify | runs `47067357308` / `47084911327` | SHA `f9985c4c28e57a499ebee5151b73ed1705ba24fc` | 3OS OS-L1 と consumer tuple の参照 evidence。rf1034 の upstream verdict には転用しない |

`f9985c4c..15a2d0ca` の `crates/`、`drivers/`、`vendor/`、`Cargo.toml`、`Cargo.lock` 差分は 0 件だった。この事実は production implementation が変わっていないことを示すが、close 対象 HEAD に対する CI 実行そのものの代替にはしない。

## 3. baseline observation inventory

`evidence/rf1034/provisioned/` に抽出済みの rf1034 baseline RunMetadata は 23 run ある。case result は 19 pass / 4 fail だった。pass の多くは startup grace 内の raw regression を含むため、pass を timestamp 問題不存在の証明に使えない。fail は再現 evidence である。

| run | SHA | artifact id | baseline case result | 観測上の役割 |
| --- | --- | ---: | --- | --- |
| `45851204401` | `193b52e3` | `15134213163` | **fail** | idx `[3,4,250]`、raw 3 / effective 1。mid-epoch reproduction |
| `45865926990` | `58437198` | `15141201857` | pass | raw 2 / effective 0。mid-epoch 非再現 |
| `45936921481` | `ffd8d73f` | `15171605840` | pass | raw 1 / effective 0 |
| `45937774163` | `ffd8d73f` | `15171338060` | pass | raw 2 / effective 0 |
| `45938772142` | `ffd8d73f` | `15172002671` | pass | raw 1 / effective 0 |
| `45939796706` | `ffd8d73f` | `15172278025` | pass | raw 2 / effective 0 |
| `45940466986` | `ffd8d73f` | `15173006911` | pass | raw 2 / effective 0。roundtrip diagnostics の起点 |
| `45949180113` | `d2b73974` | `15176337917` | pass | raw 2 / effective 0 |
| `45950037377` | `d2b73974` | `15176910684` | pass | raw 2 / effective 0 |
| `45950872106` | `d2b73974` | `15177450519` | pass | raw 2 / effective 0 |
| `45951647390` | `d2b73974` | `15177362598` | pass | raw 2 / effective 0 |
| `45952355037` | `d2b73974` | `15177014850` | pass | baseline は pass。同一 run の rf629 roundtrip output は effective 2 で fail |
| `45966722893` | `a1e96ca7` | `15182804591` | pass | backend OS observation |
| `45968714712` | `b32d1d05` | `15183699374` | pass | backend OS observation |
| `45970610888` | `9f01fb1e` | `15184578552` | pass | backend OS observation |
| `45972492570` | `3c837b14` | `15185318979` | pass | backend OS observation |
| `45992928206` | `3809df81` | `15195266601` | pass | driver position observation |
| `45994869878` | `9a9d36fb` | `15194914790` | pass | driver position observation |
| `46010050377` | `d690cdbd` | `15203288492` | **fail** | PortCls event split 期の reproduction |
| `46011572850` | `d690cdbd` | `15205360513` | pass | PortCls event split 期の非再現 |
| `46013640129` | `26bf4fdf` | `15205487173` | **fail** | PortCls event split 期の reproduction |
| `46052251860` | `d24decae` | `15224319150` | pass | WMI probe 診断履歴。serialization 不適合 series のため正式証拠にしない |
| `46053237700` | `d24decae` | `15225373315` | **fail** | WMI probe 診断履歴。serialization 不適合 series のため正式証拠にしない |

正式な再現 evidence としては、process deviation のない後続 run `46705258895` / `46712402863` を使う。`46712402863` の artifact `15521628871` digest `sha256:eeb2ee6c0b1bf9090984c63487f64985786cfad04654178022f6810da9dc622e` は、baseline case `fail`、idx 155 `-1.4981 ms`、idx 285 `-1.4949 ms`、effective 2 を示す。`46705258895` の artifact `15519500921` digest `sha256:5bd87fdbb24e40c3e6b1ac968f685f274bcca5520309b85d9fcddd8338acbbbd` は effective 0 の非再現で、間欠性を示す。

## 4. WMI/driver attribution の再解釈

WMI/driver evidence が確定したのは、driver-owned WMI control path と sampled `WriteEtwEvent` callsite が positive に decode できること、実 PortCls miniport/position event と position source attribution は未解決であることである。これは driver defect を証明しない。driver を無関係と証明するものでもない。

rf#1118 の direct attribution はこの残問を別の観測面から埋めた。run `46988650530` では、CPAL raw callback/playback、raw QPC、stream position、device position に regression がなく、write window と adapter supply cursor の対応が完全な同一 event で adapter callback timestamp だけが逆行した。原因は backend invocation instant に chunk frame offset を加算した adapter mapping である。large backend callback と近接した次 backend callback は trigger candidate であり、cause layer と混同しない。

旧 rf1034 event `45851204401` idx 250、`45952355037` idx 145/201、`46712402863` idx 155/285 には CPAL write window direct evidence がない。これらは exact split delta、sub-100µs split host interval、continuous supply cursor、次 backend callback が split 最終 chunk より早いという pattern correlation で adapter mechanism と一致する。したがって原因層の verdict は「rf1034 で観測された backward jump class について adapter の chunk timestamp synthesis」。runner timing や driver scheduling は trigger frequency に影響し得るが、consumer-visible backward jump を最初に作った layer ではない。

## 5. 修正後 provisioned run の独立照合

本 audit で GitHub Actions artifact を再取得し、RunMetadata と stage log を照合した。workflow conclusion ではなく case result を使う。

| run | SHA | artifact id / digest | rf1034 baseline case | roundtrip output | 判定 |
| --- | --- | --- | --- | --- | --- |
| `47023326737` | `68d89b6a9278003658c12850b59a25dabbd99424` | `15680522152` / `sha256:6c670dc16302cae56b3d55e081946b7891a2afe0c124b7f3f283a72186bad7aa` | **pass**、callbacks 332、raw/effective/playback regressions 0 | output callbacks 331、raw/effective/playback regressions 0 | output fix 後 1 回目 |
| `47024616213` | `68d89b6a9278003658c12850b59a25dabbd99424` | `15681456410` / `sha256:27ac6e71bae5098ee93ad3cc3323c5b47eb6e5af73b7af553ef9be247630b1e1` | **pass**、callbacks 333、raw/effective/playback regressions 0 | output callbacks 332、raw/effective/playback regressions 0 | output fix 後 2 回目 |
| `47046795838` | `7937f6962e29c20724fcfa288d081b6cf7d12d1d` | `15692330130` / `sha256:269dbd293b9b71c4775c3af9519728627b587af2304327ecd30b2bdba12fcf5c` | **pass**、callbacks 332、raw/effective/playback regressions 0 | output callbacks 332、raw/effective/playback regressions 0。input raw/effective 0 | input live attribution 後 1 回目 |
| `47050204797` | `7937f6962e29c20724fcfa288d081b6cf7d12d1d` | `15691654073` / `sha256:6acc3aba0c50a49be7e4d4ac93cdacbb6ebb062f6cdfdda9ea6b48a3a3e0f524` | **pass**、callbacks 332、raw/effective/playback regressions 0 | output callbacks 333、raw/effective/playback regressions 0。input raw/effective 0 | input live attribution 後 2 回目 |

これら 4 run は、修正後の provisioned Windows virtual endpoint で rf1034 baseline case の regression count 0 を複数回示す。非再現だけを根拠にはしていない。修正前 direct attribution、deterministic contract test、修正後 runtime series を組み合わせて評価する。runs `47046795838` / `47050204797` は input fix 後でもあるが、rf1034 render-only baseline に直接必要な修正は PR #1143 の output fix である。

## 6. Issue #1034 受入条件の照合表

要求状態は Issue 本文のまま全件 `Required` とみなす。verdict は証拠の実行結果であり、受入条件の緩和ではない。

| # | 受入条件の要約 | verdict | 最新の根拠と残件 |
| --- | --- | --- | --- |
| 1 | render callback timestamp の単調性、frame position、capture timestamp との関係、driver/adapter/consumer harness の責務分担を設計文書または spec で確定 | **Pass** | `docs/specs/issue-1034-render-timestamp-contract.md` が approved。同一 stream epoch 内の単調非減少、bounded startup grace、epoch 境界、playback/capture/frame position の意味差、driver/WASAPI/cpal/adapter/consumer/runner の責務が定義済み。 |
| 2 | provisioned Windows virtual endpoint で baseline render stream の regression を再現する最小 case、または再現しないことを示す決定的検査。run id・artifact・case result を記録 | **Pass** | 最小 case `rf1034.audio.virtual-endpoint.render-timestamp-baseline` が存在する。run `45851204401` artifact `15134213163` で case `fail`、idx `[3,4,250]`。正式再検証 run `46712402863` artifact `15521628871` で case `fail`、idx 155/285、effective 2。非再現 run `46705258895` も併記し、間欠性を隠さない。 |
| 3 | 原因層が driver、adapter、consumer harness、環境のいずれにあったかを evidence 付きで記録 | **Pass** | backward jump class の原因層は ruviform adapter の chunk timestamp synthesis。run `46988650530` の direct attribution で raw layers は単調、adapter callback のみ逆行。consumer harness は観測者で原因ではない。driver/WMI position source は未解決だが、direct attribution 済みの backward jump class の cause layer ではない。環境/scheduling は trigger candidate に限定する。旧 event は direct proof ではなく pattern correlation と明記する。 |
| 4 | timestamp 単調性が必須なら修正後 provisioned 実走で regression count 0。必須でないなら正式契約と oracle 更新 | **Pass** | 単調性は同一 epoch 内で必須と確定した。PR #1143 後の runs `47023326737`/`47024616213`、input live 後の runs `47046795838`/`47050204797` で rf1034 baseline case はすべて `pass`、raw/effective/playback regressions 0。roundtrip output も 0。 |
| 5 | Synvelis consumer round-trip の Pass/Fail を upstream evidence に転用せず、必要な Synvelis 側再評価は別 gate の対象 SHA evidence で確認 | **Pass** | 本再評価の AC1-AC4/AC6 verdict は Synvelis round-trip Pass/Fail に依存しない。consumer-verify run `47084911327` の Synvelis tuple は独立 gate の参照 evidence として記録するが、upstream verdict の根拠にしていない。Synvelis provisioned roundtrip acceptance は `scarecrow173/synvelis#115` 側の external gate であり、rf1034 close の upstream evidence にしない。 |
| 6 | `mise run` の対象 lane が pass | **NotRun** | PR #1143/#1149/#1151 evidence では `mise run fmt-check`、対象 package の check/lint/test が pass している。Full CI run `47067357308` も SHA `f9985c4c` で success。ただし close 対象 HEAD `15a2d0ca` に対する canonical CI/mise lane evidence は未取得である。`f9985c4c..15a2d0ca` に production diff がなくても、target-SHA 検証を Pass に読み替えない。 |

## 7. strict close 可否と blocking rows

### 結論

現時点では **strict close 不可** と評価する。rf#1118 の修正効果を根拠なしに転用したのではなく、rf1034 baseline case 自体が修正後 provisioned run で regression count 0 だったことを確認した。それでも AC6 の close 対象 SHA に対する canonical mise/CI evidence が `NotRun` で残る。

### 最小 blocking rows

| row | 対象 | verdict | 種別 / owner | close に必要な作業 |
| --- | --- | --- | --- | --- |
| B-01 | close 対象 SHA に対する canonical mise/CI lane evidence | **NotRun** | 外部 CI gate / Coordinator | close 対象とする main SHA で `ci` workflow または Coordinator が指定する canonical lane を実行し、対象 SHA の checkout evidence と少なくとも `ruviform-audio-device`/`ruviform-audio-test` の check/lint/test/fmt 相当が pass したことを確認する。 |

### blocking row にしない残件

| 項目 | verdict | 扱い |
| --- | --- | --- |
| 追加 provisioned baseline rerun | **NotRun だが close blocker ではない** | AC4 は 4 回の post-fix run で満たされている。最終 close SHA の provenance を揃えたい場合の確認は任意であり、1 回の `virtual-audio-driver-probe` run でよい。複数回の新規実行は不要と評価する。 |
| Synvelis provisioned roundtrip | **NotRun** | consumer acceptance の external gate。upstream verdict に転用しないため rf1034 close blocker ではない。`scarecrow173/synvelis#115` で対象 SHA evidence を確認する。 |
| 3OS OS-L1 / consumer tuple at close SHA | **NotRun** | rf1118 の broader closeout では blocker だが、rf1034 の本文が要求する対象は canonical mise lane と upstream timestamp evidence である。consumer/3OS の独立受入は別 gate に残す。 |
| input capture provenance 再分類 | **Deferred** | input chunk の derived capture が `Carried` に見える契約上の残件。rf1034 render output timestamp の blocker ではない。 |
| PortCls position source attribution | **Deferred** | position source-side call の有無・頻度は未解決。backward jump class の cause layer が adapter と direct attribution 済みのため close blocker ではない。 |

## 8. 次 slice 候補

| candidate | lease | 検証 lane | 内容 |
| --- | --- | --- | --- |
| rf1034 final CI evidence | `.github/workflows/ci.yml` read-only、evidence/docs のみ | `ci` workflow、対象 SHA checkout evidence、必要な `mise run` lane | close 対象 SHA を Coordinator が確定し、canonical lane pass を確認する。docs/evidence-only で閉じられる。 |
| optional final provisioned confirmation | なし。実行は Coordinator/別 slice | manual `virtual-audio-driver-probe`、artifact `virtual-audio-driver-probe-windows-2025-attempt-1`、case `rf1034.audio.virtual-endpoint.render-timestamp-baseline` | 既に 4 回の post-fix zero regression があるため必須ではない。最終 SHA provenance を揃える判断をした場合だけ 1 回実行し、run id、artifact id/digest、case result、raw/effective/playback regressions を記録する。 |
| Synvelis consumer acceptance | consumer repository / external gate | provisioned consumer round-trip、対象 Ruviform resolved SHA | upstream evidence に転用せず、`scarecrow173/synvelis#115` の受入手続きで扱う。 |

## 9. 本 audit で行わなかったこと

- production code、driver、CPAL/vendor、workflow、consumer repository の変更: 行わない
- 追加 provisioned run / consumer test / driver build: NotRun
- docs index 更新: NotRun。Coordinator が統合時に整備する
- Issue close: NotRun。Coordinator 判断
