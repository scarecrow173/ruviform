# ruviform-test-support

テスト専用の共有支援クレート。`RUVIFORM_TEST_TMP` が設定されていればテスト fixture の出力基準をそのパスに、未設定または空なら従来どおり OS の一時ディレクトリに解決し、解決した root を `create_dir_all` で作成する。

mise の test/bench lane は `--test-tmp <dir>` を絶対パスに正規化してから `RUVIFORM_TEST_TMP` に export する。相対パスはリポジトリ root 基準である。直接 `cargo test` を実行するときは、test binary のカレントディレクトリが package root になるため、環境変数には絶対パスを使う。Windows の絶対パスに `/` が含まれていても、外部コマンドを使う fixture が扱えるよう native separator に揃える。

本番クレートはこのクレートに依存しない。利用側は dev-dependency として `ruviform_test_support::test_tmp_dir()` を呼ぶ。
