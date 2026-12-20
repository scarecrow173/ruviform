# ruviform-test-support

テスト専用の共有支援クレート。`RUVIFORM_TEST_TMP` が設定されていればテスト fixture の出力基準をそのパスに、未設定または空なら従来どおり OS の一時ディレクトリに解決する。

本番クレートはこのクレートに依存しない。利用側は dev-dependency として `ruviform_test_support::test_tmp_dir()` を呼ぶ。
