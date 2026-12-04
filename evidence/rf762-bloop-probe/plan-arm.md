# BLOOP ARM64 probe plan

Use `probe/bloop-hosted-runner` only. Maximum five ARM runs, one at a
time, with a purpose added here before each push. Only changes to the new
workflow trigger a probe; evidence-only pushes do not. A fatal prerequisite
stops downstream tests. No PR, main push, or self-hosted runner.

## Run 1 — H1' baseline

On `windows-11-arm`, verify actual OS SKU/build and OS/process architecture;
query `midisrv` via SCM and registry, inspect inbox MIDI files, and record
WinMM input/output counts. If absent or disabled, inventory MIDI-related
optional features/capabilities and Windows Update policy; do not install
anything in this run. Decide on an enablement or installation run only after
reviewing this baseline.

Round 1 differs by host OS and architecture; the two x64 runs never got past
the absent inbox service. The requested round-1 verdict file is not present
in this worktree or Git refs; the original workflow and run `46697507275`
logs confirm SCM error 1060 before/after install, Tools exit 0, Transports
exit 1603, and WinMM counts 0/1.

If H1' passes, the candidate packages are the Microsoft `inbox-preview-14`
ARM64 Tools and Transports executables (latest inbox preview in the releases
API). Verify the released SHA-256 and Authenticode status before execution.

## Run 2 — finish H1' and test H2'/H3'

Run 1 (`46706552486`) confirmed the inbox ARM64 service is registered and
Manual (`Start=3`), but the optional `Parameters` subkey assertion aborted
before WinMM enumeration. Treat the absent subkey as expected for the
standalone `midisrv.exe` and finish the baseline. On the same image, record
administrator/session and Developer Mode readback, check the two release
bundles, and try quiet installs with Burn/MSI logs. Only if both succeed
without reboot, start the service and run `midi.exe enum ep --all --verbose`.
Do not create an endpoint in this run.

## Run 3 — H4'/H5', native and emulated

Run 2 (`46706903679`) found WinMM counts 0/1 before install, succeeded with
both quiet bundles and child MSIs, and verified service activation and MIDI
console enumeration. Repeat only the required setup on the fresh VM. Create
one uniquely identified transient BLOOP via the Preview 14 `midi.exe
basic-loopback create` command, with no Settings UI or config-file edits.
Require a same-name WinMM input and output before sending anything. Test
ARM64 natively first, then x64 under emulation. For each architecture, send
Note On, CC, Pitch Bend and Note Off from a separate process once the WinMM
input is started. Compare callback bytes, order and timestamps. Remove the
endpoint and re-enumerate to verify cleanup. This is a direct WinMM smoke
probe, not a run of the Ruviform product tests.

Run 3 passed in both architectures. No further probe was needed; two runs
remain unused. See [verdict-arm.md](verdict-arm.md).
