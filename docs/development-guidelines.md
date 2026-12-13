# 開発時の判断

- [リアルタイム契約](adr/realtime-contract-and-verification-policy.md)は API ごとに判断する。入出力、ロック保持時間、無制限リトライはテスト合格だけでは有界性を示せない。
- SIMD はスカラー参照とのビット一致または許容 ULP をカーネルごとに決める。`unsafe` が不可避なら局所化し、SAFETY に前提を書く。
- [レイヤー境界](designs/ruviform-architecture-design-baseline.md)・[共有基盤の責務](designs/shared-foundations-and-modularization-policy.md)に沿い、製品固有の意味や OS ハンドルを共通の公開型へ漏らさない。新しい依存や feature は必要性、保守状況、ライセンス、依存木への影響を判断する。
