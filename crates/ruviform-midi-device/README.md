# ruviform-midi-device

Use [`backend()`](src/system.rs) to enumerate MIDI inputs and outputs outside
the audio callback. On Windows this selects WinMM. On macOS and Linux,
enumeration returns `DeviceError::Unsupported`, not an empty list of ports.
See the [input and output example](src/lib.rs) for the two port traits.

The [`windows-midi-services` feature](Cargo.toml) does not change that default.
The [Windows MIDI Services adapter](src/wms.rs) is for **isolated virtual
loopback pairs**. Discovery does not open ports. On a non-RT MTA control
thread, select a pair and call [`qualify_isolated`](src/wms/native.rs)
before connecting other clients. It sends test traffic in both directions.
Only the connections that passed qualification are exposed as ports.

## Manual verification

`mise run test-midi-real-device` runs the ignored WinMM and bridge tests,
including the loopback verifier. An [input test](tests/ports.rs) can exit
without a device. Check what actually ran before claiming hardware coverage.
This lane does not certify Windows MIDI Services.
