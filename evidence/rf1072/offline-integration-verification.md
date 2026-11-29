# rf#1072 capture provenance — rf#1071 offline integration evidence

Date: 2026-11-30  
OS: Microsoft Windows NT 10.0.26300（Git Bash/MSYS shell、x86_64）  
Branch: `feature/1071-capture-provenance`  
Implementation/docs verification head: `eaa9ef0a833073a6193cc62d5343f0e62cf42e75`  
Scope: rf#1071 offline attestation との語彙統合だけ。rf#1072 全体の residual matrix完了や consumer 採用ではない。これは local validation であり、merge後CIを統合検証証拠として代替しない。

## 判定

canonical lane `mise run test-l1-real-plugin` は exit 0。詳細な13 lane表、初回 host runner artifact failureとretry、raw log参照は `evidence/rf1071/verification.md` と `evidence/rf1071/offline-outcome.json` に記録する。

| integration assertion | result | evidence |
| --- | --- | --- |
| VST3 positive initial state | Pass | `baseline_max_frames_confirmation` outcomeは `Declared/Agreed/VerifiedAgreement/Activated/CoordinatedCapture`、token結果 `ExactEchoConsumed`、capture bytesと `SaveState` oracle一致、`verified_issued=true` |
| CLAP positive initial state | Pass | VST3と同じ provenance/token/byte oracle条件を満たす |
| capture unsupported | Pass as negative | 両ABIの `capture_provenance_negative_matrix` が typed `Unsupported` を観測し、`Verified` 非昇格、`verified_issued=false` |
| byte-only save only | Pass as negative | bridge constructor regressionと両ABI harnessで positive promotionをreject。byte-only saveは state save/restore oracleに留まる |
| `HostStableBoundary` / ad-hoc provenance | Pass as negative | positive offline `Verified` constructorへ昇格しない |
| token reuse/mismatch class | Pass as negative | bridge validationで `token_outcome` mismatch/reuse/stale/expiredを fail-closed reject。real ABIで安全に発生させられない mismatchを fake 成功にしない |
| crash/timeout scaffold | Pass as negative | AC8 legsは弱化せず、capture `Unsupported/NoCapture/ByteOnlySave` と `verified_issued=false` を outcome schema v3へ記録 |

## 残件

rf#1072の consumer更新、Created boundary real ABI capture、echo-mismatch専用fixture leg、expiry実時間legは未対応のまま残す。本 evidenceはそれらの完了宣言ではない。
