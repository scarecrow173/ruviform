# Ruviform

- [POLICIES.md](POLICIES.md) §§1–5, 7: RF の完了に Consumer の採用は不要。Mock は実機・実 ABI の証跡ではない。
- [mise.toml](mise.toml): `mise run check <package>` / `lint` / `test`。公開 enum は [exhaustive_enums](Cargo.toml)、追跡制約は [tracked-doc-paths](ci/check-doc-paths.sh)。
- [RT 契約](docs/adr/realtime-contract-and-verification-policy.md): 解放・ブロッキングも音声スレッドの外へ。[SIMD・unsafe](docs/development-guidelines.md)・[依存方向](docs/designs/ruviform-architecture-design-baseline.md)・[設計判断](docs/adr/README.md)・[検証手順](.agents/skills/verify-ruviform/SKILL.md)。
- `license = "MIT"` は仮置きで、配布許諾ではない。
