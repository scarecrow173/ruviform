//! `ruviform-plugin-export` — the plugin-side (production-side) L1
//! out-of-process runner of the Ruviform media foundation (Issue #76;
//! wire-v2 instance registry per Issue #117; wire-v3 video path per
//! Issue #118).
//!
//! The crate is a thin library with two public entries: [`run`]
//! (audio) and [`run_video`] (video, wire v3). A plugin author's (or
//! adapter's) binary calls the matching one from `main` with the
//! built-in factories, and the child process then serves plugin
//! instances to the parent host over the L1 protocol. On the parent
//! side the binary is registered as
//! `ruviform_plugin_host::OutOfProcessSpec::program` (audio) or the
//! video spec counterpart — the `PluginHost` composite spawns it and
//! registers instances inside it.
//!
//! ## Process model
//!
//! One child process hosts up to [`wire::WIRE_MAX_INSTANCES`] plugin
//! instances in a runner-side registry keyed by the wire-v2 `u32
//! instance` envelope field. The host mints a handle with
//! [`wire::Command::CreateInstance`] (whose payload carries the plugin
//! id and the shm attachment — the v1 argv bootstrap moved onto the
//! wire), reclaims it with [`wire::Command::DestroyInstance`], and
//! finishes with the instance-less `Shutdown`. The control plane is
//! the stdio pipe: framed [`wire::Message`]s — `Hello` (child →
//! parent, first frame), `Command`/`Reply`, the shm doorbells
//! `BlockIn`/`BlockDone` and `Shutdown`. The data plane is one named
//! shared-memory segment per registered instance, created by the
//! parent and attached by the child (see the internal `shm` module).
//! Audio blocks, events and transport travel through fixed-layout
//! shm slots; `BlockIn { seq, instance }` is the doorbell that hands
//! in-slot `seq % in_depth` of that instance's segment to the child.
//!
//! The video runner ([`run_video`]) serves the same framed pipe and
//! registry contract with `CreateVideoInstance` in place of
//! `CreateInstance` — the create payload carries the
//! `VideoProcessConfig` the instance's `vshm` segment (one `in` + one
//! `out` frame region, see the internal `vshm` module) was sized
//! from. The video channel is purely message-driven — `VideoRender`
//! carries its frame descriptor inside the command — so a video
//! child owns no doorbells: an inbound `BlockIn` is direction-legal
//! foreign traffic and is dropped silently.
//!
//! ## `argv` contract
//!
//! ```text
//! <runner>
//! ```
//!
//! The runner accepts **no arguments**. Wire v2 retired the
//! `--ruviform-plugin-id` / `--ruviform-shm-key` bootstrap flags —
//! their values now arrive per instance in `CreateInstance` (or
//! `CreateVideoInstance` for `run_video`). Any argv
//! entry, including a `--ruviform-*` flag, is a defined usage
//! rejection: a stderr diagnostic plus exit 2 without a `Hello` (the
//! parent observes spawn → EOF and converges to `HostError::Ipc`
//! instead of hanging).
//!
//! ## Exit semantics
//!
//! - `0` — `Shutdown` received or clean stdin EOF at a frame boundary:
//!   every registered instance's lifecycle is normalized
//!   (`Processing → stop → Activated → Deactivate → Initialized →
//!   Destroy → Destroyed`, best-effort) and the process exits.
//! - `1` — transport/protocol failure: stdin I/O error, a truncated
//!   frame, a frame over [`wire::WIRE_MAX_PAYLOAD`], a decode failure
//!   or an inbound message kind a child must never receive
//!   (`Hello`/`Reply`/`BlockDone` travel child → parent only).
//! - `2` — `argv` usage error (no `Hello` is sent).
//!
//! ## Dispatch semantics
//!
//! Every inbound `Command` resolves its envelope `instance` first:
//! `Scan` is child-scoped ([`wire::WIRE_INSTANCE_NONE`]),
//! `CreateInstance`/`DestroyInstance` manage the registry, and every
//! other verb resolves the handle — an unregistered one is a defined
//! `Err(HostError::InvalidHandle)` reply, never a dead child.
//! `CreateInstance` fails defined too:
//! [`HostError::UnknownPluginId`] (id not among the factories),
//! [`HostError::InstanceLimit`] (registry full),
//! [`HostError::Ipc`] (duplicate handle or shm attach/header
//! mismatch) or [`HostError::PluginFailed`] (factory panic) — and
//! leaves no half-registered entry.
//!
//! ## State-capture agreement pass-through
//!
//! The audio runner advertises [`wire::WIRE_CAPABILITY_STATE_CAPTURE`]
//! as a mechanism capability. The bit does not mean every instance or
//! plugin supports coordinated capture: each instance carries its own
//! child-side `StateCaptureIssuer`, and `BeginStateCapture` mints a
//! token only when the plugin declares the agreement hooks. The parent
//! proxy remains metadata transport; token validation, single-use
//! consumption, lifecycle invalidation, exact-echo verification and
//! provenance construction stay inside this child-side control plane.
//! The video runner does not advertise the state-capture family.
//!
//! Instance commands then map onto the `ErasedPlugin` surface with the
//! same lifecycle semantics as the L0 `InProcessHost` (`Initialize` /
//! `Activate` report `InitFailed`/`ActivateFailed`, `StartProcessing`
//! failure rolls back to `Activated`, `StopProcessing` errors are
//! advisory). Illegal transitions surface as
//! `Err(HostError::Lifecycle(_))` inside the wire `Reply` — never as a
//! panic. A plugin panic (hook or `process_host`) is caught and
//! returned as `Err(HostError::PluginFailed)`; the child stays alive
//! and keeps serving commands.
//!
//! ## `unsafe`
//!
//! The crate contains no `unsafe` outside the scoped
//! `shared_memory` slice accessors in the internal `shm`/`vshm`
//! modules (two each) — see their deviation notes (the design assumed
//! safe accessors; `shared_memory` 0.12.4's are `unsafe fn`) — and,
//! on Windows, the internal `gui` module's Win32 calls plus its one
//! scoped `unsafe impl Send` marshal handoff, each carrying a SAFETY
//! comment at the call site.
//!
//! **RT contract:** every item here is **non-RT only** — the runner is
//! the non-RT end of the L1 link; the host's RT leg lives in
//! `ruviform-plugin-host`.
//!
//! Contract source: `docs/designs/plugin-l1-out-of-process.md` (Issue
//! #76 design), `docs/specs/plugin-l1-out-of-process.md`,
//! `docs/designs/issue-117-bundle-child-process.md` (wire v2),
//! `docs/designs/issue-118-video-l1.md` (wire v3 video),
//! `docs/designs/issue-872-l1-oos-plugin-editor-host.md` (wire v6
//! GUI floating — slice 2, Issue #883).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{Ordering, fence};
use std::sync::mpsc;
use std::thread;

use ruviform_media_core::MediaTime;
#[cfg(windows)]
use ruviform_plugin_core::GuiHandle;
use ruviform_plugin_core::wire::{self, Command as WireCommand, Message, Reply as WireReply};
use ruviform_plugin_core::{
    AdapterIdentity, AdapterLoadProvenance, BufferView, BufferViewMut, DirtyNotice, ErasedPlugin,
    ErasedVideoPlugin, Event, EventList, HostError, HostInput, HostOutput, L1ArtifactLaunch,
    Lifecycle, LifecycleEvent, LifecycleState, OwnedPluginDescriptor, ParamId, ParamInfoOwned,
    ParamNotice, ParameterGenerationTracker, ParameterInvalidationReason, ParameterScanResult,
    PlainParamValue, PluginFactory, PluginProvenance, PrepareError, ProcessConfig, ProcessContext,
    ProcessResult, ProvenanceField, RescanAspects, StateCaptureAgreementCapability,
    StateCaptureIssuer, StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance,
    VideoPluginFactory, VideoProcessConfig, stable_state_capture_boundary,
};
use ruviform_video_core::VideoFrame;

#[cfg(windows)]
#[expect(unsafe_code)]
mod gui;
mod shm;
mod vshm;

const USAGE: &str = "usage: <runner>";
const EXIT_USAGE: u8 = 2;

/// The `Hello.capabilities` the audio runner advertises. Wire v11's
/// [`wire::WIRE_CAPABILITY_STATE_CAPTURE`] bit and wire v12's
/// [`wire::WIRE_CAPABILITY_PROVENANCE`] bit are present on every OS
/// because the runner implements those verb transports and child-side
/// mechanisms; neither is a claim that any individual plugin, instance,
/// or provenance dimension is supported. [`wire::WIRE_CAPABILITY_GUI_FLOATING`]
/// joins them only where the child-owned UI-thread mechanism exists
/// (Windows, this slice). The video runner always passes `0`: its
/// dispatch owns none of the GUI, audio state-capture, or audio
/// provenance legs.
#[cfg(windows)]
const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_GUI_FLOATING
    | wire::WIRE_CAPABILITY_STATE_CAPTURE
    | wire::WIRE_CAPABILITY_PROVENANCE
    | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT;
/// The non-Windows counterpart — see the Windows arm above.
#[cfg(not(windows))]
const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_STATE_CAPTURE
    | wire::WIRE_CAPABILITY_PROVENANCE
    | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT;

/// The child-process entry point — a plugin binary calls this from
/// `main` and returns the result as the process exit code.
///
/// `factories` are the plugin types built into the binary; the child
/// registers instances of them in its registry as `CreateInstance`
/// commands arrive (the envelope `instance` handle is host-minted).
/// See the crate docs for the `argv` contract, exit semantics and the
/// handshake (`Hello` → `Scan` → `CreateInstance`).
///
/// The function drives a single-threaded message loop on stdin/stdout
/// and returns only on `Shutdown`, stdin EOF or a defined-rejection
/// failure — it never hangs on malformed input.
///
/// # Examples
///
/// ```no_run
/// // In a plugin binary's `main`:
/// fn main() -> std::process::ExitCode {
///     ruviform_plugin_export::run(vec![])
/// }
/// ```
#[must_use]
pub fn run(factories: Vec<Box<dyn PluginFactory>>) -> ExitCode {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut encode_buf = match boot(&mut output, AUDIO_HELLO_CAPABILITIES) {
        Ok(scratch) => scratch,
        Err(code) => return code,
    };
    run_audio(factories, &mut output, &mut encode_buf)
}

/// The production arbitrary-artifact child-process entry point.
///
/// Unlike [`run`], which is for compile-time embedded plugin binaries and
/// rejects every argv entry, this entry point accepts exactly the canonical
/// [`L1ArtifactLaunch`] argv shape. `adapter_identity` is the compile-time
/// identity of the adapter-specific runner binary. The launch is fail-closed:
/// malformed argv or an adapter mismatch exits with usage status, and an
/// artifact load failure, an empty scan, missing adapter provenance, an ABI
/// mismatch exits before `Hello` is
/// emitted. The artifact bytes are measured before module load, and the
/// adapter-reported loaded-artifact SHA-256 is checked again after scan. There is no executable-directory lookup, environment override or
/// other fallback.
///
/// `load` receives only the explicit artifact path and must return every
/// factory scanned from that artifact. Returning an empty vector is an
/// unsupported-artifact failure for this runner contract.
#[must_use]
pub fn run_artifact<E>(
    adapter_identity: &AdapterIdentity,
    load: impl FnOnce(&Path) -> Result<Vec<Box<dyn PluginFactory>>, E>,
) -> ExitCode
where
    E: std::fmt::Display,
{
    let launch = match L1ArtifactLaunch::parse_runner_args(std::env::args_os().skip(1)) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!(
                "ruviform-plugin-export: {error}
{}",
                artifact_usage()
            );
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if launch.adapter_identity() != adapter_identity {
        eprintln!(
            "ruviform-plugin-export: adapter identity mismatch: launch expects {}, runner is {}
{}",
            launch.adapter_identity(),
            adapter_identity,
            artifact_usage()
        );
        return ExitCode::from(EXIT_USAGE);
    }
    if let Err(reason) = validate_artifact_bytes_before_load(&launch) {
        eprintln!("ruviform-plugin-export: {reason}");
        return ExitCode::FAILURE;
    }
    let factories = match load(launch.artifact_path()) {
        Ok(factories) => factories,
        Err(error) => {
            eprintln!(
                "ruviform-plugin-export: cannot load artifact {}: {error}",
                launch.artifact_path().display()
            );
            return ExitCode::FAILURE;
        }
    };
    if let Err(reason) = validate_artifact_factories(&factories, &launch) {
        eprintln!("ruviform-plugin-export: {reason}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut encode_buf = match boot_validated(&mut output, AUDIO_HELLO_CAPABILITIES) {
        Ok(scratch) => scratch,
        Err(code) => return code,
    };
    run_audio(factories, &mut output, &mut encode_buf)
}

fn artifact_usage() -> String {
    format!(
        "usage: <runner> {} <path> {} <sha256> {} <adapter>",
        ruviform_plugin_core::L1_ARTIFACT_PATH_ARG,
        ruviform_plugin_core::L1_ARTIFACT_SHA256_ARG,
        ruviform_plugin_core::L1_ADAPTER_IDENTITY_ARG
    )
}

fn validate_artifact_bytes_before_load(launch: &L1ArtifactLaunch) -> Result<(), String> {
    let bytes = std::fs::read(launch.artifact_path()).map_err(|error| {
        format!(
            "cannot read artifact {} before load: {error}",
            launch.artifact_path().display()
        )
    })?;
    let measured = ruviform_plugin_core::sha256_hex(&bytes);
    if measured != launch.artifact_sha256().as_str() {
        return Err(format!(
            "artifact identity mismatch before load: launch digest {}, measured {measured}",
            launch.artifact_sha256()
        ));
    }
    Ok(())
}

fn validate_artifact_factories(
    factories: &[Box<dyn PluginFactory>],
    launch: &L1ArtifactLaunch,
) -> Result<(), String> {
    if factories.is_empty() {
        return Err(format!(
            "unsupported artifact {}: adapter scanned no plugins",
            launch.artifact_path().display()
        ));
    }
    for factory in factories {
        let Some(load) = factory.adapter_load_provenance() else {
            return Err(format!(
                "artifact identity unavailable: adapter reported no load provenance for {}",
                factory.descriptor().id
            ));
        };
        if load.abi != launch.adapter_identity().as_str() {
            return Err(format!(
                "adapter identity mismatch: launch expects {}, loaded factory reports {}",
                launch.adapter_identity(),
                load.abi
            ));
        }
        let artifact_matches = matches!(
            &load.artifact,
            Some(ruviform_plugin_core::PluginArtifactIdentity::BinarySha256(digest))
                if digest == launch.artifact_sha256().as_str()
        );
        if !artifact_matches {
            return Err(format!(
                "artifact identity mismatch for {}: launch digest {} was not observed",
                factory.descriptor().id,
                launch.artifact_sha256()
            ));
        }
    }
    Ok(())
}

fn run_audio(
    factories: Vec<Box<dyn PluginFactory>>,
    output: &mut impl Write,
    encode_buf: &mut Vec<u8>,
) -> ExitCode {
    let mut runner = Runner {
        factories,
        instances: HashMap::new(),
        #[cfg(windows)]
        gui: None,
        #[cfg(windows)]
        gui_reply_tx: None,
        #[cfg(windows)]
        next_gui_reply_id: 0,
        events_scratch: Vec::new(),
    };

    serve(&mut runner, io::stdin(), output, encode_buf)
}

/// The child-process entry point of the **video** runner — the
/// [`run`] counterpart a video plugin binary calls from `main` and
/// returns as the process exit code (wire v3, Issue #118).
///
/// `factories` are the video plugin types built into the binary; the
/// child registers instances of them as `CreateVideoInstance`
/// commands arrive — the create payload carries the
/// `VideoProcessConfig` whose `initialize`-time replay and per-
/// instance `vshm` sizing the registry then owns. The framed pipe,
/// `Hello`/`Scan`/`Shutdown` handshake, `argv` rejection, exit
/// semantics, panic normalization and teardown are [`run`]'s
/// verbatim; the differences are the verb set (video tags) and the
/// absent doorbell data plane — see `RunnerCore`.
///
/// # Examples
///
/// ```no_run
/// // In a video plugin binary's `main`:
/// fn main() -> std::process::ExitCode {
///     ruviform_plugin_export::run_video(vec![])
/// }
/// ```
#[must_use]
pub fn run_video(factories: Vec<Box<dyn VideoPluginFactory>>) -> ExitCode {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut encode_buf = match boot(&mut output, 0) {
        Ok(scratch) => scratch,
        Err(code) => return code,
    };

    let mut runner = VideoRunner {
        factories,
        instances: HashMap::new(),
    };

    serve(&mut runner, io::stdin(), &mut output, &mut encode_buf)
}

/// The shared boot contract both runners open with — wire v3: no
/// bootstrap arguments (the retired `--ruviform-*` flags moved into
/// the create command payloads, and a `run*()`-based runner accepts
/// no user args either; any argv entry is the defined usage
/// rejection), then the `Hello` write — the first frame a child
/// emits, before any create lands, so a peer sees a live handshake
/// even while the registry is still empty. `capabilities` is the
/// `Hello` bitfield the caller advertises — the audio runner's
/// state-capture mechanism bit plus wire v6's
/// `WIRE_CAPABILITY_GUI_FLOATING` where the GUI mechanism exists
/// (`run` on Windows), and `0` always for `run_video`. On
/// success this returns the shared encode scratch [`serve`] reuses;
/// on failure the early process exit code.
fn boot(output: &mut impl Write, capabilities: u32) -> Result<Vec<u8>, ExitCode> {
    if std::env::args_os().nth(1).is_some() {
        eprintln!(
            "ruviform-plugin-export: unexpected arguments
{USAGE}"
        );
        return Err(ExitCode::from(EXIT_USAGE));
    }
    boot_validated(output, capabilities)
}

fn boot_validated(output: &mut impl Write, capabilities: u32) -> Result<Vec<u8>, ExitCode> {
    let mut encode_buf = Vec::new();
    if wire::write_message(
        output,
        &Message::Hello {
            version: wire::WIRE_VERSION,
            capabilities,
        },
        &mut encode_buf,
    )
    .is_err()
    {
        return Err(ExitCode::FAILURE);
    }
    Ok(encode_buf)
}

/// One item on the serve loop's inbound channel — a decoded stdin
/// frame pushed by the reader thread, or a deferred GUI marshal's
/// reply posted back by the UI thread. The command loop is the single
/// consumer and the single stdout writer, so wire ordering and reply
/// attribution stay exactly the single-threaded contract they were.
pub(crate) enum LoopMsg {
    /// A decoded parent→child frame, delivered in arrival order.
    Frame(Message),
    /// A deferred GUI marshal completed on the UI thread — carries
    /// the marshal's correlation id and its `run_verb` verdict. The
    /// command loop performs the `gui_handle` bookkeeping, then
    /// writes the matching `Reply`.
    GuiReply {
        /// The id [`Runner::dispatch_gui`] minted for this marshal.
        reply_id: u64,
        /// The verb's verdict — `Opened`/`Ok`/defined `Err`.
        result: Result<WireReply, HostError>,
    },
    /// stdin reached a clean EOF at a frame boundary — the parent is
    /// gone.
    Eof,
    /// stdin read failed — carries the io error text for the
    /// diagnostic the loop prints before exiting `FAILURE`.
    IoError(String),
    /// A frame arrived but failed to decode — carries the wire error
    /// text for the same diagnostic.
    DecodeError(String),
}

/// What [`RunnerCore::dispatch`] resolved a `Command` to. GUI verbs
/// marshal asynchronously now (rf#1316): the command loop must keep
/// serving `BlockIn` doorbells while a plugin editor hook is in
/// flight — including one wedged forever — so a marshaled verb
/// reports [`DispatchOutcome::DeferredGui`] and its `Reply` is
/// produced later when the UI thread posts the matching
/// [`LoopMsg::GuiReply`].
enum DispatchOutcome {
    /// Answer now — the loop writes `Reply { seq, instance, result }`
    /// for the command's `seq`.
    Answer(Result<WireReply, HostError>),
    /// A GUI marshal is in flight under `reply_id`; `closing` records
    /// whether the verb was `CloseGui` so the deferred `gui_reply`
    /// bookkeeping can fold the surface exactly as the synchronous
    /// path did. No `Reply` is written until the `GuiReply` lands.
    DeferredGui {
        /// Correlation id the UI thread echoes in `LoopMsg::GuiReply`.
        reply_id: u64,
        /// `true` when the marshaled verb was `CloseGui`.
        closing: bool,
    },
}

/// A marshaled GUI verb the command loop is still owed a `Reply` for.
struct PendingGui {
    /// The command envelope `seq` the eventual `Reply` echoes.
    seq: u64,
    /// The command envelope `instance` the `Reply` echoes.
    instance: u32,
    /// Whether the verb was `CloseGui` — forwarded to `gui_reply`.
    closing: bool,
}

/// What a kind-specific runner supplies the shared [`serve`] loop:
/// command dispatch, inbound-doorbell handling and teardown
/// normalization. [`Runner`] (audio) and [`VideoRunner`] implement
/// it, so framing, replies and the protocol-violation exits stay
/// identical across kinds.
trait RunnerCore {
    /// Resolves the envelope `instance` and dispatches `command`.
    /// [`DispatchOutcome::DeferredGui`] means a GUI marshal is in
    /// flight — the `Reply` arrives later via `gui_reply` under the
    /// returned id instead of being written now.
    fn dispatch(&mut self, instance: u32, command: WireCommand) -> DispatchOutcome;
    /// Handles one inbound `BlockIn` doorbell — `Some(reply)` to
    /// answer it (`BlockDone` on success, `Reply{seq, Err}` on
    /// rejection) or `None` to drop it: a kind with no doorbell data
    /// plane treats the direction-legal `BlockIn` as unattributable
    /// foreign traffic, not a protocol violation.
    fn block_in(&mut self, instance: u32, seq: u64) -> Option<Message>;
    /// Books a deferred GUI marshal's surface bookkeeping and hands
    /// the verdict back for the `Reply` write — the async counterpart
    /// of the bookkeeping the synchronous `dispatch_gui` did inline.
    /// `closing` is the verb's `CloseGui` flag. The default is a
    /// passthrough: only the audio runner marshals GUI verbs, so a
    /// kind that never defers never has bookkeeping to do.
    fn gui_reply(
        &mut self,
        instance: u32,
        closing: bool,
        result: Result<WireReply, HostError>,
    ) -> Result<WireReply, HostError> {
        let _ = (instance, closing);
        result
    }
    /// Hands the runner the loop's inbound-channel sender so a
    /// deferred GUI marshal can post its `LoopMsg::GuiReply` back.
    /// The default drops it: only the audio runner owns the marshal
    /// seam, and a kind that never defers needs no reply route.
    fn adopt_loop_tx(&mut self, _tx: mpsc::Sender<LoopMsg>) {}
    /// Best-effort lifecycle normalization of every live entry.
    fn normalize_all(&mut self);
}

/// The framed stdin/stdout command loop. A dedicated reader thread
/// owns stdin and pushes decoded frames onto the loop channel, so the
/// command loop multiplexes parent frames with deferred GUI replies
/// instead of parking inside a marshal — the separation rf#1316
/// requires: a plugin editor hook wedged on the UI thread stalls only
/// its own verb's `Reply`, never the `BlockIn` data plane.
///
/// `input` moves into the reader thread whole (`Send + 'static`); the
/// loop itself stays the single stdout writer — `output`/`encode_buf`
/// are borrowed exactly as before, so every `Reply`/`BlockDone` frame
/// keeps single-writer ordering. Returns the process exit code:
/// `SUCCESS` on `Shutdown` or a clean EOF at a frame boundary,
/// `FAILURE` on any transport/protocol violation (after best-effort
/// lifecycle normalization in both cases).
fn serve(
    runner: &mut impl RunnerCore,
    input: impl Read + Send + 'static,
    output: &mut impl Write,
    encode_buf: &mut Vec<u8>,
) -> ExitCode {
    let (loop_tx, loop_rx) = mpsc::channel::<LoopMsg>();
    // The runner learns the reply route before the loop starts so a
    // `DeferredGui` dispatch can always reach it.
    runner.adopt_loop_tx(loop_tx.clone());
    let reader = thread::Builder::new()
        .name("rvf-l1-stdin".into())
        .spawn(move || stdin_reader(input, &loop_tx));
    if reader.is_err() {
        eprintln!("ruviform-plugin-export: stdin reader spawn failed");
        runner.normalize_all();
        return ExitCode::FAILURE;
    }

    // GUI verbs the loop has dispatched but not yet answered — keyed
    // by the marshal's `reply_id` so a `GuiReply` writes the `Reply`
    // for exactly its command's `seq`/`instance`.
    let mut pending_gui: HashMap<u64, PendingGui> = HashMap::new();
    loop {
        // `outbound` is the frame to write this iteration — a command
        // `Reply`, a doorbell `BlockDone`/`Reply`, or a deferred GUI
        // verb's `Reply`. `None` means nothing to write: a deferred
        // GUI marshal (its `Reply` comes with the `GuiReply`) or a
        // doorbell the kind dropped.
        let outbound = match loop_rx.recv() {
            Ok(LoopMsg::Frame(message)) => match message {
                Message::Command { seq, instance, cmd } => match runner.dispatch(instance, cmd) {
                    DispatchOutcome::Answer(result) => Some(Message::Reply {
                        seq,
                        instance,
                        result,
                    }),
                    DispatchOutcome::DeferredGui { reply_id, closing } => {
                        pending_gui.insert(
                            reply_id,
                            PendingGui {
                                seq,
                                instance,
                                closing,
                            },
                        );
                        None
                    }
                },
                // The doorbell `seq` space is disjoint from the command
                // `seq` space by construction: the host sets
                // `BLOCK_SEQ_FLAG` (`1 << 63`, `l1::data` in
                // `ruviform-plugin-host`) on every `BlockIn` seq and
                // demultiplexes the child's replies on that bit. The
                // runner echoes the seq and instance verbatim —
                // `BlockDone` on success, `Reply{seq, Err}` on rejection
                // — or drops the doorbell (`block_in` → `None`, the
                // video kind, which owns no doorbell data plane): no
                // child-side partition work is needed either way.
                Message::BlockIn { seq, instance } => runner.block_in(instance, seq),
                Message::Shutdown => {
                    runner.normalize_all();
                    return ExitCode::SUCCESS;
                }
                // `Hello`/`Reply`/`BlockDone` are child → parent messages:
                // receiving one inbound is a protocol violation. The
                // diagnostic is a bounded kind label — a hostile payload
                // (e.g. a max-size `Reply::State`) is never dumped whole.
                _ => {
                    eprintln!(
                        "ruviform-plugin-export: protocol violation: inbound {}",
                        inbound_label(&message)
                    );
                    runner.normalize_all();
                    return ExitCode::FAILURE;
                }
            },
            Ok(LoopMsg::GuiReply { reply_id, result }) => {
                match pending_gui.remove(&reply_id) {
                    Some(pending) => {
                        let result = runner.gui_reply(pending.instance, pending.closing, result);
                        Some(Message::Reply {
                            seq: pending.seq,
                            instance: pending.instance,
                            result,
                        })
                    }
                    // A `GuiReply` with no pending marshal is internal
                    // bookkeeping drift, not wire traffic — drop it
                    // rather than fail the child over a reply that
                    // carries no host-visible frame.
                    None => None,
                }
            }
            Ok(LoopMsg::Eof) => {
                // Clean EOF at a frame boundary — the parent is gone.
                runner.normalize_all();
                return ExitCode::SUCCESS;
            }
            Ok(LoopMsg::IoError(error)) => {
                eprintln!("ruviform-plugin-export: {error}");
                runner.normalize_all();
                return ExitCode::FAILURE;
            }
            Ok(LoopMsg::DecodeError(error)) => {
                eprintln!("ruviform-plugin-export: undecodable frame: {error}");
                runner.normalize_all();
                return ExitCode::FAILURE;
            }
            // Every sender is gone without a terminal frame — only
            // reachable if the reader thread died mid-frame; treat as
            // the transport failure it is.
            Err(_) => {
                eprintln!("ruviform-plugin-export: control channel closed");
                runner.normalize_all();
                return ExitCode::FAILURE;
            }
        };
        let Some(message) = outbound else {
            continue;
        };
        if wire::write_message(output, &message, encode_buf).is_err() {
            eprintln!("ruviform-plugin-export: control-plane write failed");
            runner.normalize_all();
            return ExitCode::FAILURE;
        }
    }
}

/// The stdin reader thread body — decodes parent→child frames and
/// pushes them onto the serve loop's channel in arrival order, then
/// exits on a clean EOF, a decode failure, an I/O error, or the loop
/// going away (its receiver dropped). Owning `input` here is what
/// lets the command loop stay responsive: a blocking `read_frame`
/// would otherwise park the whole loop — and with it every `BlockIn`
/// doorbell — behind whatever the loop is currently doing.
fn stdin_reader(mut input: impl Read, tx: &mpsc::Sender<LoopMsg>) {
    let mut frame_buf = Vec::new();
    loop {
        match wire::read_frame(&mut input, &mut frame_buf) {
            Ok(true) => match wire::decode(&frame_buf) {
                Ok(message) => {
                    if tx.send(LoopMsg::Frame(message)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    let _ = tx.send(LoopMsg::DecodeError(error.to_string()));
                    return;
                }
            },
            Ok(false) => {
                let _ = tx.send(LoopMsg::Eof);
                return;
            }
            Err(error) => {
                let _ = tx.send(LoopMsg::IoError(error.to_string()));
                return;
            }
        }
    }
}

/// A bounded label for a protocol-violating inbound message — the
/// kind name plus its correlation seq, never the payload.
fn inbound_label(message: &Message) -> String {
    match message {
        Message::Hello { .. } => "Hello".to_owned(),
        Message::Reply { seq, .. } => format!("Reply seq={seq}"),
        Message::BlockDone { seq, .. } => format!("BlockDone seq={seq}"),
        _ => "unassigned kind".to_owned(),
    }
}

/// The message-loop state: factories (for `Scan` and `CreateInstance`)
/// and the live-instance registry.
struct Runner {
    factories: Vec<Box<dyn PluginFactory>>,
    /// Live instances by their wire `instance` envelope handle —
    /// at most [`wire::WIRE_MAX_INSTANCES`] entries. The key range is
    /// codec-enforced (a `Command` cannot decode with an out-of-range
    /// instance), so the map never sees an illegal key.
    instances: HashMap<u32, InstanceEntry>,
    /// The lazily spawned GUI UI thread (wire v6, `#[cfg(windows)]`
    /// — the `gui` module exists only where the mechanism does).
    /// `None` until the first marshalable GUI verb arrives, so an
    /// audio-only child owns no thread, window or message pump —
    /// identical to before. `Some` ⟹ a live pump; teardown joins it.
    #[cfg(windows)]
    gui: Option<gui::Ui>,
    /// The serve loop's inbound-channel sender clone — the route a
    /// deferred GUI marshal's `LoopMsg::GuiReply` takes back to the
    /// command loop. `None` only before `adopt_loop_tx` runs (the
    /// loop adopts it before the first dispatch, so a marshal always
    /// finds `Some`).
    #[cfg(windows)]
    gui_reply_tx: Option<mpsc::Sender<LoopMsg>>,
    /// Monotonic id source correlating a marshaled GUI verb with its
    /// deferred `GuiReply` — one in-flight marshal per command, so
    /// collisions are impossible while the map entry lives.
    #[cfg(windows)]
    next_gui_reply_id: u64,
    /// Shared `Event` decode scratch — `process_block` serves one
    /// block at a time, so a single buffer covers every instance.
    events_scratch: Vec<Event>,
}

/// One registered instance: the plugin object, its lifecycle mirror,
/// its own attached shm segment and reusable block staging.
struct InstanceEntry {
    instance: Box<dyn ErasedPlugin>,
    /// Owned descriptor snapshot captured from the creating factory.
    descriptor: OwnedPluginDescriptor,
    /// Adapter/loader facts measured by the factory, when it is an
    /// adapter implementation. A plain statically linked factory has
    /// `None` and the query honestly reports those dimensions as
    /// unsupported instead of inventing them.
    adapter_load: Option<AdapterLoadProvenance>,
    lifecycle: Lifecycle,
    context: ProcessContext,
    /// `max_frames` of the last successful `Activate` — bounds the
    /// accepted block length (`None` while not activated).
    activated_max_frames: Option<u32>,
    segment: shm::Segment,
    /// Planar `f32` staging — `channels * frames`, channel-major.
    staging_in: Vec<f32>,
    staging_out: Vec<f32>,
    /// Queued canonical `Event` reports awaiting a `DrainOutputReports`
    /// reply — the plugin appends since-last-drain events here and
    /// each reply answers at most `WIRE_MAX_EVENTS`, oldest first.
    report_backlog: Vec<Event>,
    /// Queued [`DirtyNotice`]s awaiting a `DrainDirtyNotices` reply
    /// (wire v7, Issue #891) — same chunked-backlog contract as
    /// `report_backlog` over the flag-style vocabulary.
    dirty_backlog: Vec<DirtyNotice>,
    /// Queued [`ParamNotice`]s awaiting a `DrainParamNotices` reply
    /// (wire v9, Issue #912) — same chunked-backlog contract as
    /// `report_backlog` over the occurrence-ordered vocabulary.
    param_backlog: Vec<ParamNotice>,
    /// Child-side state-capture issuer/validator for this instance.
    /// Tokens never cross instances; dropping the entry drops the
    /// issuer with the handle.
    capture_issuer: StateCaptureIssuer,
    /// Host-owned post-attach parameter snapshot registry. Query reads
    /// this immutable state only; refresh alone runs the non-RT plugin
    /// scan hook. Generation/revision/lineage rules stay in core.
    parameter_tracker: ParameterGenerationTracker,
    /// Surface bookkeeping (wire v6) — `Some` while an `Opened` reply
    /// minted a live GUI surface for this instance, `None` before and
    /// after the surface's fold. `#[cfg(windows)]`: off Windows the
    /// whole GUI verb family is a defined `Unsupported` and the field
    /// would never be read.
    #[cfg(windows)]
    gui_handle: Option<GuiHandle>,
}

impl Runner {
    /// Resolves the envelope `instance` and dispatches `command`:
    /// `Scan`/registry verbs are runner-level, everything else goes to
    /// the entry the handle names — an unregistered handle is
    /// `Err(HostError::InvalidHandle)`, never a dead child.
    fn dispatch(&mut self, instance: u32, command: WireCommand) -> DispatchOutcome {
        match command {
            WireCommand::Scan => DispatchOutcome::Answer(self.scan()),
            WireCommand::CreateInstance {
                plugin_id,
                shm_key,
                in_depth,
                out_depth,
            } => DispatchOutcome::Answer(
                self.create_instance(instance, &plugin_id, &shm_key, in_depth, out_depth),
            ),
            WireCommand::DestroyInstance => {
                DispatchOutcome::Answer(self.destroy_instance(instance))
            }
            // The GUI verb family is runner-level — wire v6's
            // surface verbs, wire v8's `SetGuiFocusTarget`/
            // `SetGuiPopup` (Issue #630) and wire v17's
            // `SendGuiPointer` (rf#1242 Phase 3): the entry's
            // dispatch never sees them because the UI thread handle
            // and the marshal seam live here (an entry cannot reach
            // runner state). The handle check stays first.
            gui_command @ (WireCommand::OpenGui { .. }
            | WireCommand::CloseGui
            | WireCommand::SetGuiSize { .. }
            | WireCommand::SetGuiVisibility { .. }
            | WireCommand::SetGuiFocus { .. }
            | WireCommand::SendGuiKey { .. }
            | WireCommand::SendGuiPointer { .. }
            | WireCommand::SetGuiFocusTarget { .. }
            | WireCommand::SetGuiPopup { .. }) => self.dispatch_gui(instance, gui_command),
            instance_command => DispatchOutcome::Answer(match self.instances.get_mut(&instance) {
                Some(entry) => entry.dispatch(instance_command),
                None => Err(HostError::InvalidHandle),
            }),
        }
    }

    /// The GUI leg of [`Runner::dispatch`] (Windows — the wire-v6 UI
    /// thread mechanism, now carrying the wire-v8 verbs too): handle
    /// resolve precedes everything (the shared dispatch order), then
    /// the defined rejections that need no UI mechanism — `Docked`
    /// mode (the cross-process `WS_CHILD`/`SetParent` topology Issue
    /// #115 banned; this runner never advertises
    /// [`wire::WIRE_CAPABILITY_GUI_DOCKED`], so the mode is refused
    /// here before the lazy spawn/marshal — rf#1242) and every verb
    /// but `OpenGui` against a surface-less instance (`CloseGui`'s
    /// settled no-surface vocabulary, `InvalidValue`, generalized to
    /// the family) — then the marshal boundary: spawn the UI thread
    /// lazily and hand the verb over **without parking**.
    ///
    /// rf#1316: the marshal is asynchronous — the command loop keeps
    /// serving `BlockIn` doorbells (and any later command) while the
    /// plugin's editor hook runs on the UI thread, so an editor hook
    /// that wedges stalls only this verb's `Reply`, never the audio
    /// data plane. The `gui_handle` bookkeeping moved to
    /// [`RunnerCore::gui_reply`], which runs when the deferred
    /// `LoopMsg::GuiReply` lands — still before the `Reply` is
    /// written, so the host-visible ordering is unchanged.
    #[cfg(windows)]
    fn dispatch_gui(&mut self, instance: u32, command: WireCommand) -> DispatchOutcome {
        let Some(entry) = self.instances.get_mut(&instance) else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        if entry.gui_handle.is_none() && !matches!(command, WireCommand::OpenGui { .. }) {
            return DispatchOutcome::Answer(Err(HostError::InvalidValue));
        }
        // rf#1242: `OpenGui{Docked}` is a defined refusal that needs
        // no UI mechanism — reject it before the lazy UI-thread spawn
        // so a doomed verb never starts the GUI machinery. `run_verb`
        // keeps the identical verdict as its totality backstop.
        if matches!(
            &command,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Docked,
                ..
            }
        ) {
            return DispatchOutcome::Answer(Err(HostError::Unsupported));
        }
        let ui = match self.gui.as_mut() {
            Some(ui) => ui,
            None => match gui::Ui::spawn() {
                Ok(ui) => self.gui.insert(ui),
                Err(error) => return DispatchOutcome::Answer(Err(error)),
            },
        };
        let Some(reply_tx) = self.gui_reply_tx.clone() else {
            // `adopt_loop_tx` runs before the first dispatch, so a
            // missing sender is internal drift — the defined Ipc
            // vocabulary, never a panic.
            return DispatchOutcome::Answer(Err(HostError::Ipc));
        };
        let reply_id = self.next_gui_reply_id;
        self.next_gui_reply_id = self.next_gui_reply_id.wrapping_add(1);
        let closing = matches!(command, WireCommand::CloseGui);
        // The `&mut *entry.instance` borrow ends with this call — the
        // UI thread's `SendPluginPtr` is the only handle the hook
        // sees, and the command loop is free to run `process_host`
        // (and any later command) concurrently per the plugin
        // format's own process-vs-editor threading contract (rf#1316).
        match ui.verb(instance, &mut *entry.instance, command, reply_id, reply_tx) {
            Ok(()) => DispatchOutcome::DeferredGui { reply_id, closing },
            Err(error) => DispatchOutcome::Answer(Err(error)),
        }
    }

    /// The deferred half of [`Runner::dispatch_gui`]'s bookkeeping —
    /// runs on the command loop when the UI thread posts the verb's
    /// `LoopMsg::GuiReply`, before the `Reply` is written. Sets
    /// `gui_handle` on an `Opened`, clears it on a successful
    /// `CloseGui`, exactly as the synchronous path did inline.
    #[cfg(windows)]
    fn gui_reply(
        &mut self,
        instance: u32,
        closing: bool,
        result: Result<WireReply, HostError>,
    ) -> Result<WireReply, HostError> {
        if let Some(entry) = self.instances.get_mut(&instance) {
            match result.as_ref().ok() {
                Some(WireReply::Opened { gui, .. }) => entry.gui_handle = Some(*gui),
                Some(WireReply::Ok) if closing => entry.gui_handle = None,
                _ => {}
            }
        }
        result
    }

    /// The non-Windows counterpart: once the handle resolves, every
    /// GUI verb is the defined `Err(Unsupported)` — the honest
    /// non-support vocabulary matching the unadvertised bit (a verb
    /// sent anyway still gets a defined answer).
    #[cfg(not(windows))]
    fn dispatch_gui(&mut self, instance: u32, _command: WireCommand) -> DispatchOutcome {
        DispatchOutcome::Answer(if self.instances.contains_key(&instance) {
            Err(HostError::Unsupported)
        } else {
            Err(HostError::InvalidHandle)
        })
    }

    /// `Scan`: enumerate every factory's descriptor →
    /// `Reply::Scanned`. `factory.descriptor()` is plugin code —
    /// guarded exactly like `create()`/the hooks: a panic is
    /// `Err(HostError::PluginFailed)` and the child survives.
    fn scan(&mut self) -> Result<WireReply, HostError> {
        catch_unwind(AssertUnwindSafe(|| {
            self.factories
                .iter()
                .map(|factory| wire::Descriptor::from(factory.descriptor()))
                .collect()
        }))
        .map(WireReply::Scanned)
        .map_err(|_| HostError::PluginFailed)
    }

    /// `CreateInstance`: validate the plugin id, capacity and handle
    /// freshness, attach the segment, run `create()` — every failure
    /// is a defined `Err` and leaves the registry untouched.
    fn create_instance(
        &mut self,
        instance: u32,
        plugin_id: &str,
        shm_key: &str,
        in_depth: u32,
        out_depth: u32,
    ) -> Result<WireReply, HostError> {
        // `factory.descriptor()` is plugin code — same guard class as
        // `create()` and the hooks.
        let index = catch_unwind(AssertUnwindSafe(|| {
            self.factories
                .iter()
                .position(|factory| factory.descriptor().id == plugin_id)
        }))
        .map_err(|_| HostError::PluginFailed)?
        .ok_or(HostError::UnknownPluginId)?;
        // Capacity precedes the duplicate check: a full registry
        // already holds every legal handle value, so checking the
        // handle first would make `InstanceLimit` unreachable.
        if self.instances.len() >= usize::try_from(wire::WIRE_MAX_INSTANCES).unwrap_or(usize::MAX) {
            return Err(HostError::InstanceLimit);
        }
        if self.instances.contains_key(&instance) {
            // Minting a live handle twice is a host-side contract
            // violation — defined `Err(Ipc)`, not a crash.
            return Err(HostError::Ipc);
        }
        let segment =
            shm::Segment::attach(shm_key, in_depth, out_depth).map_err(|_| HostError::Ipc)?;
        let descriptor = OwnedPluginDescriptor::from(self.factories[index].descriptor());
        let adapter_load = self.factories[index].adapter_load_provenance();
        let plugin = catch_unwind(AssertUnwindSafe(|| self.factories[index].create()))
            .map_err(|_| HostError::PluginFailed)?;
        self.instances.insert(
            instance,
            InstanceEntry {
                instance: plugin,
                descriptor,
                adapter_load,
                lifecycle: Lifecycle::new(),
                context: ProcessContext::new(),
                activated_max_frames: None,
                segment,
                staging_in: Vec::new(),
                staging_out: Vec::new(),
                report_backlog: Vec::new(),
                dirty_backlog: Vec::new(),
                param_backlog: Vec::new(),
                capture_issuer: StateCaptureIssuer::new(),
                parameter_tracker: ParameterGenerationTracker::new(),
                #[cfg(windows)]
                gui_handle: None,
            },
        );
        Ok(WireReply::Ok)
    }

    /// `DestroyInstance`: fold a live GUI surface first (best-effort
    /// close on the UI thread), then normalize the entry's lifecycle,
    /// detach its segment (drop) and remove the handle → `Reply::Ok`.
    /// An unregistered handle is `Err(InvalidHandle)`.
    fn destroy_instance(&mut self, instance: u32) -> Result<WireReply, HostError> {
        let Some(mut entry) = self.instances.remove(&instance) else {
            return Err(HostError::InvalidHandle);
        };
        #[cfg(windows)]
        if entry.gui_handle.is_some()
            && let Some(ui) = self.gui.as_mut()
        {
            // The GUI surface folds with its instance — best-effort:
            // the plugin's `close_gui` and the container destroy both
            // run regardless of the hook's verdict (teardown never
            // fails).
            ui.close_surface(instance, &mut *entry.instance);
            entry.gui_handle = None;
        }
        entry.capture_issuer.invalidate();
        entry.normalize();
        Ok(WireReply::Ok)
    }

    /// `BlockIn`: resolve the instance and run its block. An
    /// unregistered handle is a defined `Err(InvalidHandle)` — the
    /// flagged `Reply` the host's block-in-flight map answers with.
    fn process_block(&mut self, instance: u32, seq: u64) -> Result<ProcessResult, HostError> {
        let events_scratch = &mut self.events_scratch;
        match self.instances.get_mut(&instance) {
            Some(entry) => entry.process_block(seq, events_scratch),
            None => Err(HostError::InvalidHandle),
        }
    }

    /// Best-effort lifecycle normalization of every live instance
    /// before exit (`Shutdown` / stdin EOF / fatal error) — teardown
    /// never fails, so sibling instances are normalized even when one
    /// plugin's hooks panic.
    fn normalize_all(&mut self) {
        // GUI teardown precedes the lifecycle walk: every live
        // surface folds on the UI thread (plugin `close_gui` +
        // container destroy), then the UI thread itself drains and
        // joins — a wedged one never returns from this, which the
        // wedge contract accepts: the child stays put and the
        // parent's `command_timeout` → kill converges it.
        #[cfg(windows)]
        {
            if let Some(ui) = self.gui.as_mut() {
                for (instance, entry) in &mut self.instances {
                    if entry.gui_handle.is_some() {
                        ui.close_surface(*instance, &mut *entry.instance);
                        entry.gui_handle = None;
                    }
                }
            }
            if let Some(ui) = self.gui.take() {
                ui.shutdown();
            }
        }
        for entry in self.instances.values_mut() {
            entry.normalize();
        }
    }
}

impl RunnerCore for Runner {
    fn dispatch(&mut self, instance: u32, command: WireCommand) -> DispatchOutcome {
        Runner::dispatch(self, instance, command)
    }

    #[cfg(windows)]
    fn gui_reply(
        &mut self,
        instance: u32,
        closing: bool,
        result: Result<WireReply, HostError>,
    ) -> Result<WireReply, HostError> {
        Runner::gui_reply(self, instance, closing, result)
    }

    #[cfg(windows)]
    fn adopt_loop_tx(&mut self, tx: mpsc::Sender<LoopMsg>) {
        self.gui_reply_tx = Some(tx);
    }

    fn block_in(&mut self, instance: u32, seq: u64) -> Option<Message> {
        // The doorbell's release edge on the writer side is paired
        // here before touching shm — a real atomic fence
        // (`std::sync::atomic::fence`), not a compiler fence:
        // ordering across the process boundary rests on the fence
        // plus the pipe-read syscall.
        fence(Ordering::Acquire);
        Some(match self.process_block(instance, seq) {
            Ok(result) => {
                // Publish the out-slot before the doorbell — same
                // real-fence Release edge.
                fence(Ordering::Release);
                Message::BlockDone {
                    seq,
                    instance,
                    result,
                }
            }
            Err(error) => Message::Reply {
                seq,
                instance,
                result: Err(error),
            },
        })
    }

    fn normalize_all(&mut self) {
        Runner::normalize_all(self);
    }
}

/// Host-constructed provenance for an ad-hoc capture at the current
/// lifecycle boundary. Byte-capture success never upgrades this to
/// verified agreement.
fn capture_provenance(lifecycle: LifecycleState) -> StateCaptureProvenance {
    if stable_state_capture_boundary(lifecycle) {
        StateCaptureProvenance::HostStableBoundary { lifecycle }
    } else {
        StateCaptureProvenance::Unverified { lifecycle }
    }
}

/// Runs a plugin hook catching unwinds; a panic maps to
/// `Err(HostError::PluginFailed)` — the child process survives. The
/// instance is an explicit parameter so callers can hold disjoint
/// field borrows (e.g. `context`, `segment`). `AssertUnwindSafe`: a
/// panicking hook may leave the plugin in an inconsistent state —
/// that is the documented `PluginFailed` contract, and the runner
/// keeps dispatching afterwards.
fn guarded<R, P: ?Sized>(plugin: &mut P, hook: impl FnOnce(&mut P) -> R) -> Result<R, HostError> {
    catch_unwind(AssertUnwindSafe(|| hook(plugin))).map_err(|_| HostError::PluginFailed)
}

/// Owned copy of the legacy static table — the static-only fallback,
/// never evidence that a live post-attach ABI scan ran.
fn static_parameter_rows(plugin: &dyn ErasedPlugin) -> Vec<ParamInfoOwned> {
    plugin.params().iter().map(ParamInfoOwned::from).collect()
}

/// Conservative structural-rescan classification matching the L0 host:
/// value/text/info-like notices do not invalidate write capability, while
/// all/reload/io/other and unknown retained bits do.
fn is_structural_rescan(notice: &ParamNotice) -> bool {
    let ParamNotice::RescanRequested { aspects } = notice else {
        return false;
    };
    let non_structural = RescanAspects::VALUES.bits()
        | RescanAspects::INFO.bits()
        | RescanAspects::TEXT.bits()
        | RescanAspects::LATENCY.bits()
        | RescanAspects::MIDI_CC.bits()
        | RescanAspects::KEYSWITCH.bits();
    aspects.bits() & !non_structural != 0
}

fn invalidate_for_param_notices(tracker: &mut ParameterGenerationTracker, drained: &[ParamNotice]) {
    if drained.iter().any(is_structural_rescan) {
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
    }
}

impl InstanceEntry {
    /// Dispatches one instance-scoped `wire::Command`, mirroring
    /// the L0 `InProcessHost` semantics. Plugin hooks run under
    /// `catch_unwind`: a panic becomes `Err(HostError::PluginFailed)`
    /// and never kills the child.
    fn dispatch(&mut self, command: WireCommand) -> Result<WireReply, HostError> {
        let invalidates_capture = matches!(
            &command,
            WireCommand::Initialize
                | WireCommand::Activate { .. }
                | WireCommand::StartProcessing
                | WireCommand::StopProcessing
                | WireCommand::Deactivate
                | WireCommand::RestoreState { .. }
        );
        if invalidates_capture {
            self.capture_issuer.invalidate();
        }
        match command {
            WireCommand::Initialize => self.initialize(),
            WireCommand::Activate { config } => self.activate(&config),
            WireCommand::StartProcessing => self.start_processing(),
            WireCommand::StopProcessing => self.stop_processing(),
            WireCommand::Deactivate => self.deactivate(),
            WireCommand::SaveState => guarded(&mut *self.instance, ErasedPlugin::save_state)
                .and_then(|inner| inner)
                .map(|bytes| WireReply::State { bytes }),
            WireCommand::BeginStateCapture => self.begin_state_capture(),
            WireCommand::CaptureState { mode } => self.capture_state(mode),
            WireCommand::QueryProvenance => Ok(WireReply::Provenance {
                provenance: Box::new(self.provenance()),
            }),
            WireCommand::GetParameterSnapshot => Ok(WireReply::ParameterSnapshot {
                status: self.parameter_tracker.status().clone(),
            }),
            WireCommand::ReenumerateParameters => self.reenumerate_parameters(),
            WireCommand::RestoreState { bytes } => {
                guarded(&mut *self.instance, |plugin| plugin.restore_state(&bytes))
                    .and_then(|inner| inner)
                    .map(|()| WireReply::Ok)
            }
            WireCommand::DrainOutputReports => self.drain_output_reports(),
            WireCommand::DrainDirtyNotices => self.drain_dirty_notices(),
            WireCommand::DrainParamNotices => self.drain_param_notices(),
            // `#[non_exhaustive]` — the wire-v3 video verbs are the
            // cross-kind defined rejection on an audio entry, as is
            // any verb a later WIRE_VERSION adds. The wire-v6 GUI
            // family never reaches here — `Runner::dispatch`
            // intercepts it for the marshal leg first.
            _ => Err(HostError::Unsupported),
        }
    }

    /// The child-side half of the provenance query. Host placement and
    /// the parent's public handle identity are not knowable here and stay
    /// `Unsupported` for the parent to overlay. Descriptor metadata is
    /// scan/handshake metadata; artifact, ABI and adapter revision are
    /// adapter observations only when the adapter factory measured them.
    fn provenance(&self) -> PluginProvenance {
        PluginProvenance {
            descriptor: ProvenanceField::scan_verified(self.descriptor.clone()),
            artifact: self
                .adapter_load
                .as_ref()
                .map_or(ProvenanceField::Unsupported, |load| {
                    load.artifact
                        .clone()
                        .map_or(ProvenanceField::Unknown, ProvenanceField::host_observed)
                }),
            abi: self
                .adapter_load
                .as_ref()
                .map_or(ProvenanceField::Unsupported, |load| {
                    ProvenanceField::host_observed(load.abi.clone())
                }),
            host_mode: ProvenanceField::Unsupported,
            adapter_revision: self
                .adapter_load
                .as_ref()
                .map_or(ProvenanceField::Unsupported, |load| {
                    ProvenanceField::host_observed(load.adapter_revision.clone())
                }),
            instance: ProvenanceField::Unsupported,
        }
    }

    /// `BeginStateCapture`: only a plugin that declares the agreement
    /// hooks can receive a candidate token. The issuer enforces the
    /// stable non-processing boundary; hook failure or panic invalidates
    /// the candidate before the error returns.
    fn begin_state_capture(&mut self) -> Result<WireReply, HostError> {
        let capability = guarded(&mut *self.instance, |plugin| {
            plugin.state_capture_capability()
        })?;
        if capability.agreement != StateCaptureAgreementCapability::Declared {
            return Err(HostError::Unsupported);
        }
        let context = self.capture_issuer.begin(self.lifecycle.state())?;
        let acknowledged = guarded(&mut *self.instance, |plugin| {
            plugin.begin_state_capture(context)
        })
        .and_then(|inner| inner);
        if let Err(error) = acknowledged {
            self.capture_issuer.invalidate();
            return Err(error);
        }
        Ok(WireReply::StateCaptureAgreement { context })
    }

    /// `CaptureState`: `AdHoc` uses the byte capture hook without
    /// promoting its provenance, while `Agreed` consumes the token
    /// before plugin code runs and accepts only an exact token echo.
    fn capture_state(&mut self, mode: StateCaptureMode) -> Result<WireReply, HostError> {
        let lifecycle = self.lifecycle.state();
        let (bytes, provenance) = match mode {
            StateCaptureMode::AdHoc => {
                let bytes = guarded(&mut *self.instance, ErasedPlugin::save_state)
                    .and_then(|inner| inner)?;
                (bytes, capture_provenance(lifecycle))
            }
            StateCaptureMode::Agreed { token } => {
                let context = self.capture_issuer.take_for_capture(token, lifecycle)?;
                let capability = guarded(&mut *self.instance, |plugin| {
                    plugin.state_capture_capability()
                })?;
                if capability.agreement != StateCaptureAgreementCapability::Declared {
                    return Err(HostError::Unsupported);
                }
                let response = guarded(&mut *self.instance, |plugin| {
                    plugin.capture_state_with_agreement(context)
                })
                .and_then(|inner| inner)?;
                if response.token != token {
                    return Err(HostError::PluginFailed);
                }
                (
                    response.bytes,
                    StateCaptureProvenance::VerifiedAgreement { token, lifecycle },
                )
            }
            _ => return Err(HostError::Unsupported),
        };
        Ok(WireReply::CapturedState {
            outcome: StateCaptureOutcome { bytes, provenance },
        })
    }

    /// Initial post-attach scan attempt. Scan failure leaves `Unknown`
    /// without turning a successful lifecycle transition into a scan
    /// verdict; explicit refresh is the retry surface. `Unsupported`
    /// means static-only, so generation 1 is assembled from `params()`.
    fn scan_initial_parameters(&mut self) {
        let scan = match guarded(&mut *self.instance, ErasedPlugin::enumerate_parameters) {
            Ok(Ok(rows)) => ParameterScanResult::Complete(rows),
            Ok(Err(HostError::Unsupported)) => {
                ParameterScanResult::Complete(static_parameter_rows(&*self.instance))
            }
            Ok(Err(_)) | Err(_) => ParameterScanResult::Failed,
        };
        let _ = self.parameter_tracker.apply_scan(scan);
    }

    /// Explicit non-RT re-enumeration: only a complete hook result is
    /// offered to the tracker; hook failure/panic and invalid publication
    /// never mutate the prior snapshot.
    fn reenumerate_parameters(&mut self) -> Result<WireReply, HostError> {
        let rows = guarded(&mut *self.instance, ErasedPlugin::enumerate_parameters)
            .and_then(|inner| inner)?;
        self.parameter_tracker
            .apply_scan(ParameterScanResult::Complete(rows))
            .map_err(|_| HostError::PluginFailed)?;
        Ok(WireReply::ParameterSnapshot {
            status: self.parameter_tracker.status().clone(),
        })
    }

    /// `DrainOutputReports` (wire v4, Issue #253): pull the plugin's
    /// since-last-drain reports into the entry backlog, then answer
    /// the oldest `WIRE_MAX_EVENTS` — producer order preserved, the
    /// remainder stays queued for the next drain so one host-level
    /// pull loops over successive verbs. Lifecycle-ungated: the
    /// report buffer is plugin state, matching the L0 drain.
    fn drain_output_reports(&mut self) -> Result<WireReply, HostError> {
        guarded(&mut *self.instance, |plugin| {
            plugin.drain_output_reports(&mut self.report_backlog);
        })?;
        let take = self
            .report_backlog
            .len()
            .min(wire::WIRE_MAX_EVENTS as usize);
        let events: Vec<Event> = self.report_backlog.drain(..take).collect();
        Ok(WireReply::Reports { events })
    }

    /// `DrainDirtyNotices` (wire v7, Issue #891): pull the plugin's
    /// since-last-drain dirty notifications into the entry backlog,
    /// then answer the oldest `WIRE_MAX_DIRTY_NOTICES` — the same
    /// chunked, lifecycle-ungated contract as
    /// [`Self::drain_output_reports`].
    fn drain_dirty_notices(&mut self) -> Result<WireReply, HostError> {
        guarded(&mut *self.instance, |plugin| {
            plugin.drain_dirty_notices(&mut self.dirty_backlog);
        })?;
        let take = self
            .dirty_backlog
            .len()
            .min(wire::WIRE_MAX_DIRTY_NOTICES as usize);
        let notices: Vec<DirtyNotice> = self.dirty_backlog.drain(..take).collect();
        Ok(WireReply::DirtyNotices { notices })
    }

    /// `DrainParamNotices` (wire v9, Issue #912): pull the plugin's
    /// since-last-drain param notifications into the entry backlog,
    /// then answer the oldest `WIRE_MAX_PARAM_NOTICES` — the same
    /// chunked, lifecycle-ungated contract as
    /// [`Self::drain_output_reports`].
    fn drain_param_notices(&mut self) -> Result<WireReply, HostError> {
        let before = self.param_backlog.len();
        guarded(&mut *self.instance, |plugin| {
            plugin.drain_param_notices(&mut self.param_backlog);
        })?;
        invalidate_for_param_notices(&mut self.parameter_tracker, &self.param_backlog[before..]);
        let take = self
            .param_backlog
            .len()
            .min(wire::WIRE_MAX_PARAM_NOTICES as usize);
        let notices: Vec<ParamNotice> = self.param_backlog.drain(..take).collect();
        Ok(WireReply::ParamNotices { notices })
    }

    /// `Created → Initialized`: validate first (`InitFailed` is only
    /// legal from `Created`), run the hook, then commit.
    fn initialize(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .state()
            .transition(LifecycleEvent::Initialize)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedPlugin::init) {
            Ok(Ok(())) => {
                self.lifecycle
                    .transition(LifecycleEvent::Initialize)
                    .map_err(HostError::Lifecycle)?;
                self.scan_initial_parameters();
                Ok(WireReply::Ok)
            }
            Ok(Err(error)) => {
                let _ = self.lifecycle.transition(LifecycleEvent::InitFailed);
                Err(error)
            }
            Err(panic) => {
                let _ = self.lifecycle.transition(LifecycleEvent::InitFailed);
                Err(panic)
            }
        }
    }

    /// `Initialized → Activated`: validate, bound-check the config
    /// against the wire ceiling, run `prepare`, then commit.
    fn activate(&mut self, config: &ProcessConfig) -> Result<WireReply, HostError> {
        self.lifecycle
            .state()
            .transition(LifecycleEvent::Activate)
            .map_err(HostError::Lifecycle)?;
        if config.max_frames() > wire::WIRE_MAX_FRAMES {
            let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
            return Err(HostError::Prepare(PrepareError::UnsupportedConfig));
        }
        let context = &mut self.context;
        let prepared = guarded(&mut *self.instance, |plugin| {
            plugin.prepare(config, context)
        });
        match prepared {
            Ok(Ok(())) => {
                self.lifecycle
                    .transition(LifecycleEvent::Activate)
                    .map_err(HostError::Lifecycle)?;
                self.activated_max_frames = Some(config.max_frames());
                Ok(WireReply::Ok)
            }
            Ok(Err(error)) => {
                let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                Err(HostError::Prepare(error))
            }
            Err(panic) => {
                let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                Err(panic)
            }
        }
    }

    /// `Activated → Processing`: commit first; a hook failure rolls
    /// back to `Activated`.
    fn start_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StartProcessing)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedPlugin::start_processing) {
            Ok(Ok(())) => Ok(WireReply::Ok),
            Ok(Err(error)) => {
                let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
                Err(error)
            }
            Err(panic) => {
                let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
                Err(panic)
            }
        }
    }

    /// `Processing → Activated`: commit first — a hook failure is
    /// advisory (the lifecycle has already left `Processing`).
    fn stop_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StopProcessing)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedPlugin::stop_processing) {
            Ok(Ok(())) => Ok(WireReply::Ok),
            Ok(Err(error)) => Err(error),
            Err(panic) => Err(panic),
        }
    }

    fn deactivate(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .state()
            .transition(LifecycleEvent::Deactivate)
            .map_err(HostError::Lifecycle)?;
        guarded(&mut *self.instance, ErasedPlugin::deactivate)??;
        self.lifecycle
            .transition(LifecycleEvent::Deactivate)
            .map_err(HostError::Lifecycle)?;
        self.activated_max_frames = None;
        Ok(WireReply::Ok)
    }

    /// `BlockIn { seq, instance }`: the `process` equivalent.
    /// `Lifecycle` must accept `Process` (i.e. be in `Processing`);
    /// the in-slot is parsed and validated, events/transport decoded,
    /// samples staged, `process_host` run under the panic guard and
    /// the out-slot written. Every rejection maps to the
    /// `Err(HostError)` the caller wraps in a wire `Reply`.
    /// `events_scratch` is the shared decode buffer the parent
    /// `Runner` owns (one block is in flight at a time).
    fn process_block(
        &mut self,
        seq: u64,
        events_scratch: &mut Vec<Event>,
    ) -> Result<ProcessResult, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::Process)
            .map_err(HostError::Lifecycle)?;

        // Immutable segment borrow scope: parse and validate the
        // in-slot, decode transport/events and stage the samples.
        let (frames, channels, events, transport) = {
            let slot = self.segment.in_slot(seq).map_err(|_| HostError::Ipc)?;
            if self
                .activated_max_frames
                .is_some_and(|max| slot.frames > max)
            {
                return Err(HostError::Ipc);
            }
            let transport = if slot.flags & wire::shm::FLAG_TRANSPORT != 0 {
                Some(
                    wire::decode_transport(&mut wire::Reader::new(slot.transport))
                        .map_err(|_| HostError::Ipc)?,
                )
            } else {
                None
            };
            events_scratch.clear();
            for record in 0..slot.event_count as usize {
                let base = record * wire::shm::EVENT_WIRE_SIZE;
                let bytes = &slot.events[base..base + wire::shm::EVENT_WIRE_SIZE];
                events_scratch.push(wire::decode_event_record(bytes).map_err(|_| HostError::Ipc)?);
            }
            let frames = slot.frames as usize;
            let channels = slot.channels as usize;
            self.staging_in.resize(channels * frames, 0.0);
            for channel in 0..channels {
                let base = channel * wire::shm::SAMPLE_STRIDE;
                let source = &slot.samples[base..base + frames * 4];
                let target = &mut self.staging_in[channel * frames..(channel + 1) * frames];
                for (sample, bytes) in target.iter_mut().zip(source.as_chunks::<4>().0) {
                    *sample = f32::from_le_bytes(*bytes);
                }
            }
            let events = EventList::new(events_scratch, slot.frames).map_err(|_| HostError::Ipc)?;
            (slot.frames, slot.channels, events, transport)
        };

        let frames_usize = frames as usize;
        let channels_usize = channels as usize;
        self.staging_out.resize(channels_usize * frames_usize, 0.0);
        // `resize` only zeroes *grown* elements — re-zero the whole
        // buffer so a plugin under-writing its out-view cannot leak
        // the previous block's samples into the out-slot.
        self.staging_out.fill(0.0);
        let in_view = SlotInView {
            channels: channels_usize,
            frames: frames_usize,
            data: &self.staging_in,
        };
        let mut out_view = SlotOutView {
            channels: channels_usize,
            frames: frames_usize,
            data: &mut self.staging_out,
        };
        let inputs = [HostInput(&in_view)];
        let mut outputs = [HostOutput(&mut out_view)];

        // Disjoint field borrows: `plugin`/`context`/`in`/`out`/events
        // scratch never alias, so the unwind guard can hold them all.
        let plugin = &mut *self.instance;
        let context = &mut self.context;
        let Ok(result) = catch_unwind(AssertUnwindSafe(|| {
            plugin.process_host(&inputs, &mut outputs, events, transport, context)
        })) else {
            return Err(HostError::PluginFailed);
        };
        self.segment
            .write_out_slot(seq, frames, channels, result, &self.staging_out);
        Ok(result)
    }

    /// Best-effort lifecycle normalization before exit (`Shutdown` /
    /// stdin EOF / fatal error): `Processing → Activated → Initialized
    /// → Destroyed`, as far as the state machine allows. Hook errors
    /// and panics are ignored — teardown never fails.
    fn normalize(&mut self) {
        if self.lifecycle.state() == LifecycleState::Processing {
            let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
            let _ = guarded(&mut *self.instance, ErasedPlugin::stop_processing);
        }
        if self.lifecycle.state() == LifecycleState::Activated {
            let _ = self.deactivate();
        }
        if matches!(
            self.lifecycle.state(),
            LifecycleState::Created | LifecycleState::Initialized | LifecycleState::Failed
        ) {
            let _ = self.lifecycle.transition(LifecycleEvent::Destroy);
        }
    }
}

/// Borrowed `BufferView` over the channel-major input staging.
struct SlotInView<'a> {
    channels: usize,
    frames: usize,
    data: &'a [f32],
}

impl BufferView for SlotInView<'_> {
    fn channels(&self) -> usize {
        self.channels
    }
    fn frames(&self) -> usize {
        self.frames
    }
    fn channel(&self, index: usize) -> Option<&[f32]> {
        (index < self.channels).then(|| &self.data[index * self.frames..(index + 1) * self.frames])
    }
}

/// Borrowed `BufferViewMut` over the channel-major output staging.
struct SlotOutView<'a> {
    channels: usize,
    frames: usize,
    data: &'a mut [f32],
}

impl BufferView for SlotOutView<'_> {
    fn channels(&self) -> usize {
        self.channels
    }
    fn frames(&self) -> usize {
        self.frames
    }
    fn channel(&self, index: usize) -> Option<&[f32]> {
        (index < self.channels).then(|| &self.data[index * self.frames..(index + 1) * self.frames])
    }
}

impl BufferViewMut for SlotOutView<'_> {
    fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
        if index < self.channels {
            Some(&mut self.data[index * self.frames..(index + 1) * self.frames])
        } else {
            None
        }
    }
}

/// The video message-loop state (wire v3, Issue #118): the video
/// factories plus the live video-instance registry — the [`Runner`]
/// counterpart for the `VideoPluginInstance` kind.
struct VideoRunner {
    factories: Vec<Box<dyn VideoPluginFactory>>,
    /// Live video instances by their wire `instance` envelope handle
    /// — same `WIRE_MAX_INSTANCES` capacity contract as the audio
    /// registry, same codec-enforced key range.
    instances: HashMap<u32, VideoEntry>,
}

/// One registered video instance: the plugin object, its lifecycle
/// mirror, the `CreateVideoInstance`-stashed config — replayed into
/// `initialize` on `VideoInitialize`, and the geometry every
/// `VideoRender` descriptor is checked against — and its attached
/// `vshm` segment.
struct VideoEntry {
    instance: Box<dyn ErasedVideoPlugin>,
    lifecycle: Lifecycle,
    config: VideoProcessConfig,
    segment: vshm::Segment,
}

impl RunnerCore for VideoRunner {
    /// `Scan`/registry verbs are runner-level; every other command
    /// resolves the envelope `instance` to its entry — an
    /// unregistered handle is `Err(HostError::InvalidHandle)`,
    /// never a dead child. That `get_mut` fallthrough is also what
    /// turns cross-kind traffic into the defined rejections for
    /// free: the audio `CreateInstance` lands here (unregistered →
    /// `InvalidHandle`, registered → the entry catch-all's
    /// `Unsupported`), exactly as `CreateVideoInstance` does on an
    /// audio runner.
    fn dispatch(&mut self, instance: u32, command: WireCommand) -> DispatchOutcome {
        // A video child owns no GUI marshal seam — every command
        // answers inline, so `DeferredGui` is unreachable here.
        DispatchOutcome::Answer(match command {
            WireCommand::Scan => self.scan(),
            WireCommand::CreateVideoInstance {
                plugin_id,
                shm_key,
                config,
            } => self.create_video_instance(instance, &plugin_id, &shm_key, &config),
            WireCommand::DestroyInstance => self.destroy_instance(instance),
            instance_command => match self.instances.get_mut(&instance) {
                Some(entry) => entry.dispatch(instance_command),
                None => Err(HostError::InvalidHandle),
            },
        })
    }

    fn block_in(&mut self, _instance: u32, _seq: u64) -> Option<Message> {
        // A video child owns no doorbell data plane: an inbound
        // `BlockIn` is direction-legal but unattributable foreign
        // traffic — dropped silently, never a protocol violation.
        None
    }

    fn normalize_all(&mut self) {
        for entry in self.instances.values_mut() {
            entry.normalize();
        }
    }
}

impl VideoRunner {
    /// `Scan`: enumerate every video factory's descriptor →
    /// `Reply::Scanned`. `factory.descriptor()` is plugin code —
    /// guarded exactly like `create()`/the hooks: a panic is
    /// `Err(HostError::PluginFailed)` and the child survives.
    fn scan(&mut self) -> Result<WireReply, HostError> {
        catch_unwind(AssertUnwindSafe(|| {
            self.factories
                .iter()
                .map(|factory| wire::Descriptor::from(factory.descriptor()))
                .collect()
        }))
        .map(WireReply::Scanned)
        .map_err(|_| HostError::PluginFailed)
    }

    /// `CreateVideoInstance`: the audio create's step order —
    /// plugin id, capacity, handle freshness, segment attach (the
    /// vshm two-layer validation inside [`vshm::Segment::attach`]),
    /// then `create()`. Every failure is a defined `Err` that
    /// leaves the registry untouched and keeps the child alive.
    fn create_video_instance(
        &mut self,
        instance: u32,
        plugin_id: &str,
        shm_key: &str,
        config: &VideoProcessConfig,
    ) -> Result<WireReply, HostError> {
        // `factory.descriptor()` is plugin code — same guard class as
        // `create()` and the hooks.
        let index = catch_unwind(AssertUnwindSafe(|| {
            self.factories
                .iter()
                .position(|factory| factory.descriptor().id == plugin_id)
        }))
        .map_err(|_| HostError::PluginFailed)?
        .ok_or(HostError::UnknownPluginId)?;
        // Capacity precedes the duplicate check: a full registry
        // already holds every legal handle value, so checking the
        // handle first would make `InstanceLimit` unreachable.
        if self.instances.len() >= usize::try_from(wire::WIRE_MAX_INSTANCES).unwrap_or(usize::MAX) {
            return Err(HostError::InstanceLimit);
        }
        if self.instances.contains_key(&instance) {
            // Minting a live handle twice is a host-side contract
            // violation — defined `Err(Ipc)`, not a crash.
            return Err(HostError::Ipc);
        }
        let segment = vshm::Segment::attach(shm_key, config).map_err(|_| HostError::Ipc)?;
        let plugin = catch_unwind(AssertUnwindSafe(|| self.factories[index].create()))
            .map_err(|_| HostError::PluginFailed)?;
        self.instances.insert(
            instance,
            VideoEntry {
                instance: plugin,
                lifecycle: Lifecycle::new(),
                config: *config,
                segment,
            },
        );
        Ok(WireReply::Ok)
    }

    /// `DestroyInstance`: normalize the entry's lifecycle, detach
    /// its segment (drop) and remove the handle → `Reply::Ok`. An
    /// unregistered handle is `Err(InvalidHandle)`.
    fn destroy_instance(&mut self, instance: u32) -> Result<WireReply, HostError> {
        let Some(mut entry) = self.instances.remove(&instance) else {
            return Err(HostError::InvalidHandle);
        };
        entry.normalize();
        Ok(WireReply::Ok)
    }
}

impl VideoEntry {
    /// Dispatches one instance-scoped video `wire::Command`,
    /// mirroring the audio entry's lifecycle semantics. Plugin hooks
    /// run under the shared panic guard: a panic becomes
    /// `Err(HostError::PluginFailed)` and never kills the child.
    /// Audio verbs on a video entry hit the catch-all — the
    /// cross-kind defined rejection.
    fn dispatch(&mut self, command: WireCommand) -> Result<WireReply, HostError> {
        match command {
            WireCommand::VideoInitialize => self.initialize(),
            WireCommand::VideoActivate => self.activate(),
            WireCommand::VideoStartProcessing => self.start_processing(),
            WireCommand::VideoRender { at, input } => self.render(at, &input),
            WireCommand::VideoStopProcessing => self.stop_processing(),
            WireCommand::VideoDeactivate => self.deactivate(),
            WireCommand::VideoGetParams => self.get_params(),
            WireCommand::VideoGetParamInfo { id } => self.get_param_info(ParamId(id)),
            WireCommand::VideoGetParamValue { id } => self.get_param_value(ParamId(id)),
            WireCommand::VideoSetParamValue { id, value } => {
                self.set_param_value(ParamId(id), value)
            }
            // `#[non_exhaustive]` — the audio verbs are the
            // cross-kind defined rejection on a video entry, as is
            // any verb a later WIRE_VERSION adds.
            _ => Err(HostError::Unsupported),
        }
    }

    /// `Created → Initialized`: validate first (`InitFailed` is only
    /// legal from `Created`), replay the stashed `CreateVideoInstance`
    /// config into the `initialize` hook, then commit.
    fn initialize(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .state()
            .transition(LifecycleEvent::Initialize)
            .map_err(HostError::Lifecycle)?;
        let config = self.config;
        match guarded(&mut *self.instance, |plugin| plugin.initialize(&config)) {
            Ok(Ok(())) => {
                self.lifecycle
                    .transition(LifecycleEvent::Initialize)
                    .map_err(HostError::Lifecycle)?;
                Ok(WireReply::Ok)
            }
            Ok(Err(error)) | Err(error) => {
                let _ = self.lifecycle.transition(LifecycleEvent::InitFailed);
                Err(error)
            }
        }
    }

    /// `Initialized → Activated`: validate, run the hook, then
    /// commit — `ActivateFailed` reports a hook failure, as in the
    /// audio entry.
    fn activate(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .state()
            .transition(LifecycleEvent::Activate)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedVideoPlugin::activate) {
            Ok(Ok(())) => {
                self.lifecycle
                    .transition(LifecycleEvent::Activate)
                    .map_err(HostError::Lifecycle)?;
                Ok(WireReply::Ok)
            }
            Ok(Err(error)) | Err(error) => {
                let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                Err(error)
            }
        }
    }

    /// `Activated → Processing`: commit first; a hook failure rolls
    /// back to `Activated`.
    fn start_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StartProcessing)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedVideoPlugin::start_processing) {
            Ok(Ok(())) => Ok(WireReply::Ok),
            Ok(Err(error)) | Err(error) => {
                let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
                Err(error)
            }
        }
    }

    /// `Processing → Activated`: commit first — a hook failure is
    /// advisory (the lifecycle has already left `Processing`).
    fn stop_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StopProcessing)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedVideoPlugin::stop_processing) {
            Ok(Ok(())) => Ok(WireReply::Ok),
            Ok(Err(error)) | Err(error) => Err(error),
        }
    }

    /// `Activated → Initialized`: commit first — the same
    /// commit-then-advisory shape as `stop_processing`: the mirror
    /// stays `Initialized` even when the video `deactivate` hook
    /// reports a failure; the hook's `Err` is the reply payload.
    fn deactivate(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::Deactivate)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.instance, ErasedVideoPlugin::deactivate) {
            Ok(Ok(())) => Ok(WireReply::Ok),
            Ok(Err(error)) | Err(error) => Err(error),
        }
    }

    /// `VideoRender{at, input}`: `Processing` gate first, then the
    /// descriptor's post-decode semantic check, the `in`-region
    /// frame rebuild, the metadata-seeded output frame and the hook
    /// — success publishes the `out` region and answers `Rendered`
    /// with the runner-derived canonical descriptor; a hook failure
    /// or panic commits nothing to `out`.
    fn render(
        &mut self,
        at: MediaTime,
        desc: &wire::VideoFrameDesc,
    ) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::Process)
            .map_err(HostError::Lifecycle)?;
        check_input_desc(desc, &self.config, self.segment.in_bytes())?;
        let input_frame = self.input_frame(desc)?;
        // Output seeded with the input descriptor's metadata — a
        // plugin that never touches frame metadata (the OFX
        // pass-through default) still echoes pts/duration/color.
        let mut output_frame = VideoFrame::new_owned(
            self.config.format(),
            self.config.width(),
            self.config.height(),
            desc.pts,
        )
        .map_err(|_| HostError::Ipc)?;
        output_frame.set_duration(desc.duration);
        output_frame.set_color(desc.color);
        guarded(&mut *self.instance, |plugin| {
            plugin.render(&input_frame, &mut output_frame, at)
        })??;
        self.write_output(&output_frame)?;
        Ok(WireReply::Rendered {
            output: output_desc(&output_frame),
        })
    }

    /// Rebuilds the `VideoFrame` `desc` describes out of the `in`
    /// region — a fresh owned frame (`new_owned`, tightly packed)
    /// filled plane-by-plane. `check_input_desc` already pinned
    /// canonical placement and region fit, so every slice bound and
    /// the `data_mut`/`source` length agreement hold.
    fn input_frame(&self, desc: &wire::VideoFrameDesc) -> Result<VideoFrame, HostError> {
        let mut frame = VideoFrame::new_owned(desc.format, desc.width, desc.height, desc.pts)
            .map_err(|_| HostError::Ipc)?;
        frame.set_duration(desc.duration);
        frame.set_color(desc.color);
        // The doorbell-free equivalent of the audio `BlockIn` acquire
        // edge: the host's release side is its pipe write, so a real
        // fence plus the pipe read orders the frame bytes we are
        // about to read.
        fence(Ordering::Acquire);
        let region = self.segment.in_region();
        for (index, declared) in desc.planes.iter().enumerate() {
            let start = declared.offset as usize;
            let end = start + declared.len as usize;
            let source = &region[start..end];
            let mut plane = frame.plane_mut(index).ok_or(HostError::Ipc)?;
            let target = plane.data_mut();
            if target.len() != source.len() {
                return Err(HostError::Ipc);
            }
            target.copy_from_slice(source);
        }
        Ok(frame)
    }

    /// Writes `frame` into the `out` region at canonical placement —
    /// the mirror of [`Self::input_frame`]. The segment pinned
    /// `out_bytes == frame_bytes(config)` at attach and `frame` is
    /// config-shaped, so every plane lands inside the region; the
    /// trailing release fence publishes the bytes before the
    /// `Rendered` reply can reach the pipe.
    fn write_output(&mut self, frame: &VideoFrame) -> Result<(), HostError> {
        let region = self.segment.out_region_mut();
        for index in 0..frame.plane_count() {
            let layout =
                wire::vshm::plane_layout(frame.format(), frame.width(), frame.height(), index)
                    .ok_or(HostError::Ipc)?;
            let start = usize::try_from(layout.offset).map_err(|_| HostError::Ipc)?;
            let end = usize::try_from(layout.offset + layout.len).map_err(|_| HostError::Ipc)?;
            let source = frame.plane(index).ok_or(HostError::Ipc)?.data();
            let target = region.get_mut(start..end).ok_or(HostError::Ipc)?;
            if target.len() != source.len() {
                return Err(HostError::Ipc);
            }
            target.copy_from_slice(source);
        }
        // Publish the out region before the `Rendered` reply — the
        // same real-fence Release edge as the audio doorbell.
        fence(Ordering::Release);
        Ok(())
    }

    /// `VideoGetParams`: the plugin's id list — encode obligation
    /// (c) already bounds it inside the erased surface →
    /// `Reply::Params`.
    fn get_params(&mut self) -> Result<WireReply, HostError> {
        let ids = guarded(&mut *self.instance, |plugin| {
            plugin
                .parameters()
                .map(|ids| ids.iter().map(|id| id.0).collect::<Vec<u32>>())
        })??;
        Ok(WireReply::Params { ids })
    }

    /// `VideoGetParamInfo`: the `parameters()` membership check
    /// first — an unknown id is the plugin-declared
    /// `ParamInfo{info: None}` without ever invoking `parameter()` —
    /// then the `Option` contract passes through verbatim.
    fn get_param_info(&mut self, id: ParamId) -> Result<WireReply, HostError> {
        if !self.has_param(id)? {
            return Ok(WireReply::ParamInfo { info: None });
        }
        let info = guarded(&mut *self.instance, |plugin| plugin.parameter(id))??;
        Ok(WireReply::ParamInfo { info })
    }

    /// `VideoGetParamValue`: unknown id → `Err(InvalidValue)` (the
    /// value-domain defined rejection — not folded into
    /// `PluginFailed`), then `parameter_value` under the guard →
    /// `Reply::ParamValue`.
    fn get_param_value(&mut self, id: ParamId) -> Result<WireReply, HostError> {
        if !self.has_param(id)? {
            return Err(HostError::InvalidValue);
        }
        let value = guarded(&mut *self.instance, |plugin| plugin.parameter_value(id))??;
        Ok(WireReply::ParamValue { value })
    }

    /// `VideoSetParamValue`: unknown id → `Err(InvalidValue)`, then
    /// `set_parameter` under the guard → `Reply::Ok`. The wire
    /// decode already rejected a non-finite `Double`, so no
    /// finiteness re-check lives here.
    fn set_param_value(
        &mut self,
        id: ParamId,
        value: PlainParamValue,
    ) -> Result<WireReply, HostError> {
        if !self.has_param(id)? {
            return Err(HostError::InvalidValue);
        }
        guarded(&mut *self.instance, |plugin| {
            plugin.set_parameter(id, value)
        })??;
        Ok(WireReply::Ok)
    }

    /// The `id ∈ parameters()` membership check every parameter verb
    /// shares — plugin code, so under the same panic guard; the
    /// erased surface's obligation (c) `Err(PluginFailed)`
    /// propagates.
    fn has_param(&mut self, id: ParamId) -> Result<bool, HostError> {
        guarded(&mut *self.instance, |plugin| {
            plugin.parameters().map(|ids| ids.contains(&id))
        })?
    }

    /// Best-effort lifecycle normalization before exit (`Shutdown` /
    /// stdin EOF / fatal error) — the audio entry's
    /// `Processing → Activated → Initialized → Destroyed` walk,
    /// firing the video `stop_processing`/`deactivate`/`destroy`
    /// hooks as it goes. Hook errors and panics are ignored —
    /// teardown never fails.
    fn normalize(&mut self) {
        if self.lifecycle.state() == LifecycleState::Processing {
            let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
            let _ = guarded(&mut *self.instance, ErasedVideoPlugin::stop_processing);
        }
        if self.lifecycle.state() == LifecycleState::Activated {
            let _ = self.lifecycle.transition(LifecycleEvent::Deactivate);
            let _ = guarded(&mut *self.instance, ErasedVideoPlugin::deactivate);
        }
        if matches!(
            self.lifecycle.state(),
            LifecycleState::Created | LifecycleState::Initialized | LifecycleState::Failed
        ) {
            let _ = self.lifecycle.transition(LifecycleEvent::Destroy);
            let _ = guarded(&mut *self.instance, ErasedVideoPlugin::destroy);
        }
    }
}

/// `VideoRender.input`'s post-decode semantic check — the checks the
/// codec bounds layer cannot express: every declared plane must sit
/// in canonical placement (`stride == row_bytes`, `offset(p) ==
/// Σlen(0..p)`, `len` the canonical plane size) inside the `in`
/// region, and the descriptor's dims/format must equal the instance
/// config's. A non-canonical or overflowing descriptor is
/// `Err(HostError::Ipc)` — a host contract violation in the same
/// class as a duplicate handle — while a config dims/format mismatch
/// is `Err(HostError::Prepare(PrepareError::UnsupportedConfig))`,
/// the audio `Activate` bound rejection's mapping. Both are `Err`
/// replies that leave the child alive.
fn check_input_desc(
    desc: &wire::VideoFrameDesc,
    config: &VideoProcessConfig,
    region_bytes: usize,
) -> Result<(), HostError> {
    for (index, declared) in desc.planes.iter().enumerate() {
        let layout = wire::vshm::plane_layout(desc.format, desc.width, desc.height, index)
            .ok_or(HostError::Ipc)?;
        if u64::from(declared.stride) != layout.stride
            || u64::from(declared.offset) != layout.offset
            || u64::from(declared.len) != layout.len
            || u64::from(declared.offset) + u64::from(declared.len) > region_bytes as u64
        {
            return Err(HostError::Ipc);
        }
    }
    if desc.format != config.format()
        || desc.width != config.width()
        || desc.height != config.height()
    {
        return Err(HostError::Prepare(PrepareError::UnsupportedConfig));
    }
    Ok(())
}

/// The canonical descriptor of the frame just written to the `out`
/// region — runner-derived metadata, never the plugin's own report:
/// the frame's dims/format, canonical plane placement, and its final
/// pts/duration/color (input-seeded, possibly hook-adjusted).
fn output_desc(frame: &VideoFrame) -> wire::VideoFrameDesc {
    let planes = (0..frame.plane_count())
        .map(|index| {
            let layout =
                wire::vshm::plane_layout(frame.format(), frame.width(), frame.height(), index)
                    .expect("canonical layout exists for every frame plane");
            wire::VideoFramePlane {
                offset: u32::try_from(layout.offset).expect("canonical offset fits u32"),
                len: u32::try_from(layout.len).expect("canonical len fits u32"),
                stride: u32::try_from(layout.stride).expect("canonical stride fits u32"),
            }
        })
        .collect();
    wire::VideoFrameDesc {
        format: frame.format(),
        width: frame.width(),
        height: frame.height(),
        planes,
        pts: frame.pts(),
        duration: frame.duration(),
        color: frame.color(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_core::{FrameRate, MediaDuration, TimeBase};
    use ruviform_video_core::{ColorInfo, ColorPrimaries, PixelFormat, TransferCharacteristics};

    /// A small RGBA8 config — 64×64 × 4 B = 16 KiB per frame.
    fn config() -> VideoProcessConfig {
        VideoProcessConfig::new(PixelFormat::Rgba8, 64, 64, FrameRate::new(30, 1).unwrap())
            .expect("valid config")
    }

    /// The canonical descriptor a conforming host sends — same
    /// construction the `Rendered` answer derives.
    fn canonical_desc(config: &VideoProcessConfig) -> wire::VideoFrameDesc {
        let planes = (0..config.format().plane_count())
            .map(|index| {
                let layout = wire::vshm::plane_layout(
                    config.format(),
                    config.width(),
                    config.height(),
                    index,
                )
                .expect("canonical layout exists");
                wire::VideoFramePlane {
                    offset: u32::try_from(layout.offset).expect("offset fits u32"),
                    len: u32::try_from(layout.len).expect("len fits u32"),
                    stride: u32::try_from(layout.stride).expect("stride fits u32"),
                }
            })
            .collect();
        wire::VideoFrameDesc {
            format: config.format(),
            width: config.width(),
            height: config.height(),
            planes,
            pts: MediaTime::new(90_000, TimeBase::COMMON_90K),
            duration: Some(MediaDuration::new(3_000, TimeBase::COMMON_90K)),
            color: ColorInfo::default(),
        }
    }

    #[test]
    fn check_input_desc_accepts_the_canonical_descriptor() {
        let config = config();
        let desc = canonical_desc(&config);
        let region =
            usize::try_from(wire::vshm::frame_bytes(&config)).expect("frame bytes fit usize");
        assert_eq!(check_input_desc(&desc, &config, region), Ok(()));
    }

    #[test]
    fn check_input_desc_rejects_non_canonical_placement_as_ipc() {
        let config = config();
        let region =
            usize::try_from(wire::vshm::frame_bytes(&config)).expect("frame bytes fit usize");
        for declared in [
            // stride ≠ row_bytes (padding is non-canonical).
            wire::VideoFramePlane {
                offset: 0,
                len: 16_384,
                stride: 300,
            },
            // offset ≠ Σlen(0..p) — plane 0 must start the region.
            wire::VideoFramePlane {
                offset: 4,
                len: 16_384,
                stride: 256,
            },
            // len ≠ the canonical plane size.
            wire::VideoFramePlane {
                offset: 0,
                len: 100,
                stride: 256,
            },
        ] {
            let mut desc = canonical_desc(&config);
            desc.planes[0] = declared;
            assert_eq!(
                check_input_desc(&desc, &config, region),
                Err(HostError::Ipc),
                "{declared:?} must be the Ipc rejection"
            );
        }
    }

    #[test]
    fn check_input_desc_rejects_region_overflow_as_ipc() {
        let config = config();
        let region =
            usize::try_from(wire::vshm::frame_bytes(&config)).expect("frame bytes fit usize");
        // Canonical-looking stride/offset but `offset + len` past the
        // region end — a `len` that overflows the mapped capacity.
        let mut desc = canonical_desc(&config);
        desc.planes[0].offset = u32::try_from(region).expect("region fits u32") - 4;
        desc.planes[0].len = 16_384;
        assert_eq!(
            check_input_desc(&desc, &config, region),
            Err(HostError::Ipc)
        );
    }

    #[test]
    fn check_input_desc_rejects_config_mismatch_as_unsupported_config() {
        let config = config();
        let region =
            usize::try_from(wire::vshm::frame_bytes(&config)).expect("frame bytes fit usize");
        // A canonical *under its own dims* descriptor whose dims do
        // not match the instance config — each small enough to still
        // fit the 16 KiB region, so the config check is what fires.
        for (width, height, format) in
            [(32, 64, PixelFormat::Rgba8), (64, 64, PixelFormat::Yuv420p)]
        {
            let mut desc = canonical_desc(&config);
            desc.width = width;
            desc.height = height;
            desc.format = format;
            desc.planes = (0..format.plane_count())
                .map(|index| {
                    let layout = wire::vshm::plane_layout(format, width, height, index)
                        .expect("canonical layout exists");
                    wire::VideoFramePlane {
                        offset: u32::try_from(layout.offset).expect("offset fits u32"),
                        len: u32::try_from(layout.len).expect("len fits u32"),
                        stride: u32::try_from(layout.stride).expect("stride fits u32"),
                    }
                })
                .collect();
            assert_eq!(
                check_input_desc(&desc, &config, region),
                Err(HostError::Prepare(PrepareError::UnsupportedConfig)),
                "{width}×{height} {format:?} must be the config-mismatch rejection"
            );
        }
    }

    #[test]
    fn output_desc_reports_canonical_placement_and_frame_metadata() {
        let config = config();
        let mut frame = VideoFrame::new_owned(
            config.format(),
            config.width(),
            config.height(),
            MediaTime::ZERO,
        )
        .expect("frame");
        let color = ColorInfo {
            primaries: ColorPrimaries::Bt709,
            transfer: TransferCharacteristics::Bt709,
            ..ColorInfo::default()
        };
        frame.set_pts(MediaTime::new(45_000, TimeBase::COMMON_90K));
        frame.set_duration(Some(MediaDuration::new(3_000, TimeBase::COMMON_90K)));
        frame.set_color(color);
        let desc = output_desc(&frame);
        assert_eq!(desc.format, config.format());
        assert_eq!(desc.width, config.width());
        assert_eq!(desc.height, config.height());
        assert_eq!(desc.planes.len(), config.format().plane_count());
        let layout = wire::vshm::plane_layout(config.format(), config.width(), config.height(), 0)
            .expect("canonical layout");
        assert_eq!(
            u64::from(desc.planes[0].offset),
            layout.offset,
            "canonical placement"
        );
        assert_eq!(u64::from(desc.planes[0].len), layout.len);
        assert_eq!(u64::from(desc.planes[0].stride), layout.stride);
        assert_eq!(desc.pts, MediaTime::new(45_000, TimeBase::COMMON_90K));
        assert_eq!(
            desc.duration,
            Some(MediaDuration::new(3_000, TimeBase::COMMON_90K))
        );
        assert_eq!(desc.color, color);
    }

    /// The `Hello.capabilities` seam: the audio runner advertises the
    /// wire-v11 state-capture, wire-v12 provenance, and wire-v13
    /// parameter-snapshot mechanism bits on every OS, plus the
    /// GUI-floating mechanism bit exactly where that mechanism exists —
    /// Windows. `run_video` always passes `0`; its dispatch owns none of
    /// those mechanisms.
    #[test]
    fn audio_hello_capabilities_advertise_audio_mechanisms() {
        #[cfg(windows)]
        assert_eq!(
            AUDIO_HELLO_CAPABILITIES,
            wire::WIRE_CAPABILITY_GUI_FLOATING
                | wire::WIRE_CAPABILITY_STATE_CAPTURE
                | wire::WIRE_CAPABILITY_PROVENANCE
                | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
        );
        #[cfg(not(windows))]
        assert_eq!(
            AUDIO_HELLO_CAPABILITIES,
            wire::WIRE_CAPABILITY_STATE_CAPTURE
                | wire::WIRE_CAPABILITY_PROVENANCE
                | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
        );
    }
}
