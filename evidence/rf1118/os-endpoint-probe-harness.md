# rf1118 os_endpoint probe harness stabilization（diagnostic-only）

## 目的と範囲

本 evidence は Issue `scarecrow173/ruviform#1118` の diagnostic probe harness 安定化 slice に対応する。対象は `os_endpoint` test harness と `virtual-audio-driver-probe.yml` の `os-endpoint-wiring` stage であり、production timestamp、position、clock、buffer、notification、loopback、driver 挙動は変更していない。timestamp synthesis、clamping、fresh-QPC 置換、oracle 緩和も行っていない。

本 slice は rf#1118 を close しない。backward jump の原因層特定、原因層修正後の連続 `regressions:0`、修正が隠蔽でないことの証明は、後続の production 修正 slice に残る。

## run 46933761457 から特定した harness 上の原因

run [46933761457](https://github.com/scarecrow173/ruviform/actions/runs/46933761457) は workflow 全体では success だったが、`stage-os-endpoint-wiring-windows-2025.txt` では cargo test が exit 3 だった。artifact `virtual-audio-driver-probe-windows-2025-attempt-1` を確認すると、次の順序が読み取れる。

1. `audio_render_timestamp_baseline` が Pass で終わり、baseline RunMetadata だけが emit された。
2. 同じ test process で `audio_virtual_endpoint_round_trip` が始まり、roundtrip の timestamp event log まで出力された。
3. roundtrip の tracerpt は exit 0 で完了し、57 MiB の XML が残った。
4. その後、`os_endpoint: watchdog timeout after 60s — aborting` で process が exit 3 になり、roundtripと MIDI の RunMetadata が生成されなかった。

この watchdog は baseline test の開始時に spawn されたまま test 終了後も生きていた。roundtrip の postprocess 中に baseline 起点の 60 秒へ達したため、roundtrip 自身の hang ではなく test 境界をまたいだ timer の残存で process を終了させた。roundtrip XML が存在し tracerpt log が exit 0 であること、baseline だけが `test audio_render_timestamp_baseline ... ok` まで進んでいることが、この切り分けの根拠である。

同じ artifact では、baseline と roundtrip の両方で `logman.exe query providers` が `command timed out after 20s` になっていた。全件列挙は必要 provider の有無を確認するだけの準備処理に対して重く、各 audio leg の開始前に固定損失を作っていた。この損失自体は exit 3 の直接原因ではないが、watchdog の 60 秒预算を圧迫し、trace 開始を遅らせていた。

## 変更内容

### test-local watchdog

`spawn_watchdog()` は `TestWatchdog` guard を返すようにした。guard は `AtomicBool` の disarm flag を持ち、正常終了でも panic unwind でも `Drop` で解除する。watchdog thread は 60 秒後に flag が残っている場合だけ従来どおり `process::exit(3)` を呼ぶ。`MAX_RUN`、capture 時間、oracle、timestamp classifier は変更していない。

この構造では、test が完了した後に thread が sleep から覚めても flag を見て終了する。逆に test 本体や postprocess が `MAX_RUN` を超えて停止した場合は guard が drop されないため、exit 3 は保持される。unit test `watchdog_guard_disarms_on_drop_and_unwind` で通常 drop と panic unwind の両方を検証した。

### targeted provider discovery

`prepare_providers()` は `logman query providers` の全件列挙をやめ、`require_registered=true` の 3 provider だけを `logman query providers <provider-name>` で確認する。対象は `Microsoft-Windows-Kernel-EventTracing`、`Microsoft-Windows-Audio`、`Microsoft-Windows-KernelStreaming` である。各出力を既存の `*-provider-discovery.txt` に連結して残し、name または GUID を確認できない provider は従来どおり `required provider missing from discovery` で fail-closed する。

手元の Windows host では、3 件の targeted query はいずれも provider name と GUID を含む出力を即座に返し、存在しない名前は name/GUID を含まない出力で失敗した。非対象の classic/WMI/test-only GUID は登録済みを前提にしないため、従来どおり explicit provider list で trace session へ渡す。

### workflow の leg 分離

`os-endpoint-wiring` stage は、3 legs を test filter 付きの独立 cargo invocation で順次実行する。

1. `audio_render_timestamp_baseline`
2. `audio_virtual_endpoint_round_trip`
3. `midi_virtual_endpoint_loopback`

1 leg が非ゼロ exit でも PowerShell は後続 leg を継続し、leg ごとの exit を stage log と stage detail に残す。RunMetadata の収集、repo/sha/level/environment/result validation、fail-closed 集約は 3 件分に拡張した。baseline の expected file `run-metadata-rf1034-audio-virtual-endpoint-render-timestamp-baseline.json` も必須 copy 対象に含めた。

この分離は canonical lane `mise run test-os-endpoint-wiring` を置き換えない。workflow 内の `--nocapture` 補助証拠 invocation だけを leg 単位にしている。

### finish progress line

`BackendOsTraceControl::finish()` は、tracerpt 開始/終了、XML scan 開始/終了、sidecar write 開始/終了を bounded line で stderr に出す。line は `backend_trace_bounded_text` を通し、phase と detail を 160 字以内の安全な文字へ正規化する。XML scanner、tracerpt timeout、metadata-first への再設計は変更していない。

この line は次回 artifact で process がどの postprocess phase にいたかを示す。exit 3 や crash が再発した場合でも、`tracerpt` 完了後か、`xml-scan` 中か、`sidecar-write` 中かを stage log から切り分けられる。

## ローカル検証

OS: Windows 11（x86_64）。対象 host には provisioned virtual endpoint がないため、virtual endpoint legs の結果は `NotRun` であり、provisioned workflow の Pass/Fail ではない。

| command | exit code | result | 備考 |
| --- | ---: | --- | --- |
| `mise run fmt-check` | 0 | Pass | 初回は watchdog test 周辺の余分な空行で Fail、`mise run fmt` 後に再確認 |
| `mise run check ruviform-audio-test` | 0 | Pass | canonical package check |
| `mise run lint ruviform-audio-test` | 0 | Pass | clippy `-D warnings` lane |
| `mise run test ruviform-audio-test` | 0 | Pass | 166 passed / 0 failed / 3 ignored（doctest 3 を含む集計） |
| `mise run test-os-endpoint-wiring` | 0 | Pass（local harness） | 3 tests が harness 終端まで実行。endpoint 未 provisioned のため NotRun |
| `mise exec -- actionlint .github/workflows/virtual-audio-driver-probe.yml` | 0 | Pass | workflow 構文検査 |
| PowerShell parse of extracted `os-endpoint-wiring` script | 0 | Pass | 補助証拠。`System.Management.Automation.Language.Parser` で parse |

workflow と同じ filter 形式の補助検証として、次の 3 件を個別に実行した。いずれも exit 0 で、1 件ずつ `run_metadata`、`run_metadata_path`、`verdict: NotRun` を出した。

- `mise exec -- cargo test -p ruviform-audio-test --test os_endpoint audio_render_timestamp_baseline -- --ignored --test-threads=1 --nocapture`
- `mise exec -- cargo test -p ruviform-audio-test --test os_endpoint audio_virtual_endpoint_round_trip -- --ignored --test-threads=1 --nocapture`
- `mise exec -- cargo test -p ruviform-audio-test --test os_endpoint midi_virtual_endpoint_loopback -- --ignored --test-threads=1 --nocapture`

これらの cargo 実行は workflow 補助証拠と同じ形式を確認するためのものであり、canonical result は mise task の結果である。

## 次回 provisioned artifact の読み方

次回 workflow artifact では、まず `stage-os-endpoint-wiring-windows-2025.txt` で各 leg の `--- leg <label> ---` と `leg <label> exit=<code>` を確認する。baseline、audio、midi の 3 組がそろわない場合は、PowerShell script 自体が途中停止したか、cargo invocation が process 外で kill されたかを疑う。

各 leg の終端では、`run_metadata:`、`run_metadata_path:`、`verdict:` を対応する case id と一緒に確認する。audio roundtrip が exit 3 でも、MIDI leg の metadata が生成されていれば leg 分離は機能している。逆に MIDI metadata がない場合は、MIDI invocation へ到達する前の workflow 問題として切り分ける。

backend trace では、`*_backend_os_trace_finish:` line を phase 順に読む。`tracerpt begin` の後に `tracerpt end` がない場合は tracerpt 周辺、`xml-scan begin` の後に `xml-scan end` がない場合は XML scan 周辺、`sidecar-write begin` の後に `sidecar-write end` がない場合は sidecar write 周辺を調べる。`*-summary.json` がなくても、これらの line と raw ETL/XML、`*-tracerpt-log.txt` で postprocess の到達点を判断できる。

provider discovery では、`*-provider-discovery.txt` が 3 件の targeted queryだけを含むことを確認する。`required provider missing from discovery` が出た場合は、該当 provider の出力に name/GUID がなかったことを意味し、全件列挙の timeout とは区別する。targeted query の失敗は observability blocker であり、driver innocence の証拠ではない。

## 残存する限界

- local host では provisioned endpoint がないため、tracerpt、57 MiB XML scan、sidecar write を実時間で通す regression test は実行していない。provisioned workflow rerun は Coordinator が行う。
- watchdog は test-local にしたが、`MAX_RUN` は変更していない。1 leg 内で tracerpt と XML scan が 60 秒を超える場合は、従来どおり exit 3 になり得る。今回の変更はその制限を緩めず、baseline の timer が別 leg を殺す欠陥だけを除く。
- MIDI leg には従来から watchdog がない。MIDI が最後の leg であるため他 leg の metadata を潰さないが、MIDI 自体が無制限に停止した場合は GitHub Actions 側の timeout に依存する。
- 本 slice は observability の安定化であり、rf#1118 の backward jump 原因層を示すものではない。
