# Native Plugin Dock の text input 自動化境界

対象: production L1 Native Dock（plugin が別プロセスで editor HWND を所有し、host の slot コンテナに cross-process で親子付けされる構成）と、その対照である in-process docked / cross-process floating 構成。検証 lane は `plugin-dock-b0-poc`、証跡は `evidence/rf1803/`。ここでいう自動化とは、物理 typing も `SendInput` も使わず、window message、fixture 内の同一スレッド API 呼び出し、読み取り専用の OS クエリで測ることを指す。

## 自動化境界

| 対象 | 自動化可否 | 実測 |
|---|---|---|
| TSF focus document / context の有無を測る | 自動化できる | in-process docked、cross-process floating、production docked の全構成で測定できた。editor / host root / floating container のいずれにも usable な TSF text-input context はなかった（Fail） |
| TSF composition を注入して editor へ届ける | 現在の window では自動化できない | focus document/context object が取得できる場合でも、application text store がない。object を測定できた floating 構成では `StartComposition` が `0x80070057` で失敗した |
| IMM32 composition の result delivery を測る | 自動化できる | fixture が editor thread 内で駆動し、production docked の VST3/CLAP で `WM_IME_COMPOSITION(GCS_RESULTSTR)`、`WM_IME_CHAR`、commit `WM_CHAR` まで届いた（Pass） |
| candidate window、conversion choice、caret 追従を検証する | 物理入力が必要 | programmatic injection では candidate 通知、candidate/composition window の geometry、candidate list、caret HWND を観測できなかった |
| 非 MS-IME layout の IMM32 経路を測る | この host では Unsupported | active input method は Japanese Microsoft IME だけだった。第三者 IME または TSF-only IME は active input list に存在しなかった |

## TSF の実測

TSF の object を取得できることと、text input path が存在することは別である。a0-l0-dock と production L1 では editor 側に focus document manager/context object が存在したが、editor thread は TSF input focus を持たなかった。host root でも usable な context は得られず、r5 の測定では TSF thread focus 自体がなかった。

floating 構成では composition 開始の可否まで測定できた。editor と floating container は Win32 focus と TSF thread focus を持ち、focus document/context も存在した。synchronous edit session callback も呼ばれた。しかし query-only insertion から得た range を使った `ITfContextComposition::StartComposition` は `0x80070057`（`E_INVALIDARG`）で失敗した。harness が独自に作った空の document/context でも同じ HRESULT になり、object を作るだけでは、application text store がなければ composition を開始できないことが確認できた。

したがって、harness が target application のために TSF document を作成・関連付けて composition を注入する方法は採用できない。その document は application 自身の text store ではないので、その測定結果は harness が作った状態の結果にすぎない。usable な TSF path を自動化するには、測定対象の application または plugin UI が `ITextStoreACP` 系の text store と document 管理を実装していることが前提になる。

## IMM32 で測れる範囲

IMM32 の programmatic composition drive は、editor HWND を所有する thread の内側で実行すれば production docked でも自動化できる。rf1803 の production 測定では VST3/CLAP の両方で result string と committed text が plugin 所有 editor window procedure に届いた。この結果が示すのは、hidden input owner がある現在の production topology で IMM32 の配信境界が通ることである。physical typing、変換候補の選択、TSF IME の end-to-end 経路を代表するとは読まない。

候補と caret についてプログラムから観測できる範囲は限られる。fixture journal には `WM_IME_NOTIFY` を含む window message が残るが、programmatic drive では `IMN_OPENCANDIDATE`、`IMN_CHANGECANDIDATE`、`IMN_CLOSECANDIDATE`、`IMN_SETCANDIDATEPOS` は一件も出なかった。`ImmSetCompositionStringW` の戻り後、`CPS_COMPLETE` 通知前に editor thread で読み取った値でも、`GCS_COMPSTR` 長は 0、composition window と candidate window の query は false、candidate list 数は 0、`GetGUIThreadInfo` の caret HWND は 0 だった。つまり、この注入方法は commit 配信を測れるが、中間の composition UI を再現しない。candidate window の位置や caret 追従を検証するには、実 IME による入力シーケンスが必要である。

host 側 GPUI の実装も IMM32 ベースである。vendored GPUI は caret 位置から `ImmSetCompositionWindow` / `ImmSetCandidateWindow` を呼び、`GCS_COMPSTR` / `GCS_RESULTSTR` を処理する一方、TextServices/TSF への参照を持たない。この静的構成は、host root に TSF context がないという実測と矛盾しない。

## 非 MS-IME layout

測定 host の active user language list は `ja` だけで、input method TIP も Japanese Microsoft IME だけだった。machine-wide registry には inbox の Microsoft/Windows text-service profile が複数登録されているが、active input list にはなく、第三者 IME や TSF-only IME は設定されていなかった。入力 locale を変更すると検証 host のユーザー状態を変えるため、rf1803 では切り替えを行わなかった。非 MS-IME layout の IMM32 経路は Unsupported であり、Pass/Fail のどちらにも読み替えない。

## 証跡

- 集約: `evidence/rf1803/assessment-summary.json`、`evidence/rf1803/tsf-measurement-matrix.json`
- TSF: `evidence/rf1803/a0-r5/a0.jsonl`、`evidence/rf1803/floating-r6/floating.jsonl`、`evidence/rf1803/production-vst3-r5/vst3.jsonl`、`evidence/rf1803/production-clap-r5/clap.jsonl`
- IMM32 observability: `evidence/rf1803/production-vst3-r5/vst3-input-os-messages.jsonl`、`evidence/rf1803/production-clap-r5/clap-input-os-messages.jsonl`
- input method inventory: `evidence/rf1803/keyboard-layout-inventory.json`、`evidence/rf1803/ctf-tip-inventory.json`
- GPUI static search: `evidence/rf1803/input-handler-static-search.txt`、`evidence/rf1803/tsf-static-source-search.txt`
