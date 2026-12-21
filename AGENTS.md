# Ruviform

- [POLICIES.md](POLICIES.md) §§1–5, 7: RF の完了に Consumer の採用は不要。Mock は実機・実 ABI の証跡ではない。
- PR 作成・push 前に `mise run preflight` を実行する。
- [mise.toml](mise.toml): `mise run check <package>` / `lint` / `test`。公開 enum は [exhaustive_enums](Cargo.toml)、追跡制約は [tracked-doc-paths](ci/check-doc-paths.sh)。
- [設計の判断](docs/development-guidelines.md)・[検証境界](docs/specs/formal-verification.md)・[検証手順](.agents/skills/verify-ruviform/SKILL.md)。
- `license = "MIT"` は仮置きで、配布許諾ではない。
