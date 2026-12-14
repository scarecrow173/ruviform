# ruviform-test

```toml
[dev-dependencies]
ruviform-test = { path = "../ruviform-test", default-features = false, features = ["audio", "ui"] }
```

テスト専用。既定では機能なし。`audio` は既存の検証パイプライン経由で plugin-host にも依存するが、OS endpoint や実 ABI フィクスチャを起動しない。`ui` の Fake は実入力・実描画の証明ではない。製品固有の正解や配布対象は含めない。
