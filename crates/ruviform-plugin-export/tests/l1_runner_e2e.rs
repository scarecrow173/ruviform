//! Spawn E2E for the reference L1 runner `ruviform-plugin-l1-runner`
//! (`CARGO_BIN_EXE_*` — stays inside this crate; no cross-package bin
//! resolution).
//!
//! The test plays the *minimal host*: it creates the shared-memory
//! segments, writes the `[header][in-slots][out-slots]` layout, spawns
//! the runner bare (wire v2 takes no argv), speaks the wire protocol
//! over the child's stdio and verifies the full contract — `Hello` →
//! child-scoped `Scan` → `CreateInstance` (registry mint) → lifecycle
//! commands on the instance envelope → shm block processing (gain
//! correctness) → state round-trip → `DestroyInstance` → `Shutdown`
//! exit(0) — plus the defined rejections (argv usage, bad/mismatched
//! segment on `CreateInstance`, illegal `BlockIn`/`Command`
//! transitions, dead/duplicate/full registry handles, plugin panic).
//!
//! The byte layout comes from `ruviform_plugin_core::wire::shm` — the
//! authoritative wire-side definition the runner's `src/shm.rs` and
//! the proxy's `l1/shm.rs` consume; this minimal host is a third
//! consumer, so all three sides agree by construction.

use std::io::BufReader;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use ruviform_audio_core::SampleRate;
use ruviform_media_core::{
    MediaTime, MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey, TimeBase, TransportStatus,
};
use ruviform_plugin_core::wire::{self, Command as WireCommand, Message, Reply as WireReply, shm};
#[cfg(windows)]
use ruviform_plugin_core::{DirtyNotice, LifecycleError, LifecycleEvent};
use ruviform_plugin_core::{
    Event, EventKind, GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind,
    GuiSize, HostError, LifecycleState, ParamEvent, ParamId, ParamValue,
    ParameterEnumerationStatus, ParentLease, PluginDescriptor, ProcessConfig, ProcessStatus,
    StateCaptureContext, StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance,
    StateCaptureScope, StateCaptureToken, TransportInfo,
};
use shared_memory::{Shmem, ShmemConf};

const RUNNER: &str = env!("CARGO_BIN_EXE_ruviform-plugin-l1-runner");
const GAIN_ID: &str = "dev.ruviform.mock.gain";
const PANIC_ID: &str = "dev.ruviform.mock.panic";
const UNDERWRITE_ID: &str = "dev.ruviform.mock.underwrite";
const GUI_ID: &str = "dev.ruviform.mock.gui";
const GAIN_WRONG_ECHO_ENV: &str = "RUVIFORM_GAIN_CAPTURE_WRONG_ECHO";

const GAIN_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.gain",
    name: "Gain",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["audio-effect"],
};

const TIMEOUT: Duration = Duration::from_secs(15);

// --- shm layout (ruviform_plugin_core::wire::shm) -----------------

const IN_DEPTH: u32 = 3;
const OUT_DEPTH: u32 = 3;
const IN_OFF: usize = shm::IN_SLOTS_OFF;
const OUT_OFF: usize = shm::out_slots_off(IN_DEPTH);

// --- minimal host ---------------------------------------------------

/// A spawned runner child: stdin handle plus a background reader
/// thread that demuxes child→parent frames onto a channel so the test
/// can wait with a timeout instead of hanging on a dead child.
struct MiniHost {
    child: Child,
    /// `Option` so a test can drop the control channel to simulate a
    /// clean stdin EOF.
    stdin: Option<ChildStdin>,
    inbound: Receiver<Result<Message, String>>,
    /// Next command-envelope seq — block doorbells keep their own raw
    /// seq space (the runner echoes a doorbell seq verbatim).
    next_seq: u64,
}

impl MiniHost {
    fn spawn(args: &[&str]) -> Self {
        Self::spawn_with_env(args, &[])
    }

    /// Spawn with extra environment — the `descriptor()`/`create()`
    /// panic fixtures are gated on `RUVIFORM_PANIC_DESCRIPTOR` /
    /// `RUVIFORM_PANIC_CREATE`.
    fn spawn_with_env(args: &[&str], env: &[(&str, &str)]) -> Self {
        Self::spawn_program_with_env(std::ffi::OsStr::new(RUNNER), args, env)
    }

    /// Spawns an explicitly named runner binary — the rf#1736 real-ABI
    /// fixture lanes reuse this same minimal host against the already
    /// built VST3/CLAP test-runner artifacts without adding a package
    /// dependency edge back into this crate.
    fn spawn_program_with_env(
        program: &std::ffi::OsStr,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Self {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("spawn ruviform-plugin-l1-runner");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut frame_buf = Vec::new();
            loop {
                match wire::read_message(&mut reader, &mut frame_buf) {
                    Ok(message) => {
                        if tx.send(Ok(message)).is_err() {
                            return;
                        }
                    }
                    Err(reason) => {
                        let _ = tx.send(Err(reason.to_string()));
                        return;
                    }
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            inbound: rx,
            next_seq: 0,
        }
    }

    /// Spawns the reference runner — wire v2 is spawned bare: plugin
    /// selection and the shm key ride the `CreateInstance` payload.
    fn spawn_runner() -> Self {
        Self::spawn(&[])
    }

    fn send(&mut self, message: &Message) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        wire::write_message(stdin, message, &mut Vec::new()).expect("write child stdin");
    }

    /// Sends one `Command` envelope and waits for the echo-attributed
    /// `Reply` — `instance` is `WIRE_INSTANCE_NONE` for `Scan`, the
    /// live handle for everything else.
    fn command(&mut self, instance: u32, cmd: WireCommand) -> Result<WireReply, HostError> {
        let seq = self.send_command(instance, cmd);
        self.recv_reply(seq, instance)
    }

    /// Sends one `Command` envelope without waiting for its reply —
    /// the wedged-hook fixture needs a no-reply assert, not a hang.
    /// Returns the seq the reply would echo.
    fn send_command(&mut self, instance: u32, cmd: WireCommand) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.send(&Message::Command { seq, instance, cmd });
        seq
    }

    /// Child-scoped `Scan` — the only verb stamped
    /// [`wire::WIRE_INSTANCE_NONE`].
    fn scan(&mut self) -> Result<WireReply, HostError> {
        self.command(wire::WIRE_INSTANCE_NONE, WireCommand::Scan)
    }

    /// `CreateInstance` minting `instance` for `plugin_id` on the
    /// segment `key` at the standard depths.
    fn create_instance(
        &mut self,
        instance: u32,
        plugin_id: &str,
        key: &str,
    ) -> Result<WireReply, HostError> {
        self.create_instance_depths(instance, plugin_id, key, IN_DEPTH, OUT_DEPTH)
    }

    /// `CreateInstance` with explicit declared depths — the
    /// depth-mismatch fixture overrides them against the header.
    fn create_instance_depths(
        &mut self,
        instance: u32,
        plugin_id: &str,
        key: &str,
        in_depth: u32,
        out_depth: u32,
    ) -> Result<WireReply, HostError> {
        self.command(
            instance,
            WireCommand::CreateInstance {
                plugin_id: plugin_id.to_owned(),
                shm_key: key.to_owned(),
                in_depth,
                out_depth,
            },
        )
    }

    /// One `BlockIn` doorbell for `instance` — block seqs are the raw
    /// slot space the runner echoes verbatim.
    fn block_in(&mut self, seq: u64, instance: u32) {
        self.send(&Message::BlockIn { seq, instance });
    }

    fn recv(&self) -> Message {
        self.inbound
            .recv_timeout(TIMEOUT)
            .expect("timed out waiting for a child frame")
            .unwrap_or_else(|reason| panic!("child stream failed: {reason}"))
    }

    /// Receives the next frame, asserting it is a `Reply` for `seq`
    /// echoing `instance` (the v2 attribution contract — the reply's
    /// envelope copies the command's verbatim).
    fn recv_reply(&self, seq: u64, instance: u32) -> Result<WireReply, HostError> {
        match self.recv() {
            Message::Reply {
                seq: got,
                instance: got_instance,
                result,
            } => {
                assert_eq!(got, seq, "reply seq mismatch");
                assert_eq!(
                    got_instance, instance,
                    "reply instance must echo the command envelope"
                );
                result
            }
            other => panic!("expected Reply for seq {seq} instance {instance}, got {other:?}"),
        }
    }

    /// `Hello` must be the first frame, at `WIRE_VERSION`. Every audio
    /// runner advertises the wire-v11 state-capture and wire-v12
    /// provenance-query mechanism bits; on Windows it also advertises the
    /// verified GUI-floating and direct docked-attach mechanism bits.
    /// No bit claims per-instance plugin support.
    fn expect_hello(&self) {
        match self.recv() {
            Message::Hello {
                version,
                capabilities,
            } => {
                assert_eq!(version, wire::WIRE_VERSION, "Hello wire version");
                #[cfg(windows)]
                assert_eq!(
                    capabilities, 0x7f,
                    "Windows independent owner and GUI mechanisms"
                );
                #[cfg(target_os = "linux")]
                assert_eq!(
                    capabilities, 0x6e,
                    "Linux independent owner and no GUI bits"
                );
                #[cfg(not(any(windows, target_os = "linux")))]
                assert_eq!(capabilities, 0x2e, "no independent owner or GUI mechanism");
            }
            other => panic!("expected Hello, got {other:?}"),
        }
    }

    /// Waits for the child to exit within `TIMEOUT`; kills + panics
    /// on timeout so the test can never hang.
    fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            if Instant::now() > deadline {
                let _ = self.child.kill();
                panic!("child did not exit within {TIMEOUT:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The descriptor `Scan` must report — field-equality against the
/// spec-side descriptor like the real handshake.
fn expect_scanned(reply: Result<WireReply, HostError>) -> Vec<wire::Descriptor> {
    match reply {
        Ok(WireReply::Scanned(descriptors)) => descriptors,
        other => panic!("expected Scanned, got {other:?}"),
    }
}

/// Asserts the child still serves commands — the "alive after a
/// defined rejection" oracle the v2 registry contract pins.
fn assert_alive(host: &mut MiniHost) {
    let descriptors = expect_scanned(host.scan());
    assert_eq!(descriptors.len(), 5, "Scan must still enumerate factories");
}

/// Rings the assertions on one `BlockDone`: `seq` and `instance`
/// echo the doorbell verbatim. Returns the block's `ProcessResult`.
fn expect_block_done(
    host: &mut MiniHost,
    seq: u64,
    instance: u32,
) -> ruviform_plugin_core::ProcessResult {
    match host.recv() {
        Message::BlockDone {
            seq: got,
            instance: got_instance,
            result,
        } => {
            assert_eq!(got, seq);
            assert_eq!(got_instance, instance, "BlockDone must echo the instance");
            result
        }
        other => panic!("expected BlockDone for seq {seq} instance {instance}, got {other:?}"),
    }
}

// --- minimal host shm side -------------------------------------------

fn unique_key(tag: &str) -> String {
    // macOS `shm_open` caps the name at `PSHMNAMLEN` (~30 bytes
    // including the leading `/`; the production key hit the same
    // limit in Issue #207). Keep the test key ≤ 30 under any pid
    // width — `ENAMETOOLONG` then can never fire (Issue #220).
    let key = format!("/rvpe-{}-{tag}", std::process::id());
    assert!(
        key.len() <= 30,
        "shm test key exceeds macOS name limit: {key}"
    );
    key
}

/// Creates the segment at the standard depths and writes the
/// canonical header.
fn create_segment(key: &str) -> Shmem {
    create_segment_with(
        key,
        IN_DEPTH,
        OUT_DEPTH,
        shm::MAGIC,
        u32::from(wire::WIRE_VERSION),
    )
}

/// Creates a segment at arbitrary depths — the `InstanceLimit`
/// fixture uses depth-1 rings so 64 instances stay cheap.
fn create_segment_depths(key: &str, in_depth: u32, out_depth: u32) -> Shmem {
    create_segment_with(
        key,
        in_depth,
        out_depth,
        shm::MAGIC,
        u32::from(wire::WIRE_VERSION),
    )
}

/// Creates a segment whose header carries the given `magic` and
/// `wire_version` — header-corruption tests override one field at a
/// time against otherwise-valid values.
fn create_segment_with(
    key: &str,
    in_depth: u32,
    out_depth: u32,
    magic: u32,
    wire_version: u32,
) -> Shmem {
    let mut mem = ShmemConf::new()
        .os_id(key)
        .size(shm::segment_len(in_depth, out_depth))
        .create()
        .expect("create shared-memory segment");
    let bytes = segment_bytes_mut(&mut mem);
    put_u32(bytes, shm::OFF_MAGIC, magic);
    put_u32(bytes, shm::OFF_WIRE_VERSION, wire_version);
    put_u32(bytes, shm::OFF_IN_DEPTH, in_depth);
    put_u32(bytes, shm::OFF_OUT_DEPTH, out_depth);
    put_u32(
        bytes,
        shm::OFF_SLOT_BYTES,
        u32::try_from(shm::SLOT_BYTES).expect("slot size fits u32"),
    );
    put_u32(
        bytes,
        shm::OFF_IN_OFF,
        u32::try_from(shm::IN_SLOTS_OFF).expect("in offset fits u32"),
    );
    put_u32(
        bytes,
        shm::OFF_OUT_OFF,
        u32::try_from(shm::out_slots_off(in_depth)).expect("out offset fits u32"),
    );
    mem
}

/// Writes an in-slot for doorbell `seq`: scalars, optional wire
/// transport, wire events and planar LE `f32` samples
/// (`samples[channel][frame]`).
#[allow(clippy::too_many_arguments)]
fn write_in_slot(
    mem: &mut Shmem,
    seq: u64,
    frames: u32,
    channels: u32,
    events: &[Event],
    transport: Option<&TransportInfo>,
    samples: &[Vec<f32>],
) {
    let index = usize::try_from(seq % u64::from(IN_DEPTH)).unwrap();
    let start = IN_OFF + index * shm::SLOT_BYTES;
    let slot = &mut segment_bytes_mut(mem)[start..start + shm::SLOT_BYTES];
    put_u64(slot, shm::SLOT_OFF_SEQ, seq);
    put_u32(slot, shm::SLOT_OFF_FRAMES, frames);
    put_u32(slot, shm::SLOT_OFF_CHANNELS, channels);
    put_u32(
        slot,
        shm::SLOT_OFF_EVENT_COUNT,
        u32::try_from(events.len()).expect("event count fits u32"),
    );
    put_u32(
        slot,
        shm::SLOT_OFF_FLAGS,
        if transport.is_some() {
            shm::FLAG_TRANSPORT
        } else {
            0
        },
    );
    slot[shm::TRANSPORT_OFF..shm::TRANSPORT_OFF + shm::TRANSPORT_LEN].fill(0);
    if let Some(info) = transport {
        let mut encoded = Vec::new();
        wire::encode_transport(info, &mut encoded).expect("transport encodes");
        slot[shm::TRANSPORT_OFF..shm::TRANSPORT_OFF + encoded.len()].copy_from_slice(&encoded);
    }
    slot[shm::RESULT_OFF..shm::RESULT_OFF + shm::RESULT_LEN].fill(0);
    let mut encoded = Vec::new();
    for event in events {
        wire::encode_event(event, &mut encoded);
    }
    slot[shm::EVENTS_OFF..shm::EVENTS_OFF + encoded.len()].copy_from_slice(&encoded);
    for (channel, channel_samples) in samples.iter().enumerate() {
        let base = shm::SAMPLES_OFF + channel * shm::SAMPLE_STRIDE;
        for (frame, &sample) in channel_samples.iter().enumerate() {
            slot[base + frame * 4..base + frame * 4 + 4].copy_from_slice(&sample.to_le_bytes());
        }
    }
}

/// Reads back the out-slot for doorbell `seq`:
/// `(frames, channels, result, samples[channel][frame])`.
fn read_out_slot(
    mem: &Shmem,
    seq: u64,
) -> (u32, u32, ruviform_plugin_core::ProcessResult, Vec<Vec<f32>>) {
    let index = usize::try_from(seq % u64::from(OUT_DEPTH)).unwrap();
    let start = OUT_OFF + index * shm::SLOT_BYTES;
    let slot = &segment_bytes(mem)[start..start + shm::SLOT_BYTES];
    assert_eq!(
        get_u64(slot, shm::SLOT_OFF_SEQ),
        seq,
        "out-slot seq must echo the doorbell"
    );
    let frames = get_u32(slot, shm::SLOT_OFF_FRAMES);
    let channels = get_u32(slot, shm::SLOT_OFF_CHANNELS);
    let result = wire::decode_process_result(&mut wire::Reader::new(
        &slot[shm::RESULT_OFF..shm::RESULT_OFF + shm::RESULT_LEN],
    ))
    .expect("out-slot result decodes");
    let mut samples = Vec::with_capacity(channels as usize);
    for channel in 0..channels as usize {
        let base = shm::SAMPLES_OFF + channel * shm::SAMPLE_STRIDE;
        let mut data = Vec::with_capacity(frames as usize);
        for frame in 0..frames as usize {
            data.push(f32::from_le_bytes(
                slot[base + frame * 4..base + frame * 4 + 4]
                    .try_into()
                    .expect("f32 is 4 bytes"),
            ));
        }
        samples.push(data);
    }
    (frames, channels, result, samples)
}

/// The segment as bytes — test side of the host.
///
/// SAFETY: the test owns the segment; the child only touches a slot
/// between its `BlockIn` doorbell and the matching `BlockDone` (strict
/// alternation), and the header/in-slot writes happen before the
/// doorbell is sent. No other handle writes the region while this
/// slice is live.
#[expect(unsafe_code)]
fn segment_bytes(mem: &Shmem) -> &[u8] {
    unsafe { mem.as_slice() }
}

/// SAFETY: see `segment_bytes` — additionally the test writes only
/// slots the child is not currently processing (in-slots before their
/// doorbell), so no concurrent access exists.
#[expect(unsafe_code)]
fn segment_bytes_mut(mem: &mut Shmem) -> &mut [u8] {
    unsafe { mem.as_slice_mut() }
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("u32 field"))
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("u64 field"))
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

// --- E2E -------------------------------------------------------------

/// Happy path: `Hello` → `Scan` (descriptor field-equality,
/// `WIRE_INSTANCE_NONE` echo) → `CreateInstance` → `Initialize` →
/// `Activate` → `StartProcessing` → shm block processing with a param
/// event (gain correctness) → `SaveState`/`RestoreState` round-trip →
/// `StopProcessing` → `Deactivate` → `DestroyInstance` → `Shutdown` →
/// exit(0).
#[test]
fn e2e_happy_path() {
    let key = unique_key("happy");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();

    host.expect_hello();

    // Scan reports all built-in factories; the gain descriptor must
    // be field-equivalent to the spec-side descriptor. The reply
    // echoes `WIRE_INSTANCE_NONE` (asserted inside `command`).
    let descriptors = expect_scanned(host.scan());
    let gain = descriptors
        .iter()
        .find(|d| d.id == GAIN_ID)
        .expect("gain descriptor scanned");
    assert!(
        gain.matches(&GAIN_DESCRIPTOR),
        "scanned descriptor must be field-equivalent"
    );

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GAIN_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    // Block 0: 2ch × 4 frames + a gain event (normalized 0.75 → plain
    // 1.5) + a Playing transport snapshot.
    let inputs = [
        vec![1.0_f32, -1.0, 0.5, -0.5],
        vec![0.25_f32, -0.25, 2.0, -2.0],
    ];
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.75).unwrap(),
        }),
    )];
    let transport = TransportInfo::new(
        TransportStatus::Playing,
        MediaTime::new(0, TimeBase::sample_rate(48_000).unwrap()),
    );
    write_in_slot(&mut segment, 0, 4, 2, &events, Some(&transport), &inputs);
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    host.block_in(0, instance);
    assert_eq!(
        expect_block_done(&mut host, 0, instance).status,
        ProcessStatus::Continue
    );
    std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
    let (frames, channels, _result, samples) = read_out_slot(&segment, 0);
    assert_eq!((frames, channels), (4, 2));
    assert_eq!(samples[0], [1.5, -1.5, 0.75, -0.75]);
    assert_eq!(samples[1], [0.375, -0.375, 3.0, -3.0]);

    // Block 1: no events — the applied gain (1.5) persists.
    write_in_slot(&mut segment, 1, 4, 2, &[], None, &inputs);
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    host.block_in(1, instance);
    assert_eq!(
        expect_block_done(&mut host, 1, instance).status,
        ProcessStatus::Continue
    );
    std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
    let (_, _, _, samples) = read_out_slot(&segment, 1);
    assert_eq!(samples[0], [1.5, -1.5, 0.75, -0.75]);

    // State round-trip: save the gain, restore it after another value.
    let state = match host.command(instance, WireCommand::SaveState) {
        Ok(WireReply::State { bytes }) => bytes,
        other => panic!("expected State, got {other:?}"),
    };
    assert_eq!(
        host.command(instance, WireCommand::RestoreState { bytes: state }),
        Ok(WireReply::Ok)
    );
    // Malformed state is a defined rejection, not a crash.
    assert_eq!(
        host.command(
            instance,
            WireCommand::RestoreState {
                bytes: vec![0xDE; 3],
            },
        ),
        Err(HostError::PluginFailed)
    );

    assert_eq!(
        host.command(instance, WireCommand::StopProcessing),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Deactivate),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// Wire v13 snapshot query/refresh E2E: the runner publishes the
/// instance's initial post-attach table, query repeats the immutable
/// status without scanning, and an explicit refresh advances only the
/// enumeration revision when the capability-relevant fingerprint is
/// unchanged.
#[test]
fn e2e_parameter_snapshot_roundtrip_and_refresh() {
    let key = unique_key("params");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GAIN_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    let initial = match host.command(instance, WireCommand::GetParameterSnapshot) {
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        }) => snapshot,
        other => panic!("expected current ParameterSnapshot, got {other:?}"),
    };
    assert_eq!(initial.generation().get(), 1);
    assert_eq!(initial.enumeration_revision(), 1);
    assert_eq!(initial.params().len(), 1);
    let row = &initial.params()[0];
    assert_eq!(row.id, ParamId(0));
    assert_eq!(row.name, "Gain");
    assert_eq!(row.unit, "");
    assert_eq!(row.min_value, 0.0);
    assert_eq!(row.max_value, 2.0);
    assert_eq!(row.default_value, 1.0);
    assert_eq!(row.flags, ruviform_plugin_core::ParamFlags::AUTOMATABLE);

    assert_eq!(
        host.command(instance, WireCommand::GetParameterSnapshot),
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(initial.clone()),
        }),
        "a repeated query must return the same immutable registry state"
    );

    let refreshed = match host.command(instance, WireCommand::ReenumerateParameters) {
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        }) => snapshot,
        other => panic!("expected refreshed ParameterSnapshot, got {other:?}"),
    };
    assert_eq!(refreshed.generation(), initial.generation());
    assert_eq!(refreshed.enumeration_revision(), 2);
    assert_eq!(refreshed.params(), initial.params());
    assert_eq!(
        host.command(instance, WireCommand::GetParameterSnapshot),
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(refreshed),
        })
    );

    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// Issues `BeginStateCapture` and returns the agreement context —
/// any other reply is a test failure.
fn begin_state_capture(host: &mut MiniHost, instance: u32) -> StateCaptureContext {
    match host.command(instance, WireCommand::BeginStateCapture) {
        Ok(WireReply::StateCaptureAgreement { context }) => context,
        other => panic!("expected StateCaptureAgreement, got {other:?}"),
    }
}

/// Issues `CaptureState` and returns the outcome — any error or other
/// reply kind is a test failure.
fn capture_state(
    host: &mut MiniHost,
    instance: u32,
    mode: StateCaptureMode,
) -> StateCaptureOutcome {
    match host.command(instance, WireCommand::CaptureState { mode }) {
        Ok(WireReply::CapturedState { outcome }) => outcome,
        other => panic!("expected CapturedState, got {other:?}"),
    }
}

/// Spawns one child with two gain instances and one capability-less
/// underwrite instance. The returned segments must stay alive for the
/// child's lifetime.
fn spawn_capture_matrix() -> (MiniHost, Shmem, Shmem, Shmem) {
    let key0 = unique_key("capture-a");
    let key1 = unique_key("capture-b");
    let key2 = unique_key("capture-c");
    let segment0 = create_segment(&key0);
    let segment1 = create_segment(&key1);
    let segment2 = create_segment(&key2);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    assert_eq!(host.create_instance(0, GAIN_ID, &key0), Ok(WireReply::Ok));
    assert_eq!(host.create_instance(1, GAIN_ID, &key1), Ok(WireReply::Ok));
    assert_eq!(
        host.create_instance(2, UNDERWRITE_ID, &key2),
        Ok(WireReply::Ok)
    );
    (host, segment0, segment1, segment2)
}

fn capture_agreed(
    host: &mut MiniHost,
    instance: u32,
    token: StateCaptureToken,
) -> Result<WireReply, HostError> {
    host.command(
        instance,
        WireCommand::CaptureState {
            mode: StateCaptureMode::Agreed { token },
        },
    )
}

/// Positive exact echo at the Created stable boundary, plus the
/// single-use rejection of the same token. Returns the `RFG1` state
/// bytes for later provenance and invalidation comparisons.
fn assert_positive_exact_echo_and_single_use(host: &mut MiniHost, instance: u32) -> Vec<u8> {
    let context = begin_state_capture(host, instance);
    assert_eq!(context.boundary(), LifecycleState::Created);
    let outcome = capture_state(
        host,
        instance,
        StateCaptureMode::Agreed {
            token: context.token(),
        },
    );
    let saved = match host.command(instance, WireCommand::SaveState) {
        Ok(WireReply::State { bytes }) => bytes,
        other => panic!("expected State, got {other:?}"),
    };
    assert_eq!(outcome.bytes, saved);
    assert_eq!(&outcome.bytes[..4], b"RFG1");
    assert_eq!(outcome.bytes.len(), 8);
    assert_eq!(
        outcome.provenance,
        StateCaptureProvenance::VerifiedAgreement {
            token: context.token(),
            lifecycle: LifecycleState::Created,
        }
    );
    assert_eq!(
        capture_agreed(host, instance, context.token()),
        Err(HostError::InvalidValue),
        "a successful agreed capture must consume its token"
    );
    saved
}

/// An unknown token fails closed and invalidates the valid pending
/// candidate, so that candidate is stale on the next attempt.
fn assert_unknown_token_fail_closed(host: &mut MiniHost, instance: u32) {
    let pending = begin_state_capture(host, instance);
    let unknown = StateCaptureToken::new(
        pending.token().generation(),
        pending.token().nonce().wrapping_add(1),
        StateCaptureScope::InstanceState,
        pending.token().expires_at_ticks(),
    );
    assert_eq!(
        capture_agreed(host, instance, unknown),
        Err(HostError::InvalidValue)
    );
    assert_eq!(
        capture_agreed(host, instance, pending.token()),
        Err(HostError::InvalidValue),
        "fail-closed unknown-token validation must invalidate the pending candidate"
    );
}

/// Tokens do not cross instances: the foreign issuer rejects the
/// owner's token while the owner's issuer still accepts it once.
fn assert_tokens_are_instance_scoped(host: &mut MiniHost, owner: u32, foreign: u32) {
    let context = begin_state_capture(host, owner);
    assert_eq!(
        capture_agreed(host, foreign, context.token()),
        Err(HostError::InvalidValue)
    );
    let outcome = capture_state(
        host,
        owner,
        StateCaptureMode::Agreed {
            token: context.token(),
        },
    );
    assert!(matches!(
        outcome.provenance,
        StateCaptureProvenance::VerifiedAgreement { .. }
    ));
}

/// A host-mediated restore invalidates the outstanding agreement
/// before the restore hook runs.
fn assert_restore_invalidates_agreement(host: &mut MiniHost, instance: u32, saved: &[u8]) {
    let context = begin_state_capture(host, instance);
    assert_eq!(
        host.command(
            instance,
            WireCommand::RestoreState {
                bytes: saved.to_vec(),
            },
        ),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        capture_agreed(host, instance, context.token()),
        Err(HostError::InvalidValue),
        "restore must make the pre-restore token stale"
    );
}

fn assert_adhoc_stable_boundary(host: &mut MiniHost, instance: u32, saved: &[u8]) {
    let outcome = capture_state(host, instance, StateCaptureMode::AdHoc);
    assert_eq!(outcome.bytes, saved);
    assert_eq!(
        outcome.provenance,
        StateCaptureProvenance::HostStableBoundary {
            lifecycle: LifecycleState::Created,
        }
    );
}

/// Processing is not an agreement boundary. `StartProcessing` also
/// invalidates the agreement minted while Activated, and ad-hoc byte
/// capture during Processing remains honestly Unverified.
fn assert_processing_boundary_and_provenance(host: &mut MiniHost, instance: u32, saved: &[u8]) {
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    let context = begin_state_capture(host, instance);
    assert_eq!(context.boundary(), LifecycleState::Activated);
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        capture_agreed(host, instance, context.token()),
        Err(HostError::InvalidValue)
    );
    assert_eq!(
        host.command(instance, WireCommand::BeginStateCapture),
        Err(HostError::InvalidValue),
        "begin during Processing must fail closed"
    );
    let outcome = capture_state(host, instance, StateCaptureMode::AdHoc);
    assert_eq!(outcome.bytes, saved);
    assert_eq!(
        outcome.provenance,
        StateCaptureProvenance::Unverified {
            lifecycle: LifecycleState::Processing,
        }
    );
}

fn shutdown_capture_matrix(host: &mut MiniHost) {
    for instance in [0, 1, 2] {
        assert_eq!(
            host.command(instance, WireCommand::DestroyInstance),
            Ok(WireReply::Ok)
        );
    }
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// Wire-v11 production-runner pass-through at the runner boundary:
/// the mock `GainPlugin` completes an exact-echo agreement, ad-hoc
/// capture reports honest boundary provenance, tokens are per-instance
/// and single-use, unknown/stale tokens fail closed, restore and
/// processing boundaries invalidate, and a capability-less plugin is
/// never promoted into coordination.
#[test]
fn e2e_state_capture_positive_adhoc_and_negative_matrix() {
    let (mut host, _segment0, _segment1, _segment2) = spawn_capture_matrix();
    let saved = assert_positive_exact_echo_and_single_use(&mut host, 0);
    assert_unknown_token_fail_closed(&mut host, 0);
    assert_tokens_are_instance_scoped(&mut host, 0, 1);
    assert_restore_invalidates_agreement(&mut host, 0, &saved);
    assert_adhoc_stable_boundary(&mut host, 0, &saved);
    assert_eq!(
        host.command(2, WireCommand::BeginStateCapture),
        Err(HostError::Unsupported),
        "mechanism advertisement must not promote a capability-less plugin"
    );
    assert_processing_boundary_and_provenance(&mut host, 0, &saved);
    shutdown_capture_matrix(&mut host);
}

/// The opt-in wrong-echo fixture proves the runner drops capture bytes
/// when the plugin does not echo the presented token exactly. The
/// failed attempt consumes the token, so reuse is still fail-closed.
#[test]
fn e2e_state_capture_wrong_echo_is_plugin_failed_without_bytes() {
    let key = unique_key("wrong-echo");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[(GAIN_WRONG_ECHO_ENV, "1")]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GAIN_ID, &key),
        Ok(WireReply::Ok)
    );
    let context = begin_state_capture(&mut host, instance);
    assert_eq!(
        host.command(
            instance,
            WireCommand::CaptureState {
                mode: StateCaptureMode::Agreed {
                    token: context.token(),
                },
            },
        ),
        Err(HostError::PluginFailed),
        "a mismatched echo must never deliver capture bytes"
    );
    assert_eq!(
        host.command(
            instance,
            WireCommand::CaptureState {
                mode: StateCaptureMode::Agreed {
                    token: context.token(),
                },
            },
        ),
        Err(HostError::InvalidValue),
        "the failed capture attempt must still consume the token"
    );

    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// The deterministic `Midi` marker `GainPlugin` closes each
/// processed block's report run with — mirrors
/// `report_marker` in the runner binary (key cycles 60..=71,
/// velocity counts blocks).
fn gain_marker(blocks: u32) -> Event {
    Event::new(
        0,
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(60 + u8::try_from((blocks - 1) % 12).unwrap()).unwrap(),
                velocity: blocks,
            },
        }),
    )
}

/// Issues `DrainOutputReports` and returns the `Reports` payload —
/// any other reply is a test failure.
fn drain_reports(host: &mut MiniHost, instance: u32) -> Vec<Event> {
    match host.command(instance, WireCommand::DrainOutputReports) {
        Ok(WireReply::Reports { events }) => events,
        other => panic!("expected Reports, got {other:?}"),
    }
}

/// Wire v4 (Issue #253): `DrainOutputReports` pulls the plugin's
/// since-last-drain reports as canonical `Event`s — `GainPlugin`
/// echoes every input event in arrival order and closes each block
/// with one deterministic `Midi` marker, so one drain returns both
/// `EventKind`s oldest-first, a repeat drain is the defined empty
/// answer, and the verb is lifecycle-ungated.
#[test]
fn e2e_drain_output_reports() {
    let key = unique_key("reports");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GAIN_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    // An unregistered handle is the defined `InvalidHandle`.
    assert_eq!(
        host.command(7, WireCommand::DrainOutputReports),
        Err(HostError::InvalidHandle)
    );

    // Nothing processed yet — the defined empty drain.
    assert_eq!(drain_reports(&mut host, instance), vec![]);

    // Block 0: one `ParamValue` + one `Midi` input event (offset-
    // sorted for `EventList::new`) — both echo as reports, then the
    // block's deterministic marker.
    let param_event = Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.75).unwrap(),
        }),
    );
    let midi_event = Event::new(
        2,
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(64).unwrap(),
                velocity: 100,
            },
        }),
    );
    let inputs = [vec![1.0_f32; 4]];
    write_in_slot(
        &mut segment,
        0,
        4,
        1,
        &[param_event, midi_event],
        None,
        &inputs,
    );
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    host.block_in(0, instance);
    assert_eq!(
        expect_block_done(&mut host, 0, instance).status,
        ProcessStatus::Continue
    );

    assert_eq!(
        drain_reports(&mut host, instance),
        vec![param_event, midi_event, gain_marker(1)],
        "echoed input events then the block marker, producer order"
    );
    // Since-last-drain: the next pull is empty.
    assert_eq!(drain_reports(&mut host, instance), vec![]);

    // Block 1: no input events — only the second marker queues.
    write_in_slot(&mut segment, 1, 4, 1, &[], None, &inputs);
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    host.block_in(1, instance);
    assert_eq!(
        expect_block_done(&mut host, 1, instance).status,
        ProcessStatus::Continue
    );
    assert_eq!(drain_reports(&mut host, instance), vec![gain_marker(2)]);

    // Lifecycle-ungated: the drain still answers after
    // `StopProcessing` (the report buffer is plugin state).
    assert_eq!(
        host.command(instance, WireCommand::StopProcessing),
        Ok(WireReply::Ok)
    );
    assert_eq!(drain_reports(&mut host, instance), vec![]);

    assert_eq!(
        host.command(instance, WireCommand::Deactivate),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// `BlockIn` while not `Processing` → `Reply` with
/// `Err(HostError::Lifecycle(_))` — the L0 `process` check, on the
/// wire. The child stays alive afterwards.
#[test]
fn e2e_blockin_requires_processing() {
    let key = unique_key("not-processing");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GAIN_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );

    // Activated, not Processing: BlockIn is rejected on the wire —
    // a flagged `Reply` echoing the doorbell's seq + instance.
    write_in_slot(&mut segment, 0, 4, 1, &[], None, &[vec![1.0; 4]]);
    host.block_in(0, instance);
    match host.recv() {
        Message::Reply {
            seq,
            instance: got,
            result,
        } => {
            assert_eq!(seq, 0);
            assert_eq!(got, instance);
            assert!(
                matches!(result, Err(HostError::Lifecycle(_))),
                "expected Err(Lifecycle), got {result:?}"
            );
        }
        other => panic!("expected Reply, got {other:?}"),
    }

    // The child is still functional: an illegal command transition is
    // likewise a wire `Err(Lifecycle)` (`Initialize` is only legal
    // from `Created`), and Shutdown exits cleanly.
    match host.command(instance, WireCommand::Initialize) {
        Err(HostError::Lifecycle(_)) => {}
        other => panic!("expected Err(Lifecycle), got {other:?}"),
    }
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// Wire v2's argv contract: **no** arguments — the runner accepts an
/// empty argv and serves immediately (`Hello` + `Scan` round-trip),
/// while *any* argv entry — including the retired `--ruviform-*`
/// bootstrap flags — is the defined usage rejection (exit 2, no
/// `Hello`, no hang).
#[test]
fn e2e_argv_rejections() {
    // Zero argv is the v2 spawn shape — the child comes up serving.
    let mut host = MiniHost::spawn(&[]);
    host.expect_hello();
    assert_eq!(
        host.scan().map(|r| matches!(r, WireReply::Scanned(_))),
        Ok(true)
    );
    host.send(&Message::Shutdown);
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "clean Shutdown must exit(0)"
    );

    // An unknown argument is a usage rejection.
    let mut host = MiniHost::spawn(&["--bogus-flag"]);
    assert_eq!(
        host.wait_exit().code(),
        Some(2),
        "unknown argv must exit 2 (usage)"
    );

    // The retired v1 bootstrap flags are usage rejections too.
    for args in [
        &["--ruviform-plugin-id", GAIN_ID][..],
        &["--ruviform-shm-key", "k"][..],
        &["--ruviform-plugin-id", GAIN_ID, "--ruviform-shm-key", "k"][..],
    ] {
        let mut host = MiniHost::spawn(args);
        assert_eq!(
            host.wait_exit().code(),
            Some(2),
            "retired --ruviform-* argv {args:?} must exit 2 (usage)"
        );
    }
}

/// A nonexistent shm key on `CreateInstance` → `Reply{seq, instance,
/// Err(Ipc)}` — the defined rejection. Wire v2 keeps the child alive:
/// attach failure is per-instance, not process-fatal.
#[test]
fn e2e_shm_attach_failure_is_ipc_reply_and_child_survives() {
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let missing = unique_key("missing-segment");
    assert_eq!(
        host.create_instance(0, GAIN_ID, &missing),
        Err(HostError::Ipc),
        "attach failure is Err(Ipc) on the CreateInstance reply"
    );
    // The registry entry was never inserted — the same handle is
    // mintable again, and the child keeps serving.
    let key = unique_key("attach-fail");
    let _segment = create_segment(&key);
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// A segment with a bad header magic → `CreateInstance` →
/// `Err(Ipc)`, child alive.
#[test]
fn e2e_shm_header_mismatch_is_ipc_reply() {
    let key = unique_key("bad-magic");
    let _segment = create_segment_with(
        &key,
        IN_DEPTH,
        OUT_DEPTH,
        0xDEAD_BEEF,
        u32::from(wire::WIRE_VERSION),
    );
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Err(HostError::Ipc));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

#[test]
fn e2e_v19_hello_rejects_previous_v18_shm_header() {
    let key = unique_key("v18-shm");
    let _segment = create_segment_with(&key, IN_DEPTH, OUT_DEPTH, shm::MAGIC, 18);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Err(HostError::Ipc));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// A segment whose header `wire_version` differs from the runner's
/// `WIRE_VERSION` → `Err(Ipc)`. The shm version check is the same
/// strict-equality contract as the `Hello` handshake (Issue #119
/// single-version policy).
#[test]
fn e2e_shm_header_wire_version_mismatch_is_ipc_reply() {
    let key = unique_key("bad-version");
    let _segment = create_segment_with(
        &key,
        IN_DEPTH,
        OUT_DEPTH,
        shm::MAGIC,
        u32::from(wire::WIRE_VERSION) + 1,
    );
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Err(HostError::Ipc));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `CreateInstance` depths that disagree with the segment header →
/// `Err(Ipc)` — the declared-depth cross-check added with v2.
#[test]
fn e2e_shm_declared_depth_mismatch_is_ipc_reply() {
    let key = unique_key("depth-mismatch");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();
    assert_eq!(
        host.create_instance_depths(0, GAIN_ID, &key, IN_DEPTH + 1, OUT_DEPTH),
        Err(HostError::Ipc),
        "in-depth mismatch is Err(Ipc)"
    );
    assert_eq!(
        host.create_instance_depths(0, GAIN_ID, &key, IN_DEPTH, OUT_DEPTH + 1),
        Err(HostError::Ipc),
        "out-depth mismatch is Err(Ipc)"
    );
    // Still mintable with the honest depths.
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// A clean stdin EOF at a frame boundary (parent closed the control
/// channel without `Shutdown`) normalizes every registered
/// instance's lifecycle — including a live `Processing` one — and
/// exits 0.
#[test]
fn e2e_stdin_eof_exits_zero() {
    let key = unique_key("eof");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    // Leave a Processing instance registered: `normalize_all` must
    // walk it back (`Processing → Activated → Initialized →
    // Destroyed`) before exit.
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(0, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(0, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    drop(host.stdin.take());
    assert_eq!(host.wait_exit().code(), Some(0), "clean EOF must exit(0)");
}

/// `Hello.version != WIRE_VERSION` is a *parent-side* handshake
/// failure — the runner just reports its version; the minimal host
/// here demonstrates the documented reaction: handshake fails and the
/// parent kills the child (non-zero termination, no hang).
#[test]
fn e2e_version_mismatch_is_a_parent_side_handshake_failure() {
    // The runner reports the shared wire version verbatim; a parent
    // expecting anything else fails the handshake and kills.
    const PARENT_EXPECTED: u16 = wire::WIRE_VERSION + 1;
    let mut host = MiniHost::spawn_runner();

    match host.recv() {
        Message::Hello { version, .. } => {
            assert_ne!(
                version, PARENT_EXPECTED,
                "fixture: runner must not accidentally match the wrong expectation"
            );
        }
        other => panic!("expected Hello, got {other:?}"),
    }
    host.child.kill().expect("kill child");
    assert!(!host.wait_exit().success(), "killed child must not exit 0");
}

/// `PanicPlugin::init` panics → `Err(HostError::PluginFailed)` on the
/// wire; the child survives and keeps serving commands — a
/// co-resident sibling instance's lifecycle and state are
/// untouched, not merely the process alive — then exits cleanly on
/// `Shutdown`.
#[test]
fn e2e_plugin_panic_is_plugin_failed_and_child_survives() {
    let key = unique_key("panic");
    let sibling_key = unique_key("panic-sibling");
    let _segment = create_segment(&key);
    let _sibling_segment = create_segment(&sibling_key);
    #[cfg(windows)]
    let owner_log_path = owner_affinity_log_path("failedinit");
    #[cfg(windows)]
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[(
            "RUVIFORM_OWNER_AFFINITY_LOG",
            owner_log_path
                .to_str()
                .expect("owner affinity path is unicode"),
        )],
    );
    #[cfg(not(windows))]
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    let sibling = 1;
    // `create()` itself is clean without the env gate — both
    // instances register on the one child; the panic lives in
    // instance 0's `init` (the gain lookup matches `GainFactory`
    // first, so the sibling never reaches `PanicFactory`).
    assert_eq!(
        host.create_instance(instance, PANIC_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.create_instance(sibling, GAIN_ID, &sibling_key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Err(HostError::PluginFailed)
    );

    // The panic is instance-scoped: the sibling's entry is
    // untouched — its own lifecycle commits and its own state
    // blob round-trips on the same child.
    assert_eq!(
        host.command(sibling, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let saved = match host.command(sibling, WireCommand::SaveState) {
        Ok(WireReply::State { bytes }) => bytes,
        other => panic!("expected State, got {other:?}"),
    };
    assert_eq!(
        host.command(sibling, WireCommand::RestoreState { bytes: saved }),
        Ok(WireReply::Ok)
    );

    // The child is alive and still dispatching.
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));

    // Windows owner evidence compares the failed initialize against the
    // sibling's positive initialize/state path on the same owner thread.
    // Shutdown-normalized retirement covers both instances without
    // moving either face off that thread.
    #[cfg(windows)]
    {
        let rows = owner_affinity_log(&owner_log_path);
        assert_owner_affinity_thread(&rows);
        for observed in [instance, sibling] {
            assert_eq!(
                rows.iter()
                    .filter(
                        |row| row.event == "control.initialize" && row.instance == Some(observed)
                    )
                    .count(),
                1,
                "failed/positive initialize comparison lost instance {observed}: {rows:?}"
            );
            assert_eq!(
                rows.iter()
                    .filter(|row| row.event == "retire.drop" && row.instance == Some(observed))
                    .count(),
                1,
                "shutdown retirement lost instance {observed}: {rows:?}"
            );
        }
        assert_eq!(owner_event_count(&rows, "control.save_state"), 1);
        assert_eq!(owner_event_count(&rows, "control.restore_state"), 1);
        std::fs::remove_file(owner_log_path).unwrap();
    }
}

/// `PanicFactory::descriptor()` panics under the
/// `RUVIFORM_PANIC_DESCRIPTOR` env gate — inside `CreateInstance`'s
/// plugin-id lookup the panic is caught and normalized to
/// `Reply{seq, instance, Err(PluginFailed)}`: a mid-serve factory
/// panic must not kill the process (Issue #117 — sibling instances
/// would die with it). The handle stays free.
#[test]
fn e2e_descriptor_panic_at_create_is_plugin_failed_and_child_survives() {
    let key = unique_key("desc-panic");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_PANIC_DESCRIPTOR", "1")]);
    host.expect_hello();

    // Resolving `dev.ruviform.mock.panic` walks the factories to
    // `PanicFactory::descriptor()` — which panics under the gate.
    assert_eq!(
        host.create_instance(0, PANIC_ID, &key),
        Err(HostError::PluginFailed),
        "descriptor() panic inside CreateInstance is normalized"
    );

    // Child alive, handle untouched: minting it with a healthy
    // factory works (the lookup matches `GainFactory` first, so it
    // never reaches the panicking `PanicFactory::descriptor()`).
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `PanicFactory::create()` panics under the `RUVIFORM_PANIC_CREATE`
/// env gate — the `catch_unwind` around `create()` normalizes it to
/// `Err(PluginFailed)`; the registry entry is never inserted and the
/// handle stays free.
#[test]
fn e2e_create_panic_is_plugin_failed_and_handle_stays_free() {
    let key = unique_key("create-panic");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_PANIC_CREATE", "1")]);
    host.expect_hello();

    assert_eq!(
        host.create_instance(0, PANIC_ID, &key),
        Err(HostError::PluginFailed),
        "create() panic inside CreateInstance is normalized"
    );
    // The failed mint left no entry — the same handle mints cleanly.
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// The same env-gated `descriptor()` panic during a `Scan` command is
/// caught and mapped to `Err(HostError::PluginFailed)` — the child
/// survives and keeps serving commands (symmetric with `create()`).
#[test]
fn e2e_descriptor_panic_at_scan_is_plugin_failed() {
    let key = unique_key("scan-panic");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_PANIC_DESCRIPTOR", "1")]);
    host.expect_hello();

    assert_eq!(host.scan(), Err(HostError::PluginFailed));

    // Survived: CreateInstance still answers (the gain lookup matches
    // `GainFactory` before reaching `PanicFactory::descriptor()`).
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `UnderwritePlugin` writes all channels on its first `process` call
/// but only channel 0 afterwards — a plugin may legally under-write
/// the out-view, so the runner must re-zero `staging_out` per block
/// rather than leak the previous block's samples into the out-slot.
#[test]
fn e2e_underwritten_channels_are_zero_filled() {
    let key = unique_key("underwrite");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, UNDERWRITE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    let inputs = [vec![1.0_f32, 1.0, 1.0, 1.0], vec![7.0_f32, 7.0, 7.0, 7.0]];
    // Block 0: all channels written — the stale seed for block 1.
    write_in_slot(&mut segment, 0, 4, 2, &[], None, &inputs);
    host.block_in(0, instance);
    expect_block_done(&mut host, 0, instance);
    let (_, _, _, samples) = read_out_slot(&segment, 0);
    assert_eq!(samples[0], [1.0; 4]);
    assert_eq!(samples[1], [7.0; 4]);

    // Block 1: the plugin under-writes (channel 0 only) — channel 1
    // must come out zeroed, not as block 0's leftover `7.0`s.
    write_in_slot(&mut segment, 1, 4, 2, &[], None, &inputs);
    host.block_in(1, instance);
    expect_block_done(&mut host, 1, instance);
    let (_, _, _, samples) = read_out_slot(&segment, 1);
    assert_eq!(samples[0], [1.0; 4]);
    assert_eq!(
        samples[1], [0.0; 4],
        "under-written channel must be zero, not stale block-0 samples"
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

// --- registry (wire v2 bundle semantics) ----------------------------------

/// Two live instances in one child — independent lifecycle, data
/// plane and state: instance 0 reaches `Processing` and serves
/// `BlockIn` while instance 1 is still `Created` (its doorbell is a
/// `Lifecycle` rejection). `DestroyInstance` reclaims handle 1;
/// commands on the dead handle become `InvalidHandle` while handle 0
/// keeps working.
#[test]
fn e2e_bundle_instances_are_independent() {
    let key_a = unique_key("bundle-a");
    let key_b = unique_key("bundle-b");
    let mut segment_a = create_segment(&key_a);
    let _segment_b = create_segment(&key_b);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    assert_eq!(host.create_instance(0, GAIN_ID, &key_a), Ok(WireReply::Ok));
    assert_eq!(host.create_instance(1, GAIN_ID, &key_b), Ok(WireReply::Ok));

    // Drive instance 0 to Processing; instance 1 stays Created.
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(0, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(0, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    // Instance 0 processes its own segment — the gain fixture proves
    // the entry's staging and segment are per-instance.
    write_in_slot(&mut segment_a, 0, 4, 1, &[], None, &[vec![2.0; 4]]);
    host.block_in(0, 0);
    assert_eq!(
        expect_block_done(&mut host, 0, 0).status,
        ProcessStatus::Continue
    );
    let (_, _, _, samples) = read_out_slot(&segment_a, 0);
    assert_eq!(samples[0], [2.0; 4]);

    // Instance 1 is still `Created`: its doorbell is the defined
    // `Lifecycle` rejection, not `InvalidHandle` (the handle is live)
    // and not instance-0's `Processing` state leaking across.
    host.block_in(0, 1);
    match host.recv() {
        Message::Reply {
            seq,
            instance: got,
            result,
        } => {
            assert_eq!(seq, 0);
            assert_eq!(got, 1);
            assert!(
                matches!(result, Err(HostError::Lifecycle(_))),
                "Created instance's doorbell is Err(Lifecycle), got {result:?}"
            );
        }
        other => panic!("expected Reply, got {other:?}"),
    }

    // Independent state blobs: a restore on 0 does not touch 1.
    let state = match host.command(0, WireCommand::SaveState) {
        Ok(WireReply::State { bytes }) => bytes,
        other => panic!("expected State, got {other:?}"),
    };
    assert_eq!(
        host.command(0, WireCommand::RestoreState { bytes: state }),
        Ok(WireReply::Ok)
    );

    // Reclaim 1; its handle is dead afterwards while 0 still serves.
    assert_eq!(
        host.command(1, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(1, WireCommand::Initialize),
        Err(HostError::InvalidHandle)
    );
    assert_eq!(
        host.command(0, WireCommand::StopProcessing),
        Ok(WireReply::Ok)
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// Commands and doorbells on a never-registered handle are the
/// defined `Err(InvalidHandle)` reply — never a dead child.
#[test]
fn e2e_unregistered_handle_is_invalid_handle() {
    let key = unique_key("invalid-handle");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    // Command on an unregistered handle.
    assert_eq!(
        host.command(7, WireCommand::Initialize),
        Err(HostError::InvalidHandle)
    );
    // `DestroyInstance` on it is `InvalidHandle` too.
    assert_eq!(
        host.command(7, WireCommand::DestroyInstance),
        Err(HostError::InvalidHandle)
    );
    // A doorbell on it is the flagged `Reply{seq, instance,
    // Err(InvalidHandle)}` — the runner's defined answer.
    write_in_slot(&mut segment, 0, 4, 1, &[], None, &[vec![1.0; 4]]);
    host.block_in(0, 7);
    match host.recv() {
        Message::Reply {
            seq,
            instance: got,
            result,
        } => {
            assert_eq!(seq, 0);
            assert_eq!(got, 7);
            assert_eq!(result, Err(HostError::InvalidHandle));
        }
        other => panic!("expected Reply, got {other:?}"),
    }

    // The child is fine: the same handle mints and serves.
    assert_eq!(host.create_instance(7, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(7, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `DestroyInstance` reclaims the handle: subsequent commands and
/// doorbells answer `InvalidHandle`, and the freed handle mints
/// again.
#[test]
fn e2e_destroyed_handle_is_invalid_and_remintable() {
    let key = unique_key("destroy");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    assert_eq!(host.create_instance(3, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(3, WireCommand::Initialize), Ok(WireReply::Ok));
    assert_eq!(
        host.command(3, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );

    assert_eq!(
        host.command(3, WireCommand::Initialize),
        Err(HostError::InvalidHandle)
    );
    write_in_slot(&mut segment, 0, 4, 1, &[], None, &[vec![1.0; 4]]);
    host.block_in(0, 3);
    match host.recv() {
        Message::Reply { result, .. } => {
            assert_eq!(result, Err(HostError::InvalidHandle));
        }
        other => panic!("expected Reply, got {other:?}"),
    }

    // The freed handle mints again — same segment, fresh lifecycle.
    assert_eq!(host.create_instance(3, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(3, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// Minting an already-live handle is a host-side contract violation —
/// the defined `Err(Ipc)` reply, and the live instance is untouched.
#[test]
fn e2e_duplicate_instance_is_ipc_rejection() {
    let key = unique_key("dup");
    let _segment = create_segment(&key);
    let other_key = unique_key("dup-other");
    let _other = create_segment(&other_key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(
        host.create_instance(0, GAIN_ID, &other_key),
        Err(HostError::Ipc),
        "duplicate handle mint is Err(Ipc)"
    );

    // The original instance survived the rejected re-mint.
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `CreateInstance` for a `plugin_id` no registered factory claims
/// is the defined `Err(UnknownPluginId)` — the lookup runs first in
/// the dispatch order, so the rejection mints no registry entry:
/// the child survives and the handle mints cleanly afterwards.
#[test]
fn e2e_create_instance_unknown_plugin_id() {
    let key = unique_key("unknown-plugin");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    assert_eq!(
        host.create_instance(0, "dev.ruviform.mock.nonexistent", &key),
        Err(HostError::UnknownPluginId)
    );

    // The failed mint left no entry — the same handle serves a
    // claimed id, and the child keeps dispatching.
    assert_eq!(host.create_instance(0, GAIN_ID, &key), Ok(WireReply::Ok));
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// A full registry — [`wire::WIRE_MAX_INSTANCES`] live instances —
/// rejects the next `CreateInstance` with `Err(InstanceLimit)`
/// regardless of the handle (capacity is checked before the
/// duplicate-handle check), and a reclaimed slot frees capacity.
///
/// The instances ride depth-1 segments: the limit is about the
/// registry, not the ring shape, and 64 × 2 slots keeps the fixture
/// small.
#[test]
fn e2e_instance_limit() {
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let mut segments = Vec::new();
    for instance in 0..wire::WIRE_MAX_INSTANCES {
        let key = unique_key(&format!("limit-{instance}"));
        segments.push(create_segment_depths(&key, 1, 1));
        assert_eq!(
            host.create_instance_depths(instance, GAIN_ID, &key, 1, 1),
            Ok(WireReply::Ok),
            "instance {instance} must mint while capacity remains"
        );
    }

    // Registry full — even re-minting a live handle reports
    // `InstanceLimit` (capacity precedes the duplicate check).
    let spare_key = unique_key("limit-spare");
    let _spare = create_segment_depths(&spare_key, 1, 1);
    assert_eq!(
        host.create_instance_depths(0, GAIN_ID, &spare_key, 1, 1),
        Err(HostError::InstanceLimit)
    );

    // Destroy one and capacity returns.
    assert_eq!(
        host.command(0, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.create_instance_depths(0, GAIN_ID, &spare_key, 1, 1),
        Ok(WireReply::Ok)
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `Shutdown` (and EOF) normalizes *every* live entry — a bundle of
/// instances left mid-lifecycle still exits 0.
#[test]
fn e2e_shutdown_normalizes_all_instances() {
    let key_a = unique_key("norm-a");
    let key_b = unique_key("norm-b");
    let _segment_a = create_segment(&key_a);
    let _segment_b = create_segment(&key_b);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    assert_eq!(host.create_instance(0, GAIN_ID, &key_a), Ok(WireReply::Ok));
    assert_eq!(host.create_instance(1, GAIN_ID, &key_b), Ok(WireReply::Ok));
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(0, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    // Instance 1 stays `Created`; instance 0 sits `Activated`.
    host.send(&Message::Shutdown);
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "Shutdown must normalize every entry and exit(0)"
    );
}

// --- wire v6 GUI floating (Issue #883, `#[cfg(windows)]`) -------------

/// An `OpenGui{Floating}` attempt — either the real container path
/// (`Ok(Opened)` — the headless-checkable bound: the marshal
/// round-trip, the `GuiHandle` token and the `float|close` caps
/// bits `0x82`) or the defined env-blocked `Err(HostError::Ipc)` a
/// session-0 window station that cannot create the container
/// reports. Both are the defined vocabulary; the test's caller
/// decides which outcome it can exercise further.
#[cfg(windows)]
fn try_open_gui_floating(host: &mut MiniHost, instance: u32) -> Result<WireReply, HostError> {
    host.command(
        instance,
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent: ParentLease::new(0, 0),
            size: GuiSize {
                width: 0.0,
                height: 0.0,
            },
        },
    )
}

/// The `GuiKeyEvent` `SendGuiKey` carries in the round-trip test.
fn gui_key_event() -> GuiKeyEvent {
    GuiKeyEvent {
        direction: GuiKeyDirection::Down,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::NONE,
    }
}

/// One parsed `rvf-owner-affinity-v1` evidence row. The parser is
/// deliberately strict: a malformed line is a failed observation, not
/// silently missing evidence.
#[cfg(windows)]
#[derive(Clone, Debug)]
struct OwnerAffinityRow {
    /// Event label (`control.initialize`, `gui.open`, …).
    event: String,
    /// Wire instance when the event carries one.
    instance: Option<u32>,
    /// Child process id — callback rows must join the same child-side
    /// observation stream as the owner milestones.
    pid: u32,
    /// Win32 thread id observed inside the child.
    tid: u32,
    /// Raw `APTTYPE` (`0` STA, `3` MAINSTA are the accepted owner types).
    apartment: i32,
    /// Raw `CoGetApartmentType` `HRESULT` as bits.
    apt_hresult: u32,
}

/// Parses the child-side owner-affinity log after the child exits.
#[cfg(windows)]
fn owner_affinity_log(path: &std::path::Path) -> Vec<OwnerAffinityRow> {
    std::fs::read_to_string(path)
        .expect("read owner affinity log")
        .lines()
        .map(|line| {
            assert!(
                line.starts_with("rvf-owner-affinity-v1 "),
                "malformed owner affinity row: {line}"
            );
            let mut event = None;
            let mut instance = None;
            let mut pid = None;
            let mut tid = None;
            let mut apartment = None;
            let mut apt_hresult = None;
            for field in line.split_whitespace().skip(1) {
                let (key, value) = field
                    .split_once('=')
                    .expect("owner affinity field must be key=value");
                match key {
                    "event" => event = Some(value.to_owned()),
                    "instance" => {
                        instance = Some((value != "-").then(|| {
                            value
                                .parse::<u32>()
                                .expect("owner affinity instance parses")
                        }));
                    }
                    "pid" => pid = Some(value.parse::<u32>().expect("owner affinity pid parses")),
                    "tid" => tid = Some(value.parse::<u32>().expect("owner affinity tid parses")),
                    "apartment" => {
                        apartment = Some(
                            value
                                .parse::<i32>()
                                .expect("owner affinity apartment parses"),
                        );
                    }
                    "apt_hresult" => {
                        apt_hresult = Some(
                            u32::from_str_radix(
                                value.strip_prefix("0x").expect("HRESULT is hex"),
                                16,
                            )
                            .expect("owner affinity HRESULT parses"),
                        );
                    }
                    "qualifier" => {}
                    other => panic!("unknown owner affinity field {other} in {line}"),
                }
            }
            OwnerAffinityRow {
                event: event.expect("owner affinity event"),
                instance: instance.flatten(),
                pid: pid.expect("owner affinity pid"),
                tid: tid.expect("owner affinity tid"),
                apartment: apartment.expect("owner affinity apartment"),
                apt_hresult: apt_hresult.expect("owner affinity HRESULT"),
            }
        })
        .collect()
}

/// The thread/apartment oracle shared by the mock and real-ABI lanes.
/// Every owner-plane row must be on the one STA-compatible thread; the
/// log schema contains no audio `process` rows by construction.
#[cfg(windows)]
fn assert_owner_affinity_thread(rows: &[OwnerAffinityRow]) -> u32 {
    assert!(!rows.is_empty(), "owner affinity log must not be empty");
    assert_eq!(
        rows.first().map(|row| row.event.as_str()),
        Some("owner.ready"),
        "scan/create must not start the owner thread; readiness must be first: {rows:?}"
    );
    assert_eq!(
        rows.last().map(|row| row.event.as_str()),
        Some("owner.exit"),
        "the owner thread must report exit while COM is still owned: {rows:?}"
    );
    let ready = rows
        .iter()
        .find(|row| row.event == "owner.ready")
        .expect("owner readiness row");
    let owner = ready.tid;
    let pid = ready.pid;
    assert_ne!(owner, 0, "the owner thread id must be real");
    assert_ne!(pid, 0, "the owner process id must be real");
    for row in rows {
        assert_eq!(
            row.pid, pid,
            "owner-plane event {} crossed processes: {rows:?}",
            row.event
        );
        assert_eq!(
            row.tid, owner,
            "owner-plane event {} moved threads: {rows:?}",
            row.event
        );
        assert_eq!(
            row.apt_hresult, 0,
            "CoGetApartmentType must succeed on the owner thread: {rows:?}"
        );
        assert!(
            row.apartment == 0 || row.apartment == 3,
            "owner thread must observe STA(0) or MAINSTA(3), got {} in {rows:?}",
            row.apartment
        );
        assert!(
            !row.event.contains("process"),
            "audio RT/process work must never enter owner evidence: {rows:?}"
        );
    }
    owner
}

/// Counts rows for one event — the positive open/reopen and teardown
/// cardinality oracle.
#[cfg(windows)]
fn owner_event_count(rows: &[OwnerAffinityRow], event: &str) -> usize {
    rows.iter().filter(|row| row.event == event).count()
}

/// The rf#1736 real-callback oracle. `assert_owner_affinity_thread`
/// supplies the same-process/same-thread/STA rejection for every row;
/// this helper adds the callback-specific cardinality and instance tag
/// checks so a missing row cannot masquerade as callback evidence.
#[cfg(windows)]
fn assert_owner_callback_evidence(rows: &[OwnerAffinityRow], instance: u32, minimum: usize) -> u32 {
    let owner = assert_owner_affinity_thread(rows);
    let callbacks: Vec<_> = rows
        .iter()
        .filter(|row| row.event == "control.callback")
        .collect();
    assert!(
        callbacks.len() >= minimum,
        "missing real callback thread/apartment evidence: expected at least {minimum}, got {} in {rows:?}",
        callbacks.len()
    );
    for row in callbacks {
        assert_eq!(
            row.instance,
            Some(instance),
            "callback evidence must stay on the lane's wire instance: {rows:?}"
        );
        assert_eq!(
            row.tid, owner,
            "real callback ran on a thread other than the owner: {rows:?}"
        );
        assert_eq!(
            row.apt_hresult, 0,
            "real callback apartment query failed: {rows:?}"
        );
        assert!(
            row.apartment == 0 || row.apartment == 3,
            "real callback must observe STA(0) or MAINSTA(3): {rows:?}"
        );
    }
    owner
}

/// Asserts the complete positive GUI lifecycle cardinality used by both
/// the mock fixture and the real ABI editors.
#[cfg(windows)]
fn assert_owner_gui_reopen_lifecycle(rows: &[OwnerAffinityRow], instances: usize) {
    assert_owner_affinity_thread(rows);
    for (event, count) in [
        ("owner.ready", 1),
        ("control.initialize", 1),
        ("control.activate", 1),
        ("gui.open", 2),
        ("gui.close", 2),
        ("control.deactivate", 1),
        ("retire.control", 1),
        ("retire.drop", 1),
        ("owner.exit", 1),
    ] {
        let expected = if event == "owner.ready" || event == "owner.exit" {
            count
        } else {
            count * instances
        };
        assert_eq!(
            owner_event_count(rows, event),
            expected,
            "owner affinity cardinality mismatch for {event}: {rows:?}"
        );
    }
    let position = |event: &str| {
        rows.iter()
            .position(|row| row.event == event)
            .unwrap_or_else(|| panic!("missing {event}: {rows:?}"))
    };
    assert!(position("control.initialize") < position("gui.open"));
    assert!(position("gui.open") < position("retire.control"));
    assert!(position("retire.control") < position("retire.drop"));
    assert!(position("retire.drop") < position("owner.exit"));
}

/// A unique owner-affinity log path — same temp-file discipline as the
/// lifecycle log fixtures.
#[cfg(windows)]
fn owner_affinity_log_path(tag: &str) -> std::path::PathBuf {
    let path = ruviform_test_support::test_tmp_dir().join(format!(
        "rvpe-owner-affinity-{}-{tag}.log",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    path
}

/// Oracle negative control: a one-tid violation, an MTA violation, and
/// a failed apartment query must all be detected rather than masked by
/// cardinality.
#[test]
#[cfg(windows)]
fn owner_affinity_oracle_negative_control_detects_violations() {
    fn row(event: &str, tid: u32, apartment: i32) -> OwnerAffinityRow {
        OwnerAffinityRow {
            event: event.to_owned(),
            instance: Some(0),
            pid: 99,
            tid,
            apartment,
            apt_hresult: 0,
        }
    }
    let mut rows = vec![
        row("owner.ready", 10, 0),
        row("control.initialize", 10, 0),
        row("gui.open", 10, 0),
        row("owner.exit", 10, 0),
    ];
    assert_eq!(assert_owner_affinity_thread(&rows), 10);

    rows[2].tid = 11;
    assert!(
        std::panic::catch_unwind(|| assert_owner_affinity_thread(&rows)).is_err(),
        "a foreign-thread GUI attach must fail the oracle"
    );

    let mut rows = vec![
        row("owner.ready", 10, 0),
        row("control.initialize", 10, 0),
        row("gui.open", 10, 1),
        row("owner.exit", 10, 0),
    ];
    assert!(
        std::panic::catch_unwind(|| assert_owner_affinity_thread(&rows)).is_err(),
        "an MTA GUI attach must fail the oracle"
    );
    rows[2].apartment = 0;
    rows[2].apt_hresult = 0x8000_4005;
    assert!(
        std::panic::catch_unwind(|| assert_owner_affinity_thread(&rows)).is_err(),
        "a failed apartment query must fail the oracle"
    );
}

/// Callback-oracle negative control: row absence, a foreign callback
/// thread, a non-STA callback apartment, a failed apartment query, and
/// a wrong instance tag must all be detected. These rows are synthetic
/// because a correct production runner never produces the bad rows.
#[test]
#[cfg(windows)]
fn owner_callback_oracle_negative_control_detects_missing_and_bad_rows() {
    fn row(event: &str, instance: u32, tid: u32, apartment: i32) -> OwnerAffinityRow {
        OwnerAffinityRow {
            event: event.to_owned(),
            instance: Some(instance),
            pid: 99,
            tid,
            apartment,
            apt_hresult: 0,
        }
    }
    fn valid_rows() -> Vec<OwnerAffinityRow> {
        vec![
            row("owner.ready", 0, 10, 0),
            row("control.initialize", 0, 10, 0),
            row("control.callback", 0, 10, 0),
            row("control.callback", 0, 10, 0),
            row("owner.exit", 0, 10, 0),
        ]
    }

    assert_owner_callback_evidence(&valid_rows(), 0, 2);

    let missing: Vec<_> = valid_rows()
        .into_iter()
        .filter(|row| row.event != "control.callback")
        .collect();
    assert!(
        std::panic::catch_unwind(|| assert_owner_callback_evidence(&missing, 0, 2)).is_err(),
        "missing callback rows must fail the oracle"
    );

    let mut foreign = valid_rows();
    foreign[2].tid = 11;
    assert!(
        std::panic::catch_unwind(|| assert_owner_callback_evidence(&foreign, 0, 2)).is_err(),
        "a foreign-thread callback must fail the oracle"
    );

    let mut mta = valid_rows();
    mta[2].apartment = 1;
    assert!(
        std::panic::catch_unwind(|| assert_owner_callback_evidence(&mta, 0, 2)).is_err(),
        "an MTA callback must fail the oracle"
    );

    let mut query_failed = valid_rows();
    query_failed[2].apt_hresult = 0x8000_4005;
    assert!(
        std::panic::catch_unwind(|| assert_owner_callback_evidence(&query_failed, 0, 2)).is_err(),
        "a failed callback apartment query must fail the oracle"
    );

    let mut wrong_instance = valid_rows();
    wrong_instance[2].instance = Some(1);
    assert!(
        std::panic::catch_unwind(|| assert_owner_callback_evidence(&wrong_instance, 0, 2)).is_err(),
        "a callback row for another instance must fail the oracle"
    );
}

/// Mock-fixture positive control for owner affinity: the normal wire
/// lifecycle drives init/control, floating attach, close/reopen,
/// deactivate, retire/drop and owner-thread exit without audio blocks.
#[test]
#[cfg(windows)]
fn e2e_owner_affinity_mock_gui_reopen_retire() {
    let log_path = owner_affinity_log_path("mock-gui");
    let key = unique_key("owner-mock");
    let _segment = create_segment(&key);
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_OWNER_AFFINITY_LOG", log_env)]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );

    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { .. }) => {}
        Err(HostError::Ipc) => {
            eprintln!(
                "owner affinity mock e2e: env-blocked — container creation reported Err(Ipc)"
            );
            assert_alive(&mut host);
            host.send(&Message::Shutdown);
            assert_eq!(host.wait_exit().code(), Some(0));
            return;
        }
        other => panic!("expected Opened or env-blocked Err(Ipc), got {other:?}"),
    }
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        try_open_gui_floating(&mut host, instance),
        Ok(WireReply::Opened {
            gui: ruviform_plugin_core::GuiHandle::new(2),
            capabilities: 0x82,
        }),
        "the mock fixture's second open must mint the reopen generation"
    );
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Deactivate),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));

    let rows = owner_affinity_log(&log_path);
    assert_owner_gui_reopen_lifecycle(&rows, 1);
    assert!(
        rows.iter()
            .all(|row| row.instance == Some(instance) || row.instance.is_none()),
        "single-instance evidence must not name another instance: {rows:?}"
    );
    std::fs::remove_file(log_path).unwrap();
}

/// The already-built sibling runner artifact for a real ABI fixture.
/// These tests are `#[ignore]`d: a normal `plugin-export` test run does
/// not imply those artifacts, while the direct downstream ABI lane
/// builds them first. A missing artifact under an explicit ignored run
/// is a failure, never a silent pass.
#[cfg(any(windows, target_os = "linux"))]
fn real_abi_runner(stem: &str, build_hint: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(RUNNER)
        .parent()
        .expect("reference runner has a target directory")
        .join(format!("{stem}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "real ABI runner missing at {} — run {build_hint} first",
        path.display()
    );
    path
}

/// One real ABI editor instance's floating attach → close → reopen →
/// close sequence. `false` is only the established session-0 container
/// creation environment block; plugin/ABI failures remain assertions.
#[cfg(windows)]
fn real_abi_editor_gui_reopen(host: &mut MiniHost, instance: u32, tag: &str) -> bool {
    match try_open_gui_floating(host, instance) {
        Ok(WireReply::Opened { .. }) => {}
        Err(HostError::Ipc) => {
            eprintln!("owner affinity {tag}: env-blocked — container creation reported Err(Ipc)");
            assert_alive(host);
            host.send(&Message::Shutdown);
            assert_eq!(host.wait_exit().code(), Some(0));
            return false;
        }
        other => panic!("expected real ABI Opened or env-blocked Err(Ipc), got {other:?}"),
    }
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok),
        "first editor remove/close must succeed for {tag}/{instance}"
    );
    match try_open_gui_floating(host, instance) {
        Ok(WireReply::Opened { .. }) => {}
        other => panic!("real ABI reopen must succeed for {tag}/{instance}, got {other:?}"),
    }
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok),
        "reopened editor remove/close must succeed for {tag}/{instance}"
    );
    true
}

/// Per-instance cardinality oracle for the real ABI editor lane.
#[cfg(windows)]
fn assert_real_editor_instance_rows(rows: &[OwnerAffinityRow], tag: &str, instance: u32) {
    for (event, expected) in [
        ("control.initialize", 1),
        ("control.activate", 1),
        ("gui.open", 2),
        ("gui.close", 2),
        ("control.deactivate", 1),
        ("retire.control", 1),
        ("retire.drop", 1),
    ] {
        assert_eq!(
            rows.iter()
                .filter(|row| row.event == event && row.instance == Some(instance))
                .count(),
            expected,
            "{tag}/{instance} missing independent {event} evidence: {rows:?}"
        );
    }
}

/// Drives two instances of one real ABI editor fixture through
/// initialize/activate, floating attach, close/reopen, deactivate,
/// destroy/retire and clean owner-thread exit, then applies the same
/// independent affinity oracle to the child-emitted observations.
/// Returns `false` only for the established session-0
/// container-creation environment block.
#[cfg(windows)]
fn real_abi_owner_affinity_lane(program: &std::path::Path, tag: &str) -> bool {
    let log_path = owner_affinity_log_path(tag);
    let key = unique_key(tag);
    let _segment = create_segment(&key);
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let mut host = MiniHost::spawn_program_with_env(
        program.as_os_str(),
        &[],
        &[("RUVIFORM_OWNER_AFFINITY_LOG", log_env)],
    );
    host.expect_hello();

    let descriptors = expect_scanned(host.scan());
    let editor = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_editor")
        .unwrap_or_else(|| panic!("test_editor descriptor missing: {descriptors:?}"));
    let editor_id = editor.id.clone();
    let instances = [0_u32, 1_u32];
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    for instance in instances {
        assert_eq!(
            host.create_instance(instance, &editor_id, &key),
            Ok(WireReply::Ok),
            "real ABI create must succeed for {tag}/{instance}"
        );
        assert_eq!(
            host.command(instance, WireCommand::Initialize),
            Ok(WireReply::Ok),
            "real ABI init/control must succeed for {tag}/{instance}"
        );
        assert_eq!(
            host.command(instance, WireCommand::Activate { config }),
            Ok(WireReply::Ok),
            "real ABI control activation must succeed for {tag}/{instance}"
        );
    }

    for instance in instances {
        if !real_abi_editor_gui_reopen(&mut host, instance, tag) {
            return false;
        }
    }
    for instance in instances {
        assert_eq!(
            host.command(instance, WireCommand::Deactivate),
            Ok(WireReply::Ok),
            "real ABI deactivation must succeed for {tag}/{instance}"
        );
        assert_eq!(
            host.command(instance, WireCommand::DestroyInstance),
            Ok(WireReply::Ok),
            "real ABI retire/destroy must succeed for {tag}/{instance}"
        );
    }
    host.send(&Message::Shutdown);
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "{tag} child must exit cleanly"
    );

    let rows = owner_affinity_log(&log_path);
    assert_owner_gui_reopen_lifecycle(&rows, instances.len());
    for instance in instances {
        assert_real_editor_instance_rows(&rows, tag, instance);
    }
    let ready = rows
        .iter()
        .find(|row| row.event == "owner.ready")
        .expect("owner readiness row");
    eprintln!(
        "owner affinity {tag}: observed {} rows for {} instances on one STA owner pid {}, tid {}, apartment {}",
        rows.len(),
        instances.len(),
        ready.pid,
        ready.tid,
        ready.apartment
    );
    std::fs::remove_file(log_path).unwrap();
    true
}

/// Real VST3 ABI editor lane — consumes the already built
/// `ruviform-plugin-test-vst3-l1-runner` and its cdylib without editing
/// or depending on that fixture package from production code.
#[test]
#[ignore = "requires the workspace-built VST3 fixture cdylib and l1-runner"]
#[cfg(windows)]
fn e2e_owner_affinity_vst3_editor_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-vst3-l1-runner",
        "cargo build -p ruviform-plugin-test-vst3 --features l1-runner",
    );
    assert!(real_abi_owner_affinity_lane(&runner, "owner-vst3"));
}

/// Real CLAP ABI editor lane — same runner-seam oracle over the already
/// built `ruviform-plugin-test-clap-l1-runner` and its cdylib.
#[test]
#[ignore = "requires the workspace-built CLAP fixture cdylib and l1-runner"]
#[cfg(windows)]
fn e2e_owner_affinity_clap_editor_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-clap-l1-runner",
        "cargo build -p ruviform-plugin-test-clap --features l1-runner",
    );
    assert!(real_abi_owner_affinity_lane(&runner, "owner-clap"));
}

/// Unique temp artifacts for the `WebView2` real-Floating lanes.
#[cfg(windows)]
fn webview2_lane_path(tag: &str, extension: &str) -> std::path::PathBuf {
    let path = ruviform_test_support::test_tmp_dir()
        .join(format!("rvpe-wv2-{}-{tag}.{extension}", std::process::id()));
    if extension == "log" {
        let _ = std::fs::remove_file(&path);
    }
    path
}

/// Asserts the WebView2-specific owner rows for the two open
/// generations. `assert_owner_affinity_thread` has already rejected any
/// cross-process, cross-thread, non-STA, or failed-apartment row; this
/// helper adds cardinality, instance tagging, ordering, and the absence
/// of failure rows.
#[cfg(windows)]
fn assert_webview2_owner_evidence(rows: &[OwnerAffinityRow], instance: u32) {
    for (event, expected) in [
        ("webview2.environment", 2),
        ("webview2.controller", 2),
        ("webview2.navigation", 2),
        ("webview2.script", 2),
        ("webview2.capture", 2),
        ("webview2.close", 2),
        ("webview2.failure", 0),
    ] {
        assert_eq!(
            owner_event_count(rows, event),
            expected,
            "WebView2 owner evidence cardinality mismatch for {event}: {rows:?}"
        );
    }
    for row in rows.iter().filter(|row| row.event.starts_with("webview2.")) {
        assert_eq!(
            row.instance,
            Some(instance),
            "WebView2 evidence must stay on the lane's wire instance: {rows:?}"
        );
    }
    let positions = |event: &str| -> Vec<usize> {
        rows.iter()
            .enumerate()
            .filter_map(|(index, row)| (row.event == event).then_some(index))
            .collect()
    };
    let environment = positions("webview2.environment");
    let controller = positions("webview2.controller");
    let navigation = positions("webview2.navigation");
    let script = positions("webview2.script");
    let capture = positions("webview2.capture");
    let close = positions("webview2.close");
    for generation in 0..2 {
        assert!(
            environment[generation] < controller[generation]
                && controller[generation] < navigation[generation]
                && navigation[generation] < script[generation]
                && script[generation] < capture[generation]
                && capture[generation] < close[generation],
            "WebView2 generation {generation} lifecycle is out of order: {rows:?}"
        );
    }
}

/// Reads the fixture's non-oracle detail rows and checks that both
/// generations completed fixed-content navigation, script response and
/// PNG capture before their controller was stored.
#[cfg(windows)]
fn assert_webview2_detail_log(path: &std::path::Path) {
    let detail = std::fs::read_to_string(path).expect("read WebView2 detail log");
    for generation in 1..=2 {
        for event in ["navigation", "script", "capture", "ready"] {
            assert!(
                detail.contains(&format!("event={event} generation={generation} ")),
                "missing WebView2 {event} detail for generation {generation}: {detail}"
            );
        }
    }
    assert!(
        detail.contains("png-"),
        "capture detail must carry a nonzero PNG byte count: {detail}"
    );
    for line in detail
        .lines()
        .filter(|line| line.contains("event=capture "))
    {
        eprintln!("WebView2 render evidence: {line}");
    }
}

/// Positive rf#1736 real-Floating `WebView2` lane. One existing real ABI
/// editor (`test_editor`) is opened inside the runner-owned floating
/// container; the Windows-only opt-in fixture creates a real `WebView2`
/// controller on that real child HWND, validates fixed local content
/// through navigation, exact script response and PNG capture, then the
/// lane closes, reopens, closes, retires and checks that every callback
/// and teardown row stayed on the one owner STA thread.
#[test]
#[expect(clippy::too_many_lines)]
#[ignore = "requires the workspace-built CLAP fixture cdylib, l1-runner, and WebView2 runtime"]
#[cfg(windows)]
fn e2e_webview2_clap_editor_real_floating_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-clap-l1-runner",
        "cargo build -p ruviform-plugin-test-clap --features l1-runner",
    );
    let log_path = owner_affinity_log_path("owner-clap-wv2");
    let detail_path = webview2_lane_path("owner-clap-wv2-detail", "log");
    let user_data_root = webview2_lane_path("owner-clap-wv2-profile", "dir");
    let key = unique_key("ownerwv2");
    let _segment = create_segment(&key);
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let detail_env = detail_path.to_str().expect("detail path is unicode");
    let user_data_env = user_data_root
        .to_str()
        .expect("WebView2 user-data path is unicode");
    let instance = 0_u32;
    let instance_tag = instance.to_string();
    let mut host = MiniHost::spawn_program_with_env(
        runner.as_os_str(),
        &[],
        &[
            ("RUVIFORM_OWNER_AFFINITY_LOG", log_env),
            ("RUVIFORM_WV2_FLOATING_PROBE", "1"),
            ("RUVIFORM_WV2_PROBE_INSTANCE", instance_tag.as_str()),
            ("RUVIFORM_WV2_DETAIL_LOG", detail_env),
            ("RUVIFORM_WV2_USER_DATA_ROOT", user_data_env),
        ],
    );
    host.expect_hello();

    let descriptors = expect_scanned(host.scan());
    let editor = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_editor")
        .unwrap_or_else(|| panic!("test_editor descriptor missing: {descriptors:?}"));
    let editor_id = editor.id.clone();
    assert_eq!(
        host.create_instance(instance, &editor_id, &key),
        Ok(WireReply::Ok),
        "real ABI create must succeed for the WebView2 lane"
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok),
        "real ABI init/control must succeed for the WebView2 lane"
    );
    assert_eq!(
        host.command(
            instance,
            WireCommand::Activate {
                config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap(),
            },
        ),
        Ok(WireReply::Ok),
        "real ABI activation must succeed for the WebView2 lane"
    );

    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { .. }) => {}
        Err(HostError::Ipc) => {
            eprintln!(
                "owner affinity WebView2: env-blocked — container creation reported Err(Ipc)"
            );
            assert_alive(&mut host);
            host.send(&Message::Shutdown);
            assert_eq!(host.wait_exit().code(), Some(0));
            return;
        }
        other => {
            panic!("expected WebView2 real-Floating Opened or env-blocked Err(Ipc), got {other:?}")
        }
    }
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok),
        "first WebView2 close must succeed"
    );
    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { .. }) => {}
        other => panic!("WebView2 real-Floating reopen must succeed, got {other:?}"),
    }
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok),
        "reopened WebView2 close must succeed"
    );
    assert_eq!(
        host.command(instance, WireCommand::Deactivate),
        Ok(WireReply::Ok),
        "WebView2 lane deactivation must succeed"
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok),
        "WebView2 lane retire/destroy must succeed"
    );
    host.send(&Message::Shutdown);
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "WebView2 lane child must exit cleanly"
    );

    let rows = owner_affinity_log(&log_path);
    assert_owner_gui_reopen_lifecycle(&rows, 1);
    assert_webview2_owner_evidence(&rows, instance);
    assert_webview2_detail_log(&detail_path);
    let ready = rows
        .iter()
        .find(|row| row.event == "owner.ready")
        .expect("owner readiness row");
    eprintln!(
        "owner affinity WebView2: observed two real controller generations on one STA owner pid {}, tid {}, apartment {} across {} rows",
        ready.pid,
        ready.tid,
        ready.apartment,
        rows.len()
    );
    std::fs::remove_file(log_path).unwrap();
    std::fs::remove_file(detail_path).unwrap();
    let _ = std::fs::remove_dir_all(user_data_root);
}

/// Negative failure lane: the real `WebView2` loader is given a
/// nonexistent browser-executable folder. The fixture must surface the
/// asynchronous creation failure as an `OpenGui` plugin failure, record
/// failure evidence on the owner thread, and leave the child alive for
/// clean shutdown instead of hanging or reporting success.
#[test]
#[expect(clippy::too_many_lines)]
#[ignore = "requires the workspace-built CLAP fixture cdylib, l1-runner, and WebView2 runtime"]
#[cfg(windows)]
fn e2e_webview2_clap_editor_real_floating_failure_detected() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-clap-l1-runner",
        "cargo build -p ruviform-plugin-test-clap --features l1-runner",
    );
    let log_path = owner_affinity_log_path("owner-clap-wv2-fail");
    let detail_path = webview2_lane_path("owner-clap-wv2-fail-detail", "log");
    let user_data_root = webview2_lane_path("owner-clap-wv2-fail-profile", "dir");
    let missing_browser = ruviform_test_support::test_tmp_dir()
        .join(format!("rvpe-wv2-missing-browser-{}", std::process::id()));
    let key = unique_key("ownerwv2f");
    let _segment = create_segment(&key);
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let detail_env = detail_path.to_str().expect("detail path is unicode");
    let user_data_env = user_data_root
        .to_str()
        .expect("WebView2 user-data path is unicode");
    let missing_browser_env = missing_browser
        .to_str()
        .expect("missing browser path is unicode");
    let instance = 0_u32;
    let instance_tag = instance.to_string();
    let mut host = MiniHost::spawn_program_with_env(
        runner.as_os_str(),
        &[],
        &[
            ("RUVIFORM_OWNER_AFFINITY_LOG", log_env),
            ("RUVIFORM_WV2_FLOATING_PROBE", "1"),
            ("RUVIFORM_WV2_PROBE_INSTANCE", instance_tag.as_str()),
            ("RUVIFORM_WV2_DETAIL_LOG", detail_env),
            ("RUVIFORM_WV2_USER_DATA_ROOT", user_data_env),
            ("RUVIFORM_WV2_BROWSER_FOLDER", missing_browser_env),
        ],
    );
    host.expect_hello();
    let descriptors = expect_scanned(host.scan());
    let editor = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_editor")
        .unwrap_or_else(|| panic!("test_editor descriptor missing: {descriptors:?}"));
    let editor_id = editor.id.clone();
    assert_eq!(
        host.create_instance(instance, &editor_id, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(
            instance,
            WireCommand::Activate {
                config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap(),
            },
        ),
        Ok(WireReply::Ok)
    );

    assert_eq!(
        try_open_gui_floating(&mut host, instance),
        Err(HostError::PluginFailed),
        "a real WebView2 environment failure must fail OpenGui rather than pass or hang"
    );
    let after_failure = expect_scanned(host.scan());
    assert!(
        after_failure
            .iter()
            .any(|descriptor| descriptor.name == "test_editor"),
        "failed WebView2 open must leave the real ABI child serving Scan: {after_failure:?}"
    );
    assert_eq!(
        host.command(instance, WireCommand::Deactivate),
        Ok(WireReply::Ok),
        "failed WebView2 open must not damage ordinary control teardown"
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok),
        "failed WebView2 open must not leak into instance teardown"
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));

    let rows = owner_affinity_log(&log_path);
    assert_owner_affinity_thread(&rows);
    assert!(
        owner_event_count(&rows, "webview2.failure") >= 1,
        "missing owner-thread WebView2 failure evidence: {rows:?}"
    );
    assert_eq!(
        owner_event_count(&rows, "webview2.controller"),
        0,
        "a failed environment must not produce controller evidence: {rows:?}"
    );
    let detail = std::fs::read_to_string(&detail_path).expect("read WebView2 failure detail");
    assert!(
        detail.contains("event=failure") && detail.contains("environment"),
        "failure detail must identify the environment stage: {detail}"
    );
    let ready = rows
        .iter()
        .find(|row| row.event == "owner.ready")
        .expect("owner readiness row");
    eprintln!(
        "owner affinity WebView2 failure lane: invalid runtime was detected and bounded on owner pid {}, tid {}, apartment {}",
        ready.pid, ready.tid, ready.apartment
    );
    std::fs::remove_file(log_path).unwrap();
    std::fs::remove_file(detail_path).unwrap();
    let _ = std::fs::remove_dir_all(user_data_root);
}

/// Waits for `count` owner-affinity event rows while the child is still
/// alive. The child closes every append-only line immediately, so a
/// plain file read is the complete observation; the timeout is a
/// failure, not a skip.
#[cfg(windows)]
fn wait_for_owner_event_count(path: &std::path::Path, event: &str, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    let needle = format!("event={event} ");
    loop {
        if std::fs::read_to_string(path)
            .is_ok_and(|text| text.lines().filter(|line| line.contains(&needle)).count() >= count)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {count} owner affinity event rows for {event}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Drains the rf#1379 same-thread behavioral receipt. Only a callback
/// running on the plugin's init thread reaches the second invocation's
/// `mark_dirty`; polling the wire drain avoids treating the callback's
/// evidence row itself as completion of that subsequent fixture write.
#[cfg(windows)]
fn drain_state_dirty_receipt(host: &mut MiniHost, instance: u32) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match host.command(instance, WireCommand::DrainDirtyNotices) {
            Ok(WireReply::DirtyNotices { notices }) => {
                if notices.contains(&DirtyNotice::StateDirty) {
                    assert_eq!(
                        notices,
                        [DirtyNotice::StateDirty],
                        "the isolated callback lane must emit exactly one StateDirty receipt"
                    );
                    return;
                }
            }
            other => panic!("test_stateful drain_dirty_notices must be positive, got {other:?}"),
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the same-thread callback StateDirty receipt"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Real CLAP callback/state lane. `test_stateful`'s rf#1379 probe asks
/// the host for a main-thread callback; the fixture records the Win32
/// thread and COM apartment inside that real `on_main_thread` callback,
/// and the runner must service it on the same STA owner as
/// initialize/save/retire while audio processing is absent. This
/// exercises the callback path independently of the editor fixtures and
/// leaves scan/create outside the owner by construction (the first row
/// must be readiness).
#[test]
#[ignore = "requires the workspace-built CLAP fixture cdylib and l1-runner"]
#[cfg(windows)]
fn e2e_owner_affinity_clap_stateful_callback_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-clap-l1-runner",
        "cargo build -p ruviform-plugin-test-clap --features l1-runner",
    );
    let log_path = owner_affinity_log_path("owner-clap-callback");
    let key = unique_key("ownercb");
    let _segment = create_segment(&key);
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let instance = 0;
    let instance_tag = instance.to_string();
    let mut host = MiniHost::spawn_program_with_env(
        runner.as_os_str(),
        &[],
        &[
            ("RUVIFORM_OWNER_AFFINITY_LOG", log_env),
            ("RUVIFORM_RF1379_PROBE", "1"),
            ("RUVIFORM_RF1379_PROBE_INSTANCE", instance_tag.as_str()),
        ],
    );
    host.expect_hello();

    let descriptors = expect_scanned(host.scan());
    let stateful = descriptors
        .iter()
        .find(|descriptor| descriptor.name == "test_stateful")
        .unwrap_or_else(|| panic!("test_stateful descriptor missing: {descriptors:?}"));
    let stateful_id = stateful.id.clone();
    assert_eq!(
        host.create_instance(instance, &stateful_id, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    // The fixture's first callback queues a second one. Both real
    // `on_main_thread` invocations must record their OS thread and COM
    // apartment before any wire command below is treated as evidence.
    wait_for_owner_event_count(&log_path, "control.callback", 2);

    drain_state_dirty_receipt(&mut host, instance);

    let state = match host.command(instance, WireCommand::SaveState) {
        Ok(WireReply::State { bytes }) => bytes,
        other => panic!("test_stateful save_state must be positive, got {other:?}"),
    };
    assert!(
        !state.is_empty(),
        "test_stateful must produce a nonempty state capture"
    );
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));

    let rows = owner_affinity_log(&log_path);
    let owner = assert_owner_callback_evidence(&rows, instance, 2);
    let callback_apartments: Vec<_> = rows
        .iter()
        .filter(|row| row.event == "control.callback")
        .map(|row| row.apartment)
        .collect();
    eprintln!(
        "owner affinity clap callback: observed {} real callback rows for instance {instance} on owner tid {owner}, apartments {callback_apartments:?}",
        callback_apartments.len()
    );
    assert!(
        owner_event_count(&rows, "control.service") >= 2,
        "both rf#1379 callbacks must be serviced on the observed owner: {rows:?}"
    );
    assert!(
        owner_event_count(&rows, "control.drain_dirty_notices") >= 1,
        "the StateDirty receipt must be drained through the owner plane: {rows:?}"
    );
    assert_eq!(owner_event_count(&rows, "control.save_state"), 1);
    assert_eq!(owner_event_count(&rows, "retire.control"), 1);
    assert_eq!(owner_event_count(&rows, "retire.drop"), 1);
    assert_eq!(
        owner_event_count(&rows, "gui.open"),
        0,
        "the stateful callback lane must not become GUI evidence: {rows:?}"
    );
    assert!(
        rows.iter()
            .filter(|row| row.event == "control.service")
            .all(|row| row.instance == Some(instance)),
        "callback evidence must be instance-tagged: {rows:?}"
    );
    std::fs::remove_file(log_path).unwrap();
}

/// Scan-only boundary: enumeration must never spawn the control/UI
/// owner merely because affinity evidence is enabled. The absence of a
/// log file is positive evidence here — scan has no owner milestone to
/// emit, and shutdown must not manufacture one.
#[test]
#[cfg(windows)]
fn e2e_owner_affinity_scan_only_never_starts_owner() {
    let log_path = owner_affinity_log_path("scanonly");
    let log_env = log_path.to_str().expect("owner affinity path is unicode");
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_OWNER_AFFINITY_LOG", log_env)]);
    host.expect_hello();
    let descriptors = expect_scanned(host.scan());
    assert!(
        descriptors
            .iter()
            .any(|descriptor| descriptor.id == GAIN_ID),
        "reference scan must still enumerate the gain fixture: {descriptors:?}"
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
    assert!(
        !log_path.exists() || std::fs::read_to_string(&log_path).unwrap().is_empty(),
        "scan-only must not start or initialize the COM/UI owner"
    );
    let _ = std::fs::remove_file(log_path);
}

// --- rf#1727 owner/owned input-queue contrast -------------------------

/// Windows-only test harness for the rf#1727 real-window contrast. The
/// shipping wire path is never used to carry the foreign owner: the
/// foreign arm reconstructs the old, now-refused topology through the
/// mock fixture's explicit test-only env hook after the runner has
/// created its ordinary unowned container. Every input-like message is
/// `PostMessageW` to a test-owned target; no physical input or
/// `SendInput` is used.
#[cfg(windows)]
mod rf1727_owner_probe {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::ptr;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, SetLastError};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GA_ROOT, GUITHREADINFO,
        GW_OWNER, GetAncestor, GetClassNameW, GetGUIThreadInfo, GetMessageW, GetParent, GetWindow,
        GetWindowTextW, GetWindowThreadProcessId, IsWindow, MSG, PostMessageW, PostThreadMessageW,
        RegisterClassW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, TranslateMessage,
        WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_QUIT, WNDCLASSW, WS_OVERLAPPED,
    };
    use windows_sys::core::BOOL;

    static WINDOW_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unix_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    }

    /// Append-only key/value evidence rows. `evidence/` is local-only in
    /// this repository, so the PR links the run artifact rather than
    /// committing it; the schema stays stable enough for later audit.
    struct Evidence {
        file: std::fs::File,
        path: std::path::PathBuf,
    }

    impl Evidence {
        fn create() -> Result<Self, String> {
            Self::create_named("owner-queue-contrast")
        }

        fn create_named(stem: &str) -> Result<Self, String> {
            let dir =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evidence/rf1727");
            std::fs::create_dir_all(&dir)
                .map_err(|error| format!("create {}: {error}", dir.display()))?;
            let path = dir.join(format!("{stem}-{}.log", std::process::id()));
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&path)
                .map_err(|error| format!("create {}: {error}", path.display()))?;
            Ok(Self { file, path })
        }

        fn row(&mut self, arm: &str, stage: &str, verdict: &str, fields: &str) {
            let line = format!(
                "rvf1727-owner-queue-v1 t_unix_ms={} arm={arm} stage={stage} verdict={verdict} {fields}\n",
                unix_ms()
            );
            let _ = self.file.write_all(line.as_bytes());
            let _ = self.file.flush();
        }
    }

    fn bit(value: bool) -> &'static str {
        if value { "1" } else { "0" }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A hidden top-level window owned by a dedicated test thread. The
    /// window stands in for the host UI window; the thread's pump is the
    /// host responsiveness plane. Hidden windows avoid desktop noise and
    /// still create exactly the thread/input-queue topology under test.
    struct ProbeWindow {
        hwnd: u64,
        tid: u32,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl ProbeWindow {
        fn spawn(arm: &str) -> Result<Self, String> {
            let seq = WINDOW_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let title = format!("rvf1727-owner-probe-{arm}-{seq}");
            let (ready_tx, ready_rx) = mpsc::channel();
            let join = std::thread::Builder::new()
                .name(format!("rf1727-owner-{arm}-{seq}"))
                .spawn(move || probe_window_thread(title, ready_tx))
                .map_err(|error| format!("spawn owner probe thread: {error}"))?;
            let (hwnd, tid) = ready_rx
                .recv_timeout(Duration::from_secs(3))
                .map_err(|error| format!("owner probe readiness: {error}"))??;
            Ok(Self {
                hwnd,
                tid,
                join: Some(join),
            })
        }
    }

    impl Drop for ProbeWindow {
        fn drop(&mut self) {
            // SAFETY: both posts are asynchronous and target only this
            // test-owned window/thread. WM_CLOSE destroys the window via
            // DefWindowProcW; WM_QUIT is the bounded fallback that ends
            // the pump even if the close cannot be dispatched first.
            #[expect(unsafe_code)]
            unsafe {
                let _ = PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
                let _ = PostThreadMessageW(self.tid, WM_QUIT, 0, 0);
            }
            if let Some(join) = self.join.take() {
                // Keep cleanup bounded even if the deliberately coupled
                // foreign-owner topology wedges this host-proxy thread. A
                // still-running thread is detached here; process teardown
                // remains the final scope and the residue row reports it.
                for _ in 0..100 {
                    if join.is_finished() {
                        let _ = join.join();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    /// The dedicated host-window thread body. `DefWindowProcW` is
    /// sufficient: the measurement is queue dispatch responsiveness,
    /// not application behavior.
    #[expect(clippy::needless_pass_by_value)]
    fn probe_window_thread(title: String, ready: mpsc::Sender<Result<(u64, u32), String>>) {
        let class = wide("Rvf1727OwnerProbeWindow");
        let title_w = wide(&title);
        let class_def = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(DefWindowProcW),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: ptr::null_mut(),
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        // SAFETY: `class_def` is a valid stack object for the duration
        // of registration. Registration may fail because an earlier arm
        // already registered this same test class; CreateWindowExW below
        // is the authoritative success check.
        #[expect(unsafe_code)]
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let mut class_def = class_def;
            class_def.hInstance = instance;
            let _ = RegisterClassW(&raw const class_def);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                96,
                64,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            if hwnd.is_null() {
                let error = GetLastError();
                let _ = ready.send(Err(format!("CreateWindowExW failed: win32 error {error}")));
                return;
            }
            // Windows does not copy the class name. The test process is
            // short-lived and creates only two of these classes; leaking
            // the tiny backing string keeps the registered class valid.
            std::mem::forget(class);
            let tid = GetCurrentThreadId();
            if ready.send(Ok((hwnd as usize as u64, tid))).is_err() {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
            let mut msg = MSG::default();
            loop {
                let got = GetMessageW(&raw mut msg, ptr::null_mut(), 0, 0);
                if got <= 0 {
                    break;
                }
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
    }

    /// Kills a wedged child on every exit path. Normal non-wedged tests
    /// own their shutdown discipline; this probe intentionally wedges
    /// the UI thread, so process death is the defined convergence.
    struct MiniHostReaper(MiniHost);

    impl MiniHostReaper {
        fn reap(&mut self) {
            if matches!(self.0.child.try_wait(), Ok(None)) {
                let _ = self.0.child.kill();
                let _ = self.0.child.wait();
            }
        }
    }

    impl Drop for MiniHostReaper {
        fn drop(&mut self) {
            self.reap();
        }
    }

    #[derive(Clone, Copy, Default)]
    struct WindowFacts {
        hwnd: u64,
        alive: bool,
        pid: u32,
        tid: u32,
        parent: u64,
        owner: u64,
        root: u64,
    }

    fn hwnd_u64(hwnd: HWND) -> u64 {
        hwnd as usize as u64
    }

    fn window_facts(hwnd: u64) -> WindowFacts {
        let mut pid = 0_u32;
        // SAFETY: pure queries on an opaque window handle; `pid` is a
        // valid out-param. Dead handles produce zero/false facts rather
        // than panicking, which is exactly what cleanup residue checks need.
        #[expect(unsafe_code)]
        unsafe {
            let hwnd = hwnd as HWND;
            let tid = GetWindowThreadProcessId(hwnd, &raw mut pid);
            WindowFacts {
                hwnd: hwnd as usize as u64,
                alive: IsWindow(hwnd) != 0,
                pid,
                tid,
                parent: hwnd_u64(GetParent(hwnd)),
                owner: hwnd_u64(GetWindow(hwnd, GW_OWNER)),
                root: hwnd_u64(GetAncestor(hwnd, GA_ROOT)),
            }
        }
    }

    struct ContainerSearch {
        pid: u32,
        hwnd: HWND,
    }

    #[expect(unsafe_code)]
    unsafe extern "system" fn find_container_window(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes this synchronously with the exact
        // search pointer passed by `find_container_once`; the pointer is
        // valid for the enumeration call and is not retained.
        #[expect(unsafe_code)]
        unsafe {
            let search = &mut *(lp as *mut ContainerSearch);
            let mut pid = 0_u32;
            let _ = GetWindowThreadProcessId(hwnd, &raw mut pid);
            if pid == search.pid {
                let mut class = [0_u16; 256];
                let len = GetClassNameW(
                    hwnd,
                    class.as_mut_ptr(),
                    i32::try_from(class.len()).unwrap_or(i32::MAX),
                );
                if len > 0 {
                    let name =
                        String::from_utf16_lossy(&class[..usize::try_from(len).unwrap_or(0)]);
                    if name == "RuviformL1GuiContainer" {
                        search.hwnd = hwnd;
                        return 0;
                    }
                }
            }
            1
        }
    }

    fn find_container_once(pid: u32) -> Option<u64> {
        let mut search = ContainerSearch {
            pid,
            hwnd: ptr::null_mut(),
        };
        // SAFETY: `search` is a valid mutable out-param for the duration
        // of the synchronous enumeration; the callback does not retain it.
        #[expect(unsafe_code)]
        unsafe {
            let _ = EnumWindows(Some(find_container_window), &raw mut search as LPARAM);
        }
        (!search.hwnd.is_null()).then(|| hwnd_u64(search.hwnd))
    }

    // The close fixture is a window-independent plugin hook, but its
    // real runner-owned top-level window is independently queried by
    // PID/class and IsWindow. Do not substitute the GUI token as an OS
    // handle or treat environment failure as success.
    struct CloseFixture {
        host: MiniHostReaper,
        _segment: Shmem,
        container: u64,
        log: std::path::PathBuf,
    }

    impl CloseFixture {
        fn new(tag: &str, mode: u8) -> Self {
            let key = unique_key(tag);
            let segment = create_segment(&key);
            let log = lifecycle_log_path(tag);
            let mut host = MiniHostReaper(MiniHost::spawn_with_env(
                &[],
                &[("RUVIFORM_GUI_CLOSE_LOG", log.to_str().unwrap())],
            ));
            host.0.expect_hello();
            assert_eq!(host.0.create_instance(0, GUI_ID, &key), Ok(WireReply::Ok));
            assert_eq!(
                host.0.command(0, WireCommand::Initialize),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.0.command(
                    0,
                    WireCommand::RestoreState {
                        bytes: vec![b'R', b'F', b'C', mode, 0]
                    }
                ),
                Ok(WireReply::Ok)
            );
            assert!(matches!(
                try_open_gui_floating(&mut host.0, 0),
                Ok(WireReply::Opened { .. })
            ));
            let pid = host.0.child.id();
            let container = find_container_once(pid).expect("runner-owned container");
            let facts = window_facts(container);
            assert!(facts.alive);
            assert_eq!(facts.pid, pid);
            Self {
                host,
                _segment: segment,
                container,
                log,
            }
        }

        fn command(&mut self, command: WireCommand) -> Result<WireReply, HostError> {
            self.host.0.command(0, command)
        }

        fn assert_refusal_retains_surface(&mut self) {
            assert_eq!(
                self.command(WireCommand::CloseGui),
                Err(HostError::PluginFailed)
            );
            assert!(window_facts(self.container).alive);
            assert_eq!(
                self.command(WireCommand::SetGuiSize {
                    size: GuiSize {
                        width: 320.0,
                        height: 240.0
                    }
                }),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                try_open_gui_floating(&mut self.host.0, 0),
                Err(HostError::PluginFailed),
                "duplicate open must not orphan the old editor"
            );
        }

        fn assert_folded(&self) {
            assert!(!window_facts(self.container).alive);
            assert!(find_container_once(self.host.0.child.id()).is_none());
        }

        fn shutdown(&mut self) {
            assert_alive(&mut self.host.0);
            self.host.0.send(&Message::Shutdown);
            assert_eq!(self.host.0.wait_exit().code(), Some(0));
        }
    }

    impl Drop for CloseFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.log);
        }
    }

    struct DockFixture {
        host: MiniHostReaper,
        _segment: Shmem,
        parent: Option<ProbeWindow>,
        gate: std::path::PathBuf,
    }

    impl Drop for DockFixture {
        fn drop(&mut self) {
            // Release the hook even when an assertion failed before `go`.
            let _ = std::fs::write(self.gate.join("go"), b"");
            self.host.reap();
            let _ = std::fs::remove_dir_all(&self.gate);
        }
    }

    impl DockFixture {
        fn new(tag: &str, mode: u8, attempts: u8) -> Self {
            let key = unique_key(tag);
            let segment = create_segment(&key);
            let gate = gate_dir(tag);
            let log = gate.join("close.log");
            std::fs::File::create_new(&log).unwrap();
            let host = MiniHostReaper(MiniHost::spawn_with_env(
                &[],
                &[
                    ("RUVIFORM_GUI_CLOSE_LOG", log.to_str().unwrap()),
                    ("RUVIFORM_GUI_RESIZE_GATE_DIR", gate.to_str().unwrap()),
                ],
            ));
            let mut fixture = Self {
                host,
                _segment: segment,
                parent: None,
                gate,
            };
            let host = &mut fixture.host.0;
            host.expect_hello();
            assert_eq!(host.create_instance(0, GUI_ID, &key), Ok(WireReply::Ok));
            assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
            assert_eq!(
                host.command(
                    0,
                    WireCommand::RestoreState {
                        bytes: vec![b'R', b'F', b'C', mode, attempts],
                    }
                ),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.command(0, WireCommand::CloseGui),
                Err(HostError::InvalidValue)
            );
            let parent = ProbeWindow::spawn(tag).unwrap();
            Self::check_parent(&parent);
            assert!(matches!(
                host.command(0, Self::open(parent.hwnd)),
                Ok(WireReply::Opened { .. })
            ));
            fixture.parent = Some(parent);
            fixture.check_hooks(0);
            fixture
        }

        fn open(hwnd: u64) -> WireCommand {
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Docked,
                parent: ParentLease::new(7, hwnd),
                size: GuiSize {
                    width: 320.0,
                    height: 240.0,
                },
            }
        }

        fn resize(width: f64) -> WireCommand {
            WireCommand::SetGuiSize {
                size: GuiSize {
                    width,
                    height: 240.0,
                },
            }
        }

        fn check_parent(parent: &ProbeWindow) {
            let facts = window_facts(parent.hwnd);
            assert!(facts.alive);
            assert_eq!(
                (facts.pid, facts.tid, facts.parent),
                (std::process::id(), parent.tid, 0)
            );
        }

        fn lose_parent(&mut self) {
            let parent = self.parent.take().unwrap();
            Self::check_parent(&parent);
            let hwnd = parent.hwnd;
            drop(parent);
            assert!(!window_facts(hwnd).alive);
        }

        fn check_hooks(&self, expected: usize) {
            let rows = lifecycle_log(&self.gate.join("close.log"));
            assert_eq!(rows, vec!["close"; expected]);
        }

        fn finish(mut self, expected: usize) {
            assert_eq!(
                self.host.0.command(0, WireCommand::DestroyInstance),
                Ok(WireReply::Ok)
            );
            self.check_hooks(expected);
            self.host.0.send(&Message::Shutdown);
            assert_eq!(self.host.0.wait_exit().code(), Some(0));
            assert!(matches!(
                self.host.0.inbound.recv_timeout(TIMEOUT),
                Ok(Err(_))
            ));
            self.check_hooks(expected);
        }

        fn queued_close(&mut self) -> Result<WireReply, HostError> {
            let start = Instant::now();
            let slow = self.host.0.send_command(0, Self::resize(321.0));
            wait_armed(&self.gate, "gui.resize");
            let queued = self.host.0.send_command(0, Self::resize(320.0));
            let close = self.host.0.send_command(0, WireCommand::CloseGui);
            // Scan passes the blocked UI queue only after both commands were read.
            assert_eq!(expect_scanned(self.host.0.scan()).len(), 5);
            assert!(matches!(
                self.host.0.inbound.try_recv(),
                Err(mpsc::TryRecvError::Empty)
            ));
            self.check_hooks(0);
            self.lose_parent();
            gate_open(&self.gate);
            assert!(start.elapsed() < TIMEOUT);
            let mut replies = recv_replies(&mut self.host.0, 0, &[slow, queued, close]);
            assert_eq!(replies[&slow], Err(HostError::WindowLost));
            assert_eq!(replies[&queued], Err(HostError::InvalidValue));
            replies.remove(&close).unwrap()
        }

        fn serial_close(&mut self) -> Result<WireReply, HostError> {
            self.lose_parent();
            assert_eq!(
                self.host.0.command(0, Self::resize(320.0)),
                Err(HostError::WindowLost)
            );
            self.check_hooks(1);
            let replacement = ProbeWindow::spawn("replacement").unwrap();
            assert_eq!(
                self.host.0.command(0, Self::open(replacement.hwnd)),
                Err(HostError::InvalidValue)
            );
            self.check_hooks(1);
            self.host.0.command(0, WireCommand::CloseGui)
        }
    }

    fn check_compensation(tag: &str, first: fn(&mut DockFixture) -> Result<WireReply, HostError>) {
        for (mode, attempts, hooks) in [(1, 1, 1), (1, 0, 2), (2, 0, 2)] {
            let mut fixture = DockFixture::new(tag, mode, attempts);
            let close = first(&mut fixture);
            fixture.check_hooks(hooks);
            let again = fixture.host.0.command(0, WireCommand::CloseGui);
            if mode == 2 {
                assert_eq!(close, Err(HostError::PluginFailed));
                assert_eq!(again, Err(HostError::PluginFailed));
                fixture.check_hooks(3);
                fixture.finish(4);
            } else {
                assert_eq!(close, Ok(WireReply::Ok));
                assert_eq!(again, Err(HostError::InvalidValue));
                fixture.check_hooks(hooks);
                fixture.finish(hooks);
            }
        }
    }

    #[test]
    fn inflight_dock_loss_fences_queued_resize() {
        check_compensation("dock-queued", DockFixture::queued_close);
    }

    #[test]
    fn lost_docked_parent_compensation() {
        check_compensation("dock-serial", DockFixture::serial_close);
    }

    #[test]
    fn failed_dock_replacement_preserves_original() {
        let mut fixture = DockFixture::new("dock-live", 1, 1);
        let replacement = ProbeWindow::spawn("stale").unwrap();
        let stale = replacement.hwnd;
        drop(replacement);
        assert!(!window_facts(stale).alive);
        assert_eq!(
            fixture.host.0.command(0, DockFixture::open(stale)),
            Err(HostError::WindowLost)
        );
        DockFixture::check_parent(fixture.parent.as_ref().unwrap());
        assert_eq!(
            fixture.host.0.command(0, DockFixture::resize(320.0)),
            Ok(WireReply::Ok)
        );
        fixture.check_hooks(0);
        assert_eq!(
            fixture.host.0.command(0, WireCommand::CloseGui),
            Ok(WireReply::Ok)
        );
        fixture.check_hooks(1);
        fixture.finish(1);
    }

    #[test]
    fn close_failure_retains_window_until_retry_then_folds() {
        let mut fixture = CloseFixture::new("close-once", 1);
        fixture.assert_refusal_retains_surface();
        assert_eq!(
            fixture.command(WireCommand::SaveState),
            Ok(WireReply::State {
                bytes: vec![b'R', b'F', b'C', 1, 1]
            })
        );
        assert_eq!(fixture.command(WireCommand::CloseGui), Ok(WireReply::Ok));
        fixture.assert_folded();
        assert_eq!(
            fixture.command(WireCommand::CloseGui),
            Err(HostError::InvalidValue)
        );
        assert_eq!(
            fixture.command(WireCommand::DestroyInstance),
            Ok(WireReply::Ok)
        );
        assert_eq!(lifecycle_log(&fixture.log), ["close", "close"]);
        fixture.shutdown();
    }

    #[test]
    fn close_failure_persistent_error_is_best_effort_retire_not_residue() {
        let mut fixture = CloseFixture::new("close-always", 2);
        for _ in 0..2 {
            fixture.assert_refusal_retains_surface();
        }
        assert_eq!(
            fixture.command(WireCommand::DestroyInstance),
            Ok(WireReply::Ok)
        );
        fixture.assert_folded();
        assert_eq!(lifecycle_log(&fixture.log), ["close", "close", "close"]);
        assert_eq!(
            fixture.command(WireCommand::CloseGui),
            Err(HostError::InvalidHandle)
        );
        // The container is gone before process shutdown, not merely
        // cleaned up by the operating system as a result of process exit.
        fixture.shutdown();
    }

    #[test]
    fn close_failure_inflight_wedge_defers_destroy_until_kill() {
        let mut fixture = CloseFixture::new("close-wedge", 3);
        fixture.host.0.send_command(0, WireCommand::CloseGui);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if std::fs::read_to_string(&fixture.log)
                .is_ok_and(|log| log.lines().any(|line| line == "close"))
            {
                break;
            }
            assert!(Instant::now() < deadline, "close hook never reached");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The positive hook marker establishes the interleaving: no
        // arbitrary sleep is used to assume close has started.
        assert_eq!(expect_scanned(fixture.host.0.scan()).len(), 5);
        assert!(window_facts(fixture.container).alive);
        fixture.host.0.send_command(
            0,
            WireCommand::SetGuiSize {
                size: GuiSize {
                    width: 320.0,
                    height: 240.0,
                },
            },
        );
        fixture.host.0.send_command(0, WireCommand::DestroyInstance);
        assert!(matches!(
            fixture
                .host
                .0
                .inbound
                .recv_timeout(Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        assert!(window_facts(fixture.container).alive);
        assert_alive(&mut fixture.host.0);
        // Raw wire has no host-owned timeout. Here the test supplies
        // the OS kill; the composite-host test checks its real deadline.
        fixture.host.0.child.kill().expect("kill wedged child");
        assert!(!fixture.host.0.wait_exit().success());
        assert!(!window_facts(fixture.container).alive);
    }

    fn dispatch_probe(hwnd: u64, timeout_ms: u32) -> (bool, f64, u32) {
        let mut result = 0_usize;
        let start = Instant::now();
        // SAFETY: `result` is a valid out-param and WM_NULL carries no
        // payload. The timeout bounds the cross-thread wait. SetLastError
        // makes the failure code meaningful to the evidence row.
        #[expect(unsafe_code)]
        unsafe {
            SetLastError(0);
            let ok = SendMessageTimeoutW(
                hwnd as HWND,
                WM_NULL,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                timeout_ms,
                &raw mut result,
            ) != 0;
            (ok, start.elapsed().as_secs_f64() * 1000.0, GetLastError())
        }
    }

    fn post_input_like_key(container: u64, down: bool) -> bool {
        // SAFETY: this is explicitly a window-message post to one
        // process-tree-scoped test window, not SendInput or physical input.
        // The wedged receiver never dispatches it; the post only seeds the
        // input-plane contrast being measured.
        #[expect(unsafe_code)]
        unsafe {
            PostMessageW(
                container as HWND,
                if down { WM_KEYDOWN } else { WM_KEYUP },
                0x41,
                0,
            ) != 0
        }
    }

    fn detach_probe(id_attach: u32, id_attach_to: u32) -> (bool, u32) {
        // SAFETY: both ids are observed window-owner thread ids. The
        // caller need not be either thread. SetLastError makes a FALSE
        // result auditable. The BOOL is raw evidence only, never a
        // one-call isolation proof.
        #[expect(unsafe_code)]
        unsafe {
            SetLastError(0);
            let ok = AttachThreadInput(id_attach, id_attach_to, 0) != 0;
            (ok, GetLastError())
        }
    }

    fn gui_info_fields(label: &str, tid: u32) -> String {
        let mut info = GUITHREADINFO {
            cbSize: u32::try_from(size_of::<GUITHREADINFO>()).unwrap_or(u32::MAX),
            ..GUITHREADINFO::default()
        };
        // SAFETY: `info` is a valid, correctly sized out-param; this is
        // a read-only observation of the named thread.
        #[expect(unsafe_code)]
        let ok = unsafe { GetGUIThreadInfo(tid, &raw mut info) } != 0;
        if ok {
            format!(
                "{label}_tid={tid} {label}_active={} {label}_focus={} {label}_capture={}",
                info.hwndActive as usize, info.hwndFocus as usize, info.hwndCapture as usize
            )
        } else {
            format!("{label}_tid={tid} {label}_gui_info_error=1")
        }
    }

    #[expect(clippy::struct_excessive_bools)]
    struct ArmOutcome {
        unsupported: bool,
        owner_matches_expectation: bool,
        cross_process: bool,
        cross_thread: bool,
        wedge_observed: bool,
        host_before_ok: bool,
        host_after_ok: bool,
        audio_ok: bool,
        detach_ok: bool,
        cleanup_ok: bool,
    }

    fn wire_ok(host: &mut MiniHost, instance: u32, command: WireCommand) -> Result<(), String> {
        match host.command(instance, command) {
            Ok(WireReply::Ok) => Ok(()),
            other => Err(format!("wire command returned {other:?}")),
        }
    }

    /// Runs one wedged-L1 arm. The ownerless control and the foreign-owner
    /// arm share the same wire commands, owner-window lifetime, wedge,
    /// input-like posts, observer probes, sibling-gain audio check, and
    /// cleanup discipline.
    #[expect(clippy::too_many_lines)]
    fn run_owner_arm(foreign: bool, evidence: &mut Evidence) -> ArmOutcome {
        let arm = if foreign { "foreign" } else { "control" };
        evidence.row(
            arm,
            "arm.start",
            "Info",
            "input_origin=PostMessageW-window-message-only physical_input=not_injected send_input=not_used",
        );
        let mut outcome = ArmOutcome {
            unsupported: false,
            owner_matches_expectation: false,
            cross_process: false,
            cross_thread: false,
            wedge_observed: false,
            host_before_ok: false,
            host_after_ok: false,
            audio_ok: false,
            detach_ok: false,
            cleanup_ok: false,
        };
        let owner_window = match ProbeWindow::spawn(arm) {
            Ok(window) => window,
            Err(error) => {
                evidence.row(
                    arm,
                    "owner-window",
                    "Unsupported",
                    &format!("error={error}"),
                );
                outcome.unsupported = true;
                return outcome;
            }
        };
        evidence.row(
            arm,
            "owner-window",
            "Info",
            &format!(
                "host_hwnd={} host_tid={} host_pid={} hidden=1 process_tree_scoped=1",
                owner_window.hwnd,
                owner_window.tid,
                std::process::id()
            ),
        );

        let key = unique_key(if foreign {
            "rf27foreign"
        } else {
            "rf27control"
        });
        let mut segment = create_segment(&key);
        let owner_text = owner_window.hwnd.to_string();
        let env: Vec<(&str, &str)> = if foreign {
            vec![
                ("RUVIFORM_GUI_WEDGE", "1"),
                ("RUVIFORM_TEST_FOREIGN_OWNER_HWND", owner_text.as_str()),
            ]
        } else {
            vec![("RUVIFORM_GUI_WEDGE", "1")]
        };
        let mut host = MiniHostReaper(MiniHost::spawn_with_env(&[], &env));
        host.0.expect_hello();
        let child_pid = host.0.child.id();

        let gui_instance = 0;
        let gain_instance = 1;
        for (instance, plugin) in [(gui_instance, GUI_ID), (gain_instance, GAIN_ID)] {
            match host.0.create_instance(instance, plugin, &key) {
                Ok(WireReply::Ok) => {}
                other => {
                    evidence.row(
                        arm,
                        "wire.setup",
                        "Fail",
                        &format!("error=create_instance_{instance}_{other:?}"),
                    );
                    return outcome;
                }
            }
        }
        for instance in [gui_instance, gain_instance] {
            if let Err(error) = wire_ok(&mut host.0, instance, WireCommand::Initialize) {
                evidence.row(arm, "wire.setup", "Fail", &format!("error={error}"));
                return outcome;
            }
            let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
            if let Err(error) = wire_ok(&mut host.0, instance, WireCommand::Activate { config }) {
                evidence.row(arm, "wire.setup", "Fail", &format!("error={error}"));
                return outcome;
            }
        }
        if let Err(error) = wire_ok(&mut host.0, gain_instance, WireCommand::StartProcessing) {
            evidence.row(arm, "wire.setup", "Fail", &format!("error={error}"));
            return outcome;
        }

        let open_seq = host.0.send_command(
            gui_instance,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Floating,
                parent: ParentLease::new(0, 0),
                size: GuiSize {
                    width: 320.0,
                    height: 240.0,
                },
            },
        );
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut container = 0_u64;
        let mut open_error = None;
        while Instant::now() < deadline && container == 0 && open_error.is_none() {
            container = find_container_once(child_pid).unwrap_or(0);
            if container != 0 {
                break;
            }
            match host.0.inbound.try_recv() {
                Ok(Ok(Message::Reply {
                    seq,
                    instance,
                    result,
                })) => {
                    if seq == open_seq && instance == gui_instance {
                        open_error = Some(format!("open_reply={result:?}"));
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(reason)) => open_error = Some(format!("child_stream={reason}")),
                Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(20)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    open_error = Some("child_stream=disconnected".to_owned());
                }
            }
        }
        if container == 0 {
            let reason = open_error.unwrap_or_else(|| "container_not_found".to_owned());
            let verdict = if reason.contains("Err(Ipc)") {
                "Unsupported"
            } else {
                "Fail"
            };
            evidence.row(arm, "container-discovery", verdict, &reason);
            outcome.unsupported = verdict == "Unsupported";
            return outcome;
        }

        let host_facts = window_facts(owner_window.hwnd);
        let container_facts = window_facts(container);
        outcome.cross_process =
            container_facts.pid != 0 && container_facts.pid != std::process::id();
        outcome.cross_thread = container_facts.tid != 0 && container_facts.tid != owner_window.tid;
        outcome.owner_matches_expectation = if foreign {
            container_facts.owner == owner_window.hwnd
        } else {
            container_facts.owner == 0
        };
        evidence.row(
            arm,
            "topology",
            if outcome.owner_matches_expectation && outcome.cross_process && outcome.cross_thread {
                "Pass"
            } else {
                "Fail"
            },
            &format!(
                "host_hwnd={} host_tid={} host_pid={} container_hwnd={} container_tid={} container_pid={} child_pid={} container_parent={} container_owner={} container_root={} expected_owner={} cross_process={} cross_thread={} foreign_hook={}",
                owner_window.hwnd,
                owner_window.tid,
                std::process::id(),
                container,
                container_facts.tid,
                container_facts.pid,
                child_pid,
                container_facts.parent,
                container_facts.owner,
                container_facts.root,
                if foreign { owner_window.hwnd } else { 0 },
                bit(outcome.cross_process),
                bit(outcome.cross_thread),
                bit(foreign),
            ),
        );
        evidence.row(
            arm,
            "gui-thread-info.initial",
            "Info",
            &format!(
                "{} {}",
                gui_info_fields("host", owner_window.tid),
                gui_info_fields("container", container_facts.tid)
            ),
        );
        debug_assert!(host_facts.alive);

        let (host_before_ok, host_before_ms, host_before_err) =
            dispatch_probe(owner_window.hwnd, 500);
        let (container_probe_ok, container_probe_ms, container_probe_err) =
            dispatch_probe(container, 500);
        outcome.host_before_ok = host_before_ok;
        outcome.wedge_observed = !container_probe_ok;
        evidence.row(
            arm,
            "observer.before-input",
            "Info",
            &format!(
                "probe_origin=independent-orchestrator-thread SendMessageTimeoutW=WM_NULL host_ok={} host_ms={host_before_ms:.3} host_error={host_before_err} container_ok={} container_ms={container_probe_ms:.3} container_error={container_probe_err} wedged={}",
                bit(host_before_ok),
                bit(container_probe_ok),
                bit(outcome.wedge_observed),
            ),
        );

        let posts = [
            post_input_like_key(container, true),
            post_input_like_key(container, false),
            post_input_like_key(container, true),
            post_input_like_key(container, false),
        ];
        std::thread::sleep(Duration::from_millis(250));
        let (host_after_ok, host_after_ms, host_after_err) = dispatch_probe(owner_window.hwnd, 500);
        outcome.host_after_ok = host_after_ok;
        evidence.row(
            arm,
            "observer.after-input-post",
            "Info",
            &format!(
                "post_count=4 post_results={}{}{}{} target=container-only host_ok={} host_ms={host_after_ms:.3} host_error={host_after_err} interpretation=posted-input-contrast-not-physical-input-proof",
                bit(posts[0]), bit(posts[1]), bit(posts[2]), bit(posts[3]), bit(host_after_ok),
            ),
        );

        write_in_slot(
            &mut segment,
            0,
            4,
            1,
            &[],
            None,
            &[vec![2.0_f32, -2.0, 0.5, -0.5]],
        );
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        host.0.block_in(0, gain_instance);
        let process = expect_block_done(&mut host.0, 0, gain_instance);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let (frames, channels, _result, samples) = read_out_slot(&segment, 0);
        outcome.audio_ok = process.status == ProcessStatus::Continue
            && frames == 4
            && channels == 1
            && samples
                .first()
                .is_some_and(|channel| channel.as_slice() == [2.0_f32, -2.0, 0.5, -0.5]);
        evidence.row(
            arm,
            "audio.sibling-gain",
            if outcome.audio_ok { "Pass" } else { "Fail" },
            &format!(
                "instance={gain_instance} status={:?} frames={frames} channels={channels} exact_samples={} observation=independent-blockdone-and-shm-readback",
                process.status,
                bit(outcome.audio_ok),
            ),
        );

        let (detach_exact, detach_exact_error) =
            detach_probe(owner_window.tid, container_facts.tid);
        let (detach_reverse, detach_reverse_error, reverse_attempted) = if detach_exact {
            (false, 0, false)
        } else {
            let (ok, error) = detach_probe(container_facts.tid, owner_window.tid);
            (ok, error, true)
        };
        outcome.detach_ok = detach_exact || detach_reverse;
        evidence.row(
            arm,
            "input-queue.detach-probe",
            if outcome.detach_ok == foreign { "Pass" } else { "Fail" },
            &format!(
                "exact_bool={} exact_error={detach_exact_error} reverse_attempted={} reverse_bool={} reverse_error={detach_reverse_error} interpretation=raw-repeated-detach-input-not-isolation-proof measured_after_behavioral_probes=1",
                bit(detach_exact),
                bit(reverse_attempted),
                bit(detach_reverse),
            ),
        );
        evidence.row(
            arm,
            "gui-thread-info.final",
            "Info",
            &format!(
                "{} {}",
                gui_info_fields("host", owner_window.tid),
                gui_info_fields("container", container_facts.tid)
            ),
        );

        if matches!(host.0.child.try_wait(), Ok(None)) {
            let _ = host.0.child.kill();
            let _ = host.0.child.wait();
        }
        let cleanup_deadline = Instant::now() + Duration::from_secs(2);
        while window_facts(container).alive && Instant::now() < cleanup_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let container_residue = window_facts(container).alive;
        drop(owner_window);
        let host_residue = window_facts(host_facts.root).alive && host_facts.root != 0;
        outcome.cleanup_ok = !container_residue && !host_residue;
        evidence.row(
            arm,
            "cleanup.residue",
            if outcome.cleanup_ok { "Pass" } else { "Fail" },
            &format!(
                "container_residue={} host_residue={} tree_scoped_cleanup=1 time_limited=1",
                bit(container_residue),
                bit(host_residue),
            ),
        );
        outcome
    }

    struct PopupSearch {
        pid: u32,
        hwnd: HWND,
    }

    #[expect(unsafe_code)]
    unsafe extern "system" fn find_popup_window(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes this synchronously with the exact
        // search pointer passed by `find_popup_once`; the pointer is valid
        // for the enumeration call and is not retained.
        #[expect(unsafe_code)]
        unsafe {
            let search = &mut *(lp as *mut PopupSearch);
            let mut pid = 0_u32;
            let _ = GetWindowThreadProcessId(hwnd, &raw mut pid);
            if pid == search.pid {
                let mut title = [0_u16; 256];
                let len = GetWindowTextW(
                    hwnd,
                    title.as_mut_ptr(),
                    i32::try_from(title.len()).unwrap_or(i32::MAX),
                );
                if len > 0 {
                    let title =
                        String::from_utf16_lossy(&title[..usize::try_from(len).unwrap_or(0)]);
                    if title.starts_with("rvf-test-editor-popup-") {
                        search.hwnd = hwnd;
                        return 0;
                    }
                }
            }
            1
        }
    }

    fn find_popup_once(pid: u32) -> Option<u64> {
        let mut search = PopupSearch {
            pid,
            hwnd: ptr::null_mut(),
        };
        // SAFETY: `search` is a valid mutable out-param for the duration
        // of the synchronous enumeration; the callback does not retain it.
        #[expect(unsafe_code)]
        unsafe {
            let _ = EnumWindows(Some(find_popup_window), &raw mut search as LPARAM);
        }
        (!search.hwnd.is_null()).then(|| hwnd_u64(search.hwnd))
    }

    fn owner_chain(hwnd: u64) -> Vec<WindowFacts> {
        let mut chain = Vec::new();
        let mut seen = vec![hwnd];
        let mut current = hwnd;
        for _ in 0..8 {
            let owner = window_facts(current).owner;
            if owner == 0 || seen.contains(&owner) {
                break;
            }
            seen.push(owner);
            let facts = window_facts(owner);
            chain.push(facts);
            current = owner;
        }
        chain
    }

    fn owner_chain_fields(chain: &[WindowFacts]) -> String {
        if chain.is_empty() {
            return "owner_chain=empty".to_owned();
        }
        let entries = chain
            .iter()
            .enumerate()
            .map(|(index, facts)| {
                format!(
                    "{index}:hwnd{}:pid{}:tid{}:alive{}",
                    facts.hwnd,
                    facts.pid,
                    facts.tid,
                    bit(facts.alive)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!("owner_chain={entries}")
    }

    fn wait_for_window(pid: u32, popup: bool) -> Option<u64> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let found = if popup {
                find_popup_once(pid)
            } else {
                find_container_once(pid)
            };
            if found.is_some() {
                return found;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    /// Drives one real ABI editor through the production Floating path,
    /// opens its `Dialog` popup through the wire, and independently records
    /// the popup's owner chain. The pass oracle is narrow: the popup may
    /// be plugin-owned inside the child, but no owner-chain node may belong
    /// to another process or to a different thread. A same-process
    /// cross-thread owner is still the dangerous topology rf#1727 rejects.
    #[expect(clippy::too_many_lines)]
    fn run_real_popup_lane(abi: &str, program: &std::path::Path, evidence: &mut Evidence) -> bool {
        evidence.row(
            abi,
            "popup.start",
            "Info",
            "input_origin=no-input-injected query_origin=independent-window-enumeration physical_input=not_injected send_input=not_used modal=NotRun-no-modal-kind-in-wire-or-fixture",
        );
        let key = unique_key(match abi {
            "vst3" => "rf27popvst3",
            _ => "rf27popclap",
        });
        let _segment = create_segment(&key);
        let mut host = MiniHostReaper(MiniHost::spawn_program_with_env(
            program.as_os_str(),
            &[],
            &[],
        ));
        host.0.expect_hello();
        let child_pid = host.0.child.id();
        let descriptors = expect_scanned(host.0.scan());
        let Some(editor) = descriptors
            .iter()
            .find(|descriptor| descriptor.name == "test_editor")
        else {
            evidence.row(
                abi,
                "popup.setup",
                "Fail",
                "error=test_editor-descriptor-missing",
            );
            return false;
        };
        let editor_id = editor.id.clone();
        let instance = 0;
        if host.0.create_instance(instance, &editor_id, &key) != Ok(WireReply::Ok) {
            evidence.row(abi, "popup.setup", "Fail", "error=create-instance");
            return false;
        }
        if wire_ok(&mut host.0, instance, WireCommand::Initialize).is_err() {
            evidence.row(abi, "popup.setup", "Fail", "error=initialize");
            return false;
        }
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
        if wire_ok(&mut host.0, instance, WireCommand::Activate { config }).is_err() {
            evidence.row(abi, "popup.setup", "Fail", "error=activate");
            return false;
        }
        match try_open_gui_floating(&mut host.0, instance) {
            Ok(WireReply::Opened { .. }) => {}
            Err(HostError::Ipc) => {
                evidence.row(
                    abi,
                    "popup.open",
                    "Unsupported",
                    "reason=interactive-container-creation-returned-Ipc",
                );
                return true;
            }
            other => {
                evidence.row(abi, "popup.open", "Fail", &format!("error=open-{other:?}"));
                return false;
            }
        }
        let Some(container) = wait_for_window(child_pid, false) else {
            evidence.row(abi, "popup.container", "Fail", "error=container-not-found");
            return false;
        };
        let open_popup = host.0.command(
            instance,
            WireCommand::SetGuiPopup {
                kind: GuiPopupKind::Dialog,
                open: 1,
            },
        );
        if open_popup != Ok(WireReply::Ok) {
            evidence.row(
                abi,
                "popup.open-dialog",
                "Fail",
                &format!("error=popup-open-{open_popup:?}"),
            );
            return false;
        }
        let Some(popup) = wait_for_window(child_pid, true) else {
            evidence.row(abi, "popup.discovery", "Fail", "error=popup-not-found");
            return false;
        };

        let container_facts = window_facts(container);
        let popup_facts = window_facts(popup);
        let chain = owner_chain(popup);
        let foreign_chain = chain
            .iter()
            .any(|facts| facts.pid != 0 && facts.pid != child_pid);
        let cross_thread_chain = chain
            .iter()
            .any(|facts| facts.tid != 0 && facts.tid != popup_facts.tid);
        let direct_owner = popup_facts.owner;
        let topology_pass = popup_facts.alive
            && popup_facts.pid == child_pid
            && container_facts.alive
            && container_facts.pid == child_pid
            && !foreign_chain
            && !cross_thread_chain;
        evidence.row(
            abi,
            "popup.topology",
            if topology_pass { "Pass" } else { "Fail" },
            &format!(
                "child_pid={} host_pid={} container={} container_tid={} container_pid={} container_owner={} popup={} popup_tid={} popup_pid={} popup_parent={} popup_owner={} popup_root={} direct_owner_in_child={} foreign_owner_chain={} cross_thread_owner_chain={} {}",
                child_pid,
                std::process::id(),
                container,
                container_facts.tid,
                container_facts.pid,
                container_facts.owner,
                popup,
                popup_facts.tid,
                popup_facts.pid,
                popup_facts.parent,
                popup_facts.owner,
                popup_facts.root,
                bit(direct_owner != 0 && window_facts(direct_owner).pid == child_pid),
                bit(foreign_chain),
                bit(cross_thread_chain),
                owner_chain_fields(&chain),
            ),
        );

        let close_popup = host.0.command(
            instance,
            WireCommand::SetGuiPopup {
                kind: GuiPopupKind::Dialog,
                open: 0,
            },
        );
        let close_gui = host.0.command(instance, WireCommand::CloseGui);
        let deactivate = host.0.command(instance, WireCommand::Deactivate);
        let destroy = host.0.command(instance, WireCommand::DestroyInstance);
        host.0.send(&Message::Shutdown);
        let exit = host.0.wait_exit().code() == Some(0);
        let popup_residue = window_facts(popup).alive;
        let container_residue = window_facts(container).alive;
        let cleanup_pass = close_popup == Ok(WireReply::Ok)
            && close_gui == Ok(WireReply::Ok)
            && deactivate == Ok(WireReply::Ok)
            && destroy == Ok(WireReply::Ok)
            && exit
            && !popup_residue
            && !container_residue;
        evidence.row(
            abi,
            "popup.cleanup",
            if cleanup_pass { "Pass" } else { "Fail" },
            &format!(
                "close_popup={close_popup:?} close_gui={close_gui:?} deactivate={deactivate:?} destroy={destroy:?} exit0={} popup_residue={} container_residue={}",
                bit(exit),
                bit(popup_residue),
                bit(container_residue),
            ),
        );
        topology_pass && cleanup_pass
    }

    /// Shipping-path popup topology for the real VST3 editor fixture. This
    /// is separate from the mock wedge contrast: it does not reconstruct a
    /// foreign owner; it verifies that the production ownerless Floating
    /// topology does not silently create one through `GuiPopupKind::Dialog`.
    #[test]
    #[ignore = "requires the workspace-built VST3 fixture cdylib and l1-runner"]
    fn e2e_vst3_popup_owner_topology_rf1727() {
        let runner = real_abi_runner(
            "ruviform-plugin-test-vst3-l1-runner",
            "cargo build -p ruviform-plugin-test-vst3 --features c3-fixture",
        );
        let mut evidence =
            Evidence::create_named("popup-topology-vst3").expect("create popup evidence");
        eprintln!("rf1727 VST3 popup evidence: {}", evidence.path.display());
        assert!(run_real_popup_lane("vst3", &runner, &mut evidence));
    }

    /// Shipping-path popup topology for the real CLAP editor fixture, with
    /// the same narrow no-foreign-owner-chain oracle as the VST3 lane.
    #[test]
    #[ignore = "requires the workspace-built CLAP fixture cdylib and l1-runner"]
    fn e2e_clap_popup_owner_topology_rf1727() {
        let runner = real_abi_runner(
            "ruviform-plugin-test-clap-l1-runner",
            "cargo build -p ruviform-plugin-test-clap --features c5-fixture",
        );
        let mut evidence =
            Evidence::create_named("popup-topology-clap").expect("create popup evidence");
        eprintln!("rf1727 CLAP popup evidence: {}", evidence.path.display());
        assert!(run_real_popup_lane("clap", &runner, &mut evidence));
    }

    /// Real-window contrast for rf#1727. The control is the shipping
    /// zero-payload Floating topology; the foreign arm uses only the mock
    /// fixture's explicit test hook to reconstruct the refused owner edge.
    /// The test is ignored because it requires an interactive Windows
    /// desktop and intentionally wedges one disposable child UI thread.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn e2e_floating_foreign_owner_input_queue_contrast() {
        let mut evidence = Evidence::create().expect("create rf1727 evidence");
        eprintln!(
            "rf1727 owner contrast evidence: {}",
            evidence.path.display()
        );
        evidence.row(
            "run",
            "start",
            "Info",
            "schema=rvf1727-owner-queue-v1 physical_input=NotRun send_input=NotRun injection_origin=PostMessageW-window-message-only popup_modal=NotRun-mock-fixture-has-no-popup-surface",
        );
        let control = run_owner_arm(false, &mut evidence);
        if control.unsupported {
            evidence.row(
                "foreign",
                "arm",
                "NotRun",
                "reason=control-container-creation-environment-blocked",
            );
            evidence.row(
                "run",
                "summary",
                "Unsupported",
                "reason=interactive-window-unavailable",
            );
            return;
        }
        let foreign = run_owner_arm(true, &mut evidence);
        if foreign.unsupported {
            evidence.row(
                "run",
                "summary",
                "Unsupported",
                "reason=interactive-window-unavailable",
            );
            return;
        }

        let pass = control.owner_matches_expectation
            && foreign.owner_matches_expectation
            && control.cross_process
            && foreign.cross_process
            && control.cross_thread
            && foreign.cross_thread
            && control.wedge_observed
            && foreign.wedge_observed
            && control.host_before_ok
            && control.host_after_ok
            && foreign.host_before_ok
            && foreign.host_after_ok
            && control.audio_ok
            && foreign.audio_ok
            && !control.detach_ok
            && foreign.detach_ok
            && control.cleanup_ok
            && foreign.cleanup_ok;
        evidence.row(
            "run",
            "summary",
            if pass { "Pass" } else { "Fail" },
            &format!(
                "control_ownerless={} foreign_owner_coupled={} host_response_control={} host_response_foreign={} audio_control={} audio_foreign={} behavioral_host_stall=not_reproduced_under_postmessage-only residual_risk=physical-input+os-activation-focus+third-party-popup-modal-behavior real-fixture-popup-topology=measured-separately note=detach-bool-is-contrast-evidence-not-isolation-proof popup_modal_in_this_mock_contrast=NotRun physical_input=NotRun",
                bit(control.owner_matches_expectation),
                bit(foreign.owner_matches_expectation),
                bit(control.host_after_ok),
                bit(foreign.host_after_ok),
                bit(control.audio_ok),
                bit(foreign.audio_ok),
            ),
        );
        assert!(
            pass,
            "rf1727 owner contrast failed; evidence rows above carry the arm details"
        );
    }
}

/// Wire-v6 floating round trip: `OpenGui{Floating}` → `Opened{gui,
/// caps}` with `caps & 0x82 == 0x82` (`float|close`, the runner-
/// mechanism bits — the fixture's window-independent `open_gui`
/// succeeds once the container exists), every marshaled verb
/// (`SetGuiSize`/`SetGuiVisibility`/`SetGuiFocus`/`SendGuiKey`)
/// answering `Ok`, a second `OpenGui` returning the plugin's own
/// ≤1-surface decline (`PluginFailed`), `CloseGui` → `Ok` + the
/// no-surface `InvalidValue`, and a `DestroyInstance` with a live
/// surface folding cleanly into exit(0). An env-blocked container
/// creation answers `Err(Ipc)` — the defined vocabulary, asserted
/// as such with the child still serving.
#[test]
#[cfg(windows)]
fn e2e_gui_floating_open_and_verb_round_trip() {
    let key = unique_key("gui-open");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );

    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { gui, capabilities }) => {
            assert_eq!(
                capabilities & 0x82,
                0x82,
                "Opened caps must carry the float|close runner bits"
            );
            assert!(gui.raw() != 0, "the fixture mints token handles");
            eprintln!("gui e2e: container path observed (Opened)");
        }
        Err(HostError::Ipc) => {
            // Session-0 window station — container creation is the
            // defined `Err(Ipc)`; the child still serves commands.
            eprintln!("gui e2e: env-blocked — container creation reported Err(Ipc)");
            assert_alive(&mut host);
            host.send(&Message::Shutdown);
            assert_eq!(host.wait_exit().code(), Some(0));
            return;
        }
        other => panic!("expected Opened or Err(Ipc), got {other:?}"),
    }

    // Every marshaled verb answers on the UI-thread path — the
    // wire-v8 pair (tag 29/30) included.
    for cmd in [
        WireCommand::SetGuiSize {
            size: GuiSize {
                width: 320.0,
                height: 240.0,
            },
        },
        WireCommand::SetGuiVisibility { visible: 1 },
        WireCommand::SetGuiVisibility { visible: 0 },
        WireCommand::SetGuiFocus { focused: 1 },
        WireCommand::SendGuiKey {
            event: gui_key_event(),
        },
        WireCommand::SetGuiFocusTarget {
            target: GuiFocusTarget::Editor,
        },
        WireCommand::SetGuiFocusTarget {
            target: GuiFocusTarget::EditorElement { element: 7 },
        },
        WireCommand::SetGuiPopup {
            kind: GuiPopupKind::ChildWindow,
            open: 1,
        },
        WireCommand::SetGuiPopup {
            kind: GuiPopupKind::Dialog,
            open: 0,
        },
    ] {
        assert_eq!(
            host.command(instance, cmd),
            Ok(WireReply::Ok),
            "marshaled GUI verb must round-trip to Ok"
        );
    }

    // A second `OpenGui` is the plugin's own decline — the
    // ≤1-surface rule lives in the hook, never in a runner gate.
    assert_eq!(
        try_open_gui_floating(&mut host, instance),
        Err(HostError::PluginFailed)
    );

    // `CloseGui` → `Ok`; a second close is the no-surface vocabulary.
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Err(HostError::InvalidValue)
    );

    // A live surface folds with `DestroyInstance` — reopen, destroy,
    // exit(0). (Reopen env-blocked destroys the still surface-less
    // entry just as cleanly.)
    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { .. }) | Err(HostError::Ipc) => {}
        other => panic!("expected Opened or Err(Ipc), got {other:?}"),
    }
    assert_eq!(
        host.command(instance, WireCommand::DestroyInstance),
        Ok(WireReply::Ok)
    );
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// The window-independent defined rejections (deterministic even in
/// a session-0 environment — no container work ever happens): every
/// GUI verb but `OpenGui` against a surface-less instance is
/// `Err(InvalidValue)` (`CloseGui`'s settled vocabulary generalized
/// to the family), `OpenGui mode=Docked` with a null parent is the
/// defined `Err(InvalidValue)`, and the handle check still precedes
/// the GUI vocabulary on an unregistered handle.
#[test]
#[cfg(windows)]
fn e2e_gui_defined_rejections_are_window_independent() {
    let key = unique_key("gui-reject");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );

    for cmd in [
        WireCommand::CloseGui,
        WireCommand::SetGuiSize {
            size: GuiSize {
                width: 1.0,
                height: 1.0,
            },
        },
        WireCommand::SetGuiVisibility { visible: 1 },
        WireCommand::SetGuiFocus { focused: 1 },
        WireCommand::SendGuiKey {
            event: gui_key_event(),
        },
        WireCommand::SetGuiFocusTarget {
            target: GuiFocusTarget::Editor,
        },
        WireCommand::SetGuiPopup {
            kind: GuiPopupKind::ChildWindow,
            open: 1,
        },
    ] {
        assert_eq!(
            host.command(instance, cmd),
            Err(HostError::InvalidValue),
            "no-surface GUI verb must be InvalidValue"
        );
    }

    // `Docked` is an implemented mechanism here. The zero lease is
    // invalid input, proving the mode dispatched without performing
    // an attach; it must not fall back to floating.
    assert_eq!(
        host.command(
            instance,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Docked,
                parent: ParentLease::new(0, 0),
                size: GuiSize {
                    width: 0.0,
                    height: 0.0,
                },
            },
        ),
        Err(HostError::InvalidValue)
    );

    // A nonzero parent is refused regardless of its HWND validity, before
    // any container exists. Not a same-thread or foreign-thread simulation.
    assert_eq!(
        host.command(
            instance,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Floating,
                parent: ParentLease::new(7, u64::MAX),
                size: GuiSize {
                    width: 320.0,
                    height: 240.0,
                },
            },
        ),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        host.command(instance, WireCommand::CloseGui),
        Err(HostError::InvalidValue),
        "refusal must not create a surface"
    );

    // The handle check precedes the GUI vocabulary (the shared
    // dispatch order).
    assert_eq!(
        host.command(7, WireCommand::CloseGui),
        Err(HostError::InvalidHandle)
    );

    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// Off Windows the GUI verb family is a uniform defined
/// `Err(Unsupported)` once the handle resolves — the honest
/// non-support answer matching the unadvertised capability bit —
/// and the handle check still precedes on an unregistered handle.
#[test]
#[cfg(not(windows))]
fn e2e_gui_verbs_are_unsupported_off_windows() {
    let key = unique_key("gui-unsupported");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );

    for cmd in [
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent: ParentLease::new(0, 0),
            size: GuiSize {
                width: 0.0,
                height: 0.0,
            },
        },
        WireCommand::CloseGui,
        WireCommand::SetGuiSize {
            size: GuiSize {
                width: 1.0,
                height: 1.0,
            },
        },
        WireCommand::SetGuiVisibility { visible: 1 },
        WireCommand::SetGuiFocus { focused: 1 },
        WireCommand::SendGuiKey {
            event: gui_key_event(),
        },
        WireCommand::SetGuiFocusTarget {
            target: GuiFocusTarget::Editor,
        },
        WireCommand::SetGuiPopup {
            kind: GuiPopupKind::ChildWindow,
            open: 1,
        },
    ] {
        assert_eq!(
            host.command(instance, cmd),
            Err(HostError::Unsupported),
            "GUI verb must be Unsupported off Windows"
        );
    }
    assert_eq!(
        host.command(7, WireCommand::CloseGui),
        Err(HostError::InvalidHandle)
    );

    assert_alive(&mut host);
    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
}

/// `RUVIFORM_GUI_WEDGE` parks the fixture's `open_gui` inside the UI
/// thread: the marshal verdict never arrives, so the `OpenGui`
/// command's `Reply` never lands — the parent's `command_timeout` →
/// kill is still what converges it (the E2E kills the child itself).
/// rf#1316 changed what the wedge stalls: the marshal is async, so
/// the command loop keeps serving — a following `Scan` gets its
/// `Scanned` reply and a `BlockIn` doorbell still gets its
/// `BlockDone`, proving the audio data plane is not starved by a
/// wedged editor hook (the C3.3 editor-keydown-hang starvation this
/// fixes). When the session cannot create the container the same
/// `OpenGui` answers `Err(Ipc)` *before* the hook runs — the defined
/// env-blocked outcome, child still serving.
#[test]
#[cfg(windows)]
fn e2e_gui_wedged_hook_stalls_only_its_own_reply() {
    const WEDGE: Duration = Duration::from_secs(3);
    let key = unique_key("gui-wedge");
    let mut segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_GUI_WEDGE", "1")]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    host.send_command(
        instance,
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent: ParentLease::new(0, 0),
            size: GuiSize {
                width: 0.0,
                height: 0.0,
            },
        },
    );
    match host.inbound.recv_timeout(WEDGE) {
        Err(mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("gui e2e: wedge observed — no reply inside {WEDGE:?}");
        }
        Ok(Ok(Message::Reply {
            result: Err(HostError::Ipc),
            ..
        })) => {
            eprintln!("gui e2e: env-blocked — container failed before the wedge hook");
            assert_alive(&mut host);
            host.send(&Message::Shutdown);
            assert_eq!(host.wait_exit().code(), Some(0));
            return;
        }
        other => panic!("expected timeout or Err(Ipc), got {other:?}"),
    }

    // rf#1316: the wedged marshal no longer parks the command loop —
    // a `Scan` after the `OpenGui` still gets its `Scanned` reply.
    let descriptors = expect_scanned(host.scan());
    assert_eq!(descriptors.len(), 5, "Scan must still enumerate factories");

    // And the audio data plane keeps serving: a `BlockIn` doorbell
    // still produces its `BlockDone` while the editor hook is wedged —
    // the starvation the C3.3 oracle measures is gone.
    let inputs = [vec![1.0_f32, -1.0, 0.5, -0.5], vec![0.25, -0.25, 2.0, -2.0]];
    write_in_slot(&mut segment, 0, 4, 2, &[], None, &inputs);
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    host.block_in(0, instance);
    assert_eq!(
        expect_block_done(&mut host, 0, instance).status,
        ProcessStatus::Continue,
        "a wedged GUI hook must not starve the BlockIn data plane"
    );

    // The child is alive — only the wedged verb's reply is lost; the
    // parent's kill converges it (the E2E stands in for that kill).
    assert!(
        host.child.try_wait().expect("try_wait").is_none(),
        "the wedged child must still be running"
    );
    host.child.kill().expect("kill wedged child");
    assert!(!host.wait_exit().success());
}

/// rf#1316 teardown half, round 6: `DestroyInstance` issued while an
/// `OpenGui` marshal is wedged in-flight defers its `Ok` reply until
/// teardown actually completes — and teardown waits on the wedged
/// marshal's `ControlReply`, so the reply never arrives. That is the
/// directed wedge semantics: the host's `command_timeout` → kill is
/// the convergence, not a prompt `Ok` against a still-registered
/// handle. The command thread still runs the audio half and hands the
/// control face's owned `Box` to the UI thread's FIFO (`RetireControl`)
/// — queued *behind* the wedged marshal, so the face's `Drop` (and any
/// `deactivate_control`/`close_gui`) can only run after every earlier
/// `SendControlPtr` borrow completes. Teardown/drop is therefore
/// impossible while UI-thread use is outstanding, by construction; a
/// wedged earlier marshal just pins the retired face (the defined leak
/// the wedge contract accepts).
#[test]
#[cfg(windows)]
fn e2e_gui_destroy_during_wedged_open_defers_reply_until_teardown() {
    const WEDGE: Duration = Duration::from_secs(3);
    let key = unique_key("gui-destroy-wedge");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_GUI_WEDGE", "1")]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );

    host.send_command(
        instance,
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent: ParentLease::new(0, 0),
            size: GuiSize {
                width: 0.0,
                height: 0.0,
            },
        },
    );
    let wedged = match host.inbound.recv_timeout(WEDGE) {
        Err(mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("gui e2e: wedge observed — OpenGui marshal in flight");
            true
        }
        Ok(Ok(Message::Reply {
            result: Err(HostError::Ipc),
            ..
        })) => {
            // Env-blocked — the container failed before the wedge hook,
            // so no marshal is in flight; destroy is trivially safe.
            eprintln!("gui e2e: env-blocked — no in-flight marshal to race");
            false
        }
        other => panic!("expected timeout or Err(Ipc), got {other:?}"),
    };

    if wedged {
        // The wedged `OpenGui` marshal is still outstanding on the UI
        // thread, so `DestroyInstance` defers: `destroy_pending` is set
        // and the `Ok` is parked for `teardown_instance`, which cannot
        // run until the wedged op's `ControlReply` lands — never. No
        // reply arrives within the window; that silence IS the
        // contract (rf#1316 round 6).
        let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
        match host.inbound.recv_timeout(WEDGE) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("gui e2e: destroy reply deferred behind wedged teardown");
            }
            other => {
                panic!("expected no destroy reply while wedged (seq {destroy_seq}), got {other:?}")
            }
        }
        // The command loop is still serving instance-independent work —
        // a `Scan` after the destroy still enumerates factories.
        let descriptors = expect_scanned(host.scan());
        assert_eq!(descriptors.len(), 5, "Scan must still enumerate factories");
        // The child stays alive — the wedged UI thread pins the retired
        // control face (defined leak); the parent's kill converges it.
        assert!(
            host.child.try_wait().expect("try_wait").is_none(),
            "the wedged child must still be running"
        );
        host.child.kill().expect("kill wedged child");
        assert!(!host.wait_exit().success());
    } else {
        // No marshal in flight — the destroy tears down at once and
        // answers `Ok` (reply-after-teardown trivially satisfied).
        assert_eq!(
            host.command(instance, WireCommand::DestroyInstance),
            Ok(WireReply::Ok),
            "destroy with no in-flight marshal answers Ok"
        );
        host.send(&Message::Shutdown);
        assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
    }
}

/// A unique temp-file path for the lifecycle fixture's hook log —
/// removed first so a stale file never leaks into the assertion.
fn lifecycle_log_path(tag: &str) -> std::path::PathBuf {
    let path = ruviform_test_support::test_tmp_dir()
        .join(format!("rvpe-lifecycle-{}-{tag}.log", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// Reads the lifecycle fixture's hook-tag log after the child exited —
/// every line the two faces appended, in write order.
fn lifecycle_log(path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("read lifecycle log")
        .lines()
        .map(str::to_owned)
        .collect()
}

// Never initialize the instance: on Windows the UI pump must not
// exist yet, so both cases exercise command-thread destruction.
fn command_drop_panics(tag: &str, switch: &str, reached: &str) {
    let path = lifecycle_log_path(tag);
    let key = unique_key(tag);
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", path.to_str().unwrap()),
            (switch, "1"),
        ],
    );
    host.expect_hello();
    assert_eq!(
        host.create_instance(0, "dev.ruviform.mock.lifecycle", &key),
        Ok(WireReply::Ok)
    );
    let seq = host.send_command(0, WireCommand::DestroyInstance);
    assert!(
        !host.wait_exit().success(),
        "command-thread Drop panic must be fatal"
    );
    let log = lifecycle_log(&path);
    assert!(
        log.iter().any(|line| line == reached),
        "missing {reached}: {log:?}"
    );
    // The reader forwards every frame in order, then its terminal error.
    // A false Ok cannot be hidden by the process exiting immediately.
    loop {
        match host
            .inbound
            .recv_timeout(TIMEOUT)
            .expect("child stream must end")
        {
            Ok(Message::Reply {
                seq: got,
                instance: 0,
                result: Err(_),
            }) => assert_eq!(got, seq),
            Ok(other) => panic!("unexpected child frame after Drop panic for seq {seq}: {other:?}"),
            Err(_) => break,
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn command_audio_drop_panic_never_answers_success() {
    command_drop_panics(
        "panic-audio",
        "RUVIFORM_LIFECYCLE_AUDIO_DROP_PANIC",
        "a.drop",
    );
}

#[test]
fn command_control_drop_panic_never_answers_success() {
    command_drop_panics("panic-control", "RUVIFORM_LIFECYCLE_DROP_PANIC", "c.drop");
}

/// A unique temp dir for the lifecycle gate rendezvous — the gated
/// hooks append `<tag>` to `<dir>/armed` then block on `<dir>/go`
/// (rf#1316 round 6). Removed first so a stale `go`/`armed` never
/// leaks into the run.
#[cfg(any(windows, target_os = "linux"))]
fn gate_dir(tag: &str) -> std::path::PathBuf {
    let dir = ruviform_test_support::test_tmp_dir()
        .join(format!("rvpe-gate-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create gate dir");
    dir
}

/// Reads the gate's `armed` file — one hook tag per line, in the order
/// the gated hooks reached the barrier. Absent → empty.
#[cfg(any(windows, target_os = "linux"))]
fn gate_armed(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("armed"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Waits (bounded) until the gate's `armed` file holds `tag` — proof
/// the named hook is genuinely in flight, blocked on `go`. Panics on
/// timeout so a missed barrier fails loudly rather than hanging.
#[cfg(any(windows, target_os = "linux"))]
fn wait_armed(dir: &std::path::Path, tag: &str) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if gate_armed(dir).iter().any(|line| line == tag) {
            return;
        }
        assert!(Instant::now() < deadline, "gate never armed {tag}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Releases every currently-blocked gated hook — creates `go`.
#[cfg(any(windows, target_os = "linux"))]
fn gate_open(dir: &std::path::Path) {
    std::fs::write(dir.join("go"), b"").expect("open gate");
}

/// Re-arms the gate — removes `go` so the next gated hook blocks again
/// (`armed` keeps accumulating across cycles).
#[cfg(any(windows, target_os = "linux"))]
fn gate_close(dir: &std::path::Path) {
    let _ = std::fs::remove_file(dir.join("go"));
}

/// Collects the `Reply` frames for `seqs` (matched by envelope `seq`,
/// order-independent) and asserts each carried `Ok`. Used for the
/// pipelined `Activate`/`Deactivate` + `DestroyInstance` pairs whose
/// replies land out of dispatch order — the deferred destroy answers
/// first, the transaction's reply follows its `ControlReply`.
#[cfg(windows)]
fn expect_ok_replies(host: &mut MiniHost, instance: u32, seqs: &[u64]) {
    let mut remaining: std::collections::HashSet<u64> = seqs.iter().copied().collect();
    while !remaining.is_empty() {
        match host.recv() {
            Message::Reply {
                seq,
                instance: got_instance,
                result,
            } => {
                assert_eq!(got_instance, instance, "reply instance echo");
                assert!(
                    remaining.remove(&seq),
                    "unexpected reply seq {seq} for instance {instance}"
                );
                assert_eq!(result, Ok(WireReply::Ok), "seq {seq} must answer Ok");
            }
            other => panic!("expected Reply, got {other:?}"),
        }
    }
}

/// Collects the `Reply` frames for `seqs` (matched by envelope `seq`,
/// order-independent) into a seq → result map — for assertions that
/// need each reply's *value*, not just "all `Ok`" (e.g. the defined
/// `InvalidHandle` an orphaned pipelined op must receive, rf#1316
/// round 4).
#[cfg(windows)]
fn recv_replies(
    host: &mut MiniHost,
    instance: u32,
    seqs: &[u64],
) -> std::collections::HashMap<u64, Result<WireReply, HostError>> {
    let mut remaining: std::collections::HashSet<u64> = seqs.iter().copied().collect();
    let mut replies = std::collections::HashMap::new();
    while !remaining.is_empty() {
        match host.recv() {
            Message::Reply {
                seq,
                instance: got_instance,
                result,
            } => {
                assert_eq!(got_instance, instance, "reply instance echo");
                assert!(
                    remaining.remove(&seq),
                    "unexpected reply seq {seq} for instance {instance}"
                );
                replies.insert(seq, result);
            }
            other => panic!("expected Reply, got {other:?}"),
        }
    }
    replies
}

/// rf#1316 round 2: `DestroyInstance` landing while an `Activate`
/// transaction is still marshaled must not retire the instance against
/// the pre-activation lifecycle. The destroy defers until the
/// transaction commits, then runs the full teardown descent —
/// `prepare_control` → `prepare_audio` → `deactivate_audio` →
/// `deactivate_control` → drops — with the processor released before
/// the control face finishes. Asserts the hook-tag log, not just the
/// reply, so a skipped deactivation or a leaked processor fails here.
#[test]
#[cfg(windows)]
fn e2e_destroy_during_inflight_activate_runs_full_teardown() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-act");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("act");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir("act");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // Pipeline `Activate` + `DestroyInstance`, then hold `Activate`'s
    // `prepare_control` at the gate: the destroy is read while the
    // transaction is provably in flight and must defer — its `Ok`
    // reply now waits for teardown, not an early return (rf#1316
    // round 6).
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    // Dispatch barrier: `Scan` is FIFO behind the pipeline on the serve
    // loop, so its `Scanned` reply proves `Activate` marshaled and
    // `DestroyInstance` deferred *before* the gate releases anything —
    // held/deferred commands emit no reply of their own (rf#1316 round 6).
    assert_alive(&mut host);
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);
    expect_ok_replies(&mut host, instance, &[activate_seq, destroy_seq]);

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // The deferred destroy ran the full descent from the committed
    // `Activated` lifecycle: entry activated (`c.prepare_control`),
    // processor armed (`a.prepare_audio`), then deactivated
    // (`a.deactivate_audio` + processor release + `c.deactivate_control`)
    // before either face dropped — no `drop_active`/`drop_processor`.
    let expected: Vec<&str> = vec![
        "c.init",
        "c.prepare_control",
        "a.prepare_audio",
        "a.deactivate_audio",
        "a.processor.release",
        "a.drop",
        "c.deactivate_control",
        "c.drop",
    ];
    let lines = lifecycle_log(&log_path);
    assert_eq!(
        lines.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "destroy-during-Activate must run the full teardown descent in order"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("drop_active") || line.contains("drop_processor")),
        "no leak signature: {lines:?}"
    );
}

/// rf#1316 round 2: the `Deactivate` mirror — `DestroyInstance` landing
/// while `deactivate_control` is still marshaled defers until the
/// transaction commits, then tears down from the post-`Deactivate`
/// (`Initialized`) lifecycle. `deactivate_audio` already ran command-side
/// before the marshal and `deactivate_control` ran once inside it, so
/// the deferred destroy must not deactivate a second time — the log
/// shows each half exactly once and both faces drop clean.
#[test]
#[cfg(windows)]
fn e2e_destroy_during_inflight_deactivate_runs_full_teardown() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-deact");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("deact");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir("deact");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // Reach `Activated` first — `prepare_control` is gated, so release
    // it once it arms, then let `Activate` commit.
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);
    assert_eq!(host.recv_reply(activate_seq, instance), Ok(WireReply::Ok));

    // Re-arm, then pipeline `Deactivate` + `DestroyInstance`: hold
    // `deactivate_control` at the gate so the destroy lands
    // mid-transaction and must defer its reply until teardown.
    gate_close(&gate);
    let deactivate_seq = host.send_command(instance, WireCommand::Deactivate);
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    // Dispatch barrier — `Scan` is FIFO behind the pipeline, proving
    // `Deactivate` marshaled and `DestroyInstance` deferred before the
    // gate releases (rf#1316 round 6).
    assert_alive(&mut host);
    wait_armed(&gate, "c.deactivate_control");
    gate_open(&gate);
    expect_ok_replies(&mut host, instance, &[deactivate_seq, destroy_seq]);

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // `deactivate_audio` ran command-side before the marshal and
    // `deactivate_control` ran once inside it; the deferred destroy then
    // descended from `Initialized` — no second deactivation, no leak.
    // The two face `Drop`s land on different threads and race, so only
    // their set is pinned; every hook before them is strictly ordered.
    let lines = lifecycle_log(&log_path);
    let expected_prefix: Vec<&str> = vec![
        "c.init",
        "c.prepare_control",
        "a.prepare_audio",
        "a.deactivate_audio",
        "a.processor.release",
        "c.deactivate_control",
    ];
    assert_eq!(
        lines
            .iter()
            .take(expected_prefix.len())
            .map(String::as_str)
            .collect::<Vec<_>>(),
        expected_prefix,
        "destroy-during-Deactivate must not double-deactivate or leak"
    );
    let mut tail: Vec<&str> = lines[expected_prefix.len()..]
        .iter()
        .map(String::as_str)
        .collect();
    tail.sort_unstable();
    assert_eq!(tail, vec!["a.drop", "c.drop"], "both faces must drop clean");
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("drop_active") || line.contains("drop_processor")),
        "no leak signature: {lines:?}"
    );
}

/// rf#1316 round 6: a deferred destroy waits for the instance's
/// *in-flight* op to drain, then tears down — and every command still
/// held behind it is cancelled with a defined `InvalidHandle`, never
/// run. Per-instance serialization means at most one op is ever
/// marshaled, so there is no "unrelated earlier reply" to mistake for
/// the transaction (the round-3 hole is structurally gone); what
/// remains to pin is that a held *lifecycle* op does not delay or
/// join the teardown — `destroy_pending` already rejects it, so the
/// doomed instance never starts another transaction. Here a gated
/// `RestoreState` is the in-flight op, `Activate` is held behind it,
/// and `DestroyInstance` defers: `RestoreState` completes `Ok`,
/// `Activate` is cancelled `InvalidHandle` (its `prepare_control`/
/// `prepare_audio` never run), and the deferred destroy answers `Ok`
/// only after the descent completes.
#[test]
#[cfg(windows)]
fn e2e_deferred_destroy_cancels_held_lifecycle_op_and_tears_down() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-pipe");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("pipe");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir("pipe");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // `RestoreState` marshals first (nothing in flight), `Activate` is
    // held behind it, `DestroyInstance` defers behind both. Holding
    // `restore_state` at the gate keeps the whole queue parked until
    // the test releases it — deterministic, no sleep.
    let restore_seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    // Dispatch barrier — `Scan` is FIFO behind the pipeline, proving
    // `RestoreState` marshaled, `Activate` held, and `DestroyInstance`
    // deferred before the gate releases (rf#1316 round 6).
    assert_alive(&mut host);
    wait_armed(&gate, "c.restore_state");
    gate_open(&gate);

    // The in-flight `RestoreState` completes `Ok`; the held `Activate`
    // is cancelled `InvalidHandle` at teardown (never marshaled); the
    // deferred destroy answers `Ok` once the descent finishes.
    let mut replies = recv_replies(
        &mut host,
        instance,
        &[restore_seq, activate_seq, destroy_seq],
    );
    assert_eq!(
        replies.remove(&restore_seq),
        Some(Ok(WireReply::Ok)),
        "in-flight RestoreState completes Ok"
    );
    assert_eq!(
        replies.remove(&activate_seq),
        Some(Err(HostError::InvalidHandle)),
        "held Activate is cancelled, never run"
    );
    assert_eq!(
        replies.remove(&destroy_seq),
        Some(Ok(WireReply::Ok)),
        "deferred destroy answers Ok after teardown"
    );
    assert!(replies.is_empty(), "unexpected extra replies: {replies:?}");

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // `c.restore_state` ran (the one in-flight op); the cancelled
    // `Activate` never reached `prepare_control`/`prepare_audio`, so no
    // lifecycle transaction started for the doomed instance. Teardown
    // of an Initialized-but-never-Activated instance skips both
    // deactivate hooks (`needs_deactivate_control` is false) and drops
    // both faces clean.
    let lines = lifecycle_log(&log_path);
    let expected_prefix: Vec<&str> = vec!["c.init", "c.restore_state"];
    assert_eq!(
        lines[..expected_prefix.len()]
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        expected_prefix,
        "only the in-flight op's hook may run before teardown: {lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line.contains("prepare_control")
            || line.contains("prepare_audio")
            || line.contains("deactivate")),
        "cancelled Activate must not start a lifecycle transaction: {lines:?}"
    );
    let mut tail: Vec<&str> = lines[expected_prefix.len()..]
        .iter()
        .map(String::as_str)
        .collect();
    tail.sort_unstable();
    assert_eq!(tail, vec!["a.drop", "c.drop"], "both faces must drop clean");
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("drop_active") || line.contains("drop_processor")),
        "no leak signature: {lines:?}"
    );
}

/// rf#1316 round 4/6: the required invariant — the audio face's
/// teardown/hand-back must COMPLETE before the control face's
/// retirement reaches the UI thread. `prepare_audio` arms the
/// processor then fails (`RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL`), so
/// the lifecycle mirror stays non-`Activated`, `teardown_command_side`
/// skips `deactivate_audio`, and the processor is still held when the
/// instance is destroyed. The runner drops the audio `Box`
/// synchronously before queueing `RetireControl`, so `a.handoff`/
/// `a.drop` precede `c.deactivate_fallback` by construction — no
/// sleep is needed to prove a structural ordering (rf#1316 round 6).
#[test]
#[cfg(windows)]
fn e2e_destroy_after_failed_prepare_audio_hands_processor_before_control_drop() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-midact");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("midact");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL", "1"),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // `prepare_control` activates the control half; `prepare_audio`
    // arms the processor then declines → `ActivateFailed` → the
    // lifecycle mirror stays non-`Activated` and the processor is held.
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    let activate_result = host.recv_reply(activate_seq, instance);
    assert!(
        matches!(activate_result, Err(HostError::Prepare(_))),
        "declined prepare_audio must surface Prepare, got {activate_result:?}"
    );

    // No lifecycle op is pending, so the destroy tears down at once —
    // from the `Failed` mirror, skipping `deactivate_audio`. The audio
    // face still holds the processor; its `Drop` must hand it back
    // before the control face's retirement reaches the UI thread.
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    assert_eq!(host.recv_reply(destroy_seq, instance), Ok(WireReply::Ok));

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // The audio teardown/hand-back completes before the control
    // retirement: `a.handoff` + `a.drop` precede `c.deactivate_fallback`
    // (the control face collected the returned processor and
    // deactivated). `c.drop_active` — the empty-cell leak — is absent.
    let expected: Vec<&str> = vec![
        "c.init",
        "c.prepare_control",
        "a.prepare_audio",
        "a.handoff",
        "a.processor.release",
        "a.drop",
        "c.deactivate_fallback",
    ];
    let lines = lifecycle_log(&log_path);
    assert_eq!(
        lines.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "audio teardown/hand-back must complete before control retirement"
    );
    assert!(
        !lines.iter().any(|line| line.contains("drop_active")),
        "no leak signature: {lines:?}"
    );
}

/// rf#1316 round 6: per-instance transaction serialization redefines
/// the trailing-op case. `Activate` → `RestoreState` → `DestroyInstance`
/// pipelines a second marshal *behind* the lifecycle transaction;
/// serialization holds `RestoreState` verbatim (never marshaled) while
/// `Activate` is in flight, and the deferred destroy marks the handle
/// dead. When `Activate` commits, teardown runs — the still-held
/// `RestoreState` is cancelled with the defined `InvalidHandle` (destroy
/// rejects not-yet-started work, exactly as the `destroy_pending`
/// admission gate rejects fresh arrivals) rather than running a
/// state-mutating hook after destroy was requested. `c.restore_state`
/// never appears in the hook log — the held op's plugin call never
/// executes — while `Activate` completes `Ok` and the destroy answers
/// `Ok` only after teardown.
#[test]
#[cfg(windows)]
fn e2e_destroy_cancels_held_trailing_op() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-orphan");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("orphan");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir("orphan");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // Hold `Activate`'s `prepare_control` at the gate so `RestoreState`
    // is provably held behind it and `DestroyInstance` deferred.
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    let restore_seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    // Dispatch barrier — `Scan` is FIFO behind the pipeline, proving
    // `Activate` marshaled, `RestoreState` held, and `DestroyInstance`
    // deferred before the gate releases (rf#1316 round 6).
    assert_alive(&mut host);
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);

    let mut replies = recv_replies(
        &mut host,
        instance,
        &[activate_seq, restore_seq, destroy_seq],
    );
    assert_eq!(
        replies.remove(&activate_seq),
        Some(Ok(WireReply::Ok)),
        "the in-flight Activate must commit Ok"
    );
    assert_eq!(
        replies.remove(&restore_seq),
        Some(Err(HostError::InvalidHandle)),
        "the held op is cancelled with the defined InvalidHandle — never orphaned"
    );
    assert_eq!(
        replies.remove(&destroy_seq),
        Some(Ok(WireReply::Ok)),
        "the deferred destroy must answer Ok after teardown"
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // `c.restore_state` never ran — the held op was cancelled before it
    // marshaled. The `Activated` descent follows `Activate`'s commit and
    // the audio teardown still completes before the control retirement
    // (`a.drop` precedes `c.deactivate_control`).
    let expected: Vec<&str> = vec![
        "c.init",
        "c.prepare_control",
        "a.prepare_audio",
        "a.deactivate_audio",
        "a.processor.release",
        "a.drop",
        "c.deactivate_control",
        "c.drop",
    ];
    let lines = lifecycle_log(&log_path);
    assert_eq!(
        lines.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "held op cancelled pre-marshal; destroy descends from Activated"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("drop_active") || line.contains("drop_processor")),
        "no leak signature: {lines:?}"
    );
}

/// Asserts no child frame arrives for `window` — the outstanding-
/// command oracle for ack-gated replies (rf#1316 round 7): while the
/// gated hook holds the UI side, the reply it gates *cannot* arrive,
/// so a bounded silence is a deterministic proof of ordering, not a
/// timing guess.
#[cfg(any(windows, target_os = "linux"))]
fn expect_silence(host: &mut MiniHost, window: Duration) {
    match host.inbound.recv_timeout(window) {
        Err(mpsc::RecvTimeoutError::Timeout) => {}
        other => panic!("expected silence for {window:?}, got {other:?}"),
    }
}

/// rf#1316 round 7 (REQUIRED 1): a `DestroyInstance` reply is emitted
/// only after the control face's UI-thread retirement *acknowledges* —
/// `deactivate_control`/`close_gui`/`Drop` all ran and `RetireDone`
/// landed. With the retire's `deactivate_control` held at the gate the
/// command-side teardown has already completed (`a.deactivate_audio`,
/// processor release, `a.drop` all logged) yet the destroy `Reply`
/// must stay outstanding — no `Ok` into a control plane whose UI half
/// is still wedged. The command loop itself stays live (`Scan`
/// answers), proving only the destroy is gated; releasing the gate
/// lets the retire finish and the `Ok` lands. This is the ordering
/// the round-6 fire-and-forget retire could not express.
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_destroy_reply_waits_for_ui_retire_ack() {
    gated_destroy_ack("retire", false);
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn remint_only_after_ack_initializes_a_fresh_instance() {
    gated_destroy_ack("remint", true);
}

#[cfg(any(windows, target_os = "linux"))]
fn gated_destroy_ack(tag: &str, remint: bool) {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key(tag);
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path(tag);
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir(tag);
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // Reach `Activated` — `prepare_control` is gated, so release it
    // once it arms, then let `Activate` commit.
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);
    assert_eq!(host.recv_reply(activate_seq, instance), Ok(WireReply::Ok));

    // Re-arm, then destroy with no marshal in flight: command-side
    // teardown runs at once and queues `RetireControl`; the retire's
    // `deactivate_control` blocks at the gate on the UI thread.
    gate_close(&gate);
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    wait_armed(&gate, "c.deactivate_control");

    // The retire is provably wedged inside `deactivate_control`, so
    // `RetireDone` cannot have been posted — the destroy `Reply` must
    // stay outstanding. 500ms of silence is causally guaranteed here
    // (the ack path is gated, not merely slow); the same absence-
    // oracle shape the wedge tests use.
    expect_silence(&mut host, Duration::from_millis(500));
    // The command loop is alive and only the destroy is outstanding —
    // `Scan` answers while the retire stays wedged.
    assert_alive(&mut host);

    #[cfg(target_os = "linux")]
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Err(HostError::Ipc),
        "a live owner seat cannot be reminted before its retirement reply"
    );

    // Release the retire: `deactivate_control`/`close_gui`/`Drop` run,
    // `RetireDone` posts, and only then does the destroy `Ok` land.
    gate_open(&gate);
    assert_eq!(
        host.recv_reply(destroy_seq, instance),
        Ok(WireReply::Ok),
        "destroy answers Ok only after the UI retire acknowledges"
    );
    if remint {
        assert_eq!(
            host.create_instance(instance, LIFECYCLE_ID, &key),
            Ok(WireReply::Ok)
        );
        assert_eq!(
            host.command(instance, WireCommand::Initialize),
            Ok(WireReply::Ok)
        );
        assert_eq!(
            host.command(instance, WireCommand::DestroyInstance),
            Ok(WireReply::Ok)
        );
    }

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    // Both halves of teardown ran, command side before UI side — the
    // descent an `Activated` destroy always performs.
    let mut expected: Vec<&str> = vec![
        "c.init",
        "c.prepare_control",
        "a.prepare_audio",
        "a.deactivate_audio",
        "a.processor.release",
        "a.drop",
        "c.deactivate_control",
        "c.drop",
    ];
    if remint {
        expected.extend(["c.init", "a.drop", "c.drop"]);
    }
    let lines = lifecycle_log(&log_path);
    assert_eq!(
        lines.iter().map(String::as_str).collect::<Vec<_>>(),
        expected,
        "retire-ack destroy must run the full descent in order"
    );
}

/// rf#1316 round 7 (REQUIRED 2): per-instance serialization now covers
/// lifecycle-affecting *non-marshal* verbs. `StartProcessing` pipelined
/// behind `Deactivate` is held verbatim instead of bypassing the queue
/// — without the hold it would validate against the stale `Activated`
/// mirror, commit `Processing` over the just-released processor, and
/// leave the instance corrupted when `finish_control`'s `Initialized`
/// commit then failed. Held, it releases only after `Deactivate`
/// commits and re-validates against `Initialized` — a defined
/// `Err(Lifecycle)` whose audio hook never runs.
#[test]
#[cfg(windows)]
fn e2e_held_start_processing_revalidates_after_deactivate() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-holdsp");
    let _segment = create_segment(&key);
    let log_path = lifecycle_log_path("holdsp");
    let log_env = log_path.to_str().expect("log path is UTF-8").to_owned();
    let gate = gate_dir("holdsp");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_LOG", log_env.as_str()),
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str()),
        ],
    );
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);
    assert_eq!(host.recv_reply(activate_seq, instance), Ok(WireReply::Ok));

    // Re-arm, then pipeline `Deactivate` + `StartProcessing`: the
    // marshal is in flight (its `deactivate_control` blocks at the
    // gate) and the inline verb must queue behind it — `Scan` proves
    // both dispatched before the gate releases.
    gate_close(&gate);
    let deactivate_seq = host.send_command(instance, WireCommand::Deactivate);
    let start_seq = host.send_command(instance, WireCommand::StartProcessing);
    assert_alive(&mut host);
    wait_armed(&gate, "c.deactivate_control");
    gate_open(&gate);

    // `Deactivate` commits `Initialized`; the held `StartProcessing`
    // then re-validates against that mirror and is refused `Lifecycle`
    // — never `Ok`, and its audio hook never ran.
    let mut replies = recv_replies(&mut host, instance, &[deactivate_seq, start_seq]);
    assert_eq!(
        replies.remove(&deactivate_seq),
        Some(Ok(WireReply::Ok)),
        "Deactivate must commit Ok"
    );
    assert_eq!(
        replies.remove(&start_seq),
        Some(Err(HostError::Lifecycle(
            LifecycleError::IllegalTransition {
                from: LifecycleState::Initialized,
                event: LifecycleEvent::StartProcessing,
            }
        ))),
        "held StartProcessing re-validates post-Deactivate → Lifecycle"
    );
    assert!(replies.is_empty(), "unexpected extra replies: {replies:?}");

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");

    let lines = lifecycle_log(&log_path);
    assert!(
        lines.iter().any(|line| line == "a.deactivate_audio"),
        "Deactivate's audio half must run: {lines:?}"
    );
    assert!(
        !lines.iter().any(|line| line == "a.start_processing"),
        "held StartProcessing must be refused before its hook: {lines:?}"
    );
}

/// rf#1316 round 7 (REQUIRED 3): shutdown cancellation replies are
/// flushed *before* the unbounded UI drain/join. A marshal wedged at
/// the gate plus `Shutdown` makes `normalize_all` fail the in-flight
/// op with `InvalidHandle` — that reply must reach the wire while the
/// UI thread is still wedged (the join behind it can never return
/// until the gate opens), proving reply emission is never queued
/// behind a potentially infinite wait.
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_shutdown_flushes_replies_before_ui_join() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-flush");
    let _segment = create_segment(&key);
    let gate = gate_dir("flush");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host =
        MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str())]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    // Hold `restore_state` at the gate — a marshal genuinely in
    // flight when `Shutdown` lands.
    let restore_seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    wait_armed(&gate, "c.restore_state");
    host.send(&Message::Shutdown);

    // `normalize_all` fails the wedged op with `InvalidHandle` and the
    // flush writes it *before* `shutdown_gui` joins — the reply lands
    // while the UI thread is still blocked, which is only possible if
    // emission precedes the unbounded wait.
    assert_eq!(
        host.recv_reply(restore_seq, instance),
        Err(HostError::InvalidHandle),
        "shutdown must flush the cancellation reply before joining the UI thread"
    );
    // The join is genuinely unbounded here: the wedged marshal sits
    // ahead of the `Shutdown` request in the UI queue, so the child
    // cannot have exited.
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        host.child.try_wait().expect("try_wait").is_none(),
        "child must still be alive — wedged behind the UI join"
    );

    // Release the marshal: the UI thread drains `RetireControl` +
    // `Shutdown`, the join returns, and the child exits cleanly.
    gate_open(&gate);
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "Shutdown must exit(0) once the UI thread drains"
    );
}

/// Linux exit must cancel the outstanding wire op before the owner
/// barrier, and wait until the actual state hook ends before invoking
/// StopProcessing/deactivation/Drop. The gate and hook log provide
/// deterministic ordering, not a sleep-based race oracle.
#[test]
#[cfg(target_os = "linux")]
fn linux_shutdown_does_not_overlap_audio_teardown_with_state_hook() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-shut-proc");
    let _segment = create_segment(&key);
    let gate = gate_dir("shutdown-processing");
    let path = lifecycle_log_path("shutdown-processing");
    gate_open(&gate);
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[
            ("RUVIFORM_LIFECYCLE_GATE_DIR", gate.to_str().unwrap()),
            ("RUVIFORM_LIFECYCLE_LOG", path.to_str().unwrap()),
        ],
    );
    host.expect_hello();
    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    assert_eq!(
        host.command(instance, WireCommand::Activate { config }),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::StartProcessing),
        Ok(WireReply::Ok)
    );
    gate_close(&gate);
    let seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    wait_armed(&gate, "c.restore_state");
    host.send(&Message::Shutdown);
    assert_eq!(
        host.recv_reply(seq, instance),
        Err(HostError::InvalidHandle)
    );
    assert!(host.child.try_wait().unwrap().is_none());
    let lines = lifecycle_log(&path);
    for forbidden in [
        "a.stop_processing",
        "a.deactivate_audio",
        "a.drop",
        "c.deactivate_control",
        "c.drop",
    ] {
        assert!(
            !lines.iter().any(|line| line == forbidden),
            "hook overlapped armed state: {lines:?}"
        );
    }
    gate_open(&gate);
    assert_eq!(host.wait_exit().code(), Some(0));
    let lines = lifecycle_log(&path);
    let pos = |name: &str| lines.iter().position(|line| line == name).unwrap();
    assert!(pos("c.restore_state") < pos("a.stop_processing"));
    assert!(pos("a.stop_processing") < pos("a.deactivate_audio"));
    assert!(pos("a.deactivate_audio") < pos("a.drop"));
    assert!(pos("a.drop") < pos("c.deactivate_control"));
    assert!(pos("c.deactivate_control") < pos("c.drop"));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir_all(gate).unwrap();
}

/// A destructor failure during normal Linux shutdown must still
/// make the process fail, even though the event loop no longer reads
/// owner messages. Prior to the owner split this was an inline panic.
#[test]
#[cfg(target_os = "linux")]
fn linux_control_drop_panic_during_shutdown_is_fatal() {
    let key = unique_key("lc-exit-panic");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_DROP_PANIC", "1")]);
    host.expect_hello();
    assert_eq!(
        host.create_instance(0, "dev.ruviform.mock.lifecycle", &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(host.command(0, WireCommand::Initialize), Ok(WireReply::Ok));
    host.send(&Message::Shutdown);
    assert!(!host.wait_exit().success());
}

/// rf#1316 round 7/8 (REQUIRED 4a): UI-thread death by *panic* is
/// detected and converges fail-closed. The control face's `Drop`
/// panics inside `retire_control` — outside every per-hook `guarded` —
/// so the panic unwinds the pump; the panic boundary reports `UiDied`,
/// `normalize_all` drains the outstanding destroy's parked seqs, and
/// the child exits `FAILURE` rather than silently leaking a face per
/// cycle. The destroy reply is the defined `Err(Ipc)`, never `Ok`:
/// the retire's `RetireDone` ack can no longer arrive, so UI-side
/// teardown is unconfirmed and the destroy contract forbids claiming
/// it finished (rf#1316 round 8).
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_ui_thread_panic_death_fails_closed() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-panidie");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_DROP_PANIC", "1")]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    // The destroy retires the control face on the UI thread; its
    // `Drop` panics there — `RetireDone` never posts, `UiDied` must
    // follow, and the parked destroy seqs drain to the defined error
    // on the death path: unconfirmed teardown is `Err(Ipc)`, never a
    // false `Ok`.
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    assert_eq!(
        host.recv_reply(destroy_seq, instance),
        Err(HostError::Ipc),
        "an unacknowledged retire must never produce destroy Ok on the death path"
    );
    assert_eq!(
        host.wait_exit().code(),
        Some(1),
        "UI-thread panic death must exit FAILURE"
    );
}

/// rf#1316 round 7 (REQUIRED 4b): UI-thread death by *abnormal pump
/// exit* — `GetMessageW` returning `WM_QUIT`/error with no `Shutdown`
/// request — is the other `UiDied` trigger. `restore_state` posts
/// `WM_QUIT` to its own queue after logging; the pump exits cleanly-
/// looking but abnormally, the serve loop converges fail-closed, and
/// the child exits `FAILURE`.
#[test]
#[cfg(windows)]
fn e2e_ui_thread_abnormal_exit_fails_closed() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-quitdie");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_UI_QUIT", "1")]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    // `restore_state` marshals, logs, then posts `WM_QUIT`: its
    // `ControlReply` still lands (sent before the pump exits), then
    // `UiDied` drives the fail-closed exit.
    let restore_seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    assert_eq!(host.recv_reply(restore_seq, instance), Ok(WireReply::Ok));
    assert_eq!(
        host.wait_exit().code(),
        Some(1),
        "abnormal UI-thread exit must exit FAILURE"
    );
}

/// EOF with a live surface — `normalize_all` marshals the surface
/// fold (plugin `close_gui` + container destroy), drains the UI
/// thread, joins it, then exits 0. An env-blocked open leaves no
/// surface; the EOF path exits 0 identically.
#[test]
#[cfg(windows)]
fn e2e_gui_surface_folds_on_eof() {
    let key = unique_key("gui-eof");
    let _segment = create_segment(&key);
    let mut host = MiniHost::spawn_runner();
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, GUI_ID, &key),
        Ok(WireReply::Ok)
    );
    match try_open_gui_floating(&mut host, instance) {
        Ok(WireReply::Opened { .. }) => {
            eprintln!("gui e2e: live surface folds on EOF");
        }
        Err(HostError::Ipc) => {
            eprintln!("gui e2e: env-blocked — EOF fold is surface-less");
        }
        other => panic!("expected Opened or Err(Ipc), got {other:?}"),
    }
    drop(host.stdin.take());
    assert_eq!(
        host.wait_exit().code(),
        Some(0),
        "EOF with a GUI surface must still exit(0)"
    );
}

/// rf#1316 round 8: a wedged retire plus `Shutdown` must never
/// produce destroy `Ok`. The retire's `deactivate_control` is held at
/// the gate so `RetireDone` can never land and the destroy seqs stay
/// parked in `pending_retires`; `normalize_all` drains them to the
/// defined `Err(Ipc)` and the flush writes it *before* the unbounded
/// UI join — the reply arrives while the pump is still wedged, which
/// is only possible if emission precedes the wait and the answer is
/// the honest error rather than a false `Ok` or a silent drop.
#[test]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_wedged_retire_shutdown_never_answers_ok() {
    wedged_retire("wedged", false);
}

#[test]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_wedged_retire_eof_never_answers_ok() {
    wedged_retire("wedged-eof", true);
}

#[cfg(any(windows, target_os = "linux"))]
fn wedged_retire(tag: &str, eof: bool) {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    // Always release the gate and reap our child, even after a failed
    // assertion or timeout, without sharing a directory across cases.
    struct Cleanup<'a> {
        gate: &'a std::path::Path,
        host: MiniHost,
    }
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = std::fs::write(self.gate.join("go"), b"");
            drop(self.host.stdin.take());
            if !matches!(self.host.child.try_wait(), Ok(Some(_))) {
                let _ = self.host.child.kill();
                let _ = self.host.child.wait();
            }
            let _ = std::fs::remove_dir_all(self.gate);
        }
    }
    let key = unique_key(tag);
    let _segment = create_segment(&key);
    let gate = gate_dir(tag);
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut cleanup = Cleanup {
        gate: &gate,
        host: MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str())]),
    };
    let host = &mut cleanup.host;
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
    // Reach `Activated` — `prepare_control` is gated, so release it
    // once it arms, then let `Activate` commit.
    let activate_seq = host.send_command(instance, WireCommand::Activate { config });
    wait_armed(&gate, "c.prepare_control");
    gate_open(&gate);
    assert_eq!(host.recv_reply(activate_seq, instance), Ok(WireReply::Ok));

    // Re-arm, then destroy with no marshal in flight: command-side
    // teardown runs at once and queues `RetireControl`; the retire's
    // `deactivate_control` wedges at the gate on the UI thread, so
    // `RetireDone` can never post and the destroy seqs stay parked.
    gate_close(&gate);
    let destroy_seq = host.send_command(instance, WireCommand::DestroyInstance);
    wait_armed(&gate, "c.deactivate_control");

    // Both exits must flush the terminal reply before joining the
    // blocked UI thread. The gate, not an elapsed sleep, proves the order.
    if eof {
        drop(host.stdin.take());
    } else {
        host.send(&Message::Shutdown);
    }
    assert_eq!(host.recv_reply(destroy_seq, instance), Err(HostError::Ipc));
    assert!(host.child.try_wait().expect("try_wait").is_none());
    gate_open(&gate);
    assert_eq!(host.wait_exit().code(), Some(0));
    // The reader sends its single terminal error after every stdout
    // frame. A duplicate destroy reply would precede it.
    assert!(matches!(host.inbound.recv_timeout(TIMEOUT), Ok(Err(_))));
}

/// rf#1316 round 8: `GetParameterSnapshot` pipelined behind
/// `ReenumerateParameters` is held verbatim and reads the *post-scan*
/// tracker state — the ordering the broadened serialization exists to
/// guarantee. The re-enumerate's `enumerate_parameters` is held at the
/// gate so the publish is genuinely in flight; the snapshot query must
/// not answer the pre-scan revision while it is.
#[test]
#[cfg(windows)]
fn e2e_snapshot_query_held_behind_reenumerate() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-snapord");
    let _segment = create_segment(&key);
    let gate = gate_dir("snapord");
    let gate_env = gate.to_str().expect("gate path is UTF-8").to_owned();
    let mut host =
        MiniHost::spawn_with_env(&[], &[("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env.as_str())]);
    host.expect_hello();

    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );

    // Baseline: `Initialize`'s post-attach scan published revision 1
    // (`enumerate_parameters` call #1 runs ungated by design).
    let initial = match host.command(instance, WireCommand::GetParameterSnapshot) {
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        }) => snapshot,
        other => panic!("expected current ParameterSnapshot, got {other:?}"),
    };
    assert_eq!(initial.enumeration_revision(), 1);

    // Hold `ReenumerateParameters`' `enumerate_parameters` at the
    // gate — the publish is genuinely in flight on the UI thread.
    let reenum_seq = host.send_command(instance, WireCommand::ReenumerateParameters);
    wait_armed(&gate, "c.enumerate_parameters");

    // The snapshot query pipelines behind it: held verbatim, it must
    // not answer the stale pre-scan revision. `Scan` still answers —
    // the command loop is alive and only the instance transaction is
    // busy — and the silence proves neither reply emitted early.
    let snap_seq = host.send_command(instance, WireCommand::GetParameterSnapshot);
    assert_alive(&mut host);
    expect_silence(&mut host, Duration::from_millis(300));

    gate_open(&gate);
    let refreshed = match host.recv_reply(reenum_seq, instance) {
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        }) => snapshot,
        other => panic!("expected refreshed ParameterSnapshot, got {other:?}"),
    };
    assert_eq!(refreshed.enumeration_revision(), 2);
    let held = match host.recv_reply(snap_seq, instance) {
        Ok(WireReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        }) => snapshot,
        other => panic!("expected held ParameterSnapshot, got {other:?}"),
    };
    assert_eq!(
        held.enumeration_revision(),
        refreshed.enumeration_revision(),
        "the held snapshot query must read post-scan state, not the pre-scan revision"
    );

    host.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0), "Shutdown must exit(0)");
}

/// The actual L1 runner marshals state hooks to its Windows owner
/// thread. Hold the fixture at the midpoint of eight independent
/// cells, then attempt same-instance and sibling process blocks while
/// the state hook is genuinely active. A missing gate would permit
/// a deterministic torn restore or phantom save, not merely a race
/// with probabilistic observation. Repeat each state entry point in a
/// fresh child and prove the skipped instance resumes without a
/// lifecycle reset. The ABI tests separately exercise real plugins.
#[test]
#[cfg(any(windows, target_os = "linux"))]
#[expect(clippy::too_many_lines)]
fn e2e_state_exchange_excludes_only_its_own_process_blocks() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    for (tag, command) in [
        ("save", WireCommand::SaveState),
        (
            "adhoc",
            WireCommand::CaptureState {
                mode: StateCaptureMode::AdHoc,
            },
        ),
        (
            "restore",
            WireCommand::RestoreState {
                bytes: [42_u64; 8].into_iter().flat_map(u64::to_le_bytes).collect(),
            },
        ),
    ] {
        let key0 = unique_key("state-a");
        let key1 = unique_key("state-b");
        let mut segment0 = create_segment(&key0);
        let mut segment1 = create_segment(&key1);
        let gate = gate_dir(tag);
        let gate_env = gate.to_str().expect("gate path is UTF-8");
        gate_open(&gate);
        let mut host = MiniHost::spawn_with_env(
            &[],
            &[
                ("RUVIFORM_LIFECYCLE_GATE_DIR", gate_env),
                ("RUVIFORM_LIFECYCLE_STATE_RACE", "1"),
            ],
        );
        host.expect_hello();
        for (instance, key) in [(0, &key0), (1, &key1)] {
            assert_eq!(
                host.create_instance(instance, LIFECYCLE_ID, key),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.command(instance, WireCommand::Initialize),
                Ok(WireReply::Ok)
            );
            let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
            assert_eq!(
                host.command(instance, WireCommand::Activate { config }),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.command(instance, WireCommand::StartProcessing),
                Ok(WireReply::Ok)
            );
        }
        let inputs = [vec![0.25_f32; 4], vec![-0.25_f32; 4]];
        let submit = |host: &mut MiniHost, segment: &mut Shmem, seq, instance| {
            write_in_slot(segment, seq, 4, 2, &[], None, &inputs);
            std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
            host.block_in(seq, instance);
        };
        // Make both states nonzero and uniform via observed real blocks.
        submit(&mut host, &mut segment0, 0, 0);
        assert_eq!(
            expect_block_done(&mut host, 0, 0).status,
            ProcessStatus::Continue
        );
        submit(&mut host, &mut segment1, 0, 1);
        assert_eq!(
            expect_block_done(&mut host, 0, 1).status,
            ProcessStatus::Continue
        );

        gate_close(&gate);
        let state_seq = host.send_command(0, command);
        let midpoint = if tag == "restore" {
            "c.restore_state.midpoint"
        } else {
            "c.save_state.midpoint"
        };
        wait_armed(&gate, midpoint);
        submit(&mut host, &mut segment0, 1, 0);
        assert_eq!(
            host.recv_reply(1, 0),
            Err(HostError::StateOperationInProgress),
            "{tag}: target process must not enter a half-state"
        );
        submit(&mut host, &mut segment1, 1, 1);
        assert_eq!(
            expect_block_done(&mut host, 1, 1).status,
            ProcessStatus::Continue
        );
        gate_open(&gate);
        let state = host.recv_reply(state_seq, 0);
        let expected_cells =
            |n: u64| -> Vec<u8> { [n; 8].into_iter().flat_map(u64::to_le_bytes).collect() };
        match (tag, state) {
            ("save", Ok(WireReply::State { bytes })) => {
                assert_eq!(bytes, expected_cells(1));
            }
            ("adhoc", Ok(WireReply::CapturedState { outcome })) => {
                assert_eq!(outcome.bytes, expected_cells(1));
                assert_eq!(
                    outcome.provenance,
                    StateCaptureProvenance::Unverified {
                        lifecycle: LifecycleState::Processing
                    }
                );
            }
            ("restore", Ok(WireReply::Ok)) => {}
            (tag, other) => panic!("unexpected {tag} reply: {other:?}"),
        }
        // No StopProcessing/StartProcessing or activation was issued.
        submit(&mut host, &mut segment0, 2, 0);
        assert_eq!(
            expect_block_done(&mut host, 2, 0).status,
            ProcessStatus::Continue
        );
        let expected = if tag == "restore" { 43 } else { 2 };
        assert_eq!(
            host.command(0, WireCommand::SaveState),
            Ok(WireReply::State {
                bytes: expected_cells(expected)
            })
        );
        assert_eq!(
            host.command(1, WireCommand::SaveState),
            Ok(WireReply::State {
                bytes: expected_cells(2)
            })
        );
        host.send(&Message::Shutdown);
        assert_eq!(host.wait_exit().code(), Some(0));
        let _ = std::fs::remove_dir_all(&gate);
    }
}

/// Linux's owner can be indefinitely stalled while the command loop
/// still serves. The host observes a missing reply, then terminates
/// the child; no false success or spontaneous process exit is allowed.
#[test]
#[cfg(target_os = "linux")]
fn linux_hung_state_owner_keeps_child_responsive_until_parent_kill() {
    const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";
    let key = unique_key("lc-hung-state");
    let _segment = create_segment(&key);
    let gate = gate_dir("hung-state");
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[("RUVIFORM_LIFECYCLE_GATE_DIR", gate.to_str().unwrap())],
    );
    host.expect_hello();
    let instance = 0;
    assert_eq!(
        host.create_instance(instance, LIFECYCLE_ID, &key),
        Ok(WireReply::Ok)
    );
    assert_eq!(
        host.command(instance, WireCommand::Initialize),
        Ok(WireReply::Ok)
    );
    let _seq = host.send_command(instance, WireCommand::RestoreState { bytes: Vec::new() });
    wait_armed(&gate, "c.restore_state");
    expect_silence(&mut host, Duration::from_millis(500));
    assert_alive(&mut host);
    assert!(host.child.try_wait().unwrap().is_none());
    host.child
        .kill()
        .expect("kill child with wedged state owner");
    assert!(!host.wait_exit().success());
    std::fs::remove_dir_all(gate).unwrap();
}

/// Actual cdylib VST3/CLAP fixtures, production ABI adapter, production
/// runner and two real instances. Block inside the state call itself,
/// including the VST3 distributed readback arm, and show the skipped
/// parameter event did not change state or audio. This is native hosted
/// non-GUI ABI evidence, not a physical-device or display measurement.
#[cfg(any(windows, target_os = "linux"))]
#[expect(clippy::too_many_lines)]
fn real_abi_state_exclusion_lane(program: &std::path::Path, vst3: bool) {
    let arms = if vst3 {
        &[
            ("save", "save"),
            ("adhoc", "save"),
            ("restore", "restore"),
            ("readback", "save"),
        ][..]
    } else {
        &[("save", "save"), ("adhoc", "save"), ("restore", "restore")][..]
    };
    for &(tag, phase) in arms {
        let prefix = if vst3 { "vst3" } else { "clap" };
        let gate = gate_dir(&format!("{prefix}-{tag}"));
        let gate_env = gate.to_str().expect("gate path is UTF-8");
        gate_open(&gate);
        let mut host = MiniHost::spawn_program_with_env(
            program.as_os_str(),
            &[],
            &[
                ("RUVIFORM_FIXTURE_STATE_GATE_DIR", gate_env),
                ("RUVIFORM_FIXTURE_STATE_GATE_PHASE", phase),
            ],
        );
        host.expect_hello();
        let descriptors = expect_scanned(host.scan());
        let stateful = descriptors
            .iter()
            .find(|descriptor| descriptor.name == "test_stateful")
            .expect("stateful ABI descriptor");
        let key0 = unique_key("abistate-a");
        let key1 = unique_key("abistate-b");
        let mut segment0 = create_segment(&key0);
        let mut segment1 = create_segment(&key1);
        for (instance, key) in [(0, &key0), (1, &key1)] {
            assert_eq!(
                host.create_instance(instance, &stateful.id, key),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.command(instance, WireCommand::Initialize),
                Ok(WireReply::Ok)
            );
            let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
            assert_eq!(
                host.command(instance, WireCommand::Activate { config }),
                Ok(WireReply::Ok)
            );
            assert_eq!(
                host.command(instance, WireCommand::StartProcessing),
                Ok(WireReply::Ok)
            );
        }
        let initial = match host.command(0, WireCommand::SaveState) {
            Ok(WireReply::State { bytes }) => bytes,
            other => panic!("expected initial ABI state: {other:?}"),
        };
        assert_ne!(initial, [] as [u8; 0]);
        // Discard any initialization/save gate marker before arming the
        // actual experiment, so a stale marker cannot satisfy the oracle.
        let _ = std::fs::remove_file(gate.join("armed"));
        gate_close(&gate);
        let command = match tag {
            "save" => WireCommand::SaveState,
            "adhoc" => WireCommand::CaptureState {
                mode: StateCaptureMode::AdHoc,
            },
            _ => WireCommand::RestoreState {
                bytes: initial.clone(),
            },
        };
        let seq = host.send_command(0, command);
        wait_armed(&gate, phase);
        let inputs = [vec![0.5_f32; 4], vec![-0.25_f32; 4]];
        let events = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.875).unwrap(),
            }),
        )];
        write_in_slot(&mut segment0, 0, 4, 2, &events, None, &inputs);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        host.block_in(0, 0);
        assert_eq!(
            host.recv_reply(0, 0),
            Err(HostError::StateOperationInProgress),
            "{prefix}/{tag}: state hook was armed but target block was not excluded"
        );
        write_in_slot(&mut segment1, 0, 4, 2, &[], None, &inputs);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        host.block_in(0, 1);
        assert_eq!(
            expect_block_done(&mut host, 0, 1).status,
            ProcessStatus::Continue
        );
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let (_, _, _, sibling) = read_out_slot(&segment1, 0);
        assert_eq!(sibling, inputs);
        gate_open(&gate);
        match (tag, host.recv_reply(seq, 0)) {
            ("save", Ok(WireReply::State { bytes })) => assert_eq!(bytes, initial),
            ("adhoc", Ok(WireReply::CapturedState { outcome })) => {
                assert_eq!(outcome.bytes, initial);
            }
            ("restore" | "readback", Ok(WireReply::Ok)) => {}
            (tag, other) => panic!("unexpected {prefix}/{tag} state reply: {other:?}"),
        }
        assert_eq!(
            host.command(0, WireCommand::SaveState),
            Ok(WireReply::State {
                bytes: initial.clone()
            }),
            "{prefix}/{tag}: a rejected parameter event must not be applied"
        );
        // Resume the same Processing instance. The very same event now
        // reaches its real ABI processor and changes both PCM channels.
        write_in_slot(&mut segment0, 1, 4, 2, &events, None, &inputs);
        std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
        host.block_in(1, 0);
        assert_eq!(
            expect_block_done(&mut host, 1, 0).status,
            ProcessStatus::Continue
        );
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        let (_, _, _, samples) = read_out_slot(&segment0, 1);
        assert_eq!(samples, [vec![0.875_f32; 4], vec![-0.4375_f32; 4]]);
        host.send(&Message::Shutdown);
        assert_eq!(host.wait_exit().code(), Some(0));
        let _ = std::fs::remove_dir_all(&gate);
    }
}

#[test]
#[ignore = "requires the workspace-built VST3 fixture cdylib and l1-runner"]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_vst3_state_exchange_excludes_own_audio_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-vst3-l1-runner",
        "cargo build -p ruviform-plugin-test-vst3 --features l1-runner",
    );
    real_abi_state_exclusion_lane(&runner, true);
}

#[test]
#[ignore = "requires the workspace-built CLAP fixture cdylib and l1-runner"]
#[cfg(any(windows, target_os = "linux"))]
fn e2e_clap_state_exchange_excludes_own_audio_real_abi() {
    let runner = real_abi_runner(
        "ruviform-plugin-test-clap-l1-runner",
        "cargo build -p ruviform-plugin-test-clap --features l1-runner",
    );
    real_abi_state_exclusion_lane(&runner, false);
}

/// A healthy editor hook may occupy the child UI owner without
/// blocking the command serve loop; a co-resident editor waits on
/// that same FIFO, but an editor in a separate child does not.
#[test]
#[cfg(windows)]
fn e2e_gui_healthy_occupied_hook_serializes_sibling_editor_verbs() {
    let gate = gate_dir("healthy-editor");
    let mut host = MiniHost::spawn_with_env(
        &[],
        &[("RUVIFORM_GUI_RESIZE_GATE_DIR", gate.to_str().unwrap())],
    );
    let mut dedicated = MiniHost::spawn_runner();
    host.expect_hello();
    dedicated.expect_hello();
    let a_key = unique_key("healthy-a");
    let b_key = unique_key("healthy-b");
    let c_key = unique_key("healthy-c");
    let (_a_segment, _b_segment, _c_segment) = (
        create_segment(&a_key),
        create_segment(&b_key),
        create_segment(&c_key),
    );
    assert_eq!(host.create_instance(0, GUI_ID, &a_key), Ok(WireReply::Ok));
    assert_eq!(host.create_instance(1, GUI_ID, &b_key), Ok(WireReply::Ok));
    assert_eq!(
        dedicated.create_instance(0, GUI_ID, &c_key),
        Ok(WireReply::Ok)
    );

    for result in [
        try_open_gui_floating(&mut host, 0),
        try_open_gui_floating(&mut host, 1),
        try_open_gui_floating(&mut dedicated, 0),
    ] {
        match result {
            Ok(WireReply::Opened { .. }) => {}
            Err(HostError::Ipc) => {
                // Same documented window-station refusal as the
                // other floating tests; not evidence of serialization.
                eprintln!("rf#1971: NotRun: container creation refused");
                host.send(&Message::Shutdown);
                dedicated.send(&Message::Shutdown);
                assert_eq!(host.wait_exit().code(), Some(0));
                assert_eq!(dedicated.wait_exit().code(), Some(0));
                std::fs::remove_dir_all(&gate).unwrap();
                return;
            }
            other => panic!("expected Opened or explicit environment refusal, got {other:?}"),
        }
    }

    let resize = |width| WireCommand::SetGuiSize {
        size: GuiSize {
            width,
            height: 240.0,
        },
    };
    // Baseline, before occupying the owner.
    assert_eq!(host.command(1, resize(320.0)), Ok(WireReply::Ok));
    let slow = host.send_command(0, resize(321.0));
    wait_armed(&gate, "gui.resize");
    let sibling = host.send_command(1, resize(320.0));

    // Scan is read after the sibling request but completes before the
    // held hook, proving an active command loop, not a stuck wire.
    assert_eq!(expect_scanned(host.scan()).len(), 5);
    assert_eq!(dedicated.command(0, resize(320.0)), Ok(WireReply::Ok));
    assert!(
        matches!(
            host.inbound.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "sibling editor completed while the shared owner was still occupied"
    );

    gate_open(&gate);
    assert_eq!(host.recv_reply(slow, 0), Ok(WireReply::Ok));
    assert_eq!(host.recv_reply(sibling, 1), Ok(WireReply::Ok));
    // The same child recovers without timeout, kill, or restart.
    assert_eq!(host.command(1, WireCommand::CloseGui), Ok(WireReply::Ok));
    assert!(matches!(
        try_open_gui_floating(&mut host, 1),
        Ok(WireReply::Opened { .. })
    ));
    host.send(&Message::Shutdown);
    dedicated.send(&Message::Shutdown);
    assert_eq!(host.wait_exit().code(), Some(0));
    assert_eq!(dedicated.wait_exit().code(), Some(0));
    std::fs::remove_dir_all(&gate).unwrap();
    eprintln!(
        "rf#1971: occupied hook, queued sibling, independent child, healthy recovery observed"
    );
}
