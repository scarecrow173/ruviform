# Native Plugin Dock の accessibility 責務境界

対象: production L1 Native Dock（plugin が別プロセスで editor HWND を所有し、host の slot コンテナに cross-process で親子付けされる構成）。検証 lane は `plugin-dock-b0-poc` の production arm、証跡は `evidence/rf1794/`。

## 責務の分界

accessibility の分界は plugin 所有の editor HWND である。

- **host の責務**: シェル chrome（ウィンドウ枠・タブ・スロットのコンテナ）を OS の accessibility ツリーに投影すること。host が建てる UIA プロバイダ（GPUI/accesskit 系）は host 側の要素に責任を持つ。
- **plugin の責務**: editor HWND の中身、つまり plugin UI 内部の役割・名前・状態の意味論を provide すること。中身の意味論は plugin 側の UI フレームワークだけが知り得るので、host に移譲できない。
- **OS が与える共有部分**: editor HWND は Win32 のネイティブウィンドウなので、UIA は HWND レベルの要素（HwndHost 相当）を plugin 側に何も実装しなくても expose する。assistive technology はこの要素を通じて「host のウィンドウツリーの中に plugin のウィンドウがある」こと自体は観測できる。

## 観測可能な範囲（実測 Pass）

物理入力を使わず client 側 UIA クエリだけで測れる契約は次の通りで、production arm の両 ABI（VST3/CLAP）で実測 Pass した。

1. plugin 所有の editor HWND が UIA 要素として client から見える。
2. その要素の NativeWindowHandle が editor HWND と一致する。
3. control view の parent chain が host 所有のウィンドウツリーへつながる。

加えて `WM_GETOBJECT`/`OBJID_CLIENT` の probe 結果を証跡に残す。これらは「docked 構成でも plugin の窓が accessibility ツリーから消えない」ことの最小契約であり、cross-process の親子付けが UIA の connectivity を壊さないことを確認する。

## 観測不能な範囲（理由つき Unsupported）

- **plugin UI 内部の content-level accessibility**（ボタン・ノブ等の役割と名前）: 検証 fixture の editor は意味的内容を持たず、production 契約にも内部意味論の所有者を定める語彙がない。fixture 側に偽の意味論を植えて Pass に読み替えることは、製品の届けるべき契約を検証したことにならないので行わない。この範囲は production 側に公開契約の設計が入ってから測る。
- **TSF IME の end-to-end**（実タイピング → 変換候補 → 確定）: 物理入力相当であり lane は禁止している。IMM32 の programmatic な composition 駆動で測れるのは配信境界までで、実タイピングの経路全体を代表するとは主張しない。

## IME 配信境界との関係

IME composition は accessibility ではなく OS の入力平面の問題だが、分界は同じ editor HWND にある。composition 文字列が最終的に届くべきなのは plugin 所有の editor window procedure であり、host-wire の合成キーイベント（SendGuiKey）は composition 状態を表現できない。rf1794 の実測では、in-process では同一の駆動が commit まで届く対照（`real-window-ime`、Pass）があるにもかかわらず、production L1 の cross-process docked 経路では editor に入力平面 focus があり composition が accept されても result string / commit が届かなかった（両 ABI、Fail）。この「配信がプロセス境界で止まる」という事実は採用前に解くべき課題として証跡に残す。

この Fail は rf1794 時点の観測である。hidden input owner が入った後の rf1803 では、同じ programmatic IMM32 drive が production docked の両 ABI で commit まで Pass した。一方、TSF text-input context は引き続き存在せず、candidate/caret の検証は物理入力の範囲に残る。現在の自動化境界は [plugin-text-input-automation-boundary.md](plugin-text-input-automation-boundary.md) に記録する。
