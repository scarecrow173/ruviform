# rf#1826 vendored `shared_memory` 0.12.4

Source: crates.io `shared_memory` 0.12.4 (`https://github.com/elast0ny/shared_memory-rs`, upstream commit `8dfa117c7f0bed6a5bf3dfe4a5382bb282b1ecf2`), license `MIT OR Apache-2.0`.

The crate source under `src/` is the upstream 0.12.4 source without its examples, tests, or crate packaging metadata. The only intentional dependency change is the Windows edge: registry `win-sys = "0.3"` is replaced by the sibling path dependency `../win-sys-0.3.1`.

Ruviform previously patched registry `win-sys` only in the workspace root. Cargo does not propagate a dependency workspace's `[patch.crates-io]` table to a git consumer, so consumers still resolved registry `win-sys 0.3.1` and `windows 0.34` through every registry `shared_memory` edge. Making the `ruviform-plugin-host`, `ruviform-plugin-export`, and optional `ruviform-plugin-dock-test` edges consume this vendored crate by path makes the dependency graph itself carry one compatibility replacement.

Do not update this crate independently of the upstream version. If upstream releases a fixed dependency graph, prefer removing this vendor copy and returning to the registry dependency.
