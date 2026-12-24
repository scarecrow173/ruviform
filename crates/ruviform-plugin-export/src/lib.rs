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
//! Contract source: `f0fccbd03243:docs/designs/plugin-l1-out-of-process.md` (Issue
//! #76 design), `f0fccbd03243:docs/specs/plugin-l1-out-of-process.md`,
//! `f0fccbd03243:docs/designs/issue-117-bundle-child-process.md` (wire v2),
//! `f0fccbd03243:docs/designs/issue-118-video-l1.md` (wire v3 video),
//! `f0fccbd03243:docs/designs/issue-872-l1-oos-plugin-editor-host.md` (wire v6
//! GUI floating — slice 2, Issue #883).

use ruviform_plugin_core::{ControlService, ServiceToken};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{Ordering, fence};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_media_core::MediaTime;
#[cfg(windows)]
use ruviform_plugin_core::GuiHandle;
use ruviform_plugin_core::wire::{self, Command as WireCommand, Message, Reply as WireReply};
use ruviform_plugin_core::{
    AdapterIdentity, AdapterLoadProvenance, BufferView, BufferViewMut, DirtyNotice,
    ErasedAudioPlugin, ErasedControlPlugin, ErasedVideoPlugin, Event, EventList, HostError,
    HostInput, HostOutput, L1ArtifactLaunch, Lifecycle, LifecycleEvent, LifecycleState,
    OwnedPluginDescriptor, ParamId, ParamInfoOwned, ParamNotice, ParameterGenerationTracker,
    ParameterInvalidationReason, ParameterScanResult, PlainParamValue, PluginFactory,
    PluginProvenance, PrepareError, ProcessConfig, ProcessContext, ProcessResult, ProvenanceField,
    RescanAspects, StateCaptureAgreementCapability, StateCaptureContext, StateCaptureIssuer,
    StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance, StateCaptureResponse,
    StateCaptureToken, VideoPluginFactory, VideoProcessConfig, stable_state_capture_boundary,
};
use ruviform_video_core::VideoFrame;

#[cfg(target_os = "linux")]
mod control_owner;
#[cfg(windows)]
#[expect(unsafe_code)]
mod gui;
mod shm;
mod vshm;

mod scan_only;

const USAGE: &str = "usage: <runner>";
const EXIT_USAGE: u8 = 2;

/// The `Hello.capabilities` the audio runner advertises. Wire v11's
/// [`wire::WIRE_CAPABILITY_STATE_CAPTURE`] bit and wire v12's
/// [`wire::WIRE_CAPABILITY_PROVENANCE`] bit are present on every OS
/// because the runner implements those verb transports and child-side
/// mechanisms; neither is a claim that any individual plugin, instance,
/// or provenance dimension is supported. [`wire::WIRE_CAPABILITY_GUI_FLOATING`]
/// and [`wire::WIRE_CAPABILITY_GUI_DOCKED`] join them only where the
/// child-side UI-thread mechanisms exist (Windows, this slice). The
/// docked bit is a mechanism advertisement, not a claim that every
/// plugin editor accepts an embedded parent; the plugin's own open hook
/// remains the per-instance verdict. The video runner always passes `0`:
/// its dispatch owns none of the GUI, audio state-capture, or audio
/// provenance legs.
#[cfg(windows)]
const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_GUI_FLOATING
    | wire::WIRE_CAPABILITY_GUI_DOCKED
    | wire::WIRE_CAPABILITY_STATE_CAPTURE
    | wire::WIRE_CAPABILITY_PROVENANCE
    | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
    | wire::WIRE_CAPABILITY_DECLARED_TAIL;
/// The non-Windows counterpart — see the Windows arm above.
#[cfg(not(windows))]
const AUDIO_HELLO_CAPABILITIES: u32 = wire::WIRE_CAPABILITY_STATE_CAPTURE
    | wire::WIRE_CAPABILITY_PROVENANCE
    | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
    | wire::WIRE_CAPABILITY_DECLARED_TAIL;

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
/// rejects every argv entry, the normal instance-capable path accepts exactly the canonical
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
pub fn run_artifact<E>(
    adapter_identity: &AdapterIdentity,
    load: impl FnOnce(&Path) -> Result<Vec<Box<dyn PluginFactory>>, E>,
) -> ExitCode
where
    E: std::fmt::Display,
{
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if ruviform_plugin_core::scan_artifact::requests_scan_only(&args) {
        return scan_only::run(adapter_identity, load, args);
    }
    let launch = match L1ArtifactLaunch::parse_runner_args(args) {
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
        eprintln!("ruviform-plugin-export: {}", reason.detail);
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

struct ArtifactFactoryError {
    code: ruviform_plugin_core::scan_artifact::ScanExit,
    detail: String,
}

fn validate_artifact_factories(
    factories: &[Box<dyn PluginFactory>],
    launch: &L1ArtifactLaunch,
) -> Result<(), ArtifactFactoryError> {
    use ruviform_plugin_core::scan_artifact::ScanExit;

    if factories.is_empty() {
        return Err(ArtifactFactoryError {
            code: ScanExit::Unsupported,
            detail: format!(
                "unsupported artifact {}: adapter scanned no plugins",
                launch.artifact_path().display()
            ),
        });
    }
    for factory in factories {
        let Some(load) = factory.adapter_load_provenance() else {
            return Err(ArtifactFactoryError {
                code: ScanExit::ArtifactMismatch,
                detail: format!(
                    "artifact identity unavailable: adapter reported no load provenance for {}",
                    factory.descriptor().id
                ),
            });
        };
        if load.abi != launch.adapter_identity().as_str() {
            return Err(ArtifactFactoryError {
                code: ScanExit::AdapterMismatch,
                detail: format!(
                    "adapter identity mismatch: launch expects {}, loaded factory reports {}",
                    launch.adapter_identity(),
                    load.abi
                ),
            });
        }
        let artifact_matches = matches!(
            &load.artifact,
            Some(ruviform_plugin_core::PluginArtifactIdentity::BinarySha256(digest))
                if digest == launch.artifact_sha256().as_str()
        );
        if !artifact_matches {
            return Err(ArtifactFactoryError {
                code: ScanExit::ArtifactMismatch,
                detail: format!(
                    "artifact identity mismatch for {}: launch digest {} was not observed",
                    factory.descriptor().id,
                    launch.artifact_sha256()
                ),
            });
        }
    }
    Ok(())
}

fn run_audio(
    factories: Vec<Box<dyn PluginFactory>>,
    output: &mut impl Write,
    encode_buf: &mut Vec<u8>,
) -> ExitCode {
    let mut runner = Runner::new(factories);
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
/// frame pushed by the reader thread, or a deferred control marshal's
/// reply posted back by the UI thread. The command loop is the single
/// consumer and the single stdout writer, so wire ordering and reply
/// attribution stay exactly the single-threaded contract they were.
pub(crate) enum LoopMsg {
    /// A decoded parent→child frame, delivered in arrival order.
    Frame(Message),
    /// A deferred control marshal completed on the UI thread —
    /// carries the marshal's correlation id and the control face's
    /// raw outcome. The command loop performs the per-op bookkeeping
    /// (lifecycle mirror, parameter tracker, capture issuer, notice
    /// backlogs, the audio half of `Activate`/`Deactivate`), then
    /// writes the matching `Reply`.
    #[cfg_attr(
        not(any(windows, target_os = "linux")),
        expect(
            dead_code,
            reason = "Only deferred owners post replies; the command loop is shared."
        )
    )]
    ControlReply {
        /// The id the marshal minted for this op.
        reply_id: u64,
        /// The op's outcome on the control face.
        result: Result<ControlResult, HostError>,
    },
    /// The GUI/UI thread's pump exited without a `Shutdown` request —
    /// `GetMessageW` returned `WM_QUIT` or an error — or died by panic.
    /// Every control/editor command marshals through that thread, so
    /// the child can no longer serve its control plane: fail-closed,
    /// the serve loop normalizes and exits rather than keep serving
    /// audio while silently leaking a control face per create/destroy
    /// cycle (rf#1316 rounds 6–7).
    #[cfg(any(windows, target_os = "linux"))]
    UiDied,
    /// A `RetireControl` teardown observably completed on the UI
    /// thread — `deactivate_control`/`close_gui`/the face's `Drop`
    /// all ran. The command loop holds a deferred `DestroyInstance`'s
    /// `Reply` until this lands, so the reply is only emitted once the
    /// UI half of teardown finished — a wedged retire keeps the
    /// destroy command outstanding for the parent's `command_timeout`
    /// → kill convergence instead of answering `Ok` into a
    /// permanently blocked control plane (rf#1316 round 7).
    #[cfg(any(windows, target_os = "linux"))]
    RetireDone {
        /// The caller's unique token for *this* retire — pins the ack
        /// to exactly the `RetireControl` that ran, so a stale ack
        /// for an earlier retire of a reused instance id can never
        /// release the wrong destroy replies.
        retire_id: u64,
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

/// What [`RunnerCore::dispatch`] resolved a `Command` to. Control-plane
/// verbs marshal asynchronously (rf#1316, and the rf#1316 two-domain
/// split): the command loop must keep serving `BlockIn` doorbells
/// while a control/editor hook is in flight — including one wedged
/// forever — so a marshaled verb reports
/// [`DispatchOutcome::DeferredControl`] and its `Reply` is produced
/// later when the UI thread posts the matching [`LoopMsg::ControlReply`].
enum DispatchOutcome {
    /// Answer now — the loop writes `Reply { seq, instance, result }`
    /// for the command's `seq`.
    Answer(Result<WireReply, HostError>),
    /// A deferred outcome is in flight; no `Reply` is written this
    /// iteration. Two shapes share it: a control marshal the runner
    /// recorded under a `reply_id` whose `Reply` arrives via
    /// `control_reply`, and an accepted-but-held command (queued behind
    /// the instance's in-flight transaction, or a `DestroyInstance`
    /// whose teardown reply is deferred) whose `Reply` is produced
    /// later by the bookkeeping that releases it.
    DeferredControl,
}

/// An instance-scoped command accepted while its instance already had
/// a marshal in flight — queued verbatim (unvalidated, un-dispatched)
/// so it can be re-dispatched at its serialized position once the
/// prior op's `finish_control` bookkeeping completes (rf#1316 round 7
/// per-instance transaction serialization). Holding the raw
/// [`WireCommand`] — not a prepared request — is what lets lifecycle
/// validation and bookkeeping reads run against the post-transaction
/// state rather than the stale pre-transaction one.
struct HeldCommand {
    /// The command envelope `seq` the eventual `Reply` echoes.
    seq: u64,
    /// The wire command, re-dispatched verbatim on release.
    #[cfg_attr(
        not(any(windows, target_os = "linux")),
        expect(
            dead_code,
            reason = "Only deferred control owners release queued commands."
        )
    )]
    command: WireCommand,
}

/// Whether `command` dispatches against a live instance entry and is
/// therefore held behind that instance's in-flight transaction
/// (rf#1316 round 7). Every instance-scoped command serializes per
/// instance — the control ops and GUI verbs whose bookkeeping defers
/// to a `control_reply`, *and* the commands that answer inline but
/// whose result depends on lifecycle or control bookkeeping:
/// `StartProcessing`/`StopProcessing` commit the lifecycle mirror and
/// run audio hooks, `GetParameterSnapshot` reads the
/// `parameter_tracker` a `ReenumerateParameters` publishes,
/// `QueryProvenance`/`DrainOutputReports` read instance state a
/// concurrent transaction could invalidate. Holding the raw
/// [`WireCommand`] verbatim means each releases at its serialized
/// position and re-validates against the post-transaction state —
/// e.g. a `StartProcessing` pipelined behind `Deactivate` sees the
/// committed `Initialized` mirror and is refused `Lifecycle` instead
/// of committing `Processing` over a released processor.
///
/// The only exemptions are the child-scoped `Scan`, the
/// instance-creating `CreateInstance`, the self-quiescing
/// `DestroyInstance` (its own `destroy_pending` admission gate cuts
/// the line ahead of held work), and the RT `BlockIn` data plane — a
/// separate [`Message`], never a [`WireCommand`]. It stays
/// unsynchronized except for a target instance's state exchange. On
/// a platform without a separate owner, serialization is inline.
#[cfg(any(windows, target_os = "linux"))]
fn is_instance_entry_command(command: &WireCommand) -> bool {
    !matches!(
        command,
        WireCommand::Scan | WireCommand::CreateInstance { .. } | WireCommand::DestroyInstance
    )
}

/// What [`Runner::retire_control_face`] could establish about the
/// control face's UI-side teardown — the fact a `DestroyInstance`
/// reply is allowed to claim (rf#1316 round 8). Only [`Self::Complete`]
/// may ever produce `Reply::Ok`: an unacknowledged or undeliverable
/// retire means teardown observably did *not* finish, and the destroy
/// contract answers a defined error instead of a false `Ok`.
// Deferred owner platforms use the queued/undeliverable arms;
// inline platforms keep the enum whole for shared teardown.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy)]
enum RetireOutcome {
    /// UI-side teardown observably finished — no control face
    /// existed, or the retire ran inline on the command thread
    /// (non-Windows / no UI thread was ever spawned).
    Complete,
    /// The `RetireControl` queued on the UI thread and its
    /// `LoopMsg::RetireDone { retire_id }` acknowledgement is still
    /// owed — the destroy seqs park in `pending_retires` until it
    /// lands, or convert to the defined error on an exit path.
    Queued(u64),
    /// The retire could not be delivered: the send failed and the
    /// face was deliberately leaked rather than dropped on the wrong
    /// thread — UI-side teardown is unachievable because the UI
    /// thread is already dead (`UiDied` is inbound). Never `Ok`.
    Undeliverable,
}

/// The raw outcome a marshaled control op produced on the UI thread —
/// the material the command loop turns into a `WireReply` plus its
/// bookkeeping. Every variant carries the plugin-call verdict as a
/// `Result<_, HostError>` (a hook error or panic already mapped), so
/// the command side never re-derives success from a bare payload.
pub(crate) enum ControlResult {
    #[cfg(any(windows, target_os = "linux"))]
    Serviced(Option<ControlService>),
    /// A GUI verb, or an op whose wire reply is already final.
    #[cfg(windows)]
    Reply(Result<WireReply, HostError>),
    /// `Initialize` finished: the `init` verdict plus — only when it
    /// succeeded — the complete parameter scan (`Ok(rows)` is the
    /// full table including the static `params()` fallback, `Err` a
    /// failed scan). `scan` is `None` when `init` failed.
    Initialized {
        /// `init` verdict.
        init: Result<(), HostError>,
        service: Option<ServiceToken>,
        /// Post-init parameter scan — `None` when `init` failed.
        scan: Option<Result<Vec<ParamInfoOwned>, HostError>>,
    },
    /// `Activate` phase-1 (`prepare_control`) verdict.
    Prepared(Result<(), HostError>),
    /// `Deactivate` phase-2 (`deactivate_control`) verdict.
    Deactivated(Result<(), HostError>),
    /// `save_state` bytes — `SaveState` and `CaptureState::AdHoc`.
    StateBytes(Result<Vec<u8>, HostError>),
    /// `restore_state` verdict.
    Restored(Result<(), HostError>),
    /// Live adapter observation; marshaled to the control owner.
    Tail(Result<ruviform_plugin_core::DeclaredTail, HostError>),
    /// `enumerate_parameters` rows.
    Enumerated(Result<Vec<ParamInfoOwned>, HostError>),
    /// `drain_dirty_notices` since-last-drain batch.
    DirtyDrained(Result<Vec<DirtyNotice>, HostError>),
    /// `drain_param_notices` since-last-drain batch.
    ParamDrained(Result<Vec<ParamNotice>, HostError>),
    /// `begin_state_capture` ack.
    CaptureBegan(Result<(), HostError>),
    /// `capture_state_with_agreement` response — the echoed token is
    /// validated command-side against the consumed host token.
    CaptureAgreed(Result<StateCaptureResponse, HostError>),
}

/// A control op the command loop dispatched but has not yet answered —
/// everything `control_reply` needs to finish the bookkeeping once the
/// UI thread's [`ControlResult`] lands.
struct PendingControl {
    instance: u32,
    // None is an internal owner callback, not a wire request.
    command: Option<(u64, PendingOp)>,
}

/// The per-op completion bookkeeping `control_reply` applies. The
/// variants mirror the commands that marshal; the payloads are the
/// runner-minted or command-decoded values the completion needs that
/// the wire reply alone cannot carry. Every payload is `Copy`, so the
/// op itself is.
#[derive(Copy, Clone)]
enum PendingOp {
    /// A GUI verb — `closing` records `CloseGui` so the surface folds
    /// exactly as the synchronous path did.
    #[cfg(windows)]
    Gui {
        /// `true` when the marshaled verb was `CloseGui`.
        closing: bool,
    },
    /// `Initialize` — lifecycle commit + parameter scan application.
    Initialize,
    /// `Activate` — phase-2 `prepare_audio` runs command-side on the
    /// `Prepared` verdict, then the lifecycle commits.
    Activate {
        /// The `Activate` config, replayed into `prepare_audio`.
        config: ProcessConfig,
    },
    /// `Deactivate` — phase-1 `deactivate_audio` already ran
    /// command-side before the marshal; only the lifecycle commit
    /// remains.
    Deactivate,
    /// `SaveState`.
    SaveState,
    /// `RestoreState`.
    RestoreState,
    /// `BeginStateCapture` — `context` is the runner-minted token the
    /// completion echoes in `StateCaptureAgreement`.
    BeginStateCapture {
        /// The minted capture context.
        context: StateCaptureContext,
    },
    /// `CaptureState::AdHoc` — byte capture, `AdHoc` provenance.
    /// `boundary` is the lifecycle state read at dispatch — the
    /// provenance boundary the synchronous path captured inline.
    CaptureAdHoc {
        /// The lifecycle boundary at dispatch time.
        boundary: LifecycleState,
    },
    /// `CaptureState::Agreed` — `token` is the host token the plugin
    /// response must echo; the minted `context` already rode the
    /// `ControlRequest` to the face, so only the bookkeeping values
    /// live here. `boundary` is the lifecycle state read at dispatch
    /// for the verified-agreement provenance.
    CaptureAgreed {
        /// The host token the plugin response must echo.
        token: StateCaptureToken,
        /// The lifecycle boundary at dispatch time.
        boundary: LifecycleState,
    },
    /// `QueryDeclaredTail` — return exactly the live control face's result.
    QueryDeclaredTail,
    /// `ReenumerateParameters` — apply the scan to the tracker.
    ReenumerateParameters,
    /// `DrainDirtyNotices` — backlog + chunk.
    DrainDirtyNotices,
    /// `DrainParamNotices` — backlog + invalidate + chunk.
    DrainParamNotices,
}

#[cfg(any(windows, target_os = "linux"))]
impl PendingOp {
    /// Calls which exchange bytes with plugin state. The agreed mode
    /// already requires a non-processing boundary; include it here for
    /// defence in depth if the command eligibility is ever extended.
    const fn needs_audio_quiescence(self) -> bool {
        matches!(
            self,
            Self::SaveState
                | Self::RestoreState
                | Self::CaptureAdHoc { .. }
                | Self::CaptureAgreed { .. }
        )
    }
}

/// What a kind-specific runner supplies the shared [`serve`] loop:
/// command dispatch, inbound-doorbell handling and teardown
/// normalization. [`Runner`] (audio) and [`VideoRunner`] implement
/// it, so framing, replies and the protocol-violation exits stay
/// identical across kinds.
trait RunnerCore {
    fn owner_deadline(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
    /// Resolves the envelope `instance` and dispatches `command`.
    /// `seq` is the command's wire sequence number — a deferred
    /// control op's `control_reply` echoes it in the eventual `Reply`,
    /// so the runner records it under `reply_id` at dispatch time.
    /// [`DispatchOutcome::DeferredControl`] means a control marshal is
    /// in flight — the `Reply` arrives later via `control_reply` under
    /// the returned id instead of being written now.
    fn dispatch(&mut self, seq: u64, instance: u32, command: WireCommand) -> DispatchOutcome;
    /// Handles one inbound `BlockIn` doorbell — `Some(reply)` to
    /// answer it (`BlockDone` on success, `Reply{seq, Err}` on
    /// rejection) or `None` to drop it: a kind with no doorbell data
    /// plane treats the direction-legal `BlockIn` as unattributable
    /// foreign traffic, not a protocol violation.
    fn block_in(&mut self, instance: u32, seq: u64) -> Option<Message>;
    /// Finishes a deferred control marshal: applies the op's
    /// bookkeeping and returns the `Reply` message to write — the
    /// async counterpart of the bookkeeping the synchronous dispatch
    /// did inline. `None` means the reply is dropped (the marshal's
    /// bookkeeping drifted or its instance is already gone). The
    /// default drops every deferred reply: only the audio runner
    /// marshals control verbs, so a kind that never defers never has
    /// bookkeeping to do.
    fn control_reply(
        &mut self,
        _reply_id: u64,
        _result: Result<ControlResult, HostError>,
    ) -> Option<Message> {
        None
    }
    /// Hands the runner the loop's inbound-channel sender so a
    /// deferred control marshal can post its `LoopMsg::ControlReply`
    /// back. The default drops it: only the audio runner owns the
    /// marshal seam, and a kind that never defers needs no reply route.
    fn adopt_loop_tx(&mut self, _tx: mpsc::Sender<LoopMsg>) {}
    /// Pops the next `Reply` the runner produced as a bookkeeping side
    /// effect — a held command released after a marshal completed that
    /// answered synchronously, a deferred `DestroyInstance`'s
    /// post-teardown `Ok`, or an op/held command failed at shutdown.
    /// One bookkeeping step can yield several replies, more than the
    /// single `Option<Message>` a `dispatch`/`control_reply` returns,
    /// so the serve loop drains this queue ahead of the next inbound
    /// frame. The default is empty: only the audio runner marshals
    /// control verbs and owns deferred bookkeeping.
    fn poll_ready_reply(&mut self) -> Option<Message> {
        None
    }
    /// A UI-thread `RetireControl` teardown acknowledged — the
    /// instance's deferred `DestroyInstance` replies parked on the ack
    /// are released into `ready_replies`. The default ignores it:
    /// only the audio runner owns the marshal seam (rf#1316 round 7).
    #[cfg(any(windows, target_os = "linux"))]
    fn retire_done(&mut self, _retire_id: u64) {}
    /// Drains and joins the UI thread — the unbounded wait every exit
    /// path runs *after* `flush_ready_replies` has written the
    /// generated replies, so a wedged pump can never hold them
    /// unwritten (rf#1316 round 7). The default is a no-op: only the
    /// audio runner spawns a UI thread.
    #[cfg(any(windows, target_os = "linux"))]
    fn shutdown_gui(&mut self) -> bool {
        true
    }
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
    // `DeferredControl` dispatch can always reach it. Deferred-reply
    // bookkeeping (seq/instance/op) lives inside the runner's
    // `pending_control` map — the loop only routes the correlation id.
    runner.adopt_loop_tx(loop_tx.clone());
    let reader = thread::Builder::new()
        .name("rvf-l1-stdin".into())
        .spawn(move || stdin_reader(input, &loop_tx));
    if reader.is_err() {
        eprintln!("ruviform-plugin-export: stdin reader spawn failed");
        return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
    }

    loop {
        // Replies the runner produced as bookkeeping side effects — a
        // held command released after a marshal completed that answered
        // synchronously, a deferred `DestroyInstance`'s post-teardown
        // `Ok`, or an op failed at shutdown — are written ahead of the
        // next inbound frame. One bookkeeping step can yield several,
        // so the whole queue drains here each iteration.
        while let Some(message) = runner.poll_ready_reply() {
            if wire::write_message(output, &message, encode_buf).is_err() {
                eprintln!("ruviform-plugin-export: control-plane write failed");
                return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
            }
        }
        // `outbound` is the frame to write this iteration — a command
        // `Reply`, a doorbell `BlockDone`/`Reply`, or a deferred
        // control op's `Reply`. `None` means nothing to write: a
        // deferred control marshal whose reply has not landed, or a
        // doorbell the kind dropped.
        // Continuous audio traffic must not starve control work. No timer
        // at all for video or runners without a registered service token.
        let inbound = if let Some(deadline) = runner.owner_deadline(Instant::now()) {
            match loop_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(message) => Ok(message),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => Err(mpsc::RecvError),
            }
        } else {
            loop_rx.recv()
        };
        let outbound = match inbound {
            Ok(LoopMsg::Frame(message)) => match message {
                Message::Command { seq, instance, cmd } => {
                    match runner.dispatch(seq, instance, cmd) {
                        DispatchOutcome::Answer(result) => Some(Message::Reply {
                            seq,
                            instance,
                            result,
                        }),
                        // A control marshal is in flight — its `Reply`
                        // arrives via `control_reply` when the UI thread
                        // posts the `ControlReply`. The runner already
                        // recorded seq/instance/op under `reply_id`.
                        DispatchOutcome::DeferredControl => None,
                    }
                }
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
                    return finish_exit(runner, output, encode_buf, ExitCode::SUCCESS);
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
                    return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
                }
            },
            Ok(LoopMsg::ControlReply { reply_id, result }) => {
                // `control_reply` owns the pending bookkeeping — it
                // returns the fully-formed `Reply` to write, or `None`
                // when the marshal's bookkeeping drifted or its
                // instance is already gone (a defined drop, never a
                // protocol violation).
                runner.control_reply(reply_id, result)
            }
            // The UI thread's pump died without a `Shutdown` — every
            // control/editor marshal rides that thread, so the child
            // can no longer serve its control plane. Fail closed:
            // normalize (which also fails every pending/held op with a
            // defined reply) and exit rather than keep serving audio
            // while each create/destroy leaks another control face
            // (rf#1316 round 6).
            #[cfg(any(windows, target_os = "linux"))]
            Ok(LoopMsg::UiDied) => {
                eprintln!("ruviform-plugin-export: control owner exited unexpectedly");
                return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
            }
            // A queued `RetireControl` teardown observably completed on
            // the UI thread — release the deferred `DestroyInstance`
            // replies parked on this ack into `ready_replies`, which
            // the loop-top drain writes before the next frame (rf#1316
            // round 7: the destroy reply is emitted only after BOTH
            // halves of teardown finished; `retire_id` pins the ack to
            // exactly this retire).
            #[cfg(any(windows, target_os = "linux"))]
            Ok(LoopMsg::RetireDone { retire_id }) => {
                runner.retire_done(retire_id);
                continue;
            }
            Ok(LoopMsg::Eof) => {
                // Clean EOF at a frame boundary — the parent is gone.
                return finish_exit(runner, output, encode_buf, ExitCode::SUCCESS);
            }
            Ok(LoopMsg::IoError(error)) => {
                eprintln!("ruviform-plugin-export: {error}");
                return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
            }
            Ok(LoopMsg::DecodeError(error)) => {
                eprintln!("ruviform-plugin-export: undecodable frame: {error}");
                return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
            }
            // Every sender is gone without a terminal frame — only
            // reachable if the reader thread died mid-frame; treat as
            // the transport failure it is.
            Err(_) => {
                eprintln!("ruviform-plugin-export: control channel closed");
                return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
            }
        };
        let Some(message) = outbound else {
            continue;
        };
        if wire::write_message(output, &message, encode_buf).is_err() {
            eprintln!("ruviform-plugin-export: control-plane write failed");
            return finish_exit(runner, output, encode_buf, ExitCode::FAILURE);
        }
    }
}

/// Drains every reply the runner queued as a bookkeeping side effect —
/// held-command releases, deferred-`DestroyInstance` completions and
/// shutdown failures — writing each before the process exits. Called
/// once `normalize_all` has run on every exit path so an accepted
/// command still gets its defined `Reply` even while the child is
/// going away (rf#1316 round 6). Best-effort: the first write failure
/// stops the drain — the exit code is already decided.
fn flush_ready_replies(
    runner: &mut impl RunnerCore,
    output: &mut impl Write,
    encode_buf: &mut Vec<u8>,
) {
    while let Some(message) = runner.poll_ready_reply() {
        if wire::write_message(output, &message, encode_buf).is_err() {
            break;
        }
    }
}

/// The shared exit tail every serve-loop path converges on, in the
/// order rf#1316 round 7 requires: `normalize_all` generates the
/// defined replies for everything still outstanding (held commands,
/// deferred destroys — including seqs parked on a `RetireDone` ack
/// that can no longer arrive, still-marshaled ops),
/// `flush_ready_replies` writes them, and only *then* `shutdown_gui`
/// runs the UI thread's unbounded drain+join — so a wedged pump can
/// stall the join but can never hold generated replies unwritten.
/// On a dead output the flush fails fast on its first write and the
/// join still runs: the wedge contract (child stays for the parent's
/// `command_timeout` → kill) covers a UI thread that never drains.
fn finish_exit(
    runner: &mut impl RunnerCore,
    output: &mut impl Write,
    encode_buf: &mut Vec<u8>,
    code: ExitCode,
) -> ExitCode {
    runner.normalize_all();
    flush_ready_replies(runner, output, encode_buf);
    #[cfg(any(windows, target_os = "linux"))]
    if !runner.shutdown_gui() {
        return ExitCode::FAILURE;
    }
    code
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
    owner_clock: OwnerClock,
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
    /// Linux's fixed logical control thread. Dormant faces are
    /// transferred on first marshal; no GUI capability is implied.
    #[cfg(target_os = "linux")]
    linux_owner: Option<control_owner::Owner>,
    /// Exit-only transferred entries retained until the owner barrier
    /// establishes that control hooks have returned. Never drop their
    /// audio faces while a state exchange is still running.
    #[cfg(target_os = "linux")]
    exit_entries: Vec<(u32, InstanceEntry)>,
    /// The serve loop's inbound-channel sender clone — the route a
    /// deferred GUI marshal's `LoopMsg::GuiReply` takes back to the
    /// command loop. `None` only before `adopt_loop_tx` runs (the
    /// loop adopts it before the first dispatch, so a marshal always
    /// finds `Some`).
    #[cfg(any(windows, target_os = "linux"))]
    gui_reply_tx: Option<mpsc::Sender<LoopMsg>>,
    /// Monotonic id source correlating a marshaled control op with its
    /// deferred `ControlReply` — the reply id is unique while its
    /// `pending_control` entry lives.
    #[cfg(any(windows, target_os = "linux"))]
    next_gui_reply_id: u64,
    /// Deferred control ops the command loop has dispatched but not
    /// yet answered — keyed by the marshal's `reply_id` so a
    /// `ControlReply` finishes exactly its command's bookkeeping.
    /// Populated by deferred owner platforms; always empty on inline
    /// platforms, so the field stays unconditional for the teardown
    /// paths that purge it.
    pending_control: HashMap<u64, PendingControl>,
    /// `DestroyInstance` `seq`s whose command-side teardown completed
    /// but whose control face's UI-thread `RetireControl` has not yet
    /// acknowledged — keyed by the retire's unique `retire_id` token,
    /// valued by the envelope `instance` + parked seqs. A deferred
    /// destroy's `Reply` is the reclaim granularity the host trusts,
    /// so it is emitted only after `LoopMsg::RetireDone` confirms the
    /// UI half (`deactivate_control`/`close_gui`/face `Drop`)
    /// observably ran; a wedged retire leaves the command outstanding
    /// for the parent's `command_timeout` → kill convergence rather
    /// than answering `Ok` into a permanently blocked control plane
    /// (rf#1316 round 7). Keying by the token — not the instance id —
    /// keeps a stale ack for an earlier retire of a *reused* instance
    /// id from releasing this retire's replies. Populated only on
    /// Windows (the marshal seam); kept unconditional like
    /// `pending_control` so the cross-platform teardown paths can
    /// drain it.
    pending_retires: HashMap<u64, (u32, Vec<u64>)>,
    /// Monotonic token minting each queued `RetireControl`'s
    /// `retire_id` — unique for the process lifetime, so a
    /// `RetireDone` ack can only ever match the one retire it
    /// belongs to (rf#1316 round 7).
    #[cfg(any(windows, target_os = "linux"))]
    next_retire_id: u64,
    /// `Reply` messages the runner produced as bookkeeping side
    /// effects rather than a single `dispatch`/`control_reply` return —
    /// a held command released after a marshal completed that answered
    /// synchronously, a deferred `DestroyInstance`'s post-teardown
    /// `Ok`, or an op/held command failed during `normalize_all`. The
    /// serve loop drains this ahead of the next inbound frame (and once
    /// more after `normalize_all` on every exit path) so no accepted
    /// command's reply is lost when one bookkeeping step yields several
    /// (rf#1316 round 6).
    ready_replies: VecDeque<Message>,
    /// Shared `Event` decode scratch — `process_block` serves one
    /// block at a time, so a single buffer covers every instance.
    events_scratch: Vec<Event>,
}

/// One registered instance: the two plugin faces, its lifecycle
/// mirror, its own attached shm segment and reusable block staging.
///
/// rf#1316 two-domain split: `control` is the editor/control face —
/// every non-audio verb. On Windows it is only ever dereferenced on
/// the UI thread (the marshal seam hands it over as a raw pointer);
/// the command thread treats the `Box` as opaque storage and never
/// forms a reference to it. `audio` is the `process_host` face — it
/// stays on the command thread for the whole life of the entry.
struct InstanceEntry {
    service: Option<ServiceToken>,
    serviced: OwnerBatches,
    /// The control/editor face — UI-thread-resident on Windows. An
    /// `Option` because teardown *takes* the `Box` and hands it to the
    /// UI thread (`RetireControl`) on Windows. Linux transfers the
    /// dormant box to the owner registry on its first marshal; `None`
    /// in a live Linux entry then means that owner owns the face.
    control: Option<Box<dyn ErasedControlPlugin>>,
    /// The control face's raw address, captured **once** at create while
    /// no marshal is in flight. Windows marshals copy this `*mut` into
    /// the `SendControlPtr` handoff rather than reborrowing `control`,
    /// so the command thread never forms a `&mut`/`&` to the face while
    /// a UI-thread borrow may still be live — the exclusivity the
    /// marshal's SAFETY contract relies on (rf#1316). Meaningful only
    /// while `control` is `Some`; teardown removes the whole entry
    /// before the face drops, so it can never dangle for a live entry.
    #[cfg(windows)]
    control_ptr: *mut dyn ErasedControlPlugin,
    /// The audio face — command-thread-resident everywhere.
    audio: Box<dyn ErasedAudioPlugin>,
    /// Control marshals currently in flight for this instance
    /// (async verbs and control ops whose `ControlReply` has not yet
    /// landed). `DestroyInstance`/teardown must not drop `control`
    /// while this is non-zero — the UI thread may still hold its raw
    /// pointer. Tracked independently of `gui_handle`, which only
    /// records an *opened* surface.
    #[cfg(any(windows, target_os = "linux"))]
    inflight_control: u32,
    /// State exchange on the owner thread, from marshal admission to
    /// post-hook completion. The command-thread block loop checks this
    /// plain per-entry flag: no callback wait, lock or global pause.
    #[cfg(any(windows, target_os = "linux"))]
    state_operation_pending: bool,
    /// A `DestroyInstance` arrived while a control op was still
    /// marshaled: teardown is deferred until the instance's ops have
    /// *all* drained — [`Runner::control_reply`] runs
    /// [`Runner::teardown_instance`] only once a reply leaves no op
    /// still pending for this instance, so the destroy descends from
    /// the post-transaction state, no accepted command is orphaned,
    /// and an unrelated earlier marshal completing first cannot tear
    /// the instance down while ops are still queued on the UI thread
    /// (rf#1316 rounds 2–4). `true` also rejects new commands on the
    /// dead handle. Only ever set on Windows — off Windows the control
    /// op finishes inline and no transaction window exists.
    destroy_pending: bool,
    /// Accepted destroy sequences, including uncontended destroys.
    /// The handle refuses new work immediately, but the reply waits
    /// for teardown and, if queued, the matching UI acknowledgement.
    pending_destroy_seqs: Vec<u64>,
    /// Instance-scoped commands accepted while this instance already
    /// had a marshal in flight — held verbatim (unvalidated,
    /// un-dispatched) and re-dispatched at their serialized position
    /// once the prior op's `finish_control` bookkeeping completes
    /// (rf#1316 round 7 per-instance transaction serialization — every
    /// entry-scoped command, not only the marshaling ones). Only
    /// populated on Windows (the marshal seam); always empty elsewhere,
    /// where a control op finishes inline and serializes by
    /// construction.
    held_control: VecDeque<HeldCommand>,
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

#[cfg(test)]
mod retire_tests;

const OWNER_INTERVAL: Duration = Duration::from_millis(16);
const OWNER_BUDGET: usize = 8;

#[derive(Default)]
struct OwnerClock {
    next: Option<Instant>,
    cursor: u32,
}
impl OwnerClock {
    fn due(&mut self, live: bool, now: Instant) -> bool {
        if !live {
            self.next = None;
            return false;
        }
        if self.next.is_some_and(|deadline| deadline > now) {
            return false;
        }
        self.next = Some(now + OWNER_INTERVAL);
        true
    }
    fn select(&mut self, ready: &mut [u32]) -> usize {
        // Stable across HashMap iterations, independent of insertion order.
        ready.sort_unstable_by_key(|id| id.wrapping_sub(self.cursor));
        let n = ready.len().min(OWNER_BUDGET);
        if n > 0 {
            self.cursor = ready[n - 1].wrapping_add(1);
        }
        n
    }
}

#[derive(Default)]
struct OwnerBatches {
    restart: u64,
    process: u64,
    callback: u64,
}
impl OwnerBatches {
    fn record(&mut self, observation: Option<ControlService>) {
        if let Some(value) = observation {
            self.restart = self
                .restart
                .saturating_add(u64::from(value.restart_requested));
            self.process = self
                .process
                .saturating_add(u64::from(value.process_requested));
            self.callback = self
                .callback
                .saturating_add(u64::from(value.callback_dispatched));
        }
    }
}

fn run_service(
    control: &mut (dyn ErasedControlPlugin + 'static),
) -> Result<Option<ControlService>, HostError> {
    guarded(control, ErasedControlPlugin::service_control)?
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) enum OwnerRequest {
    Wire(ControlRequest),
    Service,
}

/// Reserve the internal completion *before* publishing to the UI queue.
/// A rejected send did not borrow the control face: release the reservation,
/// never consume its mailbox and never manufacture a wire reply.
#[cfg(any(windows, target_os = "linux", test))]
fn queue_owner_service(
    pending: &mut HashMap<u64, PendingControl>,
    inflight: &mut u32,
    next_id: &mut u64,
    instance: u32,
    send: impl FnOnce(u64) -> Result<(), HostError>,
) {
    let reply_id = *next_id;
    if *inflight != 0 || pending.contains_key(&reply_id) {
        return;
    }
    *next_id = next_id.wrapping_add(1);
    pending.insert(
        reply_id,
        PendingControl {
            instance,
            command: None,
        },
    );
    *inflight += 1;
    if send(reply_id).is_err() {
        pending.remove(&reply_id);
        *inflight -= 1;
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;
    #[test]
    fn idle_timer_disarms_and_never_replays_missed_ticks() {
        let now = Instant::now();
        let mut clock = OwnerClock::default();
        assert!(!clock.due(false, now));
        assert_eq!(clock.next, None);
        assert!(clock.due(true, now));
        assert!(!clock.due(true, now + Duration::from_millis(15)));
        let late = now + Duration::from_secs(3);
        assert!(clock.due(true, late));
        assert_eq!(clock.next, Some(late + OWNER_INTERVAL));
        assert!(!clock.due(true, late));
        assert!(!clock.due(false, late));
        assert_eq!(clock.next, None);
    }
    #[test]
    fn owner_send_failure_retry_and_eof_never_create_wire_sequences() {
        let mut r = Runner::new(Vec::new());
        let mut inflight = 0;
        let mut next = u64::MAX;
        let (tx, rx) = mpsc::channel();
        drop(rx);
        queue_owner_service(&mut r.pending_control, &mut inflight, &mut next, 5, |id| {
            tx.send(id).map_err(|_| HostError::Ipc)
        });
        assert_eq!((inflight, next), (0, 0));
        assert!(r.pending_control.is_empty() && r.ready_replies.is_empty());

        // A live wire transaction may own the wrapped id. Do not replace
        // it, nor publish a second request while a prior one is in flight.
        r.pending_control.insert(
            0,
            PendingControl {
                instance: 8,
                command: Some((17, PendingOp::Initialize)),
            },
        );
        queue_owner_service(&mut r.pending_control, &mut inflight, &mut next, 5, |_| {
            panic!("reply id collision")
        });
        assert_eq!((inflight, next), (0, 0));
        let wire = r.pending_control.remove(&0).unwrap();
        assert_eq!(wire.instance, 8);
        assert!(matches!(wire.command, Some((17, PendingOp::Initialize))));

        let (tx, rx) = mpsc::channel();
        queue_owner_service(&mut r.pending_control, &mut inflight, &mut next, 5, |id| {
            tx.send(id).map_err(|_| HostError::Ipc)
        });
        assert_eq!(rx.try_recv().unwrap(), 0);
        assert_eq!((inflight, next), (1, 1));
        assert!(r.pending_control[&0].command.is_none());
        queue_owner_service(&mut r.pending_control, &mut inflight, &mut next, 5, |_| {
            panic!("already inflight")
        });
        assert_eq!((inflight, next), (1, 1));

        r.pending_control.insert(1, wire);
        r.normalize_all();
        assert!(r.pending_control.is_empty());
        assert!(matches!(
            r.ready_replies.pop_front(),
            Some(Message::Reply {
                instance: 8,
                seq: 17,
                result: Err(HostError::InvalidHandle)
            })
        ));
        assert!(r.ready_replies.is_empty());
        #[cfg(any(windows, target_os = "linux"))]
        assert!(
            r.control_reply(0, Ok(ControlResult::Serviced(None)))
                .is_none()
        );
        r.normalize_all();
        assert!(r.ready_replies.is_empty());
    }

    #[test]
    fn service_budget_rotates_and_counters_do_not_wrap() {
        let mut clock = OwnerClock::default();
        let mut hits = [0_u32; 17];
        let mut ids: Vec<_> = (0..17_u32).collect();
        for _ in 0..17 {
            ids.reverse();
            let n = clock.select(&mut ids);
            assert_eq!(n, 8);
            for &id in &ids[..n] {
                hits[id as usize] += 1;
            }
        }
        assert_eq!(hits, [8; 17]);
        let mut counters = OwnerBatches {
            restart: u64::MAX,
            ..OwnerBatches::default()
        };
        counters.record(None);
        counters.record(Some(ControlService {
            callback_dispatched: true,
            restart_requested: true,
            process_requested: false,
        }));
        assert_eq!(
            (counters.restart, counters.process, counters.callback),
            (u64::MAX, 0, 1)
        );
    }
}

impl Runner {
    fn service_due(&mut self, now: Instant) -> Option<Instant> {
        let live = self
            .instances
            .values()
            .any(|entry| !entry.destroy_pending && entry.service.is_some());
        if self.owner_clock.due(live, now) {
            let mut ready = [0_u32; wire::WIRE_MAX_INSTANCES as usize];
            let mut count = 0;
            for (&id, entry) in &self.instances {
                if !entry.destroy_pending
                    && entry.service.as_ref().is_some_and(ServiceToken::pending)
                    && !self.has_pending_control(id)
                {
                    ready[count] = id;
                    count += 1;
                }
            }
            let selected = self.owner_clock.select(&mut ready[..count]);
            for &instance in &ready[..selected] {
                self.dispatch_service(instance);
            }
        }
        self.owner_clock.next
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn dispatch_service(&mut self, instance: u32) {
        let Some(entry) = self.instances.get_mut(&instance) else {
            return;
        };
        let Some(face) = entry.control.as_deref_mut() else {
            return;
        };
        if let Ok(observation) = run_service(face) {
            entry.serviced.record(observation);
        }
    }

    #[cfg(windows)]
    fn dispatch_service(&mut self, instance: u32) {
        let (Some(entry), Some(ui), Some(tx)) = (
            self.instances.get_mut(&instance),
            self.gui.as_ref(),
            self.gui_reply_tx.clone(),
        ) else {
            return;
        };
        if entry.control.is_none() || entry.destroy_pending {
            return;
        }
        let ptr = entry.control_ptr;
        queue_owner_service(
            &mut self.pending_control,
            &mut entry.inflight_control,
            &mut self.next_gui_reply_id,
            instance,
            |id| ui.control(instance, ptr, OwnerRequest::Service, id, tx),
        );
    }

    #[cfg(target_os = "linux")]
    fn dispatch_service(&mut self, instance: u32) {
        let (Some(entry), Some(owner)) =
            (self.instances.get_mut(&instance), self.linux_owner.as_ref())
        else {
            return;
        };
        if entry.control.is_some() || entry.destroy_pending {
            return;
        }
        queue_owner_service(
            &mut self.pending_control,
            &mut entry.inflight_control,
            &mut self.next_gui_reply_id,
            instance,
            |id| owner.request(instance, OwnerRequest::Service, id),
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn complete_service(&mut self, instance: u32, result: &Result<ControlResult, HostError>) {
        let Some(entry) = self.instances.get_mut(&instance) else {
            return;
        };
        entry.inflight_control = entry.inflight_control.saturating_sub(1);
        if let Ok(ControlResult::Serviced(batch)) = result {
            entry.serviced.record(*batch);
        }
        let destroy = entry.destroy_pending;
        if !self.has_pending_control(instance) {
            if destroy {
                self.teardown_instance(instance);
            } else {
                self.release_held(instance);
            }
        }
    }

    fn new(factories: Vec<Box<dyn PluginFactory>>) -> Self {
        Self {
            factories,
            instances: HashMap::new(),
            owner_clock: OwnerClock::default(),
            #[cfg(windows)]
            gui: None,
            #[cfg(target_os = "linux")]
            linux_owner: None,
            #[cfg(target_os = "linux")]
            exit_entries: Vec::new(),
            #[cfg(any(windows, target_os = "linux"))]
            gui_reply_tx: None,
            #[cfg(any(windows, target_os = "linux"))]
            next_gui_reply_id: 0,
            pending_control: HashMap::new(),
            pending_retires: HashMap::new(),
            #[cfg(any(windows, target_os = "linux"))]
            next_retire_id: 0,
            ready_replies: VecDeque::new(),
            events_scratch: Vec::new(),
        }
    }

    // Admission closes when destroy starts; success requires both halves
    // of teardown. Queuing a retire is not the same as observing its ack.
    fn finish_destroy(&mut self, instance: u32, outcome: RetireOutcome, seqs: Vec<u64>) {
        let result = match outcome {
            RetireOutcome::Complete => Ok(()),
            RetireOutcome::Queued(id) => {
                if !seqs.is_empty() {
                    self.pending_retires.insert(id, (instance, seqs));
                }
                return;
            }
            RetireOutcome::Undeliverable => Err(HostError::Ipc),
        };
        for seq in seqs {
            self.ready_replies.push_back(Message::Reply {
                seq,
                instance,
                result: result.map(|()| WireReply::Ok),
            });
        }
    }

    /// Resolves the envelope `instance` and dispatches `command`:
    /// `Scan`/registry verbs are runner-level, everything else goes to
    /// the entry the handle names — an unregistered handle is
    /// `Err(HostError::InvalidHandle)`, never a dead child. `seq` is
    /// recorded under the marshal's `reply_id` so a deferred control
    /// op's `Reply` echoes it.
    fn dispatch(&mut self, seq: u64, instance: u32, command: WireCommand) -> DispatchOutcome {
        // rf#1316 round 7 — per-instance transaction serialization. An
        // instance-scoped command arriving while the instance already
        // has a marshal in flight is held verbatim (unvalidated,
        // un-dispatched) and re-dispatched once the prior op's
        // `finish_control` bookkeeping completes, so no command's hook,
        // lifecycle commit, or bookkeeping read ever runs against a
        // half-finished predecessor — the UI FIFO serializes hook
        // *starts*, not complete transactions, and inline-answer verbs
        // like `StartProcessing`/`GetParameterSnapshot` would otherwise
        // validate against the stale pre-transaction state. Only the
        // RT `BlockIn` data plane (a separate `Message`) stays
        // unsynchronized for ordinary control verbs. State exchange
        // explicitly suspends this instance's BlockIn path until its
        // owner-thread completion. Platforms without a separate owner
        // serialize by inline execution.
        #[cfg(any(windows, target_os = "linux"))]
        if is_instance_entry_command(&command)
            && self.has_pending_control(instance)
            && let Some(entry) = self.instances.get_mut(&instance)
        {
            entry.held_control.push_back(HeldCommand { seq, command });
            return DispatchOutcome::DeferredControl;
        }
        // Reaching here means the command is not held — either nothing
        // was in flight, the handle already vanished (the normal
        // dispatch below answers the defined `InvalidHandle`), or the
        // command is runner-level (`Scan`/`CreateInstance`/
        // `DestroyInstance`).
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
            WireCommand::DestroyInstance => self.destroy_instance(seq, instance),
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
            | WireCommand::SetGuiPopup { .. }) => self.dispatch_gui(seq, instance, gui_command),
            instance_command => {
                let Some(entry) = self.instances.get_mut(&instance) else {
                    return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
                };
                // A pending destroy closes admission before it answers.
                if entry.destroy_pending {
                    return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
                }
                match entry.dispatch(instance_command) {
                    EntryDispatch::Answer(result) => DispatchOutcome::Answer(result),
                    EntryDispatch::Control { request, op } => {
                        self.dispatch_control(seq, instance, request, op)
                    }
                }
            }
        }
    }

    /// The control-command leg of [`Runner::dispatch`]: run `request`
    /// on the instance's control face — marshaled to the UI thread on
    /// Windows (the same deferred-reply contract as a GUI verb),
    /// or a non-GUI logical control owner on Linux. Other platforms
    /// still use inline control —
    /// then finish the op's bookkeeping via [`InstanceEntry::finish_control`].
    #[cfg(windows)]
    fn dispatch_control(
        &mut self,
        seq: u64,
        instance: u32,
        request: ControlRequest,
        op: PendingOp,
    ) -> DispatchOutcome {
        // Destructure for disjoint field borrows: `instances` (the
        // entry's control face) and the marshal bookkeeping fields are
        // all touched in one breath.
        let Self {
            instances,
            gui,
            pending_control,
            gui_reply_tx,
            next_gui_reply_id,
            ..
        } = self;
        let Some(entry) = instances.get_mut(&instance) else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        // `control.is_none()` only after the face was retired — the
        // entry is removed at teardown, so a live entry always has
        // `Some`; treat `None` as internal drift, the defined
        // vocabulary. `control_ptr` is the stored raw address — copied,
        // never reborrowed into a `&mut` (rf#1316 exclusivity).
        if entry.control.is_none() {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        }
        let control_ptr = entry.control_ptr;
        let Some(reply_tx) = gui_reply_tx.clone() else {
            return DispatchOutcome::Answer(Err(HostError::Ipc));
        };
        let ui = match gui.as_mut() {
            Some(ui) => ui,
            // `reply_tx` doubles as the UI thread's death-notification
            // channel — an abnormal pump exit posts `LoopMsg::UiDied`
            // so the serve loop converges fail-closed (rf#1316 round 6).
            None => match gui::Ui::spawn(reply_tx.clone()) {
                Ok(ui) => gui.insert(ui),
                Err(error) => return DispatchOutcome::Answer(Err(error)),
            },
        };
        let reply_id = *next_gui_reply_id;
        *next_gui_reply_id = next_gui_reply_id.wrapping_add(1);
        entry.inflight_control += 1;
        match ui.control(
            instance,
            control_ptr,
            OwnerRequest::Wire(request),
            reply_id,
            reply_tx,
        ) {
            Ok(()) => {
                // The current command thread has already finished any
                // earlier process block. Before reading another BlockIn,
                // publish this state-operation gate in the same entry.
                // An error to enqueue does not arm it. Other instances
                // and ordinary GUI verbs keep their existing data path.
                entry.state_operation_pending = op.needs_audio_quiescence();
                pending_control.insert(
                    reply_id,
                    PendingControl {
                        instance,
                        command: Some((seq, op)),
                    },
                );
                DispatchOutcome::DeferredControl
            }
            Err(error) => {
                entry.inflight_control -= 1;
                DispatchOutcome::Answer(Err(error))
            }
        }
    }

    /// Linux control leg. The owner owns the dormant face from the
    /// first admitted operation to its acknowledged retirement.
    #[cfg(target_os = "linux")]
    fn dispatch_control(
        &mut self,
        seq: u64,
        instance: u32,
        request: ControlRequest,
        op: PendingOp,
    ) -> DispatchOutcome {
        let Some(entry) = self.instances.get_mut(&instance) else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        let owner = match self.linux_owner.as_mut() {
            Some(owner) => owner,
            None => {
                let Some(reply_tx) = self.gui_reply_tx.clone() else {
                    return DispatchOutcome::Answer(Err(HostError::Ipc));
                };
                match control_owner::Owner::spawn(reply_tx) {
                    Ok(owner) => self.linux_owner.insert(owner),
                    Err(error) => return DispatchOutcome::Answer(Err(error)),
                }
            }
        };
        if let Some(face) = entry.control.take()
            && let Err(face) = owner.install(instance, face)
        {
            entry.control = Some(face);
            return DispatchOutcome::Answer(Err(HostError::Ipc));
        }
        let reply_id = self.next_gui_reply_id;
        if self.pending_control.contains_key(&reply_id) {
            return DispatchOutcome::Answer(Err(HostError::Ipc));
        }
        self.next_gui_reply_id = reply_id.wrapping_add(1);
        entry.inflight_control += 1;
        match owner.request(instance, OwnerRequest::Wire(request), reply_id) {
            Ok(()) => {
                // Same command-thread admission point as Windows:
                // earlier process blocks are complete; subsequent
                // target blocks receive typed fallback until the
                // complete owner hook and bookkeeping return.
                entry.state_operation_pending = op.needs_audio_quiescence();
                self.pending_control.insert(
                    reply_id,
                    PendingControl {
                        instance,
                        command: Some((seq, op)),
                    },
                );
                DispatchOutcome::DeferredControl
            }
            Err(error) => {
                entry.inflight_control -= 1;
                DispatchOutcome::Answer(Err(error))
            }
        }
    }

    /// Inline leg on platforms without a separate control owner: the

    /// control face runs inline on the command thread and finishes
    /// immediately — there is no concurrency to marshal around.
    #[cfg(not(any(windows, target_os = "linux")))]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Keep the owning dispatch signature of the Windows marshal."
    )]
    fn dispatch_control(
        &mut self,
        _seq: u64,
        instance: u32,
        request: ControlRequest,
        op: PendingOp,
    ) -> DispatchOutcome {
        let Some(entry) = self.instances.get_mut(&instance) else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        let Some(control) = entry.control.as_deref_mut() else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        let result = run_control_on_face(control, &request);
        DispatchOutcome::Answer(entry.finish_control(op, result))
    }

    /// The GUI leg of [`Runner::dispatch`] (Windows — the wire-v6 UI
    /// thread mechanism, now carrying the wire-v8 verbs too): handle
    /// resolve precedes everything (the shared dispatch order), then
    /// the defined rejection that needs no UI mechanism — every verb
    /// but `OpenGui` against a surface-less instance (`CloseGui`'s
    /// settled no-surface vocabulary, `InvalidValue`, generalized to
    /// the family) — then the marshal boundary: spawn the UI thread
    /// lazily and hand the verb over **without parking**. Docked open
    /// reaches the same UI thread: the host-side capability gate owns
    /// mechanism negotiation, while the plugin's own embedded-attach
    /// hook owns the per-instance verdict.
    ///
    /// rf#1316: the marshal is asynchronous — the command loop keeps
    /// serving `BlockIn` doorbells (and any later command) while the
    /// plugin's editor hook runs on the UI thread, so an editor hook
    /// that wedges stalls only this verb's `Reply`, never the audio
    /// data plane. The `gui_handle` bookkeeping moved to
    /// [`InstanceEntry::finish_control`] under [`PendingOp::Gui`],
    /// which runs when the deferred `LoopMsg::ControlReply` lands —
    /// still before the `Reply` is written, so the host-visible
    /// ordering is unchanged.
    #[cfg(windows)]
    fn dispatch_gui(&mut self, seq: u64, instance: u32, command: WireCommand) -> DispatchOutcome {
        // Destructure for disjoint field borrows — the entry's control
        // face and the marshal bookkeeping fields are touched together.
        let Self {
            instances,
            gui,
            pending_control,
            gui_reply_tx,
            next_gui_reply_id,
            ..
        } = self;
        let Some(entry) = instances.get_mut(&instance) else {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        };
        // The retiring face accepts no new GUI work, even before ack.
        if entry.destroy_pending {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        }
        if entry.gui_handle.is_none() && !matches!(command, WireCommand::OpenGui { .. }) {
            return DispatchOutcome::Answer(Err(HostError::InvalidValue));
        }
        // Refuse requested ownership before marshal or lazy GUI startup.
        // An owner/owned cross-thread relationship joins Windows input queues.
        if matches!(
            &command,
            WireCommand::OpenGui {
                mode: wire::OpenGuiMode::Floating,
                parent,
                ..
            } if parent.payload() != 0
        ) {
            return DispatchOutcome::Answer(Err(HostError::Unsupported));
        }
        // `control.is_none()` only after the face was retired — the
        // entry is removed at teardown, so a live entry always has
        // `Some`; treat `None` as internal drift, the defined
        // vocabulary. `control_ptr` is the stored raw address — copied,
        // never reborrowed into a `&mut` (rf#1316 exclusivity).
        if entry.control.is_none() {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        }
        let control_ptr = entry.control_ptr;
        let Some(reply_tx) = gui_reply_tx.clone() else {
            // `adopt_loop_tx` runs before the first dispatch, so a
            // missing sender is internal drift — the defined Ipc
            // vocabulary, never a panic.
            return DispatchOutcome::Answer(Err(HostError::Ipc));
        };
        let ui = match gui.as_mut() {
            Some(ui) => ui,
            // `reply_tx` doubles as the UI thread's death-notification
            // channel — an abnormal pump exit posts `LoopMsg::UiDied`
            // so the serve loop converges fail-closed (rf#1316 round 6).
            None => match gui::Ui::spawn(reply_tx.clone()) {
                Ok(ui) => gui.insert(ui),
                Err(error) => return DispatchOutcome::Answer(Err(error)),
            },
        };
        let reply_id = *next_gui_reply_id;
        *next_gui_reply_id = next_gui_reply_id.wrapping_add(1);
        let closing = matches!(command, WireCommand::CloseGui);
        entry.inflight_control += 1;
        // The stored `*mut` is only ever copied — the command loop
        // forms no reference to the control face, so it stays free to
        // run `process_host` on the *audio* face (and any later
        // command) concurrently with an in-flight marshal. The UI
        // thread's `SendControlPtr` is the only handle the hook sees,
        // and it dereferences the *control* face only — the two-domain
        // split (rf#1316) makes that overlap sound by construction.
        match ui.verb(instance, control_ptr, command, reply_id, reply_tx) {
            Ok(()) => {
                pending_control.insert(
                    reply_id,
                    PendingControl {
                        instance,
                        command: Some((seq, PendingOp::Gui { closing })),
                    },
                );
                DispatchOutcome::DeferredControl
            }
            Err(error) => {
                entry.inflight_control -= 1;
                DispatchOutcome::Answer(Err(error))
            }
        }
    }

    /// The deferred half of a marshaled control op — runs on the
    /// command loop when the UI thread posts the op's
    /// `LoopMsg::ControlReply`, before the `Reply` is written. Pops the
    /// pending bookkeeping, releases the instance's in-flight marshal
    /// count, finishes the op via [`InstanceEntry::finish_control`]
    /// (lifecycle mirror, parameter tracker, capture issuer, notice
    /// backlogs, the audio half of `Activate`/`Deactivate`, and the
    /// `gui_handle` set/clear for [`PendingOp::Gui`]), then returns the
    /// `Reply` message to write. `None` drops the reply — the marshal
    /// drifted or its instance is already gone.
    #[cfg(any(windows, target_os = "linux"))]
    fn control_reply(
        &mut self,
        reply_id: u64,
        result: Result<ControlResult, HostError>,
    ) -> Option<Message> {
        let pending = self.pending_control.remove(&reply_id)?;
        let instance = pending.instance;
        let Some((seq, op)) = pending.command else {
            self.complete_service(instance, &result);
            return None;
        };
        // rf#1316 round 4: an op whose instance was destroyed while its
        // marshal was still in flight still gets a defined reply — the
        // handle names no live instance, so `InvalidHandle` is the
        // honest answer — rather than the reply dropping silently (the
        // "accepted command neither completes observably nor receives a
        // defined cancellation" hole). There is no entry left to finish
        // against, so the bookkeeping half is skipped entirely.
        let finished = self.instances.get_mut(&instance).map(|entry| {
            entry.inflight_control = entry.inflight_control.saturating_sub(1);
            let result = entry.finish_control(op, result);
            if op.needs_audio_quiescence() {
                // The entire ABI state exchange, including VST3 readback
                // and controller fold, has returned. Release on either
                // success or failure: failure is not a rollback promise.
                entry.state_operation_pending = false;
            }
            (result, entry.destroy_pending)
        });
        let Some((result, deferred_destroy)) = finished else {
            return Some(Message::Reply {
                seq,
                instance,
                result: Err(HostError::InvalidHandle),
            });
        };
        // rf#1316 round 6: per-instance serialization means this reply
        // leaves the instance transaction-free whenever
        // `has_pending_control` is false — `finish_control` just
        // completed this op's whole transaction (hook + bookkeeping),
        // so a later marshal is now safe to start. A pending destroy
        // starts teardown here (gating destroy replies on retirement and
        // cancelling still-held commands with `InvalidHandle`); with no
        // destroy, the next held command releases into the freed slot.
        // `has_pending_control` staying true is the defensive case —
        // wait for the last op rather than release into a busy slot.
        if !self.has_pending_control(instance) {
            if deferred_destroy {
                self.teardown_instance(instance);
            } else {
                self.release_held(instance);
            }
        }
        Some(Message::Reply {
            seq,
            instance,
            result,
        })
    }

    /// Releases `instance`'s held commands while it stays
    /// transaction-free: each popped [`HeldCommand`] is re-dispatched at
    /// its serialized position — a marshaling command makes the
    /// instance busy again (stop), a synchronous validation answer or
    /// inline bookkeeping read queues its `Reply` into `ready_replies`
    /// and the next held command releases in turn. Runs from
    /// [`Runner::control_reply`] once an op's `finish_control`
    /// bookkeeping completes (rf#1316 round 7), and from nowhere else —
    /// a held command only ever releases into a provably idle instance.
    #[cfg(any(windows, target_os = "linux"))]
    fn release_held(&mut self, instance: u32) {
        loop {
            if self.has_pending_control(instance) {
                break; // a released op marshaled — the instance is busy
            }
            let held = self
                .instances
                .get_mut(&instance)
                .and_then(|entry| entry.held_control.pop_front());
            let Some(HeldCommand { seq, command }) = held else {
                break; // queue drained
            };
            match self.dispatch(seq, instance, command) {
                // Marshaled to the UI thread — `pending_control` now
                // holds it, so the instance is busy again.
                DispatchOutcome::DeferredControl => break,
                DispatchOutcome::Answer(result) => {
                    // A validation reject or non-marshal command that
                    // answered inline — its reply is ready now; keep
                    // releasing while the slot stays free.
                    self.ready_replies.push_back(Message::Reply {
                        seq,
                        instance,
                        result,
                    });
                }
            }
        }
    }

    /// The non-Windows counterpart: once the handle resolves, every
    /// GUI verb is the defined `Err(Unsupported)` — the honest
    /// non-support vocabulary matching the unadvertised bit (a verb
    /// sent anyway still gets a defined answer).
    #[cfg(not(windows))]
    fn dispatch_gui(&mut self, _seq: u64, instance: u32, _command: WireCommand) -> DispatchOutcome {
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
        #[cfg(target_os = "linux")]
        if self
            .pending_retires
            .values()
            .any(|(retired, _)| *retired == instance)
        {
            // The former owner seat has not acknowledged retirement.
            // A remint before the matching reply is not a fresh handle.
            return Err(HostError::Ipc);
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
        // `create_faces` yields the two-domain split — the control
        // face the UI thread owns and the audio face the command
        // thread owns. The out-of-process runner *requires* the split:
        // a factory that only implements `create()` returns `None`,
        // and its single-threaded `ErasedPlugin` is neither `Send`
        // (it cannot reach the UI thread) nor splittable, so the
        // defined verdict is `Unsupported` rather than a silent
        // unsound fallback. `create_faces` is plugin code — the same
        // `catch_unwind` guard class as `create()`.
        let faces = catch_unwind(AssertUnwindSafe(|| self.factories[index].create_faces()))
            .map_err(|_| HostError::PluginFailed)?
            .ok_or(HostError::Unsupported)?;
        // rf#1316: on Windows capture the control face's raw address
        // once, while no marshal is in flight, so `dispatch_control`/
        // `dispatch_gui` hand `SendControlPtr` a copy of the pointer
        // instead of reborrowing `control` into a `&mut` that could
        // alias a still-live UI-thread borrow. The `*mut` borrows
        // nothing — `control` moves into the entry freely afterward.
        #[cfg(windows)]
        let (control, control_ptr) = {
            let mut control = faces.control;
            let control_ptr: *mut dyn ErasedControlPlugin = &mut *control;
            (control, control_ptr)
        };
        #[cfg(not(windows))]
        let control = faces.control;
        self.instances.insert(
            instance,
            InstanceEntry {
                service: None,
                serviced: OwnerBatches::default(),
                control: Some(control),
                #[cfg(windows)]
                control_ptr,
                audio: faces.audio,
                #[cfg(any(windows, target_os = "linux"))]
                inflight_control: 0,
                #[cfg(any(windows, target_os = "linux"))]
                state_operation_pending: false,
                destroy_pending: false,
                pending_destroy_seqs: Vec::new(),
                held_control: VecDeque::new(),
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

    /// `DestroyInstance`: run the audio-side teardown on the command
    /// thread, retire the control face on its owning thread (the UI
    /// thread via `RetireControl` on Windows — the `Box` drops there
    /// after every earlier marshal drains, so an in-flight verb's raw
    /// borrow can never outlive the face), detach the segment and
    /// remove the handle → `Reply::Ok`. An unregistered handle is
    /// `Err(InvalidHandle)`.
    ///
    /// rf#1316 round 2/6/7: when a control op is still marshaled,
    /// retiring now would run teardown against entries whose
    /// `ControlReply` has not landed — the op's completion (a
    /// lifecycle commit and its paired audio half, a `gui_handle`
    /// update, a tracker/backlog drain) would find no entry and drop.
    /// Instead the destroy is deferred: the entry is marked
    /// `destroy_pending`, its `seq` is parked in
    /// `pending_destroy_seqs`, and **no reply is sent yet** — the wire
    /// contract answers `Ok` only after normalize/detach/remove *and*
    /// the control face's UI-thread retirement acknowledges, so the
    /// reply is emitted by [`Runner::teardown_instance`] (immediate
    /// retire) or [`Runner::retire_done`] (queued retire) once both
    /// halves of teardown actually finished (rf#1316 round 7: answering
    /// early let the host remint the handle while the instance still
    /// lived, and a fire-and-forget retire could wedge the control
    /// plane untracked). Any command still held behind the in-flight
    /// op is cancelled with a defined `InvalidHandle` at teardown —
    /// destroy is terminal, so not-yet-started work does not run.
    /// [`Runner::control_reply`] runs [`Runner::teardown_instance`]
    /// once the instance's control ops have *all* drained — full
    /// quiescence, never an unrelated earlier marshal's reply
    /// (rf#1316 round 3) and never while a non-lifecycle op is still
    /// queued (rf#1316 round 4). If the last op or the retire wedges
    /// forever the reply never lands and the host's existing
    /// `command_timeout` → kill converges it — the defined wedge
    /// semantics, not a protocol violation.
    fn destroy_instance(&mut self, seq: u64, instance: u32) -> DispatchOutcome {
        if !self.instances.contains_key(&instance) {
            return DispatchOutcome::Answer(Err(HostError::InvalidHandle));
        }
        if self.has_pending_control(instance) {
            // Defer both teardown and the reply: `destroy_pending`
            // rejects new commands, `pending_destroy_seqs` parks this
            // `seq` for `teardown_instance`/`retire_done` to answer
            // `Ok` once teardown — command side *and* UI retire —
            // actually completed.
            if let Some(entry) = self.instances.get_mut(&instance) {
                entry.destroy_pending = true;
                entry.pending_destroy_seqs.push(seq);
            }
            return DispatchOutcome::DeferredControl;
        }
        // No op in flight — tear down now. The `seq` still rides
        // `pending_destroy_seqs` so `teardown_instance` routes its
        // `Ok` through the same retire-ack gate as a deferred destroy:
        // an immediate inline retire answers via `ready_replies`, a
        // queued UI retire via `pending_retires` + `RetireDone`.
        // `DeferredControl` (not `Answer`) because the reply is never
        // produced inside this dispatch — it lands a bookkeeping step
        // later, exactly like the deferred path.
        if let Some(entry) = self.instances.get_mut(&instance) {
            entry.pending_destroy_seqs.push(seq);
        }
        self.teardown_instance(instance);
        DispatchOutcome::DeferredControl
    }

    /// Whether `instance` has *any* control op still in flight — its
    /// `ControlReply` has not landed, so `finish_control`'s bookkeeping
    /// (lifecycle commit, `gui_handle`, trackers, backlogs) still needs
    /// the entry. Teardown must wait for the instance's ops to drain to
    /// quiescence rather than fire on the first reply that happens to
    /// arrive, which would orphan every op still marshaled (rf#1316
    /// round 4). Off Windows `pending_control` is always empty (control
    /// ops finish inline), so this is never true there.
    fn has_pending_control(&self, instance: u32) -> bool {
        self.pending_control
            .values()
            .any(|pending| pending.instance == instance)
    }

    /// Removes `instance`'s entry and runs the full teardown descent —
    /// [`InstanceEntry::teardown_command_side`] on the command thread,
    /// the audio face's `Drop` (its teardown/hand-back), then the
    /// control face's `RetireControl` on its owning thread — plus the
    /// `pending_control` bookkeeping for the handle. Shared by
    /// [`Runner::destroy_instance`] and the deferred destroy
    /// [`Runner::control_reply`] runs once an in-flight
    /// `Activate`/`Deactivate` commits. A no-op on an unregistered
    /// handle (teardown never fails, so there is no `Err` to return).
    ///
    /// rf#1316 round 4 — the required invariant: the audio face's
    /// teardown/hand-back must COMPLETE before the control face's
    /// retirement becomes visible to the UI thread. `deactivate_audio`
    /// already ran inside [`InstanceEntry::teardown_command_side`] for
    /// an `Activated` instance; `Drop` is the fallback that returns a
    /// still-armed processor (a mid-`Activate` retire) into the
    /// adapter's shared hand-off cell the control face's `Drop`
    /// collects. Dropping the audio `Box` here — before `RetireControl`
    /// is even queued — makes that hand-back synchronous and ordered,
    /// not a scheduling race the UI thread could win.
    ///
    /// Hooks run under `guarded`, but hand-back and inline control Drop do
    /// not: a destructor panic on the command thread is fail-stop and
    /// must not synthesize success. UI death is a separate path, with an
    /// Ipc reply for unconfirmed retirement when output is still possible.
    fn teardown_instance(&mut self, instance: u32) {
        let Some(mut entry) = self.instances.remove(&instance) else {
            return;
        };
        entry.capture_issuer.invalidate();
        let needs_deactivate_control = entry.teardown_command_side();
        drop(entry.audio);
        let control = entry.control.take();
        let retire = self.retire_control_face(instance, control, needs_deactivate_control);
        // rf#1316 round 6/7/8: the handle is gone — answer everything
        // it still owed rather than dropping replies silently.
        // Commands held behind the last in-flight op never ran, so
        // each gets the defined `InvalidHandle` (destroy is terminal —
        // not-yet-started work does not run). Every deferred
        // `DestroyInstance` gets its `Ok` only once teardown *fully*
        // finished — and "fully" now includes the UI half: when
        // `retire_control_face` queued a `RetireControl` its
        // `RetireDone` ack has not landed yet, so the seqs park in
        // `pending_retires` under the retire's unique token for
        // `retire_done` to answer; an inline/no-face retire
        // ([`RetireOutcome::Complete`]) means the whole teardown
        // already ran and the seqs answer `Ok` now. An undeliverable
        // retire ([`RetireOutcome::Undeliverable`]) means UI-side
        // teardown can never run — the face was leaked with the pump
        // already dead — so the seqs take the same defined error an
        // unacked retire gets on an exit path, never a false `Ok`.
        // Both ride `ready_replies` because teardown yields several
        // replies at once, more than one `Reply` per bookkeeping step.
        for held in entry.held_control.drain(..) {
            self.ready_replies.push_back(Message::Reply {
                seq: held.seq,
                instance,
                result: Err(HostError::InvalidHandle),
            });
        }
        self.finish_destroy(instance, retire, entry.pending_destroy_seqs);
        // rf#1316 round 4: `pending_control` is deliberately NOT purged.
        // An op still marshaled for this instance keeps its
        // `PendingControl` so its `ControlReply` can still answer the
        // accepted command — `control_reply` finds the entry gone and
        // replies the defined `InvalidHandle` rather than dropping the
        // reply silently. Entries for wedged marshals leak with the
        // rest of the instance, exactly the wedge contract's defined
        // leak.
    }

    /// `BlockIn`: resolve the instance and run its block. An
    /// unregistered handle is a defined `Err(InvalidHandle)` — the
    /// flagged `Reply` the host's block-in-flight map answers with.
    fn process_block(&mut self, instance: u32, seq: u64) -> Result<ProcessResult, HostError> {
        let events_scratch = &mut self.events_scratch;
        match self.instances.get_mut(&instance) {
            // Do not run blocks against a face awaiting teardown.
            Some(entry) if entry.destroy_pending => Err(HostError::InvalidHandle),
            #[cfg(any(windows, target_os = "linux"))]
            Some(entry)
                if entry.state_operation_pending
                    && entry.lifecycle.state() == LifecycleState::Processing =>
            {
                // No process hook or input event was delivered for this
                // doorbell; the host completes its slot with typed fallback.
                Err(HostError::StateOperationInProgress)
            }
            Some(entry) => entry.process_block(seq, events_scratch),
            None => Err(HostError::InvalidHandle),
        }
    }

    /// Best-effort lifecycle normalization of every live instance
    /// before exit (`Shutdown` / stdin EOF / fatal error) — teardown
    /// never fails, so sibling instances are normalized even when one
    /// plugin's hooks panic.
    ///
    /// rf#1316 round 6/7/8 — quiescence is *answered*, not bypassed,
    /// and every generated reply is queued for the exit path's flush
    /// *before* any unbounded wait runs. `Shutdown` is a defined
    /// completion, not a silent drop: every command the child accepted
    /// but never finished gets an explicit error reply before the exit
    /// path unwinds. Commands still held behind an in-flight op never
    /// ran, so each is cancelled with `InvalidHandle`; a deferred
    /// `DestroyInstance` answers `Ok` only when its retire observably
    /// completed inline ([`RetireOutcome::Complete`]) — a queued or
    /// undeliverable retire means teardown was still in flight (or
    /// unachievable) when the process exited, so its seqs get the
    /// defined `Err(Ipc)` instead of a false `Ok`, including seqs
    /// parked in `pending_retires` whose `RetireDone` ack can no
    /// longer be awaited; and each still-marshaled op in
    /// `pending_control` — whose hook may be running on the UI thread
    /// or wedged — is failed with `InvalidHandle` since its
    /// bookkeeping can never run against a torn-down entry. The
    /// replies ride `ready_replies`, which every exit path flushes
    /// *before* `shutdown_gui` joins the UI thread, so a wedged UI
    /// pump can never hold generated replies unwritten (rf#1316 round
    /// 7). EOF and fatal paths share this, so the only replies that
    /// can still drop are ones the host never gave us time to send (a
    /// wedged `control_reply` whose `Reply` was never produced) — the
    /// defined wedge contract, not an orphan.
    fn normalize_all(&mut self) {
        // Take the registry out so `self` stays usable for the GUI
        // seam while each entry tears down — the entries are owned
        // locals now and drop at the end of their iteration.
        let entries: Vec<(u32, InstanceEntry)> =
            std::mem::take(&mut self.instances).into_iter().collect();
        for (instance, mut entry) in entries {
            entry.capture_issuer.invalidate();
            #[cfg(target_os = "linux")]
            if entry.control.is_none() {
                for held in entry.held_control.drain(..) {
                    self.ready_replies.push_back(Message::Reply {
                        seq: held.seq,
                        instance,
                        result: Err(HostError::InvalidHandle),
                    });
                }
                let destroys = std::mem::take(&mut entry.pending_destroy_seqs);
                self.finish_destroy(instance, RetireOutcome::Undeliverable, destroys);
                self.exit_entries.push((instance, entry));
                continue;
            }
            let needs_deactivate_control = entry.teardown_command_side();
            // Same ordering invariant as `teardown_instance`: the audio
            // face's teardown/hand-back completes before the control
            // face's retirement reaches the UI thread.
            drop(entry.audio);
            let control = entry.control.take();
            let retire = self.retire_control_face(instance, control, needs_deactivate_control);
            // rf#1316 round 6/7/8: answer what the handle still owed —
            // held commands cancelled, deferred destroys answered by
            // what the retire observably achieved. `Queued` seqs park
            // in `pending_retires` like the live path and the drain
            // below converts them to the defined error — no `RetireDone`
            // will be read on an exit path. `Complete` means teardown
            // already finished inline, so `Ok` is honest; `Undeliverable`
            // means UI-side teardown can never run, so `Err(Ipc)` —
            // never a false `Ok` for teardown the process could not
            // confirm.
            for held in entry.held_control.drain(..) {
                self.ready_replies.push_back(Message::Reply {
                    seq: held.seq,
                    instance,
                    result: Err(HostError::InvalidHandle),
                });
            }
            self.finish_destroy(instance, retire, entry.pending_destroy_seqs);
            // `entry`'s remaining fields drop here: the segment and
            // descriptor release on the command thread.
        }
        // Still-marshaled ops: their hooks may be running on the UI
        // thread (or wedged), but the child is exiting and no entry
        // remains for `finish_control` — fail each with a defined
        // `InvalidHandle` rather than dropping the reply silently. The
        // pending bookkeeping is consumed here so nothing outlives the
        // runner.
        let orphaned: Vec<PendingControl> = self
            .pending_control
            .drain()
            .map(|(_, pending)| pending)
            .collect();
        for pending in orphaned {
            let Some((seq, _)) = pending.command else {
                continue;
            };
            self.ready_replies.push_back(Message::Reply {
                seq,
                instance: pending.instance,
                result: Err(HostError::InvalidHandle),
            });
        }
        // Deferred destroys whose `RetireDone` ack never landed before
        // the exit path — the defined `Err(Ipc)`, never `Ok`: the ack
        // can no longer be awaited, so UI-side teardown is unconfirmed
        // at reply time and the destroy contract forbids claiming it
        // finished (rf#1316 round 8). This covers seqs parked by live
        // teardowns *and* the `Queued` retires `normalize_all` just
        // dispatched above.
        for (instance, seqs) in std::mem::take(&mut self.pending_retires).into_values() {
            self.finish_destroy(instance, RetireOutcome::Undeliverable, seqs);
        }
        // rf#1316 round 7: the UI thread's drain+join deliberately does
        // NOT happen here — `normalize_all` only *generates* replies.
        // The serve loop flushes `ready_replies` first, then calls
        // `shutdown_gui`, so this unbounded wait can never hold
        // generated replies unwritten behind a wedged pump.
    }

    /// Retires `instance`'s control face on its owning thread after
    /// [`InstanceEntry::teardown_command_side`] ran the audio half and
    /// the audio `Box` dropped (its teardown/hand-back). The caller
    /// passes the owned `control` face directly so the ordering is
    /// fixed by construction, not by which field of `entry` drops
    /// first. `needs_deactivate_control` says the instance had
    /// activated, so the control half of `deactivate` still owes the
    /// face.
    ///
    /// Windows with a live UI thread hands the owned `Box` to
    /// [`gui::Ui::retire_control`] — the request queues FIFO behind
    /// every earlier marshal for the instance, so the face's `Drop`
    /// (and its `deactivate_control`/`close_gui`) runs only after all
    /// outstanding `SendControlPtr` borrows complete: teardown/drop is
    /// impossible while UI-thread use is outstanding, by construction.
    /// A wedged earlier marshal holds the retire (and the face)
    /// forever — the defined leak the wedge contract accepts.
    ///
    /// Linux's transferred seat is retired on its registry owner and
    /// also must acknowledge. A dormant/untransferred control face or
    /// a platform without a separate owner can be retired inline.
    ///
    /// Returns [`RetireOutcome::Queued`] only when the retire was
    /// queued on the UI thread and a `LoopMsg::RetireDone`
    /// acknowledgement for that exact retire is therefore still owed —
    /// the deferred `DestroyInstance` reply waits on it (rf#1316 round
    /// 7). [`RetireOutcome::Complete`] means teardown observably
    /// finished (inline retire, no face) and destroy replies may
    /// answer `Ok` immediately. [`RetireOutcome::Undeliverable`] means
    /// the send failed and the face was deliberately leaked rather
    /// than dropped on the wrong thread — UI-side teardown is
    /// unachievable because the UI thread is already dead (`UiDied`
    /// is inbound), the opposite of "already finished", so destroy
    /// replies take the same defined-error path as an unacked retire
    /// on an exit path (rf#1316 round 8).
    #[cfg_attr(
        not(any(windows, target_os = "linux")),
        expect(
            clippy::unused_self,
            reason = "Deferred retire IDs are allocated by this runner."
        )
    )]
    fn retire_control_face(
        &mut self,
        #[cfg_attr(
            not(any(windows, target_os = "linux")),
            expect(
                unused_variables,
                reason = "Only deferred owners schedule per-instance retirement."
            )
        )]
        instance: u32,
        control: Option<Box<dyn ErasedControlPlugin>>,
        needs_deactivate_control: bool,
    ) -> RetireOutcome {
        #[cfg(target_os = "linux")]
        if control.is_none() {
            let Some(owner) = self.linux_owner.as_ref() else {
                return RetireOutcome::Undeliverable;
            };
            let retire_id = self.next_retire_id;
            self.next_retire_id = retire_id.wrapping_add(1);
            return if owner.retire(instance, needs_deactivate_control, retire_id) {
                RetireOutcome::Queued(retire_id)
            } else {
                RetireOutcome::Undeliverable
            };
        }
        let Some(mut control) = control else {
            return RetireOutcome::Complete;
        };
        #[cfg(windows)]
        if let Some(ui) = self.gui.as_ref() {
            let retire_id = self.next_retire_id;
            self.next_retire_id = self.next_retire_id.wrapping_add(1);
            return if ui.retire_control(instance, control, needs_deactivate_control, retire_id) {
                RetireOutcome::Queued(retire_id)
            } else {
                RetireOutcome::Undeliverable
            };
        }
        if needs_deactivate_control {
            let _ = guarded(&mut *control, ErasedControlPlugin::deactivate_control);
        }
        drop(control);
        RetireOutcome::Complete
    }

    /// A `LoopMsg::RetireDone` landed: the retire's control face
    /// observably finished its UI-thread teardown, so every
    /// `DestroyInstance` `seq` parked under its unique `retire_id`
    /// token now gets its `Ok` — the destroy reply is emitted only
    /// after BOTH halves of teardown completed, which is what keeps a
    /// wedged retire's command outstanding for the parent's
    /// `command_timeout` → kill convergence instead of answering `Ok`
    /// into a permanently blocked control plane (rf#1316 round 7).
    /// Keying by the token — never the instance id — means a stale ack
    /// for an earlier retire of a reused instance id releases nothing.
    /// Replies ride `ready_replies` — one ack can release several
    /// deferred destroy seqs. An ack matching nothing parked is stale
    /// (a duplicate or post-`normalize_all` straggler) and is ignored.
    #[cfg(any(windows, target_os = "linux", test))]
    fn retire_done(&mut self, retire_id: u64) {
        let Some((instance, seqs)) = self.pending_retires.remove(&retire_id) else {
            return;
        };
        self.finish_destroy(instance, RetireOutcome::Complete, seqs);
    }

    /// Drains the UI thread — every remaining container is destroyed —
    /// then joins it. Called by the serve loop's `shutdown_gui` on
    /// every exit path, *after* `flush_ready_replies` has written every
    /// generated reply, so this unbounded wait can never hold replies
    /// unwritten behind a wedged pump (rf#1316 round 7); a wedged UI
    /// thread never returns from here — the wedged-join specification:
    /// the child stays put for the parent to kill. A no-op off Windows
    /// and when no GUI verb ever spawned the thread.
    #[cfg(windows)]
    fn shutdown_gui(&mut self) {
        if let Some(ui) = self.gui.take() {
            ui.shutdown();
        }
    }

    #[cfg(target_os = "linux")]
    fn shutdown_gui(&mut self) -> bool {
        let Some(owner) = self.linux_owner.take() else {
            return self.exit_entries.is_empty();
        };
        // Reply cancellation has been flushed before this exit-only
        // wait. No StopProcessing/deactivation may race an outstanding
        // state hook. A wedged owner never acknowledges the barrier;
        // the parent must kill as on the Windows wedged join path.
        let mut clean = owner.barrier();
        if clean {
            for (instance, mut entry) in self.exit_entries.drain(..) {
                let needs_deactivate = entry.teardown_command_side();
                drop(entry.audio);
                let retire_id = self.next_retire_id;
                self.next_retire_id = retire_id.wrapping_add(1);
                clean &= owner.retire(instance, needs_deactivate, retire_id);
            }
        } else {
            // The owner died unexpectedly. No successful teardown can
            // be claimed, and calling audio ABI hooks on unknown shared
            // state is unsafe. Process termination reclaims these faces.
            for (_, entry) in self.exit_entries.drain(..) {
                std::mem::forget(entry.audio);
            }
        }
        owner.shutdown() && clean
    }
}

impl RunnerCore for Runner {
    fn owner_deadline(&mut self, now: Instant) -> Option<Instant> {
        self.service_due(now)
    }
    fn dispatch(&mut self, seq: u64, instance: u32, command: WireCommand) -> DispatchOutcome {
        Runner::dispatch(self, seq, instance, command)
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn control_reply(
        &mut self,
        reply_id: u64,
        result: Result<ControlResult, HostError>,
    ) -> Option<Message> {
        Runner::control_reply(self, reply_id, result)
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn adopt_loop_tx(&mut self, tx: mpsc::Sender<LoopMsg>) {
        self.gui_reply_tx = Some(tx);
    }

    fn poll_ready_reply(&mut self) -> Option<Message> {
        self.ready_replies.pop_front()
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn retire_done(&mut self, retire_id: u64) {
        Runner::retire_done(self, retire_id);
    }

    #[cfg(windows)]
    fn shutdown_gui(&mut self) -> bool {
        Runner::shutdown_gui(self);
        true
    }

    #[cfg(target_os = "linux")]
    fn shutdown_gui(&mut self) -> bool {
        Runner::shutdown_gui(self)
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
fn static_parameter_rows(plugin: &dyn ErasedControlPlugin) -> Vec<ParamInfoOwned> {
    plugin.params().iter().map(ParamInfoOwned::from).collect()
}

/// One marshaled control request — the wire `command` plus the
/// runner-minted capture `context` the command alone cannot carry
/// (the context is issued child-side by [`StateCaptureIssuer`], not
/// decoded from the wire). Sent to the UI thread on Windows, or run
/// inline on the command thread off Windows.
pub(crate) struct ControlRequest {
    /// The wire command being serviced.
    pub command: WireCommand,
    /// The minted capture context for `BeginStateCapture` and
    /// `CaptureState::Agreed`; `None` for every other op.
    pub context: Option<StateCaptureContext>,
}

/// Runs one non-GUI control command against the control face and
/// produces its [`ControlResult`]. This is the single dispatch both
/// control executors share: the Windows UI thread (via the marshal
/// seam) and the non-Windows command thread (inline — with no UI
/// thread there is no concurrency, so the face is simply called on the
/// spot). GUI verbs never reach here — they need the surface map and
/// go through `gui::run_verb` instead.
///
/// Every plugin call runs under [`guarded`]: a panic maps to
/// `HostError::PluginFailed` inside the variant's verdict, never a
/// process kill. The function itself is total over the control
/// command set — an unexpected variant (a runner-level or audio-face
/// command that should never marshal) is the defined `Unsupported`.
pub(crate) fn run_control_on_face(
    control: &mut (dyn ErasedControlPlugin + 'static),
    request: &ControlRequest,
) -> Result<ControlResult, HostError> {
    match &request.command {
        WireCommand::Initialize => {
            let init = guarded(control, ErasedControlPlugin::init).and_then(|inner| inner);
            // The post-attach scan rides the same marshal so the whole
            // `Initialize` is one UI-thread round-trip: enumerate, and
            // on `Unsupported` fall back to the static `params()` table
            // exactly as `scan_initial_parameters` did.
            let scan = if init.is_ok() {
                Some(
                    match guarded(control, ErasedControlPlugin::enumerate_parameters)
                        .and_then(|inner| inner)
                    {
                        Ok(rows) => Ok(rows),
                        Err(HostError::Unsupported) => Ok(static_parameter_rows(control)),
                        Err(error) => Err(error),
                    },
                )
            } else {
                None
            };
            let service = if init.is_ok() {
                guarded(control, ErasedControlPlugin::service_token)??
            } else {
                None
            };
            Ok(ControlResult::Initialized {
                init,
                scan,
                service,
            })
        }
        WireCommand::Activate { config } => Ok(ControlResult::Prepared(
            guarded(control, |plugin| {
                plugin.prepare_control(config).map_err(HostError::Prepare)
            })
            .and_then(|inner| inner),
        )),
        WireCommand::Deactivate => Ok(ControlResult::Deactivated(
            guarded(control, ErasedControlPlugin::deactivate_control).and_then(|inner| inner),
        )),
        WireCommand::SaveState => Ok(ControlResult::StateBytes(
            guarded(control, ErasedControlPlugin::save_state).and_then(|inner| inner),
        )),
        WireCommand::RestoreState { bytes } => Ok(ControlResult::Restored(
            guarded(control, |plugin| plugin.restore_state(bytes)).and_then(|inner| inner),
        )),
        WireCommand::BeginStateCapture => {
            let context = request.context.ok_or(HostError::Ipc)?;
            // Capability gate first (same order as the synchronous
            // path): an undeclared agreement is `Unsupported` before
            // the plugin's begin hook runs.
            let capability = guarded(control, |plugin| plugin.state_capture_capability())?;
            if capability.agreement != StateCaptureAgreementCapability::Declared {
                return Ok(ControlResult::CaptureBegan(Err(HostError::Unsupported)));
            }
            Ok(ControlResult::CaptureBegan(
                guarded(control, |plugin| plugin.begin_state_capture(context))
                    .and_then(|inner| inner),
            ))
        }
        WireCommand::CaptureState { mode } => match mode {
            StateCaptureMode::AdHoc => Ok(ControlResult::StateBytes(
                guarded(control, ErasedControlPlugin::save_state).and_then(|inner| inner),
            )),
            StateCaptureMode::Agreed { .. } => {
                let context = request.context.ok_or(HostError::Ipc)?;
                let capability = guarded(control, |plugin| plugin.state_capture_capability())?;
                if capability.agreement != StateCaptureAgreementCapability::Declared {
                    return Ok(ControlResult::CaptureAgreed(Err(HostError::Unsupported)));
                }
                Ok(ControlResult::CaptureAgreed(
                    guarded(control, |plugin| {
                        plugin.capture_state_with_agreement(context)
                    })
                    .and_then(|inner| inner),
                ))
            }
            _ => Err(HostError::Unsupported),
        },
        WireCommand::QueryDeclaredTail => Ok(ControlResult::Tail(
            guarded(control, ErasedControlPlugin::query_live_declared_tail).and_then(|inner| inner),
        )),
        WireCommand::ReenumerateParameters => Ok(ControlResult::Enumerated(
            guarded(control, ErasedControlPlugin::enumerate_parameters).and_then(|inner| inner),
        )),
        WireCommand::DrainDirtyNotices => {
            let mut batch = Vec::new();
            guarded(control, |plugin| plugin.drain_dirty_notices(&mut batch))?;
            Ok(ControlResult::DirtyDrained(Ok(batch)))
        }
        WireCommand::DrainParamNotices => {
            let mut batch = Vec::new();
            guarded(control, |plugin| plugin.drain_param_notices(&mut batch))?;
            Ok(ControlResult::ParamDrained(Ok(batch)))
        }
        // GUI verbs are dispatched to `gui::run_verb` (they need the
        // surface map); audio-face and runner-level commands never
        // marshal. Anything else reaching the control face is a
        // defined `Unsupported`, never a panic.
        _ => Err(HostError::Unsupported),
    }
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

/// What [`InstanceEntry::dispatch`] resolved an instance-scoped
/// command to. Commands that reach the plugin's control/editor face
/// come back as [`EntryDispatch::Control`] carrying the request to run
/// there plus the [`PendingOp`] the runner stores for completion —
/// the runner then either marshals it to the UI thread (Windows) or
/// runs it inline on the command thread (elsewhere, where no UI
/// thread exists to race) and finishes via
/// [`InstanceEntry::finish_control`]. Everything else is an immediate
/// `Answer`.
enum EntryDispatch {
    /// Answer now — command-side-only work or a validation rejection.
    Answer(Result<WireReply, HostError>),
    /// Run `request` on the control face, then `finish_control(op, result)`.
    Control {
        /// The marshaled control request.
        request: ControlRequest,
        /// The completion bookkeeping the runner stores.
        op: PendingOp,
    },
}

impl InstanceEntry {
    /// Dispatches one instance-scoped `wire::Command`, mirroring the
    /// L0 `InProcessHost` semantics across the two-domain split:
    /// control/editor verbs produce [`EntryDispatch::Control`] for the
    /// runner to run on the control face, while audio-face and
    /// bookkeeping verbs answer inline on the command thread. Plugin
    /// hooks run under `catch_unwind`: a panic becomes
    /// `Err(HostError::PluginFailed)` and never kills the child.
    fn dispatch(&mut self, command: WireCommand) -> EntryDispatch {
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
            // ---- control-face commands → marshal / inline ----
            WireCommand::Initialize => self.prep_initialize(),
            WireCommand::Activate { config } => self.prep_activate(config),
            WireCommand::Deactivate => self.prep_deactivate(),
            WireCommand::SaveState => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::SaveState,
                    context: None,
                },
                op: PendingOp::SaveState,
            },
            WireCommand::RestoreState { bytes } => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::RestoreState { bytes },
                    context: None,
                },
                op: PendingOp::RestoreState,
            },
            WireCommand::BeginStateCapture => self.prep_begin_capture(),
            WireCommand::CaptureState { mode } => self.prep_capture_state(mode),
            WireCommand::QueryDeclaredTail => match self.lifecycle.state() {
                LifecycleState::Activated => EntryDispatch::Control {
                    request: ControlRequest {
                        command: WireCommand::QueryDeclaredTail,
                        context: None,
                    },
                    op: PendingOp::QueryDeclaredTail,
                },
                // With a live processing leg the host cannot promise that the
                // last block is quiescent. StopProcessing before final lookup;
                // Deactivate would retire the generation we need to compare.
                _ => EntryDispatch::Answer(Ok(WireReply::DeclaredTail(
                    ruviform_plugin_core::DeclaredTail::Unavailable,
                ))),
            },
            WireCommand::ReenumerateParameters => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::ReenumerateParameters,
                    context: None,
                },
                op: PendingOp::ReenumerateParameters,
            },
            WireCommand::DrainDirtyNotices => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::DrainDirtyNotices,
                    context: None,
                },
                op: PendingOp::DrainDirtyNotices,
            },
            WireCommand::DrainParamNotices => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::DrainParamNotices,
                    context: None,
                },
                op: PendingOp::DrainParamNotices,
            },
            // ---- audio-face + bookkeeping → command thread ----
            WireCommand::StartProcessing => EntryDispatch::Answer(self.start_processing()),
            WireCommand::StopProcessing => EntryDispatch::Answer(self.stop_processing()),
            WireCommand::DrainOutputReports => EntryDispatch::Answer(self.drain_output_reports()),
            WireCommand::QueryEventLoss => EntryDispatch::Answer(
                guarded(&mut *self.audio, ErasedAudioPlugin::event_loss_stats)
                    .map(WireReply::EventLoss),
            ),
            WireCommand::QueryProvenance => EntryDispatch::Answer(Ok(WireReply::Provenance {
                provenance: Box::new(self.provenance()),
            })),
            WireCommand::GetParameterSnapshot => {
                EntryDispatch::Answer(Ok(WireReply::ParameterSnapshot {
                    status: self.parameter_tracker.status().clone(),
                }))
            }
            // `#[non_exhaustive]` — the wire-v3 video verbs are the
            // cross-kind defined rejection on an audio entry, as is
            // any verb a later WIRE_VERSION adds. The wire-v6 GUI
            // family never reaches here — `Runner::dispatch`
            // intercepts it for the marshal leg first.
            _ => EntryDispatch::Answer(Err(HostError::Unsupported)),
        }
    }

    /// `Initialize` prep: lifecycle validation only — the `init` hook,
    /// the post-attach scan and the lifecycle commit all defer to
    /// [`Self::finish_control`] so the whole verb is one control-face
    /// round-trip.
    fn prep_initialize(&mut self) -> EntryDispatch {
        if let Err(error) = self
            .lifecycle
            .state()
            .transition(LifecycleEvent::Initialize)
            .map_err(HostError::Lifecycle)
        {
            return EntryDispatch::Answer(Err(error));
        }
        EntryDispatch::Control {
            request: ControlRequest {
                command: WireCommand::Initialize,
                context: None,
            },
            op: PendingOp::Initialize,
        }
    }

    /// `Activate` prep: lifecycle validation and the wire-ceiling
    /// bound-check run command-side; `prepare_control` (control face)
    /// then `prepare_audio` (audio face) complete in
    /// [`Self::finish_control`].
    fn prep_activate(&mut self, config: ProcessConfig) -> EntryDispatch {
        if let Err(error) = self
            .lifecycle
            .state()
            .transition(LifecycleEvent::Activate)
            .map_err(HostError::Lifecycle)
        {
            return EntryDispatch::Answer(Err(error));
        }
        if config.max_frames() > wire::WIRE_MAX_FRAMES {
            let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
            return EntryDispatch::Answer(Err(HostError::Prepare(PrepareError::UnsupportedConfig)));
        }
        EntryDispatch::Control {
            request: ControlRequest {
                command: WireCommand::Activate { config },
                context: None,
            },
            op: PendingOp::Activate { config },
        }
    }

    /// `Deactivate` prep: lifecycle validation, then the audio half
    /// (`deactivate_audio`) runs command-side *before* the control
    /// marshal — the same order [`FacesPlugin`](ruviform_plugin_core)
    /// `deactivate` uses, so a processor hand-back the control half
    /// collects is already staged. A failure here skips the marshal
    /// exactly as the combined hook short-circuited.
    fn prep_deactivate(&mut self) -> EntryDispatch {
        if let Err(error) = self
            .lifecycle
            .state()
            .transition(LifecycleEvent::Deactivate)
            .map_err(HostError::Lifecycle)
        {
            return EntryDispatch::Answer(Err(error));
        }
        if let Err(error) =
            guarded(&mut *self.audio, ErasedAudioPlugin::deactivate_audio).and_then(|inner| inner)
        {
            return EntryDispatch::Answer(Err(error));
        }
        EntryDispatch::Control {
            request: ControlRequest {
                command: WireCommand::Deactivate,
                context: None,
            },
            op: PendingOp::Deactivate,
        }
    }

    /// `BeginStateCapture` prep: mint the candidate token command-side
    /// (the issuer's stable-boundary check stays here); the capability
    /// gate and the plugin's `begin_state_capture` run on the control
    /// face. A later failure invalidates the candidate in
    /// [`Self::finish_control`], matching the synchronous path's
    /// mint-then-acknowledge order closely enough — the only
    /// difference is a token minted-then-invalidated vs never minted,
    /// which is unobservable (tokens are opaque and single-use).
    fn prep_begin_capture(&mut self) -> EntryDispatch {
        match self.capture_issuer.begin(self.lifecycle.state()) {
            Ok(context) => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::BeginStateCapture,
                    context: Some(context),
                },
                op: PendingOp::BeginStateCapture { context },
            },
            Err(error) => EntryDispatch::Answer(Err(error)),
        }
    }

    /// `CaptureState` prep: `AdHoc` needs no issuer work; `Agreed`
    /// consumes the single-use token command-side *before* the marshal
    /// (the plugin must never see an unconsumed token), exactly as the
    /// synchronous path did. `boundary` is the lifecycle read at
    /// dispatch — the provenance boundary the deferred reply reports.
    fn prep_capture_state(&mut self, mode: StateCaptureMode) -> EntryDispatch {
        let boundary = self.lifecycle.state();
        match mode {
            StateCaptureMode::AdHoc => EntryDispatch::Control {
                request: ControlRequest {
                    command: WireCommand::CaptureState { mode },
                    context: None,
                },
                op: PendingOp::CaptureAdHoc { boundary },
            },
            StateCaptureMode::Agreed { token } => {
                match self.capture_issuer.take_for_capture(token, boundary) {
                    Ok(context) => EntryDispatch::Control {
                        request: ControlRequest {
                            command: WireCommand::CaptureState { mode },
                            context: Some(context),
                        },
                        op: PendingOp::CaptureAgreed { token, boundary },
                    },
                    Err(error) => EntryDispatch::Answer(Err(error)),
                }
            }
            _ => EntryDispatch::Answer(Err(HostError::Unsupported)),
        }
    }

    /// The completion half of a marshaled control op: applies the
    /// per-op bookkeeping the synchronous dispatch did inline —
    /// lifecycle commits/failures, the parameter tracker, the capture
    /// issuer, the notice backlogs, and the audio half of
    /// `Activate`/`Deactivate` — then produces the `WireReply` the
    /// serve loop writes. `result` is the control face's
    /// [`ControlResult`]; an outer `Err` is a marshal-level fault that
    /// [`Self::finish_control_error`] maps onto the op's failure path.
    #[expect(clippy::too_many_lines)]
    fn finish_control(
        &mut self,
        op: PendingOp,
        result: Result<ControlResult, HostError>,
    ) -> Result<WireReply, HostError> {
        let result = match result {
            Ok(result) => result,
            Err(error) => return self.finish_control_error(op, error),
        };
        match (op, result) {
            #[cfg(windows)]
            (PendingOp::Gui { closing }, ControlResult::Reply(result)) => {
                match result.as_ref().ok() {
                    Some(WireReply::Opened { gui, .. }) => self.gui_handle = Some(*gui),
                    Some(WireReply::Ok) if closing => self.gui_handle = None,
                    _ if matches!(result, Err(HostError::WindowLost)) => self.gui_handle = None,
                    _ => {}
                }
                result
            }
            (
                PendingOp::Initialize,
                ControlResult::Initialized {
                    init,
                    scan,
                    service,
                },
            ) => match init {
                Ok(()) => {
                    self.lifecycle
                        .transition(LifecycleEvent::Initialize)
                        .map_err(HostError::Lifecycle)?;
                    self.service = service;
                    if let Some(scan) = scan {
                        let scan = match scan {
                            Ok(rows) => ParameterScanResult::Complete(rows),
                            Err(_) => ParameterScanResult::Failed,
                        };
                        let _ = self.parameter_tracker.apply_scan(scan);
                    }
                    Ok(WireReply::Ok)
                }
                Err(error) => {
                    let _ = self.lifecycle.transition(LifecycleEvent::InitFailed);
                    Err(error)
                }
            },
            (PendingOp::Activate { config }, ControlResult::Prepared(prepared)) => {
                match prepared {
                    Ok(()) => {
                        // Phase-2: the audio half runs command-side now
                        // that `prepare_control` succeeded — the same
                        // order `FacesPlugin::prepare` uses.
                        let context = &mut self.context;
                        match guarded(&mut *self.audio, |audio| {
                            audio.prepare_audio(&config, context)
                        }) {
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
                    Err(error) => {
                        let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                        Err(error)
                    }
                }
            }
            (PendingOp::Deactivate, ControlResult::Deactivated(deactivated)) => match deactivated {
                Ok(()) => {
                    self.lifecycle
                        .transition(LifecycleEvent::Deactivate)
                        .map_err(HostError::Lifecycle)?;
                    self.activated_max_frames = None;
                    Ok(WireReply::Ok)
                }
                // A control-half failure leaves the lifecycle
                // uncommitted — the synchronous path did the same.
                Err(error) => Err(error),
            },
            (PendingOp::SaveState, ControlResult::StateBytes(bytes)) => {
                bytes.map(|bytes| WireReply::State { bytes })
            }
            (PendingOp::RestoreState, ControlResult::Restored(restored)) => {
                restored.map(|()| WireReply::Ok)
            }
            (PendingOp::BeginStateCapture { context }, ControlResult::CaptureBegan(began)) => {
                match began {
                    Ok(()) => Ok(WireReply::StateCaptureAgreement { context }),
                    Err(error) => {
                        self.capture_issuer.invalidate();
                        Err(error)
                    }
                }
            }
            (PendingOp::CaptureAdHoc { boundary }, ControlResult::StateBytes(bytes)) => {
                let bytes = bytes?;
                Ok(WireReply::CapturedState {
                    outcome: StateCaptureOutcome {
                        bytes,
                        provenance: capture_provenance(boundary),
                    },
                })
            }
            (
                PendingOp::CaptureAgreed {
                    token, boundary, ..
                },
                ControlResult::CaptureAgreed(response),
            ) => {
                let response = response?;
                if response.token != token {
                    return Err(HostError::PluginFailed);
                }
                Ok(WireReply::CapturedState {
                    outcome: StateCaptureOutcome {
                        bytes: response.bytes,
                        provenance: StateCaptureProvenance::VerifiedAgreement {
                            token,
                            lifecycle: boundary,
                        },
                    },
                })
            }
            (PendingOp::QueryDeclaredTail, ControlResult::Tail(result)) => {
                result.map(WireReply::DeclaredTail)
            }
            (PendingOp::ReenumerateParameters, ControlResult::Enumerated(rows)) => {
                let rows = rows?;
                self.parameter_tracker
                    .apply_scan(ParameterScanResult::Complete(rows))
                    .map_err(|_| HostError::PluginFailed)?;
                Ok(WireReply::ParameterSnapshot {
                    status: self.parameter_tracker.status().clone(),
                })
            }
            (PendingOp::DrainDirtyNotices, ControlResult::DirtyDrained(drained)) => {
                let batch = drained?;
                self.dirty_backlog.extend(batch);
                let take = self
                    .dirty_backlog
                    .len()
                    .min(wire::WIRE_MAX_DIRTY_NOTICES as usize);
                let notices: Vec<DirtyNotice> = self.dirty_backlog.drain(..take).collect();
                Ok(WireReply::DirtyNotices { notices })
            }
            (PendingOp::DrainParamNotices, ControlResult::ParamDrained(drained)) => {
                let batch = drained?;
                invalidate_for_param_notices(&mut self.parameter_tracker, &batch);
                self.param_backlog.extend(batch);
                let take = self
                    .param_backlog
                    .len()
                    .min(wire::WIRE_MAX_PARAM_NOTICES as usize);
                let notices: Vec<ParamNotice> = self.param_backlog.drain(..take).collect();
                Ok(WireReply::ParamNotices { notices })
            }
            // An op/result mismatch is internal drift — the defined
            // `Ipc` vocabulary, never a panic.
            _ => Err(HostError::Ipc),
        }
    }

    /// The failure half of [`Self::finish_control`] for a marshal-level
    /// `Err` (the control-face call faulted before producing a
    /// verdict). Each op maps it onto the same bookkeeping its
    /// synchronous hook-error path took.
    fn finish_control_error(
        &mut self,
        op: PendingOp,
        error: HostError,
    ) -> Result<WireReply, HostError> {
        match op {
            PendingOp::Initialize => {
                let _ = self.lifecycle.transition(LifecycleEvent::InitFailed);
                Err(error)
            }
            PendingOp::Activate { .. } => {
                let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                Err(error)
            }
            PendingOp::BeginStateCapture { .. } => {
                self.capture_issuer.invalidate();
                Err(error)
            }
            _ => Err(error),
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

    /// `StartProcessing` (audio face): commit first; a hook failure
    /// rolls back to `Activated`.
    fn start_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StartProcessing)
            .map_err(HostError::Lifecycle)?;
        match guarded(&mut *self.audio, ErasedAudioPlugin::start_processing).and_then(|inner| inner)
        {
            Ok(()) => Ok(WireReply::Ok),
            Err(error) => {
                let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
                Err(error)
            }
        }
    }

    /// `StopProcessing` (audio face): commit first — a hook failure is
    /// advisory (the lifecycle has already left `Processing`).
    fn stop_processing(&mut self) -> Result<WireReply, HostError> {
        self.lifecycle
            .transition(LifecycleEvent::StopProcessing)
            .map_err(HostError::Lifecycle)?;
        guarded(&mut *self.audio, ErasedAudioPlugin::stop_processing).and_then(|inner| inner)?;
        Ok(WireReply::Ok)
    }

    /// `DrainOutputReports` (wire v4, Issue #253, audio face): pull the
    /// plugin's since-last-drain reports into the entry backlog, then
    /// answer the oldest `WIRE_MAX_EVENTS` — producer order preserved,
    /// the remainder stays queued. Lifecycle-ungated: the report
    /// buffer is plugin state, matching the L0 drain.
    fn drain_output_reports(&mut self) -> Result<WireReply, HostError> {
        guarded(&mut *self.audio, |audio| {
            audio.drain_output_reports(&mut self.report_backlog);
        })?;
        let take = self
            .report_backlog
            .len()
            .min(wire::WIRE_MAX_EVENTS as usize);
        let events: Vec<Event> = self.report_backlog.drain(..take).collect();
        Ok(WireReply::Reports { events })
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

        // Disjoint field borrows: `audio`/`context`/`in`/`out`/events
        // scratch never alias, so the unwind guard can hold them all.
        // The audio face is the only object `process_host` ever runs
        // on — the control/editor face is a different object the UI
        // thread owns, so a wedged editor hook cannot alias this call.
        let audio = &mut *self.audio;
        let context = &mut self.context;
        let Ok(result) = catch_unwind(AssertUnwindSafe(|| {
            audio.process_host(&inputs, &mut outputs, events, transport, context)
        })) else {
            return Err(HostError::PluginFailed);
        };
        self.segment
            .write_out_slot(seq, frames, channels, result, &self.staging_out);
        Ok(result)
    }

    /// Command-side half of teardown (`DestroyInstance`/`normalize_all`):
    /// the processor-side `stop_processing`/`deactivate_audio` and the
    /// lifecycle `Destroy` transition — everything that never touches
    /// the control face. Returns whether the control face still owes a
    /// `deactivate_control` (the instance had reached `Activated`) so
    /// the caller can fold it into the UI-side retire request. All
    /// hook calls are best-effort — teardown never fails.
    fn teardown_command_side(&mut self) -> bool {
        if self.lifecycle.state() == LifecycleState::Processing {
            let _ = self.lifecycle.transition(LifecycleEvent::StopProcessing);
            let _ = guarded(&mut *self.audio, ErasedAudioPlugin::stop_processing)
                .and_then(|inner| inner);
        }
        let mut needs_deactivate_control = false;
        if self.lifecycle.state() == LifecycleState::Activated {
            needs_deactivate_control = true;
            let _ = guarded(&mut *self.audio, ErasedAudioPlugin::deactivate_audio)
                .and_then(|inner| inner);
            let _ = self.lifecycle.transition(LifecycleEvent::Deactivate);
            self.activated_max_frames = None;
        }
        if matches!(
            self.lifecycle.state(),
            LifecycleState::Created | LifecycleState::Initialized | LifecycleState::Failed
        ) {
            let _ = self.lifecycle.transition(LifecycleEvent::Destroy);
        }
        needs_deactivate_control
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
    fn dispatch(&mut self, _seq: u64, instance: u32, command: WireCommand) -> DispatchOutcome {
        // A video child owns no GUI marshal seam — every command
        // answers inline, so `DeferredControl` is unreachable here.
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
        #[cfg(target_os = "linux")]
        if self
            .pending_retires
            .values()
            .any(|(retired, _)| *retired == instance)
        {
            // The former owner seat has not acknowledged retirement.
            // A remint before the matching reply is not a fresh handle.
            return Err(HostError::Ipc);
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
                | wire::WIRE_CAPABILITY_GUI_DOCKED
                | wire::WIRE_CAPABILITY_STATE_CAPTURE
                | wire::WIRE_CAPABILITY_PROVENANCE
                | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
                | wire::WIRE_CAPABILITY_DECLARED_TAIL
        );
        #[cfg(not(windows))]
        assert_eq!(
            AUDIO_HELLO_CAPABILITIES,
            wire::WIRE_CAPABILITY_STATE_CAPTURE
                | wire::WIRE_CAPABILITY_PROVENANCE
                | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
                | wire::WIRE_CAPABILITY_DECLARED_TAIL
        );
    }
}
