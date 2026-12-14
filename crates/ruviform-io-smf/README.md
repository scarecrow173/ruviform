# ruviform-io-smf

非 RT の [SMF 入出力](src/lib.rs)。`parse_smf(bytes, limits)` で上限を明示し、`score()` からトラック内の絶対 tick を読む。Format 2 もトラックを統合しない。

- 原本を残すなら `encode_smf` の `Mode::Original`、正規化なら `Mode::Canonical`。
- 編集は `into_editable()` で原本経路を消費し、`encode_edited` で出力する。[保存の試験](tests/format2_preserve.rs)
