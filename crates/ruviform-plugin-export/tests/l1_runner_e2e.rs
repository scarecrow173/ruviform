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
use ruviform_plugin_core::{
    Event, EventKind, GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind,
    GuiSize, HostError, LifecycleState, ParamEvent, ParamId, ParamValue,
    ParameterEnumerationStatus, ParentLease, PluginDescriptor, ProcessConfig, ProcessStatus,
    StateCaptureContext, StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance,
    StateCaptureScope, StateCaptureToken, TransportInfo,
};
#[cfg(windows)]
use ruviform_plugin_core::{LifecycleError, LifecycleEvent};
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
        let mut command = Command::new(RUNNER);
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
    /// GUI-floating mechanism bit (wire v6). No bit claims per-instance
    /// plugin support.
    fn expect_hello(&self) {
        match self.recv() {
            Message::Hello {
                version,
                capabilities,
            } => {
                assert_eq!(version, wire::WIRE_VERSION, "Hello wire version");
                #[cfg(windows)]
                assert_eq!(
                    capabilities,
                    wire::WIRE_CAPABILITY_GUI_FLOATING
                        | wire::WIRE_CAPABILITY_STATE_CAPTURE
                        | wire::WIRE_CAPABILITY_PROVENANCE
                        | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
                        | wire::WIRE_CAPABILITY_DECLARED_TAIL,
                    "the audio runner must advertise the GUI, capture, provenance, parameter-snapshot and declared-tail mechanisms on Windows"
                );
                #[cfg(not(windows))]
                assert_eq!(
                    capabilities,
                    wire::WIRE_CAPABILITY_STATE_CAPTURE
                        | wire::WIRE_CAPABILITY_PROVENANCE
                        | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
                        | wire::WIRE_CAPABILITY_DECLARED_TAIL
                );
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
/// to the family), `OpenGui mode=Docked` is the defined
/// `Err(Unsupported)`, and the handle check still precedes the GUI
/// vocabulary on an unregistered handle.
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

    // `Docked` is a typed capability-unsupported refusal — it must
    // not fall back to floating or attempt the unapproved cross-process
    // child-window topology.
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
        Err(HostError::Unsupported)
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
    let path =
        std::env::temp_dir().join(format!("rvpe-lifecycle-{}-{tag}.log", std::process::id()));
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
#[cfg(windows)]
fn gate_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rvpe-gate-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create gate dir");
    dir
}

/// Reads the gate's `armed` file — one hook tag per line, in the order
/// the gated hooks reached the barrier. Absent → empty.
#[cfg(windows)]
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
#[cfg(windows)]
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
#[cfg(windows)]
fn gate_open(dir: &std::path::Path) {
    std::fs::write(dir.join("go"), b"").expect("open gate");
}

/// Re-arms the gate — removes `go` so the next gated hook blocks again
/// (`armed` keeps accumulating across cycles).
#[cfg(windows)]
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
#[cfg(windows)]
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
#[cfg(windows)]
fn e2e_destroy_reply_waits_for_ui_retire_ack() {
    gated_destroy_ack("retire", false);
}

#[test]
#[cfg(windows)]
fn remint_only_after_ack_initializes_a_fresh_instance() {
    gated_destroy_ack("remint", true);
}

#[cfg(windows)]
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
#[cfg(windows)]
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
#[cfg(windows)]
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
#[cfg(windows)]
fn e2e_wedged_retire_shutdown_never_answers_ok() {
    wedged_retire("wedged", false);
}

#[test]
#[cfg(windows)]
fn e2e_wedged_retire_eof_never_answers_ok() {
    wedged_retire("wedged-eof", true);
}

#[cfg(windows)]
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
