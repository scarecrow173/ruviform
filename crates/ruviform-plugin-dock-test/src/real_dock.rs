//! Real-window plugin-dock lane (Issue #631 real-window slice —
//! feature `real-dock`; `real-dcomp-pixel`/`real-dcomp-foreground`/
//! `real-dcomp-present`/`real-dcomp-uncovered`/`real-dcomp-bandescape`/
//! `real-dcomp-childinv`/`real-dcomp-rasterfix` added by the Issue
//! #532 dcomp-pixel/foreground-probe/presentation-probe/
//! uncovered-baseline/band-escape/child-inventory/fix-oracle
//! slices).
//!
//! [`run_all`] mounts [`plugin_dock_view_spec`] into *real OS
//! windows* through [`RealOsGuiTest`] and records the thirty-three
//! cases of the `rf631.plugin-dock-real` scenario:
//!
//! | case                    | driver      | honest outcome today                              |
//! |-------------------------|-------------|----------------------------------------------------|
//! | `real-window-mount`     | `RealOs`    | `Pass` — spec mounts; `NativeSlot` resolves/observes |
//! | `real-native-slot`      | `RealOs`    | `Pass`/`Fail` — declare→bind→project→`lease_parent`→ |
//! |                         |             | validate→`container_token`→release + stale/forged  |
//! |                         |             | lease rejection, all real ops                      |
//! | `real-editor-attach`    | `RealOs`    | `Pass`/`Fail`/`Unsupported` — `test_editor` real   |
//! |                         |             | `IPlugView` child HWND under the real container    |
//! |                         |             | lease, OS-observed attach → detach (`IsWindow==0`) |
//! | `real-editor-retirement`| `RealOs`    | `Pass`/`Fail`/`Unsupported` — Issue #1728 two-phase|
//! |                         |             | retirement around the real close: lease revoked    |
//! |                         |             | pre-close, container alive until detach ACK        |
//! |                         |             | (negative control), exact-ACK destroy, duplicate   |
//! |                         |             | ACK rejected — `real-clap-editor-retirement` is    |
//! |                         |             | the CLAP leg                                       |
//! | `real-capture`          | `RealOs`    | `Pass`/`Unsupported`/`NotRun` — window/slot-region   |
//! |                         |             | pixels, explicitly NOT plugin editor pixels        |
//! | `real-dcomp-pixel`      | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — docked       |
//! |                         |             | `test_editor` child HWND の**画面合成画素**に       |
//! |                         |             | `EDITOR_COLOR` 緑が出るか（screen `BitBlt` が主     |
//! |                         |             | oracle、`PrintWindow(child)` は補助診断）。採取中は |
//! |                         |             | 被測定 root を最前面化し（Issue #857）、hit-test が |
//! |                         |             | 外部 top-level を返す間は fail-closed `NotRun`     |
//! | `real-dcomp-foreground` | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — GPUI root の |
//! |                         |             | z-order/foreground を段階変異し hit-test+screen     |
//! |                         |             | green を再観測して外部 stacking vs compositor 内部  |
//! |                         |             | 遮蔽を二分。verdict は probe 実行+復元のみ           |
//! | `real-dcomp-present`    | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — 変異なしの   |
//! |                         |             | presentation probe: cover inventory・presentation    |
//! |                         |             | attributes・PrintWindow flag 変種・screen-vs-suspect |
//! |                         |             | fingerprint で残余 3 候補を判別。verdict は probe    |
//! |                         |             | 実行+lifecycle のみ（観測値はデータ）                |
//! | `real-dcomp-uncovered`  | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — uncovered-   |
//! |                         |             | baseline bisect: env-prep mutation（fg と同じ      |
//! |                         |             | staged mutation/verified restore）で遮蔽を除去し、  |
//! |                         |             | hit-test role 集計で `uncovered` を判定、settle    |
//! |                         |             | 付き hit-test+screen 再観測と post-settle capture |
//! |                         |             | variants で compositor-internal occlusion の有無を |
//! |                         |             | 確定。verdict は probe 実行+復元+lifecycle のみ     |
//! | `real-dcomp-bandescape` | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — band-escape |
//! |                         |             | probe: container の presentation 関係を変異        |
//! |                         |             | （強制 repaint → `WS_EX_LAYERED`+`LWA_ALPHA` →     |
//! |                         |             | `SetParent(GetDesktopWindow())`+baseline rect) し、 |
//! |                         |             | 各 stage で hit-test+screen green を再観測して     |
//! |                         |             | 脱出経路を二分。verdict は required op 適用+復元+  |
//! |                         |             | lifecycle のみ — as-child `WS_EX_LAYERED`/       |
//! |                         |             | `LWA_ALPHA` 拒否は確定 class-C 診断の期待値       |
//! |                         |             | （`WS_CHILD` には latch しない）として note 級に   |
//! |                         |             | 記録し verdict 入力にしない（Issue #917）         |
//! | `real-dcomp-childinv`   | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — child-level |
//! |                         |             | inventory + capture-plane 診断: child HWND の     |
//! |                         |             | `GWL_STYLE`/`GWL_EXSTYLE`/class/`GCL_STYLE`/所有    |
//! |                         |             | thread+process/parent を query-only で採取、       |
//! |                         |             | `0x4088`(`CS_PARENTDC`) class-style 診断、         |
//! |                         |             | `PrintWindow`/window DC/screen 3 面 capture、      |
//! |                         |             | `GPUI_DISABLE_DIRECT_COMPOSITION` の正直な        |
//! |                         |             | env-arm 記録、child-level layered/reparent retry。 |
//! |                         |             | verdict は required op 適用+復元+lifecycle のみ  |
//! |                         |             | — as-child layered 拒否は確定 class-C の期待値   |
//! |                         |             | として note 級記録（Issue #917）                 |
//! | `real-dcomp-rasterfix`  | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — fix oracle: |
//! |                         |             | baseline hit-test の外部遮蔽は `NotRun`、遮蔽なし  |
//! |                         |             | では read-only bounded first-frame baseline（25ms  |
//! |                         |             | 間隔、最大 48 sample/1200ms、連続 2 sample）→      |
//! |                         |             | pump(`UpdateWindow`+bounded `WM_PAINT` dispatch)→  |
//! |                         |             | reparent-to-desktop+drain → top-level layered の各  |
//! |                         |             | arm で raster(window DC)+screen green を採取し検証  |
//! |                         |             | 付き復元。`Pass` はいずれかの arm の screen green   |
//! |                         |             | ≥ 0.5 + 実行+復元+lifecycle — arm 成功だけで緑なし  |
//! |                         |             | なら正直な `Fail`                                  |
//! | `real-multiwindow-focus`| `RealOs`    | `Pass`/`Fail`/`NotRun` — 2 window の `request_focus` |
//! |                         |             | → `window_focused` 観測による focus 移譲            |
//! | `real-os-input`         | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — preflight     |
//! |                         |             | effective な実 OS pointer/key 注入が `Injected`     |
//! | `real-command-receipt`  | `RealOs`    | `Pass`/`Fail`/`NotRun` — fader fixture の            |
//! |                         |             | Begin→Preview→Commit が receipt-expecting intent を  |
//! |                         |             | mint し、`post_event` の applied/rejected `result`   |
//! |                         |             | が `command_id` で binding を Applied→Observed /     |
//! |                         |             | Rejected に settle。decode 済み `CommandReceipt` を   |
//! |                         |             | report.receipts へ populate（AC1 link + AC4）        |
//! | `real-window-dpi`       | `RealOs`    | `Pass`/`Fail`/`NotRun` — live `window_geometry` +   |
//! |                         |             | lifecycle `Resized`/`ScaleFactorChanged` 整合を      |
//! |                         |             | 観測判定（DPI 変更経路は未駆動 — 観測のみ）           |
//! | `real-window-ime`       | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — docked        |
//! |                         |             | `test_editor` child HWND へ IMM32 で IME              |
//! |                         |             | composition+commit を OS-level 駆動し、caller 側    |
//! |                         |             | subclass が観測した `WM_IME_*` 配達列（非画素       |
//! |                         |             | oracle）で判定。IME 不在/無効は `NotRun`+           |
//! |                         |             | `environment_blocked`（#389）                        |
//! | `real-window-close`     | `RealOs`    | `Pass`/`Fail`/`NotRun` — armed `Veto`/`Defer`→        |
//! |                         |             | `Approve`/既定 `Approve` の `CloseRequested`→         |
//! |                         |             | `Destroyed` を B/C window で実観測（A は sentinel）   |
//! | `real-editor-resize`    | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `set_size` を     |
//! |                         |             | 実 lease 経由で実行し、child HWND の `GetWindowRect` が  |
//! |                         |             | 要求サイズと一致することを非画素 oracle で検証           |
//! | `real-editor-redock`    | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `reattach` を     |
//! |                         |             | 同一 live lease で実行し、旧 child HWND の破棄 + 新      |
//! |                         |             | attach generation（window title）の出現を検証            |
//! | `real-session-terminate`| `RealOs`    | `Pass`/`Fail`/`Unsupported` — attach 中の            |
//! |                         |             | `HostCommand::Destroy` → `Terminated{HostLost}`       |
//! |                         |             | exactly-once → child HWND teardown → host 存続        |
//! | `real-session-degraded` | `RealOs`    | `Pass`/`Fail`/`Unsupported` — `open_or_degrade`      |
//! |                         |             | (Floating→Docked) の `Degraded{Docked}` event +       |
//! |                         |             | `OpenOutcome::Degraded` + child HWND 契約             |
//! | `real-session-recovery` | `RealOs`    | `Pass`/`Fail`/`Unsupported` — refused open →         |
//! |                         |             | `Failed{Unsupported}` → `recover(Docked)` →           |
//! |                         |             | `Recovered{Docked}` + child HWND 契約                 |
//! | `real-session-timeout`  | `RealOs`    | `Pass`/`Fail`/`Unsupported` — ZERO deadline policy +  |
//! |                         |             | `begin_detach` + `tick_all` → `Failed{Timeout}` +     |
//! |                         |             | child HWND 契約                                       |
//! | `real-editor-visibility`| `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `set_visibility` |
//! |                         |             | の hide→destroy / show→recreate cycle を child HWND     |
//! |                         |             | 生死 + `Hidden`/`Shown` event で検証                    |
//! | `real-editor-input`     | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `send_key`     |
//! |                         |             | down/up を実 lease 経由で実行し、child HWND title の   |
//! |                         |             | fixture event log（`kd:`/`ku:` token）を検証           |
//! | `real-editor-focus`     | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `set_focus`    |
//! |                         |             | true→false + `set_focus_target` 3 target を実 lease    |
//! |                         |             | 経由で実行し、child HWND title の fixture event log    |
//! |                         |             |（`f:`/`fe:` token）+ caller-queue `GetFocus` oracle   |
//! |                         |             | + `HostWindow` の宣言された lane-topology landing を   |
//! |                         |             | 検証                                                  |
//! | `real-editor-popup`     | `RealOs`    | `Pass`/`Fail`/`NotRun`/`Unsupported` — `set_popup`    |
//! |                         |             | {Dialog,ChildWindow} open/close: child title event    |
//! |                         |             | log（`po:`/`pc:`/`co:`/`cc:` token）+ own-process     |
//! |                         |             | top-level `WS_POPUP` HWND oracle + `EnumChildWindows`  |
//! |                         |             | grandchild `WS_CHILD` oracle + close/teardown 収束    |
//! | `real-session-crash`    | `RealOs`    | `Pass`/`Fail`/`Unsupported` — dedicated L1 child 上   |
//! |                         |             | の `test_editor` を `open(Floating)` で attach し、   |
//! |                         |             | in-band `Fault` `abort` で child kill →             |
//! |                         |             | `InstanceFailed` → `Terminated{HostLost}` → `Closed` |
//! |                         |             | + lane 生存を判定（`OutOfProcessPluginHost` claim    |
//! |                         |             | 未証明なら capability-gated `Unsupported`）（#886）   |
//! | `real-session-hang`     | `RealOs`    | `Pass`/`Fail`/`Unsupported` — 同上 + `Fault` `hang`  |
//! |                         |             | で child wedge → `SaveState` `Err(CommandTimeout)` → |
//! |                         |             | watchdog kill `Failed{Timeout}`（#886）              |
//! | `real-session-rt-samethread` | `RealOs` | `Pass`/`Fail`/`NotRun`/`Unsupported` — `Processing` |
//! |                         |             | の `test_editor` で `host.process` block を実        |
//! |                         |             | session verb の前後に interleave し、Continue +      |
//! |                         |             | bit-exact pass-through + lifecycle 維持を判定        |
//! |                         |             | （Issue #874 same-thread RT oracle）                 |
//! | `real-session-rt-fault` | `RealOs`    | `Pass`/`Fail`/`NotRun` — `test_fault` の `rt_alloc` |
//! |                         |             | fault を arm/disarm し、`output[0][0] == 200.0`      |
//! |                         |             | marker が armed 状態に正確に追従することを判定       |
//! |                         |             | （Issue #874 negative-control leg）                  |
//! | `real-session-rt-boundary` | `RealOs` | `Pass`/`Fail`/`Unsupported` — dedicated L1 child 上 |
//! |                         |             | の `test_editor` を `prepare_endpoint` で RT leg    |
//! |                         |             | checkout し、`std::thread` pump が                |
//! |                         |             | `endpoint.process` を駆動する間、UI thread が同一  |
//! |                         |             | instance の floating session verbs を成立させる    |
//! |                         |             | cross-thread oracle（`OutOfProcessPluginHost`     |
//! |                         |             | claim 未証明なら capability-gated `Unsupported`） |
//! |                         |             | （Issue #920 — route (b) L1 endpoint）            |
//!
//! The chain under test is the production one: `NativeSlot` →
//! `GpuiSurfaceAdapter` (real container HWND on Windows) →
//! `lease_parent` → `ParentSlotLease` → `InProcessEditorOps`
//! redeem → `session.open(Docked)`. Every step verdict and the
//! observed `container_token` land in the case's `observed`/`evidence`
//! — a `Pass` is only claimed for steps that really executed.
//!
//! Environment honesty: a headless/non-interactive host cannot open
//! the window — [`RealOsGuiTest::run`] fails and every case reports
//! `NotRun` with `observed.environment_blocked` (fail-closed, the
//! `test-ui-real-scenario` precedent). `EnvironmentKind::RealWindow`
//! is claimed only by reports produced inside the real session.
//!
//! **RT contract:** non-RT only — real OS window, dlopen,
//! filesystem. **Test-only:** nothing here ships.

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_audio_test::EnvironmentKind;
use ruviform_plugin_clap::host::ClapLibrary;
use ruviform_plugin_core::{
    Event as PluginEvent, EventKind, EventList, HostInput, HostOutput, LifecycleState, ParamEvent,
    ParamId, ParamValue, PluginDescriptor, PluginFactory, ProcessConfig, ProcessResult,
    ProcessStatus, wire,
};
use ruviform_plugin_host::{
    AttachMode, AudioCounterSnapshot, ChildExit, EditorCapabilities, EditorOpError,
    EditorSessionError, EditorSessionEvent, EditorSessionState, EditorSize, EndpointBounds,
    FailureCause, GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind,
    HostCommand, HostError, HostNotification, HostReply, InProcessEditorOps, InProcessHost,
    L1EditorOps, MonotonicSessionClock, OpenOutcome, OutOfProcessIsolation, OutOfProcessSpec,
    ParentLease, ParentSlotLease, PluginEditorSession, PluginEditorSessionId, PluginEditorSessions,
    PluginEndpoint, PluginHandle, PluginHost, SessionDeadlinePolicy, SessionFailCause,
};
use ruviform_plugin_vst3::host::Vst3Library;
use ruviform_ui::behavior::{CommandIntent, CommandPhase, CommandReceipt, ValueInput};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::ipc::{ErrorBody, Event};
use ruviform_ui::native_slot::{
    LeaseResourceResult, LeaseRetirement, LeaseRetirementOutcome, LogicalRect, SlotCapabilities,
    SlotGeometry, SlotLease, SlotSpec, SlotVisibility, Support, SurfaceSlotId,
};
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSnapshot, ComponentSpec,
    ComponentVisualState, LabelSpec, PanelSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    CloseDecision, HostPopupAnchor, HostPopupEvent, HostPopupId, HostPopupSpec, LogicalPosition,
    LogicalSize, PopupAnchorPoint, PopupCloseReason, PopupGravity, WindowId, WindowSpec,
};
use ruviform_ui_gpui::os_ime::{self, ImeDelivery, OsImeOutcome};
use ruviform_ui_gpui::os_input::{OsInputOutcome, OsKey, PreflightScope};
use ruviform_ui_gpui::{
    OsWindowGeometry, RealOsGuiTest, RealWindowMount, RealWindowOptions, ViewMount,
    WindowLifecycleEvent,
};
use ruviform_ui_test::scenario::plugin_dock::{
    PLUGIN_DOCK_SLOT_KEY, PluginArtifactEvidence, plugin_dock_view_spec,
};
use ruviform_ui_test::scenario::visual::{CaptureOutcome, VisualGuiTest};
use ruviform_ui_test::{
    CaseId, MintedIntent, RunId, ScenarioCapability, ScenarioDriver, ScenarioEntry, ScenarioError,
    ScenarioId, ScenarioOutcome, ScenarioReport, ScenarioSpec, ScenarioSpecExtras, ScenarioTarget,
    ScenarioVerdict, SemanticGuiTest, TargetQuery, parity_gesture_scenario, run_entries,
    run_scenario, settle_until, sv_fader_dock_fixture, try_settle_until,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use ruviform_ui_test::golden::RgbaImage;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::LaneEnvironment;
use crate::artifact;
mod idle;
#[cfg(all(test, windows))]
mod l1_owner;
use crate::osgpu;
use crate::osmut;
use crate::osoccl;
use crate::ospix;
use crate::ospres;
use crate::real_catalog::{CLAP_SCENARIO, LANE, SCENARIO};
// The run ids are shared with the console's catalog metadata —
// re-exported so `real_dock::RUN_ID`/`CLAP_RUN_ID` keep working for
// the lane.
pub use crate::real_catalog::{CLAP_RUN_ID, RUN_ID};
use crate::scenario::{
    activate_test_gain, editor_size, events_debug, fail, finalize, host_error_outcome, not_run,
    register_factories, rejecting_editor_ops, semantic_tree_json, session_closed_concluded,
    session_failed_unsupported, session_id_json,
};

/// Which real plugin-binary format a lane run exercises — the
/// Issue #630 AC4 legs. Selects the artifact env var, fixture lib
/// name, L1 runner executable, run/scenario identity, editor pixel
/// predicate, and the child-window oracle constants; the lane never
/// mixes formats inside one run (the CLAP catalog is a separate
/// [`real_clap_entries`] table with its own JSONL output).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginFormat {
    /// `ruviform_plugin_test_vst3` — the Issue #631 canonical lane.
    Vst3,
    /// `ruviform_plugin_test_clap` — the Issue #630 AC4 CLAP leg.
    Clap,
}

impl PluginFormat {
    /// The explicit-path env var the lane reads for this format —
    /// the binary parses it into [`LaneEnvironment::plugin_path`].
    #[must_use]
    pub fn path_env(self) -> &'static str {
        match self {
            Self::Vst3 => artifact::PLUGIN_PATH_ENV,
            Self::Clap => artifact::PLUGIN_PATH_ENV_CLAP,
        }
    }

    /// The fixture cdylib file name the artifact resolution and the
    /// L1-runner sibling check look for.
    fn fixture_lib_name(self) -> String {
        match self {
            Self::Vst3 => artifact::fixture_lib_name(),
            Self::Clap => artifact::fixture_lib_name_clap(),
        }
    }

    /// The run id stamped into every report of this format's lane.
    #[must_use]
    pub fn run_id(self) -> &'static str {
        match self {
            Self::Vst3 => RUN_ID,
            Self::Clap => CLAP_RUN_ID,
        }
    }

    /// The real embedded fixture editor's registered HWND class. The
    /// window class is queryable cross-process; child caption text need
    /// not be (`GetWindowTextW` is limited for foreign controls).
    fn editor_hwnd_class(self) -> &'static str {
        match self {
            Self::Vst3 => "RuviformTestEditor",
            Self::Clap => "RuviformClapTestEditor",
        }
    }

    /// The L1 runner executable name this format's out-of-process
    /// route spawns (`<name>{EXE_SUFFIX}` resolved as a
    /// `current_exe` sibling).
    fn l1_runner_file_name(self) -> String {
        let base = match self {
            Self::Vst3 => "ruviform-plugin-test-vst3-l1-runner",
            Self::Clap => "ruviform-plugin-test-clap-l1-runner",
        };
        format!("{base}{}", std::env::consts::EXE_SUFFIX)
    }

    /// The catalog's executable entry table for this format.
    fn entries<'a>(self) -> Vec<ScenarioEntry<RealDockContext<'a>>> {
        match self {
            Self::Vst3 => real_entries().into(),
            Self::Clap => real_clap_entries().into(),
        }
    }

    /// The `test_editor` `EDITOR_COLOR` predicate — VST3 green
    /// (`0x00_00_FF_00`) vs CLAP blue (`0x00_FF_00_00` COLORREF).
    fn is_editor_color(self, r: u8, g: u8, b: u8) -> bool {
        match self {
            Self::Vst3 => is_editor_green(r, g, b),
            Self::Clap => is_editor_blue(r, g, b),
        }
    }

    /// The evidence key prefix for the pixel oracle's step/extras
    /// fields (`"green"`/`"blue"`) — the recorded keys stay honest
    /// about which color was actually sampled.
    fn editor_color_key(self) -> &'static str {
        match self {
            Self::Vst3 => "green",
            Self::Clap => "blue",
        }
    }
}

/// The dlopened fixture library behind [`PluginPair`] — the same
/// `descriptors()`/`factories()` surface both format adapters
/// expose (`Vst3Library::load`/`ClapLibrary::load`), unified so the
/// lane's catalog machinery never sees the concrete format.
enum PluginLibrary {
    /// `ruviform_plugin_test_vst3` — VST3 host bridge.
    Vst3(Vst3Library),
    /// `ruviform_plugin_test_clap` — CLAP host bridge.
    Clap(ClapLibrary),
}

impl PluginLibrary {
    /// `format`'s `*Library::load` on `path` — the non-RT dynamic
    /// load + descriptor scan.
    fn load(format: PluginFormat, path: &Path) -> Result<Self, String> {
        match format {
            PluginFormat::Vst3 => Vst3Library::load(path)
                .map(Self::Vst3)
                .map_err(|error| format!("Vst3Library::load failed: {error}")),
            PluginFormat::Clap => ClapLibrary::load(path)
                .map(Self::Clap)
                .map_err(|error| format!("ClapLibrary::load failed: {error}")),
        }
    }

    /// The scanned descriptor set (cached at load).
    fn descriptors(&self) -> &[PluginDescriptor] {
        match self {
            Self::Vst3(library) => library.descriptors(),
            Self::Clap(library) => library.descriptors(),
        }
    }

    /// Registers every scanned factory with `host` — the same
    /// `Box<dyn PluginFactory>` registration the VST3-only helper
    /// performed.
    fn register_factories(&self, host: &mut InProcessHost) {
        match self {
            Self::Vst3(library) => register_factories(host, library),
            Self::Clap(library) => {
                for factory in library.factories() {
                    host.register_factory(Box::new(factory) as Box<dyn PluginFactory>);
                }
            }
        }
    }
}

/// The resolved plugin binary + its evidence identity — only the
/// editor/session cases (`real-editor-attach`, `real-dcomp-pixel`,
/// `real-dcomp-foreground`, `real-dcomp-present`,
/// `real-dcomp-uncovered`, `real-dcomp-bandescape`,
/// `real-editor-resize`, `real-editor-redock`,
/// `real-session-terminate`, `real-session-degraded`,
/// `real-session-recovery`, `real-session-timeout`,
/// `real-editor-visibility`, `real-editor-input`,
/// `real-editor-focus`, `real-editor-popup` plus the `real-clap-*`
/// mirrors) consume it.
type PluginPair = (PluginLibrary, PluginArtifactEvidence);

/// Why the plugin binary could not be loaded — `prerequisite`
/// distinguishes an absent artifact (`NotRun`, fail-closed) from a
/// present-but-broken one (`Fail`).
#[derive(Clone)]
struct PluginUnavailable {
    /// Human-readable resolution/load failure.
    detail: String,
    /// `true` when the artifact simply is not there (resolution
    /// failed); `false` when it exists but hash/load/discovery
    /// failed — a real defect, not a missing prerequisite.
    prerequisite: bool,
}

/// Session-scoped lane context for the real-window catalog — the
/// live `RealOsGuiTest`, the mounted window/view, the lane
/// environment, the plugin pair/error/evidence resolved up front,
/// and the opt-in pixel-artifact directory. Only the editor cases
/// consume the plugin/artifact fields; the window-only cases ignore
/// them.
struct RealDockContext<'a> {
    /// The live session driver — `run_scenario`'s `G`.
    gui: &'a mut RealOsGuiTest,
    /// The first mounted window id (`windows()` order = mount order).
    window: WindowId,
    /// The second mounted window id — `real-multiwindow-focus`'s
    /// focus-transfer target and `real-window-close`'s
    /// veto/defer/approve target. `None` only if the session
    /// mounted fewer windows (never on the live path — three
    /// mounts are requested up front).
    window_b: Option<WindowId>,
    /// The third mounted window id — `real-window-close`'s
    /// default-approve target; window A stays the sentinel the
    /// remaining cases build on. `None` only if the session
    /// mounted fewer than three windows.
    window_c: Option<WindowId>,
    /// The fourth mounted window id — `real-command-receipt`'s
    /// command-minting fader view (`sv_fader_dock_fixture`). The
    /// dock spec mounts no command bindings, so the receipt case
    /// gets its own window rather than disturbing A/B/C. `None`
    /// only if the session mounted fewer than four windows.
    window_d: Option<WindowId>,
    /// The primary window's live scale factor measured once at
    /// session start through `window_geometry` — stamped into
    /// every case's `environment.scale_factor` (AC4 evidence;
    /// `None` keeps the honest `null` when unmeasured).
    session_scale_factor: Option<f64>,
    /// Session-scoped per-window identity census (AC4 window hash)
    /// — one record per mounted window (id, mount title,
    /// session-start `window_geometry`, canonical-string SHA-256),
    /// stamped into every real case's
    /// `environment.window_identities` by `finalize_case`. A window
    /// whose geometry read failed records `sha256: null` — the
    /// identity is never fabricated. `blocked_reports` never sees
    /// this field: no session exists there.
    window_identities: Value,
    /// Session-scoped display-adapter inventory (AC4 'OS and GPU'
    /// — the GPU portion): `osgpu::display_adapters()` recorded
    /// once at session start — `EnumDisplayDevicesW`'s GDI view of
    /// the session's display adapters (`DeviceString`/`DeviceID`/
    /// `DeviceKey` GPU identity plus each adapter's monitor
    /// census) — stamped into every real case's
    /// `environment.display_adapters` by `finalize_case`. The GDI
    /// adapter view never claims which device the renderer
    /// composited on. `blocked_reports` never sees this field:
    /// no session exists there.
    display_adapters: Value,
    /// The mounted view instance id.
    view: ViewInstanceId,
    /// The fourth window's view instance id — the fader-dock
    /// fixture `real-command-receipt` drives.
    view_d: ViewInstanceId,
    /// Lane environment snapshot (borrowed — the session is
    /// short-lived).
    env: &'a LaneEnvironment,
    /// The resolved `(library, evidence)` pair, when the artifact
    /// loaded.
    plugin: Option<&'a PluginPair>,
    /// Why the plugin is unavailable, when it is.
    plugin_error: Option<&'a PluginUnavailable>,
    /// The session-probed out-of-process L1 route — `Some` only
    /// when [`probe_out_of_process_route`] verified the
    /// runner/fixture/`GUI_FLOATING` advertisement inside this
    /// session (the `OutOfProcessPluginHost` claim). The
    /// crash/hang cases consume it; `None` keeps them at the
    /// capability-gated `Unsupported` pre-flight verdict.
    oos: Option<&'a OosRoute>,
    /// The artifact evidence identity, when the artifact loaded.
    artifact: Option<&'a PluginArtifactEvidence>,
    /// Opt-in pixel-artifact directory for `real-dcomp-pixel` and
    /// `real-dcomp-foreground` (`--pixel-artifacts`); `None` records
    /// stats only.
    pixel_artifacts: Option<&'a Path>,
    /// Which real-plugin format this run exercises — selects the
    /// fixture library, artifact env var, run/scenario identity,
    /// `EDITOR_COLOR` predicate, and CLAP-specific case oracles.
    format: PluginFormat,
}

/// Runs the catalog's real-window cases inside one `RealOsGuiTest`
/// session and returns their reports in case order — a thin
/// projection over [`real_entries`], the session-scoped catalog the
/// blocked path also reads so case ids/required caps never drift.
///
/// The plugin artifact is resolved/hashed/loaded once up front — a
/// missing or unloadable binary degrades only the editor cases
/// (`NotRun`/`Fail` with the reason); the window-only cases still
/// run. A session that cannot start (headless host, no interactive
/// desktop) fails closed: every case reports `NotRun` with
/// `observed.environment_blocked`.
///
/// # Panics
/// Panics only if the fixed view/slot constants used to build the
/// mount are invalid — a programming error, never an environment
/// condition (environment failures are reported as `NotRun`).
#[must_use]
pub fn run_all(env: &LaneEnvironment) -> Vec<ScenarioReport> {
    run_all_with_format(env, None, PluginFormat::Vst3)
}

/// [`run_all`] plus the opt-in pixel-artifact path: when `dir` is
/// `Some`, `real-dcomp-pixel` and `real-dcomp-foreground` write each
/// captured frame as a PNG under `dir` (created on demand).
/// Artifact write failures land as step notes — they never change a
/// verdict. The canonical lane calls [`run_all`], so no artifacts
/// are written by default.
///
/// # Panics
/// Same contract as [`run_all`].
#[must_use]
pub fn run_all_with_pixel_artifacts(
    env: &LaneEnvironment,
    pixel_artifacts: Option<&Path>,
) -> Vec<ScenarioReport> {
    run_all_with_format(env, pixel_artifacts, PluginFormat::Vst3)
}

/// The format-parametrized real-window lane (Issue #630 AC4 CLAP
/// leg): `format` selects the catalog (`real_entries` for VST3,
/// `real_clap_entries` for CLAP), the run/scenario identity, the
/// fixture library + artifact env var, and the format's
/// `EDITOR_COLOR` oracle. The VST3 lane mounts windows A–D (the
/// multiwindow/close/command cases' targets); the CLAP catalog
/// exercises only the dock itself, so it mounts the single sentinel
/// window A — honest evidence records one mounted window, never
/// three unused ones.
///
/// # Panics
/// Same contract as [`run_all`].
#[must_use]
pub fn run_all_with_format(
    env: &LaneEnvironment,
    pixel_artifacts: Option<&Path>,
    format: PluginFormat,
) -> Vec<ScenarioReport> {
    run_selected_with_format(env, pixel_artifacts, format, None)
}

/// [`run_all_with_format`] restricted to one catalog case when `case` is
/// `Some`. The lane still starts the same real-window session and resolves
/// the same session-scoped artifacts/capability probes; only the executed
/// entry slice is narrower. This is a manual debugging/verification entry,
/// never a way to turn an unexecuted catalog row into evidence.
///
/// # Panics
/// Same contract as [`run_all`].
#[expect(clippy::too_many_lines)]
#[must_use]
pub fn run_selected_with_format(
    env: &LaneEnvironment,
    pixel_artifacts: Option<&Path>,
    format: PluginFormat,
    case: Option<&str>,
) -> Vec<ScenarioReport> {
    let run_id = RunId::new(format.run_id());
    let plugin = load_plugin(env, format);
    let plugin_evidence = plugin.as_ref().ok().map(|(_, evidence)| evidence.clone());
    let plugin_error = plugin.as_ref().err().cloned();

    let view = ViewInstanceId::new(631).expect("view instance id 631 is non-zero");
    let mut epochs = AttachEpochAllocator::new();
    let mut host = ViewHost::new(view, epochs.mint());
    host.mount(plugin_dock_view_spec())
        .expect("plugin dock view spec mounts");
    host.drain_events();

    // Mount set per format — the VST3 catalog's multiwindow/close/
    // command-receipt cases need windows B–D; the CLAP catalog runs
    // dock cases on the sentinel window A alone. `window_titles`
    // (mount order) is the window-identity digest's canonical input;
    // `WindowSpec::default().title` is window A's "ruviform".
    // `primary_monitor_window_specs` keeps every window inside the
    // primary display and out of A's measured editor area.
    let [window_spec_a, window_spec_b, window_spec_c, window_spec_d] =
        primary_monitor_window_specs();
    let (mounts, window_titles, view_d) = if format == PluginFormat::Vst3 {
        let view_b = ViewInstanceId::new(632).expect("view instance id 632 is non-zero");
        let view_c = ViewInstanceId::new(633).expect("view instance id 633 is non-zero");
        let view_d = ViewInstanceId::new(634).expect("view instance id 634 is non-zero");
        let mut host_b = ViewHost::new(view_b, epochs.mint());
        host_b
            .mount(plugin_dock_view_spec())
            .expect("plugin dock view spec mounts");
        host_b.drain_events();
        let mut host_c = ViewHost::new(view_c, epochs.mint());
        host_c
            .mount(plugin_dock_view_spec())
            .expect("plugin dock view spec mounts");
        host_c.drain_events();
        // Window D hosts the command-minting fader fixture — the
        // dock spec carries no command bindings, so
        // `real-command-receipt` needs a view whose controls mint
        // receipt-expecting intents.
        let mut host_d = ViewHost::new(view_d, epochs.mint());
        host_d
            .mount(sv_fader_dock_fixture().spec)
            .expect("fader dock fixture spec mounts");
        host_d.drain_events();
        (
            vec![
                RealWindowMount {
                    window: window_spec_a.clone(),
                    view: ViewMount { host, theme: None },
                },
                RealWindowMount {
                    window: window_spec_b.clone(),
                    view: ViewMount {
                        host: host_b,
                        theme: None,
                    },
                },
                RealWindowMount {
                    window: window_spec_c.clone(),
                    view: ViewMount {
                        host: host_c,
                        theme: None,
                    },
                },
                RealWindowMount {
                    window: window_spec_d.clone(),
                    view: ViewMount {
                        host: host_d,
                        theme: None,
                    },
                },
            ],
            vec![
                window_spec_a.title.clone(),
                window_spec_b.title,
                window_spec_c.title,
                window_spec_d.title,
            ],
            view_d,
        )
    } else {
        (
            vec![RealWindowMount {
                window: window_spec_a.clone(),
                view: ViewMount { host, theme: None },
            }],
            vec![window_spec_a.title],
            view,
        )
    };

    // Preserve already observed case results when a live session, rather
    // than its startup environment, fails at teardown or loses the UI pump.
    let mut executed_reports = None;
    let outcome = RealOsGuiTest::run(mounts, RealWindowOptions::default(), |gui| {
        let mut windows = gui.windows().into_iter();
        let Some(window) = windows.next() else {
            executed_reports = Some(blocked_reports(
                &run_id,
                env,
                plugin_evidence.as_ref(),
                "real-window session reported no mounted window",
                format,
            ));
            return;
        };
        let window_b = windows.next();
        let window_c = windows.next();
        let window_d = windows.next();
        // The session's primary-window scale factor, measured
        // once — stamped into every case's `environment.
        // scale_factor` (AC4; a failed read stays the honest
        // `null`).
        let session_scale_factor = gui
            .window_geometry(window)
            .ok()
            .map(|geometry| geometry.scale_factor);
        // Session-scoped window identities (AC4 window hash) —
        // one canonical-string digest per mounted window from
        // its session-start geometry, window id, and mount
        // title; `finalize_case` stamps the census into every
        // real case's `environment.window_identities`.
        let titles = window_titles.iter().map(String::as_str);
        let window_identities = Value::Array(
            [window]
                .into_iter()
                .chain([window_b, window_c, window_d].into_iter().flatten())
                .zip(titles)
                .map(|(w, title)| window_identity_entry(w, title, gui.window_geometry(w).ok()))
                .collect(),
        );
        // Session-scoped display-adapter inventory (AC4 'OS
        // and GPU' — the GPU portion): the
        // `EnumDisplayDevicesW` census recorded once at
        // session start; `finalize_case` stamps it into every
        // real case's `environment.display_adapters`.
        let display_adapters = display_adapters_json(&osgpu::display_adapters());
        // The Issue #886 `OutOfProcessPluginHost` claim gate —
        // one spawn probe per session, inside the live window
        // set: the runner + `test_editor` fixture resolve, a
        // `Dedicated` child instantiates, and its negotiated
        // mask advertises `GUI_FLOATING`. `None` leaves the
        // capability unclaimed and the crash/hang rows at the
        // defined `Unsupported` pre-flight verdict — a host
        // that cannot prove the route never claims it.
        let oos_route = probe_out_of_process_route(plugin.as_ref().ok(), format);
        if oos_route.is_some() {
            gui.claim_capability(ScenarioCapability::OutOfProcessPluginHost);
        }
        // The session-scoped catalog — the format's entry rows run
        // through `run_entries` against the live context.
        let entries = format.entries();
        let selected: Vec<_> = entries
            .iter()
            .filter(|entry| case.is_none_or(|case| entry.case == case))
            .copied()
            .collect();
        let mut ctx = RealDockContext {
            gui,
            window,
            window_b,
            window_c,
            window_d,
            session_scale_factor,
            window_identities,
            display_adapters,
            view,
            view_d,
            env,
            plugin: plugin.as_ref().ok(),
            plugin_error: plugin_error.as_ref(),
            oos: oos_route.as_ref(),
            artifact: plugin_evidence.as_ref(),
            pixel_artifacts,
            format,
        };
        executed_reports = Some(run_entries(&selected, &run_id, &mut ctx));
    });

    match (outcome, executed_reports) {
        (Ok(()), reports) => reports.expect("live session must produce reports"),
        (Err(error), Some(mut reports)) => {
            // A started session's lost response or shutdown is a runtime
            // failure, not EnvironmentBlocked. Preserve preceding observations;
            // attach the session failure to the first failed case (or the
            // last case if teardown alone failed).
            let index = reports
                .iter()
                .position(|r| r.verdict == ScenarioVerdict::Fail)
                .or_else(|| reports.len().checked_sub(1));
            if let Some(index) = index {
                let report = &mut reports[index];
                report.verdict = ScenarioVerdict::Fail;
                let previous = report.detail.take().unwrap_or_default();
                report.detail = Some(format!("{previous}; real-window runtime failure: {error}"));
                if let Some(Value::Object(observed)) = report.observed.as_mut() {
                    observed.insert("runtime_failure".into(), json!(error.to_string()));
                } else {
                    report.observed = Some(json!({ "runtime_failure": error.to_string() }));
                }
            }
            reports
        }
        (Err(error), None) => blocked_reports(
            &run_id,
            env,
            plugin_evidence.as_ref(),
            &format!("real-window session could not start: {error}"),
            format,
        ),
    }
}

// ---------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------

/// The `ComponentKey` of the dock `NativeSlot` inside
/// [`plugin_dock_view_spec`] — the `bind_native_slot` lookup key.
fn slot_key() -> ComponentKey {
    ComponentKey(PLUGIN_DOCK_SLOT_KEY.to_string())
}

/// Deterministic single-primary-monitor placement for the real lane.
///
/// GPUI's Windows backend validates an explicitly positioned window
/// against the display selected at creation (the primary display when
/// `display_id` is unset) and falls back to default centered bounds if
/// the window center is outside it. The earlier multi-monitor row at
/// x=1450/2900/4350 therefore fell back to overlapping centered windows
/// on the primary display. Keep the editor window in the left 1600 px
/// and stack small auxiliary windows in the remaining right strip; each
/// center stays inside the 1920x1080 reference display, so the positions
/// are honored instead of falling back over window A.
fn primary_monitor_window_specs() -> [WindowSpec; 4] {
    let aux = |title: &str, y| WindowSpec {
        title: title.to_string(),
        logical_size: LogicalSize::new(280, 300),
        position: Some(LogicalPosition::new(1620, y)),
        ..WindowSpec::default()
    };
    [
        WindowSpec {
            position: Some(LogicalPosition::new(320, 80)),
            ..WindowSpec::default()
        },
        aux("ruviform plugin-dock B", 20),
        aux("ruviform plugin-dock C", 350),
        aux("ruviform fader-dock D", 680),
    ]
}

/// The `{"lane": real_catalog::LANE}` spec extras shared by the
/// window-only real cases — spec-level declaration only;
/// `finalize` overwrites `report.environment` post-run.
fn real_window_extras(_: &RealDockContext<'_>) -> ScenarioSpecExtras {
    ScenarioSpecExtras {
        environment: Some(json!({ "lane": LANE })),
        timeout_ms: None,
    }
}

/// `real-editor-attach`/`real-dcomp-pixel` spec extras — the lane
/// marker plus the plugin artifact identity when the binary
/// resolved (what `real_spec` used to stamp under
/// `environment.plugin_artifact`).
fn editor_attach_extras(ctx: &RealDockContext<'_>) -> ScenarioSpecExtras {
    let mut environment = Map::from_iter([("lane".to_string(), json!(LANE))]);
    if let Some(artifact) = ctx.artifact {
        environment.insert("plugin_artifact".to_string(), json!(artifact));
    }
    ScenarioSpecExtras {
        environment: Some(Value::Object(environment)),
        timeout_ms: None,
    }
}

/// The raw `GPUI_DISABLE_DIRECT_COMPOSITION` value for evidence —
/// `null` when unset. GPUI reads it once in `WindowsPlatform::new`
/// at process start, so the recorded value is exactly what this run
/// saw (方式 A' — the Issue #532 audit accepts only `"true"`/`"1"`;
/// any other value is recorded verbatim, never interpreted here).
fn dcomp_env_extra() -> Map<String, Value> {
    Map::from_iter([(
        "gpui_disable_direct_composition".to_string(),
        std::env::var_os("GPUI_DISABLE_DIRECT_COMPOSITION").map_or(Value::Null, |value| {
            Value::String(value.to_string_lossy().into_owned())
        }),
    )])
}

/// [`finalize`] for real-lane reports — merges the raw
/// `GPUI_DISABLE_DIRECT_COMPOSITION` value into `environment` so
/// every JSONL line self-describes which compositor path the
/// process actually took (unset → `null`).
fn finalize_real(
    report: ScenarioReport,
    env: &LaneEnvironment,
    kind: EnvironmentKind,
    artifact: Option<&PluginArtifactEvidence>,
    extra: Map<String, Value>,
) -> ScenarioReport {
    let mut merged = dcomp_env_extra();
    merged.extend(extra);
    finalize(report, env, kind, artifact, merged)
}

/// [`finalize_real`] plus the session's measured primary-window
/// scale factor — stamped into `environment.scale_factor` when the
/// session recorded one (AC4 evidence; `extra` overrides the honest
/// `null` base in `case_environment`). `blocked_reports` keeps
/// [`finalize`] — no session exists there, so `null` stays the
/// honest record.
fn finalize_case(
    report: ScenarioReport,
    ctx: &RealDockContext<'_>,
    kind: EnvironmentKind,
    artifact: Option<&PluginArtifactEvidence>,
    extra: Map<String, Value>,
) -> ScenarioReport {
    let mut merged = extra;
    if let Some(scale_factor) = ctx.session_scale_factor {
        merged.insert("scale_factor".to_string(), json!(scale_factor));
    }
    merged.insert(
        "window_identities".to_string(),
        ctx.window_identities.clone(),
    );
    merged.insert("display_adapters".to_string(), ctx.display_adapters.clone());
    finalize_real(report, ctx.env, kind, artifact, merged)
}

/// The `rf631.plugin-dock-real` catalog rows — session-scoped: the
/// entries' `run` needs the live `RealOsGuiTest`, so the table is
/// produced per call (the entries themselves are `'static` fn items;
/// only the context type carries the session borrow).
/// `blocked_reports` reads the same rows for case ids and required
/// capabilities, so the blocked path can never drift from the live
/// catalog.
#[expect(clippy::too_many_lines)]
fn real_entries<'a>() -> [ScenarioEntry<RealDockContext<'a>>; 34] {
    [
        ScenarioEntry {
            case: "real-window-mount",
            scenario: SCENARIO,
            required: &[ScenarioCapability::SemanticAction],
            spec_extras: real_window_extras,
            run: real_window_mount_case,
        },
        ScenarioEntry {
            case: "real-native-slot",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: real_window_extras,
            run: real_native_slot_case,
        },
        ScenarioEntry {
            case: "real-editor-attach",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_attach_case,
        },
        ScenarioEntry {
            case: "real-editor-retirement",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_retirement_case,
        },
        ScenarioEntry {
            case: "real-capture",
            scenario: SCENARIO,
            required: &[ScenarioCapability::VisualCapture],
            spec_extras: real_window_extras,
            run: real_capture_case,
        },
        ScenarioEntry {
            case: "real-dcomp-pixel",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_pixel_case,
        },
        ScenarioEntry {
            case: "real-dcomp-foreground",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_foreground_case,
        },
        ScenarioEntry {
            case: "real-dcomp-present",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_present_case,
        },
        ScenarioEntry {
            case: "real-dcomp-uncovered",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_uncovered_case,
        },
        ScenarioEntry {
            case: "real-dcomp-bandescape",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_bandescape_case,
        },
        ScenarioEntry {
            case: "real-dcomp-childinv",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_childinv_case,
        },
        ScenarioEntry {
            case: "real-dcomp-rasterfix",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_dcomp_rasterfix_case,
        },
        ScenarioEntry {
            case: "real-multiwindow-focus",
            scenario: SCENARIO,
            required: &[ScenarioCapability::MultiWindow],
            spec_extras: real_window_extras,
            run: real_multiwindow_focus_case,
        },
        ScenarioEntry {
            case: "real-os-input",
            scenario: SCENARIO,
            required: &[ScenarioCapability::RealOsPointerOrKeyboard],
            spec_extras: real_window_extras,
            run: real_os_input_case,
        },
        ScenarioEntry {
            case: "real-command-receipt",
            scenario: SCENARIO,
            required: &[ScenarioCapability::SemanticAction],
            spec_extras: real_window_extras,
            run: real_command_receipt_case,
        },
        ScenarioEntry {
            case: "real-window-dpi",
            scenario: SCENARIO,
            required: &[ScenarioCapability::SemanticAction],
            spec_extras: real_window_extras,
            run: real_window_dpi_case,
        },
        ScenarioEntry {
            case: "real-window-ime",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::Ime,
            ],
            spec_extras: editor_attach_extras,
            run: real_window_ime_case,
        },
        ScenarioEntry {
            case: "real-window-close",
            scenario: SCENARIO,
            required: &[ScenarioCapability::MultiWindow],
            spec_extras: real_window_extras,
            run: real_window_close_case,
        },
        ScenarioEntry {
            case: "real-editor-resize",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_resize_case,
        },
        ScenarioEntry {
            case: "real-editor-redock",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_redock_case,
        },
        ScenarioEntry {
            case: "real-session-terminate",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_terminate_case,
        },
        ScenarioEntry {
            case: "real-session-degraded",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_degraded_case,
        },
        ScenarioEntry {
            case: "real-session-recovery",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_recovery_case,
        },
        ScenarioEntry {
            case: "real-session-timeout",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_timeout_case,
        },
        ScenarioEntry {
            case: "real-editor-visibility",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_visibility_case,
        },
        ScenarioEntry {
            case: "real-editor-input",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_input_case,
        },
        ScenarioEntry {
            case: "real-editor-focus",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_focus_case,
        },
        ScenarioEntry {
            case: "real-editor-popup",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_editor_popup_case,
        },
        ScenarioEntry {
            case: "real-host-popup",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::VisualCapture,
            ],
            spec_extras: editor_attach_extras,
            run: real_host_popup_case,
        },
        ScenarioEntry {
            case: "real-session-crash",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::OutOfProcessPluginHost,
            ],
            spec_extras: real_window_extras,
            run: real_session_crash_case,
        },
        ScenarioEntry {
            case: "real-session-hang",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::OutOfProcessPluginHost,
            ],
            spec_extras: real_window_extras,
            run: real_session_hang_case,
        },
        ScenarioEntry {
            case: "real-session-rt-samethread",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_rt_samethread_case,
        },
        ScenarioEntry {
            case: "real-session-rt-fault",
            scenario: SCENARIO,
            required: &[ScenarioCapability::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_session_rt_fault_case,
        },
        ScenarioEntry {
            case: "real-session-rt-boundary",
            scenario: SCENARIO,
            required: &[
                ScenarioCapability::NativePluginDock,
                ScenarioCapability::OutOfProcessPluginHost,
            ],
            spec_extras: real_window_extras,
            run: real_session_rt_boundary_case,
        },
    ]
}

/// Resolves + hashes + loads the test-plugin cdylib once for the
/// lane and selects its `test_editor` descriptor — only the editor
/// cases consume it. `Err` carries the honest
/// unavailable reason plus whether the artifact was simply absent
/// (`NotRun`) or present-but-broken (`Fail`). There is deliberately
/// no fallback to another descriptor: an editor-less fixture
/// (`test_gain`) would degrade the case back to `Unsupported` and
/// fake the slice's intent — a missing `test_editor` is an honest
/// `Fail`, not a silent retreat.
fn load_plugin(
    env: &LaneEnvironment,
    format: PluginFormat,
) -> Result<PluginPair, PluginUnavailable> {
    let unavailable = |detail: String, prerequisite: bool| PluginUnavailable {
        detail,
        prerequisite,
    };
    let path =
        artifact::resolve_artifact_named(env.plugin_path.as_deref(), &format.fixture_lib_name())
            .map_err(|detail| unavailable(detail, true))?;
    let sha256 = artifact::sha256_hex(&path).map_err(|error| {
        unavailable(
            format!("artifact hash failed for {}: {error}", path.display()),
            false,
        )
    })?;
    let library = PluginLibrary::load(format, &path)
        .map_err(|error| unavailable(format!("{}: {error}", path.display()), false))?;
    let identity = {
        let Some(descriptor) = library
            .descriptors()
            .iter()
            .find(|d| d.name == "test_editor")
        else {
            return Err(unavailable(
                format!(
                    "loaded {} but no `test_editor` descriptor was discovered — \
                     the real-editor-attach case requires the editor fixture \
                     (Issue #630); refusing silent fallback to an editor-less class",
                    path.display()
                ),
                false,
            ));
        };
        (
            descriptor.id.to_string(),
            descriptor.name.to_string(),
            descriptor.vendor.to_string(),
            descriptor.version.to_string(),
        )
    };
    let (plugin_id, name, vendor, version) = identity;
    Ok((
        library,
        PluginArtifactEvidence {
            path: path.display().to_string(),
            sha256,
            plugin_id,
            name,
            vendor,
            version,
        },
    ))
}

// ---------------------------------------------------------------------
// out-of-process (L1) plugin host route — Issue #886 crash/hang lane
// ---------------------------------------------------------------------

/// The resolved L1 route the `real-session-crash`/`real-session-hang`
/// cases instantiate their fixture through — `descriptor` is the
/// lane-discovered `test_editor` identity the spawn handshake
/// field-matches against the child's own `Scanned` report, `program`
/// is the `ruviform-plugin-test-vst3-l1-runner` executable path.
/// `Some` only after [`probe_out_of_process_route`] *proved* the
/// route end-to-end inside the live session — the
/// `OutOfProcessPluginHost` claim follows the proof, never precedes
/// it.
struct OosRoute {
    /// `test_editor`'s descriptor — `Instantiate` selects it.
    descriptor: PluginDescriptor,
    /// The L1 runner executable the route spawns.
    program: std::ffi::OsString,
    editor_class: &'static str,
}

/// Bound on `Instantiate` retries after a pre-mint
/// `SpawnFailed{Timeout}` — the rf#841 signature. A stalled
/// spawn-path wait is an environment deadline event, not a contract
/// verdict: `SpawnFailed` is pre-mint only, so a fresh attempt is
/// the defined recovery. The bound keeps a persistent stall an
/// honest failure instead of an absorbed flake
/// (`l1_fault_test_plugin_e2e.rs`'s `SPAWN_TIMEOUT_RETRIES`
/// precedent).
const OOS_SPAWN_RETRIES: u32 = 3;

/// `Instantiate` with a bounded retry on the pre-mint
/// `SpawnFailed{cause: Timeout}` signature — every attempt is
/// step-recorded; any other error, an exhausted bound, or a
/// non-`Instantiated` reply returns `Err` for the caller's honest
/// step failure (never panics, never absorbs a persistent stall).
fn oos_instantiate(host: &mut PluginHost, plugin_id: &str) -> Result<PluginHandle, String> {
    for attempt in 0..=OOS_SPAWN_RETRIES {
        match host.execute(HostCommand::Instantiate {
            plugin_id: plugin_id.to_owned(),
        }) {
            Ok(HostReply::Instantiated { handle }) => return Ok(handle),
            Ok(other) => return Err(format!("Instantiate replied {other:?}")),
            Err(HostError::SpawnFailed {
                cause: FailureCause::Timeout,
                ..
            }) => {
                if attempt == OOS_SPAWN_RETRIES {
                    return Err(
                        "Instantiate SpawnFailed{Timeout} outlasted the retry bound".to_string()
                    );
                }
            }
            Err(error) => return Err(format!("Instantiate failed: {error}")),
        }
    }
    unreachable!("the loop exits only through `return`")
}

/// The runner executable the `l1-runner` feature builds — use the
/// shared Cargo final-artifact lookup, including internal build-dir
/// test layouts. `None` means the artifact is absent, never a fabricated
/// capability claim.
fn l1_runner_program(format: PluginFormat) -> Option<std::ffi::OsString> {
    ruviform_plugin_core::resolve_workspace_fixture_artifact(None, &format.l1_runner_file_name())
        .ok()
        .map(PathBuf::into_os_string)
}

/// The Issue #886 claim-gate probe — runs once per lane session,
/// inside the live `RealOsGuiTest` window set (claim conditions (a)
/// `cfg!(windows)` and (b) an interactive session are already proven
/// by the caller's reachability). Conditions (c)/(d): the runner
/// executable and the loaded `test_editor` descriptor resolve, the
/// `Dedicated` route spawns a child, and the negotiated capability
/// mask advertises `GUI_FLOATING`. Every step is honestly gated —
/// any failure returns `None`, which keeps
/// `OutOfProcessPluginHost` unclaimed and the two cases at the
/// defined `Unsupported` pre-flight verdict.
fn probe_out_of_process_route(
    plugin: Option<&PluginPair>,
    format: PluginFormat,
) -> Option<OosRoute> {
    if !cfg!(windows) {
        return None;
    }
    let (library, _) = plugin?;
    let descriptor = library
        .descriptors()
        .iter()
        .find(|d| d.name == "test_editor")
        .copied()?;
    let program = l1_runner_program(format)?;
    // The runner resolves the fixture cdylib as its own sibling
    // (`RUVIFORM_L1_REAL_PLUGIN_DIR` unset — the
    // `l1_fault_test_plugin_e2e.rs` convention); confirm the same
    // dir the lane's `load_plugin` found the artifact under.
    let sibling = PathBuf::from(&program)
        .parent()
        .map(|dir| dir.join(format.fixture_lib_name()));
    if !sibling.is_some_and(|path| path.is_file()) {
        return None;
    }
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, program.clone());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    if host.register_out_of_process(spec).is_err() {
        return None;
    }
    let handle = oos_instantiate(&mut host, descriptor.id).ok()?;
    // `Instantiate` succeeded — the child advertised `Hello`. The
    // negotiated GUI mask is the claim's capability proof (d):
    // `GUI_FLOATING` must be set or the floating verb family the
    // crash/hang cases drive would gate-refuse `Unsupported`.
    let floating = host
        .negotiated_gui_capabilities(handle)
        .is_ok_and(|mask| mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0);
    // Teardown is best-effort evidence hygiene — the probe's own
    // verdict was already decided by the negotiation read.
    let _ = host.execute(HostCommand::Destroy { handle });
    floating.then_some(OosRoute {
        descriptor,
        program,
        editor_class: format.editor_hwnd_class(),
    })
}

/// The declarative slot spec for the real window's dock region —
/// zeroed `Hidden` geometry like the `PoC` precedent; the renderer's
/// per-frame projection overwrites it with real layout bounds before
/// `lease_parent` reads it. Declared capabilities match the Windows
/// backend's implemented set exactly (`attach_parent`, `hide_show`,
/// `focus`, `clip`, `z_order`, Windows `out_of_process_parent`) — never
/// claiming keyboard/IME/reparent/resize negotiation the backend refuses.
fn real_slot_spec(window: WindowId, view: ViewInstanceId) -> SlotSpec {
    SlotSpec {
        window,
        view,
        geometry: SlotGeometry {
            rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            scale_factor: 1.0,
        },
        visibility: SlotVisibility::Hidden,
        capabilities: SlotCapabilities {
            attach_parent: Support::Supported,
            hide_show: Support::Supported,
            focus: Support::Supported,
            clip: Support::Supported,
            z_order: Support::Supported,
            out_of_process_parent: if cfg!(target_os = "windows") {
                Support::Supported
            } else {
                Support::Unsupported
            },
            ..SlotCapabilities::default()
        },
    }
}

/// `true` once the renderer's per-frame projection has published a
/// `Visible` spec with non-empty geometry for `slot` — the
/// precondition `lease_parent` needs for a real container rect.
fn slot_projected(gui: &RealOsGuiTest, slot: SurfaceSlotId) -> Result<bool, ScenarioError> {
    Ok(gui.native_slot_spec(slot)?.is_some_and(|spec| {
        matches!(spec.visibility, SlotVisibility::Visible)
            && spec.geometry.rect.width > 0.0
            && spec.geometry.rect.height > 0.0
    }))
}

/// Runs `op`, pushes a `pass`/`fail` step row into `steps`, and
/// returns the value or the formatted halt detail. `extra` merges
/// observation fields (lease seq, token, ...) into the pass row.
fn step<T>(
    steps: &mut Vec<Value>,
    name: &str,
    result: Result<T, ScenarioError>,
    extra: impl FnOnce(&T) -> Value,
) -> Result<T, String> {
    match result {
        Ok(value) => {
            let mut row = json!({ "step": name, "verdict": "pass" });
            if let (Some(object), Value::Object(fields)) = (row.as_object_mut(), extra(&value)) {
                object.extend(fields);
            }
            steps.push(row);
            Ok(value)
        }
        Err(error) => {
            steps.push(json!({
                "step": name,
                "verdict": "fail",
                "error": error.to_string(),
            }));
            Err(format!("{name}: {error}"))
        }
    }
}

/// Records an expected-refusal check: `op` must return `Err`. A
/// `pass` row means the stale/forged lease was rejected; `fail`
/// means it resolved — the ledger-honesty violation this lane
/// exists to catch. Returns whether the refusal held.
fn expect_rejected<T: std::fmt::Debug>(
    steps: &mut Vec<Value>,
    name: &str,
    result: Result<T, ScenarioError>,
) -> bool {
    if let Ok(value) = result {
        steps.push(json!({
            "step": name,
            "verdict": "fail",
            "error": format!("lease resolved unexpectedly: {value:?}"),
        }));
        false
    } else {
        steps.push(json!({ "step": name, "verdict": "pass" }));
        true
    }
}

/// Best-effort teardown on the failure path — the session window
/// teardown destroys everything anyway; errors are ignored because
/// the halt detail is the evidence.
fn bail_slot(
    gui: &RealOsGuiTest,
    window: WindowId,
    slot_key: &ComponentKey,
    slot: SurfaceSlotId,
    lease: Option<SlotLease>,
) {
    let _ = gui.unbind_native_slot(window, slot_key.clone());
    if let Some(lease) = lease {
        let _ = gui.release_native_lease(lease);
    }
    let _ = gui.release_native_slot(slot);
}

/// Teardown of a real slot + lease on the success path: unbind →
/// release lease → release slot. Every failure is recorded in the
/// returned notes — teardown never masks the case verdict.
fn release_real_slot(
    gui: &RealOsGuiTest,
    window: WindowId,
    slot_key: &ComponentKey,
    slot: SurfaceSlotId,
    lease: Option<SlotLease>,
) -> Vec<String> {
    let mut notes = Vec::new();
    if let Err(error) = gui.unbind_native_slot(window, slot_key.clone()) {
        notes.push(format!("unbind_native_slot: {error}"));
    }
    if let Some(lease) = lease
        && let Err(error) = gui.release_native_lease(lease)
    {
        notes.push(format!("release_native_lease: {error}"));
    }
    if let Err(error) = gui.release_native_slot(slot) {
        notes.push(format!("release_native_slot: {error}"));
    }
    notes
}

/// declare → bind → settle-until-projected → `lease_parent` on the
/// real window's canonical surface. Pushes one row per executed op
/// into `steps`; on failure performs best-effort cleanup and returns
/// the halt detail. The caller owns the returned `(slot, lease)`.
fn lease_real_slot(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    steps: &mut Vec<Value>,
) -> Result<(SurfaceSlotId, SlotLease), String> {
    let key = slot_key();
    let slot = step(
        steps,
        "declare_slot",
        gui.declare_native_slot(real_slot_spec(window, view)),
        |_| Value::Null,
    )?;
    if let Err(detail) = step(
        steps,
        "bind_native_slot",
        gui.bind_native_slot(window, key.clone(), slot),
        |()| Value::Null,
    ) {
        bail_slot(gui, window, &key, slot, None);
        return Err(detail);
    }
    let projected = match try_settle_until(gui, |g| slot_projected(g, slot), 120) {
        Ok(projected) => projected,
        Err(error) => {
            steps.push(json!({
                "step": "project_geometry",
                "verdict": "fail",
                "error": error.to_string(),
            }));
            bail_slot(gui, window, &key, slot, None);
            return Err(format!("project_geometry: {error}"));
        }
    };
    if !projected {
        steps.push(json!({
            "step": "project_geometry",
            "verdict": "fail",
            "error": "slot spec never reached Visible with non-empty geometry",
        }));
        bail_slot(gui, window, &key, slot, None);
        return Err(
            "project_geometry: slot spec never reached Visible with non-empty geometry".to_string(),
        );
    }
    steps.push(json!({ "step": "project_geometry", "verdict": "pass" }));
    match step(
        steps,
        "lease_parent",
        gui.lease_native_slot(slot),
        |lease| json!({ "slot_index": lease.index(), "seq": lease.seq() }),
    ) {
        Ok(lease) => Ok((slot, lease)),
        Err(detail) => {
            bail_slot(gui, window, &key, slot, None);
            Err(detail)
        }
    }
}

/// Folds the accumulated step rows into the case outcome — `Err`
/// detail becomes `Fail` (the steps stay as observed evidence), `Ok`
/// extras merge into `observed` on `Pass`.
fn steps_outcome(
    steps: &[Value],
    attempt: Result<Value, String>,
    pass_detail: &str,
    evidence: &[&str],
) -> ScenarioOutcome {
    let mut observed = Map::from_iter([("steps".to_string(), json!(steps))]);
    match attempt {
        Ok(extras) => {
            if let Value::Object(fields) = extras {
                observed.extend(fields);
            }
            let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
            outcome.detail = Some(pass_detail.to_string());
            outcome.observed = Some(Value::Object(observed));
            outcome.evidence = evidence.iter().map(|tag| (*tag).to_string()).collect();
            outcome
        }
        Err(detail) => {
            let mut outcome = fail(detail);
            outcome.observed = Some(Value::Object(observed));
            outcome
        }
    }
}

/// Count of `window`'s recorded lifecycle events equal to `event`
/// — a non-destructive snapshot read, safe inside `settle_until`
/// predicates (the log is append-only for the session).
fn lifecycle_event_count(
    gui: &RealOsGuiTest,
    window: WindowId,
    event: WindowLifecycleEvent,
) -> usize {
    gui.window_events(window)
        .iter()
        .filter(|observed| **observed == event)
        .count()
}

/// The ordered `CloseRequested`/`Destroyed` subsequence of
/// `window`'s lifecycle log — the close-case's verdict-relevant
/// record.
fn close_sequence(gui: &RealOsGuiTest, window: WindowId) -> Vec<&'static str> {
    gui.window_events(window)
        .iter()
        .filter_map(|event| match event {
            WindowLifecycleEvent::CloseRequested => Some("close_requested"),
            WindowLifecycleEvent::Destroyed => Some("destroyed"),
            _ => None,
        })
        .collect()
}

/// Evidence summary of `window`'s recorded lifecycle log — counts
/// per variant, latest geometry-carrying values, and the ordered
/// close-relevant subsequence. Observation only: the log is the
/// app thread's record, never synthesized caller-side.
fn lifecycle_summary(gui: &RealOsGuiTest, window: WindowId) -> Value {
    let events = gui.window_events(window);
    let mut created = 0usize;
    let mut ready = 0usize;
    let mut resized = 0usize;
    let mut moved = 0usize;
    let mut focused = 0usize;
    let mut scale_factor_changed = 0usize;
    let mut latest_resized: Option<(u32, u32)> = None;
    let mut latest_scale_factor: Option<f64> = None;
    let mut close_events: Vec<&'static str> = Vec::new();
    for event in &events {
        match event {
            WindowLifecycleEvent::Created => created += 1,
            WindowLifecycleEvent::Ready => ready += 1,
            WindowLifecycleEvent::Resized { width, height } => {
                resized += 1;
                latest_resized = Some((*width, *height));
            }
            WindowLifecycleEvent::Moved { .. } => moved += 1,
            WindowLifecycleEvent::Focused(_) => focused += 1,
            WindowLifecycleEvent::ScaleFactorChanged { factor } => {
                scale_factor_changed += 1;
                latest_scale_factor = Some(*factor);
            }
            WindowLifecycleEvent::CloseRequested => close_events.push("close_requested"),
            WindowLifecycleEvent::Destroyed => close_events.push("destroyed"),
            _ => {}
        }
    }
    json!({
        "total": events.len(),
        "created": created,
        "ready": ready,
        "resized": resized,
        "moved": moved,
        "focused": focused,
        "scale_factor_changed": scale_factor_changed,
        "latest_resized": latest_resized.map(|(width, height)| json!({
            "width": width,
            "height": height,
        })),
        "latest_scale_factor": latest_scale_factor,
        "close_sequence": close_events,
    })
}

/// `steps`/`observed` JSON for one [`OsWindowGeometry`] — origin,
/// physical client size, and scale factor; the same physical-pixel
/// unit the lifecycle `Resized`/`Moved` events report.
fn geometry_json(geometry: &OsWindowGeometry) -> Value {
    json!({
        "origin_x": geometry.origin_x,
        "origin_y": geometry.origin_y,
        "width": geometry.width,
        "height": geometry.height,
        "scale_factor": geometry.scale_factor,
    })
}

/// JSON projection of one [`ComponentSnapshot`] for semantic-tree
/// evidence — every field type is `Serialize`; the snapshot struct
/// itself is not, so the evidence boundary maps it field-by-field
/// (AC4 — additive, observation only).
fn component_snapshot_json(snapshot: &ComponentSnapshot) -> Value {
    json!({
        "display": snapshot.display,
        "committed": snapshot.committed,
        "phase": snapshot.phase,
        "observed": snapshot.observed,
        "selected": snapshot.selected,
        "mounted": snapshot.mounted,
    })
}

/// One session-scoped window-identity record (AC4 window hash) —
/// `window_id`/`title` are always recorded; `geometry` is the
/// session-start [`OsWindowGeometry`] and `sha256` the digest of a
/// canonical string over window id, title, origin, physical client
/// px, and scale factor (the `real-window-dpi`
/// `window_geometry_sha256` convention, session-scoped instead of
/// per-case). A failed geometry read records `null`s — the
/// identity is never fabricated.
fn window_identity_entry(
    window: WindowId,
    title: &str,
    geometry: Option<OsWindowGeometry>,
) -> Value {
    let base = json!({
        "window_id": window.to_string(),
        "title": title,
    });
    let Some(geometry) = geometry else {
        let mut entry = base;
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("geometry".to_string(), Value::Null);
            obj.insert("sha256".to_string(), Value::Null);
        }
        return entry;
    };
    let canonical = format!(
        "ruviform-plugin-dock-test window-identity v1|{window}|{title}|{},{},{},{},{}",
        geometry.origin_x,
        geometry.origin_y,
        geometry.width,
        geometry.height,
        geometry.scale_factor,
    );
    let digest = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    let mut entry = base;
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("geometry".to_string(), geometry_json(&geometry));
        obj.insert("sha256".to_string(), json!(digest));
    }
    entry
}

/// The session-scoped display-adapter inventory projected to
/// evidence JSON (AC4 'OS and GPU' — the GPU portion):
/// `source`/`supported`/`truncated`/`error` provenance fields plus
/// each adapter's GDI identity (`device_name`/`device_string`/
/// `device_id`/`device_key`, raw `state_flags`, and the decoded
/// `primary`/`attached_to_desktop` bits) and its monitor census.
/// Observation only — never a verdict input, and the GDI
/// display-adapter view never claims which device the renderer
/// composited on.
fn display_adapters_json(inventory: &osgpu::DisplayAdapters) -> Value {
    json!({
        "source": "EnumDisplayDevicesW",
        "supported": inventory.supported,
        "truncated": inventory.truncated,
        "error": inventory.error,
        "adapters": inventory.adapters.iter().map(|adapter| json!({
            "index": adapter.index,
            "device_name": adapter.device_name,
            "device_string": adapter.device_string,
            "device_id": adapter.device_id,
            "device_key": adapter.device_key,
            "state_flags": adapter.state_flags,
            "attached_to_desktop": adapter.attached_to_desktop,
            "primary": adapter.primary,
            "monitors": adapter.monitors.iter().map(|monitor| json!({
                "index": monitor.index,
                "device_name": monitor.device_name,
                "device_string": monitor.device_string,
                "device_id": monitor.device_id,
                "device_key": monitor.device_key,
                "state_flags": monitor.state_flags,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// SHA-256 hex of raw RGBA8 pixel bytes — the canonical
/// `capture_sha256` evidence digest (AC4): identical captures
/// produce identical digests across runs without storing pixels.
fn rgba_sha256(rgba: &[u8]) -> String {
    format!("{:x}", Sha256::digest(rgba))
}

/// The fail-closed reports for a session that never started —
/// `NotRun` + `observed.environment_blocked`, the
/// `test-ui-real-scenario` precedent. `environment_kind` stays the
/// honest "no real environment produced this" bucket; nothing
/// executed, so `RealWindow` is never claimed here. Case ids and
/// required capabilities come from [`real_entries`] — the same
/// catalog rows the live path runs.
fn blocked_reports(
    run_id: &RunId,
    env: &LaneEnvironment,
    artifact: Option<&PluginArtifactEvidence>,
    detail: &str,
    format: PluginFormat,
) -> Vec<ScenarioReport> {
    // `'static` context: only entry metadata is read here — no
    // `RealDockContext` is ever constructed on this path.
    let entries: Vec<ScenarioEntry<RealDockContext<'static>>> = format.entries();
    entries
        .iter()
        .map(|entry| {
            let mut report = ScenarioReport::new(
                run_id.clone(),
                ScenarioId::new(entry.scenario),
                Some(CaseId::new(entry.case)),
                ScenarioDriver::RealOs,
            );
            report.required = entry.required.iter().copied().collect();
            report.verdict = ScenarioVerdict::NotRun;
            report.detail = Some(detail.to_string());
            report.observed = Some(json!({
                "observed": "environment_blocked",
                "detail": detail,
            }));
            finalize_real(
                report,
                env,
                EnvironmentKind::DeterministicBackend,
                artifact,
                Map::new(),
            )
        })
        .collect()
}

/// `--blocked-probe` reports — the fail-closed mapping a
/// `RealOsGuiTest::run` startup failure produces (verdict,
/// `observed`, and `environment_kind` identical; artifact evidence
/// aside, since no session resolved one), generated WITHOUT
/// opening a session so the proof is deterministic on any host
/// (interactive or headless). The detail string says plainly that
/// no session start was attempted — these reports evidence the
/// *mapping*, never an observed headless run.
#[must_use]
pub fn blocked_probe(env: &LaneEnvironment) -> Vec<ScenarioReport> {
    blocked_probe_with_format(env, PluginFormat::Vst3)
}

/// [`blocked_probe`] parametrized over [`PluginFormat`] — the CLAP
/// catalog's own rows produce the same fail-closed `NotRun` +
/// `observed.environment_blocked` mapping under their own run id
/// (Issue #630 AC4 CLAP leg).
#[must_use]
pub fn blocked_probe_with_format(
    env: &LaneEnvironment,
    format: PluginFormat,
) -> Vec<ScenarioReport> {
    blocked_reports(
        &RunId::new(format.run_id()),
        env,
        None,
        "blocked-probe: RealOsGuiTest session start not attempted — \
         exercising the fail-closed mapping a headless host hits",
        format,
    )
}

/// Self-check for the blocked-probe lane: every report must be
/// `NotRun` + `observed.environment_blocked` and none may claim
/// `environment_kind == "real-window"` — the fail-closed shape a
/// headless host must produce. Returns violation strings; empty
/// means the shape held for every catalog row.
#[must_use]
pub fn blocked_probe_violations(reports: &[ScenarioReport]) -> Vec<String> {
    blocked_probe_violations_with_format(reports, PluginFormat::Vst3)
}

/// [`blocked_probe_violations`] parametrized over [`PluginFormat`]
/// — checks `reports` against the format's own catalog rows.
#[must_use]
pub fn blocked_probe_violations_with_format(
    reports: &[ScenarioReport],
    format: PluginFormat,
) -> Vec<String> {
    let entries: Vec<ScenarioEntry<RealDockContext<'static>>> = format.entries();
    let mut violations = Vec::new();
    if reports.len() != entries.len() {
        violations.push(format!(
            "report count {} != catalog rows {}",
            reports.len(),
            entries.len()
        ));
    }
    for (index, report) in reports.iter().enumerate() {
        let case = report
            .case
            .as_ref()
            .map_or_else(|| format!("row[{index}]"), |id| id.as_str().to_string());
        if report.verdict != ScenarioVerdict::NotRun {
            violations.push(format!("{case}: verdict {:?} != NotRun", report.verdict));
        }
        if let Some(entry) = entries.get(index)
            && report.case.as_ref().map(CaseId::as_str) != Some(entry.case)
        {
            violations.push(format!(
                "{case}: case id does not match catalog row {index} ({})",
                entry.case
            ));
        }
        if report.driver != ScenarioDriver::RealOs {
            violations.push(format!("{case}: driver {:?} != RealOs", report.driver));
        }
        let observed_ok = report
            .observed
            .as_ref()
            .and_then(|observed| observed["observed"].as_str())
            == Some("environment_blocked");
        if !observed_ok {
            violations.push(format!("{case}: observed.environment_blocked missing"));
        }
        let kind = report
            .environment
            .as_ref()
            .and_then(|env| env["environment_kind"].as_str());
        match kind {
            Some("real-window") => {
                violations.push(format!("{case}: claims environment_kind=real-window"));
            }
            None => {
                violations.push(format!("{case}: environment_kind missing"));
            }
            _ => {}
        }
    }
    violations
}

// ---------------------------------------------------------------------
// case: real-window-mount (semantic mount proof on a real OS window)
// ---------------------------------------------------------------------

/// `real-window-mount`: the dock `ViewSpec` mounts into a real OS
/// window and its `NativeSlot` component resolves + observes through
/// the semantic port — contract evidence that the real window hosts
/// the declared slot region (not yet dock evidence).
fn real_window_mount_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        let key = slot_key();
        let target = gui.resolve_target(&TargetQuery::new(window, view).component(key.clone()))?;
        gui.observe(&target, &key)?;
        // AC4 semantic-tree evidence — the full mounted
        // `plugin_dock_view_spec` walk (every component key the host
        // mounted, tab aliases included): observation only, never a
        // verdict input; an unobservable component records `null`
        // rather than a fabricated tree.
        let tree = semantic_tree_json(&mut *gui, window, view, &plugin_dock_view_spec());
        let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
        outcome.detail = Some(format!(
            "real OS window mounts plugin_dock_view_spec; NativeSlot \
             `{PLUGIN_DOCK_SLOT_KEY}` resolved and observed"
        ));
        outcome.observed = Some(json!({
            "window": window.to_string(),
            "component": PLUGIN_DOCK_SLOT_KEY,
            "semantic_tree": Value::Object(tree),
        }));
        outcome
            .evidence
            .push("real-window:semantic-mount:plugin.editor".to_string());
        Ok(outcome)
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// case: real-native-slot (declare→bind→project→lease→validate→token→release)
// ---------------------------------------------------------------------

/// The native-slot attempt after `lease_real_slot`: validate the
/// live lease, observe `container_token`, release everything, then
/// prove the released and forged payloads no longer resolve —
/// returning the observation extras on success.
fn native_slot_attempt(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    steps: &mut Vec<Value>,
) -> Result<Value, String> {
    let key = slot_key();
    let (slot, lease) = lease_real_slot(gui, window, view, steps)?;

    let info = match step(
        steps,
        "validate_lease",
        gui.validate_native_lease(lease),
        |info| {
            json!({
                "slot_index": info.slot.index(),
                "slot_generation": info.slot.generation(),
                "seq": info.seq,
            })
        },
    ) {
        Ok(info) => info,
        Err(detail) => {
            bail_slot(gui, window, &key, slot, Some(lease));
            return Err(detail);
        }
    };

    let token = match gui.native_container_token(slot) {
        Ok(Some(token)) => {
            steps.push(json!({
                "step": "container_token",
                "verdict": "pass",
                "token": token,
            }));
            token
        }
        outcome => {
            let detail = match outcome {
                Ok(None) => "no live container after lease_parent".to_string(),
                Err(error) => error.to_string(),
                Ok(Some(_)) => unreachable!("handled above"),
            };
            steps.push(json!({
                "step": "container_token",
                "verdict": "fail",
                "error": detail,
            }));
            bail_slot(gui, window, &key, slot, Some(lease));
            return Err(format!("container_token: {detail}"));
        }
    };

    // Success-path teardown with recorded notes.
    let notes = release_real_slot(gui, window, &key, slot, Some(lease));
    if notes.is_empty() {
        steps.push(json!({ "step": "release", "verdict": "pass" }));
    } else {
        steps.push(json!({
            "step": "release",
            "verdict": "note",
            "detail": notes.join("; "),
        }));
    }

    // Post-release honesty: the dead lease and a forged payload must
    // never resolve again — validate AND redeem both refuse.
    let mut honest = true;
    honest &= expect_rejected(
        steps,
        "released_lease_rejected",
        gui.validate_native_lease(lease),
    );
    honest &= expect_rejected(
        steps,
        "released_lease_redeem_rejected",
        gui.redeem_native_lease(lease.raw()),
    );
    honest &= expect_rejected(
        steps,
        "forged_lease_rejected",
        gui.validate_native_lease(SlotLease::new(u64::MAX)),
    );
    if !honest {
        return Err("stale/forged lease resolved against the live ledger — \
             a released or invented payload must never reach a real HWND"
            .to_string());
    }

    Ok(json!({
        "container_token": token,
        "lease_seq": lease.seq(),
        "slot_index": info.slot.index(),
    }))
}

/// `real-native-slot`: the full slot lifecycle on the real window's
/// canonical surface — declare → bind → renderer projection →
/// `lease_parent` (real container HWND) → `validate_lease` →
/// `container_token` observation → unbind/release → stale/forged
/// lease rejection. Every executed step is a `pass`/`fail` row in
/// `observed.steps`; the first failure halts the sequence honestly.
fn real_native_slot_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        let mut steps = Vec::new();
        let attempt = native_slot_attempt(gui, window, view, &mut steps);
        Ok(steps_outcome(
            &steps,
            attempt,
            "real OS window: NativeSlot declare → bind → renderer \
             projection → lease_parent (real container HWND) → \
             validate_lease → container_token → release → stale/forged \
             lease rejection — every step executed on the live session",
            &[
                "native-slot:declare-slot",
                "native-slot:bind",
                "native-slot:project-geometry",
                "native-slot:lease-parent",
                "native-slot:validate-lease",
                "native-slot:container-token",
                "native-slot:release",
                "native-slot:lease-rejection",
            ],
        ))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// OS child-HWND observation (real-editor-attach — query-only Win32)
// ---------------------------------------------------------------------

/// The attach-phase contract checks for one observed child HWND.
#[derive(Debug, Clone)]
struct ChildAttachFacts {
    /// `GetParent(child) == container` — the plugin parented its
    /// editor into the leased container, not elsewhere.
    parent_matches: bool,
    /// `IsWindowVisible(child) != 0` — visible through the whole
    /// ancestor chain at observation time.
    visible: bool,
    /// `IsWindow(child) != 0` while attached.
    alive: bool,
}

/// Facts recorded for one observed child HWND — plain integers and
/// booleans so no Win32 type crosses into `observed`/evidence (the
/// same `u64`-narrowed-handle convention as `container_token`).
#[derive(Debug, Clone)]
struct ChildWindowFacts {
    /// The child HWND value as `u64`.
    hwnd: u64,
    /// `GetWindowThreadProcessId(child)` — the thread that created
    /// the child (the thread `attached` ran on).
    thread_id: u32,
    /// `GetWindowRect(child)` width/height in device pixels — the
    /// editor-op effect oracle for `set_size` (the plugin's `onSize`
    /// resizes its own window; the host only reports the size).
    width: i32,
    /// `GetWindowRect(child)` height in device pixels — see `width`.
    height: i32,
    /// `GetWindowTextW(child)` — the fixture stamps its attach
    /// generation here (`rvf-test-editor-attach-{n}`), the reliable
    /// detach/`removed` + `attached` recreation marker (an HWND
    /// value alone can be reused by Windows).
    title: String,
    /// The three attach-phase checks, taken while the lease is live.
    attach: ChildAttachFacts,
    /// `IsWindow(child) == 0` after `session.close` — the plugin's
    /// `removed()` → `DestroyWindow` effect, observed post-detach.
    destroyed: bool,
}

/// The phase-1 OS observation of the editor child — `supported` is
/// `false` off-Windows where no HWND concept exists (the case then
/// records `Unsupported` for the observation half honestly).
#[derive(Debug)]
struct ChildWindowObservation {
    /// Every descendant `EnumChildWindows` found under the
    /// container (the API recurses), in enumeration order.
    children: Vec<ChildWindowFacts>,
    /// `GetCurrentThreadId` — the scenario caller thread that drove
    /// `session.open`/`attached` (the thread-affinity record).
    caller_thread: u32,
    /// `GetWindowThreadProcessId(container)` — the thread owning
    /// the container HWND's message pump (the GPUI app thread).
    container_thread: u32,
    /// `false` off-Windows — no child-HWND observation exists there.
    supported: bool,
}

/// Query-only style/class/ownership inventory for one HWND — the
/// facts the `EnumChildWindows` contract facts do not carry:
/// `GWL_STYLE`/`GWL_EXSTYLE` raw bits, the window class name and
/// `GCL_STYLE` bits, the owning thread/process, and the parent
/// HWND. `real-dcomp-childinv` records this per docked child,
/// container, and GPUI root to diagnose why the child's raster
/// never reaches the composed screen (Issue #532).
#[derive(Debug)]
struct WindowInventory {
    /// The queried HWND echoed back.
    hwnd: u64,
    /// `false` off-Windows — no HWND inventory exists there.
    supported: bool,
    /// `IsWindow(hwnd)` — a dead handle reports `None`/`Err`
    /// fields, never fabricated values.
    alive: bool,
    /// `GetWindowLongPtrW(hwnd, GWL_STYLE)` — raw bits, or the read
    /// error (a `0` style with a real last-error is a failure, not
    /// a style-less window).
    style: Result<u64, String>,
    /// `GetWindowLongPtrW(hwnd, GWL_EXSTYLE)` — raw bits or error.
    exstyle: Result<u64, String>,
    /// `GetClassNameW` — the window class identity, or error.
    class_name: Result<String, String>,
    /// `GetClassLongPtrW(hwnd, GCL_STYLE)` — class-style bits;
    /// `CS_PARENTDC`/`CS_OWNDC`/`CS_CLASSDC` decide the window's DC
    /// ownership. `None` when dead; read errors surface as `Err`.
    class_style: Result<u64, String>,
    /// `GetWindowThreadProcessId` — the thread that owns the HWND's
    /// message queue (cross-thread mutation diagnosis).
    thread_id: Option<u32>,
    /// Owning process id from the same call.
    process_id: Option<u32>,
    /// `GetParent(hwnd)` — the immediate parent, `None` when `0`
    /// (top-level or unparented).
    parent: Option<u64>,
}

/// Windows implementation — query-only Win32 (`poc.rs` precedent):
/// enumeration and property reads only; this module never creates,
/// destroys, moves, or messages a window.
#[cfg(windows)]
mod oschild {
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, RECT, SetLastError};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, GCL_STYLE, GWL_EXSTYLE, GWL_STYLE, GetClassLongPtrW, GetClassNameW,
        GetParent, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    };

    use super::{ChildAttachFacts, ChildWindowFacts, ChildWindowObservation, WindowInventory};

    /// Collects `container`'s descendant child HWNDs (the
    /// `EnumChildWindows` walk recurses) and their contract
    /// facts, plus the caller/container owning thread ids.
    /// `container` is the opaque `container_token` `u64` (= the
    /// container HWND on Windows). Query-only — safe on any thread.
    #[expect(unsafe_code)]
    pub(super) fn observe(container: u64) -> ChildWindowObservation {
        unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
            // SAFETY: `lparam` is the `*mut Vec<u64>` the caller
            // passed; it outlives this synchronous enumeration.
            unsafe { (*(lparam as *mut Vec<u64>)).push(hwnd as usize as u64) };
            1
        }
        let mut found: Vec<u64> = Vec::new();
        // SAFETY: query-only enumeration; `found` outlives the call.
        unsafe {
            EnumChildWindows(container as HWND, Some(collect), &raw mut found as LPARAM);
        }
        // SAFETY: query-only thread-id reads.
        let (caller_thread, container_thread) = unsafe {
            let mut pid = 0u32;
            (
                GetCurrentThreadId(),
                GetWindowThreadProcessId(container as HWND, &raw mut pid),
            )
        };
        let children = found
            .into_iter()
            .map(|hwnd| {
                // SAFETY: query-only property reads on an HWND this
                // enumeration just returned — still valid while the
                // lease (and thus the container) is held.
                unsafe {
                    let mut pid = 0u32;
                    let mut rect = RECT::default();
                    GetWindowRect(hwnd as HWND, &raw mut rect);
                    ChildWindowFacts {
                        hwnd,
                        thread_id: GetWindowThreadProcessId(hwnd as HWND, &raw mut pid),
                        width: rect.right - rect.left,
                        height: rect.bottom - rect.top,
                        title: window_text(hwnd),
                        attach: ChildAttachFacts {
                            parent_matches: GetParent(hwnd as HWND) == container as HWND,
                            visible: IsWindowVisible(hwnd as HWND) != 0,
                            alive: IsWindow(hwnd as HWND) != 0,
                        },
                        destroyed: false,
                    }
                }
            })
            .collect();
        ChildWindowObservation {
            children,
            caller_thread,
            container_thread,
            supported: true,
        }
    }

    /// `GetWindowTextW` as a `String` — empty on any failure (a
    /// title is evidence garnish, never a verdict input by itself).
    /// Query-only.
    #[expect(unsafe_code)]
    #[expect(clippy::cast_sign_loss)]
    fn window_text(hwnd: u64) -> String {
        // SAFETY: query-only; `hwnd` is an HWND this enumeration just
        // returned.
        unsafe {
            let len = GetWindowTextLengthW(hwnd as HWND);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), len + 1);
            if got <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..got as usize])
        }
    }

    /// `IsWindow(hwnd) != 0` — the editor-op effect oracles use this
    /// to prove a pre-op child really died (`removed()` →
    /// `DestroyWindow`) before the op's replacement was observed.
    /// Query-only; accepts any HWND value.
    #[expect(unsafe_code)]
    pub(super) fn is_alive(hwnd: u64) -> bool {
        // SAFETY: query-only handle-validity check.
        unsafe { IsWindow(hwnd as HWND) != 0 }
    }

    /// `GetFocus()` — the HWND holding focus in the CALLING thread's
    /// input queue (`None` when the queue has no focus window).
    /// Per-queue by Win32 contract: the editor-focus oracles read it
    /// on the scenario caller thread, the same thread the fixture's
    /// real `SetFocus(child)` runs on; the container HWND lives on
    /// the GPUI app thread and can never appear here. Query-only.
    #[expect(unsafe_code)]
    pub(super) fn focused_hwnd() -> Option<u64> {
        // SAFETY: query-only; `GetFocus` has no parameters and
        // reports the calling thread's own queue state.
        let hwnd = unsafe { GetFocus() };
        (!hwnd.is_null()).then_some(hwnd as usize as u64)
    }

    /// One `GetWindowLongPtrW` read with the `SetLastError(0)`
    /// disambiguation — a `0` return is a valid value only when
    /// `GetLastError` stays `0` (the `osmut` exstyle reader's
    /// convention).
    #[expect(unsafe_code)]
    fn window_long(hwnd: u64, index: i32, name: &str) -> Result<u64, String> {
        // SAFETY: query-only window-long read.
        unsafe {
            SetLastError(0);
            let raw = GetWindowLongPtrW(hwnd as HWND, index);
            if raw == 0 {
                let error = GetLastError();
                if error != 0 {
                    return Err(format!("{name} failed (win32 error {error})"));
                }
            }
            u64::try_from(raw).map_err(|_| format!("{name} value does not fit u64"))
        }
    }

    /// `GetClassNameW` into a `String` — 256 UTF-16 code units is
    /// the documented class-name limit. `0` returned means failure.
    #[expect(unsafe_code)]
    fn class_name(hwnd: u64) -> Result<String, String> {
        // SAFETY: query-only; `buf` outlives the call and the
        // returned length is bounded by the buffer size.
        unsafe {
            let mut buf = [0u16; 256];
            let len = GetClassNameW(
                hwnd as HWND,
                buf.as_mut_ptr(),
                i32::try_from(buf.len()).unwrap_or(0),
            );
            if len <= 0 {
                return Err(format!(
                    "GetClassNameW failed (win32 error {})",
                    GetLastError()
                ));
            }
            Ok(String::from_utf16_lossy(
                &buf[..usize::try_from(len).unwrap_or(0)],
            ))
        }
    }

    /// `GetClassLongPtrW(hwnd, GCL_STYLE)` — class-style bits with
    /// the same last-error disambiguation as [`window_long`].
    #[expect(unsafe_code)]
    fn class_style(hwnd: u64) -> Result<u64, String> {
        // SAFETY: query-only class-long read.
        unsafe {
            SetLastError(0);
            let raw = GetClassLongPtrW(hwnd as HWND, GCL_STYLE);
            if raw == 0 {
                let error = GetLastError();
                if error != 0 {
                    return Err(format!(
                        "GetClassLongPtrW(GCL_STYLE) failed (win32 error {error})"
                    ));
                }
            }
            u64::try_from(raw).map_err(|_| "GCL_STYLE value does not fit u64".to_string())
        }
    }

    /// The query-only style/class/ownership inventory for one HWND
    /// — `real-dcomp-childinv`'s child-level record. Dead handles
    /// report `alive: false` with `Err`/`None` fields, never
    /// fabricated values.
    #[expect(unsafe_code)]
    pub(super) fn inventory(hwnd: u64) -> WindowInventory {
        // SAFETY: every read below is a query-only Win32 getter —
        // nothing creates, destroys, moves, re-styles, or messages
        // the window.
        unsafe {
            let alive = IsWindow(hwnd as HWND) != 0;
            let (thread_id, process_id) = if alive {
                let mut pid = 0u32;
                let tid = GetWindowThreadProcessId(hwnd as HWND, &raw mut pid);
                (Some(tid), Some(pid))
            } else {
                (None, None)
            };
            let parent = alive.then(|| {
                let parent = GetParent(hwnd as HWND);
                (!parent.is_null()).then_some(parent as usize as u64)
            });
            WindowInventory {
                hwnd,
                supported: true,
                alive,
                style: if alive {
                    window_long(hwnd, GWL_STYLE, "GetWindowLongPtrW(GWL_STYLE)")
                } else {
                    Err("dead HWND".to_string())
                },
                exstyle: if alive {
                    window_long(hwnd, GWL_EXSTYLE, "GetWindowLongPtrW(GWL_EXSTYLE)")
                } else {
                    Err("dead HWND".to_string())
                },
                class_name: if alive {
                    class_name(hwnd)
                } else {
                    Err("dead HWND".to_string())
                },
                class_style: if alive {
                    class_style(hwnd)
                } else {
                    Err("dead HWND".to_string())
                },
                thread_id,
                process_id,
                parent: parent.flatten(),
            }
        }
    }

    /// An observation for the no-container-token path — the platform
    /// supports observation but there is nothing to enumerate, so
    /// the child checks fail honestly downstream.
    #[expect(unsafe_code)]
    pub(super) fn empty() -> ChildWindowObservation {
        // SAFETY: query-only.
        let caller_thread = unsafe { GetCurrentThreadId() };
        ChildWindowObservation {
            children: Vec::new(),
            caller_thread,
            container_thread: 0,
            supported: true,
        }
    }

    /// Post-close verification — `IsWindow(child) == 0` for every
    /// recorded child (the `removed()` → `DestroyWindow` effect).
    #[expect(unsafe_code)]
    pub(super) fn mark_destroyed(observation: &mut ChildWindowObservation) {
        for child in &mut observation.children {
            // SAFETY: query-only; `IsWindow` accepts any HWND value —
            // a destroyed handle simply reports false.
            child.destroyed = unsafe { IsWindow(child.hwnd as HWND) } == 0;
        }
    }
}

/// Non-Windows stub — the `NativePluginDock` capability (and thus
/// this case body) is Windows-only, so this path is unreachable in
/// practice; it exists so the crate compiles on every target and an
/// accepted open would record `Unsupported`, never a fabricated
/// observation.
#[cfg(not(windows))]
mod oschild {
    use super::ChildWindowObservation;

    fn unsupported() -> ChildWindowObservation {
        ChildWindowObservation {
            children: Vec::new(),
            caller_thread: 0,
            container_thread: 0,
            supported: false,
        }
    }

    /// Always the unsupported, empty observation off-Windows.
    pub(super) fn observe(_container: u64) -> ChildWindowObservation {
        unsupported()
    }

    /// Same unsupported answer for the no-container path.
    pub(super) fn empty() -> ChildWindowObservation {
        unsupported()
    }

    /// No HWND concept off-Windows — never alive.
    pub(super) fn is_alive(_hwnd: u64) -> bool {
        false
    }

    /// No HWND concept off-Windows — never a focused HWND.
    pub(super) fn focused_hwnd() -> Option<u64> {
        None
    }

    /// No HWND concept off-Windows — always the unsupported,
    /// dead-handle inventory.
    pub(super) fn inventory(hwnd: u64) -> super::WindowInventory {
        super::WindowInventory {
            hwnd,
            supported: false,
            alive: false,
            style: Err("unsupported".to_string()),
            exstyle: Err("unsupported".to_string()),
            class_name: Err("unsupported".to_string()),
            class_style: Err("unsupported".to_string()),
            thread_id: None,
            process_id: None,
            parent: None,
        }
    }

    /// No-op off-Windows — there are never children to mark.
    pub(super) fn mark_destroyed(_observation: &mut ChildWindowObservation) {}
}

/// Records a failed observation step and remembers the first
/// failure for the verdict detail — a violated invariant is never
/// hidden behind a later pass.
fn record_obs_fail(
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
    name: &str,
    detail: impl Into<String>,
) {
    let detail = detail.into();
    if failure.is_none() {
        *failure = Some(format!("{name}: {detail}"));
    }
    steps.push(json!({
        "step": name,
        "verdict": "fail",
        "error": detail,
    }));
}

/// The verdict-carrying result of the post-open child-HWND
/// observation — `verified` gates `Pass`; `failure` names the first
/// violated check for the `Fail` detail; `extras` merges into
/// `observed`.
struct ChildVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every contract check agreed: children exist under the
    /// container, parented, visible, live; destroyed after close;
    /// session concluded with `[Attached{Docked}, Closed]` events.
    verified: bool,
    /// First violated check (`name: detail`) for the `Fail` detail.
    failure: Option<String>,
    /// `observed` extras — container/child HWND ids, thread ids,
    /// drained events.
    extras: Value,
}

/// Phase-1 attach checks while the editor is still attached:
/// `child_enumerated` (at least one real child HWND under the
/// container), `child_contract` (every child parented into the
/// container, visible, alive), and `thread_affinity` (owning thread
/// ids recorded as observation — the Issue #389 D1 deviation is a
/// documented fact, never a verdict input). Returns whether every
/// check agreed.
fn check_attached_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let mut ok = true;

    // child_enumerated — at least one real child HWND under the
    // container.
    if observation.children.is_empty() {
        record_obs_fail(
            steps,
            failure,
            "child_enumerated",
            "EnumChildWindows found no child under the container HWND",
        );
        ok = false;
    } else {
        let children: Vec<Value> = observation
            .children
            .iter()
            .map(|child| {
                json!({
                    "hwnd": child.hwnd,
                    "parent_matches": child.attach.parent_matches,
                    "visible": child.attach.visible,
                    "alive": child.attach.alive,
                    "thread_id": child.thread_id,
                })
            })
            .collect();
        steps.push(json!({
            "step": "child_enumerated",
            "verdict": "pass",
            "container": container,
            "count": observation.children.len(),
            "children": children,
        }));
    }

    // child_contract — every observed child parented into the
    // container, visible, and alive.
    if observation.children.is_empty() {
        record_obs_fail(steps, failure, "child_contract", "no children to check");
        ok = false;
    } else {
        let violations: Vec<String> = observation
            .children
            .iter()
            .enumerate()
            .filter_map(|(index, child)| {
                let mut problems = Vec::new();
                if !child.attach.parent_matches {
                    problems.push("parent-mismatch");
                }
                if !child.attach.visible {
                    problems.push("invisible");
                }
                if !child.attach.alive {
                    problems.push("not-alive");
                }
                (!problems.is_empty()).then(|| {
                    format!(
                        "child[{index}] hwnd={:#x}: {}",
                        child.hwnd,
                        problems.join("+")
                    )
                })
            })
            .collect();
        if violations.is_empty() {
            steps.push(json!({ "step": "child_contract", "verdict": "pass" }));
        } else {
            record_obs_fail(
                steps,
                failure,
                "child_contract",
                format!("child HWND contract violated: {}", violations.join("; ")),
            );
            ok = false;
        }
    }

    // thread_affinity — recorded as `note`, never a verdict input:
    // the Issue #389 D1 contract wants attach on the container
    // HWND's pump-owning thread; the scenario drives `open` on its
    // own caller thread. The ids are evidence and the deviation is
    // a documented observation — not a Pass criterion, never
    // hidden, and not dressed up as a passed check.
    steps.push(json!({
        "step": "thread_affinity",
        "verdict": "note",
        "caller_thread": observation.caller_thread,
        "container_thread": observation.container_thread,
        "child_threads": observation
            .children
            .iter()
            .map(|child| child.thread_id)
            .collect::<Vec<_>>(),
        "note": "session.open/attached ran on the scenario caller \
                 thread, not the container HWND's pump-owning \
                 thread — Issue #389 D1 deviation recorded as \
                 observation, not a Pass criterion",
    }));
    ok
}

/// Phase-2 close — `session.close` runs the production `close_gui`
/// → `removed()` → `DestroyWindow` path. The rejecting redeemer is
/// never consulted (close carries no lease).
fn close_editor_session(
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    match sessions.session_mut(session_id).map(|session| {
        let mut close_ops = rejecting_editor_ops(host, handle);
        session.close(&mut close_ops)
    }) {
        Some(Ok(())) => {
            steps.push(json!({ "step": "session.close", "verdict": "pass" }));
            true
        }
        Some(Err(error)) => {
            record_obs_fail(steps, failure, "session.close", error.to_string());
            false
        }
        None => {
            record_obs_fail(
                steps,
                failure,
                "session.close",
                "editor session vanished before close",
            );
            false
        }
    }
}

/// Phase-3 post-detach check — every recorded child must be dead
/// (`IsWindow(child) == 0`, the `removed()` → `DestroyWindow`
/// effect). Runs only on Windows; the caller skips it off-Windows
/// where the `child_hwnd_observation` row already recorded
/// `unsupported`.
fn check_detached_children(
    observation: &mut ChildWindowObservation,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    oschild::mark_destroyed(observation);
    if observation.children.is_empty() {
        record_obs_fail(
            steps,
            failure,
            "child_hwnd_detached",
            "no children recorded — nothing to verify destroyed",
        );
        return false;
    }
    let alive: Vec<String> = observation
        .children
        .iter()
        .filter(|child| !child.destroyed)
        .map(|child| format!("hwnd={:#x}", child.hwnd))
        .collect();
    if alive.is_empty() {
        steps.push(json!({
            "step": "child_hwnd_detached",
            "verdict": "pass",
            "children": observation
                .children
                .iter()
                .map(|child| json!({
                    "hwnd": child.hwnd,
                    "destroyed": child.destroyed,
                }))
                .collect::<Vec<_>>(),
        }));
        true
    } else {
        record_obs_fail(
            steps,
            failure,
            "child_hwnd_detached",
            format!(
                "child HWND(s) still alive after close: {}",
                alive.join(", ")
            ),
        );
        false
    }
}

/// The graceful-close event tail a plain docked attach must
/// produce — `[Attached{Docked}, Closed]`.
const ATTACH_CLOSE_EVENTS: &[EditorSessionEvent] = &[
    EditorSessionEvent::Attached {
        mode: AttachMode::Docked,
    },
    EditorSessionEvent::Closed,
];

/// Phase-4 session convergence — `Closed`+`concluded` and the
/// drained event stream must equal `expected` exactly; an
/// unexpected event (degrade, failure, terminate) is a contract
/// surprise, never a pass. Returns the checks' outcome plus the
/// rendered event list for `observed`.
fn check_session_converged(
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
    expected: &[EditorSessionEvent],
) -> (bool, Vec<String>) {
    let mut ok = true;
    if session_closed_concluded(sessions, session_id) {
        steps.push(json!({ "step": "session_concluded", "verdict": "pass" }));
    } else {
        record_obs_fail(
            steps,
            failure,
            "session_concluded",
            "session did not converge to Closed+concluded",
        );
        ok = false;
    }

    let events = sessions
        .session_mut(session_id)
        .map_or_else(Vec::new, PluginEditorSession::drain_events);
    let rendered = events_debug(&events);
    if events.as_slice() == expected {
        steps.push(json!({
            "step": "session_events",
            "verdict": "pass",
            "events": rendered,
        }));
    } else {
        record_obs_fail(
            steps,
            failure,
            "session_events",
            format!(
                "unexpected session event sequence: expected {:?}, got {rendered:?}",
                events_debug(expected)
            ),
        );
        ok = false;
    }
    (ok, rendered)
}

/// `observed` extras — container/child HWND ids, owning thread ids,
/// and the drained event list.
fn child_extras(
    container: Option<u64>,
    observation: &ChildWindowObservation,
    events: &[String],
) -> Map<String, Value> {
    Map::from_iter([
        ("container".to_string(), json!(container)),
        (
            "child_hwnds".to_string(),
            json!(
                observation
                    .children
                    .iter()
                    .map(|child| child.hwnd)
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "caller_thread".to_string(),
            json!(observation.caller_thread),
        ),
        (
            "container_thread".to_string(),
            json!(observation.container_thread),
        ),
        (
            "child_threads".to_string(),
            json!(
                observation
                    .children
                    .iter()
                    .map(|child| child.thread_id)
                    .collect::<Vec<_>>()
            ),
        ),
        ("events".to_string(), json!(events)),
    ])
}

/// Phases 2-4 shared by the attach and pixel lifecycles —
/// `session.close` (production `close_gui` → `removed()` →
/// `DestroyWindow`), the post-detach `IsWindow(child) == 0` check
/// (skipped off-Windows where `child_hwnd_observation` already
/// recorded `unsupported`), and session convergence
/// (`Closed`+`concluded`, drained events exactly `expected`).
/// Returns `(close_ok, detach_ok, converged_ok, rendered_events)`.
#[expect(clippy::too_many_arguments)]
fn conclude_editor_session(
    observation: &mut ChildWindowObservation,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
    expected: &[EditorSessionEvent],
) -> (bool, bool, bool, Vec<String>) {
    // Phase 2 — `session.close` runs the production `close_gui` →
    // `removed()` → `DestroyWindow` path.
    let close_ok = close_editor_session(sessions, session_id, host, handle, steps, failure);

    // Phase 3 — post-detach: every recorded child must be dead
    // (`IsWindow(child) == 0`). Skipped off-Windows — the
    // `child_hwnd_observation` row already recorded `unsupported`.
    let detach_ok = !observation.supported || check_detached_children(observation, steps, failure);

    // Phase 4 — session convergence: `Closed`+`concluded` and the
    // drained event stream must equal `expected` exactly.
    let (converged_ok, rendered) =
        check_session_converged(sessions, session_id, steps, failure, expected);
    (close_ok, detach_ok, converged_ok, rendered)
}

/// Post-open child-HWND observation + close convergence for an
/// accepted `session.open(Docked)` — runs only when `open` returned
/// `Ok`, i.e. the plugin claims an editor surface exists and every
/// contract check below must agree for `Pass`.
///
/// Sequence: `EnumChildWindows(container)` while attached →
/// `session.close` (production `close_gui` → `removed()` →
/// `DestroyWindow`) → `IsWindow(child) == 0` per recorded child →
/// `session_closed_concluded` → `drain_events`. Every check lands
/// as a pass/fail row in `steps` (`unsupported` off-Windows);
/// `verified` is the Pass gate and `failure` names the first
/// violated check.
#[expect(clippy::too_many_arguments)]
fn observe_editor_child_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached. `container` is the opaque `container_token`
    // u64 (= the container HWND on Windows); `None` means the token
    // observation already failed — the child checks then fail
    // honestly downstream.
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// Completion phase of the retirement lifecycle — exact-handle ACK
/// after a confirmed close: the container must be destroyed exactly
/// here, and a duplicate ACK must be rejected as stale. Returns
/// false when any step fails (the failure text is already recorded).
fn complete_retirement_phase(
    gui: &RealOsGuiTest,
    retirement: LeaseRetirement,
    container: Option<u64>,
    observation_supported: bool,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let mut ok = true;
    match gui.complete_native_retirement(retirement, LeaseRetirementOutcome::Detached) {
        Ok(report) => {
            steps.push(json!({
                "step": "retirement_complete",
                "verdict": if report.resource == LeaseResourceResult::Destroyed {
                    "pass"
                } else {
                    "fail"
                },
                "resource": format!("{:?}", report.resource),
            }));
            if report.resource != LeaseResourceResult::Destroyed {
                record_obs_fail(
                    steps,
                    failure,
                    "retirement_complete",
                    format!("expected Destroyed disposition, got {:?}", report.resource),
                );
                ok = false;
            }
            // The container is gone exactly at the ACK.
            if observation_supported && let Some(hwnd) = container {
                if oschild::inventory(hwnd).alive {
                    record_obs_fail(
                        steps,
                        failure,
                        "retirement_container_destroyed_after_ack",
                        "container still alive after the ACK".to_string(),
                    );
                    ok = false;
                } else {
                    steps.push(json!({
                        "step": "retirement_container_destroyed_after_ack",
                        "verdict": "pass",
                    }));
                }
            }
            // A duplicate ACK is stale — it must never complete (or
            // destroy) anything again.
            if gui
                .complete_native_retirement(retirement, LeaseRetirementOutcome::Detached)
                .is_err()
            {
                steps.push(json!({
                    "step": "retirement_duplicate_ack_rejected",
                    "verdict": "pass",
                }));
            } else {
                record_obs_fail(
                    steps,
                    failure,
                    "retirement_duplicate_ack_rejected",
                    "duplicate ACK completed — stale retirement accepted".to_string(),
                );
                ok = false;
            }
        }
        Err(error) => {
            record_obs_fail(steps, failure, "retirement_complete", error.to_string());
            ok = false;
        }
    }
    ok
}

/// Issue #1728 retirement probe — the canonical child-HWND lifecycle
/// with the two-phase retirement wrapped around the production close:
///
/// 1. `begin_native_retirement` *before* `session.close` — the lease
///    is logically revoked (new ops rejected) while the OS container
///    stays hidden-but-alive;
/// 2. **negative control** — the container HWND must still exist at
///    that point: destruction before the detach completes is exactly
///    the defect class this issue removes, and the
///    `retirement_container_alive_before_detach` row catches it;
/// 3. `session.close` runs the production detach — its success is
///    the generation-checked detach ACK;
/// 4. `complete_native_retirement(Detached)` with the exact handle
///    destroys the container (`Destroyed` disposition); a duplicate
///    ACK afterwards must be rejected;
/// 5. the standard post-detach + convergence checks close the case.
///
/// A close failure never fabricates an ACK: the retirement is left
/// to the driver's timeout sweep, recorded as a note.
#[expect(clippy::too_many_arguments)]
fn observe_editor_retirement_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);

    // Phase 2 — begin two-phase retirement BEFORE the close: the
    // lease stops being valid for new operations at this exact point.
    let mut retirement_ok = true;
    let retirement = match gui.begin_native_retirement(SlotLease::new(lease_raw)) {
        Ok(retirement) => {
            steps.push(json!({
                "step": "retirement_begin",
                "verdict": "pass",
                "request": retirement.request(),
            }));
            Some(retirement)
        }
        Err(error) => {
            record_obs_fail(steps, &mut failure, "retirement_begin", error.to_string());
            retirement_ok = false;
            None
        }
    };

    let close_ok: bool;
    if let Some(retirement) = retirement {
        // Negative control — destruction before the detach completes
        // is the defect this issue removes: the container must still
        // be alive (hidden) right after begin.
        if observation.supported
            && let Some(hwnd) = container
        {
            if oschild::inventory(hwnd).alive {
                steps.push(json!({
                    "step": "retirement_container_alive_before_detach",
                    "verdict": "pass",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "retirement_container_alive_before_detach",
                    "container destroyed before the detach completed".to_string(),
                );
                retirement_ok = false;
            }
        }
        // Revocation-point rejection — a new redeem against the
        // retiring lease must fail from here on.
        match gui.redeem_native_lease(lease_raw) {
            Err(_) => {
                steps.push(json!({
                    "step": "retirement_redeem_rejected",
                    "verdict": "pass",
                }));
            }
            Ok(token) => {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "retirement_redeem_rejected",
                    format!("revoked lease still redeemed to token {token:#x}"),
                );
                retirement_ok = false;
            }
        }

        // Phase 3 — the production close; its success is the
        // generation-checked detach ACK.
        close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);

        // Phase 4 — completion. Only a confirmed close completes as
        // `Detached`; a failed close leaves the retirement to the
        // driver's timeout sweep (recorded, never hidden).
        if close_ok {
            if !complete_retirement_phase(
                gui,
                retirement,
                container,
                observation.supported,
                steps,
                &mut failure,
            ) {
                retirement_ok = false;
            }
        } else {
            steps.push(json!({
                "step": "retirement_complete",
                "verdict": "note",
                "note": "close failed — no detach ACK; the retirement is left \
                         to the driver's timeout sweep, never counted as detached",
            }));
        }
    } else {
        // Without a retirement handle the close still must run so
        // the session converges for teardown.
        close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);
    }

    // Phase 5 — post-detach + convergence, same contract as the
    // canonical case. `close_ok` is whatever the one close attempt
    // above recorded — both branches run exactly one.
    let detach_ok =
        !observation.supported || check_detached_children(&mut observation, steps, &mut failure);
    let (converged_ok, rendered) = check_session_converged(
        sessions,
        session_id,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && retirement_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

// ---------------------------------------------------------------------
// case: real-host-popup (host popup over the real editor surface)
// ---------------------------------------------------------------------

/// Verification bundle for the host-popup case. The child-HWND half keeps
/// the same attach/close contract as `real-editor-attach`; `input_not_run`
/// is the honest environment classification when the OS accepts no effective
/// injection even though the popup itself overlapped and hit-tested correctly.
struct HostPopupVerification {
    /// Child-HWND/session lifecycle verification.
    child: ChildVerification,
    /// Why real keyboard/pointer input could not run, when ineffective.
    input_not_run: Option<String>,
}

/// One host-popup round's outcome. Input ineffectiveness is an environment
/// classification, not a popup-contract failure.
enum PopupRoundOutcome {
    /// Measurement/input evidence for one completed round.
    Pass(Value),
    /// Injection was ineffective; the popup was explicitly cleaned up.
    InputNotRun(String),
    /// The popup/host contract itself violated an observation.
    Fail(String),
}

/// One mounted popup content tree. The content is deliberately ordinary
/// host UI (panel + text): the contract under test is host-owned, not a
/// plugin-owned popup or a plugin-internal menu.
fn host_popup_mount(sequence: u64) -> ViewMount {
    let view = ViewInstanceId::new(1729 + sequence).expect("host popup view id is non-zero");
    let mut epochs = AttachEpochAllocator::new();
    let mut host = ViewHost::new(view, epochs.mint());
    host.mount(ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: ComponentKey("host.popup".to_string()),
            title: Some("Host Popup".to_string()),
            children: vec![ComponentSpec::Label(LabelSpec {
                key: ComponentKey("host.popup.label".to_string()),
                text: "host popup".to_string(),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    })
    .expect("host popup fixture spec mounts");
    host.drain_events();
    ViewMount { host, theme: None }
}

/// Bounded caller-thread wait for an asynchronous real-window condition.
/// This lane is a manual real-OS harness; unlike deterministic GPUI unit
/// tests it must wait for the OS/window-manager path, and the wait kind is
/// recorded in the step evidence.
fn wait_real_condition(mut ready: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    ready()
}

#[cfg(not(windows))]
fn wait_popup_retired(raw: u64, timeout: Duration) -> bool {
    wait_real_condition(|| !oschild::is_alive(raw), timeout)
}

/// GPUI's `DestroyWindow` can synchronously message the editor thread
/// even after Closed. Service those sends without draining posted input.
#[cfg(windows)]
#[expect(unsafe_code)]
fn wait_popup_retired(raw: u64, timeout: Duration) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MSG, PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW,
    };

    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !oschild::is_alive(raw) {
            return true;
        }
        let mut msg = MSG::default();
        // SAFETY: The buffer is local and no locks or borrows span reentry
        // into the caller's window procedures.
        unsafe {
            PeekMessageW(
                &raw mut msg,
                std::ptr::null_mut(),
                0,
                0,
                PM_NOREMOVE | PM_QS_SENDMESSAGE,
            );
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    false
}

#[cfg(windows)]
#[test]
#[expect(unsafe_code)]
fn popup_retirement_services_sent_messages_but_leaves_posts_queued() {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
        SMTO_BLOCK, SendMessageTimeoutW, WM_APP,
    };

    fn message_window() -> HWND {
        // SAFETY: The system class and message-only parent need no user data.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null());
        hwnd
    }

    let caller = message_window();
    let target = caller as usize;
    // SAFETY: This thread owns the window and posts a payload-free sentinel.
    assert_ne!(unsafe { PostMessageW(caller, WM_APP, 0, 0) }, 0);
    let (tx, rx) = mpsc::sync_channel(0);
    let owner = std::thread::spawn(move || {
        let popup = message_window();
        tx.send(popup as usize as u64).unwrap();
        // SAFETY: The caller remains alive until join. Only this thread
        // destroys the popup, after its synchronous message returns.
        unsafe {
            let sent = SendMessageTimeoutW(
                target as HWND,
                WM_APP + 1,
                0,
                0,
                SMTO_BLOCK,
                2000,
                std::ptr::null_mut(),
            );
            assert_ne!(DestroyWindow(popup), 0);
            sent
        }
    });
    let popup = rx.recv().unwrap();
    let retired = wait_popup_retired(popup, Duration::from_secs(1));
    let sent = owner.join().unwrap();
    let mut msg = MSG::default();
    // SAFETY: The sender has stopped. Only remove our own sentinel.
    let posted = unsafe {
        let posted = PeekMessageW(&raw mut msg, caller, WM_APP, WM_APP, PM_REMOVE);
        DestroyWindow(caller);
        posted
    };
    assert!(retired);
    assert_ne!(sent, 0);
    assert_ne!(posted, 0);
}

/// Typed host-popup transitions observed for one popup id on its owner.
fn observed_popup_events(
    gui: &RealOsGuiTest,
    owner: WindowId,
    popup: HostPopupId,
) -> Vec<HostPopupEvent> {
    gui.window_events(owner)
        .into_iter()
        .filter_map(|event| match event {
            WindowLifecycleEvent::HostPopup { popup: id, event } if id == popup => Some(event),
            _ => None,
        })
        .collect()
}

fn popup_has_close(
    gui: &RealOsGuiTest,
    owner: WindowId,
    popup: HostPopupId,
    reason: PopupCloseReason,
) -> bool {
    observed_popup_events(gui, owner, popup)
        .into_iter()
        .any(|event| matches!(event, HostPopupEvent::Closed { reason: got } if got == reason))
}

fn popup_opened(gui: &RealOsGuiTest, owner: WindowId, popup: HostPopupId) -> bool {
    observed_popup_events(gui, owner, popup)
        .into_iter()
        .any(|event| matches!(event, HostPopupEvent::Opened { .. }))
}

fn rgba_mean(capture: &ospix::PixelCapture) -> [u64; 3] {
    let pixels = u64::try_from(capture.rgba.len() / 4).unwrap_or(0);
    if pixels == 0 {
        return [0, 0, 0];
    }
    let mut sum = [0u64; 3];
    for px in capture.rgba.as_chunks::<4>().0 {
        sum[0] += u64::from(px[0]);
        sum[1] += u64::from(px[1]);
        sum[2] += u64::from(px[2]);
    }
    [sum[0] / pixels, sum[1] / pixels, sum[2] / pixels]
}

/// Rounds a measured logical-screen offset into physical pixels. Real
/// virtual-desktop coordinates are far below i32; evidence lanes must not
/// silently wrap a DPI conversion.
#[expect(
    clippy::cast_possible_truncation,
    reason = "real virtual-desktop coordinates fit i32 in this measured lane"
)]
fn rounded_screen_px(value: f64) -> i32 {
    value.round() as i32
}

fn popup_input_not_run(
    reason: String,
    gui: &RealOsGuiTest,
    popup: HostPopupId,
) -> PopupRoundOutcome {
    let _ = gui.close_host_popup(popup);
    PopupRoundOutcome::InputNotRun(reason)
}

/// Records one window-message input post. Acceptance is only transport
/// evidence: the behavioral oracle is always the subsequent popup/focus
/// lifecycle observation.
fn record_posted_input(
    steps: &mut Vec<Value>,
    name: &str,
    outcome: &osmut::PostedInputOutcome,
) -> bool {
    steps.push(json!({
        "step": name,
        "verdict": if outcome.posted { "pass" } else { "fail" },
        "origin": "win32-window-message-PostMessageW",
        "api": outcome.api,
        "hwnd": outcome.hwnd,
        "detail": outcome.detail,
        "win32_error": outcome.win32_error,
        "physical_input": false,
        "cursor_moved": false,
    }));
    outcome.posted
}

fn rect_i32_right(x: i32, width: u32) -> i32 {
    x.saturating_add(i32::try_from(width).unwrap_or(i32::MAX))
}

fn rect_i32_bottom(y: i32, height: u32) -> i32 {
    y.saturating_add(i32::try_from(height).unwrap_or(i32::MAX))
}

/// One hit-test-approved outside-click target in the three coordinate
/// systems the evidence records.
#[derive(Copy, Clone, Debug)]
struct OutsideClickPoint {
    /// Owner-client logical point selected outside the native slot.
    logical: (f64, f64),
    /// Owner-client physical point posted in `WM_LBUTTON*` lParam.
    client_physical: (i32, i32),
    /// Virtual-screen physical point independently hit-tested.
    screen_physical: (i32, i32),
    /// The HWND the OS hit-test resolves at that screen pixel. In an
    /// occluded orchestrator session this can be a foreign/ownerless window;
    /// the value is evidence, never assumed to be the owner.
    hit_test_hwnd: Option<u64>,
}

/// Chooses an owner-client logical point outside both the native slot and
/// the popup and records the independent OS hit-test at that screen pixel.
/// A point whose hit-test resolves to the owner is preferred. When every
/// candidate is occluded, the first geometrically valid candidate is still
/// returned with its foreign/occluding hit-test HWND so a window-message
/// click is explicitly identified as delivered behind occlusion rather than
/// mistaken for a physical pointer hit.
fn outside_owner_click_point(
    logical: LogicalRect,
    geometry: OsWindowGeometry,
    popup_rect: ruviform_ui::PhysicalRect,
    owner_hwnd: u64,
) -> Option<OutsideClickPoint> {
    let scale = geometry.scale_factor;
    let owner_width = f64::from(geometry.width) / scale;
    let owner_height = f64::from(geometry.height) / scale;
    // The plugin-dock fixture reserves the native slot with a one-logical-
    // pixel owner border. Probe those border pixels first: they are the only
    // owner-client pixels physically outside the native child and therefore
    // the only honest outside-click targets when the slot fills the window.
    let xs = [
        0.0,
        owner_width - 1.0,
        8.0,
        owner_width / 2.0,
        owner_width - 8.0,
    ];
    let ys = [
        0.0,
        owner_height - 1.0,
        8.0,
        owner_height / 2.0,
        owner_height - 8.0,
    ];
    let popup_right = rect_i32_right(popup_rect.x, popup_rect.width);
    let popup_bottom = rect_i32_bottom(popup_rect.y, popup_rect.height);
    let mut occluded_fallback = None;
    for x in xs {
        for y in ys {
            if !(x.is_finite() && y.is_finite())
                || x < 0.0
                || y < 0.0
                || x >= owner_width
                || y >= owner_height
            {
                continue;
            }
            let in_slot = x >= logical.x
                && x < logical.x + logical.width
                && y >= logical.y
                && y < logical.y + logical.height;
            if in_slot {
                continue;
            }
            let client = (rounded_screen_px(x * scale), rounded_screen_px(y * scale));
            let screen = (geometry.origin_x + client.0, geometry.origin_y + client.1);
            let in_popup = screen.0 >= popup_rect.x
                && screen.0 < popup_right
                && screen.1 >= popup_rect.y
                && screen.1 < popup_bottom;
            if in_popup {
                continue;
            }
            let hit = osoccl::window_from_point(screen.0, screen.1);
            let candidate = OutsideClickPoint {
                logical: (x, y),
                client_physical: client,
                screen_physical: screen,
                hit_test_hwnd: hit,
            };
            if hit == Some(owner_hwnd) {
                return Some(candidate);
            }
            if occluded_fallback.is_none() {
                occluded_fallback = Some(candidate);
            }
        }
    }
    occluded_fallback
}

/// A different process can cover the editor with the popup's own color.
/// Only lift the fixture owner for that case. A wrong in-process hit must
/// remain visible to the oracle.
fn popup_pixel_baseline(
    editor: u64,
    owner: u64,
    format: PluginFormat,
    center: (i32, i32),
    rect: ospix::ScreenRect,
    restore: &mut Option<osmut::RootSnapshot>,
    steps: &mut Vec<Value>,
) -> Result<ospix::PixelCapture, String> {
    let hit = || osoccl::window_from_point(center.0, center.1);
    let initial = hit().map(oschild::inventory);
    let pid = initial.as_ref().and_then(|window| window.process_id);
    let foreign = pid.is_some_and(|id| id != 0 && id != std::process::id());
    let baseline = osmut::observe(editor);
    steps.push(json!({
        "step": "host_popup_before_open_hit_test",
        "verdict": "note",
        "point": center,
        "owner_hwnd": owner,
        "editor_hwnd": editor,
        "editor_root": baseline.root,
        "hwnd": initial.as_ref().map(|window| window.hwnd),
        "class": initial.as_ref().and_then(|window| window.class_name.as_ref().ok()),
        "process_id": pid,
        "scenario_process_id": std::process::id(),
        "foreign": foreign,
    }));
    if baseline.root != Some(owner) {
        return Err(format!(
            "editor {editor} root {:?} differs from owner {owner}",
            baseline.root
        ));
    }
    if foreign && !idle::enabled() {
        *restore = Some(baseline);
        raise_root_for_capture(owner, steps);
    }
    let before_hit = hit();
    let capture = ospix::capture_screen_rect(rect)
        .map_err(|error| format!("pre-popup screen capture failed: {error}"))?;
    let after_hit = hit();
    let (matched, total) =
        editor_color_stats(&capture.rgba, |r, g, b| format.is_editor_color(r, g, b));
    let editor_hit = before_hit == Some(editor) && after_hit == Some(editor);
    let editor_visible = matched == total && total > 0;
    steps.push(json!({
        "step": "host_popup_pixel_baseline",
        "verdict": if editor_hit && editor_visible { "pass" } else { "fail" },
        "point": center,
        "editor_hwnd": editor,
        "hit_before": before_hit,
        "hit_after": after_hit,
        "mean_rgb": rgba_mean(&capture),
        "editor_color": format.editor_color_key(),
        "editor_pixels": matched,
        "total_pixels": total,
    }));
    if !editor_hit {
        return Err(format!(
            "pre-popup sample obscured or misaligned at {center:?}: expected editor {editor}, hits {before_hit:?} and {after_hit:?}"
        ));
    }
    if !editor_visible {
        return Err(format!(
            "pre-popup editor pixels missing at {center:?}: {matched}/{total} {}",
            format.editor_color_key()
        ));
    }
    Ok(capture)
}

/// Opens one host popup over the docked plugin editor and verifies measured
/// placement, screen pixels, `WindowFromPoint`, activation, and one real-input
/// dismissal path. `close_with_escape=true` uses Escape; `false` uses an OS
/// click in owner chrome outside the popup.
#[expect(clippy::too_many_lines)]
fn verify_host_popup_round(
    context: HostPopupObserveContext<'_>,
    sequence: u64,
    close_with_escape: bool,
    pixel_source: Option<&ChildWindowObservation>,
    restore: &mut Option<osmut::RootSnapshot>,
    steps: &mut Vec<Value>,
) -> PopupRoundOutcome {
    let HostPopupObserveContext {
        gui,
        target,
        owner,
        format,
    } = context;
    macro_rules! fail {
        ($message:expr) => {{
            return PopupRoundOutcome::Fail($message);
        }};
    }
    macro_rules! cleanup_fail {
        ($popup:expr, $message:expr) => {{
            let _ = gui.close_host_popup($popup);
            return PopupRoundOutcome::Fail($message);
        }};
    }

    let key = slot_key();
    let painted = match gui.painted_component(target, &key) {
        Ok(painted) => painted,
        Err(error) => fail!(format!("painted native slot unavailable: {error}")),
    };
    let Some(bounds) = painted.bounds else {
        fail!("native slot has no current painted bounds".to_string());
    };
    if !painted.visible {
        fail!("native slot is not visible in the current frame".to_string());
    }
    let geometry = match gui.window_geometry(owner) {
        Ok(geometry) => geometry,
        Err(error) => fail!(format!("owner geometry unavailable: {error}")),
    };
    let logical = bounds.window_logical;
    steps.push(json!({
        "step": "host_popup_owner_geometry",
        "verdict": "note",
        "owner_logical": {
            "x": logical.x,
            "y": logical.y,
            "width": logical.width,
            "height": logical.height,
        },
        "owner_geometry": {
            "origin_x": geometry.origin_x,
            "origin_y": geometry.origin_y,
            "width": geometry.width,
            "height": geometry.height,
            "scale_factor": geometry.scale_factor,
        },
    }));
    let scale = geometry.scale_factor;
    let anchor_center_x =
        geometry.origin_x + rounded_screen_px((logical.x + logical.width / 2.0) * scale);
    let anchor_center_y =
        geometry.origin_y + rounded_screen_px((logical.y + logical.height / 2.0) * scale);

    let capture_rect = ospix::ScreenRect {
        left: anchor_center_x - 6,
        top: anchor_center_y - 6,
        width: 12,
        height: 12,
    };
    let owner_raw_before_open = gui
        .os_foreground_state(owner)
        .ok()
        .and_then(|state| state.target_os_handle);
    let before = if let Some(source) = pixel_source {
        let Some(editor) = editor_child_hwnd(source) else {
            fail!("pre-popup editor HWND missing".to_string());
        };
        let Some(owner_hwnd) = owner_raw_before_open else {
            fail!("pre-popup owner HWND missing".to_string());
        };
        match popup_pixel_baseline(
            editor,
            owner_hwnd,
            format,
            (anchor_center_x, anchor_center_y),
            capture_rect,
            restore,
            steps,
        ) {
            Ok(capture) => Some(capture),
            Err(error) => fail!(error),
        }
    } else {
        None
    };

    let mut spec = HostPopupSpec::menu(
        HostPopupAnchor::WindowRect {
            window: owner,
            rect: logical,
        },
        LogicalSize::new(120, 80),
    );
    spec.anchor_point = PopupAnchorPoint::Center;
    spec.gravity = PopupGravity::Center;
    let owner_before_open = osoccl::gui_thread_input_state(owner_raw_before_open.unwrap_or(0));
    steps.push(json!({
        "step": "host_popup_owner_input_before_open",
        "verdict": "note",
        "owner_hwnd": owner_raw_before_open,
        "active_hwnd": owner_before_open.active,
        "focus_hwnd": owner_before_open.focus,
        "global_foreground_hwnd": osoccl::foreground_window(),
    }));
    let popup = match gui.open_host_popup(spec, host_popup_mount(sequence)) {
        Ok(popup) => popup,
        Err(error) => fail!(format!("open_host_popup refused: {error}")),
    };

    let opened = wait_real_condition(
        || popup_opened(gui, owner, popup),
        Duration::from_millis(5000),
    );
    if !opened {
        cleanup_fail!(popup, "popup did not open within 5000 ms".to_string());
    }
    steps.push(json!({
        "step": "host_popup_open",
        "verdict": "pass",
        "popup": popup.get(),
        "settle_kind": "bounded-caller-thread-os-wait",
    }));

    let placement = match gui.host_popup_placement(popup) {
        Ok(Some(placement)) => placement,
        Ok(None) => cleanup_fail!(popup, "popup placement missing after open".to_string()),
        Err(error) => cleanup_fail!(popup, format!("placement query failed: {error}")),
    };
    let raw = match gui.host_popup_raw_handle(popup) {
        Ok(Some(raw)) => raw,
        Ok(None) => cleanup_fail!(popup, "popup has no raw OS handle".to_string()),
        Err(error) => cleanup_fail!(popup, format!("popup raw-handle query failed: {error}")),
    };
    let rect = placement.physical_rect;
    let Ok(width) = i32::try_from(rect.width) else {
        cleanup_fail!(popup, "popup width overflows i32".to_string());
    };
    let Ok(height) = i32::try_from(rect.height) else {
        cleanup_fail!(popup, "popup height overflows i32".to_string());
    };
    let popup_center = (rect.x + width / 2, rect.y + height / 2);
    let tolerance = rounded_screen_px(scale.ceil()).max(2) + 1;
    if (popup_center.0 - anchor_center_x).abs() > tolerance
        || (popup_center.1 - anchor_center_y).abs() > tolerance
    {
        cleanup_fail!(
            popup,
            format!(
                "popup placement mismatch: measured center {popup_center:?}, native-slot center {:?}, tolerance {tolerance}",
                (anchor_center_x, anchor_center_y)
            )
        );
    }
    steps.push(json!({
        "step": "host_popup_placement",
        "verdict": "pass",
        "logical_rect": {
            "x": placement.logical_rect.x,
            "y": placement.logical_rect.y,
            "width": placement.logical_rect.width,
            "height": placement.logical_rect.height,
        },
        "physical_rect": {
            "x": rect.x,
            "y": rect.y,
            "width": rect.width,
            "height": rect.height,
        },
        "scale_factor": scale,
        "anchor_center_physical": [anchor_center_x, anchor_center_y],
        "popup_center_physical": [popup_center.0, popup_center.1],
    }));

    let hit = osoccl::window_from_point(popup_center.0, popup_center.1);
    steps.push(json!({
        "step": "host_popup_hit_test",
        "verdict": if hit == Some(raw) { "pass" } else { "fail" },
        "point": [popup_center.0, popup_center.1],
        "hwnd": hit,
        "expected_hwnd": raw,
    }));
    if hit != Some(raw) {
        cleanup_fail!(
            popup,
            format!("WindowFromPoint at popup center returned {hit:?}, expected popup hwnd {raw}")
        );
    }

    let mut pixel_record = Value::Null;
    if let Some(before) = before {
        let before_hit = osoccl::window_from_point(anchor_center_x, anchor_center_y);
        let after = match ospix::capture_screen_rect(capture_rect) {
            Ok(capture) => capture,
            Err(error) => {
                cleanup_fail!(popup, format!("post-popup screen capture failed: {error}"))
            }
        };
        let after_hit = osoccl::window_from_point(anchor_center_x, anchor_center_y);
        let popup_hit = before_hit == Some(raw) && after_hit == Some(raw);
        let changed = after.rgba != before.rgba;
        pixel_record = json!({
            "backend": after.backend,
            "rect": {
                "left": capture_rect.left,
                "top": capture_rect.top,
                "width": capture_rect.width,
                "height": capture_rect.height,
            },
            "before_mean_rgb": rgba_mean(&before),
            "after_mean_rgb": rgba_mean(&after),
            "changed": changed,
        });
        steps.push(json!({
            "step": "host_popup_screen_pixels",
            "verdict": if changed && popup_hit { "pass" } else { "fail" },
            "backend": after.backend,
            "hit_before": before_hit,
            "hit_after": after_hit,
            "pixels": pixel_record,
        }));
        if !popup_hit {
            cleanup_fail!(
                popup,
                format!(
                    "post-popup sample expected popup {raw}, hits {before_hit:?} and {after_hit:?}"
                )
            );
        }
        if !changed {
            cleanup_fail!(
                popup,
                "screen pixels at the native-slot center did not change after the popup opened"
                    .to_string()
            );
        }
    }

    let input_state_ready = wait_real_condition(
        || {
            let state = osoccl::gui_thread_input_state(raw);
            state.active == Some(raw) && state.focus == Some(raw)
        },
        Duration::from_millis(1000),
    );
    if !input_state_ready {
        cleanup_fail!(
            popup,
            format!(
                "popup hwnd {raw} did not become active+focused in its GUI thread; state {:?}, global foreground {:?}",
                osoccl::gui_thread_input_state(raw),
                osoccl::foreground_window()
            )
        );
    }
    let popup_input_state = osoccl::gui_thread_input_state(raw);
    let popup_global_foreground = osoccl::foreground_window();
    steps.push(json!({
        "step": "host_popup_activation",
        "verdict": "pass",
        "active_hwnd": popup_input_state.active,
        "focus_hwnd": popup_input_state.focus,
        "global_foreground_hwnd": popup_global_foreground,
        "global_foreground_note": if popup_global_foreground == Some(raw) {
            "popup is also the global foreground window"
        } else {
            "global foreground remains outside this harness under Windows foreground-lock rules;              the same-thread active/focus oracle is the input-routing evidence for this              window-message-only lane"
        },
    }));

    let owner_state = match gui.os_foreground_state(owner) {
        Ok(state) => state,
        Err(error) => cleanup_fail!(popup, format!("owner OS-handle query failed: {error}")),
    };
    let Some(owner_hwnd) = owner_state.target_os_handle else {
        cleanup_fail!(popup, "owner has no raw OS handle".to_string());
    };

    let expected_reason = if close_with_escape {
        // Exercise the default Tab route before dismissal. This is a
        // window-message wire key, not physical input; because the fixture
        // popup has no tab-stop semantics oracle, the claim is limited to
        // delivery/non-dismissal and is recorded as such.
        let tab = osmut::post_key(raw, 0x09);
        if !tab.supported {
            return popup_input_not_run(
                "window-message keyboard input is unsupported on this platform".to_string(),
                gui,
                popup,
            );
        }
        if !record_posted_input(steps, "host_popup_tab_input", &tab) {
            cleanup_fail!(popup, "Tab window-message post failed".to_string());
        }
        std::thread::sleep(Duration::from_millis(120));
        let tab_dismissed = observed_popup_events(gui, owner, popup)
            .into_iter()
            .any(|event| matches!(event, HostPopupEvent::Closed { .. }));
        if tab_dismissed || gui.host_popup_placement(popup).ok().flatten().is_none() {
            cleanup_fail!(
                popup,
                "Tab unexpectedly dismissed or closed the host popup".to_string()
            );
        }
        steps.push(json!({
            "step": "host_popup_tab_effect",
            "verdict": "pass",
            "detail": "Tab was posted to the popup HWND; popup remained open \
                       (focus traversal inside the uninstrumented fixture is not claimed)",
        }));

        let escape = osmut::post_key(raw, 0x1b);
        if !escape.supported {
            return popup_input_not_run(
                "window-message keyboard input is unsupported on this platform".to_string(),
                gui,
                popup,
            );
        }
        if !record_posted_input(steps, "host_popup_escape_input", &escape) {
            cleanup_fail!(popup, "Escape window-message post failed".to_string());
        }
        PopupCloseReason::Escape
    } else {
        let Some(click_point) = outside_owner_click_point(logical, geometry, rect, owner_hwnd)
        else {
            return popup_input_not_run(
                "no owner-client outside-click point hit-tested to the owner HWND; \
                 the editor/popup or a concurrent foreign window occludes every candidate"
                    .to_string(),
                gui,
                popup,
            );
        };
        let click = osmut::post_left_click(
            owner_hwnd,
            click_point.client_physical.0,
            click_point.client_physical.1,
        );
        if !click.supported {
            return popup_input_not_run(
                "window-message pointer input is unsupported on this platform".to_string(),
                gui,
                popup,
            );
        }
        if !record_posted_input(steps, "host_popup_outside_click_input", &click) {
            cleanup_fail!(
                popup,
                "outside-click window-message post failed".to_string()
            );
        }
        let hit_matches_owner = click_point.hit_test_hwnd == Some(owner_hwnd);
        steps.push(json!({
            "step": "host_popup_outside_click_hit_test",
            "verdict": if hit_matches_owner { "pass" } else { "note" },
            "owner_logical_point": [click_point.logical.0, click_point.logical.1],
            "client_physical": [click_point.client_physical.0, click_point.client_physical.1],
            "screen_physical": [click_point.screen_physical.0, click_point.screen_physical.1],
            "window_from_point_hwnd": click_point.hit_test_hwnd,
            "hit_test_matches_owner": hit_matches_owner,
            "occlusion_note": if hit_matches_owner {
                Value::Null
            } else {
                json!(
                    "the geometrically valid owner point is screen-occluded in this background                      orchestrator session; the click evidence below is direct window-message                      delivery to the owner HWND, not a physical pointer hit through the occluder"
                )
            },
        }));
        PopupCloseReason::OutsideClick
    };

    let closed = wait_real_condition(
        || popup_has_close(gui, owner, popup, expected_reason),
        Duration::from_millis(2000),
    );
    if !closed {
        cleanup_fail!(
            popup,
            format!("popup did not close with reason {expected_reason:?} after real input")
        );
    }
    steps.push(json!({
        "step": "host_popup_input_close",
        "verdict": "pass",
        "reason": format!("{expected_reason:?}"),
        "key_release": if close_with_escape { "down/up both posted" } else { "not-applicable" },
    }));

    // A Closed lifecycle event alone is not evidence that the old popup's
    // HWND is gone or that the GPUI app thread responds to the next round.
    // Keep the OS disappearance and driver ledger oracles independent.
    if !wait_popup_retired(raw, Duration::from_millis(2000)) {
        fail!(format!("closed host popup hwnd {raw} is still alive"));
    }
    match gui.host_popup_raw_handle(popup) {
        Ok(None) => {}
        Ok(Some(handle)) => fail!(format!("closed popup remains registered: {handle}")),
        Err(error) => fail!(format!("post-close driver query failed: {error}")),
    }
    let after_close_painted = match gui.painted_component(target, &key) {
        Ok(painted) => painted,
        Err(error) => fail!(format!("owner paint query after popup close: {error}")),
    };
    if !after_close_painted.visible || after_close_painted.bounds.is_none() {
        fail!("owner native slot did not remain painted after popup close".to_string());
    }
    steps.push(json!({
        "step": "host_popup_retired_owner_responsive",
        "verdict": "pass",
        "closed_hwnd": raw,
        "owner_paint_observed": true,
    }));

    let focus_restored = wait_real_condition(
        || {
            let state = osoccl::gui_thread_input_state(owner_hwnd);
            state.active == Some(owner_hwnd) && state.focus == Some(owner_hwnd)
        },
        Duration::from_millis(1000),
    );
    let owner_input_state = osoccl::gui_thread_input_state(owner_hwnd);
    let owner_global_foreground = osoccl::foreground_window();
    // Do not turn a timed-out GPUI query into an empty window set via
    // windows()/filter_map(... .ok()). A lost response must fail this
    // round, rather than masquerading as a focus-not-run observation.
    let post_close_foreground = match gui.os_foreground_state(owner) {
        Ok(state) => state,
        Err(error) => fail!(format!("post-close foreground query failed: {error}")),
    };
    let foreground_in_harness = post_close_foreground.foreground_process_id
        == Some(std::process::id())
        || owner_global_foreground == Some(raw);
    if !focus_restored && foreground_in_harness {
        cleanup_fail!(
            popup,
            format!(
                "owner focus was not restored after popup close while foreground belonged to this harness: owner {owner_hwnd}, state {:?}, global foreground {:?}",
                owner_input_state, owner_global_foreground
            )
        );
    }
    steps.push(json!({
        "step": "host_popup_focus_restore",
        "verdict": if focus_restored { "pass" } else { "note" },
        "owner_hwnd": owner_hwnd,
        "active_hwnd": owner_input_state.active,
        "focus_hwnd": owner_input_state.focus,
        "global_foreground_hwnd": owner_global_foreground,
        "not_run_reason": if focus_restored {
            Value::Null
        } else {
            json!(
                "keyboard-focus restoration is NotRun in this background orchestrator session: global foreground belongs to a foreign window and Windows foreground-lock rules deny non-injection foreground transfer; direct synchronous activation/focus calls are outside this lane because they re-enter GPUI window callbacks, and the real plugin editor child is owned by the scenario caller thread rather than the owner window's GUI thread"
            )
        },
        "activation_restored": owner_input_state.active == Some(owner_hwnd),
        "focus_restored": focus_restored,
    }));

    PopupRoundOutcome::Pass(json!({
        "popup": popup.get(),
        "hwnd": raw,
        "placement": {
            "physical_rect": {
                "x": rect.x,
                "y": rect.y,
                "width": rect.width,
                "height": rect.height,
            },
            "anchor_visibility": format!("{:?}", placement.anchor_visibility),
        },
        "hit_test": { "point": [popup_center.0, popup_center.1], "hwnd": raw },
        "pixels": pixel_record,
        "close_reason": format!("{expected_reason:?}"),
        "input_origin": "win32-window-message-PostMessageW",
    }))
}

/// Popup observation context bundled so the attach observer stays within
/// the repository's argument-count lint while keeping the measured target
/// borrowed rather than copied.
#[derive(Copy, Clone)]
struct HostPopupObserveContext<'a> {
    format: PluginFormat,
    /// Live real-window driver.
    gui: &'a RealOsGuiTest,
    /// Owner host window.
    owner: WindowId,
    /// Pinned view target used for painted native-slot geometry.
    target: &'a ScenarioTarget,
}

/// Observation run while the real editor is attached: first repeat the
/// ordinary child-HWND contract, then run the two host-popup dismissal
/// rounds (Escape and outside click), then close/detach the editor through
/// the production session path.
fn observe_host_popup_lifecycle(
    popup: HostPopupObserveContext<'_>,
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> HostPopupVerification {
    let mut failure: Option<String> = None;
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };
    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only",
        }));
        false
    };

    let mut rounds = Vec::new();
    let mut input_not_run = None;
    let mut popup_contract_ok = true;
    if attach_ok {
        for (sequence, escape, source) in [(1, true, Some(&observation)), (2, false, None)] {
            let mut restore = None;
            let result =
                verify_host_popup_round(popup, sequence, escape, source, &mut restore, steps);
            if let Some(baseline) = restore
                && !deocclusion_restore(&baseline, steps)
                && !matches!(result, PopupRoundOutcome::Fail(_))
            {
                failure = Some("host popup owner z-order restoration failed".to_string());
                popup_contract_ok = false;
                break;
            }
            match result {
                PopupRoundOutcome::Pass(round) => rounds.push(round),
                PopupRoundOutcome::InputNotRun(reason) => {
                    input_not_run = Some(reason);
                    break;
                }
                PopupRoundOutcome::Fail(error) => {
                    popup_contract_ok = false;
                    if failure.is_none() {
                        failure = Some(format!("host_popup_round_{sequence}: {error}"));
                    }
                    break;
                }
            }
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );
    let mut extras = child_extras(container, &observation, &rendered);
    extras.insert("host_popups".to_string(), json!(rounds));
    HostPopupVerification {
        child: ChildVerification {
            supported: observation.supported,
            verified: attach_ok && popup_contract_ok && close_ok && detach_ok && converged_ok,
            failure,
            extras: Value::Object(extras),
        },
        input_not_run,
    }
}

/// Body for the VST3/CLAP host-popup real-window case. It uses the same
/// production `test_editor` attach chain as `real-editor-attach`; only the
/// post-open observation differs.
fn host_popup_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    format: PluginFormat,
) -> ScenarioOutcome {
    static CASE: ChildCaseIdentity<'static> = ChildCaseIdentity {
        pass_detail: "host-owned GPUI popup overlapped the real docked editor \
                      surface; measured logical/physical placement matched the \
                      painted native-slot center, composited screen pixels changed, \
                      WindowFromPoint resolved to the popup HWND, Escape and outside \
                      click closed separate popup rounds with typed owner-scoped events, \
                      and the editor child detached cleanly",
        evidence: "host-popup:real-editor-overlap-input-focus",
        label: "host-popup",
    };
    let target = match gui.resolve_target(&TargetQuery::new(window, view)) {
        Ok(target) => target,
        Err(error) => return fail(format!("host popup target resolution failed: {error}")),
    };
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };
    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: |gui: &RealOsGuiTest,
                           container: Option<u64>,
                           _lease_raw: u64,
                           sessions: &mut PluginEditorSessions,
                           session_id: PluginEditorSessionId,
                           host: &mut InProcessHost,
                           handle: PluginHandle,
                           steps: &mut Vec<Value>| {
                observe_host_popup_lifecycle(
                    HostPopupObserveContext {
                        format,
                        gui,
                        owner: window,
                        target: &target,
                    },
                    container,
                    sessions,
                    session_id,
                    host,
                    handle,
                    steps,
                )
            },
        },
    );

    let child = verification
        .as_ref()
        .map(|verification| &verification.child);
    let mut outcome = child_attempt_outcome(&attempt, child, &CASE, &steps, &cleanup);
    if matches!(outcome.verdict, ScenarioVerdict::Pass)
        && let Some(reason) = verification
            .as_ref()
            .and_then(|verification| verification.input_not_run.as_ref())
    {
        outcome.verdict = ScenarioVerdict::NotRun;
        outcome.evidence.clear();
        outcome.detail = Some(reason.clone());
    }
    outcome
}

/// `real-host-popup` / `real-clap-host-popup` case entry point.
fn real_host_popup_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(host_popup_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            ctx.format,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-editor-attach (session.open(Docked) through a real lease)
// ---------------------------------------------------------------------

/// What one real editor-attach attempt produced.
enum RealAttachAttempt {
    /// `session.open(Docked)` returned this.
    Open(Result<EditorCapabilities, EditorSessionError>),
    /// Setup failed before `open` — the detail string.
    Setup(String),
}

/// Observes the live container's opaque token while the lease is
/// held — the same HWND `redeem` hands to `attached`. A missing or
/// failed token is recorded honestly; the attach attempt still runs
/// on the lease itself and the child checks then fail downstream.
fn observe_container_token(
    gui: &RealOsGuiTest,
    slot: SurfaceSlotId,
    steps: &mut Vec<Value>,
) -> Option<u64> {
    match gui.native_container_token(slot) {
        Ok(Some(token)) => {
            steps.push(json!({
                "step": "container_token",
                "verdict": "pass",
                "token": token,
            }));
            Some(token)
        }
        Ok(None) => {
            steps.push(json!({
                "step": "container_token",
                "verdict": "fail",
                "error": "no live container after lease_parent",
            }));
            None
        }
        Err(error) => {
            steps.push(json!({
                "step": "container_token",
                "verdict": "fail",
                "error": error.to_string(),
            }));
            None
        }
    }
}

/// `InProcessEditorOps` redeeming session leases against the real
/// slot ledger through [`RealOsGuiTest::redeem_native_lease`] — the
/// issuer-side seam every real session op shares: the
/// session-facing `ParentSlotLease` payload decodes to a `SlotLease`,
/// the adapter validates it against its live ledger, and the minted
/// `ParentLease` carries the container token as payload. A
/// stale/forged lease never reaches the plugin.
fn real_editor_ops<'a>(
    gui: &'a RealOsGuiTest,
    host: &'a mut InProcessHost,
    handle: PluginHandle,
) -> InProcessEditorOps<'a> {
    InProcessEditorOps::with_redeemer(
        host,
        handle,
        Box::new(move |session_lease| {
            gui.redeem_native_lease(session_lease.raw())
                .map(|token| ParentLease::new(SlotLease::new(session_lease.raw()).seq(), token))
                .map_err(|_| EditorOpError::LeaseRejected)
        }),
    )
}

/// Drives `session.open(Docked)` through the real lease — the
/// session-facing `ParentSlotLease` wraps the registry's opaque
/// payload (never an OS handle) and the issuer-side redeem happens
/// inside `InProcessEditorOps`: `ParentSlotLease.raw()` →
/// `redeem_native_lease` (adapter validates against its live
/// ledger) → `ParentLease::new(seq, container_token)`.
fn open_session_docked(
    gui: &RealOsGuiTest,
    host: &mut InProcessHost,
    handle: PluginHandle,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    parent_slot_lease: ParentSlotLease,
) -> Option<Result<EditorCapabilities, EditorSessionError>> {
    let mut ops = real_editor_ops(gui, host, handle);
    sessions.session_mut(session_id).map(|session| {
        session.open(
            &mut ops,
            &parent_slot_lease,
            editor_size(),
            AttachMode::Docked,
        )
    })
}

/// The default open drive — `session.open(Docked)` through the real
/// lease. Records the same `session.open(Docked)` step row the
/// pre-seam `attempt_real_attach` emitted (verdict mapping and the
/// `failed_unsupported` flag unchanged) so existing cases' evidence
/// keeps its shape.
fn drive_open_docked(
    gui: &RealOsGuiTest,
    host: &mut InProcessHost,
    handle: PluginHandle,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    parent_slot_lease: ParentSlotLease,
    steps: &mut Vec<Value>,
) -> Option<Result<EditorCapabilities, EditorSessionError>> {
    let open_result =
        open_session_docked(gui, host, handle, sessions, session_id, parent_slot_lease);
    // Session state at this point is the honest landing — a refused
    // open sits `Failed{Unsupported}`.
    let failed_unsupported = session_failed_unsupported(sessions, session_id);
    let (open_verdict, open_detail) = match &open_result {
        Some(Ok(_)) => ("pass", "editor capabilities returned".to_string()),
        Some(Err(error)) => {
            let verdict = if matches!(error, EditorSessionError::Ops(EditorOpError::Unsupported)) {
                "unsupported"
            } else {
                "fail"
            };
            (verdict, error.to_string())
        }
        None => ("fail", "editor session vanished before open".to_string()),
    };
    steps.push(json!({
        "step": "session.open(Docked)",
        "verdict": open_verdict,
        "detail": open_detail,
        "failed_unsupported": failed_unsupported,
    }));
    open_result
}

/// The case-supplied session drive for [`attempt_real_attach`] —
/// which open to drive and which post-open observation to run,
/// bundled so the attempt stays within the argument limit.
struct AttachDrive<O, V> {
    /// Session-open drive — records its own step rows and returns
    /// the open landing (`None` = session vanished → `Setup`).
    drive_open: O,
    /// Post-open observation run while the lease is live.
    observe_open: V,
}

/// The real attach attempt — session begin, real-slot
/// declare/bind/project/`lease_parent` (real container HWND),
/// `container_token` observation, `ParentSlotLease` →
/// `InProcessEditorOps` redeem through
/// [`RealOsGuiTest::redeem_native_lease`], then the case's
/// [`AttachDrive`] session ops. An accepted open additionally runs
/// `observe_open` — the case's post-open observation + close
/// convergence — while the lease is still live. Always tears down
/// (session end, slot/lease release, instance destroy). Returns the
/// open outcome (or the setup failure), cleanup notes, and — only
/// when `open` returned `Ok` — the observation result that gates the
/// verdict.
fn attempt_real_attach<O, V, R>(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    drive: AttachDrive<O, V>,
) -> (RealAttachAttempt, Vec<String>, Option<R>)
where
    O: FnOnce(
        &RealOsGuiTest,
        &mut InProcessHost,
        PluginHandle,
        &mut PluginEditorSessions,
        PluginEditorSessionId,
        ParentSlotLease,
        &mut Vec<Value>,
    ) -> Option<Result<EditorCapabilities, EditorSessionError>>,
    V: FnOnce(
        &RealOsGuiTest,
        Option<u64>,
        u64,
        &mut PluginEditorSessions,
        PluginEditorSessionId,
        &mut InProcessHost,
        PluginHandle,
        &mut Vec<Value>,
    ) -> R,
{
    let mut cleanup = Vec::new();
    let mut sessions = PluginEditorSessions::new();

    let (slot, lease) = match lease_real_slot(gui, window, view, steps) {
        Ok(pair) => pair,
        Err(detail) => {
            let _ = host.execute(HostCommand::Destroy { handle });
            cleanup.push("slot-setup-failed/instance-destroyed".to_string());
            return (RealAttachAttempt::Setup(detail), cleanup, None);
        }
    };
    let key = slot_key();

    let container_token = observe_container_token(gui, slot, steps);

    let session_id = match sessions.begin_session(handle) {
        Ok(id) => {
            steps.push(json!({
                "step": "begin_session",
                "verdict": "pass",
                "session": session_id_json(id),
            }));
            id
        }
        Err(error) => {
            steps.push(json!({
                "step": "begin_session",
                "verdict": "fail",
                "error": error.to_string(),
            }));
            cleanup.extend(release_real_slot(gui, window, &key, slot, Some(lease)));
            let _ = host.execute(HostCommand::Destroy { handle });
            cleanup.push("instance-destroyed".to_string());
            return (
                RealAttachAttempt::Setup(format!("begin_session: {error}")),
                cleanup,
                None,
            );
        }
    };

    let parent_slot_lease = ParentSlotLease::new(lease.raw());
    // The case's open drive records its own step rows and returns
    // the open landing — `None` means the session vanished (Setup).
    let open_result = (drive.drive_open)(
        gui,
        host,
        handle,
        &mut sessions,
        session_id,
        parent_slot_lease,
        steps,
    );

    // An accepted open means the plugin claims an editor surface —
    // run the case's post-open observation (child-HWND contract for
    // `real-editor-attach`, screen pixels for `real-dcomp-pixel`)
    // and close convergence. The observation decides Pass vs Fail;
    // it runs while the lease is still live.
    let observed = match &open_result {
        Some(Ok(_)) => Some((drive.observe_open)(
            gui,
            container_token,
            lease.raw(),
            &mut sessions,
            session_id,
            host,
            handle,
            steps,
        )),
        _ => None,
    };

    // Converge + teardown — a refused/failed open never produced an
    // adapter editor (`editor_live` stays false), so `close` is a
    // no-op adapter call and the rejecting redeemer is never
    // consulted. An accepted open was already closed inside the
    // observation — `close` is then a defined `InvalidState`
    // no-op, skipped explicitly.
    if observed.is_none()
        && let Some(session) = sessions.session_mut(session_id)
    {
        let mut close_ops = rejecting_editor_ops(host, handle);
        let _ = session.close(&mut close_ops);
    }
    let _ = sessions.end_session(session_id);
    cleanup.extend(release_real_slot(gui, window, &key, slot, Some(lease)));
    let _ = host.execute(HostCommand::Destroy { handle });
    cleanup.push("session-ended/lease-released/slot-released/instance-destroyed".to_string());

    let attempt = match open_result {
        Some(result) => RealAttachAttempt::Open(result),
        None => RealAttachAttempt::Setup("editor session vanished before open".to_string()),
    };
    (attempt, cleanup, observed)
}

/// Shared preamble for the editor cases — resolve the plugin pair,
/// build the host, activate the `test_editor` instance. Returns the
/// honest early `ScenarioOutcome` (`NotRun` for an absent artifact,
/// `Fail` for a present-but-broken one, the mapped host error)
/// when any prerequisite fails. The outcome is boxed — it is large
/// and only ever returned, never inspected.
fn prepare_editor_host(
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> Result<(InProcessHost, PluginHandle), Box<ScenarioOutcome>> {
    let Some((library, artifact)) = plugin else {
        return Err(Box::new(match plugin_error {
            Some(unavailable) if unavailable.prerequisite => not_run(format!(
                "plugin artifact unavailable: {}",
                unavailable.detail
            )),
            Some(unavailable) => fail(format!(
                "plugin artifact failed to load: {}",
                unavailable.detail
            )),
            None => not_run("plugin artifact unavailable".to_string()),
        }));
    };
    let plugin_id = artifact.plugin_id.clone();
    let mut host = InProcessHost::new();
    library.register_factories(&mut host);

    let handle = match activate_test_gain(&mut host, &plugin_id) {
        Ok(handle) => handle,
        Err(error) => return Err(Box::new(host_error_outcome("activate", error))),
    };
    Ok((host, handle))
}

/// The honest outcome for a refused/failed attach attempt — `None`
/// when `open` returned `Ok` (the case's observation then decides).
/// The defined `Unsupported` refusal stays `Unsupported`; everything
/// else is `Fail`. Shared by the editor cases' verdict mapping.
fn attach_attempt_failure(attempt: &RealAttachAttempt) -> Option<ScenarioOutcome> {
    match attempt {
        RealAttachAttempt::Open(Ok(_)) => None,
        RealAttachAttempt::Open(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
            outcome.detail = Some(
                "plugin declined OpenGui through the REAL container lease: \
                 createView/isPlatformTypeSupported/attached refused → \
                 HostError::Unsupported → EditorOpError::Unsupported; \
                 the slot/lease/redeem chain itself executed on a real \
                 OS window"
                    .to_string(),
            );
            outcome
                .evidence
                .push("editor-attach:open-gui-declined-real-lease".to_string());
            Some(outcome)
        }
        RealAttachAttempt::Open(Err(error)) => Some(fail(format!("session.open: {error}"))),
        RealAttachAttempt::Setup(detail) => Some(fail(detail.clone())),
    }
}

/// Case identity for [`editor_child_body`] — the strings that name
/// this lifecycle path in reports: the `Pass` detail, the evidence
/// tag, and the observation label used in `Fail` details.
struct ChildCaseIdentity<'a> {
    /// `Pass` detail — names which lifecycle path ran (graceful
    /// close vs host loss).
    pass_detail: &'a str,
    /// Evidence tag pushed onto `Pass` outcomes.
    evidence: &'a str,
    /// Observation label named in `Fail` details.
    label: &'a str,
}

/// The session-open drive signature [`attempt_real_attach`] invokes
/// after `begin_session` — records its own step rows and returns
/// the open landing (`None` = session vanished → `Setup`).
type DriveOpenFn = fn(
    &RealOsGuiTest,
    &mut InProcessHost,
    PluginHandle,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    ParentSlotLease,
    &mut Vec<Value>,
) -> Option<Result<EditorCapabilities, EditorSessionError>>;

/// The post-open observation signature [`attempt_real_attach`]
/// invokes while the lease is live — decides `verified`/`failure`/
/// `extras` for the verdict. `gui` is the live session driver so an
/// observation can redeem leases through the real slot ledger
/// (`real_editor_ops`) — `reattach` is the only verb that consults
/// the redeemer.
type ObserveOpenFn = fn(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> ChildVerification;

/// A child-lifecycle case's session drive — the open drive, the
/// post-open observation, and the verdict identity bundled into one
/// value so [`editor_child_body`] stays within the argument limit.
#[derive(Clone, Copy)]
struct ChildLifecycle<'a> {
    /// Session-open drive invoked after `begin_session`.
    drive_open: DriveOpenFn,
    /// Post-open observation run while the lease is live.
    observe_open: ObserveOpenFn,
    /// Verdict identity — pass detail, evidence tag, label.
    case: &'a ChildCaseIdentity<'a>,
}

/// Shared body for the child-HWND lifecycle cases
/// (`real-editor-attach`, `real-session-terminate`,
/// `real-session-degraded`, `real-session-recovery`,
/// `real-session-timeout`) — identical prerequisite/attempt
/// mapping; the case-supplied [`ChildLifecycle`] drives the open
/// and the post-open observation, which decides the verdict:
/// verified → `Pass` (`pass_detail`/`evidence`),
/// platform-unsupported observation → `Unsupported`, any contract
/// mismatch → `Fail`.
fn editor_child_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    lifecycle: ChildLifecycle<'_>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: lifecycle.drive_open,
            observe_open: lifecycle.observe_open,
        },
    );
    child_attempt_outcome(
        &attempt,
        verification.as_ref(),
        lifecycle.case,
        &steps,
        &cleanup,
    )
}

/// The verdict tail every `editor_child_body`-shape case shares —
/// [`attach_attempt_failure`] first, then the [`ChildVerification`]
/// lattice: supported+verified → `Pass` (`pass_detail`/`evidence`),
/// platform-unsupported observation → `Unsupported`, any contract
/// mismatch → `Fail` naming the first violated check. `steps` and
/// `cleanup` fold into `observed` regardless; the verification's
/// `extras` merge on top.
fn child_attempt_outcome(
    attempt: &RealAttachAttempt,
    verification: Option<&ChildVerification>,
    case: &ChildCaseIdentity<'_>,
    steps: &[Value],
    cleanup: &[String],
) -> ScenarioOutcome {
    let mut outcome = match attach_attempt_failure(attempt) {
        Some(outcome) => outcome,
        None => match verification {
            Some(verification) if verification.supported && verification.verified => {
                // The real `test_editor` IPlugView attached a real
                // child HWND under the leased container and every OS
                // observation agreed — the case's own detail names
                // which lifecycle path ran (graceful close vs host
                // loss vs degrade/recovery/timeout).
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(case.pass_detail.to_string());
                outcome.evidence.push(case.evidence.to_string());
                outcome
            }
            Some(verification) if !verification.supported => {
                // An accepted open off-Windows — the OS observation
                // cannot verify the child contract there, so the
                // case honestly stays `Unsupported` (unreachable
                // today: `NativePluginDock` is Windows-only).
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     child-HWND observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) => fail(format!(
                "editor opened through the REAL container lease but the \
                 {} observation failed: {}",
                case.label,
                verification
                    .failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            None => fail(format!(
                "editor opened but no {} observation was recorded",
                case.label
            )),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-editor-attach` body — the graceful-close child-HWND
/// lifecycle through [`editor_child_body`].
fn editor_attach_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_child_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_editor_child_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "test_editor real IPlugView attached a real child \
                              HWND under the leased container HWND and detached \
                              on close (EnumChildWindows/GetParent/IsWindowVisible \
                              observed; IsWindow(child)==0 after removed(); events \
                              [Attached{Docked}, Closed])",
                evidence: "editor-attach:real-child-hwnd-lifecycle",
                label: "child-HWND",
            },
        },
    )
}

/// `real-editor-attach` case: pre-flight requires
/// `NativePluginDock` (the adapter claims it only where the surface
/// backend mints real container parents), then the body drives the
/// attach chain — or reports the honest artifact/session failure.
fn real_editor_attach_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_attach_body(gui, window, view, plugin, plugin_error))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-retirement` case (Issue #1728) — the real
/// `test_editor` close path driven through the two-phase retirement:
/// the lease is revoked before `session.close`, the container provably
/// survives until the detach ACK (negative control), and the exact
/// generation-checked completion destroys it — a duplicate ACK is
/// rejected.
fn real_editor_retirement_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_child_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            ChildLifecycle {
                drive_open: drive_open_docked,
                observe_open: observe_editor_retirement_lifecycle,
                case: &ChildCaseIdentity {
                    pass_detail: "test_editor real IPlugView close ran through the \
                                  two-phase lease retirement: lease revoked before \
                                  session.close, container alive until the detach ACK \
                                  (negative control), exact-handle completion destroyed \
                                  it (Destroyed disposition), duplicate ACK rejected",
                    evidence: "editor-retirement:two-phase-close",
                    label: "retirement",
                },
            },
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-capture (window/slot-region pixels — never editor pixels)
// ---------------------------------------------------------------------

/// `real-capture`: `capture_frame` on the real window — the pixels
/// are the window/slot region through the OS capture backend
/// (`PrintWindow`/`BitBlt`), explicitly NOT plugin editor pixels:
/// this case never attaches an editor (attach is
/// `real-editor-attach`'s job).
fn real_capture_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        let target = gui.resolve_target(&TargetQuery::new(window, view))?;
        match gui.capture_frame(&target)? {
            CaptureOutcome::Captured(image) => {
                let backend = gui.last_capture_meta().map(|meta| meta.backend);
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(format!(
                    "real OS window pixels captured ({}x{}, backend {backend:?}) — \
                     window/slot-region pixels, NOT plugin editor pixels: no \
                     editor surface is attached in this case",
                    image.width(),
                    image.height(),
                ));
                // AC4 — the captured RGBA bytes' digest is canonical
                // evidence; the opt-in `--pixel-artifacts` PNG adds
                // `{path, sha256}` on top (never a verdict input).
                let mut observed = json!({
                    "width": image.width(),
                    "height": image.height(),
                    "backend": backend,
                    "capture_sha256": rgba_sha256(image.pixels()),
                });
                if let Some(dir) = pixel_artifacts
                    && let Some(obj) = observed.as_object_mut()
                {
                    match save_pixel_artifact(
                        dir,
                        "real-capture-window",
                        image.width(),
                        image.height(),
                        image.pixels(),
                    ) {
                        Ok(artifact) => {
                            obj.insert(
                                "artifact".to_string(),
                                json!({
                                    "path": artifact.path.display().to_string(),
                                    "sha256": artifact.sha256,
                                }),
                            );
                        }
                        Err(error) => {
                            obj.insert("artifact_error".to_string(), json!(error));
                        }
                    }
                }
                outcome.observed = Some(observed);
                outcome
                    .evidence
                    .push("real-capture:window-pixels".to_string());
                Ok(outcome)
            }
            CaptureOutcome::Unsupported { reason } => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(format!("capture_frame unsupported: {reason}"));
                Ok(outcome)
            }
            CaptureOutcome::NotRun { reason } => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::NotRun);
                outcome.detail = Some(format!("capture_frame not_run: {reason}"));
                Ok(outcome)
            }
            other => Err(ScenarioError::Driver(format!(
                "unexpected capture outcome {other:?}"
            ))),
        }
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// case: real-dcomp-pixel (docked editor screen-composited pixels —
// the Issue #532 regression oracle, with the Issue #857 lane-window
// de-occlusion + fail-closed external-occlusion gate)
// ---------------------------------------------------------------------

/// `EDITOR_COLOR` visibility threshold — the fraction of a child's
/// screen-captured pixels that must match the `test_editor` green
/// for the surface to count as "on screen". The fixture fills its
/// whole client area with one solid brush, so a correctly composed
/// surface lands near 1.0 and a fully occluded one near 0.0; 0.5
/// separates the two unambiguously. The measured fraction is always
/// recorded in the step rows, so the threshold stays reviewable.
const EDITOR_COLOR_VISIBLE_FRACTION: f64 = 0.5;

/// `EDITOR_COLOR` (`0x00_00_FF_00` = RGB(0,255,0)) tolerance box —
/// a solid-brush fill survives compositing unchanged, so any pixel
/// inside this box counts as editor green.
fn is_editor_green(r: u8, g: u8, b: u8) -> bool {
    g >= 200 && r <= 80 && b <= 80
}

/// CLAP `test_editor` `EDITOR_COLOR` (`0x00_FF_00_00` COLORREF =
/// RGB(0,0,255)) tolerance box — the Issue #630 AC4 CLAP leg's
/// mirror of [`is_editor_green`].
fn is_editor_blue(r: u8, g: u8, b: u8) -> bool {
    b >= 200 && r <= 80 && g <= 80
}

/// `(editor_color_pixels, total_pixels)` over an RGBA8 frame —
/// `is_editor_color` is the format's `EDITOR_COLOR` predicate
/// ([`PluginFormat::is_editor_color`]).
fn editor_color_stats(rgba: &[u8], is_editor_color: impl Fn(u8, u8, u8) -> bool) -> (u64, u64) {
    let mut matched = 0u64;
    let mut total = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        total += 1;
        if is_editor_color(px[0], px[1], px[2]) {
            matched += 1;
        }
    }
    (matched, total)
}

/// `green/total` as `f64` — counts saturate at `u32::MAX` before the
/// (exact) `u32`→`f64` conversion so no lossy `u64` cast is needed;
/// real captures are far below that bound. `total == 0` reports 0.0.
fn editor_color_fraction(green: u64, total: u64) -> f64 {
    let g = u32::try_from(green).unwrap_or(u32::MAX);
    let t = u32::try_from(total).unwrap_or(u32::MAX).max(1);
    f64::from(g) / f64::from(t)
}

/// A written pixel-artifact PNG — the path plus the SHA-256 of the
/// exact bytes written (AC4 `{path, sha256}` evidence).
struct PixelArtifact {
    /// Where the PNG landed.
    path: PathBuf,
    /// SHA-256 hex of the written PNG bytes.
    sha256: String,
}

/// Writes one captured frame as PNG under `dir` — opt-in artifact
/// evidence for the pixel cases and `real-capture`. The directory
/// is created on demand; the returned `{path, sha256}` lands in the
/// step/observed row. A write failure is returned to the caller,
/// which records it as a note — it never changes a verdict.
fn save_pixel_artifact(
    dir: &Path,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<PixelArtifact, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let image =
        RgbaImage::new(width, height, rgba.to_vec()).map_err(|e| format!("RgbaImage::new: {e}"))?;
    let png = image.to_png().map_err(|e| format!("to_png: {e}"))?;
    let sha256 = format!("{:x}", Sha256::digest(&png));
    let path = dir.join(format!("{name}.png"));
    std::fs::write(&path, &png).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(PixelArtifact { path, sha256 })
}

/// The aggregated screen-pixel outcome — this case's verdict input
/// on top of the shared lifecycle gate.
enum PixelObservation {
    /// At least one child's screen-composited pixels met the
    /// format's `EDITOR_COLOR` threshold — the editor surface is
    /// actually on screen.
    EditorColorSeen,
    /// Every evaluable child was captured, none met the threshold,
    /// and the hit-test resolved inside the measured hierarchy —
    /// the honest unoccluded-but-dark input. Carries the best
    /// observed fraction/backend for the `Fail` detail.
    NoEditorColor {
        /// Highest color fraction observed across children.
        best_fraction: f64,
        /// Backend that produced the best frame.
        best_backend: &'static str,
        /// How many children produced a screen capture.
        evaluated: usize,
    },
    /// Screen captures were produced but at least one hit-test
    /// point on an evaluated child still resolved to an external
    /// top-level window — the sampled pixels cannot be attributed
    /// to the docked child, so the verdict never reads them as
    /// `Pass` or `Fail` (Issue #857 fail-closed gate).
    Occluded {
        /// Hit-test points that resolved to an unrelated
        /// top-level window across evaluated children.
        occluded_points: usize,
        /// How many children produced a screen capture.
        evaluated: usize,
        /// The first covering window's identity for the detail.
        covering: Option<String>,
    },
    /// Screen pixels could not be evaluated at all (window not
    /// presented, no container token, every capture failed) — the
    /// honest `NotRun` input, never a fabricated `Fail`.
    NotEvaluable(String),
}

/// The verdict-carrying result of the post-open pixel observation —
/// `lifecycle_ok` is the same gate `real-editor-attach` applies;
/// `pixels` is this case's additional oracle.
struct PixelVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence) — the same checks as
    /// `real-editor-attach`.
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated screen-pixel outcome.
    pixels: PixelObservation,
    /// `observed` extras — container/child ids, threads, events,
    /// pixel summary (an `Object`, like `ChildVerification`).
    extras: Value,
}

/// Per-child screen-pixel observation while the editor is still
/// attached — the Issue #532 regression oracle. For each observed
/// child HWND: `GetWindowRect` → screen-DC `BitBlt` of the screen
/// rectangle (the composited result the user sees — the primary
/// oracle) → `PrintWindow(child)` and `GetDC`+`BitBlt` of the
/// child's own surface (two `note`-level diagnostics that separate
/// "the plugin painted green" from "the screen shows green").
/// Every capture lands as a step row with backend + green stats;
/// opt-in PNG artifacts are written when `artifacts` is `Some`.
///
/// Issue #857: before the captures the measured root is promoted
/// to the head of the topmost band (bounded + restore contract —
/// see [`deocclusion_promote`]/[`deocclusion_restore`]) so neither
/// the lane's own sibling top-level windows nor a topmost-band
/// foreign window can cover the child rect, and the per-child
/// hit-test results then feed the fail-closed gate: a capture
/// whose hit-test still resolves to an external window is never
/// read as `Pass` or `Fail`.
fn observe_child_pixels(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    format: PluginFormat,
) -> PixelObservation {
    // Evaluability — the top-level window must be presented or the
    // screen says nothing about the editor (minimized/hidden →
    // honest `not_run`, never a fabricated Fail).
    fn not_evaluable(steps: &mut Vec<Value>, reason: &str) -> PixelObservation {
        steps.push(json!({
            "step": "screen_pixels",
            "verdict": "not_run",
            "reason": reason,
        }));
        PixelObservation::NotEvaluable(reason.to_string())
    }
    let Some(token) = container else {
        return not_evaluable(
            steps,
            "no container token — children cannot be located on screen",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return not_evaluable(
                steps,
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => return not_evaluable(steps, "top-level presentation query failed"),
    }

    // Sampling-time de-occlusion (Issue #857) — the baseline
    // snapshot is taken before the promotion and restored after
    // the captures, same bounded mutation contract the foreground
    // probe uses.
    let baseline = deocclusion_promote(&observation.children, steps);

    let mut scan = PixelScan::default();
    for (index, child) in observation.children.iter().enumerate() {
        // The docked child HWND is owned by THIS caller thread
        // (thread_affinity note) — which never pumps its own queue
        // inside the scenario. Both fixtures fill via the class
        // `hbrBackground` on `WM_ERASEBKGND`/`WM_PAINT`, so a queued
        // initial paint can sample as a zero-fraction frame — the
        // Issue #532 (a2) `drain_paint` finding. Drain the child's
        // pending paint on its owner thread before sampling;
        // recorded as a note, never a verdict input.
        let drain = osmut::drain_paint(child.hwnd);
        steps.push(json!({
            "step": "drain_paint",
            "verdict": "note",
            "child_index": index,
            "hwnd": child.hwnd,
            "update_before": drain.update_before,
            "dispatched": drain.dispatched,
            "update_after": drain.update_after,
            "cleared": drain.cleared,
        }));
        observe_one_child_pixels(index, child, token, artifacts, steps, &mut scan, format);
    }

    if let Some(baseline) = baseline.as_ref() {
        deocclusion_restore(baseline, steps);
    }

    if scan.evaluated == 0 {
        PixelObservation::NotEvaluable(format!(
            "no child produced a screen capture{}",
            scan.first_error
                .map_or_else(String::new, |e| format!(" — {e}"))
        ))
    } else if scan.occluded_points > 0 {
        PixelObservation::Occluded {
            occluded_points: scan.occluded_points,
            evaluated: scan.evaluated,
            covering: scan.covering,
        }
    } else if scan.any_editor_color {
        PixelObservation::EditorColorSeen
    } else {
        let (best_fraction, best_backend) = scan.best.unwrap_or((0.0, "none"));
        PixelObservation::NoEditorColor {
            best_fraction,
            best_backend,
            evaluated: scan.evaluated,
        }
    }
}

/// Running totals for [`observe_child_pixels`] — how many children
/// produced a screen capture, whether any met the green threshold,
/// the best fraction/backend seen, and the first capture error.
#[derive(Default)]
struct PixelScan {
    /// Children whose screen capture succeeded.
    evaluated: usize,
    /// Any child met [`EDITOR_COLOR_VISIBLE_FRACTION`].
    any_editor_color: bool,
    /// Best `(green_fraction, backend)` across children.
    best: Option<(f64, &'static str)>,
    /// First screen-capture error, for the `NotEvaluable` detail.
    first_error: Option<String>,
    /// Hit-test points on evaluated children that resolved to an
    /// external top-level window — the Issue #857 fail-closed gate
    /// input: while any exist, the sampled pixels cannot be
    /// attributed to the docked child.
    occluded_points: usize,
    /// The first covering window's identity (`hwnd`/`class_name`)
    /// for the `Occluded` detail — recorded, never fabricated.
    covering: Option<String>,
}

/// Issue #857 — the sampling-time de-occlusion arm. Snapshots the
/// measured root's mutable state through the first observed
/// child's ancestry (`osmut::observe`), then applies the same
/// `raise` → `set_topmost` pair the foreground probe uses to head
/// the topmost band for the capture duration. Returns the baseline
/// snapshot the paired [`deocclusion_restore`] needs — `None` when
/// no child exists to resolve a root through, or when `GA_ROOT`
/// came back null (nothing was mutated either way).
///
/// `HWND_TOP` (`raise_to_top`) alone cannot do this job: it only
/// heads the *non-topmost* band, so any topmost-band window —
/// measured on a real host: a `Chrome_RenderWidgetHostHWND`
/// covering the whole screen region — keeps covering the child.
/// `HWND_TOPMOST` places the root at the head of the topmost band,
/// above every window on the desktop, for the bounded sampling
/// duration; [`deocclusion_restore`] then returns the baseline
/// band, whose flag restoration is the one deterministically
/// verifiable bit.
///
/// The pair mirrors `real-dcomp-foreground`'s proven order — a
/// cold `HWND_TOPMOST` call at this point in the case flow was
/// observed to return success without moving the window
/// (`after.topmost` false, `above_count` unchanged) while the same
/// call after an in-band `HWND_TOP` took effect. When the
/// promotion's after-snapshot still lacks the topmost band, one
/// bounded settle lets GPUI's app thread finish in-flight window
/// work and a single retry runs; whether it took is reported by
/// the retry's own snapshot. A window that still covers
/// afterwards, or a refused `SetWindowPos`, stays for the
/// fail-closed hit-test gate, which turns it into `NotRun` instead
/// of letting its pixels reach the verdict.
fn deocclusion_promote(
    children: &[ChildWindowFacts],
    steps: &mut Vec<Value>,
) -> Option<osmut::RootSnapshot> {
    let first = children.first()?;
    let baseline = osmut::observe(first.hwnd);
    let Some(root) = baseline.root else {
        steps.push(json!({
            "step": "deocclusion_baseline",
            "verdict": "note",
            "snapshot": snapshot_json(&baseline),
            "note": "GA_ROOT returned null for the child HWND — no \
                     root to raise; the hit-test gate decides the \
                     verdict honestly",
        }));
        return None;
    };
    steps.push(json!({
        "step": "deocclusion_baseline",
        "verdict": "note",
        "root": root,
        "snapshot": snapshot_json(&baseline),
    }));
    // A migration measurement must not repair a hidden editor by
    // changing the root's z order. Leave the existing screen capture
    // and occlusion checks intact: an obstructed sample remains NotRun.
    if idle::enabled() {
        steps.push(json!({
            "step": "deocclusion_unassisted",
            "verdict": "note",
            "root": root,
            "mutation": false,
        }));
        return None;
    }
    if !raise_root_for_capture(root, steps) {
        // The API returned success but the band did not take
        // (observed on a live host — the after-snapshot still
        // showed the baseline z-order). Give GPUI's app thread a
        // bounded window to finish in-flight window work, then
        // retry once; the retry's own snapshot reports whether it
        // stuck. Whatever remains is the hit-test gate's call.
        std::thread::sleep(Duration::from_millis(BE_SETTLE_MS));
        steps.push(json!({
            "step": "deocclusion_settle",
            "verdict": "note",
            "settle_ms": BE_SETTLE_MS,
            "settle_kind": "std::thread::sleep",
            "note": "the topmost promotion returned success but \
                     after.topmost stayed false — settle once so \
                     GPUI's app thread can finish in-flight window \
                     work, then retry the band change",
        }));
        let retry = osmut::set_topmost(root);
        steps.push(json!({
            "step": "deocclusion_apply_topmost_retry",
            "verdict": if retry.applied { "pass" } else { "fail" },
            "mutation": mutation_json(&retry),
            "note": "single bounded retry of the topmost-band \
                     promotion after the settle — its own \
                     after-snapshot reports whether the band took",
        }));
    }
    Some(baseline)
}

fn raise_root_for_capture(root: u64, steps: &mut Vec<Value>) -> bool {
    let raise = osmut::raise_to_top(root);
    steps.push(json!({
        "step": "deocclusion_apply_raise",
        "verdict": if raise.applied { "pass" } else { "fail" },
        "mutation": mutation_json(&raise),
        "note": "in-band raise first — same order as the foreground \
                 probe's proven pair (Issue #857); a refused \
                 SetWindowPos is recorded and the hit-test gate \
                 reports the occlusion honestly",
    }));
    let topmost = osmut::set_topmost(root);
    steps.push(json!({
        "step": "deocclusion_apply_topmost",
        "verdict": if topmost.applied { "pass" } else { "fail" },
        "mutation": mutation_json(&topmost),
        "note": "promote the measured root to the head of the \
                 topmost band for the sampling duration \
                 (Issue #857) — a refused SetWindowPos leaves the \
                 arrangement unchanged and the hit-test gate \
                 reports the occlusion honestly",
    }));
    topmost.after.topmost
}

/// The paired restore — `osmut::restore` against the pre-raise
/// baseline, always attempted once the baseline was taken (same
/// bounded contract as the foreground probe). The popup case requires
/// successful cleanup before it can start the outside-click round.
fn deocclusion_restore(baseline: &osmut::RootSnapshot, steps: &mut Vec<Value>) -> bool {
    let restore = osmut::restore(baseline);
    let restore_ops_ok = restore
        .ops
        .iter()
        .all(|op| !op.api.starts_with("SetWindowPos") || op.applied);
    let restored = restore.topmost_restored && restore_ops_ok;
    steps.push(json!({
        "step": "deocclusion_restore",
        "verdict": if restored { "pass" } else { "fail" },
        "restore": restore_json(&restore),
        "note": "topmost flag restoration is verified; z-order and \
                 foreground are best-effort — zorder_before/after and \
                 foreground_before/final record what could and could \
                 not be restored, never claimed",
    }));
    restored
}

/// Records the opt-in PNG artifact for one capture into its step
/// row — `artifact: {path, sha256}` on success, `artifact_error` on
/// failure; a write failure never changes a verdict.
fn record_pixel_artifact(
    row: &mut Value,
    dir: Option<&Path>,
    name: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    let Some(dir) = dir else { return };
    match save_pixel_artifact(dir, name, width, height, rgba) {
        Ok(artifact) => {
            row["artifact"] = json!({
                "path": artifact.path.display().to_string(),
                "sha256": artifact.sha256,
            });
        }
        Err(error) => row["artifact_error"] = json!(error),
    }
}

/// One child's pixel observation while attached: `GetWindowRect` →
/// screen-DC `BitBlt` of the screen rectangle (primary oracle —
/// what the user sees) → `PrintWindow(child)` and `GetDC`+`BitBlt`
/// of the child's own surface (two `note`-level diagnostics that
/// separate "the plugin painted green" from "the screen shows
/// green") → query-only occlusion diagnostics (root exstyle,
/// sibling z-order, `WindowFromPoint`). The diagnostics stay
/// `note`-level and never touch the green oracle itself, but the
/// hit-test roles do feed the Issue #857 fail-closed gate: a
/// capture whose points resolve to an external top-level window
/// cannot be attributed to the docked child.
fn observe_one_child_pixels(
    index: usize,
    child: &ChildWindowFacts,
    container: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    scan: &mut PixelScan,
    format: PluginFormat,
) {
    let hwnd = child.hwnd;
    let color_key = format.editor_color_key();

    // screen_rect — GetWindowRect in virtual-screen coordinates.
    let rect = ospix::window_screen_rect(hwnd);
    match &rect {
        Ok(r) => steps.push(json!({
            "step": "screen_rect",
            "verdict": "pass",
            "hwnd": hwnd,
            "left": r.left,
            "top": r.top,
            "width": r.width,
            "height": r.height,
        })),
        Err(error) => steps.push(json!({
            "step": "screen_rect",
            "verdict": "not_run",
            "hwnd": hwnd,
            "error": error,
        })),
    }

    // Primary oracle — screen-DC BitBlt of the child's screen
    // rectangle: what the user actually sees (DComp visual,
    // other HWNDs, cursor included).
    let screen = match rect {
        Ok(r) => ospix::capture_screen_rect(r),
        Err(error) => Err(error),
    };
    let captured = screen.is_ok();
    match &screen {
        Ok(capture) => {
            scan.evaluated += 1;
            let (matched, total) =
                editor_color_stats(&capture.rgba, |r, g, b| format.is_editor_color(r, g, b));
            let fraction = editor_color_fraction(matched, total);
            if fraction >= EDITOR_COLOR_VISIBLE_FRACTION {
                scan.any_editor_color = true;
            }
            if scan.best.is_none_or(|(f, _)| fraction > f) {
                scan.best = Some((fraction, capture.backend));
            }
            let mut row = json!({
                "step": "screen_pixels",
                "verdict": if fraction >= EDITOR_COLOR_VISIBLE_FRACTION {
                    "pass"
                } else {
                    "fail"
                },
                "hwnd": hwnd,
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "total_pixels": total,
                "threshold": EDITOR_COLOR_VISIBLE_FRACTION,
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            // The measured-color keys name the format's EDITOR_COLOR
            // honestly — `green_*` for VST3, `blue_*` for CLAP.
            row[format!("{color_key}_pixels")] = json!(matched);
            row[format!("{color_key}_fraction")] = json!(fraction);
            record_pixel_artifact(
                &mut row,
                artifacts,
                &format!("real-dcomp-pixel-screen-{index}"),
                capture.width,
                capture.height,
                &capture.rgba,
            );
            steps.push(row);
        }
        Err(error) => {
            if scan.first_error.is_none() {
                scan.first_error = Some(format!("hwnd={hwnd:#x}: {error}"));
            }
            steps.push(json!({
                "step": "screen_pixels",
                "verdict": "not_run",
                "hwnd": hwnd,
                "error": error,
            }));
        }
    }

    record_printwindow_pixels(index, hwnd, artifacts, steps, format);
    record_windowdc_pixels(index, hwnd, artifacts, steps, format);
    let facts = record_occlusion_notes(hwnd, container, steps);

    // Issue #857 fail-closed gate input — count the probe points
    // that still resolve to an external top-level window. Only an
    // evaluated capture can mislead the oracle, so the count is
    // taken on evaluated children only.
    if captured {
        for hit in &facts.hits {
            let role = hit.window.as_ref().map_or("none", |row| {
                occlusion_role(row.hwnd, hwnd, container, facts.root)
            });
            if role == "other" {
                scan.occluded_points += 1;
                if scan.covering.is_none() {
                    scan.covering = hit.window.as_ref().map(|row| {
                        format!(
                            "hwnd {} class {}",
                            row.hwnd,
                            row.class_name.as_deref().unwrap_or("unknown")
                        )
                    });
                }
            }
        }
    }
}

/// Query-only occlusion diagnostics for one docked child — three
/// `note`-level step rows that separate *which layer* hides the
/// child's pixels without touching the green oracle:
///
/// - `occlusion_exstyle` — the GPUI root HWND's `GWL_EXSTYLE`
///   (`WS_EX_NOREDIRECTIONBITMAP` proves whether
///   `GPUI_DISABLE_DIRECT_COMPOSITION` reached GPUI's window
///   creation on this run).
/// - `occlusion_zorder` — direct children of the child's parent
///   and of the root in z-order, with role labels and
///   above-reference flags — HWND-level cover candidates.
/// - `occlusion_hit_test` — `WindowFromPoint` at five points
///   inside the child's screen rect — the HWND the window manager
///   considers topmost there.
///
/// All reads go through [`osoccl::probe`]; every row is
/// `verdict: "note"` and failures degrade to `error` fields,
/// never to fabricated observations. The probed facts are
/// returned so the caller can feed the hit-test roles into the
/// Issue #857 fail-closed verdict gate — the rows themselves
/// stay `note`-level either way.
fn record_occlusion_notes(
    hwnd: u64,
    container: u64,
    steps: &mut Vec<Value>,
) -> osoccl::OcclusionFacts {
    let facts = osoccl::probe(hwnd);
    if !facts.supported {
        steps.push(json!({
            "step": "occlusion",
            "verdict": "note",
            "hwnd": hwnd,
            "supported": false,
            "note": "OS occlusion observation is unsupported on this platform",
        }));
        return facts;
    }
    steps.push(occlusion_exstyle_row(hwnd, &facts));
    steps.push(occlusion_zorder_row(hwnd, container, &facts));
    steps.push(occlusion_hit_test_row(hwnd, container, &facts));
    facts
}

/// `occlusion_exstyle` row — the extended style of every window
/// on the probed chain (root, parent/container, child), not just
/// the root. `noredirectionbitmap` on the root is the DComp-path
/// marker: GPUI sets `WS_EX_NOREDIRECTIONBITMAP` only when direct
/// composition is enabled, so its per-run value is the env-var
/// effectiveness evidence. The child/parent styles carry the
/// hit-test-relevant bits (`WS_EX_TRANSPARENT` etc.) that the
/// root-only record cannot see.
fn occlusion_exstyle_row(hwnd: u64, facts: &osoccl::OcclusionFacts) -> Value {
    let exstyle = |e: &Option<osoccl::ExstyleFacts>| {
        e.as_ref().map(|e| {
            json!({
                "value": e.value,
                "noredirectionbitmap": e.noredirectionbitmap(),
                "topmost": e.topmost(),
                "layered": e.layered(),
                "transparent": e.transparent(),
                "noactivate": e.noactivate(),
                "toolwindow": e.toolwindow(),
                "appwindow": e.appwindow(),
            })
        })
    };
    json!({
        "step": "occlusion_exstyle",
        "verdict": "note",
        "hwnd": hwnd,
        "root": facts.root,
        "exstyle": exstyle(&facts.root_exstyle).unwrap_or(Value::Null),
        "exstyle_error": facts.root_exstyle_error,
        "child_exstyle": exstyle(&facts.child_exstyle).unwrap_or(Value::Null),
        "child_exstyle_error": facts.child_exstyle_error,
        "parent_exstyle": exstyle(&facts.parent_exstyle).unwrap_or(Value::Null),
        "parent_exstyle_error": facts.parent_exstyle_error,
        "note": "GWL_EXSTYLE of the probed chain (root/parent/child) \
                — root WS_EX_NOREDIRECTIONBITMAP marks the DComp path \
                (absent only when GPUI_DISABLE_DIRECT_COMPOSITION took \
                effect); child/parent styles carry hit-test-relevant \
                bits such as WS_EX_TRANSPARENT",
    })
}

/// `occlusion_zorder` row — both sibling walks with role labels.
/// `parent_children` is annotated `above_editor` (position above
/// the docked child); `root_children` is annotated
/// `above_container` (position above the container). A `null`
/// flag means the reference window was not found in that list —
/// unknown, never assumed.
fn occlusion_zorder_row(hwnd: u64, container: u64, facts: &osoccl::OcclusionFacts) -> Value {
    json!({
        "step": "occlusion_zorder",
        "verdict": "note",
        "hwnd": hwnd,
        "parent": facts.parent,
        "parent_children": occlusion_zorder_list(
            facts.parent_children.as_ref(),
            "GetParent returned null — no parent to enumerate",
            hwnd,
            "above_editor",
            hwnd,
            container,
            facts.root,
        ),
        "root_children": occlusion_zorder_list(
            facts.root_children.as_ref(),
            "GetAncestor(GA_ROOT) returned null — no root to enumerate",
            container,
            "above_container",
            hwnd,
            container,
            facts.root,
        ),
        "note": "direct-child z-order walks (topmost first) — \
                siblings above the child/container are HWND-level \
                occlusion candidates",
    })
}

/// Serializes one [`osoccl::ZOrder`] option: `{children, truncated}`
/// when the walk ran, `{error}` when there was no window to
/// enumerate (`skipped_reason` names which query came back null).
/// Each entry carries its z-order position, role, the `above_key`
/// flag relative to `reference`, and the window's identifying
/// facts.
fn occlusion_zorder_list(
    result: Option<&osoccl::ZOrder>,
    skipped_reason: &str,
    reference: u64,
    above_key: &str,
    child: u64,
    container: u64,
    root: Option<u64>,
) -> Value {
    match result {
        None => json!({ "error": skipped_reason }),
        Some(zorder) => {
            let reference_index = zorder.children.iter().position(|row| row.hwnd == reference);
            let children: Vec<Value> = zorder
                .children
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut entry = occlusion_window_json(row);
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert(
                            "role".to_string(),
                            json!(occlusion_role(row.hwnd, child, container, root)),
                        );
                        obj.insert(
                            above_key.to_string(),
                            json!(reference_index.map(|r| index < r)),
                        );
                    }
                    entry
                })
                .collect();
            json!({
                "children": children,
                "truncated": zorder.truncated,
            })
        }
    }
}

/// `occlusion_hit_test` row — `WindowFromPoint` at the
/// representative points inside the child's screen rectangle,
/// each resolved to a role. `WindowFromPoint` sees the window
/// manager's z-order/visibility only — `DComp` visuals and
/// flip-model presentation planes are not HWNDs and cannot appear
/// here, so a child answer does not by itself prove compositor-
/// level occlusion (recorded limitation — the green oracle reads
/// the composited screen either way). The row's roles do feed
/// one verdict path: the Issue #857 fail-closed gate, where an
/// `other` answer keeps the capture out of the Pass/Fail
/// decision. The hit-test also *skips* hidden and disabled
/// windows and their subtrees, so a non-child answer means
/// "covered OR skipped" — the `child_window`/`parent_window`/
/// `root_window` rows record the chain's probe-time `visible`/
/// `disabled`/`alive`/exstyle state that disambiguates the two.
fn occlusion_hit_test_row(hwnd: u64, container: u64, facts: &osoccl::OcclusionFacts) -> Value {
    let points: Vec<Value> = facts
        .hits
        .iter()
        .map(|hit| {
            // Uniform key set for resolved and NULL hits — absent
            // window facts serialize as `null`, never fabricated.
            let mut entry = match &hit.window {
                Some(row) => {
                    let mut entry = occlusion_window_json(row);
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert(
                            "role".to_string(),
                            json!(occlusion_role(row.hwnd, hwnd, container, facts.root)),
                        );
                    }
                    entry
                }
                None => json!({
                    "hwnd": Value::Null,
                    "z_index": Value::Null,
                    "class_name": Value::Null,
                    "rect": Value::Null,
                    "visible": Value::Null,
                    "alive": Value::Null,
                    "disabled": Value::Null,
                    "role": "none",
                }),
            };
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("x".to_string(), json!(hit.x));
                obj.insert("y".to_string(), json!(hit.y));
            }
            entry
        })
        .collect();
    json!({
        "step": "occlusion_hit_test",
        "verdict": "note",
        "hwnd": hwnd,
        "child_rect": occlusion_rect_json(facts.child_rect),
        "child_window": occlusion_window_json(&facts.child),
        "parent_window": facts
            .parent_window
            .as_ref()
            .map_or(Value::Null, occlusion_window_json),
        "root_window": facts
            .root_window
            .as_ref()
            .map_or(Value::Null, occlusion_window_json),
        "points": points,
        "note": "WindowFromPoint at representative points inside the \
                child rect — HWND-level hit-test only; compositor \
                visuals/planes are not HWNDs. Hidden/disabled windows \
                are skipped: child/parent/root_window rows carry the \
                chain's probe-time visible/disabled/alive state to \
                separate 'covered' from 'skipped'",
    })
}

/// Role label for one observed HWND relative to the docked child,
/// the container token, and the GPUI root — `other` covers any
/// unrelated window (including GPUI-owned children that are not
/// the container).
fn occlusion_role(hwnd: u64, child: u64, container: u64, root: Option<u64>) -> &'static str {
    if hwnd == child {
        "editor_child"
    } else if hwnd == container {
        "container"
    } else if root == Some(hwnd) {
        "root"
    } else {
        "other"
    }
}

/// Plain-JSON form of one [`osoccl::WindowRow`] — `z_index` is
/// `null` for rows that did not come from a z-order walk.
fn occlusion_window_json(row: &osoccl::WindowRow) -> Value {
    json!({
        "hwnd": row.hwnd,
        "z_index": row.z_index,
        "class_name": row.class_name,
        "rect": occlusion_rect_json(row.rect),
        "visible": row.visible,
        "alive": row.alive,
        "disabled": row.disabled,
    })
}

/// Plain-JSON form of an [`ospix::ScreenRect`].
fn occlusion_rect_json(rect: Option<ospix::ScreenRect>) -> Value {
    rect.map_or(Value::Null, |r| {
        json!({
            "left": r.left,
            "top": r.top,
            "width": r.width,
            "height": r.height,
        })
    })
}

/// The `GetDC`+`BitBlt` diagnostic — the child HWND's own backing
/// surface as GDI last painted it, read without screen composition
/// or `WM_PRINT`. `note` level only, like [`record_printwindow_pixels`]:
/// together the two diagnostics separate "child painted green but
/// the compositor hides it" from "the child surface never received
/// the fill".
fn record_windowdc_pixels(
    index: usize,
    hwnd: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    format: PluginFormat,
) {
    match ospix::capture_window_dc(hwnd) {
        Ok(capture) => {
            let (matched, total) =
                editor_color_stats(&capture.rgba, |r, g, b| format.is_editor_color(r, g, b));
            let fraction = editor_color_fraction(matched, total);
            let color_key = format.editor_color_key();
            let mut row = json!({
                "step": "windowdc_pixels",
                "verdict": "note",
                "hwnd": hwnd,
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "total_pixels": total,
                "note": "child's own window-DC surface via GetDC+BitBlt — \
                        NOT the on-screen composition; diagnostic only",
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            row[format!("{color_key}_pixels")] = json!(matched);
            row[format!("{color_key}_fraction")] = json!(fraction);
            record_pixel_artifact(
                &mut row,
                artifacts,
                &format!("real-dcomp-pixel-windowdc-{index}"),
                capture.width,
                capture.height,
                &capture.rgba,
            );
            steps.push(row);
        }
        Err(error) => steps.push(json!({
            "step": "windowdc_pixels",
            "verdict": "note",
            "hwnd": hwnd,
            "error": error,
        })),
    }
}

/// The `PrintWindow(child)` diagnostic — the child's own raster,
/// NOT the on-screen composition. `note` level only: it can prove
/// the plugin painted green even when the screen never shows it
/// (the `DComp` occlusion signature).
fn record_printwindow_pixels(
    index: usize,
    hwnd: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    format: PluginFormat,
) {
    match ospix::capture_print_window(hwnd) {
        Ok(capture) => {
            let (matched, total) =
                editor_color_stats(&capture.rgba, |r, g, b| format.is_editor_color(r, g, b));
            let fraction = editor_color_fraction(matched, total);
            let color_key = format.editor_color_key();
            let mut row = json!({
                "step": "printwindow_pixels",
                "verdict": "note",
                "hwnd": hwnd,
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "total_pixels": total,
                "note": "child's own raster via PrintWindow — NOT \
                        the on-screen composition; diagnostic only",
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            row[format!("{color_key}_pixels")] = json!(matched);
            row[format!("{color_key}_fraction")] = json!(fraction);
            record_pixel_artifact(
                &mut row,
                artifacts,
                &format!("real-dcomp-pixel-printwindow-{index}"),
                capture.width,
                capture.height,
                &capture.rgba,
            );
            steps.push(row);
        }
        Err(error) => steps.push(json!({
            "step": "printwindow_pixels",
            "verdict": "note",
            "hwnd": hwnd,
            "error": error,
        })),
    }
}

/// `observed` extras for the pixel case — the shared child/session
/// fields plus the aggregated pixel outcome.
fn pixel_extras(
    container: Option<u64>,
    observation: &ChildWindowObservation,
    events: &[String],
    pixels: &PixelObservation,
    format: PluginFormat,
) -> Map<String, Value> {
    let mut extras = child_extras(container, observation, events);
    let color_key = format.editor_color_key();
    let observed_key = format!("{color_key}_observed");
    let summary = match pixels {
        PixelObservation::EditorColorSeen => json!({ observed_key: true }),
        PixelObservation::NoEditorColor {
            best_fraction,
            best_backend,
            evaluated,
        } => {
            let mut row = json!({
                observed_key: false,
                "best_backend": best_backend,
                "evaluated_children": evaluated,
            });
            row[format!("best_{color_key}_fraction")] = json!(best_fraction);
            row
        }
        PixelObservation::Occluded {
            occluded_points,
            evaluated,
            covering,
        } => json!({
            observed_key: Value::Null,
            "occluded": {
                "occluded_points": occluded_points,
                "evaluated_children": evaluated,
                "covering": covering,
            },
        }),
        PixelObservation::NotEvaluable(reason) => json!({
            observed_key: Value::Null,
            "not_evaluable": reason,
        }),
    };
    extras.insert("screen_pixels".to_string(), summary);
    extras
}

/// `real-dcomp-pixel`'s post-open observation bound to its artifact
/// directory — a named `impl FnOnce` wrapper so the closure's
/// parameter types are inferred against the [`AttachDrive`] contract
/// (a bare closure literal inside the struct cannot infer them).
fn pixel_observe(
    artifacts: Option<&Path>,
    format: PluginFormat,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> PixelVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_pixel_lifecycle(
            container, sessions, session_id, host, handle, artifacts, steps, format,
        )
    }
}

/// `real-dcomp-foreground`'s post-open observation bound to its
/// artifact directory — see [`pixel_observe`].
fn foreground_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> ForegroundVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_foreground_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// `real-dcomp-present`'s post-open observation bound to its
/// artifact directory — see [`pixel_observe`].
fn present_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> PresentationVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_presentation_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// Post-open pixel observation + close convergence for an accepted
/// `session.open(Docked)` — the `real-dcomp-pixel` counterpart of
/// [`observe_editor_child_lifecycle`]. Same attach contract checks,
/// then — while still attached — the screen-composited pixel
/// observation ([`observe_child_pixels`]), then the shared close →
/// detach → convergence tail ([`conclude_editor_session`]).
#[expect(clippy::too_many_arguments)]
fn observe_editor_pixel_lifecycle(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    format: PluginFormat,
) -> PixelVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    // Phase 1b — screen-composited pixels while still attached (the
    // Issue #532 oracle). Off-Windows there is no pixel concept
    // either — recorded as not evaluable, never fabricated.
    let pixels = if observation.supported {
        observe_child_pixels(&observation, container, artifacts, steps, format)
    } else {
        steps.push(json!({
            "step": "screen_pixels",
            "verdict": "unsupported",
            "detail": "OS pixel observation is Windows-only",
        }));
        PixelObservation::NotEvaluable("OS pixel observation is Windows-only".to_string())
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    PixelVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(pixel_extras(
            container,
            &observation,
            &rendered,
            &pixels,
            format,
        )),
        pixels,
    }
}

/// `real-dcomp-pixel`/`real-clap-dcomp-pixel`: the same real attach
/// path as `real-editor-attach`, plus the screen-composited pixel
/// oracle — does the format's `EDITOR_COLOR` fill actually appear
/// in the pixels the user sees? For the sampling duration the
/// measured window hierarchy is promoted to the head of the topmost
/// band (Issue #857 bounded + restore de-occlusion), so `Pass` is
/// claimed when the editor color is really observed on screen,
/// `Fail` only when the hierarchy is hit-test visible yet the
/// screen shows none of it, and `NotRun` when the pixels are
/// unevaluable — including the fail-closed case where a hit-test
/// point still resolves to an external top-level window, whose
/// pixels are never read as a `Pass`/`Fail` either way.
fn editor_pixel_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
    format: PluginFormat,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: pixel_observe(artifacts, format),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                // An accepted open off-Windows — neither the child
                // contract nor the pixels can be observed there, so
                // the case honestly stays `Unsupported` (unreachable
                // today: `NativePluginDock` is Windows-only).
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     pixel observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) => match &verification.pixels {
                PixelObservation::EditorColorSeen => {
                    let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                    outcome.detail = Some(format!(
                        "docked test_editor child HWND's screen-composited \
                         pixels show EDITOR_COLOR {} — the editor \
                         surface is actually visible on screen",
                        format.editor_color_key()
                    ));
                    outcome.evidence.push(format!(
                        "dcomp-pixel:editor-{}-on-screen",
                        format.editor_color_key()
                    ));
                    outcome
                }
                PixelObservation::NoEditorColor {
                    best_fraction,
                    best_backend,
                    evaluated,
                } => fail(format!(
                    "editor lifecycle verified but {evaluated} child screen \
                     capture(s) show no EDITOR_COLOR {key} (best \
                     {key}_fraction={best_fraction:.3} via {best_backend}) — \
                     the hit-test resolved inside the measured hierarchy, so \
                     the miss is not lane-window occlusion",
                    key = format.editor_color_key()
                )),
                PixelObservation::Occluded {
                    occluded_points,
                    evaluated,
                    covering,
                } => not_run(format!(
                    "editor lifecycle verified but the screen-pixel oracle is \
                     still occluded: {occluded_points} hit-test point(s) \
                     across {evaluated} evaluated child capture(s) resolve \
                     to an external top-level window{} — pixels outside the \
                     measured hierarchy are never read as Pass or Fail",
                    covering
                        .as_ref()
                        .map_or_else(String::new, |c| format!(" ({c})"))
                )),
                PixelObservation::NotEvaluable(reason) => not_run(format!(
                    "editor lifecycle verified but screen pixels are not \
                     evaluable: {reason}"
                )),
            },
            None => fail("editor opened but no pixel observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-pixel` case: pre-flight requires `NativePluginDock`
/// and `VisualCapture` (the adapter claims the former only where
/// the surface backend mints real container parents; the latter
/// marks the pixel oracle), then the body drives the attach chain
/// plus the screen-pixel observation — or reports the honest
/// artifact/session/environment outcome.
fn real_dcomp_pixel_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    dcomp_pixel_case(ctx, spec)
}

/// The format-shared `dcomp-pixel` body — `real-dcomp-pixel`
/// (VST3) and `real-clap-dcomp-pixel` (CLAP) drive the identical
/// attach + screen-pixel lifecycle through [`editor_pixel_body`]
/// with the context's `EDITOR_COLOR` predicate ([`RealDockContext::format`]).
fn dcomp_pixel_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let format = ctx.format;
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_pixel_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
            format,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-foreground (Issue #532 foreground/z-order probe)
// ---------------------------------------------------------------------

/// The aggregated foreground/z-order probe outcome — whether the
/// baseline could be taken, whether every planned mutation stage
/// executed, and whether state was restored. The bisect *result*
/// (did green appear, which HWND answered the hit-test) lives in
/// the step rows as data; this struct carries only the probe's own
/// execution/restore verdict inputs.
#[derive(Debug, Default)]
struct ProbeOutcome {
    /// `false` when the baseline could not be taken (no container,
    /// window not presented, no children, root unresolvable) — the
    /// case then reports `NotRun`, never a fabricated verdict.
    evaluated: bool,
    /// Every planned z-order mutation applied (`SetWindowPos`
    /// TRUE) and the foreground attempt was issued. A refused
    /// `SetForegroundWindow` still counts as executed — the
    /// refusal is recorded data, not a skipped stage.
    executed: bool,
    /// `osmut::restore` verification passed — topmost flag back to
    /// baseline and every `SetWindowPos` restore op applied.
    restored: bool,
    /// First violated probe check (`name: detail`).
    failure: Option<String>,
}

impl ProbeOutcome {
    /// Probe could not be evaluated — records a `not_run` row and
    /// returns the honest outcome. The reason is carried in
    /// `failure` so the case-level `NotRun` detail names the cause,
    /// not a generic fallback. `step` is the probe's own row name
    /// (`fg_probe`/`uc_probe`).
    fn not_evaluable(steps: &mut Vec<Value>, step: &'static str, reason: &str) -> Self {
        steps.push(json!({
            "step": step,
            "verdict": "not_run",
            "reason": reason,
        }));
        Self {
            failure: Some(reason.to_string()),
            ..Self::default()
        }
    }

    /// Off-Windows / unsupported platform — records an
    /// `unsupported` row; unreachable today (`NativePluginDock` is
    /// Windows-only) but kept honest.
    fn unsupported(steps: &mut Vec<Value>, step: &'static str) -> Self {
        steps.push(json!({
            "step": step,
            "verdict": "unsupported",
            "detail": "OS window-state mutation is Windows-only",
        }));
        Self::default()
    }
}

/// Step-row and pixel-artifact naming for a mutation probe — the
/// foreground (`fg`) and uncovered-baseline (`uc`) cases share the
/// staged mutation/restore machinery, and the labels keep each
/// case's `*_apply_*`/`*_observe_*`/`*_restore` rows and PNG names
/// distinct so evidence never conflates the two probes.
#[derive(Clone, Copy)]
struct ProbeLabels {
    /// Step-row prefix (`fg` → `fg_observe_baseline`, ...).
    step: &'static str,
    /// Pixel-artifact file prefix (`real-dcomp-foreground`, ...).
    artifact: &'static str,
}

/// The foreground case's labels — preserves every `fg_*` step name
/// recorded by the PR `#693` evidence.
const FG_LABELS: ProbeLabels = ProbeLabels {
    step: "fg",
    artifact: "real-dcomp-foreground",
};

/// The uncovered-baseline case's labels.
const UC_LABELS: ProbeLabels = ProbeLabels {
    step: "uc",
    artifact: "real-dcomp-uncovered",
};

/// Verification for `real-dcomp-foreground` — same lifecycle
/// contract as [`PixelVerification`] plus the probe outcome. The
/// case verdict reads `lifecycle_ok` + `probe.{evaluated,
/// executed,restored}` only; screen green and hit-test answers are
/// bisect *data*, never verdict inputs.
struct ForegroundVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence) — the same checks as
    /// `real-editor-attach`.
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome.
    probe: ProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe summary (an `Object`, like `PixelVerification`).
    extras: Value,
}

/// Plain-JSON form of one [`osmut::RootSnapshot`] — every field is
/// already a plain value; `exstyle` is flattened to its
/// compositor-relevant bits.
fn snapshot_json(snapshot: &osmut::RootSnapshot) -> Value {
    json!({
        "supported": snapshot.supported,
        "root": snapshot.root,
        "exstyle": snapshot.exstyle.as_ref().map(|e| json!({
            "value": e.value,
            "noredirectionbitmap": e.noredirectionbitmap(),
            "topmost": e.topmost(),
            "layered": e.layered(),
            "transparent": e.transparent(),
            "noactivate": e.noactivate(),
            "toolwindow": e.toolwindow(),
            "appwindow": e.appwindow(),
        })),
        "topmost": snapshot.topmost,
        "above_count": snapshot.above_count,
        "above_hwnd": snapshot.above_hwnd,
        "below_hwnd": snapshot.below_hwnd,
        "foreground": snapshot.foreground,
        "truncated": snapshot.truncated,
    })
}

/// Plain-JSON form of one [`osmut::MutationOutcome`].
fn mutation_json(outcome: &osmut::MutationOutcome) -> Value {
    json!({
        "api": outcome.api,
        "applied": outcome.applied,
        "win32_error": outcome.win32_error,
        "after": snapshot_json(&outcome.after),
    })
}

/// Plain-JSON form of one [`osmut::RestoreOutcome`] — every restore
/// op plus the verification fields (`topmost_restored` is the only
/// deterministic check; z-order/foreground are recorded observed
/// values, never claimed restored).
fn restore_json(outcome: &osmut::RestoreOutcome) -> Value {
    json!({
        "ops": outcome.ops.iter().map(mutation_json).collect::<Vec<_>>(),
        "topmost_restored": outcome.topmost_restored,
        "zorder_before": {
            "above_count": outcome.zorder_before.0,
            "above_hwnd": outcome.zorder_before.1,
        },
        "zorder_after": {
            "above_count": outcome.zorder_after.0,
            "above_hwnd": outcome.zorder_after.1,
        },
        "foreground_before": outcome.foreground_before,
        "foreground_attempted": outcome.foreground_attempted,
        "foreground_final": outcome.foreground_final,
        "final_state": snapshot_json(&outcome.final_state),
    })
}

/// One per-child re-observation at one probe stage — `WindowFromPoint`
/// hit-test roles plus the screen-composited green fraction. Both are
/// `note`-level bisect *data*; the rows never feed a case verdict by
/// themselves. The stage name distinguishes baseline/raise/foreground/
/// topmost/restore. Returns the queried [`osoccl::OcclusionFacts`] so
/// callers can derive further facts (e.g. the uncovered check or an
/// environmental validity gate) without re-probing.
fn record_foreground_observation(
    stage: &str,
    index: usize,
    hwnd: u64,
    container: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    labels: ProbeLabels,
) -> osoccl::OcclusionFacts {
    let facts = osoccl::probe(hwnd);
    let root = facts.root;
    let hits: Vec<Value> = facts
        .hits
        .iter()
        .map(|hit| match &hit.window {
            Some(row) => json!({
                "x": hit.x,
                "y": hit.y,
                "hwnd": row.hwnd,
                "class_name": row.class_name,
                "role": occlusion_role(row.hwnd, hwnd, container, root),
                "visible": row.visible,
                "alive": row.alive,
            }),
            None => json!({
                "x": hit.x,
                "y": hit.y,
                "hwnd": Value::Null,
                "role": "none",
            }),
        })
        .collect();

    // Screen-composited green fraction — the same oracle
    // `real-dcomp-pixel` reads, re-sampled after each mutation. A
    // capture failure degrades to an `error` field, never a verdict.
    let screen = ospix::window_screen_rect(hwnd).and_then(ospix::capture_screen_rect);
    let mut screen_json = match &screen {
        Ok(capture) => {
            let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
            let fraction = editor_color_fraction(green, total);
            let mut row = json!({
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "green_pixels": green,
                "total_pixels": total,
                "green_fraction": fraction,
                "threshold": EDITOR_COLOR_VISIBLE_FRACTION,
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            record_pixel_artifact(
                &mut row,
                artifacts,
                &format!("{}-{stage}-{index}", labels.artifact),
                capture.width,
                capture.height,
                &capture.rgba,
            );
            row
        }
        Err(error) => json!({ "error": error }),
    };
    if let Some(obj) = screen_json.as_object_mut() {
        obj.insert("stage".to_string(), json!(stage));
    }

    steps.push(json!({
        "step": format!("{}_observe_{stage}", labels.step),
        "verdict": "note",
        "stage": stage,
        "child_index": index,
        "hwnd": hwnd,
        "root": root,
        "hits": hits,
        "screen": screen_json,
    }));
    facts
}

/// The mutation probe itself — runs while the editor is still
/// attached (lease live, child HWNDs present). Baseline snapshot +
/// per-child observation, then the three mutation stages (raise →
/// foreground → topmost) each followed by a per-child re-observation,
/// then `osmut::restore` + a final per-child observation. The root
/// is shared across children, so mutations apply once per stage and
/// every child is re-observed at each stage.
fn foreground_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ProbeOutcome {
    let Some(token) = container else {
        return ProbeOutcome::not_evaluable(
            steps,
            "fg_probe",
            "no container token — the GPUI root cannot be resolved",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return ProbeOutcome::not_evaluable(
                steps,
                "fg_probe",
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return ProbeOutcome::not_evaluable(
                steps,
                "fg_probe",
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return ProbeOutcome::not_evaluable(steps, "fg_probe", "no observed child HWNDs to probe");
    }

    // Baseline — resolve the shared GPUI root through the first
    // child's ancestry and snapshot its mutable state before any
    // mutation. `osmut::observe` returns `supported:false` only on
    // the non-Windows stub (unreachable — `observation.supported`
    // already gated this path).
    let first = &observation.children[0];
    let baseline = osmut::observe(first.hwnd);
    let Some(root) = baseline.root else {
        steps.push(json!({
            "step": "fg_baseline_state",
            "verdict": "note",
            "snapshot": snapshot_json(&baseline),
        }));
        return ProbeOutcome::not_evaluable(
            steps,
            "fg_probe",
            "GA_ROOT returned null for the child HWND",
        );
    };
    steps.push(json!({
        "step": "fg_baseline_state",
        "verdict": "note",
        "root": root,
        "snapshot": snapshot_json(&baseline),
    }));

    observe_all_children("baseline", observation, token, artifacts, steps, FG_LABELS);

    let (mut executed, mut failure) =
        run_probe_stages(root, observation, token, artifacts, steps, FG_LABELS);

    let (restored, restore) =
        run_restore_stage(&baseline, observation, token, artifacts, steps, FG_LABELS);
    if !restored {
        executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "restore verification failed (topmost_restored={}, \
                 setwindowpos_ops_ok={})",
                restore.topmost_restored,
                restore
                    .ops
                    .iter()
                    .all(|op| !op.api.starts_with("SetWindowPos") || op.applied)
            )
        });
    }

    ProbeOutcome {
        evaluated: true,
        executed,
        restored,
        failure,
    }
}

/// Re-observe every child at one probe stage — one
/// [`record_foreground_observation`] row per child. Returns each
/// child's [`osoccl::OcclusionFacts`] in `observation.children`
/// order so callers can derive further facts without re-probing.
fn observe_all_children(
    stage: &str,
    observation: &ChildWindowObservation,
    token: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    labels: ProbeLabels,
) -> Vec<osoccl::OcclusionFacts> {
    observation
        .children
        .iter()
        .enumerate()
        .map(|(index, child)| {
            record_foreground_observation(stage, index, child.hwnd, token, artifacts, steps, labels)
        })
        .collect()
}

/// One mutation apply step row — `pass` when the API applied,
/// `fail` for a refused `SetWindowPos` (strict stage), `note` for a
/// refused `SetForegroundWindow` (foreground-lock refusal is
/// spec-expected data, never a failure).
fn record_apply_row(
    steps: &mut Vec<Value>,
    step: &str,
    outcome: &osmut::MutationOutcome,
    strict: bool,
) {
    let verdict = if outcome.applied {
        "pass"
    } else if strict {
        "fail"
    } else {
        "note"
    };
    let mut row = json!({
        "step": step,
        "verdict": verdict,
        "mutation": mutation_json(outcome),
    });
    if !strict {
        row["note"] = json!(
            "SetForegroundWindow may be refused by the foreground lock — \
             a refusal is recorded data (the foreground branch stays \
             unresolved), never disguised as success"
        );
    }
    steps.push(row);
}

/// Apply the three mutation stages in order — (a) raise to top of
/// the non-topmost band, (b) `SetForegroundWindow`, (c) topmost
/// band — recording each apply row and re-observing every child.
/// Returns `(executed, first_failure)`: `executed` clears when a
/// `SetWindowPos` stage is refused (anomalous for our own window);
/// a refused `SetForegroundWindow` is recorded data and does not
/// clear it.
fn run_probe_stages(
    root: u64,
    observation: &ChildWindowObservation,
    token: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    labels: ProbeLabels,
) -> (bool, Option<String>) {
    let mut executed = true;
    let mut failure: Option<String> = None;

    // (a) raise — strict `SetWindowPos` (refusal on our own window
    // is anomalous → `fail` step + probe failure).
    let raise = osmut::raise_to_top(root);
    record_apply_row(steps, &format!("{}_apply_raise", labels.step), &raise, true);
    if !raise.applied {
        executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "raise_to_top refused ({})",
                win32_refusal_reason(raise.win32_error)
            )
        });
    }
    observe_all_children("raise", observation, token, artifacts, steps, labels);

    // (b) foreground — non-strict (foreground-lock refusal is data).
    let foreground = osmut::set_foreground(root);
    record_apply_row(
        steps,
        &format!("{}_apply_foreground", labels.step),
        &foreground,
        false,
    );
    observe_all_children("foreground", observation, token, artifacts, steps, labels);

    // (c) topmost — strict `SetWindowPos`.
    let topmost = osmut::set_topmost(root);
    record_apply_row(
        steps,
        &format!("{}_apply_topmost", labels.step),
        &topmost,
        true,
    );
    if !topmost.applied {
        executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "set_topmost refused ({})",
                win32_refusal_reason(topmost.win32_error)
            )
        });
    }
    observe_all_children("topmost", observation, token, artifacts, steps, labels);

    (executed, failure)
}

/// The shared restore stage — `osmut::restore` against the baseline
/// snapshot, the verified-restore step row, and a post-restore
/// per-child observation. Always attempted regardless of stage
/// outcomes. Returns `(restored, outcome)` — `restored` is the
/// verdict input (`topmost_restored` plus every `SetWindowPos`
/// restore op applying); the `SetForegroundWindow` hand-back stays
/// note-level inside the recorded ops (foreign foreground is not
/// forcibly restorable).
fn run_restore_stage(
    baseline: &osmut::RootSnapshot,
    observation: &ChildWindowObservation,
    token: u64,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
    labels: ProbeLabels,
) -> (bool, osmut::RestoreOutcome) {
    let restore = osmut::restore(baseline);
    let restore_ops_ok = restore
        .ops
        .iter()
        .all(|op| !op.api.starts_with("SetWindowPos") || op.applied);
    let restored = restore.topmost_restored && restore_ops_ok;
    steps.push(json!({
        "step": format!("{}_restore", labels.step),
        "verdict": if restored { "pass" } else { "fail" },
        "restore": restore_json(&restore),
        "note": "topmost flag restoration is verified; z-order and \
                 foreground are best-effort — zorder_before/after and \
                 foreground_before/final record what could and could \
                 not be restored, never claimed",
    }));
    observe_all_children("restore", observation, token, artifacts, steps, labels);
    (restored, restore)
}

/// `observed` extras for a mutation probe — same child/container
/// fields as [`child_extras`] plus the probe summary under `key`
/// (`foreground_probe`/`uncovered_probe`). The full per-stage data
/// lives in `steps`; this carries only the verdict-relevant
/// aggregate.
fn mutation_probe_extras(
    container: Option<u64>,
    observation: &ChildWindowObservation,
    events: &[String],
    probe: &ProbeOutcome,
    key: &'static str,
) -> Map<String, Value> {
    let mut extras = child_extras(container, observation, events);
    extras.insert(
        key.to_string(),
        json!({
            "evaluated": probe.evaluated,
            "executed": probe.executed,
            "restored": probe.restored,
            "failure": probe.failure,
        }),
    );
    extras
}

/// Post-open foreground-probe observation + close convergence —
/// the `real-dcomp-foreground` counterpart of
/// [`observe_editor_pixel_lifecycle`]. Same attach contract checks,
/// then — while still attached — the z-order/foreground mutation
/// probe ([`foreground_probe_children`]), then the shared close →
/// detach → convergence tail ([`conclude_editor_session`]).
fn observe_editor_foreground_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ForegroundVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    // Phase 1b — the foreground/z-order mutation probe while still
    // attached (the Issue #532 bisect). Off-Windows there is no
    // window-state mutation either — recorded as unsupported.
    let probe = if observation.supported {
        foreground_probe_children(&observation, container, artifacts, steps)
    } else {
        ProbeOutcome::unsupported(steps, "fg_probe")
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    ForegroundVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(mutation_probe_extras(
            container,
            &observation,
            &rendered,
            &probe,
            "foreground_probe",
        )),
        probe,
    }
}

/// `real-dcomp-foreground`: the same real attach path as
/// `real-dcomp-pixel`, plus the foreground/z-order mutation probe —
/// does displacing external HWND stacking (and then the topmost
/// band) let the docked child's pixels reach the screen? The case
/// verdict is the *probe's own* honest oracle (executed + restored +
/// lifecycle); whether green appeared is bisect data recorded in the
/// step rows, never a verdict input.
fn editor_foreground_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: foreground_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     window-state observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the foreground probe is not \
                 evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.executed || !verification.probe.restored => {
                fail(format!(
                    "editor lifecycle verified but the foreground probe did \
                     not complete: {}",
                    verification
                        .probe
                        .failure
                        .as_deref()
                        .unwrap_or("probe execution or restore verification failed")
                ))
            }
            Some(_) => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(
                    "foreground/z-order probe executed all mutation \
                     stages; topmost band verified restored (z-order \
                     and foreground restoration are best-effort — \
                     see steps). Bisect data (hit-test answers, screen \
                     green per stage) is recorded in steps"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("dcomp-foreground:probe-executed-restored".to_string());
                outcome
            }
            None => fail("editor opened but no foreground observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-foreground` case: pre-flight requires `NativePluginDock`
/// and `VisualCapture` (same capabilities as `real-dcomp-pixel` — the
/// probe re-uses the screen-pixel oracle per stage), then the body
/// drives the attach chain plus the mutation probe — or reports the
/// honest artifact/session/environment outcome.
fn real_dcomp_foreground_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_foreground_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-present (Issue #532 presentation probe)
// ---------------------------------------------------------------------

/// `PrintWindow` `nflags` variants exercised per target — `0`
/// (whole window), `PW_CLIENTONLY`, `PW_RENDERFULLCONTENT`, and
/// both. The ABI values match `ospix`'s local constants.
const PRESENT_FLAGS: [u32; 4] = [0x0, 0x1, 0x2, 0x3];
/// Cap on cover candidates recorded per child — the inventory
/// itself is already capped at `ospres::INVENTORY_CAP`; this bounds
/// the per-child attribute queries and JSON size.
const COVER_CAP: usize = 16;
/// Cap on fingerprint suspects per child — hit-test HWNDs plus the
/// topmost cover candidates.
const FINGERPRINT_CAP: usize = 8;

/// The aggregated presentation-probe outcome — whether the
/// baseline could be taken and whether every planned observation
/// family ran. The probe *result* (which mechanism the data
/// supports) lives in the step rows as data; this struct carries
/// only the probe's own execution verdict inputs.
#[derive(Debug, Default)]
struct PresentationProbeOutcome {
    /// `false` when the baseline could not be taken (no container,
    /// window not presented, no children) — the case then reports
    /// `NotRun`, never a fabricated verdict.
    evaluated: bool,
    /// Every planned observation family ran its platform call. A
    /// family reporting `supported:false` mid-probe (defensive —
    /// unreachable on Windows) clears this → `Fail`.
    completed: bool,
    /// The planned observation families, for the `observed` summary.
    families: Vec<String>,
    /// First violated probe check (`name: detail`).
    failure: Option<String>,
}

impl PresentationProbeOutcome {
    /// Probe could not be evaluated — records a `not_run` row and
    /// returns the honest outcome with the reason carried through.
    fn not_evaluable(steps: &mut Vec<Value>, reason: &str) -> Self {
        steps.push(json!({
            "step": "pres_probe",
            "verdict": "not_run",
            "reason": reason,
        }));
        Self {
            failure: Some(reason.to_string()),
            ..Self::default()
        }
    }

    /// Off-Windows / unsupported platform — records an
    /// `unsupported` row; unreachable today (`NativePluginDock` is
    /// Windows-only) but kept honest.
    fn unsupported(steps: &mut Vec<Value>) -> Self {
        steps.push(json!({
            "step": "pres_probe",
            "verdict": "unsupported",
            "detail": "OS presentation observation is Windows-only",
        }));
        Self::default()
    }
}

/// Verification for `real-dcomp-present` — same lifecycle contract
/// as [`ForegroundVerification`] plus the probe outcome. The case
/// verdict reads `lifecycle_ok` + `probe.{evaluated,completed}`
/// only; cover/fingerprint/capture observations are bisect *data*,
/// never verdict inputs.
struct PresentationVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence) — the same checks as
    /// `real-editor-attach`.
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome.
    probe: PresentationProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe summary (an `Object`, like `ForegroundVerification`).
    extras: Value,
}

/// Plain-JSON form of one [`ospres::TopLevelWindow`] — `own_process`
/// is derived from `pid == own_pid` so own-process (GPUI/plugin)
/// covers never masquerade as foreign ones.
fn top_level_window_json(window: &ospres::TopLevelWindow, own_pid: u32) -> Value {
    json!({
        "hwnd": window.hwnd,
        "z_index": window.z_index,
        "class_name": window.class_name,
        "title": window.title,
        "rect": occlusion_rect_json(window.rect),
        "visible": window.visible,
        "alive": window.alive,
        "disabled": window.disabled,
        "exstyle": window.exstyle.as_ref().map(|e| json!({
            "value": e.value,
            "noredirectionbitmap": e.noredirectionbitmap(),
            "topmost": e.topmost(),
            "layered": e.layered(),
            "transparent": e.transparent(),
            "noactivate": e.noactivate(),
            "toolwindow": e.toolwindow(),
            "appwindow": e.appwindow(),
        })),
        "owner": window.owner,
        "pid": window.pid,
        "owner_pid": window.owner_pid,
        "own_process": window.pid == Some(own_pid),
    })
}

/// Plain-JSON form of one [`ospres::PresentationAttributes`] —
/// every field is already a plain value or `None`.
fn attributes_json(attributes: &ospres::PresentationAttributes) -> Value {
    json!({
        "supported": attributes.supported,
        "cloaked": attributes.cloaked,
        "region": attributes.region.as_ref().map(|r| json!({
            "region_type": r.region_type,
            // GetWindowRgn/GetRgnBox coordinates — relative to the
            // window's upper-left corner, NOT screen space.
            "bounds_space": "window",
            "bounds": occlusion_rect_json(r.bounds),
            "error": r.error,
        })),
        "update": attributes.update.as_ref().map(|u| json!({
            "has_update": u.has_update,
            // GetUpdateRect coordinates — client-area space, NOT
            // screen space.
            "rect_space": "client",
            "rect": occlusion_rect_json(u.rect),
            "error": u.error,
        })),
        "layered": attributes.layered.as_ref().map(|l| json!({
            "alpha": l.alpha,
            "color_key": l.color_key,
            "flags": l.flags,
        })),
    })
}

/// `true` when two screen-space rectangles overlap by at least one
/// pixel — the cover-candidate predicate.
fn rects_intersect(a: ospix::ScreenRect, b: ospix::ScreenRect) -> bool {
    rect_intersection(a, b).is_some()
}

/// The overlapping region of two screen-space rectangles — `None`
/// when they do not intersect or the result is degenerate. `i64`
/// intermediates keep the edge arithmetic overflow-free.
fn rect_intersection(a: ospix::ScreenRect, b: ospix::ScreenRect) -> Option<ospix::ScreenRect> {
    let left = a.left.max(b.left);
    let top = a.top.max(b.top);
    let right =
        (i64::from(a.left) + i64::from(a.width)).min(i64::from(b.left) + i64::from(b.width));
    let bottom =
        (i64::from(a.top) + i64::from(a.height)).min(i64::from(b.top) + i64::from(b.height));
    let width = u32::try_from(right - i64::from(left)).ok()?;
    let height = u32::try_from(bottom - i64::from(top)).ok()?;
    (width > 0 && height > 0).then_some(ospix::ScreenRect {
        left,
        top,
        width,
        height,
    })
}

/// Whether `inner` is fully contained in `outer` (screen coords) —
/// `i64` intermediates keep the edge arithmetic overflow-free.
fn rect_contains(outer: ospix::ScreenRect, inner: ospix::ScreenRect) -> bool {
    i64::from(inner.left) >= i64::from(outer.left)
        && i64::from(inner.top) >= i64::from(outer.top)
        && i64::from(inner.left) + i64::from(inner.width)
            <= i64::from(outer.left) + i64::from(outer.width)
        && i64::from(inner.top) + i64::from(inner.height)
            <= i64::from(outer.top) + i64::from(outer.height)
}

/// The identity label a fingerprint suspect carries — chain windows
/// keep their chain role regardless of which list (hit-test or
/// cover inventory) surfaced them; `foreign` labels everything
/// else (`hit_test` for `WindowFromPoint` hits, `cover_candidate`
/// for inventory-only windows).
fn suspect_role(hwnd: u64, facts: &osoccl::OcclusionFacts, foreign: &'static str) -> &'static str {
    if Some(hwnd) == facts.root {
        "root"
    } else if Some(hwnd) == facts.parent {
        "container"
    } else {
        foreign
    }
}

/// Quantized RGB color bin — 5 bits per channel (`>>3`), the
/// fingerprint comparison unit. Solid surfaces survive
/// compositing/capture-format differences inside one bin.
fn color_bin(r: u8, g: u8, b: u8) -> u16 {
    (u16::from(r >> 3) << 10) | (u16::from(g >> 3) << 5) | u16::from(b >> 3)
}

/// The bin of the RGBA8 pixel at `index` (pixel index, not byte).
fn bin_at(rgba: &[u8], index: usize) -> u16 {
    let base = index * 4;
    color_bin(rgba[base], rgba[base + 1], rgba[base + 2])
}

/// `(match_fraction, overlap_pixels)` between the screen capture
/// (covering `screen_rect`) and a suspect raster (covering
/// `raster_rect`): the fraction of overlap pixels whose quantized
/// color bin matches. `None` when either capture's dimensions do
/// not match its declared rect (a misaligned comparison would
/// fabricate a match rate — skipped honestly instead).
fn fingerprint_match(
    screen: &ospix::PixelCapture,
    screen_rect: ospix::ScreenRect,
    raster: &ospix::PixelCapture,
    raster_rect: ospix::ScreenRect,
) -> Option<(f64, u64)> {
    if screen.width != screen_rect.width || screen.height != screen_rect.height {
        return None;
    }
    if raster.width != raster_rect.width || raster.height != raster_rect.height {
        return None;
    }
    let overlap = rect_intersection(screen_rect, raster_rect)?;
    let sw = usize::try_from(screen.width).ok()?;
    let rw = usize::try_from(raster.width).ok()?;
    let mut matched = 0u64;
    let mut total = 0u64;
    let y_end = overlap.top + i32::try_from(overlap.height).ok()?;
    let x_end = overlap.left + i32::try_from(overlap.width).ok()?;
    for y in overlap.top..y_end {
        for x in overlap.left..x_end {
            let si = usize::try_from(y - screen_rect.top).ok()? * sw
                + usize::try_from(x - screen_rect.left).ok()?;
            let ri = usize::try_from(y - raster_rect.top).ok()? * rw
                + usize::try_from(x - raster_rect.left).ok()?;
            total += 1;
            if bin_at(&screen.rgba, si) == bin_at(&raster.rgba, ri) {
                matched += 1;
            }
        }
    }
    // u32 saturation before the exact u32→f64 conversion — same
    // pattern as `green_fraction`; real captures are far below
    // the bound.
    (total > 0).then(|| {
        let m = u32::try_from(matched).unwrap_or(u32::MAX);
        let t = u32::try_from(total).unwrap_or(u32::MAX).max(1);
        (f64::from(m) / f64::from(t), total)
    })
}

/// The top `n` quantized color bins of a capture by pixel count —
/// the human-readable "what is actually on screen" summary.
fn top_colors(rgba: &[u8], n: usize) -> Vec<Value> {
    let mut hist = vec![0u32; 1 << 15];
    for px in rgba.as_chunks::<4>().0 {
        hist[usize::from(color_bin(px[0], px[1], px[2]))] += 1;
    }
    let mut bins: Vec<(u16, u32)> = hist
        .iter()
        .enumerate()
        .filter(|(_, count)| **count > 0)
        .map(|(bin, count)| (u16::try_from(bin).unwrap_or(u16::MAX), *count))
        .collect();
    bins.sort_by_key(|bin| std::cmp::Reverse(bin.1));
    bins.into_iter()
        .take(n)
        .map(|(bin, count)| {
            json!({
                "r": ((bin >> 10) & 0x1f) << 3,
                "g": ((bin >> 5) & 0x1f) << 3,
                "b": (bin & 0x1f) << 3,
                "count": count,
            })
        })
        .collect()
}

/// One `PrintWindow`/`windowdc` capture step row for the
/// presentation probe — `note` level only, green stats + opt-in
/// artifact, never a verdict input. Takes the result by reference
/// so the caller keeps the `flags=0` raster for fingerprinting.
#[expect(
    clippy::too_many_arguments,
    reason = "per-capture identity (index/role/hwnd/path/flags) + result + artifacts"
)]
fn record_present_capture(
    steps: &mut Vec<Value>,
    step: &str,
    child_index: usize,
    role: &str,
    hwnd: u64,
    path: &str,
    flags: Option<u32>,
    result: &Result<ospix::PixelCapture, String>,
    artifacts: Option<&Path>,
    artifact_name: &str,
) {
    match result {
        Ok(capture) => {
            let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
            let fraction = editor_color_fraction(green, total);
            let mut row = json!({
                "step": step,
                "verdict": "note",
                "child_index": child_index,
                "target_role": role,
                "hwnd": hwnd,
                "path": path,
                "flags": flags,
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "green_pixels": green,
                "total_pixels": total,
                "green_fraction": fraction,
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            record_pixel_artifact(
                &mut row,
                artifacts,
                artifact_name,
                capture.width,
                capture.height,
                &capture.rgba,
            );
            steps.push(row);
        }
        Err(error) => steps.push(json!({
            "step": step,
            "verdict": "note",
            "child_index": child_index,
            "target_role": role,
            "hwnd": hwnd,
            "path": path,
            "flags": flags,
            "error": error,
        })),
    }
}

/// A captured `PrintWindow(flags=0)` raster kept for the
/// fingerprint comparison — window-rect basis by construction.
struct FingerprintRaster {
    /// The target's role label (`root`/`container`/`editor_child`/
    /// `hit_test`/`cover_candidate`).
    role: &'static str,
    /// The HWND the raster belongs to.
    hwnd: u64,
    /// The window rect the raster covers (flags=0 → `GetWindowRect`).
    rect: ospix::ScreenRect,
    /// The captured pixels.
    capture: ospix::PixelCapture,
}

/// Per-child probe result — `Completed` ran every observation
/// family, `Failed` hit an unsupported observation mid-probe (the
/// case reports `Fail`), `NotEvaluable` means the child's baseline
/// could not be established — the top-level root HWND is
/// unresolvable, so the chain's root attributes/captures/fingerprint
/// cannot run (the case reports `NotRun`).
enum ChildProbeResult {
    /// Every planned family ran.
    Completed,
    /// A platform observation reported unsupported mid-probe.
    Failed,
    /// The baseline itself could not be taken for this child.
    NotEvaluable,
}

/// Per-child presentation observation while attached — cover
/// inventory intersection, presentation attributes, `PrintWindow`
/// flag variants, screen capture, and fingerprint matching. Every
/// family records `note`-level step rows; failures degrade to
/// `error`/`skipped` fields, never fabricated observations.
#[expect(clippy::too_many_lines)]
fn probe_one_child_presentation(
    index: usize,
    child: &ChildWindowFacts,
    container: u64,
    inventory: &ospres::Inventory,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ChildProbeResult {
    let hwnd = child.hwnd;
    let facts = osoccl::probe(hwnd);
    if !facts.supported {
        steps.push(json!({
            "step": "pres_probe",
            "verdict": "fail",
            "child_index": index,
            "error": "osoccl observation unsupported mid-probe",
        }));
        return ChildProbeResult::Failed;
    }
    // The approved baseline requires the top-level root to resolve
    // — without it the chain's root attributes, captures, and
    // fingerprint have no target, so the probe is not evaluable
    // (recorded as `not_run` by the caller, never a partial pass).
    if facts.root.is_none() {
        return ChildProbeResult::NotEvaluable;
    }

    // pres_attributes — the docked chain (child/container/root).
    let mut chain_targets: Vec<(&'static str, u64)> =
        vec![("editor_child", hwnd), ("container", container)];
    if let Some(root) = facts.root {
        chain_targets.push(("root", root));
    }
    let chain: Vec<Value> = chain_targets
        .iter()
        .map(|(role, target)| {
            json!({
                "role": role,
                "hwnd": target,
                "attributes": attributes_json(&ospres::attributes(*target)),
            })
        })
        .collect();
    steps.push(json!({
        "step": "pres_attributes",
        "verdict": "note",
        "child_index": index,
        "hwnd": hwnd,
        "targets": chain,
        "note": "DWMWA_CLOAKED / window region / update region / \
                layered attributes per chain window — each query \
                degrades independently",
    }));

    // pres_cover — top-level windows intersecting the child's
    // screen rect, z-order, with presentation attributes inline.
    let child_rect = facts
        .child_rect
        .or_else(|| ospix::window_screen_rect(hwnd).ok());
    let covers: Vec<Value> = match child_rect {
        Some(rect) => inventory
            .windows
            .iter()
            .filter(|window| {
                window
                    .rect
                    .is_some_and(|candidate| rects_intersect(rect, candidate))
            })
            .take(COVER_CAP)
            .map(|window| {
                let mut entry = top_level_window_json(window, inventory.own_pid);
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert(
                        "covers_child".to_string(),
                        json!(window.rect.is_some_and(|r| rect_contains(r, rect))),
                    );
                    obj.insert(
                        "attributes".to_string(),
                        attributes_json(&ospres::attributes(window.hwnd)),
                    );
                }
                entry
            })
            .collect(),
        None => Vec::new(),
    };
    steps.push(json!({
        "step": "pres_cover",
        "verdict": "note",
        "child_index": index,
        "hwnd": hwnd,
        "child_rect": occlusion_rect_json(child_rect),
        "cover_count": covers.len(),
        "covers": covers,
        "note": "top-level windows intersecting the child rect \
                (z-order, cap {}) — WindowFromPoint skips hidden/\
                disabled/transparent/layered/cloaked windows, so \
                this inventory sees covers the hit-test cannot",
        "cap": COVER_CAP,
    }));

    // pres_capture — PrintWindow flag variants + window DC per
    // chain target. The flags=0 printwindow rasters are kept for
    // the fingerprint comparison (window-rect basis).
    let mut fingerprint_rasters: Vec<FingerprintRaster> = Vec::new();
    for &(role, target) in &chain_targets {
        for flags in PRESENT_FLAGS {
            let result = ospix::capture_print_window_flags(target, flags);
            record_present_capture(
                steps,
                "pres_capture",
                index,
                role,
                target,
                "printwindow",
                Some(flags),
                &result,
                artifacts,
                &format!("real-dcomp-present-{role}-f{flags}-c{index}"),
            );
            if flags == 0x0
                && let Ok(capture) = result
                && let Ok(rect) = ospix::window_screen_rect(target)
            {
                fingerprint_rasters.push(FingerprintRaster {
                    role,
                    hwnd: target,
                    rect,
                    capture,
                });
            }
        }
        let result = ospix::capture_window_dc(target);
        record_present_capture(
            steps,
            "pres_capture",
            index,
            role,
            target,
            "windowdc",
            None,
            &result,
            artifacts,
            &format!("real-dcomp-present-{role}-windowdc-c{index}"),
        );
    }

    // pres_screen — the composited child-rect capture, same oracle
    // as `real-dcomp-pixel`; kept for the fingerprint comparison.
    let screen = child_rect.map_or_else(
        || Err("no child rect".to_string()),
        ospix::capture_screen_rect,
    );
    let screen_capture = match &screen {
        Ok(capture) => {
            let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
            let fraction = editor_color_fraction(green, total);
            let mut row = json!({
                "step": "pres_screen",
                "verdict": "note",
                "child_index": index,
                "hwnd": hwnd,
                "backend": capture.backend,
                "width": capture.width,
                "height": capture.height,
                "green_pixels": green,
                "total_pixels": total,
                "green_fraction": fraction,
                "threshold": EDITOR_COLOR_VISIBLE_FRACTION,
                "capture_sha256": rgba_sha256(&capture.rgba),
            });
            record_pixel_artifact(
                &mut row,
                artifacts,
                &format!("real-dcomp-present-screen-{index}"),
                capture.width,
                capture.height,
                &capture.rgba,
            );
            steps.push(row);
            Some(capture.clone())
        }
        Err(error) => {
            steps.push(json!({
                "step": "pres_screen",
                "verdict": "note",
                "child_index": index,
                "hwnd": hwnd,
                "error": error,
            }));
            None
        }
    };

    // pres_fingerprint — screen capture vs chain rasters and
    // suspect rasters, quantized-bin match fraction over the
    // overlap region.
    record_fingerprint(
        index,
        hwnd,
        child_rect,
        &facts,
        &fingerprint_rasters,
        screen_capture.as_ref(),
        inventory,
        steps,
    );

    ChildProbeResult::Completed
}

/// The `pres_fingerprint` step — compares the screen capture of
/// the child rect against (a) the chain targets' `PrintWindow(0)`
/// rasters and (b) suspect rasters (hit-test HWNDs + top cover
/// candidates). `match_fraction` is the quantized-bin agreement
/// over the screen-rect ∩ raster-rect overlap; `None`/skipped
/// reasons are recorded, never fabricated.
#[expect(clippy::too_many_lines)]
#[expect(
    clippy::too_many_arguments,
    reason = "per-child inputs (index/hwnd/rect/facts/rasters/screen/inventory) + steps"
)]
fn record_fingerprint(
    index: usize,
    hwnd: u64,
    child_rect: Option<ospix::ScreenRect>,
    facts: &osoccl::OcclusionFacts,
    chain_rasters: &[FingerprintRaster],
    screen: Option<&ospix::PixelCapture>,
    inventory: &ospres::Inventory,
    steps: &mut Vec<Value>,
) {
    let (Some(screen_rect), Some(screen_capture)) = (child_rect, screen) else {
        steps.push(json!({
            "step": "pres_fingerprint",
            "verdict": "note",
            "child_index": index,
            "hwnd": hwnd,
            "skipped": "no screen capture or child rect — fingerprint not evaluable",
        }));
        return;
    };

    // Chain matches — root/container/editor_child flags=0 rasters.
    let chain_matches: Vec<Value> = chain_rasters
        .iter()
        .map(|raster| {
            match fingerprint_match(screen_capture, screen_rect, &raster.capture, raster.rect) {
                Some((fraction, pixels)) => json!({
                    "target": raster.role,
                    "hwnd": raster.hwnd,
                    "match_fraction": fraction,
                    "overlap_pixels": pixels,
                }),
                None => json!({
                    "target": raster.role,
                    "hwnd": raster.hwnd,
                    "skipped": "size_mismatch_or_no_overlap",
                }),
            }
        })
        .collect();

    // Suspects — hit-test HWNDs (any level, dedup) plus the top
    // cover candidates, capped at FINGERPRINT_CAP. A suspect that
    // IS a chain window keeps its chain role (`suspect_role`) —
    // the same HWND never carries two different labels.
    let mut suspects: Vec<(u64, &'static str)> = Vec::new();
    let mut seen: Vec<u64> = vec![hwnd];
    for hit in &facts.hits {
        if let Some(window) = &hit.window
            && !seen.contains(&window.hwnd)
        {
            seen.push(window.hwnd);
            suspects.push((window.hwnd, suspect_role(window.hwnd, facts, "hit_test")));
        }
    }
    let cover_candidates: Vec<u64> = inventory
        .windows
        .iter()
        .filter(|window| {
            window.alive
                && window.visible
                && window
                    .rect
                    .is_some_and(|rect| rects_intersect(screen_rect, rect))
                && !seen.contains(&window.hwnd)
        })
        .take(FINGERPRINT_CAP.saturating_sub(suspects.len()))
        .map(|window| window.hwnd)
        .collect();
    for candidate in cover_candidates {
        seen.push(candidate);
        suspects.push((candidate, suspect_role(candidate, facts, "cover_candidate")));
    }

    let suspect_matches: Vec<Value> = suspects
        .iter()
        .map(|(suspect, role)| {
            let rect = match ospix::window_screen_rect(*suspect) {
                Ok(rect) => rect,
                Err(error) => {
                    return json!({
                        "hwnd": suspect,
                        "role": role,
                        "error": error,
                    });
                }
            };
            // `PrintWindow` sends `WM_PRINT` via `SendMessage` — it
            // blocks until the target thread pumps messages, so a
            // hung foreign window would stall the lane forever.
            // `IsHungAppWindow` narrows (not eliminates) that risk;
            // the skip is recorded as data, not hidden.
            if ospix::window_hung(*suspect) {
                return json!({
                    "hwnd": suspect,
                    "role": role,
                    "skipped": "hung_app_window",
                });
            }
            match ospix::capture_print_window_flags(*suspect, 0x0) {
                Ok(raster) => {
                    let mut entry =
                        match fingerprint_match(screen_capture, screen_rect, &raster, rect) {
                            Some((fraction, pixels)) => json!({
                                "match_fraction": fraction,
                                "overlap_pixels": pixels,
                            }),
                            None => json!({ "skipped": "size_mismatch_or_no_overlap" }),
                        };
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("hwnd".to_string(), json!(suspect));
                        obj.insert("role".to_string(), json!(role));
                        obj.insert("raster_backend".to_string(), json!(raster.backend));
                        obj.insert("raster_width".to_string(), json!(raster.width));
                        obj.insert("raster_height".to_string(), json!(raster.height));
                    }
                    entry
                }
                Err(error) => json!({
                    "hwnd": suspect,
                    "role": role,
                    "error": error,
                }),
            }
        })
        .collect();

    steps.push(json!({
        "step": "pres_fingerprint",
        "verdict": "note",
        "child_index": index,
        "hwnd": hwnd,
        "screen": {
            "width": screen_capture.width,
            "height": screen_capture.height,
            "top_colors": top_colors(&screen_capture.rgba, 3),
        },
        "chain_matches": chain_matches,
        "suspect_matches": suspect_matches,
        "note": "quantized-bin (5bit/channel) match fraction over \
                the screen∩raster overlap — which surface the screen \
                actually shows; data only, never a verdict input",
    }));
}

/// The presentation probe itself — runs while the editor is still
/// attached (lease live, child HWNDs present). One global
/// `ospres::inventory` snapshot, then per child: `osoccl::probe`
/// chain facts → presentation attributes → cover candidates →
/// `PrintWindow` flag variants + window DC → screen capture →
/// fingerprint. No mutation — every observation is read-only.
fn presentation_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> PresentationProbeOutcome {
    let Some(token) = container else {
        return PresentationProbeOutcome::not_evaluable(
            steps,
            "no container token — the presentation probe cannot locate children",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return PresentationProbeOutcome::not_evaluable(
                steps,
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return PresentationProbeOutcome::not_evaluable(
                steps,
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return PresentationProbeOutcome::not_evaluable(steps, "no observed child HWNDs to probe");
    }

    // Inventory once — the global top-level snapshot every child's
    // cover analysis shares.
    let inventory = ospres::inventory();
    let inventory_ran = inventory.supported;
    steps.push(json!({
        "step": "pres_inventory",
        "verdict": if inventory_ran { "note" } else { "fail" },
        "supported": inventory.supported,
        "own_pid": inventory.own_pid,
        "total": inventory.total,
        "truncated": inventory.truncated,
        "windows": inventory
            .windows
            .iter()
            .map(|window| top_level_window_json(window, inventory.own_pid))
            .collect::<Vec<_>>(),
        "own_windows": inventory
            .own_windows
            .iter()
            .map(|window| top_level_window_json(window, inventory.own_pid))
            .collect::<Vec<_>>(),
        "note": "EnumWindows top-level inventory in z-order — sees \
                covers WindowFromPoint skips (hidden/disabled/\
                transparent/layered/cloaked); same-desktop top-level \
                only, recorded limitation",
    }));

    let mut families = vec!["inventory".to_string()];
    let mut completed = inventory_ran;
    let mut failure =
        (!inventory_ran).then(|| "top-level window inventory unsupported mid-probe".to_string());

    for (index, child) in observation.children.iter().enumerate() {
        match probe_one_child_presentation(index, child, token, &inventory, artifacts, steps) {
            ChildProbeResult::Completed => {}
            ChildProbeResult::Failed => {
                completed = false;
                failure.get_or_insert_with(|| {
                    format!("child[{index}] osoccl observation unsupported mid-probe")
                });
            }
            ChildProbeResult::NotEvaluable => {
                return PresentationProbeOutcome::not_evaluable(
                    steps,
                    &format!(
                        "child[{index}] top-level root HWND unresolvable — \
                         baseline not evaluable"
                    ),
                );
            }
        }
    }
    families.extend([
        "attributes".to_string(),
        "cover".to_string(),
        "capture_variants".to_string(),
        "screen".to_string(),
        "fingerprint".to_string(),
    ]);

    PresentationProbeOutcome {
        evaluated: true,
        completed,
        families,
        failure,
    }
}

/// `observed` extras for the presentation case — same
/// child/container fields as [`child_extras`] plus the probe
/// summary. The full per-family data lives in `steps`; this
/// carries only the verdict-relevant aggregate.
fn presentation_extras(
    container: Option<u64>,
    observation: &ChildWindowObservation,
    events: &[String],
    probe: &PresentationProbeOutcome,
) -> Map<String, Value> {
    let mut extras = child_extras(container, observation, events);
    extras.insert(
        "presentation_probe".to_string(),
        json!({
            "evaluated": probe.evaluated,
            "completed": probe.completed,
            "families": probe.families,
            "failure": probe.failure,
        }),
    );
    extras
}

/// Post-open presentation-probe observation + close convergence —
/// the `real-dcomp-present` counterpart of
/// [`observe_editor_foreground_probe`]. Same attach contract
/// checks, then — while still attached — the read-only
/// presentation probe ([`presentation_probe_children`]), then the
/// shared close → detach → convergence tail
/// ([`conclude_editor_session`]).
fn observe_editor_presentation_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> PresentationVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    // Phase 1b — the presentation probe while still attached (the
    // Issue #532 mechanism discrimination). Off-Windows there is
    // no presentation observation either — recorded as unsupported.
    let probe = if observation.supported {
        presentation_probe_children(&observation, container, artifacts, steps)
    } else {
        PresentationProbeOutcome::unsupported(steps)
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    PresentationVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(presentation_extras(
            container,
            &observation,
            &rendered,
            &probe,
        )),
        probe,
    }
}

/// `real-dcomp-present`: the same real attach path as
/// `real-dcomp-foreground`, plus the read-only presentation probe —
/// does the cover inventory / presentation attributes / capture
/// variants / fingerprint data discriminate the remaining
/// hit-test-transparent / child-presentation / capture-blind-spot
/// candidates? The case verdict is the *probe's own* honest oracle
/// (executed + lifecycle); the observations are bisect data
/// recorded in the step rows, never a verdict input.
fn editor_present_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: present_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     presentation observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the presentation probe is not \
                 evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.completed => fail(format!(
                "editor lifecycle verified but the presentation probe did \
                 not complete: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("an observation family failed mid-probe")
            )),
            Some(_) => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(
                    "presentation probe executed all observation families \
                     (cover inventory, presentation attributes, capture \
                     variants, screen, fingerprint). Bisect data (cover \
                     candidates, attribute states, per-variant green, \
                     match fractions) is recorded in steps"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("dcomp-present:probe-executed".to_string());
                outcome
            }
            None => fail("editor opened but no presentation observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-present` case: pre-flight requires `NativePluginDock`
/// and `VisualCapture` (same capabilities as `real-dcomp-pixel` —
/// the probe re-uses the screen-pixel oracle plus OS-level
/// presentation reads), then the body drives the attach chain plus
/// the read-only presentation probe — or reports the honest
/// artifact/session/environment outcome.
fn real_dcomp_present_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_present_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-uncovered (Issue #532 uncovered-baseline bisect)
// ---------------------------------------------------------------------

/// Cumulative settle targets after the topmost mutation — the
/// `real-dcomp-uncovered` case sleeps `target - prev` on each round
/// so the recorded `settle_ms` is the elapsed budget since the
/// mutation, not a per-round delay. `std::thread::sleep` is honest
/// here: the case body runs on the caller thread while GPUI's app
/// thread keeps pumping, so the child repaint and DWM recomposition
/// proceed during the wait (see the slice design D2). The curve
/// `{0 (immediate topmost), 200, 500, 1200}`ms discriminates a
/// pre-paint frame from a persistent non-presentation.
const UNCOVERED_SETTLE_MS: [u64; 3] = [200, 500, 1200];

/// `true` when every `WindowFromPoint` hit of `facts` resolves to a
/// window of the docked chain (`editor_child`/`container`/`root`)
/// — i.e. no foreign HWND covers the child rect. Empty hit sets and
/// `NULL` hits count as *not* uncovered (conservative: a point we
/// cannot attribute to our own chain is not evidence of an
/// uncovered state).
fn hits_uncovered(facts: &osoccl::OcclusionFacts, child: u64, container: u64) -> bool {
    !facts.hits.is_empty()
        && facts.hits.iter().all(|hit| {
            hit.window.as_ref().is_some_and(|row| {
                occlusion_role(row.hwnd, child, container, facts.root) != "other"
            })
        })
}

/// Verification for `real-dcomp-uncovered` — same lifecycle
/// contract as [`ForegroundVerification`] plus the probe outcome.
/// The case verdict reads `lifecycle_ok` + `probe.{evaluated,
/// executed,restored}` only; green/hit-test/uncovered/update
/// observations are bisect *data*, never verdict inputs.
struct UncoveredVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence).
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome.
    probe: ProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe summary.
    extras: Value,
}

/// `real-dcomp-uncovered`'s post-open observation bound to its
/// artifact directory — see [`pixel_observe`].
fn uncovered_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> UncoveredVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_uncovered_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// The uncovered-baseline bisect probe — runs while the editor is
/// still attached. Sequence: own-process inventory (`uc_inventory`)
/// → baseline snapshot/state → covered baseline observation → the
/// shared env-prep mutation stages (raise → foreground → topmost,
/// `uc_*` labels) → the `uc_uncovered` role check → the settle
/// curve (`uc_observe_settled_*ms` + `uc_settle` rows carrying
/// `settle_ms`/`settle_kind`/`uncovered`/`update_pending`) →
/// post-settle capture variants (`uc_capture`) → the shared
/// verified restore. Every observation is `note`-level data; the
/// verdict inputs are mutation application + restore + lifecycle.
#[expect(clippy::too_many_lines)]
fn uncovered_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ProbeOutcome {
    let Some(token) = container else {
        return ProbeOutcome::not_evaluable(
            steps,
            "uc_probe",
            "no container token — the GPUI root cannot be resolved",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return ProbeOutcome::not_evaluable(
                steps,
                "uc_probe",
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return ProbeOutcome::not_evaluable(
                steps,
                "uc_probe",
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return ProbeOutcome::not_evaluable(steps, "uc_probe", "no observed child HWNDs to probe");
    }

    // Inventory — the own-process view is cap-independent, so our
    // own top-level windows' true z_index is directly observable
    // even when the capped prefix truncates them (残課題 c).
    let inventory = ospres::inventory();
    steps.push(json!({
        "step": "uc_inventory",
        "verdict": if inventory.supported { "note" } else { "fail" },
        "supported": inventory.supported,
        "own_pid": inventory.own_pid,
        "total": inventory.total,
        "truncated": inventory.truncated,
        "own_windows": inventory
            .own_windows
            .iter()
            .map(|window| top_level_window_json(window, inventory.own_pid))
            .collect::<Vec<_>>(),
        "note": "own-process top-level windows bypass the inventory \
                 cap — their z_index is the position in the full \
                 EnumWindows enumeration",
    }));

    // Baseline — resolve the shared GPUI root and snapshot mutable
    // state before any mutation (same as the foreground probe).
    let first = &observation.children[0];
    let baseline = osmut::observe(first.hwnd);
    let Some(root) = baseline.root else {
        steps.push(json!({
            "step": "uc_baseline_state",
            "verdict": "note",
            "snapshot": snapshot_json(&baseline),
        }));
        return ProbeOutcome::not_evaluable(
            steps,
            "uc_probe",
            "GA_ROOT returned null for the child HWND",
        );
    };
    steps.push(json!({
        "step": "uc_baseline_state",
        "verdict": "note",
        "root": root,
        "snapshot": snapshot_json(&baseline),
    }));

    observe_all_children("baseline", observation, token, artifacts, steps, UC_LABELS);

    // Env-prep — the same staged mutations the foreground probe
    // applies; under success the child rect is HWND-uncovered at
    // the topmost stage (残課題 b の環境準備).
    let (mut executed, mut failure) =
        run_probe_stages(root, observation, token, artifacts, steps, UC_LABELS);

    // Uncovered check — every hit-test point resolving to a chain
    // role means no foreign HWND covers the child rect. A `false`
    // result is honest data (the uncovered environment could not be
    // established), not a skipped probe.
    let uncovered_rows: Vec<Value> = observation
        .children
        .iter()
        .enumerate()
        .map(|(index, child)| {
            let facts = osoccl::probe(child.hwnd);
            json!({
                "child_index": index,
                "hwnd": child.hwnd,
                "uncovered": hits_uncovered(&facts, child.hwnd, token),
                "hit_roles": facts
                    .hits
                    .iter()
                    .map(|hit| hit.window.as_ref().map_or("none", |row| {
                        occlusion_role(row.hwnd, child.hwnd, token, facts.root)
                    }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    steps.push(json!({
        "step": "uc_uncovered",
        "verdict": "note",
        "children": uncovered_rows,
        "note": "uncovered = every WindowFromPoint hit resolves to \
                 the docked chain (editor_child/container/root). \
                 HWND-level only — DComp visuals and flip-model \
                 planes are not HWNDs and stay unobservable here",
    }));

    // Settle curve — cumulative sleeps on the caller thread while
    // GPUI's app thread keeps pumping. Each round re-observes hits
    // + screen green and records the child's pending-update flag
    // (a persisted `has_update` says paint is still queued; a false
    // value with zero green points at the presentation layer).
    let mut prev_ms = 0u64;
    for target_ms in UNCOVERED_SETTLE_MS {
        std::thread::sleep(Duration::from_millis(target_ms - prev_ms));
        prev_ms = target_ms;
        let stage = format!("settled_{target_ms}ms");
        let stage_facts =
            observe_all_children(&stage, observation, token, artifacts, steps, UC_LABELS);
        let per_child: Vec<Value> = observation
            .children
            .iter()
            .zip(stage_facts.iter())
            .map(|(child, facts)| {
                let update = ospres::attributes(child.hwnd).update;
                json!({
                    "hwnd": child.hwnd,
                    "uncovered": hits_uncovered(facts, child.hwnd, token),
                    "update_pending": update.as_ref().map(|u| u.has_update),
                    "update_error": update.as_ref().and_then(|u| u.error.clone()),
                })
            })
            .collect();
        steps.push(json!({
            "step": "uc_settle",
            "verdict": "note",
            "settle_ms": target_ms,
            "settle_kind": "std::thread::sleep",
            "children": per_child,
        }));
    }

    // Post-settle capture variants — `PrintWindow` flag variants +
    // window DC over the chain targets (残課題 d: does
    // `PW_RENDERFULLCONTENT` still return a flat dark raster in the
    // uncovered, settled state, and does the child's window DC hold
    // the green after the pump had frames to paint).
    for (index, child) in observation.children.iter().enumerate() {
        for &(role, target) in &[
            ("editor_child", child.hwnd),
            ("container", token),
            ("root", root),
        ] {
            for flags in PRESENT_FLAGS {
                let result = ospix::capture_print_window_flags(target, flags);
                record_present_capture(
                    steps,
                    "uc_capture",
                    index,
                    role,
                    target,
                    "printwindow",
                    Some(flags),
                    &result,
                    artifacts,
                    &format!("real-dcomp-uncovered-{role}-f{flags}-c{index}"),
                );
            }
            let result = ospix::capture_window_dc(target);
            record_present_capture(
                steps,
                "uc_capture",
                index,
                role,
                target,
                "windowdc",
                None,
                &result,
                artifacts,
                &format!("real-dcomp-uncovered-{role}-windowdc-c{index}"),
            );
        }
    }

    let (restored, restore) =
        run_restore_stage(&baseline, observation, token, artifacts, steps, UC_LABELS);
    if !restored {
        executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "restore verification failed (topmost_restored={}, \
                 setwindowpos_ops_ok={})",
                restore.topmost_restored,
                restore
                    .ops
                    .iter()
                    .all(|op| !op.api.starts_with("SetWindowPos") || op.applied)
            )
        });
    }

    ProbeOutcome {
        evaluated: true,
        executed,
        restored,
        failure,
    }
}

/// Post-open uncovered-baseline observation + close convergence —
/// the `real-dcomp-uncovered` counterpart of
/// [`observe_editor_foreground_probe`]. Same attach contract checks,
/// then — while still attached — the bisect probe
/// ([`uncovered_probe_children`]), then the shared close → detach →
/// convergence tail ([`conclude_editor_session`]).
fn observe_editor_uncovered_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> UncoveredVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    // Phase 1b — the uncovered-baseline probe while still attached.
    let probe = if observation.supported {
        uncovered_probe_children(&observation, container, artifacts, steps)
    } else {
        ProbeOutcome::unsupported(steps, "uc_probe")
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    UncoveredVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(mutation_probe_extras(
            container,
            &observation,
            &rendered,
            &probe,
            "uncovered_probe",
        )),
        probe,
    }
}

/// `real-dcomp-uncovered`: the same real attach path plus the
/// uncovered-baseline bisect — establish the no-foreign-cover state
/// (env-prep mutations + role check), then settle and re-observe to
/// decide whether the residual no-green is a pre-paint frame or
/// compositor-internal occlusion. The case verdict is the *probe's
/// own* honest oracle (executed + restored + lifecycle); the
/// bisect data lives in the step rows, never the verdict.
fn editor_uncovered_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: uncovered_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     window-state observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the uncovered-baseline probe \
                 is not evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.executed || !verification.probe.restored => {
                fail(format!(
                    "editor lifecycle verified but the uncovered-baseline \
                     probe did not complete: {}",
                    verification
                        .probe
                        .failure
                        .as_deref()
                        .unwrap_or("probe execution or restore verification failed")
                ))
            }
            Some(_) => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(
                    "uncovered-baseline probe executed env-prep mutations, \
                     the uncovered role check, the settle re-observation \
                     curve, and post-settle capture variants; topmost band \
                     verified restored. Bisect data (uncovered flag, \
                     per-stage hit-test/screen green, update_pending, \
                     per-variant rasters) is recorded in steps"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("dcomp-uncovered:probe-executed-restored".to_string());
                outcome
            }
            None => fail("editor opened but no uncovered observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-uncovered` case: pre-flight requires `NativePluginDock`
/// and `VisualCapture` (same capabilities as the other dcomp cases —
/// the probe re-uses the screen-pixel oracle per settle stage), then
/// the body drives the attach chain plus the uncovered-baseline
/// probe — or reports the honest artifact/session/environment
/// outcome.
fn real_dcomp_uncovered_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_uncovered_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-bandescape (Issue #532 band-escape probe)
// ---------------------------------------------------------------------

/// Settle between a mutated presentation stage and its re-observation
/// — one bounded `std::thread::sleep` per mutated stage. The repaint
/// stage observes immediately instead: `RDW_UPDATENOW` pumps
/// `WM_PAINT` inline, so no settle is needed there.
const BE_SETTLE_MS: u64 = 500;

/// The band-escape case's labels — `be_*` step names and the PNG
/// artifact prefix.
const BE_LABELS: ProbeLabels = ProbeLabels {
    step: "be",
    artifact: "real-dcomp-bandescape",
};

/// Step-row names for the layered stage's three
/// `osmut::apply_layered` ops, in issue order.
const BE_LAYERED_OPS: [&str; 3] = [
    "be_apply_layered_exstyle",
    "be_apply_layered_frame",
    "be_apply_layered_lwa",
];

/// Step-row names for the reparent stage's four
/// `osmut::reparent_to_desktop` ops, in issue order.
const BE_REPARENT_OPS: [&str; 4] = [
    "be_apply_reparent_exstyle",
    "be_apply_reparent_frame",
    "be_apply_reparent_parent",
    "be_apply_reparent_rect",
];

/// Verification for `real-dcomp-bandescape` — same lifecycle
/// contract as [`ForegroundVerification`] plus the probe outcome.
/// The case verdict reads `lifecycle_ok` + `probe.{evaluated,
/// executed,restored}` only; per-stage green, hit-test answers,
/// and the expected as-child layered refusal are escape-strategy/
/// diagnosis *data*, never verdict inputs (Issue #917 re-scope).
struct BandescapeVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence).
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome.
    probe: ProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe summary.
    extras: Value,
}

/// Plain-JSON form of one [`osmut::ContainerSnapshot`] — parent,
/// exstyle (flattened to its compositor-relevant bits), screen
/// rect, and sibling z-order position.
fn container_snapshot_json(snapshot: &osmut::ContainerSnapshot) -> Value {
    json!({
        "supported": snapshot.supported,
        "container": snapshot.container,
        "alive": snapshot.alive,
        "parent": snapshot.parent,
        "exstyle": snapshot.exstyle.as_ref().map(|e| json!({
            "value": e.value,
            "noredirectionbitmap": e.noredirectionbitmap(),
            "topmost": e.topmost(),
            "layered": e.layered(),
            "transparent": e.transparent(),
            "noactivate": e.noactivate(),
            "toolwindow": e.toolwindow(),
            "appwindow": e.appwindow(),
        })),
        // Class-style bits relevant to `WS_EX_LAYERED` — a class
        // carrying either bit refuses layered windows by contract.
        "class_style": snapshot.class_style.map(|c| json!({
            "value": c,
            "own_dc": c & 0x0020 != 0,
            "class_dc": c & 0x0040 != 0,
        })),
        "rect": snapshot.rect.map(|r| json!({
            "left": r.left,
            "top": r.top,
            "width": r.width,
            "height": r.height,
        })),
        "above_count": snapshot.above_count,
        "above_hwnd": snapshot.above_hwnd,
        "below_hwnd": snapshot.below_hwnd,
        "truncated": snapshot.truncated,
    })
}

/// Plain-JSON form of one [`osmut::ContainerMutationOutcome`].
fn container_mutation_json(outcome: &osmut::ContainerMutationOutcome) -> Value {
    json!({
        "api": outcome.api,
        "applied": outcome.applied,
        "win32_error": outcome.win32_error,
        "after": container_snapshot_json(&outcome.after),
    })
}

/// Plain-JSON form of one [`osmut::ContainerRestoreOutcome`] —
/// every restore op plus the verification fields (parent/exstyle/
/// rect are deterministic checks; sibling z-order is a recorded
/// observed value, never claimed restored).
fn container_restore_json(outcome: &osmut::ContainerRestoreOutcome) -> Value {
    json!({
        "ops": outcome.ops.iter().map(container_mutation_json).collect::<Vec<_>>(),
        "parent_restored": outcome.parent_restored,
        "exstyle_restored": outcome.exstyle_restored,
        "rect_restored": outcome.rect_restored,
        "zorder_before": {
            "above_count": outcome.zorder_before.0,
            "above_hwnd": outcome.zorder_before.1,
        },
        "zorder_after": {
            "above_count": outcome.zorder_after.0,
            "above_hwnd": outcome.zorder_after.1,
        },
        "final_state": container_snapshot_json(&outcome.final_state),
    })
}

/// One container-mutation apply step row — `pass` when the API
/// applied, `fail` when refused. Strict ops only:
/// `RedrawWindow`/`SetWindowPos`/`SetParent` and the post-reparent
/// `*_retry_*` ops on our own live HWND have no legitimate-refusal
/// path, so a refusal is an anomaly, not data. The as-child
/// `*_layered_exstyle`/`*_layered_lwa` ops route through
/// [`record_expected_refusal_row`] instead — their refusal is the
/// confirmed class-C diagnostic answer (Issue #917).
fn record_container_apply_row(
    steps: &mut Vec<Value>,
    step: &str,
    outcome: &osmut::ContainerMutationOutcome,
) {
    steps.push(json!({
        "step": step,
        "verdict": if outcome.applied { "pass" } else { "fail" },
        "mutation": container_mutation_json(outcome),
    }));
}

/// The refusal-reason half of a mutation failure string —
/// `win32 error N` when the API reported an error, or the honest
/// silent-drop description when the call returned success yet the
/// read-back shows the write never held (a `SetLastError(0)`-clean
/// refusal is itself a mechanism datum, never "unknown").
fn win32_refusal_reason(win32_error: Option<u32>) -> String {
    win32_error.map_or_else(
        || "no win32 error — silently dropped write".to_string(),
        |e| format!("win32 error {e}"),
    )
}

/// Fold one strict container op's `applied` into the probe's
/// `executed`/`first_failure` accumulators — the container
/// counterpart of the `run_probe_stages` strict checks. Expected
/// refusals never reach this fold (see
/// [`expected_child_layered_refusal`]).
fn fold_container_op(
    executed: &mut bool,
    failure: &mut Option<String>,
    step: &str,
    outcome: &osmut::ContainerMutationOutcome,
) {
    if !outcome.applied {
        *executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "{step} refused ({})",
                win32_refusal_reason(outcome.win32_error)
            )
        });
    }
}

/// Whether a layered-stage op's refusal is the expected class-C
/// outcome — `WS_EX_LAYERED` does not latch on a `WS_CHILD` window
/// (confirmed mechanism, `f0fccbd03243:docs/discovery/issue-532-dcomp-residual.md`),
/// so the exstyle write is silently dropped and the dependent
/// `SetLayeredWindowAttributes` call is refused with
/// `ERROR_INVALID_PARAMETER`. True only for the bandescape/
/// child-inventory `*_layered_exstyle`/`*_layered_lwa` ops issued
/// while the target is still a `WS_CHILD`; the `SWP_FRAMECHANGED`
/// commit, the follow-up repaint, the post-reparent `*_retry_*`
/// ops, and rasterfix's `rf_apply_layered_*` arms (issued on the
/// top-level target as a real fix hypothesis) have no
/// confirmed-refusal path and stay strict verdict inputs.
fn expected_child_layered_refusal(step_name: &str) -> bool {
    (step_name.starts_with("be_") || step_name.starts_with("ci_"))
        && step_name.contains("_layered_")
        && (step_name.ends_with("_exstyle") || step_name.ends_with("_lwa"))
}

/// One expected-refusal apply step row — `note` regardless of
/// outcome. Refusal here is the confirmed class-C diagnostic
/// answer (Issue #917 re-scope), never a verdict input; a
/// successful latch would contradict the recorded mechanism
/// (OS-dependent behavior change — new data, not a probe or
/// product defect), so the row flags `applied` outcomes as
/// `contradicts_confirmed_mechanism` rather than judging them.
/// The full mutation outcome (`applied`/`win32_error`/read-back
/// `after`) is preserved verbatim — no refusal is erased.
fn record_expected_refusal_row(
    steps: &mut Vec<Value>,
    step: &str,
    outcome: &osmut::ContainerMutationOutcome,
) {
    steps.push(json!({
        "step": step,
        "verdict": "note",
        "expected_outcome": "refused — WS_EX_LAYERED does not latch \
                             on a WS_CHILD window (class C confirmed \
                             mechanism; #532)",
        "contradicts_confirmed_mechanism": outcome.applied,
        "mutation": container_mutation_json(outcome),
    }));
}

/// The bounded settle after a mutated presentation stage — one
/// `std::thread::sleep` on the caller thread (GPUI's app thread
/// keeps pumping, same as the uncovered case's settle), recorded
/// honestly as `be_settle` rows.
fn be_settle(stage: &str, steps: &mut Vec<Value>) {
    std::thread::sleep(Duration::from_millis(BE_SETTLE_MS));
    steps.push(json!({
        "step": "be_settle",
        "verdict": "note",
        "stage": stage,
        "settle_ms": BE_SETTLE_MS,
        "settle_kind": "std::thread::sleep",
    }));
}

/// The band-escape probe — runs while the editor is still attached.
/// Sequence: container baseline snapshot (parent/exstyle/rect/
/// z-order — the restore inputs) → covered baseline observation →
/// forced repaint (`RDW_UPDATENOW`, the `update_pending` confound
/// drain) → layered-surface stage (`WS_EX_LAYERED` + `LWA_ALPHA` +
/// repaint → settle → observe) → desktop-reparent stage (baseline
/// exstyle → `SetParent(GetDesktopWindow())` + baseline rect at
/// `HWND_TOP` → settle → observe) → verified container restore.
/// Every observation is `note`-level data; the verdict inputs are
/// required-op application + restore + lifecycle. The as-child
/// `WS_EX_LAYERED`/`LWA_ALPHA` refusal on the `WS_CHILD` container
/// is the confirmed class-C diagnostic answer (Issue #917) —
/// recorded as expected-refusal data, never a verdict input.
#[expect(clippy::too_many_lines)]
fn bandescape_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ProbeOutcome {
    let Some(token) = container else {
        return ProbeOutcome::not_evaluable(
            steps,
            "be_probe",
            "no container token — the container cannot be resolved",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return ProbeOutcome::not_evaluable(
                steps,
                "be_probe",
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return ProbeOutcome::not_evaluable(
                steps,
                "be_probe",
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return ProbeOutcome::not_evaluable(steps, "be_probe", "no observed child HWNDs to probe");
    }

    // Baseline — the container's parent/exstyle/rect/sibling z-order
    // are the restore inputs; the root snapshot is context only (the
    // probe mutates the container, not the root).
    let container_baseline = osmut::observe_container(token);
    let first = &observation.children[0];
    let root_snapshot = osmut::observe(first.hwnd);
    steps.push(json!({
        "step": "be_baseline_state",
        "verdict": "note",
        "container": container_snapshot_json(&container_baseline),
        "root": root_snapshot.root,
        "root_snapshot": snapshot_json(&root_snapshot),
    }));
    if !container_baseline.supported || !container_baseline.alive {
        return ProbeOutcome::not_evaluable(steps, "be_probe", "container HWND is not alive");
    }
    if container_baseline.parent.is_none()
        || container_baseline.exstyle.is_none()
        || container_baseline.rect.is_none()
    {
        return ProbeOutcome::not_evaluable(
            steps,
            "be_probe",
            "container baseline parent/exstyle/rect could not be read",
        );
    }

    observe_all_children("baseline", observation, token, artifacts, steps, BE_LABELS);

    let mut executed = true;
    let mut failure: Option<String> = None;

    // Stage 1 — forced repaint. `RDW_UPDATENOW` drains the update
    // region inline, so the post-repaint `update_pending` read must
    // show the confound cleared before any escape is attempted.
    let repaint = osmut::repaint_container(token);
    record_container_apply_row(steps, "be_apply_repaint", &repaint);
    fold_container_op(&mut executed, &mut failure, "be_apply_repaint", &repaint);
    let pending = |hwnd: u64| {
        let update = ospres::attributes(hwnd).update;
        json!({
            "hwnd": hwnd,
            "update_pending": update.as_ref().map(|u| u.has_update),
            "update_error": update.as_ref().and_then(|u| u.error.clone()),
        })
    };
    steps.push(json!({
        "step": "be_update_pending",
        "verdict": "note",
        "container": pending(token),
        "children": observation
            .children
            .iter()
            .map(|child| pending(child.hwnd))
            .collect::<Vec<_>>(),
        "note": "RDW_UPDATENOW should have drained each window's \
                 update region — a persisted true means paint is \
                 still queued and any observed no-green may be a \
                 pre-paint frame",
    }));
    observe_all_children("repaint", observation, token, artifacts, steps, BE_LABELS);

    // Stage 2 — layered surface attempt: `WS_EX_LAYERED` +
    // `SWP_FRAMECHANGED` + `LWA_ALPHA(255)` tests whether a layered
    // presentation surface can re-route the container. On the
    // `WS_CHILD` container the exstyle write is silently dropped
    // and `SetLayeredWindowAttributes` is refused — the confirmed
    // class-C answer, recorded through
    // [`record_expected_refusal_row`] as expected diagnostic data;
    // the frame commit and follow-up repaint stay strict. The
    // bounded settle gives the presentation path a frame before
    // the hit-test/green re-observation.
    let layered_ops = osmut::apply_layered(token);
    for (step_name, op) in BE_LAYERED_OPS.iter().zip(layered_ops.iter()) {
        if expected_child_layered_refusal(step_name) {
            record_expected_refusal_row(steps, step_name, op);
        } else {
            record_container_apply_row(steps, step_name, op);
            fold_container_op(&mut executed, &mut failure, step_name, op);
        }
    }
    let repaint = osmut::repaint_container(token);
    record_container_apply_row(steps, "be_apply_layered_repaint", &repaint);
    fold_container_op(
        &mut executed,
        &mut failure,
        "be_apply_layered_repaint",
        &repaint,
    );
    be_settle("layered", steps);
    observe_all_children("layered", observation, token, artifacts, steps, BE_LABELS);

    // Stage 3 — desktop reparent: baseline exstyle first so the
    // escape runs on the pristine style, then
    // `SetParent(GetDesktopWindow())` + the baseline screen rect at
    // `HWND_TOP` makes the container a top-level window whose
    // composition no longer rides the GPUI root's presentation
    // plane. The child keeps its position inside the container, so
    // the same screen rect stays a valid hit-test/capture target.
    let baseline_exstyle = container_baseline
        .exstyle
        .as_ref()
        .expect("baseline exstyle guarded by the not_evaluable check above")
        .value;
    let baseline_rect = container_baseline
        .rect
        .expect("baseline rect guarded by the not_evaluable check above");
    let reparent_ops = osmut::reparent_to_desktop(token, baseline_exstyle, baseline_rect);
    for (step_name, op) in BE_REPARENT_OPS.iter().zip(reparent_ops.iter()) {
        record_container_apply_row(steps, step_name, op);
        fold_container_op(&mut executed, &mut failure, step_name, op);
    }
    be_settle("reparent", steps);
    observe_all_children("reparent", observation, token, artifacts, steps, BE_LABELS);

    // Stage 4 — verified restore: baseline parent + exstyle + rect
    // are checked deterministically; the sibling z-order reposition
    // is recorded best-effort only.
    let restore = osmut::restore_container(&container_baseline);
    let restore_ops_ok = restore.ops.iter().all(|op| op.applied);
    let restored = restore.parent_restored
        && restore.exstyle_restored
        && restore.rect_restored
        && restore_ops_ok;
    steps.push(json!({
        "step": "be_restore",
        "verdict": if restored { "pass" } else { "fail" },
        "restore": container_restore_json(&restore),
        "note": "parent, raw GWL_EXSTYLE, and screen rect are \
                 verified deterministically; the sibling z-order is \
                 best-effort — zorder_before/after record what could \
                 and could not be restored",
    }));
    if !restored {
        executed = false;
        failure.get_or_insert_with(|| {
            format!(
                "container restore verification failed \
                 (parent_restored={}, exstyle_restored={}, \
                 rect_restored={}, ops_ok={})",
                restore.parent_restored,
                restore.exstyle_restored,
                restore.rect_restored,
                restore_ops_ok
            )
        });
    }
    observe_all_children("restore", observation, token, artifacts, steps, BE_LABELS);

    ProbeOutcome {
        evaluated: true,
        executed,
        restored,
        failure,
    }
}

/// Post-open band-escape observation + close convergence — the
/// `real-dcomp-bandescape` counterpart of
/// [`observe_editor_uncovered_probe`]. Same attach contract checks,
/// then — while still attached — the container-presentation escape
/// probe ([`bandescape_probe_children`]), then the shared close →
/// detach → convergence tail ([`conclude_editor_session`]).
fn observe_editor_bandescape_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> BandescapeVerification {
    let mut failure: Option<String> = None;

    // Phase 1 — enumerate the container's children while the editor
    // is still attached (same observation as `real-editor-attach`).
    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    // Phase 1b — the container-presentation escape probe while still
    // attached. Off-Windows there is no window-state mutation either
    // — recorded as unsupported.
    let probe = if observation.supported {
        bandescape_probe_children(&observation, container, artifacts, steps)
    } else {
        ProbeOutcome::unsupported(steps, "be_probe")
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    BandescapeVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(mutation_probe_extras(
            container,
            &observation,
            &rendered,
            &probe,
            "bandescape_probe",
        )),
        probe,
    }
}

/// `real-dcomp-bandescape`'s post-open observation bound to its
/// artifact directory — see [`pixel_observe`].
fn bandescape_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> BandescapeVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_bandescape_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// `real-dcomp-bandescape`: the same real attach path plus the
/// band-escape probe — does changing the *container's* presentation
/// relationship (layered surface, then a desktop-reparented
/// top-level window) let the docked child's pixels escape the
/// GPUI presentation band? The case verdict is the *probe's own*
/// honest oracle (required ops applied + restored + lifecycle);
/// whether green appeared is escape-strategy data, and the
/// as-child layered refusal is the confirmed class-C diagnostic
/// answer (Issue #917) — both recorded in the step rows, never
/// verdict inputs.
fn editor_bandescape_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: bandescape_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     window-state observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the band-escape probe \
                 is not evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.executed || !verification.probe.restored => {
                fail(format!(
                    "editor lifecycle verified but the band-escape \
                     probe did not complete: {}",
                    verification
                        .probe
                        .failure
                        .as_deref()
                        .unwrap_or("probe execution or restore verification failed")
                ))
            }
            Some(_) => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(
                    "band-escape probe executed the repaint/layered/reparent \
                     mutation stages; the as-child WS_EX_LAYERED/LWA_ALPHA \
                     refusal on the WS_CHILD container is the confirmed \
                     class-C diagnostic answer, recorded as expected data in \
                     steps (Issue #917); container parent, exstyle, and rect \
                     verified restored (sibling z-order best-effort — see \
                     steps). Escape-strategy data (hit-test answers, screen \
                     green per stage) is recorded in steps"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("dcomp-bandescape:probe-executed-restored".to_string());
                outcome
            }
            None => fail("editor opened but no band-escape observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-bandescape` case: pre-flight requires
/// `NativePluginDock` and `VisualCapture` (same capabilities as the
/// other dcomp cases — the probe re-uses the screen-pixel oracle per
/// stage), then the body drives the attach chain plus the
/// band-escape probe — or reports the honest
/// artifact/session/environment outcome.
fn real_dcomp_bandescape_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_bandescape_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-childinv (Issue #532 child-level inventory +
// capture-plane diagnosis)
// ---------------------------------------------------------------------

/// The child-inventory case's labels — `ci_*` step names and the
/// PNG artifact prefix.
const CI_LABELS: ProbeLabels = ProbeLabels {
    step: "ci",
    artifact: "real-dcomp-childinv",
};

/// Step-row names for the child-level `osmut::apply_layered` ops,
/// in issue order.
const CI_LAYERED_OPS: [&str; 3] = [
    "ci_apply_layered_exstyle",
    "ci_apply_layered_frame",
    "ci_apply_layered_lwa",
];

/// Step-row names for the child reparent stage's four
/// `osmut::reparent_to_desktop` ops, in issue order.
const CI_REPARENT_OPS: [&str; 4] = [
    "ci_apply_reparent_exstyle",
    "ci_apply_reparent_frame",
    "ci_apply_reparent_parent",
    "ci_apply_reparent_rect",
];

/// Step-row names for the post-reparent layered retry's ops.
const CI_LAYERED_RETRY_OPS: [&str; 3] = [
    "ci_apply_retry_exstyle",
    "ci_apply_retry_frame",
    "ci_apply_retry_lwa",
];

/// Verification for `real-dcomp-childinv` — same lifecycle contract
/// as [`BandescapeVerification`]. The case verdict reads
/// `lifecycle_ok` + `probe.{evaluated,executed,restored}` only;
/// every inventoried fact, captured raster, and the expected
/// as-child layered refusal is diagnosis *data*, never a verdict
/// input (Issue #917 re-scope).
struct ChildinvVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence).
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome.
    probe: ProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe summary.
    extras: Value,
}

/// Plain-JSON form of a `Result<u64, String>`/string read — the
/// raw value on success, `{error}` on failure.
fn read_json(read: &Result<u64, String>) -> Value {
    match read {
        Ok(value) => json!({ "value": value }),
        Err(error) => json!({ "error": error }),
    }
}

/// Decoded `GWL_STYLE`/`GWL_EXSTYLE`/`GCL_STYLE` bits for the
/// inventory JSON — raw value plus the compositor-relevant flags.
fn style_bits_json(value: u64) -> Value {
    json!({
        "value": value,
        "popup": value & 0x8000_0000 != 0,
        "child": value & 0x4000_0000 != 0,
        "visible": value & 0x1000_0000 != 0,
        "disabled": value & 0x0800_0000 != 0,
        "clipsiblings": value & 0x0400_0000 != 0,
        "clipchildren": value & 0x0200_0000 != 0,
    })
}

/// Decoded `GWL_EXSTYLE` bits.
fn exstyle_bits_json(value: u64) -> Value {
    json!({
        "value": value,
        "noredirectionbitmap": value & 0x0020_0000 != 0,
        "layered": value & 0x0008_0000 != 0,
        "transparent": value & 0x0000_0020 != 0,
        "noactivate": value & 0x0800_0000 != 0,
        "composited": value & 0x0200_0000 != 0,
        "topmost": value & 0x0000_0008 != 0,
        "appwindow": value & 0x0004_0000 != 0,
        "toolwindow": value & 0x0000_0080 != 0,
    })
}

/// Decoded `GCL_STYLE` bits — the class-DC ownership flags drive
/// the `CS_PARENTDC` diagnosis.
fn class_bits_json(value: u64) -> Value {
    json!({
        "value": value,
        "vredraw": value & 0x0001 != 0,
        "hredraw": value & 0x0002 != 0,
        "dblclks": value & 0x0008 != 0,
        "owndc": value & 0x0020 != 0,
        "classdc": value & 0x0040 != 0,
        "parentdc": value & 0x0080 != 0,
        "noclose": value & 0x0200 != 0,
        "savebits": value & 0x0800 != 0,
        "bytealignclient": value & 0x1000 != 0,
        "bytealignwindow": value & 0x2000 != 0,
        "globalclass": value & 0x4000 != 0,
        "ime": value & 0x1_0000 != 0,
        "dropshadow": value & 0x2_0000 != 0,
    })
}

/// Plain-JSON form of one [`WindowInventory`].
fn window_inventory_json(inv: &WindowInventory) -> Value {
    json!({
        "hwnd": inv.hwnd,
        "supported": inv.supported,
        "alive": inv.alive,
        "style": inv.style.as_ref().map_or_else(
            |e| read_json(&Err::<u64, _>(e.clone())),
            |v| style_bits_json(*v),
        ),
        "exstyle": inv.exstyle.as_ref().map_or_else(
            |e| read_json(&Err::<u64, _>(e.clone())),
            |v| exstyle_bits_json(*v),
        ),
        "class_name": inv.class_name.as_ref().map_or_else(
            |e| json!({ "error": e }),
            |name| json!(name),
        ),
        "class_style": inv.class_style.as_ref().map_or_else(
            |e| read_json(&Err::<u64, _>(e.clone())),
            |v| class_bits_json(*v),
        ),
        "thread_id": inv.thread_id,
        "process_id": inv.process_id,
        "parent": inv.parent,
    })
}

/// The bounded settle after a mutated child-presentation stage —
/// one `std::thread::sleep` on the caller thread, recorded as a
/// `ci_settle` row (the `be_settle` counterpart for this case).
fn ci_settle(stage: &str, steps: &mut Vec<Value>) {
    std::thread::sleep(Duration::from_millis(BE_SETTLE_MS));
    steps.push(json!({
        "step": "ci_settle",
        "verdict": "note",
        "stage": stage,
        "settle_ms": BE_SETTLE_MS,
        "settle_kind": "std::thread::sleep",
    }));
}

/// One `ci_inventory` row — the style/class/ownership facts plus
/// the update-region and DWM-attribute proxies `ospres` reads.
fn record_inventory_row(
    steps: &mut Vec<Value>,
    role: &str,
    hwnd: u64,
    child_index: Option<usize>,
) -> WindowInventory {
    let inv = oschild::inventory(hwnd);
    let attrs = ospres::attributes(hwnd);
    steps.push(json!({
        "step": "ci_inventory",
        "verdict": "note",
        "target_role": role,
        "child_index": child_index,
        "inventory": window_inventory_json(&inv),
        "presentation": {
            "cloaked": attrs.cloaked,
            "update": attrs.update.as_ref().map(|u| json!({
                "has_update": u.has_update,
                "error": u.error,
            })),
        },
    }));
    inv
}

/// The child-level/capture-plane diagnosis probe — runs while the
/// editor is still attached. Sequence:
///
/// 1. `ci_inventory` — `GWL_STYLE`/`GWL_EXSTYLE`/class name/
///    `GCL_STYLE`/owning thread+process/parent for every docked
///    child, the container, and the GPUI root, plus update-region
///    and `DWMWA_CLOAKED` proxies (query-only).
/// 2. `ci_class_diag` — the class-style comparison the band-escape
///    evidence asked for: editor-host class `0x4088` decodes to
///    `CS_GLOBALCLASS|CS_PARENTDC|CS_DBLCLKS`; the fixture class
///    carries `CS_HREDRAW|CS_VREDRAW`. Whether the container's
///    `CS_PARENTDC` DC-inheritance semantics intersect the `DComp`
///    visual's child clipping is recorded as data.
/// 3. `ci_capture` — `PrintWindow` flag variants + window DC +
///    screen capture per child (the same raster-vs-screen split
///    `real-dcomp-present` records).
/// 4. `ci_dcomp_env` — the honest env-arm record:
///    `GPUI_DISABLE_DIRECT_COMPOSITION` presence vs the root's
///    `WS_EX_NOREDIRECTIONBITMAP` — the backend applies that exstyle
///    only when the env var did NOT reach platform init, so a set
///    var with the bit present proves the arm never engaged.
/// 5. `ci_layered` — the residual band-escape experiment at child
///    level: `WS_EX_LAYERED` on the *child* HWND (owned by this
///    caller thread, so a same-thread write must latch) → read-back;
///    when the bit did not latch, `SetParent(GetDesktopWindow())`
///    converts the child to top-level and the layered write is
///    retried — separating a cross-thread child-window mutation
///    failure from the composition issue. Verified restore.
///
/// Verdict inputs are required-op application + restore +
/// lifecycle; every inventoried fact, latched bit, and green
/// fraction is diagnosis data. The as-child `WS_EX_LAYERED`/
/// `LWA_ALPHA` refusal on the `WS_CHILD` editor HWND is the
/// confirmed class-C diagnostic answer (Issue #917) — recorded as
/// expected-refusal data, never a verdict input.
#[expect(clippy::too_many_lines)]
fn childinv_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ProbeOutcome {
    let Some(token) = container else {
        return ProbeOutcome::not_evaluable(
            steps,
            "ci_probe",
            "no container token — the container cannot be resolved",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return ProbeOutcome::not_evaluable(
                steps,
                "ci_probe",
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return ProbeOutcome::not_evaluable(
                steps,
                "ci_probe",
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return ProbeOutcome::not_evaluable(steps, "ci_probe", "no observed child HWNDs to probe");
    }

    // Baseline context — the container's own snapshot and the GPUI
    // root resolution; the inventory itself is query-only.
    let container_snapshot = osmut::observe_container(token);
    let first = &observation.children[0];
    let root_snapshot = osmut::observe(first.hwnd);
    steps.push(json!({
        "step": "ci_baseline_state",
        "verdict": "note",
        "container": container_snapshot_json(&container_snapshot),
        "root_snapshot": snapshot_json(&root_snapshot),
        "caller_thread": observation.caller_thread,
        "container_thread": observation.container_thread,
    }));

    // Stage 1 — inventory: every docked child, then the container
    // and the root it hangs under.
    let mut targets: Vec<(String, Value)> = Vec::new();
    for (index, child) in observation.children.iter().enumerate() {
        let inv = record_inventory_row(steps, "editor_child", child.hwnd, Some(index));
        targets.push(("editor_child".to_string(), window_inventory_json(&inv)));
    }
    let inv = record_inventory_row(steps, "container", token, None);
    targets.push(("container".to_string(), window_inventory_json(&inv)));
    if let Some(root) = root_snapshot.root {
        let inv = record_inventory_row(steps, "root", root, None);
        targets.push(("root".to_string(), window_inventory_json(&inv)));
    }

    // Stage 2 — class-style diagnosis. Facts: which classes carry
    // `CS_PARENTDC`/`CS_OWNDC`/`CS_CLASSDC`; the hypothesis field is
    // labelled interpretation, never measured fact.
    let class_rows: Vec<Value> = targets
        .iter()
        .map(|(role, inv)| {
            json!({
                "role": role,
                "class_name": inv["class_name"],
                "class_style": inv["class_style"],
            })
        })
        .collect();
    let container_parentdc = container_snapshot
        .class_style
        .is_some_and(|c| c & 0x0080 != 0);
    steps.push(json!({
        "step": "ci_class_diag",
        "verdict": "note",
        "targets": class_rows,
        "container_class_parentdc": container_parentdc,
        "hypothesis": "editor-host class 0x4088 = CS_GLOBALCLASS | \
                       CS_PARENTDC | CS_DBLCLKS — CS_PARENTDC gives \
                       the container its parent's DC semantics; \
                       whether that intersects the DComp visual's \
                       child clipping is a hypothesis under test, \
                       not a measured fact. The fixture class \
                       (CS_HREDRAW | CS_VREDRAW) carries no DC \
                       ownership flag",
    }));

    // Stage 3 — capture proxies: `PrintWindow` flag variants +
    // window DC + screen-composited child rect, same split as
    // `real-dcomp-present`'s `pres_*` rows.
    for (index, child) in observation.children.iter().enumerate() {
        for (role, target) in [("editor_child", child.hwnd), ("container", token)]
            .into_iter()
            .chain(root_snapshot.root.map(|root| ("root", root)))
        {
            for flags in PRESENT_FLAGS {
                let result = ospix::capture_print_window_flags(target, flags);
                record_present_capture(
                    steps,
                    "ci_capture",
                    index,
                    role,
                    target,
                    "printwindow",
                    Some(flags),
                    &result,
                    artifacts,
                    &format!("real-dcomp-childinv-{role}-f{flags}-c{index}"),
                );
            }
            let result = ospix::capture_window_dc(target);
            record_present_capture(
                steps,
                "ci_capture",
                index,
                role,
                target,
                "windowdc",
                None,
                &result,
                artifacts,
                &format!("real-dcomp-childinv-{role}-windowdc-c{index}"),
            );
        }
        let screen = ospix::window_screen_rect(child.hwnd).and_then(ospix::capture_screen_rect);
        record_present_capture(
            steps,
            "ci_capture",
            index,
            "editor_child",
            child.hwnd,
            "screen",
            None,
            &screen,
            artifacts,
            &format!("real-dcomp-childinv-screen-c{index}"),
        );
    }

    // Stage 4 — the honest env arm. The backend applies
    // `WS_EX_NOREDIRECTIONBITMAP` to the top-level window only when
    // `GPUI_DISABLE_DIRECT_COMPOSITION` did NOT reach platform init
    // (gpui window.rs:409), and skips the DirectComposition visual
    // only when it did (directx_renderer.rs:147). Both branches
    // still present a swap chain — DComp-off changes *how* GPUI's
    // scene reaches DWM, never *whether* child pixels composite.
    let env_value = std::env::var_os("GPUI_DISABLE_DIRECT_COMPOSITION")
        .map(|v| v.to_string_lossy().into_owned());
    let noredir = root_snapshot
        .exstyle
        .as_ref()
        .map(osoccl::ExstyleFacts::noredirectionbitmap);
    let inferred = match (env_value.is_some(), noredir) {
        (false, Some(true)) => "dcomp_active",
        (true, Some(false)) => "dcomp_disabled_by_env",
        (true, Some(true)) => "env_set_but_dcomp_style_applied",
        (false, Some(false)) => "dcomp_style_absent_without_env",
        (_, None) => "unreadable",
    };
    steps.push(json!({
        "step": "ci_dcomp_env",
        "verdict": "note",
        "env_var": "GPUI_DISABLE_DIRECT_COMPOSITION",
        "env_set": env_value.is_some(),
        "env_value": env_value,
        "root_exstyle_noredirectionbitmap": noredir,
        "inferred_dcomp_path": inferred,
        "note": "the backend's env arm only gates the DirectComposition \
                 visual and the noredirectionbitmap exstyle; the \
                 swap-chain present runs on both branches, so \
                 child-content compositing is unchanged either way",
    }));

    // Stage 5 — the residual layered experiment at child level.
    // The child HWND is owned by this caller thread (the fixture's
    // CreateWindowExW ran inside `session.open`), so a same-thread
    // `GWL_EXSTYLE` write exercised the pure child-state path; its
    // silent drop — confirmed class-C mechanism, `WS_EX_LAYERED`
    // does not latch on `WS_CHILD` — is the expected diagnostic
    // answer recorded through [`record_expected_refusal_row`], and
    // the reparent retry separates a top-level-only latch rule
    // from mutation failure.
    let mut executed = true;
    let mut restored = true;
    let mut failure: Option<String> = None;
    let child = &observation.children[0];
    let child_baseline = osmut::observe_container(child.hwnd);
    steps.push(json!({
        "step": "ci_child_baseline",
        "verdict": "note",
        "child": container_snapshot_json(&child_baseline),
    }));
    if !child_baseline.supported
        || !child_baseline.alive
        || child_baseline.parent.is_none()
        || child_baseline.exstyle.is_none()
        || child_baseline.rect.is_none()
    {
        steps.push(json!({
            "step": "ci_layered",
            "verdict": "not_run",
            "reason": "child baseline parent/exstyle/rect could not \
                       be read — the layered arm cannot restore",
        }));
    } else {
        observe_all_children("baseline", observation, token, artifacts, steps, CI_LABELS);

        let layered_ops = osmut::apply_layered(child.hwnd);
        for (step_name, op) in CI_LAYERED_OPS.iter().zip(layered_ops.iter()) {
            if expected_child_layered_refusal(step_name) {
                record_expected_refusal_row(steps, step_name, op);
            } else {
                record_container_apply_row(steps, step_name, op);
                fold_container_op(&mut executed, &mut failure, step_name, op);
            }
        }
        let latched_child = layered_ops
            .last()
            .and_then(|op| op.after.exstyle.as_ref().map(osoccl::ExstyleFacts::layered));
        steps.push(json!({
            "step": "ci_layered_as_child",
            "verdict": "note",
            "latched": latched_child,
            "contradicts_confirmed_mechanism": latched_child == Some(true),
            "note": "same-thread GWL_EXSTYLE write — latched=false is \
                     the expected class-C answer (WS_EX_LAYERED does \
                     not latch on WS_CHILD); latched=true contradicts \
                     the confirmed mechanism and is new OS-dependent \
                     data, not a verdict input",
        }));
        ci_settle("layered", steps);
        observe_all_children("layered", observation, token, artifacts, steps, CI_LABELS);

        if latched_child == Some(true) {
            steps.push(json!({
                "step": "ci_reparent",
                "verdict": "note",
                "skipped": true,
                "reason": "WS_EX_LAYERED latched on the child — the \
                           top-level retry arm is unnecessary",
            }));
        } else {
            let (baseline_exstyle, baseline_rect) =
                match (child_baseline.exstyle.as_ref(), child_baseline.rect) {
                    (Some(exstyle), Some(rect)) => (exstyle.value, rect),
                    _ => unreachable!("baseline exstyle/rect guarded above"),
                };
            let reparent_ops =
                osmut::reparent_to_desktop(child.hwnd, baseline_exstyle, baseline_rect);
            for (step_name, op) in CI_REPARENT_OPS.iter().zip(reparent_ops.iter()) {
                record_container_apply_row(steps, step_name, op);
                fold_container_op(&mut executed, &mut failure, step_name, op);
            }
            ci_settle("reparent", steps);
            observe_all_children("reparent", observation, token, artifacts, steps, CI_LABELS);

            let retry_ops = osmut::apply_layered(child.hwnd);
            for (step_name, op) in CI_LAYERED_RETRY_OPS.iter().zip(retry_ops.iter()) {
                record_container_apply_row(steps, step_name, op);
                fold_container_op(&mut executed, &mut failure, step_name, op);
            }
            let latched_toplevel = retry_ops
                .last()
                .and_then(|op| op.after.exstyle.as_ref().map(osoccl::ExstyleFacts::layered));
            steps.push(json!({
                "step": "ci_layered_as_toplevel",
                "verdict": "note",
                "latched": latched_toplevel,
                "contradicts_confirmed_mechanism": latched_toplevel == Some(false),
                "note": "latched=true only after top-level conversion \
                         means the child-window latch path was the \
                         constraint; latched=false means the drop is \
                         not a child-style restriction",
            }));
            observe_all_children("toplevel", observation, token, artifacts, steps, CI_LABELS);
        }

        // Verified restore — the child's baseline parent (the
        // container), exstyle, and rect are deterministic checks;
        // sibling z-order is best-effort.
        let restore = osmut::restore_container(&child_baseline);
        let restore_ops_ok = restore.ops.iter().all(|op| op.applied);
        restored = restore.parent_restored
            && restore.exstyle_restored
            && restore.rect_restored
            && restore_ops_ok;
        steps.push(json!({
            "step": "ci_restore",
            "verdict": if restored { "pass" } else { "fail" },
            "restore": container_restore_json(&restore),
            "note": "child parent, raw GWL_EXSTYLE, and screen rect \
                     verified deterministically; sibling z-order is \
                     best-effort — zorder_before/after record what \
                     could and could not be restored",
        }));
        if !restored {
            executed = false;
            failure.get_or_insert_with(|| {
                format!(
                    "child restore verification failed (parent_restored={}, \
                     exstyle_restored={}, rect_restored={}, ops_ok={})",
                    restore.parent_restored,
                    restore.exstyle_restored,
                    restore.rect_restored,
                    restore_ops_ok
                )
            });
        }
        observe_all_children("restore", observation, token, artifacts, steps, CI_LABELS);
    }

    ProbeOutcome {
        evaluated: true,
        executed,
        restored,
        failure,
    }
}

/// Post-open child-inventory observation + close convergence — the
/// `real-dcomp-childinv` counterpart of
/// [`observe_editor_bandescape_probe`].
fn observe_editor_childinv_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> ChildinvVerification {
    let mut failure: Option<String> = None;

    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    let probe = if observation.supported {
        childinv_probe_children(&observation, container, artifacts, steps)
    } else {
        ProbeOutcome::unsupported(steps, "ci_probe")
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    ChildinvVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(mutation_probe_extras(
            container,
            &observation,
            &rendered,
            &probe,
            "childinv_probe",
        )),
        probe,
    }
}

/// `real-dcomp-childinv`'s post-open observation bound to its
/// artifact directory — see [`pixel_observe`].
fn childinv_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> ChildinvVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_childinv_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// `real-dcomp-childinv`: the same real attach path plus the
/// child-level/capture-plane diagnosis probe — the query-only
/// style/class/ownership inventory, class-style diagnosis,
/// raster-vs-screen capture split, honest env-arm record, and the
/// bounded child-level layered/reparent retry. The case verdict is
/// the *probe's own* honest oracle (required ops applied +
/// restored + lifecycle); every inventoried fact and the expected
/// as-child layered refusal (confirmed class-C, Issue #917) is
/// diagnosis data, never a verdict input.
fn editor_childinv_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: childinv_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     window-state observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the child-inventory probe \
                 is not evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.executed || !verification.probe.restored => {
                fail(format!(
                    "editor lifecycle verified but the child-inventory \
                     probe did not complete: {}",
                    verification
                        .probe
                        .failure
                        .as_deref()
                        .unwrap_or("probe execution or restore verification failed")
                ))
            }
            Some(_) => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(
                    "child-level inventory + capture-plane diagnosis executed \
                     (style/class/ownership inventory, class-style diagnosis, \
                     raster-vs-screen captures, env-arm record, bounded \
                     child-level layered/reparent retry with verified restore; \
                     the as-child WS_EX_LAYERED/LWA_ALPHA refusal on the \
                     WS_CHILD editor HWND is the confirmed class-C diagnostic \
                     answer, recorded as expected data in steps — Issue #917). \
                     Observed facts are diagnosis data recorded in steps"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("dcomp-childinv:probe-executed-restored".to_string());
                outcome
            }
            None => {
                fail("editor opened but no child-inventory observation was recorded".to_string())
            }
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-childinv` case: pre-flight requires
/// `NativePluginDock` and `VisualCapture` (same capabilities as the
/// other dcomp cases — the probe re-uses the screen-pixel oracle),
/// then the body drives the attach chain plus the child-inventory
/// probe — or reports the honest artifact/session/environment
/// outcome.
fn real_dcomp_childinv_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_childinv_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-dcomp-rasterfix (Issue #532 fix-oracle slice)
// ---------------------------------------------------------------------

/// The raster-fix case's labels — `rf_*` step names and the PNG
/// artifact prefix.
const RF_LABELS: ProbeLabels = ProbeLabels {
    step: "rf",
    artifact: "real-dcomp-rasterfix",
};

/// Bounded first-frame/convergence window for the rasterfix baseline.
/// The case body runs on the scenario caller thread while GPUI's app
/// thread continues to pump, so read-only polling does not repair the
/// presentation path; it only declines to judge the volatile instant
/// immediately after `session.open`.
const RF_BASELINE_WAIT_ATTEMPTS: u32 = 48;
const RF_BASELINE_WAIT_INTERVAL: Duration = Duration::from_millis(25);
const RF_BASELINE_WAIT_DEADLINE: Duration = Duration::from_millis(1200);
const RF_BASELINE_CONFIRM_SAMPLES: u32 = 2;

/// Step-row names for the reparent stage's four
/// `osmut::reparent_to_desktop` ops, in issue order.
const RF_REPARENT_OPS: [&str; 4] = [
    "rf_apply_reparent_exstyle",
    "rf_apply_reparent_frame",
    "rf_apply_reparent_parent",
    "rf_apply_reparent_rect",
];

/// Step-row names for the layered stage's three
/// `osmut::apply_layered` ops, in issue order.
const RF_LAYERED_OPS: [&str; 3] = [
    "rf_apply_layered_exstyle",
    "rf_apply_layered_frame",
    "rf_apply_layered_lwa",
];

/// The aggregated raster-fix probe outcome — the probe's own
/// execution verdict inputs plus the fix-oracle data: which arm,
/// if any, produced the user-visible screen green this case exists
/// to prove.
#[derive(Debug, Default)]
struct RasterfixProbeOutcome {
    /// `false` when the baseline could not be taken — the case then
    /// reports `NotRun`, never a fabricated verdict.
    evaluated: bool,
    /// Every mutating op applied (reparent/layered arms). The
    /// paint-drain rows are treatment data, not verdict inputs —
    /// their `applied`/`dispatched`/`cleared` fields are recorded
    /// but never required for `executed`.
    executed: bool,
    /// `osmut::restore_container` verification passed — parent,
    /// exstyle, and screen rect back to baseline and every restore
    /// op applied.
    restored: bool,
    /// First violated probe check (`name: detail`).
    failure: Option<String>,
    /// The arm whose stage produced user-visible screen green ≥
    /// [`EDITOR_COLOR_VISIBLE_FRACTION`] — `"baseline"`/`"pump"`/
    /// `"reparent"`/`"layered"`. `None` means every evaluated arm
    /// left the child covered — an honestly rejected hypothesis,
    /// never a probe-internal failure.
    fix_arm: Option<&'static str>,
    /// Per-stage screen (`<stage>`) and window-DC
    /// (`<stage>_raster`) green fractions — `Value::Null` per stage
    /// when the capture failed.
    greens: Map<String, Value>,
}

impl RasterfixProbeOutcome {
    /// Probe could not be evaluated — records a `not_run` row and
    /// returns the honest outcome with the reason carried through.
    fn not_evaluable(steps: &mut Vec<Value>, reason: &str) -> Self {
        steps.push(json!({
            "step": "rf_probe",
            "verdict": "not_run",
            "reason": reason,
        }));
        Self {
            failure: Some(reason.to_string()),
            ..Self::default()
        }
    }

    /// Off-Windows / unsupported platform — records an
    /// `unsupported` row; unreachable today (`NativePluginDock` is
    /// Windows-only) but kept honest.
    fn unsupported(steps: &mut Vec<Value>) -> Self {
        steps.push(json!({
            "step": "rf_probe",
            "verdict": "unsupported",
            "detail": "OS window-state mutation is Windows-only",
        }));
        Self::default()
    }
}

/// Plain-JSON form of one [`osmut::PaintDrainOutcome`].
fn drain_paint_json(outcome: &osmut::PaintDrainOutcome) -> Value {
    json!({
        "supported": outcome.supported,
        "hwnd": outcome.hwnd,
        "update_before": outcome.update_before,
        "ops": outcome.ops.iter().map(container_mutation_json).collect::<Vec<_>>(),
        "dispatched": outcome.dispatched,
        "update_after": outcome.update_after,
        "cleared": outcome.cleared,
    })
}

/// The bounded settle after a mutated presentation stage — same
/// contract as [`be_settle`], labelled for this case.
fn rf_settle(stage: &str, steps: &mut Vec<Value>) {
    std::thread::sleep(Duration::from_millis(BE_SETTLE_MS));
    steps.push(json!({
        "step": "rf_settle",
        "verdict": "note",
        "stage": stage,
        "settle_ms": BE_SETTLE_MS,
        "settle_kind": "std::thread::sleep",
    }));
}

/// One `rf_drain` row — the bounded paint-drain outcome at `stage`.
fn rf_drain_row(steps: &mut Vec<Value>, stage: &str, drain: &osmut::PaintDrainOutcome) {
    steps.push(json!({
        "step": "rf_drain",
        "verdict": "note",
        "stage": stage,
        "drain": drain_paint_json(drain),
    }));
}

/// Captures the child's screen rectangle once and computes its green
/// fraction without recording a step row. The capture is read-only:
/// polling it never pumps, repaints, promotes, or otherwise repairs
/// the measured presentation path.
fn capture_screen_green_frame(hwnd: u64) -> (Result<ospix::PixelCapture, String>, Option<f64>) {
    let result = ospix::window_screen_rect(hwnd).and_then(ospix::capture_screen_rect);
    let fraction = result.as_ref().ok().map(|capture| {
        let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
        editor_color_fraction(green, total)
    });
    (result, fraction)
}

/// Read-only diagnostic green fraction of the child's own window DC.
/// `(fraction, error)` keeps an unavailable read distinct from an
/// observed zero in the baseline-wait evidence.
fn capture_windowdc_green(hwnd: u64) -> (Option<f64>, Option<String>) {
    match ospix::capture_window_dc(hwnd) {
        Ok(capture) => {
            let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
            (Some(editor_color_fraction(green, total)), None)
        }
        Err(error) => (None, Some(error)),
    }
}

/// Read-only pending-update diagnostic for the baseline wait.
fn update_pending_state(hwnd: u64) -> Option<bool> {
    ospres::attributes(hwnd)
        .update
        .as_ref()
        .map(|update| update.has_update)
}

/// The settled baseline sample plus the bounded read-only polling
/// evidence that produced it. `result` is the final capture, so the
/// ordinary `rf_screen` row and the oracle read exactly the same
/// frame.
struct RasterfixBaseline {
    result: Result<ospix::PixelCapture, String>,
    green: Option<f64>,
    ready: bool,
    attempts: u32,
    consecutive: u32,
    fractions: Vec<Option<f64>>,
    first_error: Option<String>,
    elapsed_ms: u64,
    update_before: Option<bool>,
    update_after: Option<bool>,
    raster_before: Option<f64>,
    raster_before_error: Option<String>,
    raster_after: Option<f64>,
    raster_after_error: Option<String>,
}

/// Waits for the first screen-composited editor color to arrive and
/// confirm on a second consecutive read-only sample. This separates
/// ordinary first-frame/composition latency from a persistent absence
/// before the oracle chooses `baseline` or a mutation arm. No sample
/// performs `UpdateWindow`, message dispatch, z-order mutation, or a
/// GPUI redraw.
fn wait_for_rasterfix_baseline(hwnd: u64) -> RasterfixBaseline {
    let started = Instant::now();
    let mut update_before = None;
    let mut raster_before = None;
    let mut raster_before_error = None;
    let mut latest;
    let mut fractions = Vec::new();
    let mut first_error = None;
    let mut consecutive = 0u32;
    let mut attempts = 0u32;

    loop {
        attempts += 1;
        if attempts > 1 {
            std::thread::sleep(RF_BASELINE_WAIT_INTERVAL);
        }
        let (result, green) = capture_screen_green_frame(hwnd);
        if attempts == 1 {
            // Keep the first screen sample at the same post-open
            // point the old oracle judged; the slower window-DC
            // diagnostic starts only after that sample is secured.
            update_before = update_pending_state(hwnd);
            let (fraction, error) = capture_windowdc_green(hwnd);
            raster_before = fraction;
            raster_before_error = error;
        }
        if first_error.is_none()
            && let Err(error) = &result
        {
            first_error = Some(error.clone());
        }
        consecutive = if green.is_some_and(|f| f >= EDITOR_COLOR_VISIBLE_FRACTION) {
            consecutive + 1
        } else {
            0
        };
        fractions.push(green);
        let ready = consecutive >= RF_BASELINE_CONFIRM_SAMPLES;
        latest = Some((result, green, ready, consecutive));
        if ready
            || attempts >= RF_BASELINE_WAIT_ATTEMPTS
            || started.elapsed() >= RF_BASELINE_WAIT_DEADLINE
        {
            break;
        }
    }

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (result, green, ready, consecutive) =
        latest.expect("the bounded baseline loop always samples once");
    let update_after = update_pending_state(hwnd);
    let (raster_after, raster_after_error) = capture_windowdc_green(hwnd);
    RasterfixBaseline {
        result,
        green,
        ready,
        attempts,
        consecutive,
        fractions,
        first_error,
        elapsed_ms,
        update_before,
        update_after,
        raster_before,
        raster_before_error,
        raster_after,
        raster_after_error,
    }
}

/// One `rf_baseline_wait` row — the bounded read-only convergence
/// evidence behind the baseline sample. The fractions are the exact
/// sample series; `ready` means the editor color arrived and remained
/// for [`RF_BASELINE_CONFIRM_SAMPLES`] consecutive captures inside
/// the bound.
fn rasterfix_baseline_wait_row(baseline: &RasterfixBaseline) -> Value {
    json!({
        "step": "rf_baseline_wait",
        "verdict": "note",
        "attempts": baseline.attempts,
        "max_attempts": RF_BASELINE_WAIT_ATTEMPTS,
        "interval_ms": RF_BASELINE_WAIT_INTERVAL.as_millis(),
        "deadline_ms": RF_BASELINE_WAIT_DEADLINE.as_millis(),
        "confirmed_samples": RF_BASELINE_CONFIRM_SAMPLES,
        "ready": baseline.ready,
        "consecutive": baseline.consecutive,
        "fractions": baseline.fractions,
        "first_error": baseline.first_error,
        "elapsed_ms": baseline.elapsed_ms,
        "update_pending_initial": baseline.update_before,
        "update_pending_final": baseline.update_after,
        "windowdc_green_initial": baseline.raster_before,
        "windowdc_green_initial_error": baseline.raster_before_error,
        "windowdc_green_final": baseline.raster_after,
        "windowdc_green_final_error": baseline.raster_after_error,
    })
}

/// One `rf_screen` capture row at `stage` — the screen-composited
/// green fraction, returned for the fix oracle (`None` when the
/// capture failed; the row records the error honestly either way).
fn rf_screen_green(
    steps: &mut Vec<Value>,
    stage: &str,
    index: usize,
    hwnd: u64,
    artifacts: Option<&Path>,
) -> Option<f64> {
    let (result, fraction) = capture_screen_green_frame(hwnd);
    record_present_capture(
        steps,
        "rf_screen",
        index,
        "editor_child",
        hwnd,
        "screen",
        None,
        &result,
        artifacts,
        &format!("real-dcomp-rasterfix-screen-{stage}-c{index}"),
    );
    fraction
}

/// One `rf_raster` window-DC capture row at `stage` — the child's
/// own backing-surface green fraction, the raster-present
/// diagnostic the screen capture is compared against. Returned for
/// the oracle summary (`None` when the capture failed).
fn rf_raster_green(
    steps: &mut Vec<Value>,
    stage: &str,
    index: usize,
    hwnd: u64,
    artifacts: Option<&Path>,
) -> Option<f64> {
    let result = ospix::capture_window_dc(hwnd);
    let fraction = result.as_ref().ok().map(|capture| {
        let (green, total) = editor_color_stats(&capture.rgba, is_editor_green);
        editor_color_fraction(green, total)
    });
    record_present_capture(
        steps,
        "rf_raster",
        index,
        "editor_child",
        hwnd,
        "windowdc",
        None,
        &result,
        artifacts,
        &format!("real-dcomp-rasterfix-windowdc-{stage}-c{index}"),
    );
    fraction
}

/// The raster-fix oracle probe — runs while the editor is still
/// attached, on `observation.children[0]` (the fixture's single
/// editor child, owned by this caller thread). Sequence:
///
/// 1. `rf_baseline_state` + baseline observation — container/child/
///    root snapshots, then a bounded read-only wait for the first
///    screen-composited editor color. A baseline hit test that resolves
///    to an external top-level window is environmental occlusion and
///    makes the probe `NotRun` rather than a pass or a composition
///    failure. Native child openings reach the composed screen
///    asynchronously, so the volatile instant immediately after
///    `session.open` is not a valid baseline judgment. A confirmed
///    baseline at or above [`EDITOR_COLOR_VISIBLE_FRACTION`] means the
///    fix under test reached the screen unaided — the arms are skipped,
///    `fix_arm = "baseline"`.
/// 2. Arm `pump` (a2) — `osmut::drain_paint` (`UpdateWindow` +
///    bounded caller-thread `WM_PAINT` dispatch) while still
///    docked, then raster + screen evidence. Discriminates the
///    `update_pending` hypothesis.
/// 3. Arm `reparent` (b-variant) — `osmut::reparent_to_desktop` on
///    the child + `HWND_TOPMOST` promotion (a reparented
///    `WS_CHILD` window otherwise stays below every top-level
///    sibling, making the screen oracle race unrelated z-order),
///    then `drain_paint` + raster + screen evidence: whether a
///    top-level window with a real raster escapes GPUI's
///    presentation plane.
/// 4. Arm `layered` — `osmut::apply_layered` on the now-top-level
///    child (where the bit latches), then the same evidence: the
///    layered-surface airspace path.
/// 5. `rf_restore` — `osmut::restore_container` with verified
///    parent/exstyle/rect.
///
/// The case `Pass` requires one arm's screen green —
/// `fix_arm` — plus executed + restored + lifecycle. A probe that
/// ran cleanly but never produced screen green reports `Fail`:
/// the hypotheses are honestly rejected, never upgraded to a pass
/// on setup success alone.
#[expect(clippy::too_many_lines)]
fn rasterfix_probe_children(
    observation: &ChildWindowObservation,
    container: Option<u64>,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> RasterfixProbeOutcome {
    let Some(token) = container else {
        return RasterfixProbeOutcome::not_evaluable(
            steps,
            "no container token — the container cannot be resolved",
        );
    };
    match ospix::presented(token) {
        Some(true) => {}
        Some(false) => {
            return RasterfixProbeOutcome::not_evaluable(
                steps,
                "top-level window is minimized or hidden — no screen pixels",
            );
        }
        None => {
            return RasterfixProbeOutcome::not_evaluable(
                steps,
                "top-level presentation query failed",
            );
        }
    }
    if observation.children.is_empty() {
        return RasterfixProbeOutcome::not_evaluable(steps, "no observed child HWNDs to probe");
    }

    let child = &observation.children[0];
    let container_snapshot = osmut::observe_container(token);
    let child_baseline = osmut::observe_container(child.hwnd);
    let root_snapshot = osmut::observe(child.hwnd);
    steps.push(json!({
        "step": "rf_baseline_state",
        "verdict": "note",
        "container": container_snapshot_json(&container_snapshot),
        "child": container_snapshot_json(&child_baseline),
        "root_snapshot": snapshot_json(&root_snapshot),
        "caller_thread": observation.caller_thread,
        "container_thread": observation.container_thread,
    }));

    let mut outcome = RasterfixProbeOutcome {
        evaluated: true,
        executed: true,
        restored: true,
        failure: None,
        fix_arm: None,
        greens: Map::new(),
    };
    let baseline_facts =
        observe_all_children("baseline", observation, token, artifacts, steps, RF_LABELS);
    if let Some(facts) = baseline_facts.first() {
        let mut occluded_points = 0usize;
        let mut covering = None;
        for hit in &facts.hits {
            let Some(row) = &hit.window else {
                continue;
            };
            if occlusion_role(row.hwnd, child.hwnd, token, facts.root) == "other" {
                occluded_points += 1;
                covering.get_or_insert_with(|| {
                    format!(
                        "hwnd {} class {}",
                        row.hwnd,
                        row.class_name.as_deref().unwrap_or("unknown")
                    )
                });
            }
        }
        if occluded_points > 0 {
            return RasterfixProbeOutcome::not_evaluable(
                steps,
                &format!(
                    "baseline hit test is externally occluded: {occluded_points} \
                     point(s) resolve outside the measured hierarchy ({}) — \
                     environmental occlusion is neither Pass nor a composition failure",
                    covering.unwrap_or_else(|| "unknown window".to_string())
                ),
            );
        }
    }
    let baseline = wait_for_rasterfix_baseline(child.hwnd);
    steps.push(rasterfix_baseline_wait_row(&baseline));
    let baseline_green = baseline.green;
    record_present_capture(
        steps,
        "rf_screen",
        0,
        "editor_child",
        child.hwnd,
        "screen",
        None,
        &baseline.result,
        artifacts,
        "real-dcomp-rasterfix-screen-baseline-c0",
    );
    outcome
        .greens
        .insert("baseline".to_string(), json!(baseline_green));

    if baseline.ready {
        outcome.fix_arm = Some("baseline");
        steps.push(json!({
            "step": "rf_arms",
            "verdict": "note",
            "skipped": true,
            "reason": "baseline screen green already meets the \
                       threshold — the treatment arms are unnecessary",
        }));
        return outcome;
    }

    // Arm (a2) — drain the child's pending paint while still
    // docked. The drain rows are note-level: a refused
    // `UpdateWindow` or an empty queue is data, not a verdict
    // input — the update-region state discriminates the
    // hypothesis.
    let drain = osmut::drain_paint(child.hwnd);
    rf_drain_row(steps, "pump", &drain);
    let pump_raster = rf_raster_green(steps, "pump", 0, child.hwnd, artifacts);
    outcome
        .greens
        .insert("pump_raster".to_string(), json!(pump_raster));
    rf_settle("pump", steps);
    let pump_green = rf_screen_green(steps, "pump", 0, child.hwnd, artifacts);
    outcome.greens.insert("pump".to_string(), json!(pump_green));
    observe_all_children("pump", observation, token, artifacts, steps, RF_LABELS);

    if pump_green.is_some_and(|f| f >= EDITOR_COLOR_VISIBLE_FRACTION) {
        outcome.fix_arm = Some("pump");
        return outcome;
    }

    // Arm (b-variant) — reparent the child to the desktop and
    // present its raster there. The restore contract needs the
    // baseline parent/exstyle/rect; an unreadable baseline skips
    // the arm honestly (the probe then reports no fix arm).
    if !child_baseline.supported
        || !child_baseline.alive
        || child_baseline.parent.is_none()
        || child_baseline.exstyle.is_none()
        || child_baseline.rect.is_none()
    {
        steps.push(json!({
            "step": "rf_reparent",
            "verdict": "not_run",
            "reason": "child baseline parent/exstyle/rect could not \
                       be read — the reparent arm cannot restore",
        }));
        // Not every planned arm ran — the probe did not complete,
        // so the outcome can never claim the reparent/layered
        // hypotheses were tested and rejected.
        outcome.executed = false;
        outcome.failure = Some(
            "child baseline parent/exstyle/rect could not be read — \
             the reparent/layered arms were never attempted"
                .to_string(),
        );
        return outcome;
    }
    let (baseline_exstyle, baseline_rect) =
        match (child_baseline.exstyle.as_ref(), child_baseline.rect) {
            (Some(exstyle), Some(rect)) => (exstyle.value, rect),
            _ => unreachable!("baseline exstyle/rect guarded above"),
        };

    let reparent_ops = osmut::reparent_to_desktop(child.hwnd, baseline_exstyle, baseline_rect);
    for (step_name, op) in RF_REPARENT_OPS.iter().zip(reparent_ops.iter()) {
        record_container_apply_row(steps, step_name, op);
        fold_container_op(&mut outcome.executed, &mut outcome.failure, step_name, op);
    }
    // A reparented `WS_CHILD`-styled window stays below every
    // top-level window in the desktop's child z-list — `HWND_TOP`
    // only raises within the child band (observed: 37 siblings
    // still above it), so without promotion the screen oracle
    // races unrelated z-order state. `HWND_TOPMOST` lifts the
    // window into the topmost band deterministically: the arm
    // then measures whether the child's raster composites, not
    // which sibling happens to cover it. The baseline restore
    // still re-parents, rewrites the baseline exstyle (clearing
    // `WS_EX_TOPMOST`), and re-seats the rect.
    let topmost = osmut::set_topmost(child.hwnd);
    record_apply_row(steps, "rf_apply_topmost", &topmost, true);
    if !topmost.applied {
        outcome.executed = false;
        outcome.failure.get_or_insert_with(|| {
            format!(
                "set_topmost refused ({})",
                win32_refusal_reason(topmost.win32_error)
            )
        });
    }
    rf_settle("reparent", steps);
    // Present the raster while top-level — the same-thread drain
    // applies identically once the child is desktop-parented.
    let drain = osmut::drain_paint(child.hwnd);
    rf_drain_row(steps, "reparent", &drain);
    let reparent_raster = rf_raster_green(steps, "reparent", 0, child.hwnd, artifacts);
    outcome
        .greens
        .insert("reparent_raster".to_string(), json!(reparent_raster));
    let reparent_green = rf_screen_green(steps, "reparent", 0, child.hwnd, artifacts);
    outcome
        .greens
        .insert("reparent".to_string(), json!(reparent_green));
    observe_all_children("reparent", observation, token, artifacts, steps, RF_LABELS);

    if reparent_green.is_some_and(|f| f >= EDITOR_COLOR_VISIBLE_FRACTION) {
        outcome.fix_arm = Some("reparent");
    } else {
        // The layered-surface airspace path — the bit the
        // child-level write refused now latches on a top-level
        // window; `LWA_ALPHA=255` keeps the window visually
        // identical while its composition rides a layered surface.
        let layered_ops = osmut::apply_layered(child.hwnd);
        for (step_name, op) in RF_LAYERED_OPS.iter().zip(layered_ops.iter()) {
            record_container_apply_row(steps, step_name, op);
            fold_container_op(&mut outcome.executed, &mut outcome.failure, step_name, op);
        }
        rf_settle("layered", steps);
        let drain = osmut::drain_paint(child.hwnd);
        rf_drain_row(steps, "layered", &drain);
        let layered_raster = rf_raster_green(steps, "layered", 0, child.hwnd, artifacts);
        outcome
            .greens
            .insert("layered_raster".to_string(), json!(layered_raster));
        let layered_green = rf_screen_green(steps, "layered", 0, child.hwnd, artifacts);
        outcome
            .greens
            .insert("layered".to_string(), json!(layered_green));
        observe_all_children("layered", observation, token, artifacts, steps, RF_LABELS);
        if layered_green.is_some_and(|f| f >= EDITOR_COLOR_VISIBLE_FRACTION) {
            outcome.fix_arm = Some("layered");
        }
    }

    // Verified restore — always runs once the reparent arm
    // mutated, whatever the green outcome was; a "fix" the
    // restore cannot undo is never claimed.
    let restore = osmut::restore_container(&child_baseline);
    let restore_ops_ok = restore.ops.iter().all(|op| op.applied);
    outcome.restored = restore.parent_restored
        && restore.exstyle_restored
        && restore.rect_restored
        && restore_ops_ok;
    steps.push(json!({
        "step": "rf_restore",
        "verdict": if outcome.restored { "pass" } else { "fail" },
        "restore": container_restore_json(&restore),
        "note": "child parent, raw GWL_EXSTYLE, and screen rect \
                 verified deterministically; sibling z-order is \
                 best-effort — zorder_before/after record what \
                 could and could not be restored",
    }));
    if !outcome.restored {
        outcome.executed = false;
        outcome.failure.get_or_insert_with(|| {
            format!(
                "child restore verification failed (parent_restored={}, \
                 exstyle_restored={}, rect_restored={}, ops_ok={})",
                restore.parent_restored,
                restore.exstyle_restored,
                restore.rect_restored,
                restore_ops_ok
            )
        });
    }
    observe_all_children("restore", observation, token, artifacts, steps, RF_LABELS);

    outcome
}

/// Verification for `real-dcomp-rasterfix` — the lifecycle contract
/// plus the fix-oracle probe outcome. Unlike the diagnostic cases,
/// `fix_arm` IS a verdict input: `Pass` requires one arm to have
/// produced the user-visible screen result.
struct RasterfixVerification {
    /// `false` off-Windows — the observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// Every lifecycle contract check agreed (attach contract,
    /// close, detach, session convergence).
    lifecycle_ok: bool,
    /// First violated lifecycle check (`name: detail`).
    lifecycle_failure: Option<String>,
    /// The aggregated probe outcome (execution + fix oracle).
    probe: RasterfixProbeOutcome,
    /// `observed` extras — container/child ids, threads, events,
    /// probe + oracle summary.
    extras: Value,
}

/// Post-open raster-fix observation + close convergence — the
/// `real-dcomp-rasterfix` counterpart of
/// [`observe_editor_childinv_probe`].
fn observe_editor_rasterfix_probe(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    artifacts: Option<&Path>,
    steps: &mut Vec<Value>,
) -> RasterfixVerification {
    let mut failure: Option<String> = None;

    let mut observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };

    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, &mut failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };

    let probe = if observation.supported {
        rasterfix_probe_children(&observation, container, artifacts, steps)
    } else {
        RasterfixProbeOutcome::unsupported(steps)
    };

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    let probe_summary = ProbeOutcome {
        evaluated: probe.evaluated,
        executed: probe.executed,
        restored: probe.restored,
        failure: probe.failure.clone(),
    };
    let mut extras = mutation_probe_extras(
        container,
        &observation,
        &rendered,
        &probe_summary,
        "rasterfix_probe",
    );
    extras.insert(
        "rasterfix_oracle".to_string(),
        json!({
            "fix_arm": probe.fix_arm,
            "screen_green_threshold": EDITOR_COLOR_VISIBLE_FRACTION,
            "screen_green": probe.greens,
        }),
    );

    RasterfixVerification {
        supported: observation.supported,
        lifecycle_ok: attach_ok && close_ok && detach_ok && converged_ok,
        lifecycle_failure: failure,
        extras: Value::Object(extras),
        probe,
    }
}

/// `real-dcomp-rasterfix`'s post-open observation bound to its
/// artifact directory — see [`childinv_observe`].
fn rasterfix_observe(
    artifacts: Option<&Path>,
) -> impl FnOnce(
    &RealOsGuiTest,
    Option<u64>,
    u64,
    &mut PluginEditorSessions,
    PluginEditorSessionId,
    &mut InProcessHost,
    PluginHandle,
    &mut Vec<Value>,
) -> RasterfixVerification
+ '_ {
    move |_gui, container, _lease_raw, sessions, session_id, host, handle, steps| {
        observe_editor_rasterfix_probe(
            container, sessions, session_id, host, handle, artifacts, steps,
        )
    }
}

/// `real-dcomp-rasterfix`: the same real attach path plus the
/// raster-fix oracle — a read-only bounded first-frame baseline, the
/// bounded update/pump arm, the desktop-reparent + raster-present arm,
/// the top-level layered arm, and a verified restore. `Pass` requires
/// one arm to produce user-visible screen green with lifecycle +
/// restore verified; a clean probe with no green is an honest
/// `Fail` — the hypotheses are rejected, never upgraded.
fn editor_rasterfix_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    artifacts: Option<&Path>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open: rasterfix_observe(artifacts),
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     window-state observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification) if !verification.lifecycle_ok => fail(format!(
                "editor opened through the REAL container lease but the \
                 lifecycle observation failed: {}",
                verification
                    .lifecycle_failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            Some(verification) if !verification.probe.evaluated => not_run(format!(
                "editor lifecycle verified but the raster-fix probe \
                 is not evaluable: {}",
                verification
                    .probe
                    .failure
                    .as_deref()
                    .unwrap_or("baseline could not be taken")
            )),
            Some(verification) if !verification.probe.executed || !verification.probe.restored => {
                fail(format!(
                    "editor lifecycle verified but the raster-fix \
                     probe did not complete: {}",
                    verification
                        .probe
                        .failure
                        .as_deref()
                        .unwrap_or("probe execution or restore verification failed")
                ))
            }
            Some(verification) => match verification.probe.fix_arm {
                Some(arm) => {
                    let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                    outcome.detail = Some(format!(
                        "arm `{arm}` produced user-visible screen green \
                         (≥ {EDITOR_COLOR_VISIBLE_FRACTION}) — the child's raster \
                         reached the composed screen with lifecycle and \
                         restore verified"
                    ));
                    outcome
                        .evidence
                        .push(format!("dcomp-rasterfix:{arm}-screen-green"));
                    outcome
                }
                None => fail(
                    "the drain/reparent/layered arms ran with a verified \
                     restore but none produced user-visible screen green — \
                     the ruviform-side treatment hypotheses are rejected; \
                     the remaining suspect is GPUI's own visual-tree \
                     presentation"
                        .to_string(),
                ),
            },
            None => fail("editor opened but no raster-fix observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-dcomp-rasterfix` case: pre-flight requires
/// `NativePluginDock` and `VisualCapture` (same capabilities as the
/// other dcomp cases — the oracle re-uses the screen-pixel
/// reading), then the body drives the attach chain plus the
/// raster-fix probe — or reports the honest artifact/session/
/// environment outcome.
fn real_dcomp_rasterfix_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let pixel_artifacts = ctx.pixel_artifacts;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_rasterfix_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            pixel_artifacts,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-multiwindow-focus (AC1 — 2-window focus transfer)
// ---------------------------------------------------------------------

/// Requests focus on `window` through the driver's own op, settles
/// until `window_focused` reports it, and pushes the per-step rows.
/// `Ok(true)` = focus observed; `Ok(false)` = settle timed out
/// (recorded as a failure); `Err` = driver contract error — the
/// caller decides whether to halt the sequence.
fn drive_focus(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
    window: WindowId,
    request_step: &str,
    observe_step: &str,
) -> Result<bool, String> {
    step(steps, request_step, gui.request_focus(window, true), |()| {
        Value::Null
    })?;
    match settle_until(gui, |g| g.window_focused(window), 120) {
        Ok(true) => {
            steps.push(json!({ "step": observe_step, "verdict": "pass" }));
            Ok(true)
        }
        Ok(false) => {
            record_obs_fail(
                steps,
                failure,
                observe_step,
                format!("window {window} never reported focused after request_focus"),
            );
            Ok(false)
        }
        Err(error) => {
            record_obs_fail(steps, failure, observe_step, error.to_string());
            Ok(false)
        }
    }
}

/// `real-multiwindow-focus`: two real OS windows are mounted; the
/// case drives `request_focus` on the driver and observes
/// `window_focused` transitions — the AC1 "2Window Focus" judgment.
/// Focus *release* (`focused = false`) is recorded as an observation
/// only: the driver may honestly report `Unsupported`, which is
/// evidence, never a verdict input. Window close is NOT exercised —
/// the `RealOsGuiTest` public surface exposes no close request (see
/// `real-window-close`); this case's scope is focus transfer only.
fn multiwindow_focus_body(
    gui: &mut RealOsGuiTest,
    window_a: WindowId,
    window_b: Option<WindowId>,
) -> ScenarioOutcome {
    let mut steps = Vec::new();
    let windows = gui.windows();
    let ids: Vec<String> = windows.iter().map(ToString::to_string).collect();
    steps.push(json!({
        "step": "window_count",
        "verdict": if windows.len() >= 2 { "pass" } else { "fail" },
        "count": windows.len(),
        "windows": ids,
    }));

    let mut failure: Option<String> = None;
    let attempt = (|| -> Result<Value, String> {
        if windows.len() < 2 {
            return Err("session mounted fewer than 2 windows".to_string());
        }
        let wb = window_b.ok_or_else(|| "second window id not recorded".to_string())?;

        // Establish the A baseline first — the A→B→A claim requires
        // proof A actually held focus before B was requested (the
        // second-created window may take foreground at mount, which
        // would make an unobserved "A→B" leg unfalsifiable).
        drive_focus(
            gui,
            &mut steps,
            &mut failure,
            window_a,
            "focus_request_a_baseline",
            "focus_a_baseline_observed",
        )?;

        // A → B focus transfer through the driver's own focus op.
        drive_focus(
            gui,
            &mut steps,
            &mut failure,
            wb,
            "focus_request_b",
            "focus_b_observed",
        )?;
        // Observation only — whether A released focus is platform
        // behavior, recorded for evidence, never a verdict input.
        steps.push(json!({
            "step": "focus_a_state_while_b",
            "verdict": "note",
            "focused": gui.window_focused(window_a),
        }));

        // Focus release honesty — `focused = false` may be a defined
        // `Unsupported` on this backend; record the driver's answer.
        match gui.request_focus(wb, false) {
            Ok(()) => steps.push(json!({
                "step": "focus_release_b",
                "verdict": "note",
                "detail": "release request accepted",
            })),
            Err(error) => steps.push(json!({
                "step": "focus_release_b",
                "verdict": "note",
                "detail": format!("release refused/unsupported: {error}"),
            })),
        }

        // B → A transfer back — proves focus moves both directions.
        drive_focus(
            gui,
            &mut steps,
            &mut failure,
            window_a,
            "focus_request_a",
            "focus_a_observed",
        )?;
        steps.push(json!({
            "step": "focus_b_state_after_a",
            "verdict": "note",
            "focused": gui.window_focused(wb),
        }));

        if let Some(detail) = &failure {
            return Err(detail.clone());
        }
        Ok(json!({
            "windows": windows.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "window_a": window_a.to_string(),
            "window_b": wb.to_string(),
        }))
    })();

    steps_outcome(
        &steps,
        attempt,
        "two real OS windows mounted; request_focus moved observed \
         window_focused state A→B→A (release recorded as observation \
         only — window close is out of this case's scope)",
        &["multiwindow:focus-transfer:real-os"],
    )
}

/// `real-multiwindow-focus` case: pre-flight requires `MultiWindow`,
/// then the body drives the two-window focus transfer — or reports
/// the honest mount/focus failure.
fn real_multiwindow_focus_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window_a = ctx.window;
    let window_b = ctx.window_b;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(multiwindow_focus_body(gui, window_a, window_b))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// case: real-os-input (AC1 — real OS pointer/keyboard injection)
// ---------------------------------------------------------------------

/// Maps an [`OsInputOutcome`] to its step verdict + detail — the
/// lane verdict vocabulary mirrored honestly (`Injected` is the only
/// pass-grade landing; `EnvironmentBlocked`/`NotRun`/`Unsupported`
/// stay distinct, never collapsed into a failure). `OsInputOutcome`
/// is `#[non_exhaustive]`: an unlisted variant maps to `not_run`,
/// never a neutral tag the verdict fold could promote to `Pass`.
fn os_outcome_tag(outcome: &OsInputOutcome) -> (&'static str, String) {
    match outcome {
        OsInputOutcome::Injected { detail, .. } => ("pass", detail.clone()),
        OsInputOutcome::Unsupported { reason } => ("unsupported", reason.clone()),
        OsInputOutcome::EnvironmentBlocked { detail } => ("environment_blocked", detail.clone()),
        OsInputOutcome::NotRun { reason } => ("not_run", reason.clone()),
        _ => (
            "not_run",
            "unlisted OsInputOutcome variant — injection effect cannot be proven".to_string(),
        ),
    }
}

/// Pushes one `observed.steps` row for an OS-input op outcome —
/// the verdict tag mirrors the lane vocabulary honestly.
fn push_os_step(steps: &mut Vec<Value>, name: &str, outcome: &OsInputOutcome) {
    let (tag, detail) = os_outcome_tag(outcome);
    steps.push(json!({ "step": name, "verdict": tag, "detail": detail }));
}

/// Runs the family-effect preflight (Issue #552) and pushes the
/// `os_preflight` step row with every per-family check. Returns
/// `false` when injection cannot take effect — the caller then
/// records the honest `environment_blocked`, never a fake pass.
fn os_input_preflight_effective(gui: &mut RealOsGuiTest, steps: &mut Vec<Value>) -> bool {
    let preflight = gui.os_input_preflight(PreflightScope::PointerAndKeyboard);
    let checks: Vec<Value> = preflight
        .checks
        .iter()
        .map(|check| {
            json!({
                "family": check.family,
                "effective": check.effective,
                "detail": check.detail,
            })
        })
        .collect();
    steps.push(json!({
        "step": "os_preflight",
        "verdict": if preflight.effective { "pass" } else { "environment_blocked" },
        "checks": checks,
    }));
    preflight.effective
}

/// Pushes one op call's result as a step row — `Err` is a contract
/// error and lands as `fail`.
fn push_op_result(
    steps: &mut Vec<Value>,
    name: &str,
    result: Result<OsInputOutcome, ScenarioError>,
) {
    match result {
        Ok(outcome) => push_os_step(steps, name, &outcome),
        Err(error) => steps.push(json!({
            "step": name,
            "verdict": "fail",
            "error": error.to_string(),
        })),
    }
}

/// Runs the real OS injection ops — pointer aim at `component`'s
/// center (logical bounds → physical pixels with cursor read-back)
/// first, then click down/up, and an unmodified `Tab` keystroke —
/// pushing one step row per op. `Injected` is the only pass-grade
/// landing; every other `OsInputOutcome` keeps its honest tag and a
/// contract error lands as `fail`.
///
/// The click ops are gated on the pointer move landing `Injected`:
/// the driver injects buttons at the *current* cursor position, so
/// when the aim cannot be proven the cursor stays wherever it was —
/// firing a click there would hit an uncontrolled screen target.
/// The skipped ops record `not_run`, never a fabricated pass. `Tab`
/// is keyboard input gated only on window focus, so it runs
/// regardless of the pointer leg.
fn push_injection_steps(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
    component: &ComponentKey,
    steps: &mut Vec<Value>,
) {
    let aimed = match gui.os_pointer_move_to(target, component, (0.5, 0.5)) {
        Ok(outcome) => {
            let injected = matches!(&outcome, OsInputOutcome::Injected { .. });
            push_os_step(steps, "pointer_move", &outcome);
            injected
        }
        Err(error) => {
            steps.push(json!({
                "step": "pointer_move",
                "verdict": "fail",
                "error": error.to_string(),
            }));
            false
        }
    };
    if aimed {
        push_op_result(steps, "mouse_down", gui.os_mouse_down(target));
        push_op_result(steps, "mouse_up", gui.os_mouse_up(target));
    } else {
        for name in ["mouse_down", "mouse_up"] {
            steps.push(json!({
                "step": name,
                "verdict": "not_run",
                "detail": "skipped — pointer aim did not inject; a click \
                           at the unverified cursor position would hit \
                           an uncontrolled target",
            }));
        }
    }
    push_op_result(steps, "key_tab", gui.os_press_key(target, OsKey::Tab));
}

/// Binds a real native slot so `plugin.editor` records painted
/// bounds (the dock panel paints no canvas, so `plugin.dock` can
/// never be an aim target), runs the four OS injection ops aimed at
/// that dock region, then tears the slot down — pushing every step
/// row. `Err` means the slot chain itself failed; op outcomes land
/// as step rows instead.
fn inject_into_bound_slot(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    target: &ScenarioTarget,
    steps: &mut Vec<Value>,
) -> Result<(), String> {
    let key = slot_key();
    let (slot, lease) = lease_real_slot(gui, window, view, steps)?;

    push_injection_steps(gui, target, &key, steps);

    // Success-path teardown — unbind → release lease → release
    // slot; notes never mask the case verdict.
    let notes = release_real_slot(gui, window, &key, slot, Some(lease));
    if notes.is_empty() {
        steps.push(json!({ "step": "release", "verdict": "pass" }));
    } else {
        steps.push(json!({
            "step": "release",
            "verdict": "note",
            "detail": notes.join("; "),
        }));
    }
    Ok(())
}

/// `real-os-input`: verifies real OS pointer/keyboard injection
/// reaches the focused real window — the AC1 "実 Window … 入力"
/// judgment at transport level. `os_input_preflight` must prove
/// *effect* (Issue #552) before any injection; every op's
/// `OsInputOutcome` is recorded verbatim. The dock panel paints no
/// canvas, so a real native slot is bound first and the pointer
/// aims at `plugin.editor`'s painted bounds (the actual dock
/// region). Pass requires the pointer move (with physical cursor
/// read-back), the click, and the `Tab` keystroke all `Injected`
/// while the window stays focused. The view has no component-level
/// input oracle, so semantic effect beyond injection+focus is
/// honestly out of scope — recorded in `detail`, never claimed.
fn os_input_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
) -> ScenarioOutcome {
    let mut steps = Vec::new();

    // Family-effect preflight — a `false` report means the session
    // cannot deliver effective injection; the honest verdict is
    // `NotRun` + `environment_blocked`, never a fake pass.
    if !os_input_preflight_effective(gui, &mut steps) {
        let mut outcome = not_run(
            "OS input injection preflight proved ineffective on this \
             session — pointer/keyboard events would not take effect",
        );
        outcome.observed = Some(json!({
            "observed": "environment_blocked",
            "steps": steps,
        }));
        return outcome;
    }

    // OS injection ops only reach the *observed focused* window —
    // focus it through the driver's own op first. A settle timeout
    // is an unmet precondition (`not_run` — the ops below record
    // their own `NotRun` on an unfocused window); a driver contract
    // error stays `fail`.
    let _ = gui.request_focus(window, true);
    match settle_until(gui, |g| g.window_focused(window), 120) {
        Ok(true) => steps.push(json!({
            "step": "window_focus_for_input",
            "verdict": "pass",
            "focused": true,
        })),
        Ok(false) => steps.push(json!({
            "step": "window_focus_for_input",
            "verdict": "not_run",
            "focused": false,
            "detail": "window never reported focused — injection ops \
                       will record their own NotRun",
        })),
        Err(error) => steps.push(json!({
            "step": "window_focus_for_input",
            "verdict": "fail",
            "focused": false,
            "error": error.to_string(),
        })),
    }

    let target = match gui.resolve_target(&TargetQuery::new(window, view)) {
        Ok(target) => target,
        Err(error) => {
            steps.push(json!({
                "step": "resolve_target",
                "verdict": "fail",
                "error": error.to_string(),
            }));
            let mut outcome = fail(format!("resolve_target: {error}"));
            outcome.observed = Some(json!({ "steps": steps }));
            return outcome;
        }
    };
    steps.push(json!({ "step": "resolve_target", "verdict": "pass" }));

    if let Err(detail) = inject_into_bound_slot(gui, window, view, &target, &mut steps) {
        let mut outcome = fail(detail);
        outcome.observed = Some(json!({ "steps": steps }));
        return outcome;
    }

    // Verdict aggregation — the worst honest landing wins:
    // environment_blocked → NotRun, unsupported → Unsupported,
    // not_run → NotRun, any contract error → Fail, all Injected →
    // Pass. `steps` rows already carry the per-op detail.
    let worst =
        steps
            .iter()
            .filter_map(|row| row["verdict"].as_str())
            .fold("pass", |acc, verdict| match (acc, verdict) {
                ("fail", _) | (_, "fail") => "fail",
                ("environment_blocked", _) | (_, "environment_blocked") => "environment_blocked",
                ("unsupported", _) | (_, "unsupported") => "unsupported",
                ("not_run", _) | (_, "not_run") => "not_run",
                _ => acc,
            });
    let mut observed = Map::from_iter([("steps".to_string(), json!(steps))]);
    if worst == "environment_blocked" {
        observed.insert("observed".to_string(), json!("environment_blocked"));
    }
    let mut outcome = match worst {
        "pass" => {
            let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
            outcome.detail = Some(
                "preflight proved injection effect; pointer move \
                 (cursor read-back), click, and Tab keystroke all \
                 Injected into the focused real OS window — transport- \
                 level input evidence; the dock view has no component- \
                 level input oracle, so semantic effect is not claimed"
                    .to_string(),
            );
            outcome
                .evidence
                .push("os-input:injected:real-window".to_string());
            outcome
        }
        "environment_blocked" => not_run(
            "an OS input op reported environment_blocked — injection \
             would not take effect on this session",
        ),
        "unsupported" => ScenarioOutcome::new(ScenarioVerdict::Unsupported),
        "not_run" => not_run(
            "an OS input op could not run (target unfocused, no painted \
             bounds, or run precondition unmet) — see steps",
        ),
        _ => fail("an OS input op hit a contract error — see steps"),
    };
    if worst == "unsupported" {
        outcome.detail =
            Some("OS input injection is unsupported on this platform/backend".to_string());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-os-input` case: pre-flight requires
/// `RealOsPointerOrKeyboard` (claimed only where the OS injection
/// backend exists), then the body runs the injection sequence — or
/// reports the honest environment/capability outcome.
fn real_os_input_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(os_input_body(gui, window, view))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// case: real-command-receipt (AC1 Command→Receipt link + AC4 receipts)
// ---------------------------------------------------------------------

/// The component key `real-command-receipt` drives on window D — the
/// `sv_fader_dock_fixture` walk key, a command-minting fader.
const RECEIPT_FADER_KEY: &str = "fader-ch1";

/// The receipt-expecting `Commit` minted for `gesture_id`, if the
/// drained intents carry one — the command→receipt correlation key
/// this case exists to prove. `expect_receipt` plus the gesture id
/// pin the match so a stray intent from another window's view can
/// never be mistaken for this command.
fn commit_for_gesture<'a>(
    intents: &'a [MintedIntent],
    gesture_id: &str,
) -> Option<&'a MintedIntent> {
    intents.iter().find(|minted| {
        minted.expect_receipt
            && matches!(
                &minted.intent,
                CommandIntent::Commit { gesture_id: g, .. } if g == gesture_id
            )
    })
}

/// The `control_id` a `Commit` intent carries — the binding id the
/// later `Notify` projection must name to reach the same binding.
fn commit_control_id(minted: &MintedIntent) -> Option<String> {
    match &minted.intent {
        CommandIntent::Commit { control_id, .. } => Some(control_id.clone()),
        _ => None,
    }
}

/// The command→receipt attempt on window D's fader view: two
/// `Begin → Preview → Commit` gestures mint receipt-expecting
/// intents, `result` events carrying the minted `command_id`s are
/// posted back through `post_event` — `applied` for the first
/// command (then an authoritative `Notify` projection), `result_err`
/// for the second — and the binding phases plus the decoded
/// [`CommandReceipt`]s are the verdict inputs. Receipts are decoded
/// with the same [`CommandReceipt::from_result`] `deliver_event`
/// runs, so a recorded receipt is exactly what the view applied —
/// never a hand-built stand-in. Collected receipts escape through
/// `receipts` even on the failure path: whatever the view accepted
/// is honest evidence.
#[expect(clippy::too_many_lines)]
fn command_receipt_body(
    gui: &mut RealOsGuiTest,
    window: Option<WindowId>,
    view: ViewInstanceId,
) -> ScenarioOutcome {
    let mut steps = Vec::new();
    let mut receipts = Vec::new();
    let key = ComponentKey(RECEIPT_FADER_KEY.to_string());
    let attempt = (|| -> Result<Value, String> {
        let window = window.ok_or_else(|| "fourth window id not recorded".to_string())?;
        let target = step(
            &mut steps,
            "resolve_target",
            gui.resolve_target(&TargetQuery::new(window, view).component(key.clone())),
            |_| Value::Null,
        )?;

        // -- command 1: commit → applied receipt → observed projection --
        let (intents, _snapshot) = step(
            &mut steps,
            "gesture_apply",
            parity_gesture_scenario(gui, &target, &key, "rc-apply", ValueInput::Plain(0.7)),
            |(intents, _)| json!({ "intents": intents.len() }),
        )?;
        let commit = commit_for_gesture(&intents, "rc-apply")
            .ok_or_else(|| "gesture_apply: no receipt-expecting Commit minted".to_string())?;
        let command_id = commit.command_id.clone();
        let control_id = commit_control_id(commit)
            .ok_or_else(|| "commit intent carried no control_id".to_string())?;
        steps.push(json!({
            "step": "commit_minted",
            "verdict": "pass",
            "command_id": command_id,
            "control_id": control_id,
        }));

        // The receipt the consumer gateway posts back — decoded by
        // the same `from_result` the view's `deliver_event` runs, so
        // the recorded receipt is exactly what the binding applies.
        let applied_event = Event::result_ok(
            command_id.clone(),
            json!({ "status": "applied", "revision": 1 }),
        );
        let applied_receipt = CommandReceipt::from_result(&applied_event)
            .ok_or_else(|| "applied result did not decode to a receipt".to_string())?;
        if applied_receipt.command_id != command_id {
            return Err("decoded receipt command_id diverged from the minted id".to_string());
        }
        receipts.push(applied_receipt);
        step(
            &mut steps,
            "post_applied_receipt",
            gui.post_event(&target, &applied_event),
            |()| json!({ "command_id": command_id }),
        )?;
        step(&mut steps, "settle_applied", gui.settle(), |()| Value::Null)?;
        let applied_snapshot = step(
            &mut steps,
            "observe_applied",
            gui.observe(&target, &key),
            component_snapshot_json,
        )?;
        if applied_snapshot.phase != CommandPhase::Applied {
            return Err(format!(
                "applied receipt did not settle the binding: phase {:?}",
                applied_snapshot.phase
            ));
        }
        steps.push(json!({ "step": "phase_applied", "verdict": "pass" }));

        // Authoritative projection through the same event path —
        // the receipt-routed binding must also accept state.
        let notify = Event::Notify {
            seq: 1,
            data: json!({
                "control_id": control_id,
                "revision": 2,
                "value": { "normalized": 0.7 },
            }),
        };
        step(
            &mut steps,
            "post_projection",
            gui.post_event(&target, &notify),
            |()| Value::Null,
        )?;
        step(&mut steps, "settle_projection", gui.settle(), |()| {
            Value::Null
        })?;
        let observed_snapshot = step(
            &mut steps,
            "observe_projection",
            gui.observe(&target, &key),
            component_snapshot_json,
        )?;
        if observed_snapshot.phase != CommandPhase::Observed || observed_snapshot.observed.is_none()
        {
            return Err(format!(
                "projection did not reach Observed: phase {:?}",
                observed_snapshot.phase
            ));
        }
        steps.push(json!({ "step": "phase_observed", "verdict": "pass" }));

        // -- command 2: commit → rejected receipt --
        let (intents2, _snapshot2) = step(
            &mut steps,
            "gesture_reject",
            parity_gesture_scenario(gui, &target, &key, "rc-reject", ValueInput::Plain(0.4)),
            |(intents, _)| json!({ "intents": intents.len() }),
        )?;
        let commit2 = commit_for_gesture(&intents2, "rc-reject")
            .ok_or_else(|| "gesture_reject: no receipt-expecting Commit minted".to_string())?;
        let command_id2 = commit2.command_id.clone();
        steps.push(json!({
            "step": "commit_minted_rejected",
            "verdict": "pass",
            "command_id": command_id2,
        }));
        let rejected_event = Event::result_err(
            command_id2.clone(),
            ErrorBody::new("command_rejected", "consumer refused the commit"),
        );
        let rejected_receipt = CommandReceipt::from_result(&rejected_event)
            .ok_or_else(|| "rejected result did not decode to a receipt".to_string())?;
        receipts.push(rejected_receipt);
        step(
            &mut steps,
            "post_rejected_receipt",
            gui.post_event(&target, &rejected_event),
            |()| json!({ "command_id": command_id2 }),
        )?;
        step(&mut steps, "settle_rejected", gui.settle(), |()| {
            Value::Null
        })?;
        let rejected_snapshot = step(
            &mut steps,
            "observe_rejected",
            gui.observe(&target, &key),
            component_snapshot_json,
        )?;
        if rejected_snapshot.phase != CommandPhase::Rejected {
            return Err(format!(
                "rejected receipt did not settle the binding: phase {:?}",
                rejected_snapshot.phase
            ));
        }
        steps.push(json!({ "step": "phase_rejected", "verdict": "pass" }));

        Ok(json!({
            "window": window.to_string(),
            "view": view.to_string(),
            "component": RECEIPT_FADER_KEY,
            "semantic_tree": Value::Object(semantic_tree_json(
                &mut *gui,
                window,
                view,
                &sv_fader_dock_fixture().spec,
            )),
        }))
    })();

    let mut outcome = steps_outcome(
        &steps,
        attempt,
        "real OS window hosted the fader fixture; Begin→Preview→Commit \
         minted receipt-expecting intents whose command_ids were \
         answered through post_event — applied settled Applied→Observed \
         and rejected settled Rejected, with the decoded receipts \
         recorded on the report",
        &["real-window:command-receipt:fader-ch1"],
    );
    outcome.receipts = receipts;
    outcome
}

/// `real-command-receipt`: the AC1 Command→Receipt link plus AC4
/// receipt population on a real OS window. Window D mounts the
/// command-minting `sv_fader_dock_fixture` view; semantic dispatch
/// mints receipt-expecting `Commit` intents, `result` events carrying
/// the minted `command_id`s return through `post_event`, and the
/// binding phases plus decoded [`CommandReceipt`]s prove the link —
/// the first command takes the applied→observed path, the second the
/// rejected path.
fn real_command_receipt_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window_d;
    let view = ctx.view_d;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(command_receipt_body(gui, window, view))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// cases: real-window-dpi / real-window-ime / real-window-close
// (AC1 — dpi/close flipped to real verdicts on the window-surface
// observation API; ime judges an OS-level IMM32 composition drive
// through the subclass-recorded `WM_IME_*` delivery oracle, #389)
// ---------------------------------------------------------------------

/// The DPI/geometry attempt: two `window_geometry` reads must
/// agree, the live physical client rect must be positive with a
/// finite positive scale factor, and the lifecycle log's latest
/// `Resized`/`ScaleFactorChanged` must agree within rounding slack
/// — the window-surface slice's observation contract turned into a
/// case verdict. No DPI-change path is driven: the driver exposes
/// no move/display-scale verb, so the case judges observation
/// consistency only and records that honestly.
fn dpi_body(gui: &mut RealOsGuiTest, window: WindowId) -> ScenarioOutcome {
    let mut steps = Vec::new();
    let attempt = (|| -> Result<Value, String> {
        // Flush pending drains first — the geometry reads and the
        // lifecycle log must describe the same instant.
        step(&mut steps, "settle", gui.settle(), |()| Value::Null)?;
        let first = step(
            &mut steps,
            "window_geometry_1",
            gui.window_geometry(window),
            geometry_json,
        )?;
        let second = step(
            &mut steps,
            "window_geometry_2",
            gui.window_geometry(window),
            geometry_json,
        )?;
        if first != second {
            return Err(format!(
                "window_geometry reads disagree: {first:?} vs {second:?}"
            ));
        }
        if first.width == 0 || first.height == 0 {
            return Err(format!(
                "window_geometry reported empty client rect {}x{}",
                first.width, first.height
            ));
        }
        if !(first.scale_factor.is_finite() && first.scale_factor > 0.0) {
            return Err(format!(
                "window_geometry reported invalid scale_factor {}",
                first.scale_factor
            ));
        }
        steps.push(json!({ "step": "geometry_stable", "verdict": "pass" }));

        let events = gui.window_events(window);
        let resized: Vec<(u32, u32)> = events
            .iter()
            .filter_map(|event| match event {
                WindowLifecycleEvent::Resized { width, height } => Some((*width, *height)),
                _ => None,
            })
            .collect();
        let Some((resized_w, resized_h)) = resized.last().copied() else {
            return Err("no physical Resized lifecycle record to cross-check".to_string());
        };
        // The lifecycle log and the live OS read describe the same
        // physical client area — the same ±2px rounding slack the
        // window-surface lifecycle test proved.
        let dw = i64::from(resized_w) - i64::from(first.width);
        let dh = i64::from(resized_h) - i64::from(first.height);
        if dw.abs() > 2 || dh.abs() > 2 {
            return Err(format!(
                "latest Resized {resized_w}x{resized_h} disagrees with live \
                 geometry {}x{} beyond rounding",
                first.width, first.height
            ));
        }
        let latest_scale = events.iter().rev().find_map(|event| match event {
            WindowLifecycleEvent::ScaleFactorChanged { factor } => Some(*factor),
            _ => None,
        });
        if let Some(factor) = latest_scale
            && (factor - first.scale_factor).abs() > 1e-6
        {
            return Err(format!(
                "latest ScaleFactorChanged {factor} disagrees with live \
                 scale_factor {}",
                first.scale_factor
            ));
        }
        steps.push(json!({ "step": "lifecycle_consistent", "verdict": "pass" }));

        // Window-identity digest — canonical geometry string hashed
        // with the crate's existing sha2 dep (AC4 window hash; no
        // lockfile change).
        let canonical = format!(
            "{window}|{},{},{},{}|{}",
            first.origin_x, first.origin_y, first.width, first.height, first.scale_factor
        );
        let digest = format!("{:x}", Sha256::digest(canonical.as_bytes()));
        Ok(json!({
            "window": window.to_string(),
            "geometry": geometry_json(&first),
            "geometry_stable_reads": 2,
            "resized_transitions": resized.len(),
            "latest_resized": {
                "width": resized_w,
                "height": resized_h,
            },
            "latest_scale_factor_changed": latest_scale,
            "window_geometry_sha256": digest,
            "dpi_change_driven": false,
            "lifecycle": lifecycle_summary(gui, window),
        }))
    })();

    steps_outcome(
        &steps,
        attempt,
        "live OS client geometry observed twice identically (origin, \
         physical px, scale factor) and consistent with the lifecycle \
         Resized/ScaleFactorChanged record within rounding slack — \
         DPI-change paths are not driven (no move/display-scale verb)",
        &["window:dpi:geometry:real-window"],
    )
}

/// `real-window-dpi`: live `window_geometry` (origin, physical
/// pixels, scale factor) observed twice and cross-checked against
/// the lifecycle `Resized`/`ScaleFactorChanged` record — the
/// window-surface slice's observation contract turned into a case
/// verdict. DPI *change* paths (mixed-monitor move) have no driver
/// verb and are honestly recorded as not driven.
fn real_window_dpi_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| Ok(dpi_body(gui, window)));
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

/// `real-window-ime` (Issue #389): `NativePluginDock` + `Ime` must
/// both be claimed for the body to run — the case needs the real
/// dock chain to produce the editor child HWND and the IMM32 backend
/// to drive it. The body attaches `test_editor` under the real
/// lease, probes IME presence on the caller thread, drives a real
/// composition + commit through `os_ime` (OS-level, never semantic
/// dispatch), and judges delivery through the subclass-recorded
/// `WM_IME_*` message log — the non-pixel oracle a real IME-aware
/// editor window would consume.
fn real_window_ime_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "OS-level IME composition + commit driven into \
                              the docked test_editor child HWND through \
                              IMM32 (SetFocus → ImmSetCompositionStringW → \
                              ImmNotifyIME(CPS_COMPLETE)); the caller-side \
                              subclass oracle observed the delivered \
                              WM_IME_STARTCOMPOSITION → \
                              WM_IME_COMPOSITION(GCS_RESULTSTR) → \
                              WM_IME_ENDCOMPOSITION sequence with committed \
                              text, the session stayed Attached, events \
                              [Attached{Docked}, Closed], and close \
                              convergence verified — no pixels",
                evidence: "ime:composition-delivered:real-editor",
            },
            observe_editor_ime_lifecycle,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// The composition text the case drives — hiragana exercises the
/// real IME pipeline (composition → conversion → commit). The
/// committed result is conversion-dependent (MS-IME may convert
/// `かな`), so the oracle asserts *delivery* — the `WM_IME_*`
/// sequence plus committed-text flow — never an exact codepoint
/// match.
const IME_PROBE_TEXT: &str = "かな";

/// Pump budget for the delivered-message drain — posted `WM_IME_*`
/// arrive synchronously with the drive, so this is only a safety
/// bound, not a wait-the-OS budget.
const IME_DRAIN_BUDGET: Duration = Duration::from_millis(500);

/// Retained-message bound — a pathological flood stays finite.
const IME_LOG_LIMIT: usize = 128;

/// Maps an [`OsImeOutcome`] to its step verdict tag — the lane
/// verdict vocabulary mirrored honestly (`Injected` is the only
/// drive-accepted landing; `EnvironmentBlocked`/`NotRun` stay
/// distinct, never collapsed into `fail`). `#[non_exhaustive]`
/// variants land as `not_run`, never a neutral tag.
fn ime_outcome_tag(outcome: &OsImeOutcome) -> (&'static str, String) {
    match outcome {
        OsImeOutcome::Injected { detail, .. } => ("pass", detail.clone()),
        OsImeOutcome::Unsupported { reason } => ("unsupported", reason.clone()),
        OsImeOutcome::EnvironmentBlocked { detail } => ("environment_blocked", detail.clone()),
        OsImeOutcome::NotRun { reason } => ("not_run", reason.clone()),
        _ => (
            "not_run",
            "unlisted OsImeOutcome variant — drive effect cannot be proven".to_string(),
        ),
    }
}

/// The `ime_delivery` step row's `delivery` payload — the analysed
/// flags plus every recorded message (name + params + app-side
/// string reads), self-describing for JSONL evidence.
fn delivery_json(delivery: &ImeDelivery) -> Value {
    json!({
        "observed": delivery.observed,
        "commit_confirmed": delivery.commit_confirmed(),
        "start_composition": delivery.start_composition,
        "result_composition": delivery.result_composition,
        "end_composition": delivery.end_composition,
        "committed_chars": delivery.committed_chars,
        "committed_text": delivery.committed_text,
        "result_text": delivery.result_text,
        "composition_text": delivery.composition_text,
        "messages": delivery
            .messages
            .iter()
            .map(|msg| json!({
                "name": os_ime::message_name(msg.message),
                "id": msg.message,
                "wparam": format!("{:#x}", msg.wparam),
                "lparam": format!("{:#x}", msg.lparam),
                "text": msg.text,
                "comp_str": msg.comp_str,
                "result_str": msg.result_str,
            }))
            .collect::<Vec<_>>(),
    })
}

/// `real-window-ime` post-open observation: child-HWND attach
/// contract → `os_ime::preflight` (IME installed/enabled on the
/// caller thread — `effective == false` is `environment_blocked`)
/// → `os_ime::drive_composition` on the docked `test_editor` child
/// HWND → `os_ime::collect_ime_messages` records which `WM_IME_*`/
/// `WM_CHAR` the OS actually delivered through a temporary
/// caller-side `GWLP_WNDPROC` subclass — the non-pixel delivery
/// oracle. An accepted drive whose delivered log lacks the commit
/// sequence is a contract failure (`Fail`), never `NotRun`; an
/// oracle that could not run at all leaves `effect_confirmed` false
/// on an otherwise-verified observation (accepted-but-unverifiable →
/// `NotRun`). Session state and close convergence run the unchanged
/// `[Attached{Docked}, Closed]` contract — an OS-level drive mints
/// no session events.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_ime_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);

    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    let mut effect_ok = true;
    // Whether extras stamp `observed: "environment_blocked"` — only
    // environmental causes (preflight ineffective, drive refused for
    // an environment reason); a plain unmet precondition (`NotRun`)
    // stays unmarked.
    let mut env_blocked = false;
    let mut delivery_extra: Option<Value> = None;
    let target = observation
        .children
        .iter()
        .find(|child| child.attach.parent_matches)
        .or_else(|| observation.children.first());
    if let Some(child) = target.filter(|_| observation.supported) {
        let preflight = os_ime::preflight(child.hwnd);
        steps.push(json!({
            "step": "ime_preflight",
            "verdict": if preflight.effective { "pass" } else { "environment_blocked" },
            "target_hwnd": child.hwnd,
            "checks": preflight
                .checks
                .iter()
                .map(|check| json!({
                    "family": check.family,
                    "effective": check.effective,
                    "detail": check.detail,
                }))
                .collect::<Vec<_>>(),
        }));
        if preflight.effective {
            // The tap wraps the drive — `WM_IME_*` arrive
            // synchronously into the child HWND's WndProc during the
            // IMM32 calls, so a post-drive oracle would miss the
            // envelope and only see queued `WM_CHAR`s.
            let (outcome, delivery) = os_ime::drive_composition_observed(
                child.hwnd,
                IME_PROBE_TEXT,
                IME_DRAIN_BUDGET,
                IME_LOG_LIMIT,
            );
            let (tag, detail) = ime_outcome_tag(&outcome);
            steps.push(json!({
                "step": "ime_drive",
                "verdict": tag,
                "detail": detail,
                "target_hwnd": child.hwnd,
                "text": IME_PROBE_TEXT,
            }));
            if delivery.observed {
                delivery_extra = Some(delivery_json(&delivery));
            }
            match outcome {
                OsImeOutcome::Injected { .. } => {
                    landing = OpLanding::Accepted;
                    if !delivery.observed {
                        steps.push(json!({
                            "step": "ime_delivery",
                            "verdict": "not_run",
                            "detail": "delivery oracle could not run (no \
                                       tap/pump on this thread) — the \
                                       accepted drive's effect is \
                                       unobservable",
                        }));
                    } else if delivery.commit_confirmed() {
                        effect_confirmed = true;
                        steps.push(json!({
                            "step": "ime_delivery",
                            "verdict": "pass",
                        }));
                    } else {
                        record_obs_fail(
                            steps,
                            &mut failure,
                            "ime_delivery",
                            format!(
                                "drive accepted but the delivered-message \
                                 log lacks the commit sequence \
                                 (start={}, result_composition={}, end={}, \
                                 committed_chars={}, result_text={:?})",
                                delivery.start_composition,
                                delivery.result_composition,
                                delivery.end_composition,
                                delivery.committed_chars,
                                delivery.result_text,
                            ),
                        );
                        effect_ok = false;
                    }
                }
                OsImeOutcome::EnvironmentBlocked { .. } => {
                    landing = OpLanding::Blocked;
                    env_blocked = true;
                }
                OsImeOutcome::NotRun { .. } => {
                    landing = OpLanding::Blocked;
                }
                _ => {
                    // `Unsupported`/`#[non_exhaustive]` landings: on
                    // Windows the IMM32 backend always exists, so an
                    // unlisted/impossible landing is fail-closed.
                    landing = OpLanding::Other;
                }
            }
        } else {
            landing = OpLanding::Blocked;
            env_blocked = true;
        }
    }

    // The OS-level drive mints no session events — the session must
    // stay `Attached` regardless of the drive landing.
    let mut state_ok = true;
    if landing != OpLanding::Other {
        let attached = sessions
            .session(session_id)
            .is_some_and(|session| matches!(session.state(), EditorSessionState::Attached { .. }));
        if attached {
            steps.push(json!({
                "step": "session_state_after_op",
                "verdict": "pass",
                "state": "Attached",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_op",
                "session did not stay Attached after the IME drive",
            );
            state_ok = false;
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    let mut extras = child_extras(container, &observation, &rendered);
    extras.insert("ime_text".to_string(), json!(IME_PROBE_TEXT));
    if let Some(delivery) = delivery_extra {
        extras.insert("ime_delivery".to_string(), delivery);
    }
    if env_blocked {
        extras.insert("observed".to_string(), json!("environment_blocked"));
    }
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(extras),
    }
}

/// Bounded wait for `window`'s lifecycle `event` count to reach
/// `expected` — pushes the observation step row and returns the
/// halt detail on timeout or driver error. `>=` (not `==`): the
/// final `close_sequence` assertion is the exact-count check;
/// the wait only proves the transition landed.
fn wait_event_count(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
    event: WindowLifecycleEvent,
    expected: usize,
    name: &str,
) -> Result<(), String> {
    let seen = settle_until(
        gui,
        |g| lifecycle_event_count(g, window, event) >= expected,
        40,
    )
    .map_err(|error| error.to_string())?;
    if seen {
        steps.push(json!({ "step": name, "verdict": "pass" }));
        Ok(())
    } else {
        steps.push(json!({
            "step": name,
            "verdict": "fail",
            "error": format!("lifecycle event count {expected} not observed"),
        }));
        Err(format!(
            "{name}: lifecycle event count {expected} not observed"
        ))
    }
}

/// Bounded wait asserting `window`'s lifecycle `event` count stays
/// at zero — the veto/defer survival proof: a
/// wrongly-approved close lands `Destroyed` within a few drains,
/// so a short budget that sees none is the evidence (same shape as
/// the window-surface lifecycle test).
fn assert_event_absent(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
    event: WindowLifecycleEvent,
    name: &str,
) -> Result<(), String> {
    let appeared = settle_until(gui, |g| lifecycle_event_count(g, window, event) >= 1, 8)
        .map_err(|error| error.to_string())?;
    if appeared || !gui.windows().contains(&window) {
        steps.push(json!({
            "step": name,
            "verdict": "fail",
            "error": "window destroyed despite the armed decision",
        }));
        return Err(format!("{name}: window destroyed despite armed decision"));
    }
    steps.push(json!({ "step": name, "verdict": "pass" }));
    Ok(())
}

/// The armed-Veto leg: `CloseRequested` observed, the window
/// survives — the armed decision is consumed inside the
/// synchronous close-request flush.
fn close_veto_leg(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
) -> Result<(), String> {
    gui.arm_close_response(window, CloseDecision::Veto);
    step(
        steps,
        "request_close_veto",
        gui.request_close(window),
        |()| Value::Null,
    )?;
    wait_event_count(
        gui,
        steps,
        window,
        WindowLifecycleEvent::CloseRequested,
        1,
        "close_requested_veto",
    )?;
    assert_event_absent(
        gui,
        steps,
        window,
        WindowLifecycleEvent::Destroyed,
        "veto_survived",
    )
}

/// The armed-Defer leg: a second `CloseRequested` is observed and
/// the window stays open close-pending.
fn close_defer_leg(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
) -> Result<(), String> {
    gui.arm_close_response(window, CloseDecision::Defer);
    step(
        steps,
        "request_close_defer",
        gui.request_close(window),
        |()| Value::Null,
    )?;
    wait_event_count(
        gui,
        steps,
        window,
        WindowLifecycleEvent::CloseRequested,
        2,
        "close_requested_defer",
    )?;
    assert_event_absent(
        gui,
        steps,
        window,
        WindowLifecycleEvent::Destroyed,
        "defer_pending",
    )
}

/// The deferred-approve leg plus terminal-retirement probes: the
/// pending close is answered through `respond_close`, the window
/// is destroyed, and the retired id answers honest errors only.
fn close_approve_retire_leg(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
) -> Result<(), String> {
    step(
        steps,
        "respond_close_approve",
        gui.respond_close(window, CloseDecision::Approve),
        |()| Value::Null,
    )?;
    wait_event_count(
        gui,
        steps,
        window,
        WindowLifecycleEvent::Destroyed,
        1,
        "destroyed",
    )?;
    if gui.windows().contains(&window) {
        return Err("approve: window still listed after Destroyed".to_string());
    }
    steps.push(json!({ "step": "destroyed", "verdict": "pass" }));

    // Terminal retirement — the destroyed id is dead: a further
    // close request is an honest no-op, `respond_close` and
    // `window_geometry` are defined errors, and no
    // `CloseRequested` may follow `Destroyed` in its log.
    step(
        steps,
        "request_close_retired",
        gui.request_close(window),
        |()| Value::Null,
    )?;
    gui.settle().map_err(|error| error.to_string())?;
    let events = gui.window_events(window);
    if events
        .iter()
        .skip_while(|event| **event != WindowLifecycleEvent::Destroyed)
        .any(|event| matches!(event, WindowLifecycleEvent::CloseRequested))
    {
        return Err("retired: CloseRequested observed after Destroyed".to_string());
    }
    if gui.respond_close(window, CloseDecision::Approve).is_ok() {
        steps.push(json!({
            "step": "respond_close_retired",
            "verdict": "fail",
            "error": "respond_close succeeded on a destroyed window",
        }));
        return Err("retired: respond_close on destroyed window must fail".to_string());
    }
    steps.push(json!({ "step": "respond_close_retired", "verdict": "pass" }));
    if gui.window_geometry(window).is_ok() {
        steps.push(json!({
            "step": "geometry_retired",
            "verdict": "fail",
            "error": "window_geometry succeeded on a destroyed window",
        }));
        return Err("retired: window_geometry on destroyed window must fail".to_string());
    }
    steps.push(json!({ "step": "geometry_retired", "verdict": "pass" }));
    Ok(())
}

/// The unanswered-default leg: a `request_close` with no armed
/// decision takes the driver's `Approve` default and destroys the
/// window.
fn close_default_leg(
    gui: &mut RealOsGuiTest,
    steps: &mut Vec<Value>,
    window: WindowId,
) -> Result<(), String> {
    step(
        steps,
        "request_close_default",
        gui.request_close(window),
        |()| Value::Null,
    )?;
    wait_event_count(
        gui,
        steps,
        window,
        WindowLifecycleEvent::CloseRequested,
        1,
        "close_requested_default",
    )?;
    wait_event_count(
        gui,
        steps,
        window,
        WindowLifecycleEvent::Destroyed,
        1,
        "destroyed_default",
    )
}

/// The close-case attempt: drives every close-decision route on
/// the two target windows — `window_b` takes armed `Veto`,
/// armed `Defer`, `respond_close(Approve)`, and terminal-retirement
/// probes; `window_c` takes the unanswered default `Approve`.
/// `window_a` and every other non-target window stay alive (the
/// GPUI platform loop exits when its last window closes) and must
/// observe no close lifecycle. Returns the observation extras on
/// success — the same sequence shape the window-surface lifecycle
/// test proved on real windows.
#[expect(clippy::too_many_lines)]
fn close_body(
    gui: &mut RealOsGuiTest,
    window_a: WindowId,
    window_b: Option<WindowId>,
    window_c: Option<WindowId>,
) -> ScenarioOutcome {
    let mut steps = Vec::new();
    let windows = gui.windows();
    steps.push(json!({
        "step": "window_count",
        "verdict": if windows.len() >= 3 { "pass" } else { "fail" },
        "count": windows.len(),
        "windows": windows.iter().map(ToString::to_string).collect::<Vec<_>>(),
    }));

    let attempt = (|| -> Result<Value, String> {
        if windows.len() < 3 {
            return Err("session mounted fewer than 3 windows".to_string());
        }
        let wb = window_b.ok_or_else(|| "second window id not recorded".to_string())?;
        let wc = window_c.ok_or_else(|| "third window id not recorded".to_string())?;
        for window in [window_a, wb, wc] {
            if !windows.contains(&window) {
                return Err(format!("mounted window {window} missing from windows()"));
            }
        }

        // Honest-error probe: answering a close that was never
        // requested is a defined refusal, not a silent no-op.
        match gui.respond_close(wb, CloseDecision::Approve) {
            Ok(()) => {
                steps.push(json!({
                    "step": "respond_close_without_pending",
                    "verdict": "fail",
                    "error": "respond_close succeeded with no pending close",
                }));
                return Err("respond_close without a pending close must fail".to_string());
            }
            Err(error) => steps.push(json!({
                "step": "respond_close_without_pending",
                "verdict": "pass",
                "detail": error.to_string(),
            })),
        }

        close_veto_leg(gui, &mut steps, wb)?;
        close_defer_leg(gui, &mut steps, wb)?;
        close_approve_retire_leg(gui, &mut steps, wb)?;
        close_default_leg(gui, &mut steps, wc)?;

        // Terminal state — every non-target window survives (the
        // sentinel plus any fixture windows later cases still
        // need); no survivor's log may carry close lifecycle, and
        // B/C logs must end at Destroyed with the expected close
        // subsequence.
        let survivors: Vec<WindowId> = windows
            .iter()
            .copied()
            .filter(|window| *window != wb && *window != wc)
            .collect();
        let remaining = gui.windows();
        if remaining != survivors {
            return Err(format!(
                "expected non-target windows {survivors:?} to remain, got {remaining:?}"
            ));
        }
        steps.push(json!({
            "step": "survivors_only",
            "verdict": "pass",
            "windows": remaining.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }));
        for survivor in &survivors {
            let survivor_events = gui.window_events(*survivor);
            if survivor_events.contains(&WindowLifecycleEvent::CloseRequested)
                || survivor_events.contains(&WindowLifecycleEvent::Destroyed)
            {
                return Err(format!(
                    "non-target window {survivor} observed close lifecycle"
                ));
            }
        }
        steps.push(json!({ "step": "survivors_isolated", "verdict": "pass" }));
        let b_sequence = close_sequence(gui, wb);
        if b_sequence.as_slice() != ["close_requested", "close_requested", "destroyed"] {
            return Err(format!("window B close sequence {b_sequence:?} unexpected"));
        }
        let c_sequence = close_sequence(gui, wc);
        if c_sequence.as_slice() != ["close_requested", "destroyed"] {
            return Err(format!("window C close sequence {c_sequence:?} unexpected"));
        }
        steps.push(json!({
            "step": "close_sequences",
            "verdict": "pass",
            "window_b": b_sequence.as_slice(),
            "window_c": c_sequence.as_slice(),
        }));

        Ok(json!({
            "window_a": window_a.to_string(),
            "window_b": wb.to_string(),
            "window_c": wc.to_string(),
            "windows_after": remaining.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "close_sequence_b": b_sequence,
            "close_sequence_c": c_sequence,
            "lifecycle_a": lifecycle_summary(gui, window_a),
            "lifecycle_b": lifecycle_summary(gui, wb),
            "lifecycle_c": lifecycle_summary(gui, wc),
        }))
    })();

    steps_outcome(
        &steps,
        attempt,
        "three real OS windows; window B drove armed Veto → armed \
         Defer → respond_close(Approve) → Destroyed plus terminal-\
         retirement probes, window C drove the unanswered default \
         Approve → Destroyed, every non-target window observed no \
         close lifecycle and survived",
        &["window:close:lifecycle:real-window"],
    )
}

/// `real-window-close`: drives the full close-decision matrix on
/// the two target windows — window B takes armed `Veto`,
/// armed `Defer`, `respond_close(Approve)`, and terminal-retirement
/// probes; window C takes the unanswered default `Approve`. Every
/// non-target window (sentinel A plus the command-receipt fader
/// window D) survives untouched.
fn real_window_close_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window_a = ctx.window;
    let window_b = ctx.window_b;
    let window_c = ctx.window_c;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(close_body(gui, window_a, window_b, window_c))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// AC3 non-pixel editor op cases (resize / re-dock)
// ---------------------------------------------------------------------

/// How the attempted editor op landed through the production ops
/// adapter — the case body's verdict input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpLanding {
    /// The op returned the defined `EditorOpError::Unsupported`.
    Refused,
    /// The op returned `Ok` — an `effect_confirmed` observation then
    /// gates `Pass`; without it the honest verdict stays `NotRun`.
    Accepted,
    /// The OS-level drive could not run to an observable effect —
    /// the environment blocked it (no IME, refused composition) or a
    /// run precondition was unmet. Maps to `NotRun`; the
    /// `environment_blocked` marker rides in `extras` when the cause
    /// is environmental.
    Blocked,
    /// Any other landing — a contract error or a vanished session;
    /// `EditorOpVerification::failure` carries the detail.
    Other,
}

/// Post-open observation for the non-pixel editor-op cases
/// (`real-editor-resize`, `real-editor-redock`,
/// `real-editor-visibility`): the same child-HWND attach contract as
/// `real-editor-attach`, plus the op attempt's honest landing — the
/// defined `Unsupported` refusal, an accepted op whose OS-level
/// effect oracle either confirmed the change (`Pass`) or stayed
/// unobservable (`NotRun`), or a real failure. An accepted op whose
/// effect oracle observed a *mismatch* is a contract failure
/// (`verified == false`), never demoted to `NotRun`.
struct EditorOpVerification {
    /// `false` off-Windows — the OS observation half then reports
    /// `Unsupported`, never a fabricated pass.
    supported: bool,
    /// How the attempted op landed.
    landing: OpLanding,
    /// The op's OS-observable effect was confirmed: child-HWND
    /// geometry for `set_size`, the hide→destroy/show→recreate cycle
    /// for `set_visibility`, the attach-generation advance for
    /// `reattach`.
    effect_confirmed: bool,
    /// Every contract check agreed (attach children, session state
    /// after the op, close/detach convergence, expected events).
    verified: bool,
    /// First violated check (`name: detail`) for the `Fail` detail.
    failure: Option<String>,
    /// `observed` extras — container/child HWND ids, thread ids,
    /// drained events.
    extras: Value,
}

/// Verdict identity for an editor-op case — the `Pass` detail and
/// evidence tag `editor_op_body` reports when the op's effect oracle
/// confirmed the change (the refusal/`NotRun`/`Fail` arms keep their
/// own generic wording).
struct EditorOpIdentity {
    /// `Pass` detail — names the op, the oracle, and the contract.
    pass_detail: &'static str,
    /// Evidence tag pushed on `Pass`.
    evidence: &'static str,
}

/// The fixture's attach-generation title prefix — every direct
/// child the editor owns stamps `rvf-test-editor-attach-{n}` and
/// appends the verb event log after the `|`. Shared by both
/// fixtures; popup surfaces use their own title prefixes.
const EDITOR_TITLE_PREFIX: &str = "rvf-test-editor-attach-";

/// The editor child's HWND inside an observation — the direct child
/// stamped with the attach-generation title. `None` when no child
/// carries the marker (the attach checks already recorded it).
fn editor_child_hwnd(observation: &ChildWindowObservation) -> Option<u64> {
    observation
        .children
        .iter()
        .find(|child| child.title.starts_with(EDITOR_TITLE_PREFIX))
        .map(|child| child.hwnd)
}

/// The observation restricted to the container's DIRECT children —
/// a `ChildWindow`-kind popup enumerates as a `parent_matches ==
/// false` descendant (its parent is the editor child), so while one
/// exists the attach contract and the title event-log check must
/// run against the attach children only; the popup gets its own
/// descendant oracle.
fn direct_children_view(observation: &ChildWindowObservation) -> ChildWindowObservation {
    ChildWindowObservation {
        children: observation
            .children
            .iter()
            .filter(|child| child.attach.parent_matches)
            .cloned()
            .collect(),
        caller_thread: observation.caller_thread,
        container_thread: observation.container_thread,
        supported: observation.supported,
    }
}

/// Phase-1 child-HWND attach observation shared by the editor-op
/// cases — identical contract to `observe_editor_child_lifecycle`'s
/// first phase: enumerate the container's children while attached
/// and run `check_attached_children` where an HWND concept exists.
/// Returns the observation plus whether every check agreed.
fn observe_attached_children(
    container: Option<u64>,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (ChildWindowObservation, bool) {
    let observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };
    let attach_ok = if observation.supported {
        check_attached_children(&observation, container, steps, failure)
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };
    (observation, attach_ok)
}

/// [`observe_attached_children`] with the contract checks applied
/// to the container's direct children only — the variant the
/// verb-driven cases re-run while a `ChildWindow`-kind popup exists
/// (the grandchild's `parent_matches == false` would otherwise trip
/// `child_contract`, and its own title would trip the event-log
/// suffix check). Returns the full observation plus the check
/// result; callers rebuild [`direct_children_view`] for the title
/// and descendant oracles.
fn observe_direct_children(
    container: Option<u64>,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (ChildWindowObservation, bool) {
    let observation = match container {
        Some(token) => oschild::observe(token),
        None => oschild::empty(),
    };
    let attach_ok = if observation.supported {
        check_attached_children(
            &direct_children_view(&observation),
            container,
            steps,
            failure,
        )
    } else {
        steps.push(json!({
            "step": "child_hwnd_observation",
            "verdict": "unsupported",
            "detail": "OS child-HWND observation is Windows-only — an \
                       accepted open cannot be verified off-Windows",
        }));
        false
    };
    (observation, attach_ok)
}

/// `real-editor-resize` post-open observation: child-HWND attach
/// contract → `session.set_size(800×600)` through the production
/// `InProcessEditorOps` redeeming against the real slot ledger →
/// the child HWND's `GetWindowRect` must report the requested size
/// (the fixture's `onSize` resizes its own window — the host only
/// reports the size) → the session must stay `Attached` (a refused
/// `set_size` is non-fatal by contract) → close convergence with
/// the unchanged `[Attached{Docked}, Closed]` event sequence. No
/// pixel capture — the oracle is child-window geometry, never
/// pixels.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_resize_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    /// The size the case requests — distinct from whatever geometry
    /// the attach produced so the oracle can tell "took effect"
    /// from "never moved".
    const REQUESTED: EditorSize = EditorSize {
        width: 800.0,
        height: 600.0,
    };
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);

    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    // An accepted op whose geometry oracle observed a mismatch is a
    // contract failure — tracked separately so `verified` (and thus
    // the `Fail` verdict) sees it.
    let mut effect_ok = true;
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.set_size(&mut ops, REQUESTED)
    }) {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": "editor_resize",
                "verdict": "unsupported",
                "detail": "session.set_size → InProcessEditorOps::set_size \
                           → HostCommand::SetGuiSize → the plugin declined \
                           resize (canResize) — the defined \
                           EditorOpError::Unsupported",
            }));
            landing = OpLanding::Refused;
        }
        Some(Ok(())) => {
            steps.push(json!({
                "step": "editor_resize",
                "verdict": "pass",
                "detail": "set_size accepted — verifying the child HWND \
                           geometry took the requested size",
                "requested": {
                    "width": REQUESTED.width,
                    "height": REQUESTED.height,
                },
            }));
            landing = OpLanding::Accepted;
            // Effect oracle — re-enumerate while attached: the child
            // contract must still hold AND every child's
            // `GetWindowRect` must report the requested size. An
            // accepted op whose geometry did not move is a contract
            // failure, never a `NotRun`.
            if observation.supported {
                let (resized, resized_ok) =
                    observe_attached_children(container, steps, &mut failure);
                attach_ok = attach_ok && resized_ok;
                let mismatches: Vec<String> = resized
                    .children
                    .iter()
                    .enumerate()
                    .filter(|(_, child)| {
                        f64::from(child.width) != REQUESTED.width
                            || f64::from(child.height) != REQUESTED.height
                    })
                    .map(|(index, child)| {
                        format!(
                            "child[{index}] hwnd={:#x}: {}x{} != {}x{}",
                            child.hwnd,
                            child.width,
                            child.height,
                            REQUESTED.width,
                            REQUESTED.height,
                        )
                    })
                    .collect();
                if resized.children.is_empty() {
                    // `child_enumerated`/`child_contract` already
                    // recorded the failure.
                    effect_ok = false;
                } else if mismatches.is_empty() {
                    effect_confirmed = true;
                    steps.push(json!({
                        "step": "editor_resize_effect",
                        "verdict": "pass",
                        "children": resized
                            .children
                            .iter()
                            .map(|child| json!({
                                "hwnd": child.hwnd,
                                "width": child.width,
                                "height": child.height,
                                "title": child.title,
                            }))
                            .collect::<Vec<_>>(),
                    }));
                } else {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_resize_effect",
                        format!(
                            "accepted set_size but child HWND geometry did \
                             not take {}x{}: {}",
                            REQUESTED.width,
                            REQUESTED.height,
                            mismatches.join("; "),
                        ),
                    );
                    effect_ok = false;
                }
                observation = resized;
            }
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, "editor_resize", error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_resize",
                "editor session vanished before set_size",
            );
        }
    }

    // Non-fatal contract: an accepted or refused `set_size` leaves
    // the session `Attached` — any other landing is a violation.
    let mut state_ok = true;
    if landing != OpLanding::Other {
        let attached = sessions
            .session(session_id)
            .is_some_and(|session| matches!(session.state(), EditorSessionState::Attached { .. }));
        if attached {
            steps.push(json!({
                "step": "session_state_after_op",
                "verdict": "pass",
                "state": "Attached",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_op",
                "session did not stay Attached after set_size",
            );
            state_ok = false;
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// Drained-event contract for the re-dock lifecycle — the refused
/// path must produce exactly `[Attached{Docked}, Detached,
/// Failed{Unsupported}, Closed]`; an accepted re-attach produces
/// `[Attached{Docked}, Detached, Reattached{Docked}, Closed]`.
/// Anything else is a contract surprise, never a pass.
fn check_redock_events(
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    refused: bool,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (bool, Vec<String>) {
    let expected: &[EditorSessionEvent] = if refused {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Detached,
            EditorSessionEvent::Failed {
                cause: SessionFailCause::Unsupported,
            },
            EditorSessionEvent::Closed,
        ]
    } else {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Detached,
            EditorSessionEvent::Reattached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Closed,
        ]
    };
    check_session_converged(sessions, session_id, steps, failure, expected)
}

/// `real-editor-redock` post-open observation: child-HWND attach
/// contract → `session.reattach` under the same live lease through
/// the production `InProcessEditorOps` redeeming against the real
/// slot ledger → the pre-reattach child HWNDs must be dead
/// (`removed()` → `DestroyWindow`) and the re-observed child
/// contract must hold under a new attach generation (the fixture
/// stamps `rvf-test-editor-attach-{n}` into the window text — an
/// HWND value alone can be reused) → `close` → `IsWindow(child) ==
/// 0` → the re-dock event sequence (`[Attached{Docked}, Detached,
/// Reattached{Docked}, Closed]` accepted / `Failed{Unsupported}`
/// refused). No pixel capture — the oracle is session events +
/// HWND contract + attach generation + session state.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_redock_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (pre_observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);
    // Pre-reattach child identities — the recreation oracle: every
    // recorded child must die (`removed()` → `DestroyWindow`) and
    // the post-reattach generation must carry a new attach title.
    let pre_children: Vec<(u64, String)> = pre_observation
        .children
        .iter()
        .map(|child| (child.hwnd, child.title.clone()))
        .collect();
    let mut observation = pre_observation;

    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    // An accepted re-dock whose recreation oracle observed a
    // mismatch is a contract failure — tracked separately so
    // `verified` (and thus the `Fail` verdict) sees it.
    let mut effect_ok = true;
    let mut state_ok = true;
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.reattach(&mut ops, &ParentSlotLease::new(lease_raw))
    }) {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": "editor_redock",
                "verdict": "unsupported",
                "detail": "session.reattach → InProcessEditorOps::reattach \
                           → HostCommand::SetGuiParent → the plugin \
                           declined re-parent — the defined \
                           EditorOpError::Unsupported; the session lands \
                           Failed per contract",
            }));
            landing = OpLanding::Refused;
            // Contract: a refused re-attach lands `Failed`, never
            // silently `Attached`.
            if session_failed_unsupported(sessions, session_id) {
                steps.push(json!({
                    "step": "session_state_after_op",
                    "verdict": "pass",
                    "state": "Failed{Unsupported}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_op",
                    "refused reattach did not land Failed{Unsupported}",
                );
                state_ok = false;
            }
        }
        Some(Ok(())) => {
            steps.push(json!({
                "step": "editor_redock",
                "verdict": "pass",
                "detail": "reattach accepted — verifying the old child \
                           HWNDs died and a new attach generation lives \
                           under the container",
            }));
            landing = OpLanding::Accepted;
            // Contract: an accepted re-dock lands `Attached` again.
            let attached = sessions
                .session(session_id)
                .is_some_and(|session| {
                    matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
                });
            if attached {
                steps.push(json!({
                    "step": "session_state_after_op",
                    "verdict": "pass",
                    "state": "Attached{Docked}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_op",
                    "accepted reattach did not land Attached{Docked}",
                );
                state_ok = false;
            }
            // Effect oracle — only meaningful where HWNDs exist.
            if observation.supported {
                // Half 1 — every pre-reattach child must be dead:
                // `set_gui_parent` ran `removed()` → `DestroyWindow`.
                let survivors: Vec<String> = pre_children
                    .iter()
                    .filter(|(hwnd, _)| oschild::is_alive(*hwnd))
                    .map(|(hwnd, _)| format!("hwnd={hwnd:#x}"))
                    .collect();
                // Half 2 — the child contract must hold again under
                // the container, on a new attach generation.
                let (reattached, reattached_ok) =
                    observe_attached_children(container, steps, &mut failure);
                attach_ok = attach_ok && reattached_ok;
                let pre_titles: Vec<&str> = pre_children
                    .iter()
                    .map(|(_, title)| title.as_str())
                    .collect();
                let generation_advanced = !reattached.children.is_empty()
                    && reattached.children.iter().all(|child| {
                        !child.title.is_empty()
                            && pre_titles.iter().all(|title| *title != child.title)
                    });
                if survivors.is_empty() && !reattached.children.is_empty() && generation_advanced {
                    effect_confirmed = true;
                    steps.push(json!({
                        "step": "editor_redock_effect",
                        "verdict": "pass",
                        "detail": "pre-reattach children destroyed; new \
                                   attach generation observed under the \
                                   container",
                        "pre_titles": pre_children
                            .iter()
                            .map(|(_, title)| title.clone())
                            .collect::<Vec<_>>(),
                        "post_titles": reattached
                            .children
                            .iter()
                            .map(|child| child.title.clone())
                            .collect::<Vec<_>>(),
                    }));
                } else {
                    let mut problems = Vec::new();
                    if !survivors.is_empty() {
                        problems.push(format!(
                            "pre-reattach child HWND(s) still alive: {}",
                            survivors.join(", ")
                        ));
                    }
                    if reattached.children.is_empty() {
                        problems.push("no child re-appeared under the container".to_string());
                    } else if !generation_advanced {
                        problems.push(
                            "post-reattach children carry no new attach \
                             generation title"
                                .to_string(),
                        );
                    }
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_redock_effect",
                        format!(
                            "accepted reattach without a verified \
                                 detach/reattach cycle: {}",
                            problems.join("; ")
                        ),
                    );
                    effect_ok = false;
                }
                observation = reattached;
            }
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, "editor_redock", error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_redock",
                "editor session vanished before reattach",
            );
        }
    }

    // Convergence — close (production `close_gui` → `removed()` →
    // `DestroyWindow`), post-detach `IsWindow(child) == 0`, and the
    // re-dock-specific event sequence.
    let close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);
    let detach_ok =
        !observation.supported || check_detached_children(&mut observation, steps, &mut failure);
    let (events_ok, rendered) = check_redock_events(
        sessions,
        session_id,
        landing == OpLanding::Refused,
        steps,
        &mut failure,
    );
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && events_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

// ---------------------------------------------------------------------
// AC3 non-pixel editor op cases (input / focus)
// ---------------------------------------------------------------------

/// The fixture event-log suffix check shared by the verb and popup
/// observations — every re-enumerated child HWND title must end
/// with `expected` (`rvf-test-editor-attach-{n}|{tokens}`). `None`
/// when there is nothing to judge (the `child_enumerated`/
/// `child_contract` rows already recorded that failure);
/// `Some(false)` records a fail row on a mismatch.
fn title_log_check(
    observation: &ChildWindowObservation,
    expected: &str,
    step: &str,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> Option<bool> {
    if observation.children.is_empty() {
        return None;
    }
    let mismatches: Vec<String> = observation
        .children
        .iter()
        .enumerate()
        .filter(|(_, child)| !child.title.ends_with(expected))
        .map(|(index, child)| {
            format!(
                "child[{index}] hwnd={:#x} title={child:?}",
                child.hwnd,
                child = child.title,
            )
        })
        .collect();
    if mismatches.is_empty() {
        steps.push(json!({
            "step": step,
            "verdict": "pass",
            "children": observation
                .children
                .iter()
                .map(|child| json!({
                    "hwnd": child.hwnd,
                    "title": child.title,
                }))
                .collect::<Vec<_>>(),
        }));
        Some(true)
    } else {
        record_obs_fail(
            steps,
            failure,
            step,
            format!(
                "accepted verb but no child HWND title carries the event \
                 log {expected:?}: {}",
                mismatches.join("; "),
            ),
        );
        Some(false)
    }
}

/// How one session verb landed through `real_editor_ops` — the
/// leg-level classification the multi-verb observers fold into the
/// case's `OpLanding`.
#[derive(Debug)]
enum VerbDrive {
    /// `Ok(())` — the plugin accepted the verb.
    Ok,
    /// `Err(Ops(EditorOpError::Unsupported))` — the defined refusal.
    Refused,
    /// `Err(Ops(_))` — the plugin declined or an adapter-side
    /// precondition failed; carries which `EditorOpError` landed.
    Declined(EditorOpError),
    /// `Err(_)` — a non-`Ops` session error (contract violation).
    Failed(EditorSessionError),
    /// `sessions.session_mut` returned `None`.
    Missing,
}

/// Cumulative event-log suffixes after each focus leg — `{set_focus
/// true, set_focus false, target Editor, target Element{7}, target
/// HostWindow, set_focus false}`. Both fixtures stamp `f:{0|1}` on
/// every `onFocus`/`apply_focus` notification (the shared grammar),
/// so the `HostWindow` leg appends `f:0` identically on both ABIs.
const FOCUS_SUFFIXES: [&str; 6] = [
    "|f:1",
    "|f:1,f:0",
    "|f:1,f:0,f:1",
    "|f:1,f:0,f:1,fe:7:1",
    "|f:1,f:0,f:1,fe:7:1,f:0",
    "|f:1,f:0,f:1,fe:7:1,f:0,f:0",
];

/// ABI-parametrized fixture vocabulary for the verb-driven editor
/// op observers — both fixtures share the event-log grammar
/// (`rvf-test-editor-attach-{n}|{ev},{ev},…`) but differ on window
/// class and popup token/title vocabulary.
struct EditorAbi {
    /// The window class the fixture registers its popup surfaces
    /// under (`RuviformTestEditor` / `RuviformClapTestEditor` — the
    /// CLAP fixture uses a distinct class so both cdylibs coexist in
    /// one host process).
    popup_class: &'static str,
    /// `ChildWindow`-kind popup title prefix —
    /// `rvf-test-editor-child-` (VST3 `co:`/`cc:` surface) /
    /// `rvf-test-editor-popup-` (CLAP shares the popup title for
    /// both kinds).
    child_popup_title_prefix: &'static str,
    /// Cumulative event-log suffixes after each popup leg —
    /// `{Dialog open, Dialog close, ChildWindow open, ChildWindow
    /// close}`. VST3 tokens are per-kind seq'd (`po:1`/`pc:1`/
    /// `co:1`/`cc:1`); CLAP's single `verb_popup` slot shares one
    /// seq (`po:1`/`pc:1`/`po:2`/`pc:2`).
    popup_suffixes: [&'static str; 4],
}

/// The VST3 `test_editor` fixture's oracle vocabulary.
static ABI_VST3: EditorAbi = EditorAbi {
    popup_class: "RuviformTestEditor",
    child_popup_title_prefix: "rvf-test-editor-child-",
    popup_suffixes: [
        "|po:1",
        "|po:1,pc:1",
        "|po:1,pc:1,co:1",
        "|po:1,pc:1,co:1,cc:1",
    ],
};

/// The CLAP `test_editor` fixture's oracle vocabulary.
static ABI_CLAP: EditorAbi = EditorAbi {
    popup_class: "RuviformClapTestEditor",
    child_popup_title_prefix: "rvf-test-editor-popup-",
    popup_suffixes: [
        "|po:1",
        "|po:1,pc:1",
        "|po:1,pc:1,po:2",
        "|po:1,pc:1,po:2,pc:2",
    ],
};

/// Runs `op` against the session through a fresh
/// [`real_editor_ops`] and classifies the landing — the multi-leg
/// observers drive every verb leg through this one path so the
/// landing vocabulary stays uniform.
fn drive_editor_verb(
    gui: &RealOsGuiTest,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    op: impl FnOnce(
        &mut PluginEditorSession,
        &mut InProcessEditorOps<'_>,
    ) -> Result<(), EditorSessionError>,
) -> VerbDrive {
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        op(session, &mut ops)
    }) {
        Some(Ok(())) => VerbDrive::Ok,
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => VerbDrive::Refused,
        Some(Err(EditorSessionError::Ops(error))) => VerbDrive::Declined(error),
        Some(Err(error)) => VerbDrive::Failed(error),
        None => VerbDrive::Missing,
    }
}

/// The per-case constants of the input/focus verb observation —
/// step name plus the window-text suffix the fixture's event log
/// must carry once the verbs land.
#[derive(Clone, Copy)]
struct EditorVerbCase {
    /// Observation step name (`editor_input`/`editor_focus`).
    step: &'static str,
    /// The `GetWindowTextW` suffix proving delivery —
    /// `|{event},{event},…` appended to the attach-generation tag.
    expected_suffix: &'static str,
    /// Pass-step detail for the accepted arm.
    accepted_detail: &'static str,
}

/// `real-editor-input`/`real-editor-focus` post-open observation:
/// child-HWND attach contract → the case's verb sequence through the
/// production `InProcessEditorOps` → the child HWND's
/// `GetWindowTextW` must carry the fixture's recorded event log in
/// the title (`rvf-test-editor-attach-{n}|{tokens}` — the fixture
/// stamps every `onFocus`/`onKeyDown`/`onKeyUp` it receives) → the
/// session stays `Attached` (a refused verb is non-fatal by
/// contract) → close convergence with the unchanged
/// `[Attached{Docked}, Closed]` event sequence. No pixel capture —
/// the oracle is the fixture's OS-readable event log, never pixels.
#[expect(clippy::too_many_arguments)]
fn observe_editor_verb_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    verb: EditorVerbCase,
    run: impl FnOnce(
        &mut PluginEditorSession,
        &mut InProcessEditorOps<'_>,
    ) -> Result<(), EditorSessionError>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);

    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    // An accepted verb whose event-log oracle observed a mismatch is
    // a contract failure — tracked separately so `verified` (and
    // thus the `Fail` verdict) sees it.
    let mut effect_ok = true;
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        run(session, &mut ops)
    }) {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": verb.step,
                "verdict": "unsupported",
                "detail": "the editor verb ran through InProcessEditorOps \
                           and the plugin declined it — the defined \
                           EditorOpError::Unsupported",
            }));
            landing = OpLanding::Refused;
        }
        Some(Ok(())) => {
            steps.push(json!({
                "step": verb.step,
                "verdict": "pass",
                "detail": verb.accepted_detail,
                "expected_suffix": verb.expected_suffix,
            }));
            landing = OpLanding::Accepted;
            // Effect oracle — re-enumerate while attached: the child
            // contract must still hold AND every child's title must
            // end with the fixture's expected event-log suffix. An
            // accepted verb whose log did not appear is a contract
            // failure, never a `NotRun`.
            if observation.supported {
                let effect_step = format!("{}_effect", verb.step);
                let (after, after_ok) = observe_attached_children(container, steps, &mut failure);
                attach_ok = attach_ok && after_ok;
                match title_log_check(
                    &after,
                    verb.expected_suffix,
                    &effect_step,
                    steps,
                    &mut failure,
                ) {
                    Some(true) => effect_confirmed = true,
                    // `None`/`Some(false)` — `child_enumerated`/
                    // `child_contract` or this check already recorded
                    // the failure.
                    _ => effect_ok = false,
                }
                observation = after;
            }
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, verb.step, error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                verb.step,
                "editor session vanished before the verb",
            );
        }
    }

    // Non-fatal contract: an accepted or refused verb leaves the
    // session `Attached` — any other landing is a violation.
    let mut state_ok = true;
    if landing != OpLanding::Other {
        let attached = sessions
            .session(session_id)
            .is_some_and(|session| matches!(session.state(), EditorSessionState::Attached { .. }));
        if attached {
            steps.push(json!({
                "step": "session_state_after_op",
                "verdict": "pass",
                "state": "Attached",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_op",
                format!("session did not stay Attached after {}", verb.step),
            );
            state_ok = false;
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-editor-input` `observe_open` — `send_key` down+up of a
/// plain `'a'` key: the title log must become
/// `|kd:0061:0041:0000,ku:0061:0041:0000` (UTF-16 `'a'` = `0x0061`,
/// virtual key `0x41`, no modifiers).
#[expect(clippy::too_many_arguments)]
fn observe_editor_input_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let key = |direction| GuiKeyEvent {
        direction,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::NONE,
    };
    observe_editor_verb_lifecycle(
        gui,
        container,
        lease_raw,
        sessions,
        session_id,
        host,
        handle,
        steps,
        EditorVerbCase {
            step: "editor_input",
            expected_suffix: "|kd:0061:0041:0000,ku:0061:0041:0000",
            accepted_detail: "send_key down+up accepted — verifying the \
                              child HWND title carries kd/ku:0061:0041",
        },
        |session, ops| {
            session.send_key(ops, key(GuiKeyDirection::Down))?;
            session.send_key(ops, key(GuiKeyDirection::Up))
        },
    )
}

/// The real-OS focus oracle for an `f:1` leg — the fixture's real
/// `SetFocus(child)` must leave the CALLER queue's focus on the
/// editor child HWND. `GetFocus` is per-thread: the child is
/// caller-thread-owned (the plugin created it inside `attached` on
/// the scenario thread), so the oracle is deterministic in this
/// lane; the app-thread-owned container HWND can never satisfy it.
fn check_focus_child_hwnd(
    observation: &ChildWindowObservation,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let child = editor_child_hwnd(observation);
    let focused = oschild::focused_hwnd();
    if child.is_some() && focused == child {
        steps.push(json!({
            "step": "editor_focus_hwnd",
            "verdict": "pass",
            "child": child,
            "focused": focused,
        }));
        true
    } else {
        record_obs_fail(
            steps,
            failure,
            "editor_focus_hwnd",
            format!(
                "accepted an f:1 leg but the caller queue's GetFocus()==\
                 {focused:?}, expected the editor child {child:?}"
            ),
        );
        false
    }
}

/// One `set_focus*` leg — the session call, the step name, whether
/// the `GetFocus()==child` oracle runs after acceptance (the
/// `f:1` legs run the fixture's real `SetFocus(child)`), and the
/// declared landing.
#[derive(Clone, Copy)]
struct FocusLeg {
    /// Observation step name.
    step: &'static str,
    /// `Some` → `session.set_focus_target(target)`; `None` →
    /// `session.set_focus(focused)`.
    target: Option<GuiFocusTarget>,
    /// `set_focus` flag — read only when `target.is_none()`.
    focused: bool,
    /// `GetFocus()==child` oracle after acceptance.
    focus_child: bool,
    /// `true` on the `HostWindow` leg — the landing is recorded as
    /// the declared landing (`accepted-declared`, `effect_verified:
    /// false`): whether the app-thread container's OS focus move
    /// materializes is lane-topology dependent (the input queues
    /// must be shared/attached for `SetFocus` to cross), so the
    /// same-queue `host_path` lane stays the true oracle. The leg
    /// records the caller queue's `GetFocus` as observation.
    declared_landing: bool,
}

/// `real-editor-focus`/`real-clap-editor-focus` post-open
/// observation: child-HWND attach contract → six `set_focus*` legs
/// through the production `InProcessEditorOps` — `set_focus(true)`
/// (`f:1` + the fixture's real `SetFocus(child)`, verified by the
/// caller queue's `GetFocus()==child`), `set_focus(false)` (`f:0`),
/// `set_focus_target(Editor)` (`f:1` + the same focus oracle),
/// `set_focus_target(EditorElement{7})` (`fe:7:1` — synthetic
/// delivery only), `set_focus_target(HostWindow)` (the declared
/// lane-topology landing — `SetFocus` cannot cross thread queues),
/// `set_focus(false)` restore — each leg's cumulative title
/// event-log suffix verified → session stays `Attached` → close
/// convergence. No pixel capture — the oracles are the fixture's
/// event log and `GetFocus`, never pixels.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_focus_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);

    let legs = [
        FocusLeg {
            step: "editor_focus_set",
            target: None,
            focused: true,
            focus_child: true,
            declared_landing: false,
        },
        FocusLeg {
            step: "editor_focus_clear",
            target: None,
            focused: false,
            focus_child: false,
            declared_landing: false,
        },
        FocusLeg {
            step: "editor_focus_target_editor",
            target: Some(GuiFocusTarget::Editor),
            focused: false,
            focus_child: true,
            declared_landing: false,
        },
        FocusLeg {
            step: "editor_focus_target_element",
            target: Some(GuiFocusTarget::EditorElement { element: 7 }),
            focused: false,
            focus_child: false,
            declared_landing: false,
        },
        FocusLeg {
            step: "editor_focus_target_host_window",
            target: Some(GuiFocusTarget::HostWindow),
            focused: false,
            focus_child: false,
            declared_landing: true,
        },
        FocusLeg {
            step: "editor_focus_restore",
            target: None,
            focused: false,
            focus_child: false,
            declared_landing: false,
        },
    ];

    let mut landing = OpLanding::Other;
    let mut effect_ok = true;
    for (index, leg) in legs.iter().enumerate() {
        if landing == OpLanding::Refused {
            break;
        }
        let expected_suffix = FOCUS_SUFFIXES[index];
        match drive_editor_verb(
            gui,
            sessions,
            session_id,
            host,
            handle,
            |session, ops| match leg.target {
                Some(target) => session.set_focus_target(ops, target),
                None => session.set_focus(ops, leg.focused),
            },
        ) {
            VerbDrive::Ok => {
                if leg.declared_landing {
                    // Accepted declared-landing: the `f:0` delivery token is
                    // verified below like every leg, but whether the OS
                    // focus move to the app-thread container materializes is
                    // lane-topology dependent (`SetFocus` only crosses when
                    // the input queues are shared/attached) — recorded as
                    // `effect_verified: false` with the caller queue's
                    // `GetFocus` as observation, never claimed as OS focus
                    // routing.
                    steps.push(json!({
                        "step": leg.step,
                        "verdict": "pass",
                        "landing": "accepted-declared",
                        "effect_verified": false,
                        "expected_suffix": expected_suffix,
                        "focused_hwnd": oschild::focused_hwnd(),
                        "container": container,
                        "detail": "accepted declared-landing — the f:0 token \
                                   records the fixture's apply_focus \
                                   notification (synthetic verb delivery); \
                                   the OS focus move to the app-thread \
                                   container is lane-topology dependent, so \
                                   it is unverified here — the same-queue \
                                   host_path lane is the true oracle",
                    }));
                } else {
                    steps.push(json!({
                        "step": leg.step,
                        "verdict": "pass",
                        "detail": "accepted — verifying the title event log and \
                                   declared oracle (synthetic verb delivery; no OS \
                                   input queue or focus routing exercised)",
                        "expected_suffix": expected_suffix,
                    }));
                }
                landing = OpLanding::Accepted;
                if observation.supported {
                    let (after, after_ok) = observe_direct_children(container, steps, &mut failure);
                    attach_ok = attach_ok && after_ok;
                    let direct = direct_children_view(&after);
                    if title_log_check(
                        &direct,
                        expected_suffix,
                        &format!("{step}_log", step = leg.step),
                        steps,
                        &mut failure,
                    ) != Some(true)
                    {
                        effect_ok = false;
                    }
                    if leg.focus_child && !check_focus_child_hwnd(&direct, steps, &mut failure) {
                        effect_ok = false;
                    }
                    observation = after;
                }
            }
            VerbDrive::Refused => {
                steps.push(json!({
                    "step": leg.step,
                    "verdict": "unsupported",
                    "detail": "the editor verb ran through InProcessEditorOps \
                               and the plugin declined it — the defined \
                               EditorOpError::Unsupported",
                }));
                landing = OpLanding::Refused;
            }
            other => {
                let landed = match &other {
                    VerbDrive::Declined(error) => format!("Err(Ops({error:?}))"),
                    VerbDrive::Failed(error) => format!("Err({error})"),
                    VerbDrive::Missing => "a missing session".to_string(),
                    VerbDrive::Ok | VerbDrive::Refused => {
                        unreachable!("handled above")
                    }
                };
                record_obs_fail(
                    steps,
                    &mut failure,
                    leg.step,
                    format!("expected Ok but the verb landed {landed}"),
                );
                effect_ok = false;
            }
        }
    }

    // Non-fatal contract: an accepted or refused verb leaves the
    // session `Attached` — any other landing is a violation.
    let mut state_ok = true;
    if landing != OpLanding::Other {
        let attached = sessions
            .session(session_id)
            .is_some_and(|session| matches!(session.state(), EditorSessionState::Attached { .. }));
        if attached {
            steps.push(json!({
                "step": "session_state_after_op",
                "verdict": "pass",
                "state": "Attached",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_op",
                "session did not stay Attached after editor_focus",
            );
            state_ok = false;
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed: landing == OpLanding::Accepted && effect_ok,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

// ---------------------------------------------------------------------
// AC3 non-pixel editor op cases (popup — Issue #630 AC4 shared
// remainder)
// ---------------------------------------------------------------------

/// The title prefix `win32::popup` on both fixtures stamps —
/// `rvf-test-editor-popup-{seq}` where `seq` is the fixture's
/// per-view popup generation (`popup_seq`/`verb_popup_seq`; CLAP
/// shares this prefix across both popup kinds).
const POPUP_TITLE_PREFIX: &str = "rvf-test-editor-popup-";

/// `WS_POPUP` (`0x8000_0000`) — the `GWL_STYLE` bit that makes the
/// popup a top-level window, which is exactly why
/// `EnumChildWindows(container)` never sees it.
const WS_POPUP_STYLE: u64 = 0x8000_0000;

/// `WS_CHILD` (`0x4000_0000`) — must be clear on the popup; a set
/// bit means the oracle found the editor child, not the popup.
const WS_CHILD_STYLE: u64 = 0x4000_0000;

/// The fixture's fixed popup geometry — `win32::popup` creates the
/// HWND at screen origin (0,0) with size 200x100.
const POPUP_RECT: (i32, i32, u32, u32) = (0, 0, 200, 100);

/// Own-process top-level windows matching the fixture's popup
/// identity — the ABI's registered class, a `rvf-test-editor-
/// popup-{seq}` title, and `owner` as the `GW_OWNER` window (the
/// fixture anchors the popup to the editor child's `GA_ROOT`).
/// `owner: None` matches nothing: an owner the oracle could not
/// resolve is a recorded check failure upstream, never a wildcard.
fn find_fixture_popups<'a>(
    inventory: &'a ospres::Inventory,
    owner: Option<u64>,
    popup_class: &str,
) -> Vec<&'a ospres::TopLevelWindow> {
    let Some(owner) = owner else {
        return Vec::new();
    };
    inventory
        .own_windows
        .iter()
        .filter(|window| {
            window.class_name.as_deref() == Some(popup_class)
                && window.owner == Some(owner)
                && window
                    .title
                    .as_deref()
                    .is_some_and(|title| title.starts_with(POPUP_TITLE_PREFIX))
        })
        .collect()
}

/// Own-process fixture popups regardless of owner — the
/// post-close residual check: a popup whose owner (or the whole
/// anchor chain) already died still leaks across cases, and
/// `GA_ROOT` is unresolvable once the child is destroyed.
fn residual_fixture_popups<'a>(
    inventory: &'a ospres::Inventory,
    popup_class: &str,
) -> Vec<&'a ospres::TopLevelWindow> {
    inventory
        .own_windows
        .iter()
        .filter(|window| {
            window.class_name.as_deref() == Some(popup_class)
                && window
                    .title
                    .as_deref()
                    .is_some_and(|title| title.starts_with(POPUP_TITLE_PREFIX))
        })
        .collect()
}

/// The real-HWND oracle for an accepted popup open: exactly one
/// fixture popup owned by the editor child's `GA_ROOT` must appear
/// in the top-level inventory — alive, `WS_POPUP` set, `WS_CHILD`
/// clear, and at the fixture's fixed (0,0) 200x100 rect. Every
/// violated check lands as a recorded failure: an accepted open
/// whose HWND never materialized is a contract `Fail`, never a
/// `NotRun`. Returns the popup HWND plus the recorded identity for
/// `observed` extras on agreement.
fn check_popup_open_hwnd(
    child_hwnd: Option<u64>,
    abi: &'static EditorAbi,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (Option<u64>, Value) {
    // The popup's `GW_OWNER` is `GetAncestor(child, GA_ROOT)` — the
    // same root `osmut::observe` resolves from the live child HWND
    // (fixture contract; `root: None` below makes the finder empty,
    // so an unresolvable owner fails honestly rather than matching
    // an unowned window).
    let expected_owner = child_hwnd.and_then(|hwnd| osmut::observe(hwnd).root);
    let inventory = ospres::inventory();
    let popups = find_fixture_popups(&inventory, expected_owner, abi.popup_class);
    if popups.len() != 1 {
        let candidates: Vec<Value> = residual_fixture_popups(&inventory, abi.popup_class)
            .iter()
            .map(|window| {
                json!({
                    "hwnd": window.hwnd,
                    "title": window.title,
                    "owner": window.owner,
                })
            })
            .collect();
        record_obs_fail(
            steps,
            failure,
            "editor_popup_open_hwnd",
            format!(
                "accepted popup open but found {} own-process {} \
                 window(s) titled {POPUP_TITLE_PREFIX}* owned by root \
                 {expected_owner:?} (expected 1; unfiltered candidates \
                 {candidates:?})",
                popups.len(),
                abi.popup_class,
            ),
        );
        return (None, Value::Null);
    }
    let popup = popups[0];
    let inventory_row = oschild::inventory(popup.hwnd);
    let mut problems: Vec<String> = Vec::new();
    if !inventory_row.alive {
        problems.push("not-alive".to_string());
    }
    match &inventory_row.style {
        Ok(style) => {
            if style & WS_POPUP_STYLE == 0 {
                problems.push("WS_POPUP-clear".to_string());
            }
            if style & WS_CHILD_STYLE != 0 {
                problems.push("WS_CHILD-set".to_string());
            }
        }
        Err(error) => problems.push(format!("style-unreadable:{error}")),
    }
    let (expect_left, expect_top, expect_width, expect_height) = POPUP_RECT;
    let rect_ok = matches!(
        popup.rect,
        Some(rect) if rect.left == expect_left
            && rect.top == expect_top
            && rect.width == expect_width
            && rect.height == expect_height
    );
    if !rect_ok {
        problems.push(format!(
            "rect!=({expect_left},{expect_top}){expect_width}x{expect_height}"
        ));
    }
    // `GetParent` on a `WS_POPUP` answers the *owner* (Win32
    // contract), so `inventory_row.parent` is auxiliary owner
    // evidence — recorded, never a verdict input of its own.
    let record = json!({
        "hwnd": popup.hwnd,
        "z_index": popup.z_index,
        "class_name": popup.class_name,
        "title": popup.title,
        "owner": popup.owner,
        "expected_owner": expected_owner,
        "owner_via_getparent": inventory_row.parent,
        "rect": occlusion_rect_json(popup.rect),
        "style": inventory_row.style.as_ref().ok(),
        "exstyle": inventory_row.exstyle.as_ref().ok(),
        "visible": popup.visible,
        "alive": popup.alive,
    });
    if problems.is_empty() {
        steps.push(json!({
            "step": "editor_popup_open_hwnd",
            "verdict": "pass",
            "popup": record,
        }));
        (Some(popup.hwnd), record)
    } else {
        record_obs_fail(
            steps,
            failure,
            "editor_popup_open_hwnd",
            format!("popup HWND contract violated: {}", problems.join("+")),
        );
        steps.push(json!({
            "step": "editor_popup_open_hwnd_facts",
            "verdict": "note",
            "popup": record,
        }));
        (None, record)
    }
}

/// The real-HWND oracle for the accepted popup close: the
/// re-enumerated top-level inventory must contain no fixture popup
/// owned by the child's `GA_ROOT`, and — when the open phase
/// recorded one — the recorded HWND must be dead (`IsWindow == 0`,
/// the fixture's `win32::destroy` effect).
fn check_popup_closed_hwnd(
    child_hwnd: Option<u64>,
    popup_hwnd: Option<u64>,
    abi: &'static EditorAbi,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let expected_owner = child_hwnd.and_then(|hwnd| osmut::observe(hwnd).root);
    let inventory = ospres::inventory();
    let remaining = find_fixture_popups(&inventory, expected_owner, abi.popup_class);
    // When the open phase never observed a popup, liveness is
    // vacuous — inventory-empty is then the whole contract.
    let recorded_dead = popup_hwnd.is_none_or(|hwnd| !oschild::is_alive(hwnd));
    if remaining.is_empty() && recorded_dead {
        steps.push(json!({
            "step": "editor_popup_closed_hwnd",
            "verdict": "pass",
            "closed_hwnd": popup_hwnd,
        }));
        true
    } else {
        let remaining_hwnds: Vec<u64> = remaining.iter().map(|window| window.hwnd).collect();
        record_obs_fail(
            steps,
            failure,
            "editor_popup_closed_hwnd",
            format!(
                "accepted popup close but {} fixture popup(s) remain in \
                 the top-level inventory {remaining_hwnds:?} (recorded \
                 hwnd {popup_hwnd:?} alive={})",
                remaining.len(),
                popup_hwnd.is_some_and(oschild::is_alive),
            ),
        );
        false
    }
}

/// The post-close residual check — `removed()` destroys the popup
/// along with the child HWND (`win32::destroy`), so no own-process
/// fixture popup may remain in the top-level inventory. A leftover
/// is a fixture/teardown contract `Fail` and a lane-hygiene
/// hazard: the popup sits at screen origin (0,0) 200x100 and would
/// occlude later cases' observations.
fn check_popup_teardown(
    abi: &'static EditorAbi,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let inventory = ospres::inventory();
    let residual = residual_fixture_popups(&inventory, abi.popup_class);
    if residual.is_empty() {
        steps.push(json!({
            "step": "editor_popup_teardown",
            "verdict": "pass",
        }));
        true
    } else {
        let leftover: Vec<Value> = residual
            .iter()
            .map(|window| {
                json!({
                    "hwnd": window.hwnd,
                    "title": window.title,
                    "owner": window.owner,
                })
            })
            .collect();
        record_obs_fail(
            steps,
            failure,
            "editor_popup_teardown",
            format!(
                "{} fixture popup(s) survived session close: {leftover:?}",
                leftover.len(),
            ),
        );
        false
    }
}

/// A `ChildWindow`-kind popup HWND inside the container's
/// descendant enumeration — the popup is parented under the EDITOR
/// CHILD (so `attach.parent_matches`, which compares against the
/// container, is `false`), and the fixture stamps it with the
/// ABI's child-popup title prefix. `GetParent` answers the true
/// parent for `WS_CHILD` windows, so `oschild::inventory`'s
/// `parent` field is the discriminator.
fn child_popup_hwnds(
    observation: &ChildWindowObservation,
    editor_child: u64,
    abi: &EditorAbi,
) -> Vec<u64> {
    observation
        .children
        .iter()
        .filter(|child| {
            !child.attach.parent_matches
                && child.title.starts_with(abi.child_popup_title_prefix)
                && oschild::inventory(child.hwnd).parent == Some(editor_child)
        })
        .map(|child| child.hwnd)
        .collect()
}

/// The `ChildWindow`-kind open oracle: exactly one descendant HWND
/// parented under the editor child carrying the ABI's child-popup
/// title — alive, `WS_CHILD` set with `WS_POPUP` clear, and at the
/// fixture's fixed 200x100 size (`win32::child` positions in
/// client coords, so only the size is oracle-checked, not the
/// screen rect). Returns the HWND plus the recorded identity for
/// `observed` extras.
fn check_child_popup_open_hwnd(
    observation: &ChildWindowObservation,
    editor_child: Option<u64>,
    abi: &'static EditorAbi,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (Option<u64>, Value) {
    let hwnds = editor_child.map_or_default(|child| child_popup_hwnds(observation, child, abi));
    let record = json!({
        "popup_hwnds": hwnds,
        "count": hwnds.len(),
        "parent": editor_child,
        "title_prefix": abi.child_popup_title_prefix,
    });
    let [hwnd] = hwnds.as_slice() else {
        record_obs_fail(
            steps,
            failure,
            "editor_popup_child_open_hwnd",
            format!(
                "expected exactly 1 child-popup descendant of the editor \
                 child {editor_child:?} titled {}*, found {}",
                abi.child_popup_title_prefix,
                hwnds.len(),
            ),
        );
        return (None, record);
    };
    let hwnd = *hwnd;
    let inv = oschild::inventory(hwnd);
    let mut problems: Vec<String> = Vec::new();
    if !inv.alive {
        problems.push("not-alive".to_string());
    }
    match &inv.style {
        Ok(style) => {
            if style & WS_CHILD_STYLE == 0 {
                problems.push("WS_CHILD-clear".to_string());
            }
            if style & WS_POPUP_STYLE != 0 {
                problems.push("WS_POPUP-set".to_string());
            }
        }
        Err(error) => problems.push(format!("style-unreadable:{error}")),
    }
    let (child_facts_width, child_facts_height) = observation
        .children
        .iter()
        .find(|child| child.hwnd == hwnd)
        .map_or_default(|child| (child.width, child.height));
    if (child_facts_width, child_facts_height)
        != (POPUP_RECT.2.cast_signed(), POPUP_RECT.3.cast_signed())
    {
        problems.push(format!(
            "size!={}x{} (got {child_facts_width}x{child_facts_height})",
            POPUP_RECT.2, POPUP_RECT.3
        ));
    }
    if problems.is_empty() {
        steps.push(json!({
            "step": "editor_popup_child_open_hwnd",
            "verdict": "pass",
            "popup_hwnd": hwnd,
            "parent": editor_child,
            "style": inv.style.as_ref().ok().map(|style| format!("{style:#x}")),
            "size": [child_facts_width, child_facts_height],
        }));
        (Some(hwnd), record)
    } else {
        record_obs_fail(
            steps,
            failure,
            "editor_popup_child_open_hwnd",
            format!("child-popup HWND contract violated: {}", problems.join("+")),
        );
        (Some(hwnd), record)
    }
}

/// The `ChildWindow`-kind close oracle: no descendant of the editor
/// child carries the child-popup title anymore, and — when the open
/// leg recorded one — the recorded HWND must be dead.
fn check_child_popup_closed_hwnd(
    observation: &ChildWindowObservation,
    popup_hwnd: Option<u64>,
    editor_child: Option<u64>,
    abi: &'static EditorAbi,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let hwnds = editor_child.map_or_default(|child| child_popup_hwnds(observation, child, abi));
    let recorded_dead = popup_hwnd.is_none_or(|hwnd| !oschild::is_alive(hwnd));
    if hwnds.is_empty() && recorded_dead {
        steps.push(json!({
            "step": "editor_popup_child_closed_hwnd",
            "verdict": "pass",
            "closed_hwnd": popup_hwnd,
        }));
        true
    } else {
        record_obs_fail(
            steps,
            failure,
            "editor_popup_child_closed_hwnd",
            format!(
                "accepted child-popup close but child-popup HWNDs remain \
                 {hwnds:?} (recorded {popup_hwnd:?} dead:{recorded_dead})"
            ),
        );
        false
    }
}

/// One `set_popup` leg — the session call's popup kind and open
/// flag, the step name, and which real-HWND oracle the acceptance
/// verifies against.
#[derive(Clone, Copy)]
struct PopupLeg {
    /// Observation step name.
    step: &'static str,
    /// `GuiPopupKind::Dialog`/`GuiPopupKind::ChildWindow`.
    kind: GuiPopupKind,
    /// `true` opens, `false` closes.
    open: bool,
}

/// `real-editor-popup`/`real-clap-editor-popup` post-open
/// observation: child-HWND attach contract → four `set_popup` legs
/// through the production `InProcessEditorOps` —
/// `set_popup(Dialog,true)` (`po:1`, verified against the top-level
/// `WS_POPUP` HWND oracle — the ABI's class, the
/// `rvf-test-editor-popup-` title, the (0,0) 200x100 rect, owned by
/// the editor child's `GA_ROOT`, never a descendant of the leased
/// container) → `set_popup(Dialog,false)` (`pc:1` + the same HWND
/// destroyed) → `set_popup(ChildWindow,true)` (VST3 `co:1` / CLAP
/// `po:2` — the `EnumChildWindows` grandchild oracle: a `WS_CHILD`
/// descendant parented under the editor child carrying the ABI's
/// child-popup title) → `set_popup(ChildWindow,false)` (VST3
/// `cc:1` / CLAP `pc:2` + destroyed) — each leg's cumulative title
/// event-log suffix verified → session stays `Attached` → close
/// convergence → `ospres` teardown (zero fixture-class top-level
/// popups). No pixel capture — the oracles are the fixture's event
/// log plus the HWND inventories, never pixels.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_popup_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    abi: &'static EditorAbi,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);

    let legs = [
        PopupLeg {
            step: "editor_popup_dialog_open",
            kind: GuiPopupKind::Dialog,
            open: true,
        },
        PopupLeg {
            step: "editor_popup_dialog_close",
            kind: GuiPopupKind::Dialog,
            open: false,
        },
        PopupLeg {
            step: "editor_popup_child_open",
            kind: GuiPopupKind::ChildWindow,
            open: true,
        },
        PopupLeg {
            step: "editor_popup_child_close",
            kind: GuiPopupKind::ChildWindow,
            open: false,
        },
    ];

    let mut landing = OpLanding::Other;
    let mut effect_ok = true;
    let mut popup_hwnd: Option<u64> = None;
    let mut popup_record = Value::Null;
    let mut child_popup_hwnd: Option<u64> = None;
    let mut child_popup_record = Value::Null;
    for (index, leg) in legs.iter().enumerate() {
        if landing == OpLanding::Refused {
            break;
        }
        let expected_suffix = abi.popup_suffixes[index];
        match drive_editor_verb(gui, sessions, session_id, host, handle, |session, ops| {
            session.set_popup(ops, leg.kind, leg.open)
        }) {
            VerbDrive::Ok => {
                steps.push(json!({
                    "step": leg.step,
                    "verdict": "pass",
                    "detail": "accepted — verifying the title event log and \
                               the real HWND oracle (synthetic verb delivery; \
                               no OS input queue or focus routing exercised)",
                    "expected_suffix": expected_suffix,
                }));
                landing = OpLanding::Accepted;
                if observation.supported {
                    let (after, after_ok) = observe_direct_children(container, steps, &mut failure);
                    attach_ok = attach_ok && after_ok;
                    let direct = direct_children_view(&after);
                    if title_log_check(
                        &direct,
                        expected_suffix,
                        &format!("{step}_log", step = leg.step),
                        steps,
                        &mut failure,
                    ) != Some(true)
                    {
                        effect_ok = false;
                    }
                    let child = editor_child_hwnd(&direct);
                    match (leg.kind, leg.open) {
                        (GuiPopupKind::Dialog, true) => {
                            let (hwnd, record) =
                                check_popup_open_hwnd(child, abi, steps, &mut failure);
                            popup_hwnd = hwnd;
                            popup_record = record;
                            if hwnd.is_none() {
                                effect_ok = false;
                            }
                        }
                        (GuiPopupKind::Dialog, false) => {
                            if !check_popup_closed_hwnd(child, popup_hwnd, abi, steps, &mut failure)
                            {
                                effect_ok = false;
                            }
                        }
                        (GuiPopupKind::ChildWindow, true) => {
                            let (hwnd, record) = check_child_popup_open_hwnd(
                                &after,
                                child,
                                abi,
                                steps,
                                &mut failure,
                            );
                            child_popup_hwnd = hwnd;
                            child_popup_record = record;
                            if hwnd.is_none() {
                                effect_ok = false;
                            }
                        }
                        (GuiPopupKind::ChildWindow, false) => {
                            if !check_child_popup_closed_hwnd(
                                &after,
                                child_popup_hwnd,
                                child,
                                abi,
                                steps,
                                &mut failure,
                            ) {
                                effect_ok = false;
                            }
                        }
                        _ => {
                            record_obs_fail(
                                steps,
                                &mut failure,
                                leg.step,
                                format!(
                                    "unsupported GuiPopupKind {:?} — extend the \
                                     leg table for the new surface",
                                    leg.kind
                                ),
                            );
                            effect_ok = false;
                        }
                    }
                    observation = after;
                }
            }
            VerbDrive::Refused => {
                steps.push(json!({
                    "step": leg.step,
                    "verdict": "unsupported",
                    "detail": "the editor verb ran through InProcessEditorOps \
                               and the plugin declined it — the defined \
                               EditorOpError::Unsupported",
                }));
                landing = OpLanding::Refused;
            }
            other => {
                record_obs_fail(
                    steps,
                    &mut failure,
                    leg.step,
                    format!("expected Ok but the verb landed {other:?}"),
                );
                effect_ok = false;
            }
        }
    }

    // Non-fatal contract: an accepted or refused verb leaves the
    // session `Attached` — any other landing is a violation.
    let mut state_ok = true;
    if landing != OpLanding::Other {
        let attached = sessions
            .session(session_id)
            .is_some_and(|session| matches!(session.state(), EditorSessionState::Attached { .. }));
        if attached {
            steps.push(json!({
                "step": "session_state_after_op",
                "verdict": "pass",
                "state": "Attached",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_op",
                "session did not stay Attached after editor_popup",
            );
            state_ok = false;
        }
    }

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );

    // Residual popup leak check: `removed()` must have destroyed the
    // popup with the child. Runs on every supported host, accepted
    // or not — a leaked top-level popup would occlude later cases at
    // screen origin.
    let teardown_ok = !observation.supported || check_popup_teardown(abi, steps, &mut failure);

    let mut extras = child_extras(container, &observation, &rendered);
    extras.insert("popup".to_string(), popup_record);
    extras.insert("child_popup".to_string(), child_popup_record);
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed: landing == OpLanding::Accepted && effect_ok && teardown_ok,
        verified: attach_ok
            && state_ok
            && effect_ok
            && close_ok
            && detach_ok
            && converged_ok
            && teardown_ok,
        failure,
        extras: Value::Object(extras),
    }
}

/// Shared body for the non-pixel editor-op cases — identical
/// prerequisite/attempt mapping to `editor_attach_body`; the
/// case-supplied `observe_open` drives the op attempt and decides
/// the verdict: verified + accepted + effect-confirmed → `Pass`
/// (the case's [`EditorOpIdentity`]), verified + defined refusal →
/// `Unsupported`, accepted-but-unverifiable → `NotRun`, any
/// contract mismatch → `Fail`.
fn editor_op_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    case: &EditorOpIdentity,
    observe_open: impl FnOnce(
        &RealOsGuiTest,
        Option<u64>,
        u64,
        &mut PluginEditorSessions,
        PluginEditorSessionId,
        &mut InProcessHost,
        PluginHandle,
        &mut Vec<Value>,
    ) -> EditorOpVerification,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    let (attempt, cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: drive_open_docked,
            observe_open,
        },
    );

    let mut outcome = match attach_attempt_failure(&attempt) {
        Some(outcome) => outcome,
        None => match verification.as_ref() {
            Some(verification) if !verification.supported => {
                // An accepted open off-Windows — the OS observation
                // cannot verify the child contract there, so the
                // case honestly stays `Unsupported` (unreachable
                // today: `NativePluginDock` is Windows-only).
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor opened through the REAL container lease but OS \
                     child-HWND observation is unsupported on this platform"
                        .to_string(),
                );
                outcome
            }
            Some(verification)
                if verification.verified && verification.landing == OpLanding::Refused =>
            {
                // The op ran through the production ops adapter on a
                // real lease and returned the defined `Unsupported`
                // refusal; every non-pixel contract check agreed —
                // the honest per-case judgment is `Unsupported`.
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Unsupported);
                outcome.detail = Some(
                    "editor op attempted through the REAL container lease \
                     returned the defined EditorOpError::Unsupported — \
                     the verb is absent on the L0 ops surface; child-HWND \
                     contract, session state, events, and close \
                     convergence all verified without pixel evidence"
                        .to_string(),
                );
                outcome
                    .evidence
                    .push("editor-op:defined-refusal-real-lease".to_string());
                outcome
            }
            Some(verification)
                if verification.verified
                    && verification.landing == OpLanding::Accepted
                    && verification.effect_confirmed =>
            {
                // The op was accepted AND its OS-level effect oracle
                // confirmed the change (child-HWND geometry /
                // hide-show cycle / attach generation) with every
                // lifecycle, state, event, and close check agreeing —
                // an honest `Pass`, never pixel-dependent.
                let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
                outcome.detail = Some(case.pass_detail.to_string());
                outcome.evidence.push(case.evidence.to_string());
                outcome
            }
            Some(verification)
                if verification.verified && verification.landing == OpLanding::Accepted =>
            {
                // The op was accepted AND every non-pixel contract
                // check agreed — but those oracles verify lifecycle,
                // not the op's effect, so the honest verdict stays
                // `NotRun`. An accepted op whose verification FAILED
                // falls through to `Fail` below: a contract violation
                // is never demoted to `NotRun`.
                not_run(
                    "editor op was accepted and every lifecycle/HWND/ \
                     event check agreed, but no oracle confirms the \
                     op's effect took place — judgment deferred until \
                     a session/HWND oracle lands",
                )
            }
            Some(verification)
                if verification.verified && verification.landing == OpLanding::Blocked =>
            {
                // The OS-level drive could not run to an observable
                // effect — an environment diagnosis (no IME
                // installed/enabled, a refused programmatic
                // composition) or an unmet run precondition. Honest
                // `NotRun`: extras carry `observed:
                // "environment_blocked"` when the cause is
                // environmental; a plain precondition carries no
                // marker.
                not_run(
                    "the OS-level op could not run on this session — the \
                     environment or a run precondition blocked it (see \
                     steps/extras for the diagnosis)",
                )
            }
            Some(verification) => fail(format!(
                "editor opened through the REAL container lease but the \
                 op observation failed: {}",
                verification
                    .failure
                    .as_deref()
                    .unwrap_or("unknown mismatch")
            )),
            None => fail("editor opened but no op observation was recorded".to_string()),
        },
    };
    let mut observed = Map::from_iter([
        ("steps".to_string(), json!(steps)),
        ("cleanup".to_string(), json!(cleanup)),
    ]);
    if let Some(verification) = &verification
        && let Value::Object(fields) = &verification.extras
    {
        observed.extend(fields.clone());
    }
    outcome.observed = Some(Value::Object(observed));
    outcome
}

/// `real-editor-resize` case: pre-flight requires `NativePluginDock`,
/// then the body drives the real attach chain plus the `set_size`
/// attempt — judged by the child-HWND geometry oracle
/// (`GetWindowRect` == requested size), session state/events, and
/// close convergence, never pixels.
fn real_editor_resize_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "session.set_size(800x600) accepted through the \
                              REAL container lease; the child HWND's \
                              GetWindowRect reported the requested size \
                              (the fixture's onSize resized its own window), \
                              the session stayed Attached, events \
                              [Attached{Docked}, Closed], and close \
                              convergence verified — no pixels",
                evidence: "editor-resize:real-hwnd-geometry-effect",
            },
            observe_editor_resize_lifecycle,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-redock` case: pre-flight requires `NativePluginDock`,
/// then the body drives the real attach chain plus the `reattach`
/// attempt under the same live lease — judged by the recreation
/// oracle (pre-reattach children destroyed, new attach generation
/// under the container), session events, child HWND contract, and
/// session state, never pixels.
fn real_editor_redock_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "session.reattach accepted through the REAL \
                              container lease; the pre-reattach child HWNDs \
                              were destroyed (removed() → DestroyWindow) and \
                              a new attach generation re-appeared under the \
                              container (rvf-test-editor-attach-{n} title \
                              advanced), events [Attached{Docked}, Detached, \
                              Reattached{Docked}, Closed], and close \
                              convergence verified — no pixels",
                evidence: "editor-redock:real-attach-generation-cycle",
            },
            observe_editor_redock_lifecycle,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-input` case: pre-flight requires `NativePluginDock`,
/// then the body drives the real attach chain plus `send_key`
/// down+up of `'a'` — judged by the fixture's `GetWindowTextW`
/// event-log oracle (`|kd:0061:0041:0000,ku:0061:0041:0000` on the
/// child HWND title), session state/events, and close convergence,
/// never pixels.
fn real_editor_input_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "session.send_key(down+up 'a') accepted through \
                              the REAL container lease; the child HWND title \
                              carried the fixture's event log \
                              (kd:0061:0041:0000,ku:0061:0041:0000 via \
                              GetWindowTextW), the session stayed Attached, \
                              events [Attached{Docked}, Closed], and close \
                              convergence verified — no pixels",
                evidence: "editor-input:real-title-event-log-effect",
            },
            observe_editor_input_lifecycle,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-focus` case: pre-flight requires `NativePluginDock`,
/// then the body drives the real attach chain plus
/// `set_focus(true)`/`set_focus(false)` — judged by the fixture's
/// `GetWindowTextW` event-log oracle (`|f:1,f:0` on the child HWND
/// title), session state/events, and close convergence, never
/// pixels.
fn real_editor_focus_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "set_focus true→false + set_focus_target \
                              {Editor,EditorElement{7},HostWindow} accepted \
                              through the REAL container lease; the child HWND \
                              title carried the fixture's event log \
                              (f:1,f:0,f:1,fe:7:1 + f:0 via GetWindowTextW), \
                              the caller queue's GetFocus==child held after \
                              the f:1 legs, HostWindow recorded the declared \
                              Ok+f:0 landing (the container focus move is \
                              lane-topology dependent — the same-queue \
                              host_path lane is the true oracle), the \
                              session stayed Attached, events \
                              [Attached{Docked}, Closed], and close \
                              convergence verified — no pixels",
                evidence: "editor-focus:real-targets-event-log-and-focus-hwnd",
            },
            observe_editor_focus_lifecycle,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-popup` case (Issue #630 AC4 shared remainder):
/// pre-flight requires `NativePluginDock`, then the body drives the
/// real attach chain plus two `send_key` `VK_P` toggles — judged by
/// the fixture's title event log (`po:1`/`pc:1`), the real
/// `WS_POPUP` top-level HWND oracle (class/title/owner/style/rect),
/// popup disappearance, and the post-close residual check, never
/// pixels.
fn real_editor_popup_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_op_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
            &EditorOpIdentity {
                pass_detail: "set_popup {Dialog,ChildWindow} open+close \
                              accepted through the REAL container lease; the \
                              child HWND title carried the fixture's event log \
                              (po:1/pc:1/co:1/cc:1 via GetWindowTextW), the \
                              WS_POPUP top-level rvf-test-editor-popup-1 HWND \
                              owned by GA_ROOT(child) and the WS_CHILD \
                              rvf-test-editor-child-1 descendant of the editor \
                              child were each observed and destroyed, the \
                              session stayed Attached, events \
                              [Attached{Docked}, Closed], and close + \
                              popup-residual convergence verified — no pixels",
                evidence: "editor-popup:real-both-kinds-hwnd-lifecycle",
            },
            |gui, container, lease_raw, sessions, session_id, host, handle, steps| {
                observe_editor_popup_lifecycle(
                    gui, container, lease_raw, sessions, session_id, host, handle, steps, &ABI_VST3,
                )
            },
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// case: real-session-terminate (host loss → Terminated exactly-once)
// ---------------------------------------------------------------------

/// Host-loss phase — `Deactivate` then `Destroy` on the live
/// instance (an `Activated` plugin must be deactivated before
/// `Destroy`; the headless `host-terminate` case uses the same
/// order). Each command lands as its own step row and both run
/// independently: a failed `Deactivate` does not skip `Destroy` —
/// a `Failed` landing makes `Destroy` legal, and the extra
/// evidence never masks the first failure. The instance drop runs
/// the adapter's `close_view` → `removed()` → `DestroyWindow`
/// synchronously, so the child HWNDs are already dead when this
/// returns. Returns whether both commands landed.
fn destroy_editor_instance(
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let mut ok = true;
    for (name, command) in [
        ("deactivate", HostCommand::Deactivate { handle }),
        ("destroy", HostCommand::Destroy { handle }),
    ] {
        match host.execute(command) {
            Ok(_) => steps.push(json!({ "step": name, "verdict": "pass" })),
            Err(error) => {
                record_obs_fail(steps, failure, name, error.to_string());
                ok = false;
            }
        }
    }
    ok
}

/// Registry termination phase — `notify_terminated(HostLost)`
/// converges the attached session: `Closed`+`concluded`, exactly one
/// `Terminated{HostLost}` event (the `Closed` event is graceful-close
/// only and never appears here), and a repeated notify is a no-op
/// because the instance binding was already removed. Returns
/// `(converged_ok, rendered_events)`.
fn terminate_editor_session(
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> (bool, Vec<String>) {
    sessions.notify_terminated(handle, SessionFailCause::HostLost);
    steps.push(json!({
        "step": "notify_terminated",
        "verdict": "pass",
        "cause": "host-lost",
    }));

    // `Terminated` is the abnormal terminal event — the drained
    // stream must be exactly `[Attached{Docked}, Terminated{HostLost}]`
    // (no graceful `Closed`); `session_closed_concluded` still holds
    // because `notify_terminated` converges the session to `Closed`.
    let (converged_ok, rendered) = check_session_converged(
        sessions,
        session_id,
        steps,
        failure,
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Terminated {
                cause: SessionFailCause::HostLost,
            },
        ],
    );
    let mut ok = converged_ok;

    // exactly-once — the first notify removed the instance binding,
    // so a repeated notify (or any late callback) emits nothing.
    sessions.notify_terminated(handle, SessionFailCause::HostLost);
    let after = sessions
        .session_mut(session_id)
        .map_or_else(Vec::new, PluginEditorSession::drain_events);
    if after.is_empty() {
        steps.push(json!({
            "step": "notify_terminated_again",
            "verdict": "pass",
            "result": "no-op",
        }));
    } else {
        record_obs_fail(
            steps,
            failure,
            "notify_terminated_again",
            format!(
                "second notify_terminated produced events: {:?}",
                events_debug(&after)
            ),
        );
        ok = false;
    }
    (ok, rendered)
}

/// Host-survival phase — the host command surface still answers
/// (`Scan` → `Scanned`) while the destroyed instance's handle is
/// rejected with `InvalidHandle`: the containing host outlives the
/// plugin instance, and the DSP/host lifecycle is not conflated
/// with the editor-session lifecycle. Returns whether both checks
/// agreed.
fn check_host_survives(
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let mut ok = true;
    match host.execute(HostCommand::Scan) {
        Ok(HostReply::Scanned(_)) => {
            steps.push(json!({ "step": "host_survives", "verdict": "pass" }));
        }
        Ok(_) => {
            record_obs_fail(
                steps,
                failure,
                "host_survives",
                "Scan returned an unexpected reply shape",
            );
            ok = false;
        }
        Err(error) => {
            record_obs_fail(steps, failure, "host_survives", error.to_string());
            ok = false;
        }
    }
    match host.execute(HostCommand::Initialize { handle }) {
        Err(HostError::InvalidHandle) => {
            steps.push(json!({
                "step": "destroyed_handle_rejected",
                "verdict": "pass",
            }));
        }
        other => {
            record_obs_fail(
                steps,
                failure,
                "destroyed_handle_rejected",
                format!("expected HostError::InvalidHandle, got {other:?}"),
            );
            ok = false;
        }
    }
    ok
}

/// `real-session-terminate` post-open observation: child-HWND
/// attach contract → host loss (`Deactivate`+`Destroy` — the
/// instance drop runs `close_view` → `removed()` → `DestroyWindow`
/// synchronously) → registry `notify_terminated(HostLost)` →
/// `Closed`+`concluded` with exactly `[Attached{Docked},
/// Terminated{HostLost}]` → repeated notify no-op → every recorded
/// child `IsWindow(child) == 0` → host survival (`Scan` succeeds,
/// destroyed handle `InvalidHandle`). No graceful `session.close`
/// runs — the terminal event is `Terminated`, never `Closed`, and
/// the child teardown is observed at OS level, not inferred from
/// the session state.
#[expect(clippy::too_many_arguments)]
fn observe_session_terminate_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    let mut failure: Option<String> = None;
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);

    let destroy_ok = destroy_editor_instance(host, handle, steps, &mut failure);
    let (terminated_ok, rendered) =
        terminate_editor_session(sessions, session_id, handle, steps, &mut failure);
    let detach_ok =
        !observation.supported || check_detached_children(&mut observation, steps, &mut failure);
    let host_ok = check_host_survives(host, handle, steps, &mut failure);

    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && destroy_ok && terminated_ok && detach_ok && host_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-session-terminate` body — the host-loss child-HWND
/// lifecycle through [`editor_child_body`].
fn session_terminate_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_child_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_session_terminate_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "test_editor real IPlugView attached under the \
                              leased container HWND; host Destroy converged the \
                              session to Terminated{HostLost} exactly once \
                              (repeated notify is a no-op), the child HWND tore \
                              down (IsWindow(child)==0), and the host survived",
                evidence: "session-terminate:host-loss-exactly-once",
                label: "session-terminate",
            },
        },
    )
}

/// `real-session-terminate` case: pre-flight requires
/// `NativePluginDock`, then the body drives the real attach chain
/// plus the host-loss lifecycle — judged by session events, child
/// HWND teardown, and host survival only, never pixels.
fn real_session_terminate_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(session_terminate_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// cases: real-session-{degraded,recovery,timeout},
//        real-editor-visibility, real-session-{crash,hang}
//        (Issue #389 session-lifecycle remainder)
// ---------------------------------------------------------------------

/// `real-session-degraded` open drive — `open_or_degrade` with
/// `Floating` preferred and `Docked` fallback through the real
/// lease. `InProcessEditorOps` refuses the non-docked preferred
/// mode with the defined `Unsupported` before any lease redeem, so
/// the fallback runs the real `OpenGui` attach and lands
/// `Attached{Docked}` emitting `Degraded{Docked}` — never
/// `Attached` — returning `OpenOutcome::Degraded`. An
/// `OpenOutcome::Attached` landing means the degrade path was not
/// exercised and is recorded `fail`; the observe half's exact
/// event check decides the verdict either way. An unrecognized
/// `OpenOutcome` variant (the enum is `#[non_exhaustive]`) maps to
/// `Ops(Internal)` — a contract surprise, never a silent pass.
fn drive_open_degraded(
    gui: &RealOsGuiTest,
    host: &mut InProcessHost,
    handle: PluginHandle,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    parent_slot_lease: ParentSlotLease,
    steps: &mut Vec<Value>,
) -> Option<Result<EditorCapabilities, EditorSessionError>> {
    let mut ops = real_editor_ops(gui, host, handle);
    let outcome = sessions.session_mut(session_id).map(|session| {
        session.open_or_degrade(
            &mut ops,
            &parent_slot_lease,
            editor_size(),
            AttachMode::Floating,
            AttachMode::Docked,
        )
    });
    let failed_unsupported = session_failed_unsupported(sessions, session_id);
    let (verdict, detail) = match &outcome {
        Some(Ok(OpenOutcome::Degraded { mode, .. })) => (
            "pass",
            format!("open_or_degrade(Floating→Docked) degraded to {mode:?}"),
        ),
        Some(Ok(OpenOutcome::Attached(_))) => (
            "fail",
            "open_or_degrade landed Attached — the degrade path was not exercised".to_string(),
        ),
        Some(Ok(_)) => (
            "fail",
            "open_or_degrade returned an unrecognized OpenOutcome variant".to_string(),
        ),
        Some(Err(error)) => {
            let verdict = if matches!(error, EditorSessionError::Ops(EditorOpError::Unsupported)) {
                "unsupported"
            } else {
                "fail"
            };
            (verdict, error.to_string())
        }
        None => (
            "fail",
            "editor session vanished before open_or_degrade".to_string(),
        ),
    };
    steps.push(json!({
        "step": "session.open_or_degrade(Floating→Docked)",
        "verdict": verdict,
        "detail": detail,
        "failed_unsupported": failed_unsupported,
    }));
    outcome.map(|result| match result {
        Ok(OpenOutcome::Attached(capabilities) | OpenOutcome::Degraded { capabilities, .. }) => {
            Ok(capabilities)
        }
        Ok(_) => Err(EditorSessionError::Ops(EditorOpError::Internal)),
        Err(error) => Err(error),
    })
}

/// `real-session-recovery` open drive — `open(Floating)` first,
/// which `InProcessEditorOps` refuses with the defined
/// `Unsupported` before any lease redeem, landing the session
/// `Failed{Unsupported}` with `editor_live == false` (a refused
/// open produced no adapter editor, and `open_gui` refuses a
/// second open on a live view — this refused-open `Failed` is the
/// only recoverable starting point). `recover(Docked)` then runs
/// the real `OpenGui` attach and lands `Attached{Docked}` emitting
/// `Recovered{Docked}`.
fn drive_open_recovery(
    gui: &RealOsGuiTest,
    host: &mut InProcessHost,
    handle: PluginHandle,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    parent_slot_lease: ParentSlotLease,
    steps: &mut Vec<Value>,
) -> Option<Result<EditorCapabilities, EditorSessionError>> {
    let mut ops = real_editor_ops(gui, host, handle);

    // The refused open that creates the recoverable
    // `Failed{Unsupported}` state — any other landing is recorded
    // honestly and the recover step plus the observe half's exact
    // event check decide the verdict.
    let refused = sessions.session_mut(session_id).map(|session| {
        session.open(
            &mut ops,
            &parent_slot_lease,
            editor_size(),
            AttachMode::Floating,
        )
    });
    let (refused_verdict, refused_detail) = match &refused {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => (
            "unsupported",
            "session.open(Floating) → defined Unsupported refusal → \
             Failed{Unsupported} (editor_live=false — the recoverable \
             starting point)"
                .to_string(),
        ),
        Some(Ok(_)) => (
            "fail",
            "session.open(Floating) unexpectedly attached — the \
             preferred-mode refusal was not exercised"
                .to_string(),
        ),
        Some(Err(error)) => ("fail", error.to_string()),
        None => ("fail", "editor session vanished before open".to_string()),
    };
    steps.push(json!({
        "step": "session.open(Floating)",
        "verdict": refused_verdict,
        "detail": refused_detail,
        "failed_unsupported": session_failed_unsupported(sessions, session_id),
    }));

    // The recovery — `Failed{Unsupported}` → `recover(Docked)` runs
    // the real `OpenGui` attach and lands `Recovered{Docked}`.
    let recovered = sessions.session_mut(session_id).map(|session| {
        session.recover(
            &mut ops,
            &parent_slot_lease,
            editor_size(),
            AttachMode::Docked,
        )
    });
    let (recover_verdict, recover_detail) = match &recovered {
        Some(Ok(_)) => ("pass", "editor capabilities returned".to_string()),
        Some(Err(error)) => {
            let verdict = if matches!(error, EditorSessionError::Ops(EditorOpError::Unsupported)) {
                "unsupported"
            } else {
                "fail"
            };
            (verdict, error.to_string())
        }
        None => ("fail", "editor session vanished before recover".to_string()),
    };
    steps.push(json!({
        "step": "session.recover(Docked)",
        "verdict": recover_verdict,
        "detail": recover_detail,
    }));
    recovered
}

/// Post-open observation for the graceful-close lifecycle cases
/// whose drained event sequence differs from the plain-attach
/// `[Attached{Docked}, Closed]` — child-HWND attach contract →
/// `session.close` (production `close_gui` → `removed()` →
/// `DestroyWindow`) → `IsWindow(child) == 0` → `Closed`+`concluded`
/// → drained events exactly `expected`.
fn observe_session_close_events(
    container: Option<u64>,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    expected: &[EditorSessionEvent],
) -> ChildVerification {
    let mut failure: Option<String> = None;
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);
    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        expected,
    );
    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-session-degraded` post-open observation — identical
/// close-convergence contract to the plain attach, except the
/// drained events must be exactly `[Degraded{Docked}, Closed]`:
/// the degrade landing is the case's whole point and an `Attached`
/// event here would mean the degrade path never ran.
#[expect(clippy::too_many_arguments)]
fn observe_session_degraded_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    observe_session_close_events(
        container,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &[
            EditorSessionEvent::Degraded {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Closed,
        ],
    )
}

/// `real-session-recovery` post-open observation — close
/// convergence with the drained events exactly
/// `[Failed{Unsupported}, Recovered{Docked}, Closed]`: the refused
/// `open(Floating)` failure, the `recover(Docked)` landing, and the
/// graceful close — in that order, nothing else.
#[expect(clippy::too_many_arguments)]
fn observe_session_recovery_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    observe_session_close_events(
        container,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &[
            EditorSessionEvent::Failed {
                cause: SessionFailCause::Unsupported,
            },
            EditorSessionEvent::Recovered {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Closed,
        ],
    )
}

/// The deadline drive for `real-session-timeout` — install a
/// ZERO-timeout `SessionDeadlinePolicy`, `begin_detach`, prove a
/// deadline armed, then `tick_all` once: the in-flight `Detaching`
/// request expires into `Failed{Timeout}`. Returns whether every
/// step agreed.
fn drive_detach_timeout(
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let mut ok = true;
    if let Some(session) = sessions.session_mut(session_id) {
        session.set_deadline_policy(Some(SessionDeadlinePolicy {
            timeout: Duration::ZERO,
            clock: Box::new(MonotonicSessionClock::new()),
        }));
        steps.push(json!({
            "step": "deadline_policy_zero",
            "verdict": "pass",
            "timeout": "0s",
        }));
        match session.begin_detach() {
            Ok(request) => steps.push(json!({
                "step": "begin_detach",
                "verdict": "pass",
                "request": request,
            })),
            Err(error) => {
                record_obs_fail(steps, failure, "begin_detach", error.to_string());
                ok = false;
            }
        }
        if let Some(deadline) = session.request_deadline() {
            steps.push(json!({
                "step": "request_deadline",
                "verdict": "pass",
                "deadline": format!("{deadline:?}"),
            }));
        } else {
            record_obs_fail(
                steps,
                failure,
                "request_deadline",
                "no deadline armed for the in-flight detach",
            );
            ok = false;
        }
    } else {
        record_obs_fail(
            steps,
            failure,
            "deadline_policy_zero",
            "editor session vanished before the deadline drive",
        );
        ok = false;
    }

    let timed_out = sessions.tick_all();
    if timed_out == 1 {
        steps.push(json!({
            "step": "tick_all",
            "verdict": "pass",
            "timed_out": timed_out,
        }));
    } else {
        record_obs_fail(
            steps,
            failure,
            "tick_all",
            format!("expected exactly 1 timed-out request, got {timed_out}"),
        );
        ok = false;
    }

    let failed_timeout = sessions.session(session_id).is_some_and(|session| {
        matches!(
            session.state(),
            EditorSessionState::Failed {
                cause: SessionFailCause::Timeout
            }
        )
    });
    if failed_timeout {
        steps.push(json!({
            "step": "session_state_after_timeout",
            "verdict": "pass",
            "state": "Failed{Timeout}",
        }));
    } else {
        record_obs_fail(
            steps,
            failure,
            "session_state_after_timeout",
            "session did not land Failed{Timeout} after tick_all",
        );
        ok = false;
    }
    ok
}

/// `real-session-timeout` post-open observation: child-HWND attach
/// contract → [`drive_detach_timeout`] → close convergence with
/// drained events exactly `[Attached{Docked}, Failed{Timeout},
/// Closed]`. The timeout is caused by the session deadline/tick
/// API — never a synthetic verdict.
#[expect(clippy::too_many_arguments)]
fn observe_session_timeout_lifecycle(
    _gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> ChildVerification {
    let mut failure: Option<String> = None;
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);

    let deadline_ok = drive_detach_timeout(sessions, session_id, steps, &mut failure);

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Failed {
                cause: SessionFailCause::Timeout,
            },
            EditorSessionEvent::Closed,
        ],
    );
    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && deadline_ok && close_ok && detach_ok && converged_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-session-degraded` body — the degrade-fallback child-HWND
/// lifecycle through [`editor_child_body`].
fn session_degraded_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_child_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        ChildLifecycle {
            drive_open: drive_open_degraded,
            observe_open: observe_session_degraded_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "open_or_degrade(Floating→Docked) refused the \
                              preferred mode with the defined Unsupported, \
                              fell back to Docked, attached the real \
                              IPlugView child HWND under the leased \
                              container, and emitted Degraded{Docked} — \
                              never Attached — then closed cleanly \
                              (events [Degraded{Docked}, Closed])",
                evidence: "session-degraded:open-or-degrade-docked-fallback",
                label: "session-degraded",
            },
        },
    )
}

/// `real-session-degraded` case: pre-flight requires
/// `NativePluginDock`, then the body drives the degrade-fallback
/// attach chain — judged by `OpenOutcome::Degraded`, the
/// `Degraded{Docked}` event, the child HWND contract, and close
/// convergence, never pixels.
fn real_session_degraded_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(session_degraded_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-session-recovery` body — the refused-open → recover
/// child-HWND lifecycle through [`editor_child_body`].
fn session_recovery_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_child_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        ChildLifecycle {
            drive_open: drive_open_recovery,
            observe_open: observe_session_recovery_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "open(Floating) landed the defined \
                              Failed{Unsupported} (editor_live=false), \
                              recover(Docked) attached the real IPlugView \
                              child HWND under the leased container and \
                              emitted Recovered{Docked} (events \
                              [Failed{Unsupported}, Recovered{Docked}, \
                              Closed])",
                evidence: "session-recovery:refused-open-recover-docked",
                label: "session-recovery",
            },
        },
    )
}

/// `real-session-recovery` case: pre-flight requires
/// `NativePluginDock`, then the body drives the refused-open →
/// recover chain — judged by `Failed{Unsupported}` →
/// `Recovered{Docked}`, the child HWND contract, and close
/// convergence, never pixels.
fn real_session_recovery_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(session_recovery_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-session-timeout` body — the deadline-timeout child-HWND
/// lifecycle through [`editor_child_body`] (normal docked open;
/// the timeout drive lives in the observation).
fn session_timeout_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_child_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_session_timeout_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "ZERO SessionDeadlinePolicy + begin_detach + \
                              tick_all expired the in-flight detach into \
                              Failed{Timeout} on the real attached editor \
                              (events [Attached{Docked}, Failed{Timeout}, \
                              Closed]); the child HWND tore down on close",
                evidence: "session-timeout:deadline-policy-zero-tick",
                label: "session-timeout",
            },
        },
    )
}

/// `real-session-timeout` case: pre-flight requires
/// `NativePluginDock`, then the body drives the real attach chain
/// plus the deadline-timeout lifecycle — judged by
/// `Failed{Timeout}`, the child HWND contract, and close
/// convergence, never pixels.
fn real_session_timeout_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(session_timeout_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-editor-visibility` post-open observation: child-HWND
/// attach contract → `session.set_visibility(false)` through the
/// production `InProcessEditorOps` redeeming against the real slot
/// ledger → the session must land `Hidden{Docked}` and every
/// pre-hide child HWND must be dead (`removed()` → `DestroyWindow`
/// — `IPlugView` has no hide verb, so hide IS detach) →
/// `session.set_visibility(true)` → `Attached{Docked}` again and
/// the child contract must hold under a new attach generation →
/// `close` → `IsWindow(child) == 0` → the visibility event sequence
/// (`[Attached{Docked}, Hidden, Shown{Docked}, Closed]` accepted /
/// `[Attached{Docked}, Closed]` refused). An accepted op whose
/// hide/show oracle observed a mismatch is a contract failure,
/// never a `NotRun`. No pixel capture — the oracle is child-HWND
/// lifecycle + session state/events.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_editor_visibility_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);
    // Pre-hide child identities — the hide oracle proves every one
    // of them died before the show half re-observes the container.
    let pre_hide: Vec<u64> = observation
        .children
        .iter()
        .map(|child| child.hwnd)
        .collect();
    let pre_titles: Vec<String> = observation
        .children
        .iter()
        .map(|child| child.title.clone())
        .collect();

    let idle_probe =
        idle::Probe::start(PluginFormat::Vst3, container, &observation.children, steps);
    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    // An accepted cycle whose hide/show oracle observed a mismatch
    // is a contract failure — tracked separately so `verified`
    // (and thus the `Fail` verdict) sees it.
    let mut effect_ok = true;
    let mut state_ok = true;
    // Whether the show half of the cycle ran `Ok` — picks the honest
    // expected event tail.
    let mut shown = false;
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.set_visibility(&mut ops, false)
    }) {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": "editor_visibility",
                "verdict": "unsupported",
                "detail": "session.set_visibility(false) → \
                           InProcessEditorOps::set_visibility → \
                           HostCommand::SetGuiVisibility → the plugin \
                           declined hide — the defined \
                           EditorOpError::Unsupported",
            }));
            landing = OpLanding::Refused;
            // Contract: a refused hide leaves the session
            // `Attached{Docked}` — no `Hidden`/`Shown` may appear.
            let attached = sessions.session(session_id).is_some_and(|session| {
                matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
            });
            if attached {
                steps.push(json!({
                    "step": "session_state_after_op",
                    "verdict": "pass",
                    "state": "Attached{Docked}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_op",
                    "refused set_visibility did not leave Attached{Docked}",
                );
                state_ok = false;
            }
        }
        Some(Ok(())) => {
            landing = OpLanding::Accepted;
            steps.push(json!({
                "step": "editor_visibility_hide",
                "verdict": "pass",
                "detail": "set_visibility(false) accepted — verifying \
                           Hidden{Docked} and child-HWND teardown",
            }));
            // Contract: hide lands `Hidden{Docked}` with a `Hidden`
            // event (checked in the event tail below).
            let hidden = sessions.session(session_id).is_some_and(|session| {
                matches!(session.state(), EditorSessionState::Hidden { mode } if mode == AttachMode::Docked)
            });
            if hidden {
                steps.push(json!({
                    "step": "session_state_after_hide",
                    "verdict": "pass",
                    "state": "Hidden{Docked}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_hide",
                    "accepted hide did not land Hidden{Docked}",
                );
                state_ok = false;
            }
            // Hide effect oracle — `IPlugView` has no hide verb, so
            // hide IS `removed()` → `DestroyWindow`: every pre-hide
            // child must be dead and no live child may remain under
            // the container.
            if observation.supported {
                let survivors: Vec<String> = pre_hide
                    .iter()
                    .filter(|hwnd| oschild::is_alive(**hwnd))
                    .map(|hwnd| format!("hwnd={hwnd:#x}"))
                    .collect();
                let hidden_enum = match container {
                    Some(token) => oschild::observe(token),
                    None => oschild::empty(),
                };
                let live_remaining: Vec<String> = hidden_enum
                    .children
                    .iter()
                    .filter(|child| child.attach.alive)
                    .map(|child| format!("hwnd={:#x}", child.hwnd))
                    .collect();
                if survivors.is_empty() && live_remaining.is_empty() {
                    steps.push(json!({
                        "step": "editor_visibility_hide_effect",
                        "verdict": "pass",
                        "detail": "every pre-hide child HWND destroyed; \
                                   no live child remains under the container",
                        "pre_hwnds": pre_hide,
                    }));
                } else {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_hide_effect",
                        format!(
                            "accepted hide left live child HWND(s): {}",
                            survivors
                                .iter()
                                .chain(live_remaining.iter())
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                    );
                    effect_ok = false;
                }
            }
            if let Some(probe) = &idle_probe {
                probe.hidden(steps);
            }
            // Show half — the same verb surface in reverse. A show
            // refusal after an accepted hide is a contract break.
            match sessions.session_mut(session_id).map(|session| {
                let mut ops = real_editor_ops(gui, host, handle);
                session.set_visibility(&mut ops, true)
            }) {
                Some(Ok(())) => {
                    shown = true;
                    steps.push(json!({
                        "step": "editor_visibility_show",
                        "verdict": "pass",
                        "detail": "set_visibility(true) accepted — \
                                   verifying Attached{Docked} and the \
                                   child contract on the new generation",
                    }));
                    let attached = sessions.session(session_id).is_some_and(|session| {
                        matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
                    });
                    if attached {
                        steps.push(json!({
                            "step": "session_state_after_show",
                            "verdict": "pass",
                            "state": "Attached{Docked}",
                        }));
                    } else {
                        record_obs_fail(
                            steps,
                            &mut failure,
                            "session_state_after_show",
                            "accepted show did not land Attached{Docked}",
                        );
                        state_ok = false;
                    }
                    // Show effect oracle — the child contract must
                    // hold again; the new generation's attach title
                    // is recorded as recreation evidence (the old
                    // children are already proven dead above, so a
                    // live parented child under the container is
                    // necessarily a new window).
                    if observation.supported {
                        let (reshown, reshown_ok) =
                            observe_attached_children(container, steps, &mut failure);
                        attach_ok = attach_ok && reshown_ok;
                        let generation_advanced = !reshown.children.is_empty()
                            && reshown.children.iter().all(|child| {
                                !child.title.is_empty()
                                    && pre_titles.iter().all(|title| *title != child.title)
                            });
                        if reshown.children.is_empty() {
                            // `child_enumerated` already recorded the
                            // contract failure.
                            effect_ok = false;
                        } else {
                            steps.push(json!({
                                "step": "editor_visibility_show_effect",
                                "verdict": "pass",
                                "detail": "child contract re-established \
                                           under the container",
                                "pre_titles": pre_titles,
                                "post_titles": reshown
                                    .children
                                    .iter()
                                    .map(|child| child.title.clone())
                                    .collect::<Vec<_>>(),
                                "attach_generation_advanced": generation_advanced,
                            }));
                            if reshown_ok {
                                effect_confirmed = true;
                            } else {
                                effect_ok = false;
                            }
                        }
                        if let Some(probe) = &idle_probe {
                            probe.shown(&reshown.children, steps);
                        }
                        observation = reshown;
                    }
                }
                Some(Err(error)) => {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_show",
                        error.to_string(),
                    );
                    effect_ok = false;
                }
                None => {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_show",
                        "editor session vanished before set_visibility(true)",
                    );
                    effect_ok = false;
                }
            }
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, "editor_visibility", error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_visibility",
                "editor session vanished before set_visibility",
            );
        }
    }

    // Convergence — close (production `close_gui` → `removed()` →
    // `DestroyWindow`), post-detach `IsWindow(child) == 0`, and the
    // visibility-specific event sequence: refused keeps
    // `[Attached{Docked}, Closed]` (no `Hidden`/`Shown` may appear);
    // accepted hide+show produces
    // `[Attached{Docked}, Hidden, Shown{Docked}, Closed]`; an
    // accepted hide whose show failed produces
    // `[Attached{Docked}, Hidden, Closed]`.
    let close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);
    let detach_ok =
        !observation.supported || check_detached_children(&mut observation, steps, &mut failure);
    let expected: &[EditorSessionEvent] = if landing == OpLanding::Refused {
        ATTACH_CLOSE_EVENTS
    } else if shown {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Hidden,
            EditorSessionEvent::Shown {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Closed,
        ]
    } else {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Hidden,
            EditorSessionEvent::Closed,
        ]
    };
    let (events_ok, rendered) =
        check_session_converged(sessions, session_id, steps, &mut failure, expected);
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && events_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-editor-visibility` body — the hide/show observation
/// through [`editor_op_body`] (normal docked open; the op attempts
/// live in the observation).
fn editor_visibility_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    editor_op_body(
        gui,
        window,
        view,
        plugin,
        plugin_error,
        &EditorOpIdentity {
            pass_detail: "session.set_visibility(false→true) accepted through \
                          the REAL container lease; Hidden{Docked} destroyed \
                          every pre-hide child HWND (removed() → \
                          DestroyWindow) and Attached{Docked} re-established \
                          the child contract on a new attach generation, \
                          events [Attached{Docked}, Hidden, Shown{Docked}, \
                          Closed], and close convergence verified — no pixels",
            evidence: "editor-visibility:real-hide-show-cycle",
        },
        observe_editor_visibility_lifecycle,
    )
}

/// `real-editor-visibility` case: pre-flight requires
/// `NativePluginDock`, then the body drives the real attach chain
/// plus the `set_visibility` hide/show cycle — judged by the
/// child-HWND teardown/recreation oracles, session state, the
/// `Hidden`/`Shown` event pair, and close convergence, never pixels.
fn real_editor_visibility_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(editor_visibility_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// cases: real-session-crash / real-session-hang (Issue #886 —
//        out-of-process L1 editor session fault oracle)
// ---------------------------------------------------------------------

/// Frames per `host.process` block the crash/hang cases submit —
/// `u32` for the `EventList` frame counts.
const OOS_FRAMES_U32: u32 = 512;

/// `OOS_FRAMES_U32` as `usize` — buffer shapes.
const OOS_FRAMES: usize = OOS_FRAMES_U32 as usize;

/// Bounded poll for the `Failed`/`InstanceFailed` convergence — the
/// same 10 s bound the `l1_fault_test_plugin_e2e.rs` notification
/// waits use.
const OOS_NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);

/// Cap on armed-submit resends — the fire-and-forget L1 submit path
/// can drop a busy slot wholesale, events included (`dropped_submits`);
/// the fault event rides every call until a `dropped` delta of `0`
/// reports a landing. Crash/hang modes fire on the first landed
/// block, and the fixture keeps the *last* `Fault` event of a
/// block, so resends are idempotent (`ARM_RESEND_CALLS` precedent).
const OOS_ARM_RESEND_CALLS: u32 = 8;

/// `command_timeout` for the hang route — the wedged child can
/// never answer `SaveState`, so the probe must converge inside a
/// bound, not the 10 s default (`l1_fault_test_plugin_e2e.rs`'s
/// 500 ms pin).
const OOS_HANG_COMMAND_TIMEOUT: Duration = Duration::from_millis(500);

/// Consecutive substituted `process` outputs that prove the hang
/// wedge landed. The driver's command/submit drain is not FIFO
/// across channels, so a `SaveState` sent too early overtakes the
/// queued armed `BlockIn` and is answered before the wedge; the
/// probe must wait until the child's `serve_loop` is provably
/// inside the armed `process()` — observable only as a dead stop
/// of completed blocks (every call substitutes). A merely-slow
/// child keeps interleaving real completions and breaks the
/// streak.
const OOS_WEDGE_STREAK: u32 = 12;

/// The child-owned floating container class — `open_floating`'s
/// `RuviformL1GuiContainer` toplevel in the L1 child process
/// (`plugin-export/gui.rs`). The independent process snapshot attributes it
/// to the exact newly spawned dedicated runner.
const OOS_CONTAINER_CLASS: &str = "RuviformL1GuiContainer";

/// `test_editor`'s `Fault` parameter (`ParamId(0)`, plain `[0.0,9.0]`)
/// — `TestEditorProcessor` embeds `TestFaultProcessor`, so the
/// shared fault law applies (Issue #885).
const OOS_FAULT_PARAM: ParamId = ParamId(0);

/// `Fault` normalized value arming `abort` — plain `1.125` lands in
/// the `[1,2)` band; the armed block's `process()` calls
/// `std::process::abort()` inside the child.
const OOS_FAULT_ABORT: f64 = 0.125;

/// `Fault` normalized value arming `hang` — plain `3.375` lands in
/// the `[3,4)` band; the armed block's `process()` spins forever
/// inside the child.
const OOS_FAULT_HANG: f64 = 0.375;

/// The fault kind the shared body arms — the normalized `Fault`
/// value, the verdict's evidence marker prefix, and the hang leg's
/// probe behavior diverge per kind.
#[derive(Clone, Copy)]
enum OosFaultKind {
    /// `real-session-crash` — in-band `abort`: the armed block's
    /// `process()` never returns because the child process died.
    Crash,
    /// `real-session-hang` — in-band `hang`: the armed block's
    /// `process()` never returns because the child wedges inside
    /// it; the watchdog's `command_timeout`/`Timeout` convergence
    /// kills it.
    Hang,
}

/// `PluginHost::process` on the L1 route is fire-and-forget —
/// submits reach the child's shm queue asynchronously and a wedged
/// or dead child still yields `Ok(CONTINUE)` with substituted
/// (passthrough/silence) output. One block returns the result plus
/// the leg's `passthrough_submits`/`dropped_submits` deltas so the
/// arm knows whether this call's block — event included — reached
/// the child at all.
fn oos_host_block(
    host: &mut PluginHost,
    handle: PluginHandle,
    events: EventList<'_>,
) -> (Result<ProcessResult, HostError>, u64, u64) {
    let counters = |host: &PluginHost| {
        host.audio_counters(handle)
            .map_or((0, 0), |c| (c.passthrough_submits, c.dropped_submits))
    };
    let before = counters(host);
    let in_left = [0.5_f32; OOS_FRAMES];
    let in_right = [-0.25_f32; OOS_FRAMES];
    let input = [&in_left[..], &in_right[..]];
    let mut out_left = [0.0_f32; OOS_FRAMES];
    let mut out_right = [0.0_f32; OOS_FRAMES];
    let input_view = PlanarBufferView::new(&input[..]).expect("stereo input view");
    let inputs = [HostInput(&input_view)];
    let mut out_list = [&mut out_left[..], &mut out_right[..]];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).expect("stereo output view");
    let mut outputs = [HostOutput(&mut output_view)];
    let result = host.process(handle, &inputs, &mut outputs, events, None);
    let after = counters(host);
    (result, after.0 - before.0, after.1 - before.1)
}

/// One `Fault` `ParamValue` event at frame offset `0` — `normalized`
/// is the wire value (`plain = normalized × 9.0`).
fn oos_fault_event(normalized: f64) -> PluginEvent {
    PluginEvent::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: OOS_FAULT_PARAM,
            value: ParamValue::new(normalized).expect("normalized fault value is in [0,1]"),
        }),
    )
}

/// Drives the instance `Created → Processing`: `Initialize` +
/// `Activate` (48 kHz, block `1..=512`) + `StartProcessing`. The
/// first failure is recorded and the drive stops — every step that
/// ran is in `steps`.
fn oos_drive_to_processing(
    host: &mut PluginHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    let Some(config) = SampleRate::new(48_000)
        .ok()
        .and_then(|rate| ProcessConfig::new(rate, 1, OOS_FRAMES_U32).ok())
    else {
        record_obs_fail(
            steps,
            failure,
            "process_config",
            "ProcessConfig (48kHz, 1..=512) rejected",
        );
        return false;
    };
    for (name, command) in [
        ("initialize", HostCommand::Initialize { handle }),
        ("activate", HostCommand::Activate { handle, config }),
        ("start_processing", HostCommand::StartProcessing { handle }),
    ] {
        match host.execute(command) {
            Ok(_) => steps.push(json!({ "step": name, "verdict": "pass" })),
            Err(error) => {
                record_obs_fail(steps, failure, name, error.to_string());
                return false;
            }
        }
    }
    true
}

/// Submits `blocks` clean pass-through blocks, counting how many
/// the child actually rendered (`dropped == 0` *and* `passthrough
/// == 0` — a substituted block replays stale output, never delivery
/// evidence). Submit acceptance errors stop the count honestly —
/// the step reports the matched count, not a fabricated one.
fn oos_drive_clean_blocks(host: &mut PluginHost, handle: PluginHandle, blocks: u32) -> u32 {
    let empty = EventList::empty(OOS_FRAMES_U32);
    let mut matched = 0_u32;
    for _ in 0..blocks {
        std::thread::sleep(Duration::from_millis(5));
        let (result, passthrough, dropped) = oos_host_block(&mut *host, handle, empty);
        if result.is_err() {
            break;
        }
        if passthrough == 0 && dropped == 0 {
            matched += 1;
        }
    }
    matched
}

/// Arms `normalized` on the shared `Fault` parameter — the event
/// rides every submit until a `dropped` delta of `0` reports the
/// block (and its event) reached the child's queue. `true` on a
/// landing inside [`OOS_ARM_RESEND_CALLS`]; `false` is the honest
/// unarmed report — the case must not poll a fault that never
/// landed.
fn oos_arm_fault(host: &mut PluginHost, handle: PluginHandle, normalized: f64) -> bool {
    let events = [oos_fault_event(normalized)];
    for _ in 0..OOS_ARM_RESEND_CALLS {
        let list = EventList::new(&events, OOS_FRAMES_U32).expect("fixed fault event list");
        let (_result, _passthrough, dropped) = oos_host_block(&mut *host, handle, list);
        if dropped == 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Identify the actual newly spawned runner. The dedicated lane owns a single
/// direct child of the requested executable, never just any foreign PID.
fn new_runner_pid(before: &[u32], after: &[u32]) -> Option<u32> {
    let mut added = after.iter().copied().filter(|pid| !before.contains(pid));
    let pid = added.next()?;
    added.next().is_none().then_some(pid)
}

#[cfg(test)]
#[test]
fn runner_window_attribution_refuses_preexisting_or_ambiguous_children() {
    assert_eq!(new_runner_pid(&[11], &[11]), None);
    assert_eq!(new_runner_pid(&[11], &[11, 12]), Some(12));
    assert_eq!(new_runner_pid(&[11], &[11, 12, 13]), None);
}

/// Attribute a real embedded fixture editor by native class, immediate
/// parent, PID and UI-thread identity. Cross-process `GetWindowTextW` is
/// not a reliable child-control identity oracle; retain it as diagnostics.
fn fixture_child_matches(
    child: &ChildWindowFacts,
    observation: &ChildWindowObservation,
    pid: u32,
    editor_class: &str,
) -> bool {
    if !child.attach.parent_matches
        || !child.attach.alive
        || child.thread_id != observation.container_thread
    {
        return false;
    }
    let facts = oschild::inventory(child.hwnd);
    facts.alive
        && facts.process_id == Some(pid)
        && facts.thread_id == Some(observation.container_thread)
        && facts
            .class_name
            .as_ref()
            .is_ok_and(|class| class.as_str() == editor_class)
}

#[cfg(windows)]
#[cfg(test)]
#[expect(unsafe_code)]
fn spawn_fixture_owner() -> (u64, mpsc::Sender<()>, std::thread::JoinHandle<bool>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        TranslateMessage, WS_POPUP,
    };

    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (retire_tx, retire_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        // SAFETY: local class name; this thread owns and destroys the
        // independent hidden WS_POPUP. No interactive display required.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                320,
                240,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if ready_tx.send(hwnd as usize as u64).is_err() || hwnd.is_null() {
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
            return false;
        }
        // Cross-process parent/child messages must have a live owning
        // message pump while the test thread waits on the L1 wire.
        // Receiver disconnection also destroys the owner on test panic.
        loop {
            let mut msg = MSG::default();
            // SAFETY: MSG is writable; this thread dispatches its own
            // messages only, never messages from another queue.
            unsafe {
                while PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
            if !matches!(retire_rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                // SAFETY: the window still belongs to this owner thread.
                return unsafe { DestroyWindow(hwnd) } != 0;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    let owner = ready_rx
        .recv_timeout(OOS_NOTIFY_TIMEOUT)
        .expect("independent native owner ready");
    assert_ne!(owner, 0);
    (owner, retire_tx, thread)
}

#[cfg(windows)]
#[cfg(test)]
fn verify_real_fixture_owner_death(
    host: &mut PluginHost,
    handle: PluginHandle,
    pid: u32,
    editor_class: &str,
) {
    let (owner, retire, thread) = spawn_fixture_owner();
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(handle).unwrap();
    let session = sessions.session_mut(id).unwrap();
    let mut ops = L1EditorOps::with_redeemer(
        host,
        handle,
        Box::new(move |_| Ok(ParentLease::new(1, owner))),
    );
    session
        .open(
            &mut ops,
            &ParentSlotLease::new(0xFEED),
            editor_size(),
            AttachMode::Docked,
        )
        .unwrap();
    session.set_size(&mut ops, editor_size()).unwrap();
    let mut actual_child = None;
    assert!(wait_real_condition(
        || {
            actual_child = oschild::observe(owner)
                .children
                .into_iter()
                .find(|child| {
                    if !child.attach.parent_matches || !child.attach.alive {
                        return false;
                    }
                    let facts = oschild::inventory(child.hwnd);
                    facts.process_id == Some(pid)
                        && facts
                            .class_name
                            .as_ref()
                            .is_ok_and(|n| n.as_str() == editor_class)
                })
                .map(|child| child.hwnd);
            actual_child.is_some()
        },
        OOS_NOTIFY_TIMEOUT,
    ));
    let child = actual_child.unwrap();
    retire.send(()).unwrap();
    assert!(wait_real_condition(
        || thread.is_finished(),
        OOS_NOTIFY_TIMEOUT
    ));
    assert!(thread.join().unwrap());
    assert!(wait_real_condition(
        || !oschild::is_alive(owner) && !oschild::is_alive(child),
        OOS_NOTIFY_TIMEOUT,
    ));
    assert_eq!(
        session.set_size(&mut ops, editor_size()),
        Err(EditorSessionError::Ops(EditorOpError::WindowLost))
    );
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert!(session.concluded());
    assert_eq!(
        session.drain_events(),
        vec![
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked
            },
            EditorSessionEvent::Terminated {
                cause: SessionFailCause::WindowLost
            },
        ]
    );
    drop(ops);
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    assert!(host.try_recv_notification().is_none());
    sessions.end_session(id).unwrap();
    let next = sessions.begin_session(handle).unwrap();
    let session = sessions.session_mut(next).unwrap();
    session
        .open(
            &mut L1EditorOps::new(host, handle),
            &ParentSlotLease::new(0),
            editor_size(),
            AttachMode::Floating,
        )
        .unwrap();
    oos_observe_floating_window(pid, editor_class).unwrap();
    session.close(&mut L1EditorOps::new(host, handle)).unwrap();
    assert!(oos_wait_floating_gone(pid));
    eprintln!(
        "real ABI {editor_class}: native owner {owner} and editor {child} destroyed; WindowLost exactly once, same instance reopened"
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires built real VST3/CLAP fixture and L1 runner artifacts"]
fn native_l1_floating_window_roundtrip_real_abi() {
    for format in [PluginFormat::Vst3, PluginFormat::Clap] {
        let program = l1_runner_program(format).expect("dedicated L1 runner artifact");
        let fixture = PathBuf::from(&program)
            .parent()
            .expect("runner parent directory")
            .join(format.fixture_lib_name());
        let library = PluginLibrary::load(format, &fixture)
            .unwrap_or_else(|error| panic!("load real editor fixture: {error}"));
        let descriptor = library
            .descriptors()
            .iter()
            .find(|d| d.name == "test_editor")
            .copied()
            .expect("real test_editor descriptor");
        let mut host = PluginHost::new();
        let mut spec = OutOfProcessSpec::new(descriptor, program.clone());
        spec.isolation = OutOfProcessIsolation::Dedicated;
        host.register_out_of_process(spec).unwrap();
        let before = ospres::runner_children(&program).unwrap();
        let handle = oos_instantiate(&mut host, descriptor.id).unwrap();
        let pid = new_runner_pid(&before, &ospres::runner_children(&program).unwrap())
            .expect("one newly spawned dedicated runner");

        let mut steps = Vec::new();
        let mut failure = None;
        assert!(
            oos_drive_to_processing(&mut host, handle, &mut steps, &mut failure),
            "{failure:?}; {steps:?}"
        );
        let mut sessions = PluginEditorSessions::new();
        let id = sessions.begin_session(handle).unwrap();
        let session = sessions.session_mut(id).unwrap();
        session
            .open(
                &mut L1EditorOps::new(&mut host, handle),
                &ParentSlotLease::new(0),
                editor_size(),
                AttachMode::Floating,
            )
            .unwrap();
        let editor_class = format.editor_hwnd_class();
        let (container, observation) = oos_observe_floating_window(pid, editor_class).unwrap();
        let editor = observation
            .children
            .iter()
            .find(|child| fixture_child_matches(child, &observation, pid, editor_class))
            .expect("real embedded fixture child")
            .hwnd;
        // Open establishes the HWND; visibility is a separate explicit
        // verb in this ownerless topology. The native visibility flag is
        // not a claim about physical screen pixels or focus.
        for visible in [true, false, true] {
            session
                .set_visibility(&mut L1EditorOps::new(&mut host, handle), visible)
                .unwrap();
            assert!(wait_real_condition(
                || oschild::observe(container).children.iter().any(|child| {
                    child.hwnd == editor
                        && child.attach.alive
                        && child.attach.parent_matches
                        && child.attach.visible == visible
                }),
                OOS_NOTIFY_TIMEOUT,
            ));
        }
        eprintln!(
            "real ABI {}: runner={pid}, container={container}, children={}",
            descriptor.id,
            observation.children.len()
        );
        session
            .close(&mut L1EditorOps::new(&mut host, handle))
            .unwrap();
        assert!(oos_wait_floating_gone(pid));
        sessions.end_session(id).unwrap();
        verify_real_fixture_owner_death(&mut host, handle, pid, editor_class);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}

/// Bounded poll of the exact child and class. The general 256-window
/// presentation prefix is not an existence oracle. Both a missing and an
/// ambiguous container are errors, including for a hidden floating window.
fn oos_observe_floating_window(
    pid: u32,
    editor_class: &str,
) -> Result<(u64, ChildWindowObservation), String> {
    let deadline = Instant::now() + OOS_NOTIFY_TIMEOUT;
    loop {
        let windows = ospres::windows_for_process_class(pid, OOS_CONTAINER_CLASS)?;
        match windows.as_slice() {
            [window] => {
                let observation = oschild::observe(*window);
                if observation
                    .children
                    .iter()
                    .any(|child| fixture_child_matches(child, &observation, pid, editor_class))
                {
                    return Ok((*window, observation));
                }
            }
            [] => {}
            _ => {
                return Err(format!(
                    "runner pid {pid}: multiple floating containers {windows:?}"
                ));
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "runner pid {pid}: no unique floating container with real editor child inside the bound; last containers {windows:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Bounded polls for the instance's `Failed` convergence and its
/// `InstanceFailed` notification. Returns `(failed_ok, Option<(notified,
/// exit, cause)>)` — `failed_ok` is the `lifecycle_state == Failed`
/// observation; the notification tuple carries the notified handle so
/// the caller can pin attribution (`None` when none arrived inside the
/// bound). `try_recv` is the non-blocking drain — the poll sleeps
/// between reads.
fn oos_wait_failed_and_notification(
    host: &mut PluginHost,
    handle: PluginHandle,
) -> (bool, Option<(PluginHandle, ChildExit, FailureCause)>) {
    let deadline = Instant::now() + OOS_NOTIFY_TIMEOUT;
    let mut failed = false;
    while Instant::now() < deadline {
        if host.lifecycle_state(handle) == Some(LifecycleState::Failed) {
            failed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut notification = None;
    let deadline = Instant::now() + OOS_NOTIFY_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(HostNotification::InstanceFailed {
            handle: notified,
            exit,
            cause,
            ..
        }) = host.try_recv_notification()
        {
            notification = Some((notified, exit, cause));
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    (failed, notification)
}

// ---------------------------------------------------------------------
// real-session-rt-boundary helpers (Issue #920 — route (b) L1
// endpoint cross-thread pump)
// ---------------------------------------------------------------------

/// The pump thread's callback-cadence model — one activated block
/// period (512 frames @ 48 kHz ≈ 10.667 ms). The `std::thread`
/// pump is explicitly *not* a true RT callback: normal-priority OS
/// scheduling decides the real period, and the report records
/// measured wall time. The sleep sits outside the measured call —
/// per-call `endpoint.process` elapsed is the non-blocking
/// observation, the cadence only paces submits like a real driver
/// would.
const OOS_RT_PUMP_PERIOD: Duration = Duration::from_micros(10_667);

/// Pump call bound — the pump stops at this many
/// `endpoint.process` calls even if the UI side never raises the
/// stop flag (defensive ceiling; the verb window is far shorter).
const OOS_RT_PUMP_MAX_CALLS: u64 = 1024;

/// Pump wall-clock ceiling — with the call bound, the second leg
/// of the pump's own termination contract.
const OOS_RT_PUMP_DEADLINE: Duration = Duration::from_secs(15);

/// The gross-block detector bound on one `endpoint.process` call.
/// A live L1 leg does `try_push`/staging/`try_pop` only — µs-scale
/// — so a call over this bound means real blocking occurred. It is
/// deliberately *not* an RT-deadline claim: a normal-priority
/// `std::thread` inherits scheduling jitter the endpoint contract
/// does not cover.
const OOS_RT_CALL_BOUND: Duration = Duration::from_millis(250);

/// Join bound for the pump report — the "every call returned"
/// gate. `endpoint.process` cannot block by contract, so a report
/// that never lands inside the bound is a real wedge — recorded
/// `Fail`, never absorbed.
const OOS_RT_PUMP_JOIN_BOUND: Duration = Duration::from_secs(10);

/// Bounded observation window for one actual delivery while the editor is attached.
/// The paced pump may still be filling its lookahead or recovering backpressure
/// when the GUI verbs finish; a premature stop was not evidence of an RT fault.
const OOS_RT_ATTACHED_DELIVERY_BOUND: Duration = Duration::from_secs(2);

/// What the detached-leg pump thread observed — the cross-thread
/// half of `real-session-rt-boundary`'s oracle. Every field is a
/// measurement, never a claim: `calls`/`continued`/`errors` count
/// `endpoint.process` outcomes, `max_call_ns` is the worst
/// measured per-call wall time, `wall_ns` the whole pump window.
#[derive(Default)]
struct RtPumpReport {
    /// `endpoint.process` calls executed.
    calls: u64,
    /// Calls answered `Ok` with `ProcessStatus::Continue`.
    continued: u64,
    /// Calls answered `Err` or a non-`Continue` status.
    errors: u64,
    /// First non-`Continue` observation — the `Fail` detail seed.
    first_error: Option<String>,
    /// Worst measured per-call wall time (ns).
    max_call_ns: u64,
    /// Pump window wall time (ns).
    wall_ns: u64,
}

#[derive(Default)]
struct PumpProgress {
    started: AtomicU64,
    completed: AtomicU64,
}

/// The detached `RtLeg` drive — owns the checked-out
/// [`PluginEndpoint`] on a dedicated `std::thread` and calls
/// `endpoint.process` at the activated block cadence until `stop`
/// rises (or the call/wall bounds hit). This is the cross-thread
/// leg of Issue #920's (b) route: the same instance the UI thread
/// drives session verbs on, pumped through the public endpoint
/// contract.
///
/// Nothing here waits on the child: `endpoint.process` is the
/// documented RT-suitable surface (`try_push`/staging/`try_pop`
/// over the armed ring — never a wait, never an allocation on the
/// call path). Buffers and views are stack/borrowed per call — no
/// heap traffic in the loop; a view-construction failure counts as
/// an honest error, never a panic.
fn oos_rt_pump(
    mut endpoint: PluginEndpoint,
    stop: &AtomicBool,
    progress: &PumpProgress,
) -> RtPumpReport {
    let mut report = RtPumpReport::default();
    let wall = Instant::now();
    let in_left = [0.5_f32; OOS_FRAMES];
    let in_right = [-0.25_f32; OOS_FRAMES];
    let mut out_left = [0.0_f32; OOS_FRAMES];
    let mut out_right = [0.0_f32; OOS_FRAMES];
    while !stop.load(Ordering::Relaxed)
        && report.calls < OOS_RT_PUMP_MAX_CALLS
        && wall.elapsed() < OOS_RT_PUMP_DEADLINE
    {
        let input = [&in_left[..], &in_right[..]];
        let mut out_list = [&mut out_left[..], &mut out_right[..]];
        let Some((input_view, mut output_view)) = PlanarBufferView::new(&input[..])
            .ok()
            .zip(PlanarBufferViewMut::new(&mut out_list).ok())
        else {
            report.calls += 1;
            report.errors += 1;
            report
                .first_error
                .get_or_insert_with(|| "planar view construction failed".to_string());
            break;
        };
        let inputs = [HostInput(&input_view)];
        let mut outputs = [HostOutput(&mut output_view)];
        progress.started.fetch_add(1, Ordering::AcqRel);
        let started = Instant::now();
        let result = endpoint.process(
            &inputs,
            &mut outputs,
            EventList::empty(OOS_FRAMES_U32),
            None,
        );
        report.max_call_ns = report
            .max_call_ns
            .max(u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX));
        report.calls += 1;
        match result {
            Ok(result) if matches!(result.status, ProcessStatus::Continue) => {
                report.continued += 1;
            }
            Ok(result) => {
                report.errors += 1;
                report
                    .first_error
                    .get_or_insert_with(|| format!("unexpected status {:?}", result.status));
            }
            Err(error) => {
                report.errors += 1;
                report.first_error.get_or_insert_with(|| error.to_string());
            }
        }
        // Publish after the measured call and its accounting; the caller
        // may not treat an in-flight call as a real completed block.
        progress.completed.store(report.calls, Ordering::Release);
        std::thread::sleep(OOS_RT_PUMP_PERIOD);
    }
    report.wall_ns = u64::try_from(wall.elapsed().as_nanos()).unwrap_or(u64::MAX);
    report
}

/// Conservative lower bound: the drop and passthrough counters can refer to
/// the same call, so overlapping them is allowed only in the fail-safe
/// direction. Never infer a real delivery from a successful call's status.
fn pump_matched_lower_bound(calls: u64, passthrough: u64, dropped: u64) -> u64 {
    calls.saturating_sub(passthrough).saturating_sub(dropped)
}

#[cfg(test)]
#[test]
fn short_rt_pump_window_cannot_be_misreported_as_delivery() {
    assert_eq!(pump_matched_lower_bound(3, 2, 2), 0);
    assert_eq!(pump_matched_lower_bound(4, 2, 2), 0);
    assert_eq!(pump_matched_lower_bound(5, 2, 2), 1);
}

#[derive(Clone, Copy)]
struct PumpSample {
    calls: u64,
    passthrough: u64,
    dropped: u64,
}

impl PumpSample {
    fn new(calls: u64, counters: AudioCounterSnapshot) -> Self {
        Self {
            calls,
            passthrough: counters.passthrough_submits,
            dropped: counters.dropped_submits,
        }
    }

    fn at_attachment(progress: &PumpProgress, counters: AudioCounterSnapshot) -> Self {
        // Order the counter read against the pump's pre-call increment. An
        // already started call must not count as delivery after attachment.
        let started = progress.started.fetch_add(0, Ordering::AcqRel);
        Self::new(started, counters)
    }

    fn matched_since(self, start: Self) -> u64 {
        pump_matched_lower_bound(
            self.calls.saturating_sub(start.calls),
            self.passthrough.saturating_sub(start.passthrough),
            self.dropped.saturating_sub(start.dropped),
        )
    }

    fn delivery(self, pump: Option<Self>, attached: Option<Self>) -> Option<u64> {
        let matched = self.matched_since(attached?);
        (matched > 0 && self.matched_since(pump?) > 0).then_some(matched)
    }
}

#[cfg(test)]
#[test]
fn rt_pump_stop_requires_both_delivery_windows() {
    let sample = |calls, passthrough, dropped| PumpSample {
        calls,
        passthrough,
        dropped,
    };
    let pump = Some(sample(0, 0, 0));
    let attached = Some(sample(4, 3, 2));
    let early = sample(5, 3, 2);
    assert_eq!(early.delivery(pump, attached), None);
    let next = sample(6, 3, 2);
    assert_eq!(next.delivery(pump, attached), Some(2));
    assert_eq!(next.delivery(pump, Some(next)), None);
    assert_eq!(next.delivery(None, attached), None);
    assert_eq!(next.delivery(pump, None), None);
}

#[cfg(test)]
#[test]
fn rt_pump_attachment_excludes_a_call_in_progress() {
    let progress = PumpProgress::default();
    let counters = AudioCounterSnapshot::default();
    let pump = Some(PumpSample::new(0, counters));
    progress.started.fetch_add(1, Ordering::AcqRel);
    let attached = Some(PumpSample::at_attachment(&progress, counters));
    assert_eq!(PumpSample::new(1, counters).delivery(pump, attached), None);
    assert_eq!(
        PumpSample::new(2, counters).delivery(pump, attached),
        Some(1)
    );
}

/// Both windows must prove delivery at the same endpoint. Read completed
/// calls before counters so an in-flight call can only reduce the bound.
fn wait_attached_pump_delivery(
    host: &PluginHost,
    handle: PluginHandle,
    completed: &AtomicU64,
    pump: Option<PumpSample>,
    attached: Option<PumpSample>,
) -> Option<u64> {
    let deadline = Instant::now() + OOS_RT_ATTACHED_DELIVERY_BOUND;
    loop {
        let calls = completed.load(Ordering::Acquire);
        let end = PumpSample::new(calls, host.audio_counters(handle)?);
        if let Some(matched) = end.delivery(pump, attached) {
            return Some(matched);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(OOS_RT_PUMP_PERIOD);
    }
}

/// The same untruncated PID/class query proves absence after `CloseGui`.
/// A native observation error cannot produce a successful close verdict.
fn oos_wait_floating_gone(pid: u32) -> bool {
    let deadline = Instant::now() + OOS_NOTIFY_TIMEOUT;
    loop {
        match ospres::windows_for_process_class(pid, OOS_CONTAINER_CLASS) {
            Ok(windows) if windows.is_empty() => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Records one session verb's step row driven under the running
/// pump. `Ok` answers cleanly; the plugin's defined
/// `EditorOpError::Unsupported` refusal is recorded `unsupported`
/// — the command channel still answered, so it is cross-thread
/// liveness evidence, never a failure. Only a real `Err`/`None`
/// lands in `failure`. Returns `true` only on a clean `Ok` — the
/// caller tracks which state-changing events (`Hidden`/`Shown`)
/// the verb stream must replay.
fn oos_verb_step(
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
    name: &str,
    result: Option<Result<(), EditorSessionError>>,
) -> bool {
    match result {
        Some(Ok(())) => {
            steps.push(json!({ "step": name, "verdict": "pass" }));
            true
        }
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": name,
                "verdict": "unsupported",
                "detail": "the plugin declined the verb — a defined refusal, \
                           still an answered verb under the pump",
            }));
            false
        }
        Some(Err(error)) => {
            record_obs_fail(steps, failure, name, error.to_string());
            false
        }
        None => {
            record_obs_fail(steps, failure, name, "session vanished mid-verb");
            false
        }
    }
}

/// The shared Issue #886 out-of-process session body: dedicated L1
/// child on the session-probed route → `test_editor` floating
/// attach → child-window oracle → in-band `Fault` arm →
/// convergence (`Failed` + exactly one `InstanceFailed`) →
/// `notify_terminated(HostLost)` → `[Attached{Floating},
/// Terminated{HostLost}]` → `Closed`+concluded → notification
/// drain + `Destroy` + lane-survival pin. `hang` additionally pins
/// the wedged-leg probe (`SaveState` → `Err(CommandTimeout)` at
/// `command_timeout`, `cause: Timeout`, substituted passthrough
/// accrual = the watchdog kill).
#[expect(clippy::too_many_lines)]
fn oos_session_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    route: Option<&OosRoute>,
    kind: OosFaultKind,
) -> ScenarioOutcome {
    let mut steps: Vec<Value> = Vec::new();
    let mut failure: Option<String> = None;
    let mut extras = Map::new();
    let mut cleanup: Vec<String> = Vec::new();

    let Some(_plugin) = plugin else {
        return match plugin_error {
            Some(unavailable) if unavailable.prerequisite => not_run(format!(
                "plugin artifact unavailable: {}",
                unavailable.detail
            )),
            Some(unavailable) => fail(format!(
                "plugin artifact failed to load: {}",
                unavailable.detail
            )),
            None => not_run("plugin artifact unavailable".to_string()),
        };
    };
    let Some(route) = route else {
        // Unreachable in practice — the capability claim follows the
        // probe, so `run_scenario` pre-flights `Unsupported` before
        // this body ever sees `None`. A claimed-but-routeless lane
        // is a wiring defect, reported honestly as `Fail`.
        return fail(
            "OutOfProcessPluginHost was claimed but no probed route was recorded".to_string(),
        );
    };

    // --- route spawn + instantiate -------------------------------
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(route.descriptor, route.program.clone());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    if matches!(kind, OosFaultKind::Hang) {
        spec.command_timeout = OOS_HANG_COMMAND_TIMEOUT;
    }
    if let Err(error) = host.register_out_of_process(spec) {
        steps.push(json!({
            "step": "register_route",
            "verdict": "fail",
            "error": error.to_string(),
        }));
        let mut outcome = fail(format!("register_route: {error}"));
        outcome.observed = Some(json!({ "steps": steps }));
        return outcome;
    }
    steps.push(json!({ "step": "register_route", "verdict": "pass" }));

    let before = match ospres::runner_children(&route.program) {
        Ok(before) => before,
        Err(error) => return fail(format!("runner process baseline: {error}")),
    };
    let handle = match oos_instantiate(&mut host, route.descriptor.id) {
        Ok(handle) => {
            steps.push(json!({ "step": "instantiate", "verdict": "pass" }));
            handle
        }
        Err(detail) => {
            record_obs_fail(&mut steps, &mut failure, "instantiate", detail.clone());
            let mut outcome = fail(failure.take().expect("recorded failure"));
            outcome.observed = Some(json!({ "steps": steps }));
            return outcome;
        }
    };
    extras.insert("plugin_id".to_string(), json!(route.descriptor.id));
    let runner_pid = match ospres::runner_children(&route.program) {
        Ok(after) => new_runner_pid(&before, &after),
        Err(error) => {
            record_obs_fail(&mut steps, &mut failure, "runner_pid", error);
            None
        }
    };
    if let Some(pid) = runner_pid {
        steps.push(json!({ "step": "runner_pid", "verdict": "pass", "pid": pid }));
    } else if failure.is_none() {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "runner_pid",
            "dedicated runner process is absent or ambiguous",
        );
    }

    // --- negotiated GUI_FLOATING gate (claim condition d re-checked
    // on the case's own spawn) -----------------------------------
    let floating = host
        .negotiated_gui_capabilities(handle)
        .map(|mask| mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0);
    match floating {
        Ok(true) => steps.push(json!({
            "step": "gui_floating_negotiated",
            "verdict": "pass",
        })),
        other => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "gui_floating_negotiated",
                format!("expected advertised GUI_FLOATING bit, got {other:?}"),
            );
        }
    }

    // --- Processing drive + a few matched clean blocks ----------
    let processing_ok = oos_drive_to_processing(&mut host, handle, &mut steps, &mut failure);
    let clean = if processing_ok {
        oos_drive_clean_blocks(&mut host, handle, 16)
    } else {
        0
    };
    if processing_ok && clean >= 4 {
        steps.push(json!({
            "step": "clean_blocks",
            "verdict": "pass",
            "matched": clean,
        }));
    } else if processing_ok {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "clean_blocks",
            format!("only {clean} matched clean blocks of 16 submits"),
        );
    }
    extras.insert("clean_blocks".to_string(), json!(clean));

    // --- floating editor session --------------------------------
    let mut sessions = PluginEditorSessions::new();
    let mut session_id = None;
    let mut attached_ok = false;
    if failure.is_none() {
        match sessions.begin_session(handle) {
            Ok(id) => {
                session_id = Some(id);
                steps.push(json!({
                    "step": "begin_session",
                    "verdict": "pass",
                    "session": session_id_json(id),
                }));
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, "begin_session", error.to_string());
            }
        }
    }
    if let Some(id) = session_id {
        let open_result = sessions.session_mut(id).map(|session| {
            session.open(
                &mut L1EditorOps::new(&mut host, handle),
                &ParentSlotLease::new(0),
                editor_size(),
                AttachMode::Floating,
            )
        });
        match open_result {
            Some(Ok(_capabilities)) => {
                attached_ok = true;
                steps.push(json!({
                    "step": "session_open_floating",
                    "verdict": "pass",
                    "session": session_id_json(id),
                }));
            }
            Some(Err(error)) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "session_open_floating",
                    error.to_string(),
                );
            }
            None => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "session_open_floating",
                    "session vanished before open",
                );
            }
        }
    }

    // --- child-owned floating window oracle ----------------------
    // The container toplevel lives in the *child* process —
    // the independent query attributes it by the newly spawned runner PID and class;
    // `oschild::observe` then enumerates the fixture's editor child
    // HWND under it (query-only Win32, cross-process safe).
    if attached_ok {
        match runner_pid
            .ok_or_else(|| "no proven runner PID".to_string())
            .and_then(|pid| oos_observe_floating_window(pid, route.editor_class))
        {
            Ok((container, observation)) => {
                let child_hwnds: Vec<u64> = observation.children.iter().map(|c| c.hwnd).collect();
                extras.insert("floating_container_hwnd".to_string(), json!(container));
                extras.insert("floating_children".to_string(), json!(child_hwnds));
                if child_hwnds.is_empty() {
                    record_obs_fail(
                        &mut steps,
                        &mut failure,
                        "floating_child_window",
                        "RuviformL1GuiContainer found but has no editor child HWND",
                    );
                } else {
                    steps.push(json!({
                        "step": "floating_child_window",
                        "verdict": "pass",
                        "container": container,
                        "children": child_hwnds,
                    }));
                }
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, "floating_child_window", error);
            }
        }
    }

    // --- fault arm (the first landed block fires inside the child)
    let mut armed = false;
    if failure.is_none() && attached_ok {
        let normalized = match kind {
            OosFaultKind::Crash => OOS_FAULT_ABORT,
            OosFaultKind::Hang => OOS_FAULT_HANG,
        };
        armed = oos_arm_fault(&mut host, handle, normalized);
        if armed {
            steps.push(json!({
                "step": "fault_armed",
                "verdict": "pass",
                "normalized": normalized,
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "fault_armed",
                format!("the armed submit never landed within {OOS_ARM_RESEND_CALLS} calls"),
            );
        }
    }

    // --- hang leg probe: wedge-landed wait, then SaveState times
    // out into Err(CommandTimeout) at the command deadline -------
    if matches!(kind, OosFaultKind::Hang) && armed {
        let passthrough_before = host
            .audio_counters(handle)
            .map_or(0, |c| c.passthrough_submits);
        // The wedge is observable only through the data plane: the
        // armed `BlockIn` rides the child's stdin FIFO, and the
        // driver's command/submit drain lets a command overtake
        // queued submits — a `SaveState` sent before the wedge
        // lands is answered (the fixture's defined `Unsupported`),
        // never timing out and never converging the child. Drive
        // clean submits until `OOS_WEDGE_STREAK` consecutive
        // substituted outputs prove the child's `serve_loop` is
        // inside the armed `process()` — a merely-slow child keeps
        // interleaving real completions and breaks the streak.
        let wedge_deadline = Instant::now() + OOS_NOTIFY_TIMEOUT;
        let mut streak = 0_u32;
        let mut wedge_landed = false;
        let mut wedge_probe_blocks = 0_u32;
        while Instant::now() < wedge_deadline {
            let (result, passthrough, _dropped) =
                oos_host_block(&mut host, handle, EventList::empty(OOS_FRAMES_U32));
            if result.is_err() {
                break;
            }
            wedge_probe_blocks += 1;
            if passthrough > 0 {
                streak += 1;
                if streak >= OOS_WEDGE_STREAK {
                    wedge_landed = true;
                    break;
                }
            } else {
                streak = 0;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        extras.insert("wedge_probe_blocks".to_string(), json!(wedge_probe_blocks));
        if wedge_landed {
            steps.push(json!({
                "step": "wedge_landed",
                "verdict": "pass",
                "streak": streak,
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "wedge_landed",
                format!(
                    "no {OOS_WEDGE_STREAK}-call substituted-output streak inside the bound \
                     ({wedge_probe_blocks} probe blocks)"
                ),
            );
        }
        match host.execute(HostCommand::SaveState { handle }) {
            Err(HostError::CommandTimeout) => {
                steps.push(json!({
                    "step": "save_state_probe_ipc_timeout",
                    "verdict": "pass",
                }));
            }
            other => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "save_state_probe_ipc_timeout",
                    format!(
                        "expected Err(HostError::CommandTimeout) on the wedged child, got {other:?}"
                    ),
                );
            }
        }
        let passthrough_after = host
            .audio_counters(handle)
            .map_or(0, |c| c.passthrough_submits);
        let passthrough_delta = passthrough_after.saturating_sub(passthrough_before);
        extras.insert(
            "passthrough_submits_delta".to_string(),
            json!(passthrough_delta),
        );
        // The wedged-leg substituted-output accrual is the
        // watchdog-kill evidence (`l1:watchdog-kill`): submits that
        // produced no matched child block prove the leg kept
        // answering while the child's `process()` spun — zero means
        // the wedge was never actually exercised.
        if passthrough_delta > 0 {
            steps.push(json!({
                "step": "wedged_leg_passthrough",
                "verdict": "pass",
                "delta": passthrough_delta,
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "wedged_leg_passthrough",
                "no substituted-output accrual while the child was wedged",
            );
        }
    }

    // --- convergence: Failed + exactly one InstanceFailed -------
    // The wait runs whenever the fault armed — even when the hang
    // probe answered an unexpected shape, the convergence
    // observation is evidence (and the `cause` check below still
    // pins `Timeout` for hang).
    let mut converged = false;
    if armed {
        let (failed, notification) = oos_wait_failed_and_notification(&mut host, handle);
        if failed {
            steps.push(json!({
                "step": "instance_failed",
                "verdict": "pass",
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "instance_failed",
                "instance never reached LifecycleState::Failed inside the bound",
            );
        }
        match notification {
            Some((notified, exit, cause)) => {
                let attribution_ok = notified == handle;
                let cause_ok = match kind {
                    OosFaultKind::Hang => cause == FailureCause::Timeout,
                    OosFaultKind::Crash => true,
                };
                if attribution_ok && cause_ok {
                    steps.push(json!({
                        "step": "instance_failed_notification",
                        "verdict": "pass",
                        "exit_code": exit.code,
                        "exit_signal": exit.signal,
                        "cause": format!("{cause:?}"),
                    }));
                    converged = true;
                } else {
                    record_obs_fail(
                        &mut steps,
                        &mut failure,
                        "instance_failed_notification",
                        format!(
                            "expected InstanceFailed{{handle, cause:{}}} got \
                             (attribution:{attribution_ok}, cause:{cause:?})",
                            if matches!(kind, OosFaultKind::Hang) {
                                "Timeout"
                            } else {
                                "any"
                            }
                        ),
                    );
                }
                extras.insert("exit_code".to_string(), json!(exit.code));
                extras.insert("exit_signal".to_string(), json!(exit.signal));
                extras.insert("cause".to_string(), json!(format!("{cause:?}")));
            }
            None => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "instance_failed_notification",
                    "InstanceFailed notification never arrived inside the bound",
                );
            }
        }
        // exactly-once — a second notification is a lane-invariant
        // violation, not a drain convenience.
        if host.try_recv_notification().is_none() {
            steps.push(json!({
                "step": "notification_exactly_once",
                "verdict": "pass",
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "notification_exactly_once",
                "a second host notification arrived — exactly-once violated",
            );
        }
    }

    // --- session termination: notify_terminated(HostLost) →
    // [Attached{Floating}, Terminated{HostLost}] → Closed ---------
    let mut session_ok = false;
    if converged
        && attached_ok
        && let Some(id) = session_id
    {
        sessions.notify_terminated(handle, SessionFailCause::HostLost);
        steps.push(json!({
            "step": "notify_terminated",
            "verdict": "pass",
            "cause": "host-lost",
        }));
        let (converged_ok, rendered) = check_session_converged(
            &mut sessions,
            id,
            &mut steps,
            &mut failure,
            &[
                EditorSessionEvent::Attached {
                    mode: AttachMode::Floating,
                },
                EditorSessionEvent::Terminated {
                    cause: SessionFailCause::HostLost,
                },
            ],
        );
        extras.insert("events".to_string(), json!(rendered));
        // exactly-once — the first notify removed the instance
        // binding, so a repeated notify (or any late callback)
        // emits nothing.
        sessions.notify_terminated(handle, SessionFailCause::HostLost);
        let after = sessions
            .session_mut(id)
            .map_or_else(Vec::new, PluginEditorSession::drain_events);
        if after.is_empty() {
            steps.push(json!({
                "step": "notify_terminated_again",
                "verdict": "pass",
                "result": "no-op",
            }));
            session_ok = converged_ok;
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "notify_terminated_again",
                format!(
                    "second notify_terminated produced events: {:?}",
                    events_debug(&after)
                ),
            );
        }
    }

    // --- teardown: Destroy frees the Failed slot bounded, the
    // concluded session retires, and the host's command surface +
    // the lane window must still answer (AC3 lane survival) ------
    let mut teardown_ok = true;
    match host.execute(HostCommand::Destroy { handle }) {
        Ok(_) => {
            steps.push(json!({ "step": "destroy", "verdict": "pass" }));
            cleanup.push("instance-destroyed".to_string());
        }
        Err(error) => {
            // A wedged child the watchdog has not yet reaped can
            // refuse Destroy — bound the teardown with kill_child
            // (the same defined route the design names as the crash
            // trigger) and retry once.
            let _ = host.kill_child(handle);
            match host.execute(HostCommand::Destroy { handle }) {
                Ok(_) => {
                    steps.push(json!({
                        "step": "destroy",
                        "verdict": "pass",
                        "after": "kill_child",
                    }));
                    cleanup.push("instance-destroyed-after-kill".to_string());
                }
                Err(retry) => {
                    record_obs_fail(
                        &mut steps,
                        &mut failure,
                        "destroy",
                        format!("{error} (retry after kill_child: {retry})"),
                    );
                    teardown_ok = false;
                }
            }
        }
    }
    if host.lifecycle_state(handle).is_none() {
        steps.push(json!({ "step": "slot_freed", "verdict": "pass" }));
    } else {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "slot_freed",
            "instance handle still resolves after Destroy",
        );
        teardown_ok = false;
    }
    if let Some(id) = session_id {
        match sessions.end_session(id) {
            Ok(()) => cleanup.push("session-ended".to_string()),
            Err(error) => {
                cleanup.push(format!("session-end-failed: {error}"));
            }
        }
    }
    match host.execute(HostCommand::Scan) {
        Ok(HostReply::Scanned(_)) => {
            steps.push(json!({ "step": "host_survives", "verdict": "pass" }));
        }
        other => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "host_survives",
                format!("Scan returned {other:?} after the child died"),
            );
            teardown_ok = false;
        }
    }
    match gui.window_geometry(window) {
        Ok(_) => {
            steps.push(json!({ "step": "lane_window_alive", "verdict": "pass" }));
        }
        Err(error) => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "lane_window_alive",
                format!("lane window stopped answering: {error}"),
            );
            teardown_ok = false;
        }
    }
    match gui.settle() {
        Ok(()) => {
            steps.push(json!({ "step": "lane_settles", "verdict": "pass" }));
        }
        Err(error) => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "lane_settles",
                format!("lane window queue stopped draining: {error}"),
            );
            teardown_ok = false;
        }
    }

    extras.insert("steps".to_string(), json!(steps));
    extras.insert("cleanup".to_string(), json!(cleanup));
    extras.insert("isolation".to_string(), json!("dedicated-out-of-process"));

    let verified = failure.is_none() && session_ok && teardown_ok;
    let mut outcome = if verified {
        ScenarioOutcome::new(ScenarioVerdict::Pass)
    } else {
        fail(failure.unwrap_or_else(|| "out-of-process session fault oracle violated".to_string()))
    };
    outcome.observed = Some(Value::Object(extras));
    if verified {
        match kind {
            OosFaultKind::Crash => {
                outcome
                    .evidence
                    .push("session:crash:out-of-process".to_string());
            }
            OosFaultKind::Hang => {
                outcome
                    .evidence
                    .push("session:hang:out-of-process".to_string());
                outcome.evidence.push("l1:watchdog-kill".to_string());
            }
        }
        outcome.evidence.push("l1:instance-failed".to_string());
        outcome
            .evidence
            .push("session:terminated:host-lost".to_string());
    }
    outcome
}

/// `real-session-crash` (Issue #886): `test_editor` runs inside a
/// dedicated L1 child on the session-probed route; `session.
/// open(Floating)` attaches the editor into the child-owned
/// `RuviformL1GuiContainer` toplevel (observed by class +
/// foreign-pid attribution). The in-band `Fault` `abort` kill —
/// the fixture's representative crash — converges the instance to
/// `Failed` with exactly one `InstanceFailed`; the lane drains it,
/// notifies `Terminated{HostLost}`, and observes `Closed` +
/// `concluded`, then proves the lane survived (host `Scan`, lane
/// window geometry + settle). The verdict is `Pass`/`Fail` — the
/// capability-gated `Unsupported` is the pre-flight verdict when
/// the lane never proved the route, never this body's verdict.
fn real_session_crash_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let route = ctx.oos;
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(oos_session_body(
            gui,
            window,
            plugin,
            plugin_error,
            route,
            OosFaultKind::Crash,
        ))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

/// `real-session-hang` (Issue #886): the same dedicated L1 route
/// and floating attach as `real-session-crash`, but the armed
/// `Fault` `hang` wedges the child's `process()` forever — the
/// audio leg keeps answering `Ok(CONTINUE)` on substituted output
/// while the non-session `SaveState` probe hits `command_timeout`
/// → `Err(HostError::CommandTimeout)`. The watchdog kills the child
/// (`passthrough_submits` accrual is its evidence), the instance
/// converges `Failed{cause: Timeout}` with exactly one
/// `InstanceFailed`, and the session observes
/// `Terminated{HostLost}` → `Closed` + lane survival. The verdict
/// is `Pass`/`Fail` — a wedged child that never converges, a
/// different cause, or a duplicate notification is `Fail`, never
/// the old in-process `Unsupported`.
fn real_session_hang_case(ctx: &mut RealDockContext<'_>, spec: &ScenarioSpec) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let route = ctx.oos;
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(oos_session_body(
            gui,
            window,
            plugin,
            plugin_error,
            route,
            OosFaultKind::Hang,
        ))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

// ---------------------------------------------------------------------
// cases: real-session-rt-* (Issue #874 — real-window RT
//        non-interference oracle)
// ---------------------------------------------------------------------

/// Frames per interleaved `host.process` block (`u32` — `EventList`
/// frame counts); well inside the activated `1..=512` block range.
const RT_BLOCK_FRAMES_U32: u32 = 8;

/// `RT_BLOCK_FRAMES_U32` as `usize` — buffer shapes.
const RT_BLOCK_FRAMES: usize = RT_BLOCK_FRAMES_U32 as usize;

/// Input sample every block feeds — the fixtures' pass-through
/// contract makes `output == input` the bit-exact DSP oracle.
const RT_INPUT: f32 = 0.5;

/// `test_fault`'s armed `rt_alloc` marker — `f32::from(0xC8)`; the
/// fixture writes it into `output[0][0]` on every `process` while the
/// fault is armed (`fault.rs`'s `RT_ALLOC_FILL`).
const RT_FAULT_MARKER: f32 = 200.0;

/// `test_fault`'s `Fault` parameter — `ParamId(0)` over plain range
/// `[0.0,9.0]`; `rt_alloc` occupies the `[5,6)` band, armed by normalized
/// `0.625` (plain `5.625`).
const RT_FAULT_PARAM: ParamId = ParamId(0);

/// Normalized value arming `rt_alloc` — plain `5.625` lands inside the
/// `[5,6)` band.
const RT_FAULT_ARM_VALUE: f64 = 0.625;

/// The RT leg's shared gate — every interleaved block appends its
/// wall time and the first contract violation lands in `failure`.
/// Shared through `RefCell` because `attempt_real_attach` invokes the
/// case's drive/observe closures in turn; the trace is read once the
/// attempt returns.
#[derive(Default)]
struct RtTrace {
    /// First violated RT block contract (`label: detail`) — merges
    /// into the case's `Fail` detail and gates `verified`.
    failure: Option<String>,
    /// `wall_ns` per executed block — observed timing data only,
    /// never a verdict input.
    walls_ns: Vec<u128>,
}

/// Executes one `host.process` block on the scenario caller thread —
/// stack-allocated mono buffers wrapped in the erased
/// `HostInput`/`HostOutput` views, so nothing in the measured path
/// allocates or blocks. `wall_ns` is wall time around the call:
/// observed data, never a verdict input.
fn rt_process_block(
    host: &mut InProcessHost,
    handle: PluginHandle,
    events: &[PluginEvent],
) -> (
    Result<ProcessResult, HostError>,
    [f32; RT_BLOCK_FRAMES],
    u128,
) {
    let input = [RT_INPUT; RT_BLOCK_FRAMES];
    let mut output = [0.0_f32; RT_BLOCK_FRAMES];
    let event_list = if events.is_empty() {
        EventList::empty(RT_BLOCK_FRAMES_U32)
    } else {
        // The fixed arming sequences below are defined-valid lists —
        // construction cannot fail.
        EventList::new(events, RT_BLOCK_FRAMES_U32).expect("fixed RT event list")
    };
    let started = Instant::now();
    let result = {
        let in_list = [&input[..]];
        let input_view = PlanarBufferView::new(&in_list).expect("fixed mono input view");
        let inputs = [HostInput(&input_view)];
        let mut out_list = [&mut output[..]];
        let mut output_view =
            PlanarBufferViewMut::new(&mut out_list).expect("fixed mono output view");
        let mut outputs = [HostOutput(&mut output_view)];
        host.process(handle, &inputs, &mut outputs, event_list, None)
    };
    (result, output, started.elapsed().as_nanos())
}

/// Executes one block through [`rt_process_block`] and records the
/// verdict row in `steps`. `armed: Some(true)` expects the
/// `rt_alloc` marker at `output[0][0]` plus tail pass-through (the
/// `test_fault` negative control); `Some(false)`/`None` expects
/// bit-exact pass-through. The block's `wall_ns` lands in `trace`
/// either way; the first violated contract lands in `trace.failure`.
/// Returns whether the block met the contract (`Ok` + `Continue` +
/// expected output shape).
fn rt_record_block(
    host: &mut InProcessHost,
    handle: PluginHandle,
    events: &[PluginEvent],
    armed: Option<bool>,
    label: &'static str,
    steps: &mut Vec<Value>,
    trace: &mut RtTrace,
) -> bool {
    let (result, output, wall_ns) = rt_process_block(host, handle, events);
    trace.walls_ns.push(wall_ns);
    let marker = output[0] == RT_FAULT_MARKER;
    let passthrough = output == [RT_INPUT; RT_BLOCK_FRAMES];
    let tail_passthrough = output[1..] == [RT_INPUT; RT_BLOCK_FRAMES][1..];
    let shape_ok = match armed {
        Some(true) => marker && tail_passthrough,
        _ => passthrough,
    };
    let mut row = json!({
        "step": label,
        "pass_through": passthrough,
        "marker": marker,
        "first_sample": output[0],
        "wall_ns": wall_ns,
    });
    if let Some(armed) = armed {
        row["armed_expected"] = json!(armed);
    }
    let ok = match &result {
        Ok(result) => {
            row["status"] = json!(format!("{:?}", result.status));
            row["tail_frames"] = json!(result.tail_frames);
            matches!(result.status, ProcessStatus::Continue) && shape_ok
        }
        Err(error) => {
            row["error"] = json!(error.to_string());
            false
        }
    };
    row["verdict"] = Value::from(if ok { "pass" } else { "fail" });
    if !ok && trace.failure.is_none() {
        trace.failure = Some(match &result {
            Ok(result) => format!(
                "{label}: status {:?}, pass_through={passthrough}, marker={marker}",
                result.status
            ),
            Err(error) => format!("{label}: process block rejected: {error}"),
        });
    }
    steps.push(row);
    ok
}

/// One lifecycle command recorded as a step row — `Ok`/`Err` both
/// honest; the first `Err` lands in `failure`.
fn rt_command_step(
    host: &mut InProcessHost,
    command: HostCommand,
    label: &'static str,
    steps: &mut Vec<Value>,
    failure: &mut Option<String>,
) -> bool {
    match host.execute(command) {
        Ok(reply) => {
            steps.push(json!({
                "step": label,
                "verdict": "pass",
                "reply": format!("{reply:?}"),
            }));
            true
        }
        Err(error) => {
            if failure.is_none() {
                *failure = Some(format!("{label}: {error}"));
            }
            steps.push(json!({
                "step": label,
                "verdict": "fail",
                "error": error.to_string(),
            }));
            false
        }
    }
}

/// Unwinds the instance to `Initialized` — `attempt_real_attach`'s
/// trailing `Destroy` is only legal below `Activated`. Failures are
/// recorded honestly into `trace`.
fn rt_restore_initialized(
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    trace: &mut RtTrace,
) -> bool {
    if !matches!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    ) {
        return true;
    }
    let mut ok = rt_command_step(
        host,
        HostCommand::StopProcessing { handle },
        "rt_stop_processing",
        steps,
        &mut trace.failure,
    );
    ok = rt_command_step(
        host,
        HostCommand::Deactivate { handle },
        "rt_deactivate",
        steps,
        &mut trace.failure,
    ) && ok;
    ok
}

/// Best-effort teardown for an instance left alive when the attach
/// attempt failed before `observe_open` could unwind it (slot or
/// session setup refused): `attempt_real_attach`'s trailing
/// `Destroy` is a silent no-op on a `Processing`/`Activated`
/// instance, so the lane finishes the honest sequence here.
/// `Some(ok)` when teardown work ran, `None` when the instance was
/// already gone (the normal path — `observe_open` unwound and the
/// attach teardown destroyed it).
fn rt_teardown_if_alive(
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    trace: &mut RtTrace,
) -> Option<bool> {
    match host.lifecycle_state(handle) {
        Some(LifecycleState::Processing) => {
            let mut ok = rt_command_step(
                host,
                HostCommand::StopProcessing { handle },
                "rt_stop_processing",
                steps,
                &mut trace.failure,
            );
            ok &= rt_command_step(
                host,
                HostCommand::Deactivate { handle },
                "rt_deactivate",
                steps,
                &mut trace.failure,
            );
            ok &= rt_command_step(
                host,
                HostCommand::Destroy { handle },
                "rt_destroy",
                steps,
                &mut trace.failure,
            );
            Some(ok)
        }
        Some(LifecycleState::Activated) => {
            let mut ok = rt_command_step(
                host,
                HostCommand::Deactivate { handle },
                "rt_deactivate",
                steps,
                &mut trace.failure,
            );
            ok &= rt_command_step(
                host,
                HostCommand::Destroy { handle },
                "rt_destroy",
                steps,
                &mut trace.failure,
            );
            Some(ok)
        }
        Some(_) => Some(rt_command_step(
            host,
            HostCommand::Destroy { handle },
            "rt_destroy",
            steps,
            &mut trace.failure,
        )),
        None => None,
    }
}

/// `observed.rt` summary — executed block count, frames-per-block,
/// and the max/total wall times. Observation only: wall times are
/// evidence context, never a verdict input.
fn rt_summary_json(trace: &RtTrace) -> Value {
    json!({
        "blocks": trace.walls_ns.len(),
        "block_frames": RT_BLOCK_FRAMES,
        "wall_ns_max": trace.walls_ns.iter().max(),
        "wall_ns_total": trace.walls_ns.iter().sum::<u128>(),
    })
}

/// The `real-session-rt-samethread` open drive — `rt_pre_open`
/// baseline block, `session.open(Docked)` through the real lease
/// (the same step row `drive_open_docked` emits), then the
/// `rt_post_open` block spanning the verb. A refused/failed open
/// unwinds `Processing` back to `Initialized` so the attach
/// teardown's `Destroy` stays legal.
#[expect(clippy::too_many_arguments)]
fn drive_open_rt_samethread(
    gui: &RealOsGuiTest,
    host: &mut InProcessHost,
    handle: PluginHandle,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    parent_slot_lease: ParentSlotLease,
    steps: &mut Vec<Value>,
    rt_trace: &RefCell<RtTrace>,
) -> Option<Result<EditorCapabilities, EditorSessionError>> {
    rt_record_block(
        host,
        handle,
        &[],
        None,
        "rt_pre_open",
        steps,
        &mut rt_trace.borrow_mut(),
    );
    let open_result =
        open_session_docked(gui, host, handle, sessions, session_id, parent_slot_lease);
    // The same `session.open(Docked)` row `drive_open_docked` emits —
    // verdict mapping and `failed_unsupported` unchanged.
    let failed_unsupported = session_failed_unsupported(sessions, session_id);
    let (open_verdict, open_detail) = match &open_result {
        Some(Ok(_)) => ("pass", "editor capabilities returned".to_string()),
        Some(Err(error)) => {
            let verdict = if matches!(error, EditorSessionError::Ops(EditorOpError::Unsupported)) {
                "unsupported"
            } else {
                "fail"
            };
            (verdict, error.to_string())
        }
        None => ("fail", "editor session vanished before open".to_string()),
    };
    steps.push(json!({
        "step": "session.open(Docked)",
        "verdict": open_verdict,
        "detail": open_detail,
        "failed_unsupported": failed_unsupported,
    }));
    rt_record_block(
        host,
        handle,
        &[],
        None,
        "rt_post_open",
        steps,
        &mut rt_trace.borrow_mut(),
    );
    if !matches!(open_result, Some(Ok(_))) {
        rt_restore_initialized(host, handle, steps, &mut rt_trace.borrow_mut());
    }
    open_result
}

/// `real-session-rt-samethread` post-open observation — the shared
/// child-HWND contract plus the interleaved DSP oracle:
/// `rt_attached_1` after child enumeration, a `set_size` resize verb
/// through the production `InProcessEditorOps` (its landing is a
/// defined convergence — recorded, never itself the verdict),
/// `rt_attached_2` spanning it, the shared close/detach/converge
/// checks, `rt_post_close` across `session.close`, then
/// `rt_processing_state` proving the instance never left
/// `Processing`.
#[expect(clippy::too_many_arguments)]
fn observe_rt_samethread_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
    rt_trace: &RefCell<RtTrace>,
) -> ChildVerification {
    /// The resize request the DSP must survive — the same real verb
    /// `real-editor-resize` oracles on geometry.
    const RESIZE: EditorSize = EditorSize {
        width: 800.0,
        height: 600.0,
    };
    let mut failure: Option<String> = None;
    let (mut observation, attach_ok) = observe_attached_children(container, steps, &mut failure);
    rt_record_block(
        host,
        handle,
        &[],
        None,
        "rt_attached_1",
        steps,
        &mut rt_trace.borrow_mut(),
    );

    // The real resize verb — its landing is a defined convergence
    // (accepted, or the defined `Unsupported` refusal), recorded for
    // evidence; the DSP oracle is the block that spans it.
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.set_size(&mut ops, RESIZE)
    }) {
        Some(Ok(())) => {
            steps.push(json!({
                "step": "editor_resize",
                "verdict": "pass",
                "detail": "set_size accepted — the resize verb ran through \
                           the real lease while the instance stayed Processing",
            }));
        }
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": "editor_resize",
                "verdict": "unsupported",
                "detail": "session.set_size → the plugin declined resize \
                           (canResize) — the defined EditorOpError::Unsupported",
            }));
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, "editor_resize", error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_resize",
                "editor session vanished mid-observation",
            );
        }
    }
    rt_record_block(
        host,
        handle,
        &[],
        None,
        "rt_attached_2",
        steps,
        &mut rt_trace.borrow_mut(),
    );

    let (close_ok, detach_ok, converged_ok, rendered) = conclude_editor_session(
        &mut observation,
        sessions,
        session_id,
        host,
        handle,
        steps,
        &mut failure,
        ATTACH_CLOSE_EVENTS,
    );
    rt_record_block(
        host,
        handle,
        &[],
        None,
        "rt_post_close",
        steps,
        &mut rt_trace.borrow_mut(),
    );

    // The instance must still be `Processing` — the session verbs
    // never tore the DSP lane down.
    let state = host.lifecycle_state(handle);
    let processing_ok = matches!(state, Some(LifecycleState::Processing));
    if !processing_ok {
        rt_trace.borrow_mut().failure.get_or_insert_with(|| {
            format!("rt_processing_state: lifecycle {state:?}, not Processing")
        });
    }
    steps.push(json!({
        "step": "rt_processing_state",
        "verdict": if processing_ok { "pass" } else { "fail" },
        "lifecycle": format!("{state:?}"),
    }));

    // Unwind `Processing` → `Initialized` so the attach teardown's
    // trailing `Destroy` stays legal.
    rt_restore_initialized(host, handle, steps, &mut rt_trace.borrow_mut());

    ChildVerification {
        supported: observation.supported,
        verified: attach_ok && close_ok && detach_ok && converged_ok && processing_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// The `real-session-rt-samethread` verdict identity.
static RT_SAMETHREAD_CASE: ChildCaseIdentity<'static> = ChildCaseIdentity {
    pass_detail: "test_editor stayed in Processing across every real session \
                  verb — open/set_size/close ran through the real lease while \
                  interleaved host.process blocks all returned Continue with \
                  bit-exact pass-through output",
    evidence: "session-rt-samethread:dsp-survives-real-window-verbs",
    label: "RT non-interference",
};

/// `real-session-rt-samethread` body — `editor_child_body`'s sibling:
/// the same production attach chain, but `test_editor` is driven to
/// `Processing` first and `host.process` blocks interleave every real
/// session verb (Issue #874 same-thread leg). The DSP oracle is
/// per-block `Continue` + bit-exact pass-through + `Processing`
/// maintained; the session oracle is the shared child-HWND/close/
/// converge contract.
fn session_rt_samethread_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    let (mut host, handle) = match prepare_editor_host(plugin, plugin_error) {
        Ok(pair) => pair,
        Err(outcome) => return *outcome,
    };

    let mut steps = Vec::new();
    // `process` is only legal from `Processing` — the oracle's own
    // prerequisite; a refusal is the honest outcome, never fabricated
    // blocks.
    if let Err(error) = host.execute(HostCommand::StartProcessing { handle }) {
        steps.push(json!({
            "step": "start_processing",
            "verdict": "fail",
            "error": error.to_string(),
        }));
        let _ = host.execute(HostCommand::Deactivate { handle });
        let _ = host.execute(HostCommand::Destroy { handle });
        let mut outcome = host_error_outcome("start_processing", error);
        outcome.observed = Some(json!({ "steps": steps }));
        return outcome;
    }
    steps.push(json!({ "step": "start_processing", "verdict": "pass" }));

    let rt_trace = RefCell::new(RtTrace::default());
    let (attempt, mut cleanup, verification) = attempt_real_attach(
        gui,
        window,
        view,
        &mut host,
        handle,
        &mut steps,
        AttachDrive {
            drive_open: |gui: &RealOsGuiTest,
                         host: &mut InProcessHost,
                         handle: PluginHandle,
                         sessions: &mut PluginEditorSessions,
                         session_id: PluginEditorSessionId,
                         lease: ParentSlotLease,
                         steps: &mut Vec<Value>| {
                drive_open_rt_samethread(
                    gui, host, handle, sessions, session_id, lease, steps, &rt_trace,
                )
            },
            observe_open: |gui: &RealOsGuiTest,
                           container: Option<u64>,
                           lease_raw: u64,
                           sessions: &mut PluginEditorSessions,
                           session_id: PluginEditorSessionId,
                           host: &mut InProcessHost,
                           handle: PluginHandle,
                           steps: &mut Vec<Value>| {
                observe_rt_samethread_lifecycle(
                    gui, container, lease_raw, sessions, session_id, host, handle, steps, &rt_trace,
                )
            },
        },
    );
    let mut rt_trace = rt_trace.into_inner();

    // The attach teardown's trailing `Destroy` is a silent no-op on a
    // `Processing` instance — finish the honest sequence when the
    // attempt failed before observe could unwind it.
    if let Some(ok) = rt_teardown_if_alive(&mut host, handle, &mut steps, &mut rt_trace) {
        cleanup.push(if ok {
            "rt-instance-teardown".to_string()
        } else {
            "rt-instance-teardown-failed".to_string()
        });
    }

    let mut verification = verification;
    if let Some(verification) = verification.as_mut() {
        // The RT gate spans every block the drive and observe ran.
        verification.verified &= rt_trace.failure.is_none();
        if verification.failure.is_none() {
            verification.failure.clone_from(&rt_trace.failure);
        }
        if let Value::Object(extras) = &mut verification.extras {
            extras.insert("rt".to_string(), rt_summary_json(&rt_trace));
        }
    }
    child_attempt_outcome(
        &attempt,
        verification.as_ref(),
        &RT_SAMETHREAD_CASE,
        &steps,
        &cleanup,
    )
}

/// `real-session-rt-samethread` case: pre-flight requires
/// `NativePluginDock`, then the body drives `test_editor` to
/// `Processing` and runs the production attach chain with
/// `host.process` blocks interleaved around every session verb —
/// the Issue #874 same-thread RT non-interference oracle.
fn real_session_rt_samethread_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(session_rt_samethread_body(
            gui,
            window,
            view,
            plugin,
            plugin_error,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-session-rt-fault` body — the negative-control leg. The
/// `test_fault` class shares `test_editor`'s cdylib: resolved from
/// the same `Vst3Library`'s `descriptors()`, driven to `Processing`,
/// then `rt_alloc` is armed/disarmed through in-block `ParamValue`
/// events. The oracle proves the observation path catches a known
/// `process()`-time heap allocation: `output[0][0] == 200.0` exactly
/// while armed. Only `rt_alloc` is used — `abort`/`exit`/`hang` are
/// process-killing and stay `Unsupported` boundary (`real-session-
/// crash`/`real-session-hang`).
#[expect(clippy::too_many_lines)]
fn session_rt_fault_body(
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
) -> ScenarioOutcome {
    let Some((library, _artifact)) = plugin else {
        return match plugin_error {
            Some(unavailable) if unavailable.prerequisite => not_run(format!(
                "plugin artifact unavailable: {}",
                unavailable.detail
            )),
            Some(unavailable) => fail(format!(
                "plugin artifact failed to load: {}",
                unavailable.detail
            )),
            None => not_run("plugin artifact unavailable".to_string()),
        };
    };
    let Some(descriptor) = library
        .descriptors()
        .iter()
        .find(|descriptor| descriptor.name == "test_fault")
    else {
        // `test_fault` shares `test_editor`'s cdylib — its absence is
        // a stale-artifact environment gap (`NotRun` +
        // `environment_blocked`), never a lane verdict.
        let mut outcome = not_run(
            "test_fault descriptor missing from the loaded test-plugin cdylib \
             — the negative-control leg needs the fault fixture"
                .to_string(),
        );
        outcome.observed = Some(json!({
            "observed": "environment_blocked",
            "detail": "test_fault descriptor missing",
        }));
        return outcome;
    };
    let fault_plugin_id = descriptor.id.to_string();
    let mut steps = Vec::new();
    let mut host = InProcessHost::new();
    library.register_factories(&mut host);
    let handle = match activate_test_gain(&mut host, &fault_plugin_id) {
        Ok(handle) => handle,
        Err(error) => return host_error_outcome("activate(test_fault)", error),
    };
    if let Err(error) = host.execute(HostCommand::StartProcessing { handle }) {
        steps.push(json!({
            "step": "start_processing",
            "verdict": "fail",
            "error": error.to_string(),
        }));
        let _ = host.execute(HostCommand::Deactivate { handle });
        let _ = host.execute(HostCommand::Destroy { handle });
        let mut outcome = host_error_outcome("start_processing", error);
        outcome.observed = Some(json!({ "steps": steps }));
        return outcome;
    }
    steps.push(json!({ "step": "start_processing", "verdict": "pass" }));

    let arm = [PluginEvent::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: RT_FAULT_PARAM,
            value: ParamValue::new(RT_FAULT_ARM_VALUE).expect("0.625 normalized"),
        }),
    )];
    let disarm = [PluginEvent::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: RT_FAULT_PARAM,
            value: ParamValue::new(0.0).expect("0.0 normalized"),
        }),
    )];
    let mut trace = RtTrace::default();
    let mut ok = rt_record_block(
        &mut host,
        handle,
        &[],
        Some(false),
        "rt_fault_baseline",
        &mut steps,
        &mut trace,
    );
    ok = rt_record_block(
        &mut host,
        handle,
        &arm,
        Some(true),
        "rt_fault_armed",
        &mut steps,
        &mut trace,
    ) && ok;
    ok = rt_record_block(
        &mut host,
        handle,
        &[],
        Some(true),
        "rt_fault_still_armed",
        &mut steps,
        &mut trace,
    ) && ok;
    ok = rt_record_block(
        &mut host,
        handle,
        &disarm,
        Some(false),
        "rt_fault_disarmed",
        &mut steps,
        &mut trace,
    ) && ok;
    ok = rt_record_block(
        &mut host,
        handle,
        &[],
        Some(false),
        "rt_fault_post_disarm",
        &mut steps,
        &mut trace,
    ) && ok;

    // Defined teardown — `Processing` → `Initialized` → `Destroyed`.
    for (command, label) in [
        (HostCommand::StopProcessing { handle }, "rt_stop_processing"),
        (HostCommand::Deactivate { handle }, "rt_deactivate"),
        (HostCommand::Destroy { handle }, "rt_destroy"),
    ] {
        ok = rt_command_step(&mut host, command, label, &mut steps, &mut trace.failure) && ok;
    }

    let extras = json!({
        "rt_fault": {
            "plugin_id": fault_plugin_id,
            "fault": "rt_alloc",
            "arm_value": RT_FAULT_ARM_VALUE,
            "marker": RT_FAULT_MARKER,
        },
        "rt": rt_summary_json(&trace),
    });
    steps_outcome(
        &steps,
        if ok {
            Ok(extras)
        } else {
            Err(trace
                .failure
                .unwrap_or_else(|| "rt fault oracle mismatch".to_string()))
        },
        "test_fault rt_alloc armed the known process()-time heap \
         allocation and the observation path caught its \
         output[0][0] == 200.0 marker exactly while armed \
         (baseline/armed/still-armed/disarmed/post-disarm sequence)",
        &["session-rt-fault:oracle-catches-rt-alloc"],
    )
}

/// `real-session-rt-fault` case: pre-flight requires
/// `NativePluginDock`, then the body runs the `test_fault` marker
/// sequence — the Issue #874 negative control proving the
/// observation path can catch a known `process()`-time allocation.
fn real_session_rt_fault_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |_gui| {
        Ok(session_rt_fault_body(plugin, plugin_error))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// `real-session-rt-boundary` body — Issue #920's (b) route, the
/// crash/hang `oos_session_body` sibling. Dedicated L1 child on
/// the session-probed route → `Processing` → `prepare_endpoint`
/// checks the `RtLeg` out into a `Send` `PluginEndpoint` → a
/// `std::thread` pump drives `endpoint.process` at the activated
/// block cadence → the UI thread runs the floating session
/// lifecycle (`begin_session` → `open(Floating)` → child-window
/// oracle → `set_size`/`set_visibility`/`set_focus` verbs) on the
/// *same* instance through `L1EditorOps` → pump stops → the leg
/// returns and `host.process` resumes → `close` converges on the
/// driven event stream → defined teardown + lane survival.
///
/// Oracles (verdict inputs, each step-recorded): every pump call
/// must return inside the join bound with `Ok(CONTINUE)` per the
/// defined output table and stay under the gross-block bound;
/// session verbs must answer while the pump runs (a plugin's
/// defined `Unsupported` refusal still proves the channel);
/// `host.process` must answer the defined `EndpointUnavailable`
/// while the leg is checked out and resume `Ok` after the drop;
/// `audio_counters` must account for the submitted blocks
/// (substituted output — the first `lookahead_blocks` underflow
/// included — and backpressure drops are recorded, `results_
/// failed`/`results_dropped` must stay zero and at least one
/// block must land); the session must converge exactly on the
/// driven event stream; the lane window must still answer.
#[expect(clippy::too_many_lines)]
fn oos_rt_boundary_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    plugin: Option<&PluginPair>,
    plugin_error: Option<&PluginUnavailable>,
    route: Option<&OosRoute>,
) -> ScenarioOutcome {
    let mut steps: Vec<Value> = Vec::new();
    let mut failure: Option<String> = None;
    let mut extras = Map::new();
    let mut cleanup: Vec<String> = Vec::new();

    let Some(_plugin) = plugin else {
        return match plugin_error {
            Some(unavailable) if unavailable.prerequisite => not_run(format!(
                "plugin artifact unavailable: {}",
                unavailable.detail
            )),
            Some(unavailable) => fail(format!(
                "plugin artifact failed to load: {}",
                unavailable.detail
            )),
            None => not_run("plugin artifact unavailable".to_string()),
        };
    };
    let Some(route) = route else {
        // Unreachable in practice — the capability claim follows
        // the probe, so `run_scenario` pre-flights `Unsupported`
        // before this body ever sees `None`.
        return fail(
            "OutOfProcessPluginHost was claimed but no probed route was recorded".to_string(),
        );
    };

    // --- route spawn + instantiate (the crash/hang precedent) --
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(route.descriptor, route.program.clone());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    if let Err(error) = host.register_out_of_process(spec) {
        steps.push(json!({
            "step": "register_route",
            "verdict": "fail",
            "error": error.to_string(),
        }));
        let mut outcome = fail(format!("register_route: {error}"));
        outcome.observed = Some(json!({ "steps": steps }));
        return outcome;
    }
    steps.push(json!({ "step": "register_route", "verdict": "pass" }));

    let before = match ospres::runner_children(&route.program) {
        Ok(before) => before,
        Err(error) => return fail(format!("runner process baseline: {error}")),
    };
    let handle = match oos_instantiate(&mut host, route.descriptor.id) {
        Ok(handle) => {
            steps.push(json!({ "step": "instantiate", "verdict": "pass" }));
            handle
        }
        Err(detail) => {
            record_obs_fail(&mut steps, &mut failure, "instantiate", detail.clone());
            let mut outcome = fail(failure.take().expect("recorded failure"));
            outcome.observed = Some(json!({ "steps": steps }));
            return outcome;
        }
    };
    extras.insert("plugin_id".to_string(), json!(route.descriptor.id));
    let runner_pid = match ospres::runner_children(&route.program) {
        Ok(after) => new_runner_pid(&before, &after),
        Err(error) => {
            record_obs_fail(&mut steps, &mut failure, "runner_pid", error);
            None
        }
    };
    if let Some(pid) = runner_pid {
        steps.push(json!({ "step": "runner_pid", "verdict": "pass", "pid": pid }));
    } else if failure.is_none() {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "runner_pid",
            "dedicated runner process is absent or ambiguous",
        );
    }

    // --- negotiated GUI_FLOATING re-check on this spawn --------
    let floating = host
        .negotiated_gui_capabilities(handle)
        .map(|mask| mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0);
    match floating {
        Ok(true) => steps.push(json!({
            "step": "gui_floating_negotiated",
            "verdict": "pass",
        })),
        other => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "gui_floating_negotiated",
                format!("expected advertised GUI_FLOATING bit, got {other:?}"),
            );
        }
    }

    // --- Processing drive + matched clean blocks on the
    // in-place leg (the baseline the detached leg is checked
    // against) -------------------------------------------------
    let processing_ok = oos_drive_to_processing(&mut host, handle, &mut steps, &mut failure);
    let clean = if processing_ok {
        oos_drive_clean_blocks(&mut host, handle, 16)
    } else {
        0
    };
    if processing_ok && clean >= 4 {
        steps.push(json!({
            "step": "clean_blocks",
            "verdict": "pass",
            "matched": clean,
        }));
    } else if processing_ok {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "clean_blocks",
            format!("only {clean} matched clean blocks of 16 submits"),
        );
    }
    extras.insert("clean_blocks".to_string(), json!(clean));

    // --- endpoint mint: the RtLeg checks out of the instance ---
    let endpoint = if failure.is_none() {
        match host.prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: OOS_FRAMES_U32,
                channels: 2,
            },
        ) {
            Ok(endpoint) => {
                steps.push(json!({
                    "step": "endpoint_mint",
                    "verdict": "pass",
                    "latency_frames": endpoint.latency_frames(),
                }));
                extras.insert(
                    "endpoint_latency_frames".to_string(),
                    json!(endpoint.latency_frames()),
                );
                Some(endpoint)
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, "endpoint_mint", error.to_string());
                None
            }
        }
    } else {
        None
    };

    // --- defined rejections while the leg is checked out ------
    // `host.process` must answer `EndpointUnavailable` (the
    // processing surface moved to the endpoint); a second mint
    // must answer the same. Both are step-verified, never assumed.
    if endpoint.is_some() {
        let (result, _passthrough, _dropped) =
            oos_host_block(&mut host, handle, EventList::empty(OOS_FRAMES_U32));
        match result {
            Err(HostError::EndpointUnavailable) => {
                steps.push(json!({
                    "step": "host_process_checked_out",
                    "verdict": "pass",
                    "reply": "EndpointUnavailable",
                }));
            }
            Ok(result) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "host_process_checked_out",
                    format!(
                        "in-place process answered Ok({:?}) while the leg was \
                         checked out — the checkout seat contract broke",
                        result.status
                    ),
                );
            }
            Err(error) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "host_process_checked_out",
                    format!("expected Err(EndpointUnavailable), got {error}"),
                );
            }
        }
        match host.prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: OOS_FRAMES_U32,
                channels: 2,
            },
        ) {
            Err(HostError::EndpointUnavailable) => {
                steps.push(json!({
                    "step": "endpoint_second_mint_refused",
                    "verdict": "pass",
                    "reply": "EndpointUnavailable",
                }));
            }
            Err(error) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "endpoint_second_mint_refused",
                    format!("expected Err(EndpointUnavailable), got {error}"),
                );
            }
            Ok(second) => {
                // Contract violation — a second leg minted while
                // the first is checked out. Drop it so the
                // instance is not left half-attached, then fail
                // honestly.
                drop(second);
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "endpoint_second_mint_refused",
                    "a second endpoint minted while the leg was checked out",
                );
            }
        }
    }

    // --- spawn the pump thread: the endpoint moves to the
    // detached-leg owner ----------------------------------------
    let counters_before = if endpoint.is_some() && failure.is_none() {
        host.audio_counters(handle)
    } else {
        None
    };
    let stop = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(PumpProgress::default());
    let (report_tx, report_rx) = mpsc::channel::<RtPumpReport>();
    let pump_thread = if failure.is_none() {
        endpoint.map(|endpoint| {
            let stop = Arc::clone(&stop);
            let progress = Arc::clone(&progress);
            std::thread::spawn(move || {
                let report = oos_rt_pump(endpoint, &stop, &progress);
                // The send is the join signal — a dead receiver
                // only means the caller already gave up.
                let _ = report_tx.send(report);
            })
        })
    } else {
        None
    };
    let pump_started = pump_thread.is_some();
    if pump_started {
        steps.push(json!({ "step": "pump_thread_spawned", "verdict": "pass" }));
    }

    // --- the cross-thread window: floating session verbs while
    // the pump drives `endpoint.process` on the same instance ---
    let mut sessions = PluginEditorSessions::new();
    let mut session_id = None;
    let mut attached_ok = false;
    let mut hid = false;
    let mut shown = false;
    if pump_started && failure.is_none() {
        match sessions.begin_session(handle) {
            Ok(id) => {
                session_id = Some(id);
                steps.push(json!({
                    "step": "begin_session",
                    "verdict": "pass",
                    "session": session_id_json(id),
                }));
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, "begin_session", error.to_string());
            }
        }
    }
    if let Some(id) = session_id {
        let open_result = sessions.session_mut(id).map(|session| {
            session.open(
                &mut L1EditorOps::new(&mut host, handle),
                &ParentSlotLease::new(0),
                editor_size(),
                AttachMode::Floating,
            )
        });
        match open_result {
            Some(Ok(_capabilities)) => {
                attached_ok = true;
                steps.push(json!({
                    "step": "session_open_floating",
                    "verdict": "pass",
                    "session": session_id_json(id),
                }));
            }
            Some(Err(error)) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "session_open_floating",
                    error.to_string(),
                );
            }
            None => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "session_open_floating",
                    "session vanished before open",
                );
            }
        }
    }

    let attached_start = if attached_ok {
        host.audio_counters(handle)
            .map(|counters| PumpSample::at_attachment(&progress, counters))
    } else {
        None
    };

    // --- child-owned floating window oracle — the same class +
    // exact child PID attribution the crash/hang cases use ---------
    if attached_ok {
        match runner_pid
            .ok_or_else(|| "no proven runner PID".to_string())
            .and_then(|pid| oos_observe_floating_window(pid, route.editor_class))
        {
            Ok((container, observation)) => {
                let child_hwnds: Vec<u64> = observation.children.iter().map(|c| c.hwnd).collect();
                extras.insert("floating_container_hwnd".to_string(), json!(container));
                extras.insert("floating_children".to_string(), json!(child_hwnds));
                if child_hwnds.is_empty() {
                    record_obs_fail(
                        &mut steps,
                        &mut failure,
                        "floating_child_window",
                        "RuviformL1GuiContainer found but has no editor child HWND",
                    );
                } else {
                    steps.push(json!({
                        "step": "floating_child_window",
                        "verdict": "pass",
                        "container": container,
                        "children": child_hwnds,
                    }));
                }
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, "floating_child_window", error);
            }
        }

        // --- session verbs under the running pump — the
        // command channel must answer while the RT leg is
        // detached and pumping. `set_size`/`set_focus` carry no
        // session state; hide→show must replay `Hidden`/`Shown`
        // in the event stream. ------------------------------
        if let Some(id) = session_id {
            let size = EditorSize {
                width: 720.0,
                height: 540.0,
            };
            let _ = oos_verb_step(
                &mut steps,
                &mut failure,
                "session_set_size",
                sessions.session_mut(id).map(|session| {
                    session.set_size(&mut L1EditorOps::new(&mut host, handle), size)
                }),
            );
            hid = oos_verb_step(
                &mut steps,
                &mut failure,
                "session_hide",
                sessions.session_mut(id).map(|session| {
                    session.set_visibility(&mut L1EditorOps::new(&mut host, handle), false)
                }),
            );
            shown = hid
                && oos_verb_step(
                    &mut steps,
                    &mut failure,
                    "session_show",
                    sessions.session_mut(id).map(|session| {
                        session.set_visibility(&mut L1EditorOps::new(&mut host, handle), true)
                    }),
                );
            let _ = oos_verb_step(
                &mut steps,
                &mut failure,
                "session_set_focus",
                sessions.session_mut(id).map(|session| {
                    session.set_focus(&mut L1EditorOps::new(&mut host, handle), true)
                }),
            );
        }
    }

    if attached_ok && failure.is_none() {
        let matched = wait_attached_pump_delivery(
            &host,
            handle,
            &progress.completed,
            counters_before.map(|counters| PumpSample::new(0, counters)),
            attached_start,
        );
        if let Some(matched) = matched {
            steps.push(json!({
                "step": "attached_pump_delivery",
                "verdict": "pass",
                "matched_lower_bound": matched,
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "attached_pump_delivery",
                "delivery not proven in both the attached interval and the full pump window",
            );
        }
    }

    // --- stop the pump; the join bound is the "every call
    // returned" gate ---------------------------------------------
    let mut pump_report: Option<RtPumpReport> = None;
    let mut pump_ok = false;
    if let Some(join) = pump_thread {
        stop.store(true, Ordering::Relaxed);
        match report_rx.recv_timeout(OOS_RT_PUMP_JOIN_BOUND) {
            Ok(report) => {
                let joined_ok = join.join().is_ok();
                let bounded = Duration::from_nanos(report.max_call_ns) < OOS_RT_CALL_BOUND;
                let calls_ok = report.calls > 0 && report.errors == 0;
                extras.insert(
                    "pump".to_string(),
                    json!({
                        "calls": report.calls,
                        "continued": report.continued,
                        "errors": report.errors,
                        "max_call_ns": report.max_call_ns,
                        "wall_ns": report.wall_ns,
                    }),
                );
                if calls_ok && bounded && joined_ok {
                    steps.push(json!({
                        "step": "pump_drive",
                        "verdict": "pass",
                        "calls": report.calls,
                        "max_call_ns": report.max_call_ns,
                        "wall_ns": report.wall_ns,
                    }));
                    pump_ok = true;
                } else {
                    record_obs_fail(
                        &mut steps,
                        &mut failure,
                        "pump_drive",
                        format!(
                            "calls={} continued={} errors={} first_error={:?} \
                             max_call_ns={} (bound {}ns) joined_ok={joined_ok}",
                            report.calls,
                            report.continued,
                            report.errors,
                            report.first_error,
                            report.max_call_ns,
                            OOS_RT_CALL_BOUND.as_nanos(),
                        ),
                    );
                }
                pump_report = Some(report);
            }
            Err(_timeout) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "pump_drive",
                    "the pump thread never produced its report inside the join \
                     bound — an endpoint.process call wedged although the \
                     endpoint contract forbids blocking",
                );
                // The wedged thread keeps the leg checked out —
                // detach the JoinHandle so the lane's teardown can
                // still proceed and report honestly.
                drop(join);
            }
        }
    }

    // --- counter accounting for the pump window — checkout is a
    // move, so the detached leg wrote the instance's own cells --
    let counters_after = if pump_started {
        host.audio_counters(handle)
    } else {
        None
    };
    if let (Some(before), Some(after)) = (counters_before, counters_after) {
        let dropped = after.dropped_submits.saturating_sub(before.dropped_submits);
        let passthrough = after
            .passthrough_submits
            .saturating_sub(before.passthrough_submits);
        let results_failed = after
            .results_failed_observed
            .saturating_sub(before.results_failed_observed);
        let results_dropped = after.results_dropped.saturating_sub(before.results_dropped);
        let calls = pump_report.as_ref().map_or(0, |report| report.calls);
        // Lower bound on real delivered blocks: a call either
        // lands a real block, reads defined substituted output
        // (`passthrough` — the first `lookahead_blocks` underflow
        // included), or drops as backpressure; a dropped submit
        // can *also* substitute its output, so the subtraction
        // underestimates, never fabricates.
        let matched_lb = pump_matched_lower_bound(calls, passthrough, dropped);
        extras.insert(
            "pump_counters".to_string(),
            json!({
                "calls": calls,
                "dropped_submits": dropped,
                "passthrough_submits": passthrough,
                "results_failed_observed": results_failed,
                "results_dropped": results_dropped,
                "matched_lower_bound": matched_lb,
            }),
        );
        if results_failed == 0 && results_dropped == 0 && matched_lb > 0 {
            steps.push(json!({
                "step": "pump_counters",
                "verdict": "pass",
                "matched_lower_bound": matched_lb,
                "passthrough_submits": passthrough,
                "dropped_submits": dropped,
            }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "pump_counters",
                format!(
                    "pump window: calls={calls} matched_lb={matched_lb} \
                     passthrough={passthrough} dropped={dropped} \
                     results_failed={results_failed} results_dropped={results_dropped} \
                     — the detached leg never provably delivered a real block",
                ),
            );
        }
    }

    // --- leg return: `drop(endpoint)` inside the pump pushed the
    // leg onto the return channel; the next &mut host entry point
    // drains it and in-place `host.process` resumes -------------
    if pump_started {
        let (result, passthrough_delta, dropped_delta) =
            oos_host_block(&mut host, handle, EventList::empty(OOS_FRAMES_U32));
        match result {
            Ok(result) if matches!(result.status, ProcessStatus::Continue) => {
                steps.push(json!({
                    "step": "host_process_resumed",
                    "verdict": "pass",
                    "status": format!("{:?}", result.status),
                    "passthrough_delta": passthrough_delta,
                    "dropped_delta": dropped_delta,
                }));
            }
            Ok(result) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "host_process_resumed",
                    format!(
                        "resumed block answered status {:?}, not Continue",
                        result.status
                    ),
                );
            }
            Err(error) => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "host_process_resumed",
                    format!("expected Ok(Continue) after the leg returned, got {error}"),
                );
            }
        }
    }

    // --- the instance must still be `Processing` — the pump
    // window and session verbs never tore the DSP lane down ----
    let state = host.lifecycle_state(handle);
    let processing_maintained = matches!(state, Some(LifecycleState::Processing));
    if processing_maintained {
        steps.push(json!({
            "step": "rt_processing_state",
            "verdict": "pass",
            "lifecycle": format!("{state:?}"),
        }));
    } else {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "rt_processing_state",
            format!("lifecycle {state:?}, not Processing"),
        );
    }

    // --- session close + floating teardown + convergence ------
    let mut session_ok = true;
    if attached_ok && let Some(id) = session_id {
        let close_result = sessions
            .session_mut(id)
            .map(|session| session.close(&mut L1EditorOps::new(&mut host, handle)));
        match close_result {
            Some(Ok(())) => {
                steps.push(json!({ "step": "session_close", "verdict": "pass" }));
            }
            Some(Err(error)) => {
                record_obs_fail(&mut steps, &mut failure, "session_close", error.to_string());
            }
            None => {
                record_obs_fail(
                    &mut steps,
                    &mut failure,
                    "session_close",
                    "session vanished before close",
                );
            }
        }
        if runner_pid.is_some_and(oos_wait_floating_gone) {
            steps.push(json!({ "step": "floating_window_gone", "verdict": "pass" }));
        } else {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "floating_window_gone",
                "RuviformL1GuiContainer toplevel lingered inside the bound",
            );
        }
        // The expected stream replays exactly the state changes
        // the verbs produced — a refused verb emits nothing, so
        // `hid`/`shown` shape the expectation honestly.
        let mut expected = vec![EditorSessionEvent::Attached {
            mode: AttachMode::Floating,
        }];
        if hid {
            expected.push(EditorSessionEvent::Hidden);
        }
        if shown {
            expected.push(EditorSessionEvent::Shown {
                mode: AttachMode::Floating,
            });
        }
        expected.push(EditorSessionEvent::Closed);
        let (converged_ok, rendered) =
            check_session_converged(&mut sessions, id, &mut steps, &mut failure, &expected);
        extras.insert("events".to_string(), json!(rendered));
        session_ok = converged_ok;
    }

    // --- teardown: unwind `Processing` → `Initialized` →
    // `Destroyed`, free the slot, prove the host + lane window
    // still answer (the crash/hang lane-survival family) -------
    let mut teardown_ok = true;
    for (command, label) in [
        (HostCommand::StopProcessing { handle }, "stop_processing"),
        (HostCommand::Deactivate { handle }, "deactivate"),
        (HostCommand::Destroy { handle }, "destroy"),
    ] {
        match host.execute(command) {
            Ok(_) => {
                steps.push(json!({ "step": label, "verdict": "pass" }));
                if label == "destroy" {
                    cleanup.push("instance-destroyed".to_string());
                }
            }
            Err(error) => {
                record_obs_fail(&mut steps, &mut failure, label, error.to_string());
                teardown_ok = false;
            }
        }
    }
    if host.lifecycle_state(handle).is_none() {
        steps.push(json!({ "step": "slot_freed", "verdict": "pass" }));
    } else {
        record_obs_fail(
            &mut steps,
            &mut failure,
            "slot_freed",
            "instance handle still resolves after Destroy",
        );
        teardown_ok = false;
    }
    if let Some(id) = session_id {
        match sessions.end_session(id) {
            Ok(()) => cleanup.push("session-ended".to_string()),
            Err(error) => cleanup.push(format!("session-end-failed: {error}")),
        }
    }
    match host.execute(HostCommand::Scan) {
        Ok(HostReply::Scanned(_)) => {
            steps.push(json!({ "step": "host_survives", "verdict": "pass" }));
        }
        other => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "host_survives",
                format!("Scan returned {other:?} after the case"),
            );
            teardown_ok = false;
        }
    }
    match gui.window_geometry(window) {
        Ok(_) => {
            steps.push(json!({ "step": "lane_window_alive", "verdict": "pass" }));
        }
        Err(error) => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "lane_window_alive",
                format!("lane window stopped answering: {error}"),
            );
            teardown_ok = false;
        }
    }
    match gui.settle() {
        Ok(()) => {
            steps.push(json!({ "step": "lane_settles", "verdict": "pass" }));
        }
        Err(error) => {
            record_obs_fail(
                &mut steps,
                &mut failure,
                "lane_settles",
                format!("lane window queue stopped draining: {error}"),
            );
            teardown_ok = false;
        }
    }

    extras.insert("steps".to_string(), json!(steps));
    extras.insert("cleanup".to_string(), json!(cleanup));
    extras.insert("isolation".to_string(), json!("dedicated-out-of-process"));

    let verified = failure.is_none() && pump_ok && session_ok && teardown_ok;
    let mut outcome = if verified {
        let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
        let (calls, max_call_ns) = pump_report
            .as_ref()
            .map_or((0, 0), |report| (report.calls, report.max_call_ns));
        outcome.detail = Some(format!(
            "test_editor on a dedicated L1 child pumped cross-thread through \
             the detached PluginEndpoint on a std::thread — {calls} \
             endpoint.process calls all answered Ok(Continue) inside the \
             bound (max call {max_call_ns}ns) while the UI thread ran the \
             same instance's floating session verbs through L1EditorOps; \
             host.process was the defined EndpointUnavailable during \
             checkout and resumed after the leg returned"
        ));
        outcome.evidence.push("session:rt:l1-endpoint".to_string());
        outcome.evidence.push("rt:pump-thread".to_string());
        outcome.evidence.push("l1:floating-session".to_string());
        outcome
    } else {
        fail(failure.unwrap_or_else(|| "cross-thread rt boundary oracle violated".to_string()))
    };
    outcome.observed = Some(Value::Object(extras));
    outcome
}

/// `real-session-rt-boundary` case (Issue #920 — route (b) L1
/// endpoint): the session-probed `OosRoute` spawns a dedicated L1
/// child running `test_editor`; `PluginHost::prepare_endpoint`
/// detaches the instance's `RtLeg` into a `Send` `PluginEndpoint`
/// a `std::thread` pump drives cross-thread while the UI thread
/// runs the same instance's floating session verbs through
/// `L1EditorOps`. Pre-flight requires `NativePluginDock` +
/// `OutOfProcessPluginHost` — a host that never proved the route
/// reports the capability-gated `Unsupported`, never this body's
/// verdict.
fn real_session_rt_boundary_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let route = ctx.oos;
    let artifact = ctx.artifact;
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(oos_rt_boundary_body(
            gui,
            window,
            plugin,
            plugin_error,
            route,
        ))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

// ---------------------------------------------------------------------
// Issue #630 AC4 CLAP leg — real_clap_entries + CLAP-specific oracles
// ---------------------------------------------------------------------

/// `run_scenario` + `finalize_case` boilerplate shared by every
/// `real-clap-*` case — the same `EnvironmentKind::RealWindow` +
/// plugin-artifact stamping the VST3 wrappers produce.
fn clap_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
    body: impl FnOnce(
        &mut RealOsGuiTest,
        WindowId,
        ViewInstanceId,
        Option<&PluginPair>,
        Option<&PluginUnavailable>,
    ) -> ScenarioOutcome,
) -> ScenarioReport {
    let window = ctx.window;
    let view = ctx.view;
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let artifact = ctx.artifact;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(body(gui, window, view, plugin, plugin_error))
    });
    finalize_case(
        report,
        ctx,
        EnvironmentKind::RealWindow,
        artifact,
        Map::new(),
    )
}

/// [`clap_case`] specialization for the `editor_child_body`
/// lifecycle cases — one `ChildLifecycle` (drive + observe +
/// CLAP-flavored identity) is all a case fn supplies.
fn clap_child_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
    lifecycle: ChildLifecycle<'_>,
) -> ScenarioReport {
    clap_case(ctx, spec, move |gui, window, view, plugin, plugin_error| {
        editor_child_body(gui, window, view, plugin, plugin_error, lifecycle)
    })
}

/// [`clap_case`] specialization for the `editor_op_body` cases —
/// one [`EditorOpIdentity`] plus the `observe_open` fn item is all
/// a case fn supplies.
fn clap_op_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
    case: &'static EditorOpIdentity,
    observe_open: impl FnOnce(
        &RealOsGuiTest,
        Option<u64>,
        u64,
        &mut PluginEditorSessions,
        PluginEditorSessionId,
        &mut InProcessHost,
        PluginHandle,
        &mut Vec<Value>,
    ) -> EditorOpVerification,
) -> ScenarioReport {
    clap_case(ctx, spec, move |gui, window, view, plugin, plugin_error| {
        editor_op_body(gui, window, view, plugin, plugin_error, case, observe_open)
    })
}

/// `real-clap-editor-attach` — the CLAP `test_editor`'s
/// `clap.ext.gui` `create`/`set_parent`/`show` embeds a real
/// `WS_CHILD` HWND under the leased container; `hide`+`destroy` on
/// close tears it down. Same child-HWND contract and event tail as
/// the VST3 case — only the fixture surface differs.
fn real_clap_editor_attach_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_editor_child_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "test_editor real clap.ext.gui embed attached a \
                              real child HWND under the leased container HWND \
                              and destroyed it on close \
                              (EnumChildWindows/GetParent/IsWindowVisible \
                              observed; IsWindow(child)==0 after destroy; \
                              events [Attached{Docked}, Closed])",
                evidence: "clap-editor-attach:real-child-hwnd-lifecycle",
                label: "child-HWND",
            },
        },
    )
}

/// `real-clap-editor-retirement` (Issue #1728) — the CLAP fixture's
/// `hide`+`destroy` close driven through the same two-phase lease
/// retirement as the VST3 leg.
fn real_clap_editor_retirement_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_editor_retirement_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "test_editor real clap.ext.gui close ran through the \
                              two-phase lease retirement: lease revoked before \
                              session.close, container alive until the detach ACK \
                              (negative control), exact-handle completion destroyed \
                              it (Destroyed disposition), duplicate ACK rejected",
                evidence: "clap-editor-retirement:two-phase-close",
                label: "retirement",
            },
        },
    )
}

/// `real-clap-dcomp-pixel` — the shared attach + screen-pixel
/// lifecycle with the CLAP fixture's `EDITOR_COLOR` blue oracle
/// (`is_editor_blue`), never the VST3 green.
fn real_clap_dcomp_pixel_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    dcomp_pixel_case(ctx, spec)
}

/// `real-clap-editor-resize` — the CLAP fixture genuinely resizes
/// (`can_resize` → true, `set_size` moves the child HWND), so the
/// shared geometry oracle applies verbatim.
fn real_clap_editor_resize_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "session.set_size(800x600) accepted through the \
                          REAL container lease; the child HWND's \
                          GetWindowRect reported the requested size \
                          (the CLAP fixture's set_size resized its own \
                          window), the session stayed Attached, events \
                          [Attached{Docked}, Closed], and close \
                          convergence verified — no pixels",
            evidence: "clap-editor-resize:real-hwnd-geometry-effect",
        },
        observe_editor_resize_lifecycle,
    )
}

/// `real-clap-editor-redock` post-open observation — the CLAP
/// re-dock law. CLAP's embedded-GUI contract is single-embed:
/// in-place `session.reattach` → `HostCommand::SetGuiParent` →
/// `clap_gui.set_parent` on a live embedded GUI lands the fixture's
/// defined `gui already embedded` plugin refusal
/// (`HostError::PluginFailed` → `EditorOpError::Plugin` →
/// `Failed{PluginFailed}`). The format's re-dock path is then
/// `session.close` (generation-1 `destroy`) + a FRESH session's
/// `open` (`open_gui` mints generation 2 under the same live
/// lease — `recover` cannot mint a new GUI on the still-embedded
/// generation 1, and `Closed` is terminal). The oracle: every
/// generation-1 child HWND dead, a new child contract under the
/// container on a disjoint HWND set, session-1 events
/// `[Attached{Docked}, Failed{PluginFailed}, Closed]`, session-2
/// events `[Attached{Docked}, Closed]`. The refused reattach does
/// not emit `Detached`: `PluginEditorSession::complete_detach`
/// publishes that event only after the replacement parent commits,
/// while the refused lease leaves the old embedded GUI live.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_clap_redock_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (pre_observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);
    // Generation-1 child identities — the CLAP re-open oracle:
    // every recorded child must die on close and the re-opened
    // generation must be a disjoint HWND set (the fixture stamps no
    // title tag, so HWND-set disjointness is the generation proof).
    let pre_hwnds: Vec<u64> = pre_observation
        .children
        .iter()
        .map(|child| child.hwnd)
        .collect();
    let mut observation = pre_observation;

    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    let mut effect_ok = true;
    let mut state_ok = true;

    // Leg 1 — in-place reattach on the live embedded GUI. The CLAP
    // single-embed refusal is the EXPECTED landing — recorded as a
    // pass step (the defined plugin refusal), never a surprise.
    let refused_expected = match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.reattach(&mut ops, &ParentSlotLease::new(lease_raw))
    }) {
        Some(Err(error @ EditorSessionError::Ops(EditorOpError::Plugin))) => {
            steps.push(json!({
                "step": "editor_redock_refusal",
                "verdict": "pass",
                "detail": "session.reattach → InProcessEditorOps::reattach \
                           → HostCommand::SetGuiParent → clap_gui.set_parent \
                           on a live embedded GUI — the fixture's defined \
                           `gui already embedded` refusal landed \
                           EditorOpError::Plugin; the session must now land \
                           Failed{PluginFailed} per contract",
                "error": error.to_string(),
            }));
            true
        }
        Some(Ok(())) => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_redock_refusal",
                "reattach was ACCEPTED on the live embedded GUI — the \
                 CLAP single-embed contract expected the defined \
                 `gui already embedded` plugin refusal",
            );
            effect_ok = false;
            false
        }
        Some(Err(error)) => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_redock_refusal",
                format!("reattach landed an unexpected refusal kind: {error}"),
            );
            effect_ok = false;
            false
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_redock_refusal",
                "editor session vanished before reattach",
            );
            effect_ok = false;
            false
        }
    };
    if refused_expected {
        let failed = sessions.session(session_id).is_some_and(|session| {
            matches!(session.state(), EditorSessionState::Failed { cause } if cause == SessionFailCause::PluginFailed)
        });
        if failed {
            steps.push(json!({
                "step": "session_state_after_refusal",
                "verdict": "pass",
                "state": "Failed{PluginFailed}",
            }));
        } else {
            record_obs_fail(
                steps,
                &mut failure,
                "session_state_after_refusal",
                "the defined plugin refusal did not land \
                 Failed{PluginFailed}",
            );
            state_ok = false;
        }
    }

    // Leg 2 — `session.close` destroys the still-embedded
    // generation-1 GUI (`close_gui` on a Failed session runs the
    // production `removed()` → `DestroyWindow` path) and converges
    // session 1 to Closed+concluded. The CLAP re-dock path then
    // needs a FRESH session on the same live lease: `recover`
    // cannot mint a new GUI — it re-runs `ops.open` on the
    // still-embedded generation 1 and would hit the same
    // `gui already embedded` refusal — and `Closed` is terminal.
    let close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);
    let (gen1_converged, mut rendered) = check_session_converged(
        sessions,
        session_id,
        steps,
        &mut failure,
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Failed {
                cause: SessionFailCause::PluginFailed,
            },
            EditorSessionEvent::Closed,
        ],
    );

    // Leg 3 — a fresh session re-opens on the same live lease;
    // `begin_session` retires the concluded session-1 slot and
    // `open_gui` mints generation 2.
    let session_id_gen2 = match sessions.begin_session(handle) {
        Ok(id) => {
            steps.push(json!({
                "step": "begin_session_gen2",
                "verdict": "pass",
                "session": session_id_json(id),
            }));
            Some(id)
        }
        Err(error) => {
            record_obs_fail(steps, &mut failure, "begin_session_gen2", error.to_string());
            effect_ok = false;
            None
        }
    };
    if let Some(id2) = session_id_gen2 {
        match open_session_docked(
            gui,
            host,
            handle,
            sessions,
            id2,
            ParentSlotLease::new(lease_raw),
        ) {
            Some(Ok(_)) => {
                landing = OpLanding::Accepted;
                steps.push(json!({
                    "step": "editor_redock_reopen",
                    "verdict": "pass",
                    "detail": "a fresh session re-opened Docked on the same \
                               live lease — close_gui destroyed generation \
                               1; open_gui minted generation 2",
                }));
                let attached = sessions.session(id2).is_some_and(|session| {
                    matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
                });
                if attached {
                    steps.push(json!({
                        "step": "session_state_after_reopen",
                        "verdict": "pass",
                        "state": "Attached{Docked}",
                    }));
                } else {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "session_state_after_reopen",
                        "accepted re-open did not land Attached{Docked}",
                    );
                    state_ok = false;
                }
                // Generation oracle — every generation-1 HWND dead;
                // the child contract holds under the container on a
                // disjoint HWND set (the CLAP fixture stamps no
                // title tag, so HWND-set disjointness is the
                // generation proof).
                if observation.supported {
                    let survivors: Vec<String> = pre_hwnds
                        .iter()
                        .filter(|hwnd| oschild::is_alive(**hwnd))
                        .map(|hwnd| format!("hwnd={hwnd:#x}"))
                        .collect();
                    let (reopened, reopened_ok) =
                        observe_attached_children(container, steps, &mut failure);
                    attach_ok = attach_ok && reopened_ok;
                    let new_hwnds: Vec<u64> =
                        reopened.children.iter().map(|child| child.hwnd).collect();
                    let disjoint = !new_hwnds.is_empty()
                        && new_hwnds.iter().all(|hwnd| !pre_hwnds.contains(hwnd));
                    if survivors.is_empty() && reopened_ok && disjoint {
                        effect_confirmed = true;
                        steps.push(json!({
                            "step": "editor_redock_effect",
                            "verdict": "pass",
                            "detail": "generation-1 children destroyed; a \
                                       new attach generation lives under \
                                       the container (HWND sets disjoint)",
                            "pre_hwnds": pre_hwnds,
                            "post_hwnds": new_hwnds,
                        }));
                    } else {
                        let mut problems = Vec::new();
                        if !survivors.is_empty() {
                            problems.push(format!(
                                "generation-1 child HWND(s) still alive: {}",
                                survivors.join(", ")
                            ));
                        }
                        if new_hwnds.is_empty() {
                            problems.push("no child re-appeared under the container".to_string());
                        } else if !disjoint {
                            problems.push(
                                "re-opened children share HWNDs with \
                                 generation 1 — no new generation observed"
                                    .to_string(),
                            );
                        }
                        record_obs_fail(
                            steps,
                            &mut failure,
                            "editor_redock_effect",
                            format!(
                                "accepted re-open without a verified \
                                 close/reopen generation: {}",
                                problems.join("; ")
                            ),
                        );
                        effect_ok = false;
                    }
                    observation = reopened;
                }
            }
            Some(Err(error)) => {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "editor_redock_reopen",
                    error.to_string(),
                );
                effect_ok = false;
            }
            None => {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "editor_redock_reopen",
                    "editor session vanished before re-open",
                );
                effect_ok = false;
            }
        }

        // Convergence — generation-2 close (`destroy`), post-detach
        // `IsWindow(child) == 0`, and session 2's plain
        // `[Attached{Docked}, Closed]` tail.
        let final_close_ok = close_editor_session(sessions, id2, host, handle, steps, &mut failure);
        let detach_ok = !observation.supported
            || check_detached_children(&mut observation, steps, &mut failure);
        let (gen2_converged, rendered2) =
            check_session_converged(sessions, id2, steps, &mut failure, ATTACH_CLOSE_EVENTS);
        rendered.extend(rendered2);
        return EditorOpVerification {
            supported: observation.supported,
            landing,
            effect_confirmed,
            verified: attach_ok
                && state_ok
                && effect_ok
                && close_ok
                && gen1_converged
                && final_close_ok
                && detach_ok
                && gen2_converged,
            failure,
            extras: Value::Object(child_extras(container, &observation, &rendered)),
        };
    }

    // `begin_session` failed — generation 2 never minted; converge
    // the verification on what was observed (session 1's tail is
    // already drained by `check_session_converged` above).
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: false,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-clap-editor-redock` case — the CLAP re-dock law:
/// defined single-embed refusal on in-place `set_parent`, then
/// close + a fresh session re-open produces the new attach
/// generation.
fn real_clap_editor_redock_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "session.reattach on the live embedded GUI landed \
                          the fixture's defined `gui already embedded` \
                          refusal (EditorOpError::Plugin → \
                          Failed{PluginFailed}); session.close destroyed \
                          generation 1 and a FRESH session's open(Docked) \
                          minted a new attach generation under the \
                          container (HWND sets disjoint) — session-1 events \
                          [Attached{Docked}, Failed{PluginFailed}, Closed], \
                          session-2 events [Attached{Docked}, Closed] — no pixels",
            evidence: "clap-editor-redock:close-reopen-generation",
        },
        observe_clap_redock_lifecycle,
    )
}

/// `real-clap-editor-visibility` post-open observation — the CLAP
/// hide/show law. `set_gui_visibility` calls the plugin's
/// `hide`/`show` on the LIVE child HWND (`ShowWindow` — no
/// destroy/recreate the way VST3's `removed()`/`attached` cycle
/// tears down): the same HWND set must report `IsWindowVisible ==
/// false` post-hide and `== true` post-show, session lands
/// `Hidden{Docked}`/`Attached{Docked}`, events `[Attached{Docked},
/// Hidden, Shown{Docked}, Closed]`.
#[expect(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
fn observe_clap_visibility_lifecycle(
    gui: &RealOsGuiTest,
    container: Option<u64>,
    _lease_raw: u64,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    host: &mut InProcessHost,
    handle: PluginHandle,
    steps: &mut Vec<Value>,
) -> EditorOpVerification {
    let mut failure: Option<String> = None;
    let (mut observation, mut attach_ok) =
        observe_attached_children(container, steps, &mut failure);
    // Pre-hide child identities — the CLAP live-hide oracle: the
    // SAME HWND set must be alive-but-hidden post-hide and alive-
    // and-visible post-show; no generation change may occur.
    let pre_hwnds: Vec<u64> = observation
        .children
        .iter()
        .map(|child| child.hwnd)
        .collect();

    let idle_probe =
        idle::Probe::start(PluginFormat::Clap, container, &observation.children, steps);
    let mut landing = OpLanding::Other;
    let mut effect_confirmed = false;
    let mut effect_ok = true;
    let mut state_ok = true;
    let mut shown = false;
    match sessions.session_mut(session_id).map(|session| {
        let mut ops = real_editor_ops(gui, host, handle);
        session.set_visibility(&mut ops, false)
    }) {
        Some(Err(EditorSessionError::Ops(EditorOpError::Unsupported))) => {
            steps.push(json!({
                "step": "editor_visibility",
                "verdict": "unsupported",
                "detail": "session.set_visibility(false) → \
                           InProcessEditorOps::set_visibility → \
                           HostCommand::SetGuiVisibility → the plugin \
                           declined hide — the defined \
                           EditorOpError::Unsupported",
            }));
            landing = OpLanding::Refused;
            let attached = sessions.session(session_id).is_some_and(|session| {
                matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
            });
            if attached {
                steps.push(json!({
                    "step": "session_state_after_op",
                    "verdict": "pass",
                    "state": "Attached{Docked}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_op",
                    "refused set_visibility did not leave Attached{Docked}",
                );
                state_ok = false;
            }
        }
        Some(Ok(())) => {
            landing = OpLanding::Accepted;
            steps.push(json!({
                "step": "editor_visibility_hide",
                "verdict": "pass",
                "detail": "set_visibility(false) accepted — verifying \
                           Hidden{Docked} and the live-child hide",
            }));
            let hidden = sessions.session(session_id).is_some_and(|session| {
                matches!(session.state(), EditorSessionState::Hidden { mode } if mode == AttachMode::Docked)
            });
            if hidden {
                steps.push(json!({
                    "step": "session_state_after_hide",
                    "verdict": "pass",
                    "state": "Hidden{Docked}",
                }));
            } else {
                record_obs_fail(
                    steps,
                    &mut failure,
                    "session_state_after_hide",
                    "accepted hide did not land Hidden{Docked}",
                );
                state_ok = false;
            }
            // CLAP hide effect oracle — `hide` is `ShowWindow` on
            // the live child: the SAME HWND set must still be alive
            // under the container, all `IsWindowVisible == false`
            // (`check_attached_children` cannot run here — it
            // requires visible children).
            if observation.supported {
                let hidden_enum = match container {
                    Some(token) => oschild::observe(token),
                    None => oschild::empty(),
                };
                let dead: Vec<String> = pre_hwnds
                    .iter()
                    .filter(|hwnd| !oschild::is_alive(**hwnd))
                    .map(|hwnd| format!("hwnd={hwnd:#x}"))
                    .collect();
                let new_hwnds: Vec<u64> = hidden_enum
                    .children
                    .iter()
                    .filter(|child| !pre_hwnds.contains(&child.hwnd))
                    .map(|child| child.hwnd)
                    .collect();
                let still_visible: Vec<String> = hidden_enum
                    .children
                    .iter()
                    .filter(|child| child.attach.visible)
                    .map(|child| format!("hwnd={:#x}", child.hwnd))
                    .collect();
                let same_set = !pre_hwnds.is_empty()
                    && new_hwnds.is_empty()
                    && hidden_enum.children.len() == pre_hwnds.len();
                if dead.is_empty() && same_set && still_visible.is_empty() {
                    steps.push(json!({
                        "step": "editor_visibility_hide_effect",
                        "verdict": "pass",
                        "detail": "every pre-hide child HWND still ALIVE \
                                   under the container, all \
                                   IsWindowVisible==false — the CLAP \
                                   live-child hide, no teardown",
                        "pre_hwnds": pre_hwnds,
                    }));
                } else {
                    let mut problems = Vec::new();
                    if !dead.is_empty() {
                        problems.push(format!(
                            "pre-hide child HWND(s) destroyed on hide \
                             (VST3 teardown semantics): {}",
                            dead.join(", ")
                        ));
                    }
                    if !new_hwnds.is_empty() {
                        problems.push(format!("new child HWND(s) appeared on hide: {new_hwnds:?}"));
                    }
                    if !still_visible.is_empty() {
                        problems.push(format!(
                            "child HWND(s) still visible after hide: {}",
                            still_visible.join(", ")
                        ));
                    }
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_hide_effect",
                        format!(
                            "accepted hide did not land the CLAP \
                             live-child hidden state: {}",
                            problems.join("; ")
                        ),
                    );
                    effect_ok = false;
                }
            }
            if let Some(probe) = &idle_probe {
                probe.hidden(steps);
            }
            // Show half — the same verb surface in reverse.
            match sessions.session_mut(session_id).map(|session| {
                let mut ops = real_editor_ops(gui, host, handle);
                session.set_visibility(&mut ops, true)
            }) {
                Some(Ok(())) => {
                    shown = true;
                    steps.push(json!({
                        "step": "editor_visibility_show",
                        "verdict": "pass",
                        "detail": "set_visibility(true) accepted — \
                                   verifying Attached{Docked} and the \
                                   same live child set visible again",
                    }));
                    let attached = sessions.session(session_id).is_some_and(|session| {
                        matches!(session.state(), EditorSessionState::Attached { mode } if mode == AttachMode::Docked)
                    });
                    if attached {
                        steps.push(json!({
                            "step": "session_state_after_show",
                            "verdict": "pass",
                            "state": "Attached{Docked}",
                        }));
                    } else {
                        record_obs_fail(
                            steps,
                            &mut failure,
                            "session_state_after_show",
                            "accepted show did not land Attached{Docked}",
                        );
                        state_ok = false;
                    }
                    // Show effect oracle — the child contract must
                    // hold again AND on the SAME HWND set (live
                    // show, not recreation).
                    if observation.supported {
                        let (reshown, reshown_ok) =
                            observe_attached_children(container, steps, &mut failure);
                        attach_ok = attach_ok && reshown_ok;
                        let same_set = !reshown.children.is_empty()
                            && reshown.children.len() == pre_hwnds.len()
                            && reshown
                                .children
                                .iter()
                                .all(|child| pre_hwnds.contains(&child.hwnd));
                        if reshown_ok && same_set {
                            effect_confirmed = true;
                            steps.push(json!({
                                "step": "editor_visibility_show_effect",
                                "verdict": "pass",
                                "detail": "child contract re-established \
                                           on the SAME HWND set — the CLAP \
                                           live-child show",
                                "pre_hwnds": pre_hwnds,
                                "post_hwnds": reshown
                                    .children
                                    .iter()
                                    .map(|child| child.hwnd)
                                    .collect::<Vec<_>>(),
                            }));
                        } else {
                            record_obs_fail(
                                steps,
                                &mut failure,
                                "editor_visibility_show_effect",
                                "accepted show did not restore the same \
                                 live child set visible (HWND set changed \
                                 or contract failed)",
                            );
                            effect_ok = false;
                        }
                        if let Some(probe) = &idle_probe {
                            probe.shown(&reshown.children, steps);
                        }
                        observation = reshown;
                    }
                }
                Some(Err(error)) => {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_show",
                        error.to_string(),
                    );
                    effect_ok = false;
                }
                None => {
                    record_obs_fail(
                        steps,
                        &mut failure,
                        "editor_visibility_show",
                        "editor session vanished before set_visibility(true)",
                    );
                    effect_ok = false;
                }
            }
        }
        Some(Err(error)) => {
            record_obs_fail(steps, &mut failure, "editor_visibility", error.to_string());
        }
        None => {
            record_obs_fail(
                steps,
                &mut failure,
                "editor_visibility",
                "editor session vanished before set_visibility",
            );
        }
    }

    // Convergence — identical event vocabulary to the VST3 case:
    // refused keeps `[Attached{Docked}, Closed]`; accepted hide+show
    // produces `[Attached{Docked}, Hidden, Shown{Docked}, Closed]`;
    // an accepted hide whose show failed produces
    // `[Attached{Docked}, Hidden, Closed]`.
    let close_ok = close_editor_session(sessions, session_id, host, handle, steps, &mut failure);
    let detach_ok =
        !observation.supported || check_detached_children(&mut observation, steps, &mut failure);
    let expected: &[EditorSessionEvent] = if landing == OpLanding::Refused {
        ATTACH_CLOSE_EVENTS
    } else if shown {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Hidden,
            EditorSessionEvent::Shown {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Closed,
        ]
    } else {
        &[
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked,
            },
            EditorSessionEvent::Hidden,
            EditorSessionEvent::Closed,
        ]
    };
    let (events_ok, rendered) =
        check_session_converged(sessions, session_id, steps, &mut failure, expected);
    EditorOpVerification {
        supported: observation.supported,
        landing,
        effect_confirmed,
        verified: attach_ok && state_ok && effect_ok && close_ok && detach_ok && events_ok,
        failure,
        extras: Value::Object(child_extras(container, &observation, &rendered)),
    }
}

/// `real-clap-editor-visibility` case — the CLAP live-child
/// hide/show oracle (same HWND set, `IsWindowVisible` toggled),
/// never the VST3 destroy/recreate law.
fn real_clap_editor_visibility_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "session.set_visibility(false→true) accepted through \
                          the REAL container lease; Hidden{Docked} left \
                          every pre-hide child HWND ALIVE and \
                          IsWindowVisible==false (the CLAP hide/show is \
                          ShowWindow on the live child — no \
                          destroy/recreate), Attached{Docked} restored the \
                          same HWND set visible, events [Attached{Docked}, \
                          Hidden, Shown{Docked}, Closed], and close \
                          convergence verified — no pixels",
            evidence: "clap-editor-visibility:live-child-hide-show",
        },
        observe_clap_visibility_lifecycle,
    )
}

/// `real-clap-editor-input` — the CLAP editor-verb seam
/// (`ruviform.editor-ops`) delivers `send_key` to the fixture's
/// `on_key` event log, so the shared verb observer verifies the
/// effect through the real lease (Issue #630 K1; the row flipped
/// off defined-refusal once the seam landed via the editor-verb
/// stack).
fn real_clap_editor_input_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "session.send_key(down+up 'a') accepted through \
                          the REAL container lease and the \
                          ruviform.editor-ops seam; the child HWND title \
                          carried the fixture's event log \
                          (kd:0061:0041:0000,ku:0061:0041:0000 via \
                          GetWindowTextW), the session stayed Attached, \
                          events [Attached{Docked}, Closed], and close \
                          convergence verified — no pixels",
            evidence: "clap-editor-input:synthetic-verb-delivery",
        },
        observe_editor_input_lifecycle,
    )
}

/// `real-clap-editor-focus` — the CLAP seam delivers `set_focus`
/// and `set_focus_target`; the `HostWindow` leg's best-effort
/// `SetFocus(container)` lands `Ok` with the `f:0` token (the
/// adapter documents the best-effort contract — the container
/// focus move is lane-topology dependent and the same-queue
/// `host_path` lane is the true oracle).
fn real_clap_editor_focus_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "set_focus true→false + set_focus_target \
                          {Editor,EditorElement{7},HostWindow} accepted \
                          through the REAL container lease and the \
                          ruviform.editor-ops seam; the child HWND title \
                          carried the fixture's event log \
                          (f:1,f:0,f:1,fe:7:1,f:0,f:0 via GetWindowTextW), \
                          the caller queue's GetFocus==child held after \
                          the f:1 legs, HostWindow recorded the declared \
                          Ok+f:0 landing (container focus is structurally \
                          unverified cross-thread — the same-queue \
                          host_path lane is the true oracle), the session \
                          stayed Attached, events [Attached{Docked}, \
                          Closed], and close convergence verified — no \
                          pixels",
            evidence: "clap-editor-focus:real-targets-event-log-and-focus-hwnd",
        },
        observe_editor_focus_lifecycle,
    )
}

/// `real-clap-editor-popup` — the CLAP seam delivers `set_popup`
/// for both kinds; the Dialog leg hits the top-level `WS_POPUP`
/// oracle (class `RuviformClapTestEditor`) and the `ChildWindow` leg
/// the `EnumChildWindows` grandchild oracle (the CLAP fixture
/// titles both kinds `rvf-test-editor-popup-{seq}` on a shared
/// seq).
fn real_clap_editor_popup_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_op_case(
        ctx,
        spec,
        &EditorOpIdentity {
            pass_detail: "set_popup {Dialog,ChildWindow} open+close \
                          accepted through the REAL container lease and \
                          the ruviform.editor-ops seam; the child HWND \
                          title carried the fixture's event log \
                          (po:1/pc:1/po:2/pc:2 via GetWindowTextW), the \
                          WS_POPUP top-level RuviformClapTestEditor \
                          rvf-test-editor-popup-1 HWND owned by \
                          GA_ROOT(child) and the WS_CHILD \
                          rvf-test-editor-popup-2 descendant of the \
                          editor child were each observed and destroyed, \
                          the session stayed Attached, events \
                          [Attached{Docked}, Closed], and close + \
                          popup-residual convergence verified — no \
                          pixels",
            evidence: "clap-editor-popup:real-both-kinds-hwnd-lifecycle",
        },
        |gui, container, lease_raw, sessions, session_id, host, handle, steps| {
            observe_editor_popup_lifecycle(
                gui, container, lease_raw, sessions, session_id, host, handle, steps, &ABI_CLAP,
            )
        },
    )
}

/// `real-clap-session-terminate` — `host Destroy` converges the
/// session to `Terminated{HostLost}` exactly once; format-agnostic
/// lifecycle, CLAP-flavored identity.
fn real_clap_session_terminate_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_session_terminate_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "test_editor real clap.ext.gui embed attached \
                              under the leased container HWND; host Destroy \
                              converged the session to \
                              Terminated{HostLost} exactly once (repeated \
                              notify is a no-op), the child HWND tore down \
                              (IsWindow(child)==0), and the host survived",
                evidence: "clap-session-terminate:host-loss-exactly-once",
                label: "session-terminate",
            },
        },
    )
}

/// `real-clap-session-degraded` — `open_or_degrade(Floating→Docked)`
/// refuses the preferred mode `Unsupported` at the ops layer (the
/// L0 surface is docked-only), falls back to Docked, and lands
/// `Degraded{Docked}` — never `Attached`. Format-agnostic drive.
fn real_clap_session_degraded_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_degraded,
            observe_open: observe_session_degraded_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "open_or_degrade(Floating→Docked) refused the \
                              preferred mode with the defined Unsupported, \
                              fell back to Docked, attached the real \
                              clap.ext.gui embed child HWND under the \
                              leased container, and emitted \
                              Degraded{Docked} — never Attached — then \
                              closed cleanly (events [Degraded{Docked}, \
                              Closed])",
                evidence: "clap-session-degraded:open-or-degrade-docked-fallback",
                label: "session-degraded",
            },
        },
    )
}

/// `real-clap-session-recovery` — refused `open(Floating)` lands
/// `Failed{Unsupported}`; `recover(Docked)` attaches the real child
/// and emits `Recovered{Docked}`. Format-agnostic drive.
fn real_clap_session_recovery_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_recovery,
            observe_open: observe_session_recovery_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "open(Floating) landed the defined \
                              Failed{Unsupported} (editor_live=false), \
                              recover(Docked) attached the real \
                              clap.ext.gui embed child HWND under the \
                              leased container and emitted \
                              Recovered{Docked} (events \
                              [Failed{Unsupported}, Recovered{Docked}, \
                              Closed])",
                evidence: "clap-session-recovery:refused-open-recover-docked",
                label: "session-recovery",
            },
        },
    )
}

/// `real-clap-session-timeout` — zero deadline +
/// `begin_detach`/`tick_all` expires the in-flight detach into
/// `Failed{Timeout}` on the real attached editor. Format-agnostic
/// drive.
fn real_clap_session_timeout_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    clap_child_case(
        ctx,
        spec,
        ChildLifecycle {
            drive_open: drive_open_docked,
            observe_open: observe_session_timeout_lifecycle,
            case: &ChildCaseIdentity {
                pass_detail: "ZERO SessionDeadlinePolicy + begin_detach + \
                              tick_all expired the in-flight detach into \
                              Failed{Timeout} on the real attached editor \
                              (events [Attached{Docked}, Failed{Timeout}, \
                              Closed]); the child HWND tore down on close",
                evidence: "clap-session-timeout:deadline-policy-zero-tick",
                label: "session-timeout",
            },
        },
    )
}

/// `real-clap-session-crash` (Issue #630, mirroring the VST3
/// `real-session-crash` body): the CLAP `test_editor` runs inside a
/// dedicated L1 child the probe resolved; the floating attach
/// embeds the child's editor under the leased dock window, the armed
/// `Fault` `abort` kills the child mid-process, the lane's host
/// session converges `Failed`/`Terminated{HostLost}` → `Closed`, and
/// the lane proves it survived. The verdict is `Pass`/`Fail` — the
/// capability-gated `Unsupported` stays the pre-flight verdict when
/// the probe never proved the route.
fn real_clap_session_crash_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let route = ctx.oos;
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(oos_session_body(
            gui,
            window,
            plugin,
            plugin_error,
            route,
            OosFaultKind::Crash,
        ))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

/// `real-clap-session-hang` (Issue #630, mirroring the VST3
/// `real-session-hang` body): the same dedicated L1 route and
/// floating attach as `real-clap-session-crash`, but the armed
/// `Fault` `hang` wedges the child's `process()` — the watchdog
/// kills it, the session converges `Failed{Timeout}` →
/// `Terminated{HostLost}` → `Closed`, and the lane survives. The
/// verdict is `Pass`/`Fail` — the capability-gated `Unsupported`
/// stays the pre-flight verdict when the probe never proved the
/// route.
fn real_clap_session_hang_case(
    ctx: &mut RealDockContext<'_>,
    spec: &ScenarioSpec,
) -> ScenarioReport {
    let plugin = ctx.plugin;
    let plugin_error = ctx.plugin_error;
    let route = ctx.oos;
    let window = ctx.window;
    let report = run_scenario(&mut *ctx.gui, spec, |gui| {
        Ok(oos_session_body(
            gui,
            window,
            plugin,
            plugin_error,
            route,
            OosFaultKind::Hang,
        ))
    });
    finalize_case(report, ctx, EnvironmentKind::RealWindow, None, Map::new())
}

/// The CLAP real-window catalog — the executable counterpart of
/// [`real_catalog::REAL_CLAP_CATALOG`] (the feature-gated
/// catalog/entries agreement test asserts the two never drift).
/// Fourteen rows mirroring the CLAP catalog in run order.
#[expect(clippy::too_many_lines)]
fn real_clap_entries<'a>() -> [ScenarioEntry<RealDockContext<'a>>; 16] {
    use ScenarioCapability as C;
    [
        ScenarioEntry {
            case: "real-clap-editor-attach",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_attach_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-retirement",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_retirement_case,
        },
        ScenarioEntry {
            case: "real-clap-dcomp-pixel",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock, C::VisualCapture],
            spec_extras: editor_attach_extras,
            run: real_clap_dcomp_pixel_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-resize",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_resize_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-redock",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_redock_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-visibility",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_visibility_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-input",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_input_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-focus",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_focus_case,
        },
        ScenarioEntry {
            case: "real-clap-editor-popup",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_editor_popup_case,
        },
        ScenarioEntry {
            case: "real-clap-host-popup",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock, C::VisualCapture],
            spec_extras: editor_attach_extras,
            run: real_host_popup_case,
        },
        ScenarioEntry {
            case: "real-clap-session-terminate",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_session_terminate_case,
        },
        ScenarioEntry {
            case: "real-clap-session-degraded",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_session_degraded_case,
        },
        ScenarioEntry {
            case: "real-clap-session-recovery",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_session_recovery_case,
        },
        ScenarioEntry {
            case: "real-clap-session-timeout",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock],
            spec_extras: editor_attach_extras,
            run: real_clap_session_timeout_case,
        },
        ScenarioEntry {
            case: "real-clap-session-crash",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock, C::OutOfProcessPluginHost],
            spec_extras: real_window_extras,
            run: real_clap_session_crash_case,
        },
        ScenarioEntry {
            case: "real-clap-session-hang",
            scenario: CLAP_SCENARIO,
            required: &[C::NativePluginDock, C::OutOfProcessPluginHost],
            spec_extras: real_window_extras,
            run: real_clap_session_hang_case,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_catalog::{REAL_CATALOG, REAL_CLAP_CATALOG};

    /// The VST3 four-window layout must keep every logical client
    /// rect inside the 1920x1080 primary reference display without
    /// overlap. This is the regression oracle for the run3 occlusion:
    /// positions whose centers fall outside the creation display are
    /// discarded by GPUI's Windows backend and all secondary windows
    /// fall back over the measured editor window.
    #[test]
    fn vst3_window_layout_is_inside_primary_and_non_overlapping() {
        let specs = primary_monitor_window_specs();
        let rects: Vec<(i32, i32, i32, i32)> = specs
            .iter()
            .map(|spec| {
                let position = spec.position.expect("explicit position");
                let right = position.x + spec.logical_size.width.cast_signed();
                let bottom = position.y + spec.logical_size.height.cast_signed();
                (position.x, position.y, right, bottom)
            })
            .collect();
        for &(left, top, right, bottom) in &rects {
            assert!(left >= 0 && top >= 0);
            assert!(right <= 1920 && bottom <= 1080);
            assert!(i32::midpoint(left, right) < 1920 && i32::midpoint(top, bottom) < 1080);
        }
        for (index, &(left, top, right, bottom)) in rects.iter().enumerate() {
            for &(other_left, other_top, other_right, other_bottom) in &rects[index + 1..] {
                assert!(
                    right <= other_left
                        || other_right <= left
                        || bottom <= other_top
                        || other_bottom <= top,
                    "rectangles {index} and a later window overlap"
                );
            }
        }
    }

    /// The declared slot spec must never claim capabilities the
    /// Windows surface backend refuses — capability honesty is the
    /// lane's core contract.
    #[test]
    fn real_slot_spec_declares_only_backend_supported_caps() {
        let spec = real_slot_spec(
            WindowId::new(1).expect("window id 1 is non-zero"),
            ViewInstanceId::new(1).expect("view id 1 is non-zero"),
        );
        for capability in [
            spec.capabilities.attach_parent,
            spec.capabilities.hide_show,
            spec.capabilities.focus,
            spec.capabilities.clip,
            spec.capabilities.z_order,
        ] {
            assert!(capability.supported());
        }
        for capability in [
            spec.capabilities.keyboard_input,
            spec.capabilities.ime,
            spec.capabilities.reparent,
            spec.capabilities.resize_negotiate,
            spec.capabilities.cross_window_move,
            spec.capabilities.popup,
        ] {
            assert!(!capability.supported());
        }
        assert_eq!(
            spec.capabilities.out_of_process_parent.supported(),
            cfg!(target_os = "windows")
        );
    }

    /// A session that never started must produce `NotRun`
    /// reports tagged `environment_blocked` — fail-closed, never a
    /// fabricated pass and never a `RealWindow` claim. Case ids and
    /// required capabilities come from the same `real_entries`
    /// catalog the live path runs, so they are asserted against it
    /// directly — drift fails here.
    #[test]
    fn blocked_reports_fail_closed() {
        let env = LaneEnvironment::default();
        let run_id = RunId::new(RUN_ID);
        let reports = blocked_reports(&run_id, &env, None, "test: no session", PluginFormat::Vst3);
        assert_eq!(reports.len(), 34, "thirty-four real-dock cases");

        // The blocked path reads the same catalog rows — case ids
        // and required caps must match exactly.
        let entries: [ScenarioEntry<RealDockContext<'static>>; 34] = real_entries();
        assert_eq!(reports.len(), entries.len());
        for (entry, report) in entries.iter().zip(reports.iter()) {
            assert_eq!(report.case.as_ref().map(CaseId::as_str), Some(entry.case));
            assert_eq!(report.scenario.as_str(), entry.scenario);
            assert_eq!(
                report.required,
                entry.required.iter().copied().collect(),
                "required-capability drift for `{}`",
                entry.case
            );
        }

        for report in &reports {
            assert_eq!(report.verdict, ScenarioVerdict::NotRun);
            assert!(matches!(report.driver, ScenarioDriver::RealOs));
            let observed = report.observed.as_ref().expect("observed recorded");
            assert_eq!(observed["observed"], "environment_blocked");
            let kind = report
                .environment
                .as_ref()
                .and_then(|env| env["environment_kind"].as_str());
            assert_ne!(kind, Some("real-window"), "nothing ran — no real claim");
        }
    }

    /// The console's `real_catalog::REAL_CATALOG` metadata must agree
    /// with the executable `real_entries` table — case id, scenario
    /// id, and required capabilities are asserted pairwise so drift
    /// between the listing projection and the live catalog fails
    /// here, not in evidence review.
    #[test]
    fn real_catalog_matches_entries() {
        let entries: [ScenarioEntry<RealDockContext<'static>>; 34] = real_entries();
        assert_eq!(entries.len(), REAL_CATALOG.len(), "catalog row count");
        for (entry, row) in entries.iter().zip(REAL_CATALOG.iter()) {
            assert_eq!(entry.case, row.case, "case id drift");
            assert_eq!(entry.scenario, row.scenario, "scenario id drift");
            assert_eq!(
                entry.required, row.required,
                "required-capability drift for `{}`",
                entry.case
            );
        }
    }

    /// Issue #630 AC4 CLAP leg — the same catalog/entries agreement
    /// check for [`real_catalog::REAL_CLAP_CATALOG`] vs
    /// [`real_clap_entries`]: the fourteen CLAP rows must agree on
    /// `case`/`scenario`/`required` — drift fails here, not in the
    /// lane.
    #[test]
    fn real_clap_catalog_matches_entries() {
        let entries: [ScenarioEntry<RealDockContext<'static>>; 16] = real_clap_entries();
        assert_eq!(
            entries.len(),
            REAL_CLAP_CATALOG.len(),
            "clap catalog row count"
        );
        for (entry, row) in entries.iter().zip(REAL_CLAP_CATALOG.iter()) {
            assert_eq!(entry.case, row.case, "clap case id drift");
            assert_eq!(entry.scenario, row.scenario, "clap scenario id drift");
            assert_eq!(
                entry.required, row.required,
                "clap required-capability drift for `{}`",
                entry.case
            );
        }
    }

    /// AC4 window hash — the session-scoped identity digest is
    /// deterministic over (window id, title, geometry): identical
    /// inputs hash identically, any canonical-input change
    /// diverges, and a failed geometry read records honest nulls
    /// rather than a fabricated identity.
    #[test]
    fn window_identity_entry_deterministic() {
        let window = WindowId::new(7).expect("window id 7 is non-zero");
        let geometry = OsWindowGeometry {
            origin_x: 10,
            origin_y: -20,
            width: 640,
            height: 480,
            scale_factor: 1.5,
        };
        let a = window_identity_entry(window, "title", Some(geometry));
        let b = window_identity_entry(window, "title", Some(geometry));
        assert_eq!(a, b, "same canonical input must hash identically");
        assert_eq!(a["window_id"], "w7");
        assert_eq!(a["title"], "title");
        assert_eq!(a["geometry"]["width"], 640);
        let digest = a["sha256"].as_str().expect("sha256 recorded");
        assert_eq!(digest.len(), 64);
        assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));

        // Any canonical-input change diverges the digest.
        let moved = OsWindowGeometry {
            origin_x: 11,
            ..geometry
        };
        let c = window_identity_entry(window, "title", Some(moved));
        assert_ne!(a["sha256"], c["sha256"], "geometry change diverges");
        let retitled = window_identity_entry(window, "other", Some(geometry));
        assert_ne!(a["sha256"], retitled["sha256"], "title change diverges");

        // A failed geometry read records honest nulls — never a
        // fabricated identity.
        let missing = window_identity_entry(window, "title", None);
        assert_eq!(missing["geometry"], Value::Null);
        assert_eq!(missing["sha256"], Value::Null);
        assert_eq!(missing["window_id"], "w7");
    }

    /// `rgba_sha256` is the canonical capture digest — deterministic
    /// over the raw RGBA8 bytes and sensitive to any pixel change.
    #[test]
    fn rgba_sha256_deterministic() {
        let a = rgba_sha256(&[0, 0, 0, 255]);
        assert_eq!(a, rgba_sha256(&[0, 0, 0, 255]));
        assert_ne!(a, rgba_sha256(&[1, 0, 0, 255]));
        assert_eq!(a.len(), 64);
    }

    /// `save_pixel_artifact` writes the PNG and returns
    /// `{path, sha256}` where the digest is the SHA-256 of the
    /// exact bytes on disk — the AC4 artifact evidence shape.
    #[test]
    fn save_pixel_artifact_records_path_and_sha256() {
        let dir = ruviform_test_support::test_tmp_dir().join(format!(
            "plugin-dock-real-artifact-test-{}",
            std::process::id()
        ));
        let rgba = vec![0u8; 4 * 4 * 4];
        let artifact =
            save_pixel_artifact(&dir, "test-frame", 4, 4, &rgba).expect("artifact written");
        assert!(artifact.path.ends_with("test-frame.png"));
        assert!(artifact.path.exists());
        assert_eq!(artifact.sha256.len(), 64);
        let written = std::fs::read(&artifact.path).expect("png readable");
        assert_eq!(
            artifact.sha256,
            format!("{:x}", Sha256::digest(&written)),
            "recorded digest must match the bytes on disk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AC4 semantic tree — the walk covers every key the host
    /// mounted from the fader fixture spec: the panel, the tabs
    /// strip, both tab aliases, and both canonical fader keys.
    #[test]
    fn semantic_tree_walk_covers_all_mounted_keys() {
        let mut gui = ruviform_ui_test::FakeGuiTest::new();
        let window = gui.open_window();
        let view = ViewInstanceId::new(1).expect("view id 1 is non-zero");
        let spec = sv_fader_dock_fixture().spec.clone();
        gui.mount_view(window, view, spec.clone())
            .expect("fader fixture spec mounts");
        let tree = semantic_tree_json(&mut gui, window, view, &spec);
        for key in [
            "panel",
            "mixer-tabs",
            "Ch 1",
            "fader-ch1",
            "Ch 2",
            "fader-ch2",
        ] {
            assert!(tree.contains_key(key), "semantic_tree missing `{key}`");
        }
        assert!(
            tree["fader-ch1"].is_object(),
            "fader-ch1 must carry a snapshot object"
        );
    }

    /// The dock spec's tree is the panel + slot pair — the walk
    /// derives the same two keys the mount case previously listed
    /// by hand, now from the spec itself.
    #[test]
    fn semantic_tree_walk_covers_dock_spec() {
        let mut gui = ruviform_ui_test::FakeGuiTest::new();
        let window = gui.open_window();
        let view = ViewInstanceId::new(1).expect("view id 1 is non-zero");
        let spec = plugin_dock_view_spec();
        gui.mount_view(window, view, spec.clone())
            .expect("dock spec mounts");
        let tree = semantic_tree_json(&mut gui, window, view, &spec);
        assert_eq!(tree.len(), 2, "panel + slot only: {tree:?}");
        assert!(tree.contains_key("plugin.dock"));
        assert!(tree.contains_key(PLUGIN_DOCK_SLOT_KEY));
    }

    /// AC4 'OS and GPU' — the display-adapter evidence projection
    /// carries provenance (`source`/`supported`/`truncated`/
    /// `error`), every enumerated adapter field, and the monitor
    /// census; a failed first enumeration call records `error`
    /// with an honest empty list rather than fabricated devices.
    #[test]
    fn display_adapters_json_shape() {
        let inventory = osgpu::DisplayAdapters {
            supported: true,
            adapters: vec![osgpu::DisplayAdapter {
                index: 0,
                device_name: "\\\\.\\DISPLAY1".to_string(),
                device_string: "Test GPU".to_string(),
                device_id: "PCI\\VEN_0000&DEV_0000".to_string(),
                device_key: "\\\\Registry\\\\Machine\\\\GPU".to_string(),
                state_flags: 5,
                attached_to_desktop: true,
                primary: true,
                monitors: vec![osgpu::DisplayMonitor {
                    index: 0,
                    device_name: "\\\\?\\DISPLAY#MON#1#{guid}".to_string(),
                    device_string: "Generic PnP Monitor".to_string(),
                    device_id: "MONITOR\\TEST\\{guid}".to_string(),
                    device_key: "\\\\Registry\\\\Machine\\\\MON".to_string(),
                    state_flags: 3,
                }],
            }],
            truncated: false,
            error: None,
        };
        let json = display_adapters_json(&inventory);
        assert_eq!(json["source"], "EnumDisplayDevicesW");
        assert_eq!(json["supported"], true);
        assert_eq!(json["truncated"], false);
        assert_eq!(json["error"], Value::Null);
        let adapter = &json["adapters"][0];
        assert_eq!(adapter["index"], 0);
        assert_eq!(adapter["device_name"], "\\\\.\\DISPLAY1");
        assert_eq!(adapter["device_string"], "Test GPU");
        assert_eq!(adapter["device_id"], "PCI\\VEN_0000&DEV_0000");
        assert_eq!(adapter["device_key"], "\\\\Registry\\\\Machine\\\\GPU");
        assert_eq!(adapter["state_flags"], 5);
        assert_eq!(adapter["attached_to_desktop"], true);
        assert_eq!(adapter["primary"], true);
        let monitor = &adapter["monitors"][0];
        assert_eq!(monitor["index"], 0);
        assert_eq!(monitor["device_name"], "\\\\?\\DISPLAY#MON#1#{guid}");
        assert_eq!(monitor["device_string"], "Generic PnP Monitor");

        // A failed first enumeration call records `error` — the
        // field stays stamped (the session ran) but the adapter
        // list is honestly empty.
        let failed = osgpu::DisplayAdapters {
            supported: true,
            adapters: Vec::new(),
            truncated: false,
            error: Some("EnumDisplayDevicesW failed (win32 error 5)".to_string()),
        };
        let json = display_adapters_json(&failed);
        assert_eq!(json["error"], "EnumDisplayDevicesW failed (win32 error 5)");
        assert_eq!(
            json["adapters"].as_array().expect("adapters array").len(),
            0
        );
    }

    /// On Windows the live `osgpu::display_adapters` enumeration
    /// must be honest: `supported`, and either at least one
    /// adapter carrying its GDI identity fields or a recorded
    /// `error` — never a silently empty, unexplained list.
    #[cfg(windows)]
    #[test]
    fn display_adapters_live_enumeration_is_honest() {
        let inventory = osgpu::display_adapters();
        assert!(inventory.supported);
        if inventory.adapters.is_empty() {
            assert!(
                inventory.error.is_some(),
                "zero adapters with no recorded error is a fabricated record"
            );
            return;
        }
        for (position, adapter) in inventory.adapters.iter().enumerate() {
            assert_eq!(
                adapter.index as usize, position,
                "adapters record idevnum order"
            );
            assert!(
                !adapter.device_name.is_empty(),
                "adapter {} carries no device_name",
                adapter.index
            );
            assert!(
                !adapter.device_string.is_empty()
                    || !adapter.device_id.is_empty()
                    || !adapter.device_key.is_empty(),
                "adapter {} carries no GPU identity field",
                adapter.index
            );
            assert_eq!(
                adapter.attached_to_desktop,
                adapter.state_flags & 1 != 0,
                "attached_to_desktop must decode StateFlags bit 0"
            );
            assert_eq!(
                adapter.primary,
                adapter.state_flags & 4 != 0,
                "primary must decode StateFlags bit 2"
            );
        }
    }

    fn rect(left: i32, top: i32, width: u32, height: u32) -> ospix::ScreenRect {
        ospix::ScreenRect {
            left,
            top,
            width,
            height,
        }
    }

    /// A solid-color `width`×`height` capture — `rgba` filled with
    /// the given R,G,B (alpha 255).
    fn solid_capture(width: u32, height: u32, r: u8, g: u8, b: u8) -> ospix::PixelCapture {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = 255;
        }
        ospix::PixelCapture {
            width,
            height,
            rgba,
            backend: "test",
        }
    }

    /// `rect_intersection` returns exactly the overlapping region —
    /// edge-touching and disjoint rectangles must not match, and the
    /// i64 intermediates must not panic on extreme coordinates.
    #[test]
    fn rect_intersection_overlap_and_edges() {
        let a = rect(0, 0, 10, 10);
        assert_eq!(
            rect_intersection(a, rect(5, 5, 10, 10)),
            Some(rect(5, 5, 5, 5))
        );
        assert_eq!(rect_intersection(a, rect(10, 0, 5, 5)), None, "edge touch");
        assert_eq!(rect_intersection(a, rect(20, 0, 5, 5)), None, "disjoint");
        assert_eq!(
            rect_intersection(rect(i32::MIN, i32::MIN, u32::MAX, u32::MAX), a),
            Some(a)
        );
    }

    /// `rect_contains` is inclusive on the far edge and rejects any
    /// pixel outside — the cover-candidate containment predicate.
    #[test]
    fn rect_contains_boundaries() {
        let outer = rect(0, 0, 10, 10);
        assert!(rect_contains(outer, rect(0, 0, 10, 10)));
        assert!(rect_contains(outer, rect(2, 2, 8, 8)));
        assert!(!rect_contains(outer, rect(0, 0, 11, 5)));
        assert!(!rect_contains(outer, rect(-1, 0, 5, 5)));
    }

    /// `color_bin` quantizes 5 bits per channel — values inside one
    /// bin share it, values across a bin edge do not.
    #[test]
    fn color_bin_quantizes() {
        assert_eq!(color_bin(0, 0, 0), 0);
        assert_eq!(color_bin(255, 255, 255), 0x7fff);
        assert_eq!(color_bin(8, 8, 8), color_bin(15, 15, 15));
        assert_ne!(color_bin(7, 0, 0), color_bin(8, 0, 0));
    }

    /// `fingerprint_match` compares only the rect overlap: identical
    /// solid rasters match at 1.0, different colors at 0.0, a
    /// capture whose dims disagree with its rect is skipped (never
    /// a fabricated fraction), and a partial overlap compares only
    /// the shared pixels.
    #[test]
    fn fingerprint_match_semantics() {
        let screen_rect = rect(0, 0, 4, 4);
        let same = solid_capture(4, 4, 10, 200, 10);
        assert_eq!(
            fingerprint_match(&same, screen_rect, &same, screen_rect),
            Some((1.0, 16))
        );
        let other = solid_capture(4, 4, 200, 10, 10);
        assert_eq!(
            fingerprint_match(&same, screen_rect, &other, screen_rect),
            Some((0.0, 16))
        );
        // Raster covering only the right half of the screen rect —
        // 8 overlap pixels, all matching.
        let half = solid_capture(2, 4, 10, 200, 10);
        assert_eq!(
            fingerprint_match(&same, screen_rect, &half, rect(2, 0, 2, 4)),
            Some((1.0, 8))
        );
        // Dims disagreeing with the declared rect → honest skip.
        let lying = ospix::PixelCapture {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
            backend: "test",
        };
        assert_eq!(
            fingerprint_match(&lying, screen_rect, &same, screen_rect),
            None
        );
        assert_eq!(
            fingerprint_match(&same, screen_rect, &lying, rect(0, 0, 4, 4)),
            None
        );
        // No overlap → None.
        assert_eq!(
            fingerprint_match(&same, screen_rect, &same, rect(100, 100, 4, 4)),
            None
        );
    }

    /// `top_colors` ranks bins by pixel count and reports the
    /// quantized (bin-center) RGB values.
    #[test]
    fn top_colors_ranking() {
        let mut rgba = Vec::new();
        for _ in 0..3 {
            rgba.extend_from_slice(&[0, 0, 0, 255]);
        }
        for _ in 0..2 {
            rgba.extend_from_slice(&[255, 255, 255, 255]);
        }
        let colors = top_colors(&rgba, 2);
        assert_eq!(colors.len(), 2);
        assert_eq!(colors[0]["count"], 3);
        assert_eq!(colors[0]["r"], 0);
        assert_eq!(colors[1]["count"], 2);
        // Bin center of 255>>3=31 → 31<<3=248.
        assert_eq!(colors[1]["r"], 248);
    }
}
