# AccessKit Windows adapter

This is the Windows adapter for [AccessKit](https://accesskit.dev/). It exposes an AccessKit accessibility tree through the UI Automation API.

## Ruviform patch for #2088

The source and normalized manifest come from the crates.io package `accesskit_windows` 0.35.3
(`2cf48dbd04039df6029473f97881c7302010896ff48fa1d967422f312f44a12c` SHA-256).
The license files come from [the corresponding upstream revision](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8).

A UIA call can retain the tree context across HWND destruction. If `ClientToScreen` fails,
the provider now returns `UIA_E_ELEMENTNOTAVAILABLE` for geometry and hit testing.
Remove the workspace patch and this copy when GPUI resolves to a release that handles this failure.
Cargo only applies the patch at the workspace root. Downstream workspaces need their own patch until then.

Run the regression on Windows from the Ruviform root with

```sh
mise exec -- cargo test --manifest-path vendor/accesskit_windows-0.35.3/Cargo.toml --lib provider_geometry_after_window_destruction
```
