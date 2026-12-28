# 保持した親への非置換公開と同じ親からの読戻し

[Issue #2019](https://github.com/scarecrow173/ruviform/issues/2019) の対象は、`ruviform-io-file` が提供する非 RT の単一ファイル公開と読戻しである。

**厳密な `PublishParent` は Linux の対応環境に限る。** Windows のローカル NTFS では、名前付きステージを許容し、ファイル同期だけで足りる Consumer が `FileSyncPublishParent` を明示的に選べる。macOS では両方とも `Unsupported` を維持する。
評価するのは、親の保持、検証済みステージの同一性、既存の宛先を置換しない原子的な公開、独立した読戻し、同期の完了である。

## Consumer が選べる契約

| OS とファイルシステム | 保持する親 | 原子的な `CreateNew` | 同じ親からの読戻し | 同期要求と成功時の証拠 |
|---|---|---|---|---|
| Linux の ext 系・tmpfs | 選択したディレクトリ FD | 匿名ステージの FD から非置換リンク | 同じ FD を共有する `ReadLeafParent` | `PublishParent` で `FileAndDirectorySync` を要求し、`FileAndDirectorySynced` |
| Windows 10 RS1 以降のローカル NTFS | 選択したディレクトリハンドル | 排他保持した名前付きステージから非置換リンク | 同じハンドルを共有する `ReadLeafParent` | `FileSyncPublishParent` で `FileSync` を要求し、`FileSynced`。厳密版は `Unsupported` |
| Windows の ReFS・リモート・旧バージョン | 取得拒否 | 実行しない | 対の取得不可 | 両契約とも `Unsupported` |
| macOS・APFS | 親 FD からの相対操作が候補 | 宛先の排他だけでは公開元を固定できない | 相対読取の実装はあるが、対の取得不可 | 両契約とも `Unsupported`。APFS の実測は NotRun |

[公開入口](../../crates/ruviform-io-file/src/anchored.rs)と[要求の型](../../crates/ruviform-io-file/src/options.rs)は、対象ボリュームで必要な操作が使える範囲で次のように組み合わせる。

1. 呼出側が承認した親を `open_selected_with_leaf_read` で一度開く。既存の子を使う場合は `open_selected_child_with_leaf_read(approved_root, expected_root, child)` で、同時に保持している [`RootedDir`](../../crates/ruviform-io-file/src/rooted.rs) とルートの実体を照合してから、空でない相対ディレクトリを選ぶ。取得時にファイルやディレクトリを作らない。`expected_root` は照合用で、書込権限を与えない。子にも既知の実体があれば `verify_expected_directory` で照合する。
2. `stage_create_new(leaf, max_bytes)` にポータブルな単一名と正のバイト上限（`i64::MAX` 以下）を渡す。書込みと seek でこの長さを超えられない。`seal` 後の `open_readback` で同じステージの内容を照合できる。最終名への直接書込みは、書込み途中の内容が見えるので使わない。
3. `PublishOptions::new(PublishMode::CreateNew, durability)` の `RequireAtomic` を保ち、表の型と要求を組み合わせて `publish` する。要求を満たせない場合も別の型、弱い同期、パス版への自動切替はしない。Linux で `FileSyncPublishParent` を選んでも `Unsupported` になる。
4. 公開後は `ReadLeafParent::open_regular_leaf` でシンボリックリンクや reparse point をたどらずに開く。長さは開いた通常ファイルで取得し、reader は両ポート破棄後も使える。名前は公開したファイルの同一性や不変性を証明しない。Consumer は長さと内容（全バイト列またはダイジェスト）を独立した期待値と照合し、不一致なら採用しない。

親の移動後も操作対象は保持した実体である。旧パスの別ディレクトリに同じ内容があっても権限は移らない。外部 writer や GC による公開後の変更を排除するには、Consumer 側で別途調停が必要になる。

## 厳密版を Linux に限る理由

[保持親への公開](https://github.com/scarecrow173/ruviform/issues/1760)と[最初の実装](https://github.com/scarecrow173/ruviform/pull/1762)は、読み戻した匿名ファイルそのものを公開し、その親を同期するという条件を定めた。
[同じ親からの読取専用ポート](https://github.com/scarecrow173/ruviform/issues/1784)と[承認ルートからの子の選択](https://github.com/scarecrow173/ruviform/issues/1799)は取得方法を拡張した。従来の `open_selected` は公開専用のままである。

- [Unix の相対操作](../../crates/ruviform-io-file/src/vfs/unix.rs)は、Linux で相対指定された既存の子ディレクトリを [`openat2`](https://man7.org/linux/man-pages/man2/openat2.2.html) の `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV` で一度に解決する。読取では `O_PATH | O_NOFOLLOW` で固定した通常ファイルを `/proc/self/fd` 経由で開き直し、実体を再照合する。`/proc` が使えない場合に親パスを再解決する代替処理はない。
- [Linux の公開処理](../../crates/ruviform-io-file/src/anchored.rs)は `fstatfs` で対象を絞り、`openat(O_TMPFILE)` で作った匿名ファイルを同期する。[`linkat(AT_EMPTY_PATH)`](https://man7.org/linux/man-pages/man2/linkat.2.html) でその FD から保持親の単一名へリンクし、成功後に[同じ親を同期する](https://man7.org/linux/man-pages/man2/fsync.2.html)。匿名ステージの後片付けは FD を閉じるだけで済む。
- tmpfs でも同期呼出しの完了を観測できる。`FileAndDirectorySynced` はこれらの同期操作が完了したという証拠であり、再起動や物理的な電源断の後もデータが残ることまでは保証しない。

### Linux の匿名 FD からリンクできない環境

[Issue #2097](https://github.com/scarecrow173/ruviform/issues/2097) の WSL2 6.6.87.2 では、通常ユーザーが `O_TMPFILE` を作成できても、空の公開元を指定した `linkat` は `ENOENT` で拒否された。この条件では厳密版の公開をサポートしない。[Linux 6.6](https://github.com/torvalds/linux/blob/v6.6/fs/namei.c) の `do_linkat` は `CAP_DAC_READ_SEARCH` を検査する。[Linux 6.12](https://github.com/torvalds/linux/blob/v6.12/fs/namei.c) では FD を開いた時点と現在の資格情報が一致する場合も認める。WSL2 かどうかや capability の有無だけでは判定できない。

`publish` の `Validate` で、オプションを確認した後、ファイル同期の前に `linkat(stage_fd, "", stage_fd, "probe", AT_EMPTY_PATH)` を一度試す。公開元は本番と同じ匿名 FD である。宛先の基準にもこの通常ファイルを指定するので、相対名を作成できず、保持親の削除も結果に影響しない。

- 空の公開元を解決し、宛先で `ENOTDIR` になった場合だけ同期へ進む。リンクの成功を保証するものではない。
- この検査の `ENOENT`、`EPERM`、`EACCES`、`EINVAL`、`ENOSYS`、`EOPNOTSUPP` は現在の実行条件での `Unsupported` とする。特定の権限不足までは断定しない。その他のエラーは `Io` とする。いずれも `NotPublished` で同期の証拠はない。
- 検査後に資格情報が変わることも、保持親が削除されることもある。実際の公開先へのリンクが返した `ENOENT` は権限不足と断定できず、他のリンクエラーと同じく `Indeterminate` とする。

名前付きステージからの rename では匿名性と検証済みの公開元を保証できない。最終名へのコピーは未完成の内容を見せる。`/proc/self/fd` をたどるリンクも、公開元のパス解決が増え、FD から直接リンクする条件を満たさない。いずれにも自動で切り替えない。

## Windows で成立する範囲

[Windows 向けの要件](https://github.com/scarecrow173/ruviform/issues/2020)を[ファイル同期専用の型](https://github.com/scarecrow173/ruviform/pull/2022)に分けた。`PublishParent` の同期要求を緩める必要はない。

### 保持と非置換

[Windows の相対操作](../../crates/ruviform-io-file/src/vfs/windows.rs)は、初回に承認パスが指したディレクトリを選ぶ。以後は [`OBJECT_ATTRIBUTES.RootDirectory`](https://learn.microsoft.com/en-us/windows/win32/api/ntdef/ns-ntdef-_object_attributes) を基準に単一成分を開く。子の取得中はルートと途中のハンドルを `FILE_SHARE_READ` で保持し、`OBJ_DONT_REPARSE`、`FILE_OPEN_REPARSE_POINT` と属性検査で junction などを拒否する。[ボリューム番号とファイル ID](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info) で実体を比較し、各子は同一ボリュームに限る。読取も実際に開いたハンドルで種類と長さを調べる。

[NTFS アダプター](../../crates/ruviform-io-file/src/anchored/windows.rs)はローカルディスク、NTFS、[`FILE_SUPPORTS_HARD_LINKS`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationbyhandlew) を保持ハンドルで確認する。
[`NtCreateFile`](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntcreatefile) に `FILE_CREATE` と共有モード 0 を指定して別名のステージを作り、同じハンドルで検証とファイル同期を行う。最終名が現れるのは [`NtSetInformationFile(FileLinkInformation)`](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntsetinformationfile) がリンクを作る時点である。保持したステージから親ハンドルと単一名を指定し、[`ReplaceIfExists = FALSE`](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_link_information) で既存名を保護する。[ハードリンク](https://learn.microsoft.com/en-us/windows/win32/fileio/hard-links-and-junctions)は同一ボリュームの同じファイルを指すので、公開先へのコピー途中の状態がない。

WDK は `FILE_LINK_INFORMATION` で同じディレクトリを指定する場合に `RootDirectory` を `NULL` と記載する。RF は同じ親でもハンドルを明示しており、この組合せの根拠は後述の NTFS 実測に限る。後片付けは元のハンドルに [POSIX 方式の削除指定](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddk/ns-ntddk-_file_disposition_information_ex)を付け、閉じてそのステージ名だけを外す。名前は作業中に見えることがあり、クラッシュ時には残り得る。

### 適用しない操作と環境

- [Win32 の `FILE_RENAME_INFO`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info) と [WDK の `FILE_RENAME_INFORMATION`](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information) は非置換指定と相対名を記述する。後者は対象ディレクトリハンドルと単一名の組合せを明記する。Win32 での相対 rename と親の差し替え・reparse 挿入との競合は NotRun。リンクの結果は転用しない。[`ReplaceFileW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew) は既存宛先を置換し、[`MoveFileExW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw) はパスを使う。どちらも代替にしない。
- [Windows Server の ReFS 比較表](https://learn.microsoft.com/en-us/windows-server/storage/refs/refs-overview)にはハードリンク対応の記載があり、[`CreateHardLinkW` の対応表](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createhardlinkw)は ReFS を非対応とする。ReFS での相対リンク、非置換競合、元リンクだけの削除は NotRun。RF は能力ビットだけで ReFS を許可しない。
- [`FlushFileBuffers`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers) はファイルのフラッシュと、管理者権限を使うボリュームのフラッシュを記載する。通常権限で保持したディレクトリを同期して、新しい名前の永続化を確認できる根拠には足りない。名前付きステージも厳密版の匿名性を満たさない。従って NTFS の成功は公開前の `FileSynced` までとする。

## macOS で公開を許可しない理由

調査した APFS の公開 API では、ファイル同期だけを要求しても、公開と後片付けの対象を検証済みのステージに限定できない。

[既存の Unix 読取処理](../../crates/ruviform-io-file/src/vfs/unix.rs)には、親 FD から `openat(O_NOFOLLOW | O_NONBLOCK)` で開き、その FD を `fstat` する処理がある。多段の子の取得には [`O_NOFOLLOW_ANY` と `O_RESOLVE_BENEATH`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/open.2#L145-L161) が候補になる。ただし [XNU のマウント走査](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/vfs/vfs_lookup.c#L1778-L1800)は `NOCROSSMOUNT` という別の条件で制御される。終点の `fstatfs` でローカル APFS と確認しても、途中でマウントを越えなかった証明にはならない。

| 操作 | 成立する条件と残る問題 |
|---|---|
| [`renameatx_np`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/rename.2#L97-L158) | 親 FD からの相対名と `RENAME_EXCL` で、[`VOL_CAP_INT_RENAME_EXCL` 対応ボリューム](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/sys/attr.h#L358-L364)の既存宛先を保護できる。`RENAME_NOFOLLOW_ANY` と `RENAME_RESOLVE_BENEATH` を加えても公開元は名前で指定する。 |
| [`linkat`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/link.2#L106-L150) と [`unlinkat`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/unlink.2#L56-L116) | どちらも [親 FD と名前](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/kern/syscalls.master#L725-L751)を使う。[`AT_FDONLY`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/sys/fcntl.h#L209-L217) は `fstatat` 用で、Linux の `linkat(AT_EMPTY_PATH)` には相当しない。[Apple DTS の回答](https://developer.apple.com/forums/thread/850377)も、開いた FD からの直接リンクや同一ユーザーによる名前の差し替え防止を提供していないと説明する。 |
| [`clonefile`・`clonefileat`・`fclonefileat`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/clonefile.2#L75-L190) | 既存宛先を拒否する。XNU はクローン作成に原子性を期待している。`fclonefileat` は公開元 FD を受け取れるが、生成物は別のファイルである。元 FD の同期結果をクローンの `FileSynced` に流用できず、元のステージの安全な片付けも残る。 |
| [`copyfile`](https://github.com/apple-oss-distributions/copyfile/blob/9f91eb6ced021952278816cdc76ad68da8631ccb/copyfile.3#L156-L216) | `COPYFILE_EXCL` は既存宛先を拒否するが、通常コピーの途中を隠す保証はない。`COPYFILE_CLONE` は失敗時にコピーへ移り、`COPYFILE_CLONE_FORCE` でも新しい実体になる。 |
| [`exchangedata`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/exchangedata.2#L124-L134) と `RENAME_SWAP` | 既存の二つの対象を交換する操作は `CreateNew` に使えない。XNU は APFS を `exchangedata` 非対応に挙げている。 |

検証後に `fstatat` でステージ名が A を指すと確認しても、次のシステムコールまでに同一ユーザーの別プロセスがその名前を通常ファイル B に差し替えられる。すると非置換 rename で B を公開したり、取消時の unlink で B を消したりする。事後照合では防げない。`O_EXCL` は作成時だけに効き、[`flock`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/flock.2) は協調する相手にしか効かない。同じ UID が変更できる専用ディレクトリでもこの前提は変わらない。

[ファイルの `fsync` と `F_FULLFSYNC`](https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/bsd/man/man2/fsync.2#L50-L85)、公開後の親 FD への同期は別々に評価する。`fsync` はホストからドライブへ書き出し、`F_FULLFSYNC` はドライブ内部のバッファのフラッシュも要求する。ファイル側の成功だけでは、公開元の同一性やディレクトリエントリの同期を証明しない。協調するプロセスだけを信頼する案や、別実体のコピーを許す案には別途承認が必要である。

## 失敗時の公開状態と同期結果

[公開処理](../../crates/ruviform-io-file/src/staged.rs)は失敗時に [`PublishEffect` と `DurabilityEvidence`](../../crates/ruviform-io-file/src/outcome.rs) を別に返す。対応外の OS やファイルシステムで親の取得を拒否した場合は `FileErrorKind::Unsupported` であり、ステージも公開結果もない。

| 保持親での事象 | 公開結果 | 同期の証拠 |
|---|---|---|
| `Replace`、`BestEffort`、型に合わない同期要求 | `Validate` で `Unsupported`、`NotPublished` | `None` |
| Linux の匿名 FD の事前検査で拒否 | `Validate` で `Unsupported` または `Io`、`NotPublished` | `None` |
| ファイル同期に失敗 | `NotPublished` | `None` |
| 同期後、公開前の準備に失敗 | `NotPublished` | `FileSynced` |
| 最終名へのリンク操作がエラー。既存名との衝突を含む | `Indeterminate`。自動再試行も最終名の削除もしない | ステージの `FileSynced` のみ |
| リンク成功後に厳密版の親同期が失敗 | `DirectorySync` で失敗し、`Published` | `FileSynced` のみ |
| 要求した同期まで完了 | `PublishReceipt` を返す | 厳密版は `FileAndDirectorySynced`、ファイル同期専用は `FileSynced` |

公開前の `abort` はステージだけを片付け、失敗時は復旧ハンドルを返す。未公開の `StagedFile` や `SealedFile` を破棄した場合も後片付けを試みる。公開後にステージの片付けだけが失敗しても公開は取り消さない。`TempState::Retained` や `TempState::Unknown` と [`RecoveryHandle`](../../crates/ruviform-io-file/src/receipt.rs) を確認する。復旧ハンドルを捨てても名前付きステージの削除にはならない。診断パスを使って削除してはならない。

## Synvelis での選択

- [Bounce の新規公開](https://github.com/scarecrow173/synvelis/blob/6405f9718103274f2b4f4dac37909a943fca9486/crates/synvelis-app/src/bounce_copy/publish.rs#L94-L210)（`synvelis#1136`）は Bundle のルートと公開先の `media/blobs/sha256` の実体を照合する。新規作成には `FileAndDirectorySynced` と、最終 WAV の長さと SHA-256 の一致が必要になる。Windows の別契約では足りない。既存ファイルの再利用に今回の同期結果を付けず、公開が不確定なら同じ ticket での再試行と採用を拒む。
- [Freeze](https://github.com/scarecrow173/synvelis/blob/6405f9718103274f2b4f4dac37909a943fca9486/crates/synvelis-app/src/freeze_track.rs#L197-L275)（`synvelis#1046`、`synvelis#1467`）は GC との調停と読戻しを行い、[Library の公開処理](https://github.com/scarecrow173/synvelis/blob/6405f9718103274f2b4f4dac37909a943fca9486/crates/synvelis-library/src/import.rs#L739-L902)を使う。ここでは [パス版 `StagedFile`](../../crates/ruviform-io-file/src/os.rs) への `FileAndDirectorySync` 要求が `Unsupported` かつ `NotPublished` となったときだけ Library が `FileSync` を別途試し、`FileSynced` と `DirectorySync::Unsupported` を明示する。この処理で保持親の保証は得られない。Freeze の利用や移行は RF の設計確定の条件に含めない。

## 検証できた範囲と再評価の条件

[`os_publish`](../../crates/ruviform-io-file/tests/os_publish.rs) の専用テストは通常実行では `#[ignore]` となる。製品コード `257afcba` で別途選択した [Linux の `held_parent` 7 件](https://github.com/scarecrow173/ruviform/actions/runs/51571452886/job/159390924555)と [Windows の `file_sync_parent` 6 件](https://github.com/scarecrow173/ruviform/actions/runs/51571452886/job/159390924324)は Pass。
Linux では取得後に親を移し、旧名に同じ内容のファイルを置いた別の親を用意した。Windows のテストは通常の親移動が共有違反などで拒否される場合も考慮し、別のケースで junction を実際に差し替えている。いずれも旧名が指す別親には公開せず、Windows では別親の同名ステージも残った。
[読取専用の `rooted_read`](../../crates/ruviform-io-file/tests/rooted_read.rs) と [同期失敗・適用不明を注入するテスト](../../crates/ruviform-io-file/src/staged.rs)は、実 OS での保持親公開や電源断の結果には数えない。

macOS の実測は [Issue #2025](https://github.com/scarecrow173/ruviform/issues/2025) に残す。[初回](https://github.com/scarecrow173/ruviform/actions/runs/51650412259/job/159654729056)と[再試行](https://github.com/scarecrow173/ruviform/actions/runs/51652747787/job/159662555183)の `qualify` は実行前にキャンセルされた。これは NotRun であり、API の `Unsupported` とは別の判定である。
対象の macOS で [既存 QA の手順](https://github.com/scarecrow173/ruviform/blob/eefe0918f6f1e5cc574759129b42ed5613ad4f4d/.github/workflows/rf2025-apfs.yml)に従い、所有する空の一時ディレクトリで [APFS の操作比較](https://github.com/scarecrow173/ruviform/blob/eefe0918f6f1e5cc574759129b42ed5613ad4f4d/ci/qa/rf2025_apfs.c)と [製品の取得拒否](https://github.com/scarecrow173/ruviform/blob/eefe0918f6f1e5cc574759129b42ed5613ad4f4d/crates/ruviform-io-file/tests/rf2025_apfs_probe.rs)を分けて実行する。OS・SDK・ローカル APFS を記録し、クローンとハードリンクの inode、既存宛先、ファイルと親の各同期の戻り値・errno、親を取得する 5 つの入口での拒否と無変更を確認する。パス版の成功は対照に限る。

既存の APFS 用 QA は並行差し替えを試さない。対応範囲を広げるときは、Windows と macOS の各対象ボリュームで次の条件を独立に判定する。競合を起こせなかった場合は、OS による拒否と未実施を分けて記録する。

| 所有する一時領域での操作 | 公開 API の戻り値とは別に確認すること |
|---|---|
| 同内容の別親を用意し、取得前のルート違いと取得後の旧名差し替えを分ける。途中の mount、junction、symlink の挿入と、最終名のリンクも試す | 照合時の別実体は `IdentityMismatch`、許可外の探索は拒否。取得後は保持親だけに作用し、別親の最終名と同名ステージの内容・実体が不変 |
| 上限を超える書込みと seek、公開前の取消、検証直後のステージ名の交換を試す。公開直前と片付け直前で別々に止め、交換後に再開する | 最終名に未完成の内容が見えず、別ファイルの公開・削除がない。交換の成否と元ファイルの ID を記録 |
| 既存ファイルとディレクトリへの公開を試す。次に、未使用の同じ宛先に 2 つの writer が異なる内容を同時に公開する | 既存物は不変。未使用の宛先では勝者は 1 件で、敗者は `Indeterminate`。独立した reader で得た長さ・全バイトと保持親の最終物が勝者に一致 |
| ファイル同期失敗、適用したが応答不明、親同期失敗、後片付け失敗を別々に注入する | 最終物とステージの有無、同期順序、公開状態と同期の証拠、復旧ハンドルの作用先を照合。物理耐久性は未測定 |

同一ステージの公開と後片付け、親の保持、非置換、独立した読戻し、ファイル同期をすべて満たせた範囲だけが `FileSyncPublishParent` の拡張候補になる。厳密版にはさらに匿名ステージと、公開後の同一親の同期が必要になる。
