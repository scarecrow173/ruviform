//! Driver-neutral Component/View spec contract + headless projection
//! (Issue #387).
//!
//! [`ViewSpec`]/[`ComponentSpec`] are pure data: they carry no GPUI,
//! DOM, OS, or toolkit types. [`ViewHost`] is the authoritative
//! headless projection engine — it reconciles spec trees by
//! [`ComponentKey`], owns the [`crate::behavior`] dispatchers and
//! per-control [`crate::behavior::CommandBinding`]s, and emits typed
//! [`ProjectionOp`]/[`ViewEvent`] records. Renderers (GPUI, fake,
//! future backends) translate specs to elements and normalize input
//! into [`crate::behavior::ControlInput`] — the semantic rules live
//! here once.
//!
//! **RT contract:** non-RT only.

mod accessibility;
mod edit;
mod splitter;
pub use crate::text_edit::TextAreaSpec;
use crate::text_edit::TextDraft;
pub use accessibility::{VisibleA11yId, VisibleA11yNode};
pub(crate) use splitter::Resize;
pub use splitter::{
    DockSplitterSpec, SPLITTER_RESIZE_ACTION, SplitterDrag, SplitterLimits, SplitterRange,
};

use std::collections::{HashMap, VecDeque};
use std::fmt::{Display, Formatter};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::behavior::{
    AvailabilityFlags, CommandBinding, CommandId, CommandIntent, CommandParam, CommandParams,
    CommandPhase, CommandReceipt, ControlId, ControlInput, DetachPolicy, InteractionControlOptions,
    InteractionDispatcher, InteractionEvent, LogicalTarget, ReceiptStatus, Revision,
    StateProjection, ValueDescriptor, ValuePorts, intent_from_gesture, validate_descriptor,
};
use crate::dock::{Axis, ViewInstanceId};
use crate::ipc::Event;

/// Stable component identifier within a [`ViewSpec`] tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ComponentKey(pub String);

impl From<&str> for ComponentKey {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl Display for ComponentKey {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Layout orientation for a control or container.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Orientation {
    /// Left-to-right.
    Horizontal,
    /// Top-to-bottom.
    Vertical,
}

/// Backend-neutral accessibility role. Renderers map these to their
/// platform a11y model; the set is intentionally minimal for the
/// first vertical slices.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum A11yRole {
    /// Continuous value control (Fader/Seek).
    Slider,
    /// Tab strip container.
    TabList,
    /// Single tab.
    Tab,
    /// Grouping container (Panel).
    Group,
    /// Non-interactive visualization (Waveform/Meter/TimeAxis/Spectrogram).
    Img,
    /// Binary switch (Toggle).
    Switch,
    /// Static text (Label).
    Text,
    /// Table grid (Table).
    Table,
    /// Table row (Table header and data rows).
    Row,
    /// Table column header.
    ColumnHeader,
    /// Table data cell. A missing cell has no value but keeps its position.
    Cell,
    /// Value-less command trigger (Button).
    Button,
    /// Free text entry (text `Input`).
    TextBox,
    /// Bounded number entry (integer/decimal `Input`).
    SpinButton,
}

/// Accessibility semantics carried by a spec. `value_min`/`value_max`/
/// `value_text` describe the *range*; the live value/text comes from
/// the host's display state at render time.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct A11ySpec {
    /// Component role.
    pub role: Option<A11yRole>,
    /// Accessible label.
    pub label: Option<String>,
    /// Orientation override for a11y.
    pub orientation: Option<Orientation>,
    /// Value minimum for `Slider`-like roles.
    pub value_min: Option<f64>,
    /// Value maximum for `Slider`-like roles.
    pub value_max: Option<f64>,
    /// Static value text override.
    pub value_text: Option<String>,
}

/// Visual state that does not alter behavior semantics. `read_only`/
/// `disabled`/`constant` live on [`ValueDescriptor`] as the
/// availability authority — this struct only carries the renderable
/// error state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ComponentVisualState {
    /// Error message shown and exposed to a11y (`invalid` semantics).
    /// Does not block gestures.
    pub error: Option<String>,
}

/// A weighted container using the same axis and ratio as a dock split.
///
/// The first child takes `ratio` of the extent; all remaining children
/// share the rest equally. It is a presentation node, not a draggable
/// splitter or a workspace mutation. Non-RT.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitSpec {
    /// Stable component key.
    pub key: ComponentKey,
    /// Direction along which children are laid out.
    pub axis: Axis,
    /// Finite, strictly between zero and one.
    pub ratio: f64,
    /// At least two children, in display order.
    pub children: Vec<ComponentSpec>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Semantic grouping metadata.
    pub a11y: A11ySpec,
}

impl SplitSpec {
    /// The child's normalized share, or `None` for an invalid split or index.
    #[must_use]
    #[expect(clippy::cast_precision_loss)]
    pub fn fraction(&self, index: usize) -> Option<f64> {
        let count = self.children.len();
        if count < 2
            || index >= count
            || !self.ratio.is_finite()
            || !(0.0 < self.ratio && self.ratio < 1.0)
        {
            return None;
        }
        Some(if index == 0 {
            self.ratio
        } else {
            (1.0 - self.ratio) / (count - 1) as f64
        })
    }
}

/// Grouping container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PanelSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Optional title shown on the panel chrome.
    pub title: Option<String>,
    /// Child components, laid out vertically.
    pub children: Vec<ComponentSpec>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// A single tab: stable key + title + child tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Tab title.
    pub title: String,
    /// Tab content.
    pub child: Box<ComponentSpec>,
}

/// Tab strip + active child.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabsSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Index of the active tab (`< tabs.len()`).
    pub active: usize,
    /// Tabs in order.
    pub tabs: Vec<TabSpec>,
    /// Tab selection; `None` keeps the strip spec-driven (the active tab
    /// changes only through a new spec).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<TabsSelectionSpec>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// Continuous-value control spec shared by `Fader` and `Seek`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Binding-level control id (defaults to `key`).
    pub control_id: Option<ControlId>,
    /// Logical command target used as the intent fallback target.
    pub target: Option<LogicalTarget>,
    /// Value contract.
    pub descriptor: ValueDescriptor,
    /// Layout orientation.
    pub orientation: Orientation,
    /// Terminal policy for detach when the input does not override it.
    pub detach_policy: DetachPolicy,
    /// Marks the control unsupported: every mutating input notifies
    /// `UnavailableReason::Unsupported`.
    pub unsupported: bool,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// One resolved waveform drawing bin — the contract-layer payload for
/// `ruviform-viz::ViewBin` + `LodBucket` (same field semantics:
/// `count == 0` ⇒ empty bin, `NaN` statistics ⇒ gap/missing data).
///
/// The bounded query / LOD build / cancellation machinery stays in
/// `ruviform-viz` on the consumer side; this spec only carries the
/// already-resolved, bounded payload.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WaveformBin {
    /// First frame the bin covers (inclusive).
    pub start: u64,
    /// Last frame the bin covers (exclusive).
    pub end: u64,
    /// Minimum finite sample (`NaN` when empty).
    pub min: f64,
    /// Maximum finite sample (`NaN` when empty).
    pub max: f64,
    /// RMS over finite samples (`NaN` when empty).
    pub rms: f64,
    /// Finite samples aggregated (`0` = nothing covered).
    pub count: u64,
}

/// Upper bound on total bins a `Waveform` spec may carry — keeps spec
/// payloads bounded by construction.
pub const MAX_WAVEFORM_BINS: usize = 16384;

/// One resolved level-meter bin — peak/RMS over a frame span.
/// `count == 0` marks an empty bin (no samples covered); `NaN`
/// statistics carry the same gap/missing-data meaning as
/// [`WaveformBin`]. Level values are consumer-domain amplitudes —
/// the contract does not prescribe dB or linear scale.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeterBin {
    /// First frame the bin covers (inclusive).
    pub start: u64,
    /// Last frame the bin covers (exclusive).
    pub end: u64,
    /// Peak absolute level over the bin (`NaN` when empty).
    pub peak: f64,
    /// RMS level over the bin (`NaN` when empty).
    pub rms: f64,
    /// Samples aggregated (`0` = nothing covered).
    pub count: u64,
}

/// Upper bound on total bins a `Meter` spec may carry.
pub const MAX_METER_BINS: usize = 8192;

/// Level-meter visualization component. Payload is resolved data,
/// not a query — renderers draw the bins they are given. Levels are
/// unipolar (no min/max pair like [`WaveformBin`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeterSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Channel count (`>= 1`, matches `channel_levels.len()`).
    pub channels: usize,
    /// Resolved level bins per channel (`channel_levels.len() ==
    /// channels`, total bins `<= MAX_METER_BINS`).
    pub channel_levels: Vec<Vec<MeterBin>>,
    /// Viewport frame range the bins cover.
    pub viewport: Range<u64>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// One resolved time-axis tick. `at` is expressed in the same frame
/// units as the owning [`TimeAxisSpec::viewport`] (fractional values
/// allowed — ticks need not align to whole frames); `label` is the
/// consumer-resolved display text (the contract carries no timebase
/// formatting — `ruviform-viz`'s `SampleTimebase`/`FrameGrid` are the
/// consumer-side resolution path).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxisTick {
    /// Tick position in viewport frame units.
    pub at: f64,
    /// Display label.
    pub label: String,
    /// Major ticks render stronger than minor ones.
    pub major: bool,
}

/// Upper bound on ticks a `TimeAxis` spec may carry.
pub const MAX_TIME_AXIS_TICKS: usize = 1024;

/// Time/ruler axis component — non-interactive resolved tick marks.
/// Consumers resolve tick positions and labels through their own
/// timebase (`ruviform-viz` timeline primitives on the consumer
/// side); the spec only carries the resolved payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimeAxisSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Viewport frame range the axis spans.
    pub viewport: Range<u64>,
    /// Resolved ticks (`<= MAX_TIME_AXIS_TICKS`).
    pub ticks: Vec<AxisTick>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// Waveform visualization component. Payload is resolved data, not a
/// query — renderers draw the bins they are given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaveformSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Samples per second (integer Hz).
    pub sample_rate: u32,
    /// Channel count (`>= 1`, matches `channel_bins.len()`).
    pub channels: usize,
    /// Per-channel total frame count.
    pub frames: u64,
    /// Viewport frame range the bins cover.
    pub viewport: Range<u64>,
    /// Resolved bins per channel (`channel_bins.len() == channels`,
    /// total bins `<= MAX_WAVEFORM_BINS`).
    pub channel_bins: Vec<Vec<WaveformBin>>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// One resolved spectrogram time column — a frame span with one
/// magnitude per frequency row. `count == 0` ⇒ empty column (gap), and
/// a `NaN` magnitude ⇒ missing data for that cell. The gap semantics
/// match [`WaveformBin`]; the magnitudes are consumer-resolved values
/// (`ruviform-viz` `Tile` values on the consumer side).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpectrogramColumn {
    /// First frame the column covers (inclusive).
    pub start: u64,
    /// Last frame the column covers (exclusive).
    pub end: u64,
    /// Finite cells in `magnitudes` (`0..=rows`; `0` = gap column).
    /// Counts output cells, not source samples: the consumer derives
    /// it from the `ruviform-viz` tile (`TileColumn::count`).
    pub count: u64,
    /// Magnitude per frequency row, row 0 = lowest Hz
    /// (`len() == SpectrogramSpec::rows`).
    pub magnitudes: Vec<f64>,
}

/// Upper bound on total cells (`columns × rows`) a `Spectrogram` spec
/// may carry — keeps spec payloads bounded by construction.
pub const MAX_SPECTROGRAM_CELLS: usize = 65536;

/// Spectrogram visualization component. Payload is resolved data, not
/// a query — renderers draw the cells they are given. `magnitude_range`
/// is the consumer-resolved display range that renderers map onto
/// intensity (values outside it clamp); the contract does not
/// prescribe dB or linear scale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpectrogramSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Viewport frame range the columns cover.
    pub viewport: Range<u64>,
    /// Frequency rows per column (`>= 1`).
    pub rows: usize,
    /// Display range for magnitudes (`start < end`, both finite).
    pub magnitude_range: Range<f64>,
    /// Resolved time columns (`magnitudes.len() == rows` per column,
    /// `columns.len() * rows <= MAX_SPECTROGRAM_CELLS`).
    pub columns: Vec<SpectrogramColumn>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// A region reserved for a native surface slot (Issue #388
/// [`NativeSurfaceSlot`](crate::NativeSurfaceSlot) port).
///
/// The component is **non-interactive and declarative**: it marks
/// where in the Panel/Tab layout a native child surface lives, so the
/// renderer can project the laid-out bounds — including ancestor
/// clip rects and inactive-tab suppression — onto the slot port.
/// The runtime [`SurfaceSlotId`](crate::SurfaceSlotId) is *not* part
/// of the spec: slots are minted by `declare_slot` against a live
/// window, so consumers bind `key → slot` on the driver side
/// (`GpuiDriver::bind_native_slot`) after window creation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeSlotSpec {
    /// Component key — also the `bind_native_slot` lookup key.
    pub key: ComponentKey,
    /// Minimum logical `[width, height]` the region reserves when the
    /// layout would otherwise give it zero extent.
    pub min_size: Option<[f64; 2]>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics.
    pub a11y: A11ySpec,
}

/// Static text label. The text is the consumer-resolved display string;
/// the contract does not format or localize it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Resolved display text.
    pub text: String,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics. `role` defaults to [`A11yRole::Text`].
    pub a11y: A11ySpec,
}

/// One resolved table cell value. The consumer resolves the value;
/// [`Display`] is the single canonical text form every renderer uses.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CellValue {
    /// Resolved text.
    Text(String),
    /// Resolved finite number (non-finite values are rejected on mount).
    Number(f64),
}

impl Display for CellValue {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(s) => f.write_str(s),
            Self::Number(n) => n.fmt(f),
        }
    }
}

/// Upper bound on rows a `Table` spec may carry.
pub const MAX_TABLE_ROWS: usize = 4096;

/// Upper bound on columns a `Table` spec may carry.
pub const MAX_TABLE_COLUMNS: usize = 64;

/// Discrete action name of a table row-selection intent. Its params are
/// `{"row": <index>}` in the spec's row order at the time of selection.
pub const TABLE_SELECT_ACTION: &str = "select";

/// Row-selection capability of a [`TableSpec`]. Selecting a row issues a
/// discrete `Action` intent on `target` with action [`TABLE_SELECT_ACTION`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableSelectionSpec {
    /// Logical command target of the selection intent.
    pub target: LogicalTarget,
}

/// Discrete action name of a tab-selection intent. Its params are
/// `{"index": <index>}` in the spec's tab order at the time of selection.
pub const TAB_SELECT_ACTION: &str = "tab-select";

/// Tab-selection capability of a [`TabsSpec`]. Pressing a tab header
/// issues a discrete `Action` intent on `target` with action
/// [`TAB_SELECT_ACTION`]; the displayed tab follows the receipt contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabsSelectionSpec {
    /// Logical command target of the selection intent.
    pub target: LogicalTarget,
}

/// Read-only table of resolved cells. Column and row order are kept as
/// declared. A `None` cell is a missing value: it stays in its position
/// so later cells in the row do not shift. A `List` is a one-column table.
/// With a `selection`, rows are selectable (see [`ViewHost::select_row`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Column headers in display order.
    pub columns: Vec<String>,
    /// Rows in display order (each row has exactly `columns.len()`
    /// cells, `None` for a missing value).
    pub rows: Vec<Vec<Option<CellValue>>>,
    /// Row selection; `None` keeps the table read-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<TableSelectionSpec>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics. `role` defaults to [`A11yRole::Table`].
    pub a11y: A11ySpec,
}

/// Value-less command trigger. Pressing it ([`ViewHost::invoke`]) issues
/// one discrete `Action` intent carrying `target`, `action`, and `params`.
/// Its phase follows the command receipt contract, like any other command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ButtonSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Resolved display text.
    pub label: String,
    /// Logical command target of the emitted intent.
    pub target: LogicalTarget,
    /// Discrete action name of the emitted intent.
    pub action: String,
    /// Action parameters, carried verbatim in the emitted intent.
    #[serde(default)]
    pub params: Option<serde_json::Value>,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics. `role` defaults to [`A11yRole::Button`].
    pub a11y: A11ySpec,
}

/// The entered value an [`InputSpec`] accepts — the input kind plus its
/// bounds. Bounds are inclusive and independently optional; an absent
/// bound leaves that side unbounded.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum InputValueSpec {
    /// Free text — submits the entered text verbatim as
    /// [`crate::behavior::CommandParam::Text`].
    Text,
    /// Integer entry — parses the entered text (trimmed) as `i64` and
    /// submits it as [`crate::behavior::CommandParam::Integer`].
    Integer {
        /// Inclusive lower bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        /// Inclusive upper bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
    },
    /// Decimal entry — parses the entered text (trimmed) as a finite
    /// `f64` and submits it as [`crate::behavior::CommandParam::Number`].
    Number {
        /// Inclusive lower bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        /// Inclusive upper bound.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
}

impl InputValueSpec {
    /// The a11y role this value kind defaults to.
    fn a11y_role(&self) -> A11yRole {
        match self {
            Self::Text => A11yRole::TextBox,
            Self::Integer { .. } | Self::Number { .. } => A11yRole::SpinButton,
        }
    }

    /// Parses the entered `text` into the [`crate::behavior::CommandParam`]
    /// this kind accepts — verbatim for `Text`, trimmed for the numeric
    /// kinds — and enforces `min`/`max`. A text that does not parse, a
    /// non-finite number, or an out-of-range value is rejected; the
    /// caller emits nothing on `Err`.
    fn parse(&self, key: &ComponentKey, text: &str) -> Result<CommandParam, ViewError> {
        match self {
            Self::Text => Ok(CommandParam::Text(text.to_string())),
            Self::Integer { min, max } => {
                let value: i64 = text
                    .trim()
                    .parse()
                    .map_err(|_| invalid_input(key, format!("{text:?} is not an integer")))?;
                if let Some(m) = min
                    && value < *m
                {
                    return Err(invalid_input(key, format!("{value} is below {m}")));
                }
                if let Some(m) = max
                    && value > *m
                {
                    return Err(invalid_input(key, format!("{value} is above {m}")));
                }
                Ok(CommandParam::Integer(value))
            }
            Self::Number { min, max } => {
                let value: f64 = text
                    .trim()
                    .parse()
                    .map_err(|_| invalid_input(key, format!("{text:?} is not a number")))?;
                if !value.is_finite() {
                    return Err(invalid_input(
                        key,
                        format!("{text:?} is not a finite number"),
                    ));
                }
                if let Some(m) = min
                    && value < *m
                {
                    return Err(invalid_input(key, format!("{value} is below {m}")));
                }
                if let Some(m) = max
                    && value > *m
                {
                    return Err(invalid_input(key, format!("{value} is above {m}")));
                }
                Ok(CommandParam::Number(value))
            }
        }
    }
}

/// Free-form text/number input widget (Issue #999). The spec declares
/// the command (`target`/`action`/`param`) like a [`ButtonSpec`]; the
/// submitted text is runtime-entered, parsed and bounded per `value`
/// by [`ViewHost::submit_input`], and carried on the emitted intent as
/// `params = {"<param>": <value>}` through the typed
/// [`crate::behavior::CommandParams`] profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputSpec {
    /// Component key.
    pub key: ComponentKey,
    /// Resolved display label.
    pub label: String,
    /// Logical command target of the emitted intent.
    pub target: LogicalTarget,
    /// Discrete action name of the emitted intent.
    pub action: String,
    /// Name of the `params` member carrying the submitted value.
    pub param: String,
    /// Accepted input kind and its bounds — mount-validated,
    /// submit-enforced.
    pub value: InputValueSpec,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility semantics. `role` defaults per `value` kind —
    /// [`A11yRole::TextBox`] for text, [`A11yRole::SpinButton`] for the
    /// numeric kinds; `value_min`/`value_max` may mirror `value`'s
    /// bounds for range-aware a11y.
    pub a11y: A11ySpec,
}

/// Backend-neutral accessibility node derived from a spec. The tree is
/// the single source of truth for `Label`/`Table`/`Button` semantics;
/// renderers consume it instead of re-deriving table structure.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct A11yNode {
    /// Semantic role.
    pub role: A11yRole,
    /// Accessible name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Text content. `None` for a container or a missing cell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<CellValue>,
    /// Child nodes in document order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<A11yNode>,
}

impl A11yNode {
    fn new(
        role: A11yRole,
        name: Option<String>,
        value: Option<CellValue>,
        children: Vec<A11yNode>,
    ) -> Self {
        Self {
            role,
            name,
            value,
            children,
        }
    }
}

impl TableSpec {
    /// Table → header row + data rows → cells. Missing cells stay as
    /// valueless `Cell` nodes so the grid positions remain stable.
    fn a11y_node(&self) -> A11yNode {
        let header = A11yNode::new(
            A11yRole::Row,
            None,
            None,
            self.columns
                .iter()
                .map(|c| {
                    A11yNode::new(
                        A11yRole::ColumnHeader,
                        None,
                        Some(CellValue::Text(c.clone())),
                        Vec::new(),
                    )
                })
                .collect(),
        );
        let rows = self.rows.iter().map(|row| {
            let cells = row
                .iter()
                .map(|cell| A11yNode::new(A11yRole::Cell, None, cell.clone(), Vec::new()))
                .collect();
            A11yNode::new(A11yRole::Row, None, None, cells)
        });
        A11yNode::new(
            self.a11y.role.unwrap_or(A11yRole::Table),
            self.a11y.label.clone(),
            None,
            std::iter::once(header).chain(rows).collect(),
        )
    }
}

/// Component tree node. The set is intentionally minimal for the
/// first two vertical slices (Synvelis Fader+Dock, `AudioLens`
/// Waveform+Seek); new kinds extend this enum rather than a generic
/// widget DSL.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ComponentSpec {
    /// Grouping container.
    Panel(PanelSpec),
    /// Horizontal or vertical weighted container.
    Split(SplitSpec),
    /// Binary split with an explicitly enabled Dock resize action.
    #[serde(rename = "dock_split")]
    DockSplit {
        /// Original layout and children, with no changes to literal construction.
        split: SplitSpec,
        /// Input binding supplied by the dock projection.
        splitter: DockSplitterSpec,
    },
    /// Tab strip + active child.
    Tabs(TabsSpec),
    /// Selectable tabs with an opt-in same-window dock gesture.
    #[serde(rename = "dock_tabs")]
    DockTabs {
        /// The regular selection and content contract.
        tabs: TabsSpec,
        /// The projection's immutable binding for this leaf.
        drag: crate::dock::DockTabDragSpec,
    },
    /// Vertical/horizontal continuous fader.
    Fader(ControlSpec),
    /// Timeline seek control (horizontal fader semantics).
    Seek(ControlSpec),
    /// Continuous control with the same value/gesture contract as
    /// `Fader` (`Begin` → `Preview*` → `Commit|Cancel`). The first GPUI
    /// slice draws it as a vertical bar; a rotary drawing is renderer
    /// work and does not change the headless contract.
    Knob(ControlSpec),
    /// Binary switch. The descriptor must declare the fixed binary
    /// range `{min: 0, max: 1, step: 1}` (linear mapping) — toggle
    /// semantics are inherently two-state and the range is part of
    /// the component's identity, not consumer configuration.
    Toggle(ControlSpec),
    /// Resolved-waveform visualization.
    Waveform(WaveformSpec),
    /// Resolved level-meter visualization.
    Meter(MeterSpec),
    /// Resolved time-axis tick marks.
    #[serde(rename = "time_axis")]
    TimeAxis(TimeAxisSpec),
    /// Resolved spectrogram (time × frequency magnitudes).
    Spectrogram(SpectrogramSpec),
    /// Noninteractive in-memory picture; carries no pixels, file name, or URL.
    #[serde(rename = "image_slot")]
    ImageSlot(crate::image::ImageSlotSpec),
    /// Native-surface region — layout bounds feed the slot port.
    #[serde(rename = "native_slot")]
    NativeSlot(NativeSlotSpec),
    /// Static text label.
    Label(LabelSpec),
    /// Read-only table of resolved cells (a list is a one-column table).
    Table(TableSpec),
    /// Value-less command trigger.
    Button(ButtonSpec),
    /// Free-form text/number input — submits the entered value as one
    /// discrete `Action` intent (Issue #999).
    Input(InputSpec),
    /// Versioned, range-editable multi-line draft. Not a single-line input.
    #[serde(rename = "text_area")]
    TextArea(TextAreaSpec),
}

impl ComponentSpec {
    /// The component's stable key.
    #[must_use]
    pub fn key(&self) -> &ComponentKey {
        match self {
            Self::Panel(s) => &s.key,
            Self::Split(s) | Self::DockSplit { split: s, .. } => &s.key,
            Self::Tabs(s) | Self::DockTabs { tabs: s, .. } => &s.key,
            Self::Fader(s) | Self::Seek(s) | Self::Knob(s) | Self::Toggle(s) => &s.key,
            Self::Waveform(s) => &s.key,
            Self::Meter(s) => &s.key,
            Self::TimeAxis(s) => &s.key,
            Self::Spectrogram(s) => &s.key,
            Self::ImageSlot(s) => &s.key,
            Self::NativeSlot(s) => &s.key,
            Self::Label(s) => &s.key,
            Self::Table(s) => &s.key,
            Self::Button(s) => &s.key,
            Self::Input(s) => &s.key,
            Self::TextArea(s) => &s.key,
        }
    }

    /// Backend-neutral a11y tree for the kinds whose semantics this
    /// contract defines (`Label`, `Table`, `Button`, `Input`). `None`
    /// for other kinds.
    #[must_use]
    pub fn a11y_node(&self) -> Option<A11yNode> {
        match self {
            Self::Label(s) => Some(A11yNode::new(
                s.a11y.role.unwrap_or(A11yRole::Text),
                s.a11y.label.clone(),
                Some(CellValue::Text(s.text.clone())),
                Vec::new(),
            )),
            Self::Table(s) => Some(s.a11y_node()),
            Self::Button(s) => Some(A11yNode::new(
                s.a11y.role.unwrap_or(A11yRole::Button),
                Some(s.a11y.label.clone().unwrap_or_else(|| s.label.clone())),
                None,
                Vec::new(),
            )),
            Self::TextArea(s) => Some(A11yNode::new(
                s.a11y.role.unwrap_or(A11yRole::TextBox),
                Some(s.a11y.label.clone().unwrap_or_else(|| s.label.clone())),
                None,
                vec![],
            )),
            Self::Input(s) => Some(A11yNode::new(
                s.a11y.role.unwrap_or_else(|| s.value.a11y_role()),
                Some(s.a11y.label.clone().unwrap_or_else(|| s.label.clone())),
                None,
                Vec::new(),
            )),
            _ => None,
        }
    }

    /// A short kind name for ops and diagnostics.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Panel(_) => "panel",
            Self::Split(_) => "split",
            Self::DockSplit { .. } => "dock_split",
            Self::Tabs(_) => "tabs",
            Self::DockTabs { .. } => "dock_tabs",
            Self::Fader(_) => "fader",
            Self::Seek(_) => "seek",
            Self::Knob(_) => "knob",
            Self::Toggle(_) => "toggle",
            Self::Waveform(_) => "waveform",
            Self::Meter(_) => "meter",
            Self::TimeAxis(_) => "time_axis",
            Self::Spectrogram(_) => "spectrogram",
            Self::ImageSlot(_) => "image_slot",
            Self::NativeSlot(_) => "native_slot",
            Self::Label(_) => "label",
            Self::Table(_) => "table",
            Self::Button(_) => "button",
            Self::Input(_) => "input",
            Self::TextArea(_) => "text_area",
        }
    }

    /// Control spec for continuous/discrete value controls
    /// (`Fader`/`Seek`/`Knob`/`Toggle`).
    #[must_use]
    pub fn control(&self) -> Option<&ControlSpec> {
        match self {
            Self::Fader(s) | Self::Seek(s) | Self::Knob(s) | Self::Toggle(s) => Some(s),
            _ => None,
        }
    }
}

/// A complete view tree rooted at one component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewSpec {
    /// Root component.
    pub root: ComponentSpec,
}

/// Lifecycle ops emitted by [`ViewHost`] reconciliation.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionOp {
    /// Key newly present in the spec.
    Mounted {
        /// Component key.
        key: ComponentKey,
    },
    /// Same key, changed props — semantic identity preserved.
    Updated {
        /// Component key.
        key: ComponentKey,
    },
    /// Key disappeared from the spec (gestures end per detach policy).
    Removed {
        /// Component key.
        key: ComponentKey,
    },
    /// Host unmounted — every mounted key is torn down.
    Unmounted {
        /// Component key.
        key: ComponentKey,
    },
}

/// Events emitted by [`ViewHost`] for the consumer/transport.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum ViewEvent {
    /// A projection lifecycle op.
    Op(ProjectionOp),
    /// A headless interaction event from one control.
    Gesture {
        /// Component key the control belongs to.
        key: ComponentKey,
        /// The interaction event.
        event: InteractionEvent,
    },
    /// A command intent minted from a gesture event, already bound
    /// with a binding-level `command_id`.
    Intent {
        /// The intent.
        intent: CommandIntent,
        /// Binding-minted command id.
        command_id: CommandId,
        /// Whether the binding expects a receipt for this command.
        expect_receipt: bool,
    },
    /// A mounted component kind the host/renderer does not support.
    Unsupported {
        /// Component key.
        key: ComponentKey,
        /// Kind name.
        kind: String,
    },
}

/// Identity captured when a mounted host queued a command intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewIntentOrigin {
    view: ViewInstanceId,
    attach_epoch: AttachEpoch,
    generation: u64,
}

impl ViewIntentOrigin {
    /// Logical host identity, not an OS window or input-device identity.
    #[must_use]
    pub const fn view(self) -> ViewInstanceId {
        self.view
    }

    /// Runtime incarnation assigned by the session's attach allocator.
    #[must_use]
    pub const fn attach_epoch(self) -> AttachEpoch {
        self.attach_epoch
    }

    /// Host generation at issuance, never re-read during queue drainage.
    #[must_use]
    pub const fn generation(self) -> u64 {
        self.generation
    }

    /// Whether the original issuer is still this attached, mounted host.
    /// Does not authenticate the caller or authorize a domain operation.
    #[must_use]
    pub fn matches(self, host: &ViewHost) -> bool {
        host.spec.is_some()
            && !host.text_detached
            && (self.view, self.attach_epoch, self.generation)
                == (host.view_id, host.attach_epoch, host.generation)
    }
}

/// A drained event and its original host identity, if issued as a live intent.
/// Non-intent events and intent emissions while detached carry no origin.
pub struct QueuedViewEvent {
    event: ViewEvent,
    intent_origin: Option<ViewIntentOrigin>,
}

impl QueuedViewEvent {
    /// Unpack a recorded event without reconstructing its origin.
    #[must_use]
    pub fn into_parts(self) -> (ViewEvent, Option<ViewIntentOrigin>) {
        (self.event, self.intent_origin)
    }
}

/// Errors returned by [`ViewHost`] operations.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum ViewError {
    /// The caller passed a generation that is not current — the input
    /// was produced under a dead view epoch and must not mutate state.
    StaleGeneration {
        /// Current generation.
        expected: u64,
        /// Supplied generation.
        got: u64,
    },
    /// The spec is structurally invalid.
    InvalidSpec {
        /// Human-readable reason.
        detail: String,
    },
    /// The host has no mounted tree — `update` reconciles an
    /// existing mount and is not a remount entry; go through
    /// [`ViewHost::mount`] (the epoch boundary) instead.
    NotMounted,
    /// No component with the given key is mounted.
    UnknownComponent {
        /// The missing key.
        key: ComponentKey,
    },
    /// The input does not apply to the mounted component: wrong kind,
    /// not selectable, or a row outside the table.
    InvalidInput {
        /// Component key the input targeted.
        key: ComponentKey,
        /// Human-readable reason.
        detail: String,
    },
}

impl Display for ViewError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaleGeneration { expected, got } => {
                write!(f, "stale generation {got} (expected {expected})")
            }
            Self::InvalidSpec { detail } => write!(f, "invalid spec: {detail}"),
            Self::NotMounted => write!(f, "no mounted tree — use mount()"),
            Self::UnknownComponent { key } => {
                write!(f, "no mounted component for key {key}")
            }
            Self::InvalidInput { key, detail } => write!(f, "invalid input for {key}: {detail}"),
        }
    }
}

fn invalid_input(key: &ComponentKey, detail: impl Into<String>) -> ViewError {
    ViewError::InvalidInput {
        key: key.clone(),
        detail: detail.into(),
    }
}

impl std::error::Error for ViewError {}

/// Bound on the internal event backlog. Coalescible events evict
/// first; when none remain the oldest event is dropped even when
/// non-droppable — the bound is hard, so *something* must give. A
/// dropped `Intent` is retired honestly (see [`ViewHost::push_event`]):
/// its receipt routing is removed and its pending record marked
/// delivery-lost, so the command surfaces `Timeout` rather than
/// pending forever.
const MAX_VIEW_EVENTS: usize = 512;

/// Bound on receipt-routing entries (`command_id` → owner). Entries
/// whose owner binding still awaits a receipt are protected and the
/// bound yields rather than drop a command the consumer may still
/// answer — the same honesty as `MAX_PENDING_RECORDS`.
const MAX_COMMAND_INDEX: usize = 512;

/// Snapshot of a mounted control's display state.
#[derive(Debug, Clone)]
pub struct ComponentSnapshot {
    /// Current display value (preview while active, committed while
    /// idle) — `None` for non-control components.
    pub display: Option<crate::behavior::ControlValue>,
    /// Last committed value.
    pub committed: Option<crate::behavior::ControlValue>,
    /// Binding display phase (`Idle` when no binding exists).
    pub phase: CommandPhase,
    /// Latest accepted authoritative projection — the only channel
    /// that proves domain state (`None` when none has landed).
    pub observed: Option<StateProjection<serde_json::Value>>,
    /// Displayed selection: the row of a selectable `Table` (`None`
    /// otherwise and when no row is selected), or the displayed active
    /// tab of a `Tabs` (always `Some`). Optimistic: a rejected selection
    /// restores the previous row or tab.
    pub selected: Option<usize>,
    /// Whether the component is mounted.
    pub mounted: bool,
}

#[derive(Debug, Clone)]
struct ControlMeta {
    control_id: ControlId,
    spec: ControlSpec,
}

#[derive(Debug, Clone)]
struct Mounted {
    kind: &'static str,
    spec: ComponentSpec,
    control: Option<ControlMeta>,
    selected: Option<usize>,
}

impl Mounted {
    /// Binding id that owns this component's command intents.
    fn binding_id(&self) -> Option<ControlId> {
        self.control
            .as_ref()
            .map(|c| c.control_id.clone())
            .or_else(|| action_binding_id(&self.spec))
    }
}

/// Binding id of a component that issues command intents without a
/// control: a `Button`, an `Input`, or a `Table`/`Tabs` with a
/// selection. The key is the id.
fn action_binding_id(node: &ComponentSpec) -> Option<ControlId> {
    match node {
        ComponentSpec::Button(b) => Some(b.key.0.clone()),
        ComponentSpec::DockSplit { split, .. } => Some(split.key.0.clone()),
        ComponentSpec::Input(i) => Some(i.key.0.clone()),
        ComponentSpec::TextArea(i) => Some(i.key.0.clone()),
        ComponentSpec::Table(t) if t.selection.is_some() => Some(t.key.0.clone()),
        ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. }
            if t.selection.is_some() =>
        {
            Some(t.key.0.clone())
        }
        _ => None,
    }
}

/// The command-owner id a spec node routes receipts through — the
/// control's effective `control_id` (explicit or key fallback), or the
/// component key for command-bearing non-control kinds. Mirrors
/// [`Mounted::binding_id`]; `None` for kinds that never mint commands.
fn spec_binding_id(node: &ComponentSpec) -> Option<ControlId> {
    node.control()
        .map(|c| c.control_id.clone().unwrap_or_else(|| c.key.0.clone()))
        .or_else(|| action_binding_id(node))
}

/// The selection a freshly mounted `node` displays: a `Tabs` starts on its
/// spec's active tab.
fn initial_selection(node: &ComponentSpec) -> Option<usize> {
    match node {
        ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => Some(t.active),
        _ => None,
    }
}

fn mounted_node(node: &ComponentSpec) -> Mounted {
    Mounted {
        kind: node.kind(),
        spec: node.clone(),
        control: node.control().map(|c| ControlMeta {
            control_id: c.control_id.clone().unwrap_or_else(|| c.key.0.clone()),
            spec: c.clone(),
        }),
        selected: initial_selection(node),
    }
}

/// The displayed selection `row` is valid for `node`. A selectable table
/// keeps only a row that still exists; a tab strip always displays a tab and
/// falls back to its spec's active tab when the displayed one is gone.
fn clamp_selection(row: Option<usize>, node: &ComponentSpec) -> Option<usize> {
    match node {
        ComponentSpec::Table(t) if t.selection.is_some() => row.filter(|&r| r < t.rows.len()),
        ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
            Some(row.filter(|&i| i < t.tabs.len()).unwrap_or(t.active))
        }
        _ => None,
    }
}

/// Reconcile outcome for one `(key, node)` pair.
enum ReconcileAction {
    Mount,
    KindSwap,
    Updated { contract_changed: bool },
    Unchanged,
}

/// Runtime-instance epoch distinguishing live [`ViewHost`]s that
/// share one logical [`ViewInstanceId`].
///
/// A `ViewInstanceId` is the *logical* identity — it survives
/// moves, layout restores, and host recreation by contract. The
/// `AttachEpoch` is the *runtime* identity: a fresh value for every
/// `ViewHost` instance created for that logical id, injected at
/// construction and folded into each binding's command-id
/// namespace. A receipt minted against a dead runtime instance can
/// therefore never resolve onto a command minted by its successor —
/// the same collision class as the per-host `mount_epoch`, closed
/// across `Drop`+recreate boundaries.
///
/// Mint via [`AttachEpochAllocator`]; a literal `AttachEpoch::new`
/// is legal for single-shot hosts when the caller owns uniqueness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AttachEpoch(u64);

impl AttachEpoch {
    /// Wraps a raw value as an [`AttachEpoch`]. Callers minting
    /// literals must uphold the uniqueness contract themselves —
    /// prefer [`AttachEpochAllocator`] whenever more than one host
    /// can exist per logical id.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw epoch value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl Display for AttachEpoch {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Session-scoped allocator of [`AttachEpoch`]s — the authority
/// that tells two runtime instances of one logical view apart.
///
/// The party that owns the logical-id lifecycle (the consumer's
/// view session / dock restore path — whatever creates and drops
/// [`ViewHost`]s) owns one allocator and injects each minted epoch
/// into `ViewHost::new`. Uniqueness is guaranteed per allocator,
/// which is honest because command ids and their receipts are
/// inbox-scoped: a receipt can only arrive through the live session
/// that minted the command, so a restarted process or session —
/// which starts a fresh allocator at the same values — can never
/// receive the dead session's receipts.
///
/// `mint` is monotonic `u64`; exhaustion panics rather than
/// silently reusing a value (2^64 mints is unreachable in any real
/// session). No `Default`/`Clone`: a second allocator mints the same
/// sequence and silently re-opens the collision it exists to close —
/// the composition root constructs exactly one per session.
#[derive(Debug)]
pub struct AttachEpochAllocator {
    next: u64,
}

#[expect(
    clippy::new_without_default,
    reason = "Default is deliberately withheld — a second allocator mints the same sequence and re-opens the collision"
)]
impl AttachEpochAllocator {
    /// An empty allocator; the first minted epoch is `1`.
    #[must_use]
    pub fn new() -> Self {
        Self { next: 0 }
    }

    /// Mints the next runtime-instance epoch.
    ///
    /// # Panics
    /// After 2^64 mints — unreachable in a real session; a panic is
    /// honest where silently reusing an epoch would reopen the
    /// stale-receipt collision the epoch exists to close.
    pub fn mint(&mut self) -> AttachEpoch {
        self.next = self
            .next
            .checked_add(1)
            .expect("AttachEpochAllocator exhausted (2^64 mints)");
        AttachEpoch(self.next)
    }
}

/// Headless projection engine for one [`ViewInstanceId`].
///
/// Owns the spec tree, per-control [`InteractionDispatcher`], and
/// per-control [`CommandBinding`]s. `mount`/`update`/`unmount`
/// reconcile by [`ComponentKey`]; `dispatch_input` routes inputs to
/// controls and emits intents through the bindings. A `generation`
/// guards every mutation — stale generations are rejected with
/// [`ViewError::StaleGeneration`] and never mutate the current tree.
pub struct ViewHost {
    view_id: ViewInstanceId,
    /// Runtime-instance epoch for this host — fixed at construction
    /// and part of every binding's command-id namespace. Two hosts
    /// created for the same logical id (drop → recreate, layout
    /// restore) carry distinct epochs, so a receipt minted against
    /// one can never resolve inside the other.
    attach_epoch: AttachEpoch,
    generation: u64,
    /// Mount epoch — bumped on every fresh `mount` after `unmount`.
    /// It is part of each binding's command-id namespace so ids
    /// minted under a dead epoch can never collide with (and be
    /// answered as) ids minted under the live one.
    mount_epoch: u64,
    spec: Option<ViewSpec>,
    mounted: HashMap<ComponentKey, Mounted>,
    drafts: HashMap<ComponentKey, TextDraft>,
    text_detached: bool,
    dispatcher: InteractionDispatcher,
    bindings: HashMap<ControlId, CommandBinding>,
    /// `command_id` → owning control. Receipts arrive through the IPC
    /// envelope carrying only the minted id; this index routes them
    /// back. Entries drop on terminal receipts, control unregister,
    /// lifecycle clears, and liveness-class eviction under
    /// [`MAX_COMMAND_INDEX`] — unresolved receipt-expecting commands
    /// are protected and the bound yields rather than strand them.
    command_index: HashMap<CommandId, ControlId>,
    /// `control_id` → highest accepted projection revision — the
    /// cross-epoch correlation floor. `unmount` drops every binding
    /// (and with it `last_observed`), so without this mark a fresh
    /// binding would accept any *first* revision and a delayed
    /// pre-remount projection could land once. The floor survives
    /// `unmount`/`detach`/`update` for the host's whole attach epoch:
    /// a projection that does not advance it is stale and dropped.
    /// It is never cleared except by dropping the host — the same
    /// boundary that ends the attach epoch itself.
    projection_floors: HashMap<ControlId, Revision>,
    ports: HashMap<ControlId, ValuePorts>,
    /// Host-wide sequence of discrete `Action` intents (Button, Table
    /// selection), monotonic like a control's element sequence.
    action_sequence: u64,
    /// Supersedes pointer sessions on a new press or successful re-projection.
    splitter_session: u64,
    /// Selection to restore when its command settles as `rejected` /
    /// `unsupported`: `command_id` → (table key, previously displayed row).
    /// Released by any terminal receipt, detach, and unmount.
    selection_undo: HashMap<CommandId, (ComponentKey, Option<usize>)>,
    events: VecDeque<QueuedViewEvent>,
}

impl ViewHost {
    /// Creates an empty host for `view_id` (detached, generation 0)
    /// carrying `attach_epoch` as its runtime-instance identity.
    /// Mint the epoch from the session's [`AttachEpochAllocator`] —
    /// two hosts for one logical id must never share an epoch.
    #[must_use]
    pub fn new(view_id: ViewInstanceId, attach_epoch: AttachEpoch) -> Self {
        Self {
            view_id,
            attach_epoch,
            generation: 0,
            mount_epoch: 0,
            spec: None,
            mounted: HashMap::new(),
            drafts: HashMap::new(),
            text_detached: false,
            dispatcher: InteractionDispatcher::new(),
            bindings: HashMap::new(),
            command_index: HashMap::new(),
            projection_floors: HashMap::new(),
            ports: HashMap::new(),
            action_sequence: 0,
            splitter_session: 0,
            selection_undo: HashMap::new(),
            events: VecDeque::new(),
        }
    }

    /// The view this host projects.
    #[must_use]
    pub fn view_id(&self) -> ViewInstanceId {
        self.view_id
    }

    /// The runtime-instance epoch this host was constructed with —
    /// fixed for the host's lifetime and part of every minted
    /// command-id namespace. Scenario/test adapters pin it at target
    /// resolution and re-check it before each operation so a receipt
    /// or observation can never be attributed to a recreated host.
    #[must_use]
    pub const fn attach_epoch(&self) -> AttachEpoch {
        self.attach_epoch
    }

    /// The current generation. Callers must pass this back to
    /// `update`/`dispatch_input`; adapters read it after `mount`/
    /// `detach` bumps it (`detach` also returns it; `attach`
    /// returns `()` — read the getter).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The current spec, if mounted.
    #[must_use]
    pub fn spec(&self) -> Option<&ViewSpec> {
        self.spec.as_ref()
    }

    /// Backend-neutral a11y tree of a mounted component. `None` when the
    /// key is not mounted or its kind defines no a11y tree.
    #[must_use]
    pub fn a11y_node(&self, key: &ComponentKey) -> Option<A11yNode> {
        self.mounted.get(key)?.spec.a11y_node()
    }

    /// True even for slots in inactive tabs. Ordinary cross-window moves
    /// must not remount a native surface under another window's ownership.
    #[must_use]
    pub fn has_native_slot(&self) -> bool {
        self.mounted
            .values()
            .any(|node| matches!(node.spec, ComponentSpec::NativeSlot(_)))
    }

    /// Whether this is the canonical key of a mounted CPU-image destination.
    /// A tab header alias is selectable, but is not itself a paint destination.
    #[must_use]
    pub fn has_image_slot(&self, key: &ComponentKey) -> bool {
        self.mounted
            .get(key)
            .is_some_and(|n| matches!(&n.spec, ComponentSpec::ImageSlot(s) if &s.key == key))
    }

    /// Currently mounted component keys.
    #[must_use]
    pub fn mounted_keys(&self) -> Vec<ComponentKey> {
        let mut keys: Vec<ComponentKey> = self.mounted.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Supplies function ports for a control before or after mount —
    /// `ValuePorts` are local-only and never part of the spec.
    pub fn register_ports(&mut self, control_id: ControlId, ports: ValuePorts) {
        self.ports.insert(control_id, ports);
    }

    fn check_gen(&self, generation: u64) -> Result<(), ViewError> {
        if generation != self.generation {
            return Err(ViewError::StaleGeneration {
                expected: self.generation,
                got: generation,
            });
        }
        Ok(())
    }

    /// Validate a spec tree. Returns the flattened `(key, node)` list
    /// when valid.
    pub(crate) fn validate_spec(
        spec: &ViewSpec,
    ) -> Result<Vec<(&ComponentKey, &ComponentSpec)>, ViewError> {
        fn walk<'a>(
            node: &'a ComponentSpec,
            flat: &mut Vec<(&'a ComponentKey, &'a ComponentSpec)>,
        ) {
            flat.push((node.key(), node));
            match node {
                ComponentSpec::Panel(p) => {
                    for c in &p.children {
                        walk(c, flat);
                    }
                }
                ComponentSpec::Split(p) | ComponentSpec::DockSplit { split: p, .. } => {
                    for c in &p.children {
                        walk(c, flat);
                    }
                }
                ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
                    for tab in &t.tabs {
                        flat.push((&tab.key, tab.child.as_ref()));
                        walk(tab.child.as_ref(), flat);
                    }
                }
                _ => {}
            }
        }
        let mut flat: Vec<(&ComponentKey, &ComponentSpec)> = Vec::new();
        walk(&spec.root, &mut flat);

        let mut seen = std::collections::HashSet::new();
        let mut owners = std::collections::HashSet::new();
        for (key, node) in &flat {
            if !seen.insert(*key) {
                return Err(ViewError::InvalidSpec {
                    detail: format!("duplicate component key {key}"),
                });
            }
            Self::check_node(node)?;
            // Command-owner dedup on canonical mounts only: a tab
            // aliases its child under the tab key (`key != node.key()`),
            // which is the same logical component, not a second owner.
            // Distinct components sharing an owner id would corrupt
            // receipt routing and detach attribution, so reject them.
            if *key == node.key()
                && let Some(owner) = spec_binding_id(node)
                && !owners.insert(owner.clone())
            {
                return Err(ViewError::InvalidSpec {
                    detail: format!("duplicate command owner id {owner}"),
                });
            }
        }
        Ok(flat)
    }

    /// Resolved visualization payload bounds (`Waveform`, `Meter`, `TimeAxis`, `Spectrogram`).
    fn check_viz(node: &ComponentSpec) -> Result<(), ViewError> {
        match node {
            ComponentSpec::Waveform(w) => {
                if w.channels == 0 || w.channel_bins.len() != w.channels {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "waveform {} channels {} != channel_bins {}",
                            w.key,
                            w.channels,
                            w.channel_bins.len()
                        ),
                    });
                }
                let total: usize = w.channel_bins.iter().map(Vec::len).sum();
                if total > MAX_WAVEFORM_BINS {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "waveform {} carries {total} bins (> {MAX_WAVEFORM_BINS})",
                            w.key
                        ),
                    });
                }
                if w.viewport.end < w.viewport.start {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("waveform {} viewport end < start", w.key),
                    });
                }
            }
            ComponentSpec::Meter(m) => {
                if m.channels == 0 || m.channel_levels.len() != m.channels {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "meter {} channels {} != channel_levels {}",
                            m.key,
                            m.channels,
                            m.channel_levels.len()
                        ),
                    });
                }
                let total: usize = m.channel_levels.iter().map(Vec::len).sum();
                if total > MAX_METER_BINS {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "meter {} carries {total} bins (> {MAX_METER_BINS})",
                            m.key
                        ),
                    });
                }
                if m.viewport.end < m.viewport.start {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("meter {} viewport end < start", m.key),
                    });
                }
            }
            ComponentSpec::TimeAxis(t) => {
                if t.ticks.len() > MAX_TIME_AXIS_TICKS {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "time_axis {} carries {} ticks (> {MAX_TIME_AXIS_TICKS})",
                            t.key,
                            t.ticks.len()
                        ),
                    });
                }
                if t.viewport.end < t.viewport.start {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("time_axis {} viewport end < start", t.key),
                    });
                }
                if t.ticks.iter().any(|tick| !tick.at.is_finite()) {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("time_axis {} has a non-finite tick", t.key),
                    });
                }
            }
            ComponentSpec::Spectrogram(s) => Self::check_spectrogram(s)?,
            _ => {}
        }
        Ok(())
    }

    fn check_spectrogram(s: &SpectrogramSpec) -> Result<(), ViewError> {
        if s.rows == 0 || s.columns.iter().any(|c| c.magnitudes.len() != s.rows) {
            return Err(ViewError::InvalidSpec {
                detail: format!(
                    "spectrogram {} rows {} must be >= 1 and match every column",
                    s.key, s.rows
                ),
            });
        }
        let cells = s.columns.len().saturating_mul(s.rows);
        if cells > MAX_SPECTROGRAM_CELLS {
            return Err(ViewError::InvalidSpec {
                detail: format!(
                    "spectrogram {} carries {cells} cells (> {MAX_SPECTROGRAM_CELLS})",
                    s.key
                ),
            });
        }
        if s.viewport.end < s.viewport.start {
            return Err(ViewError::InvalidSpec {
                detail: format!("spectrogram {} viewport end < start", s.key),
            });
        }
        let r = &s.magnitude_range;
        if !(r.start.is_finite() && r.end.is_finite() && r.start < r.end) {
            return Err(ViewError::InvalidSpec {
                detail: format!(
                    "spectrogram {} magnitude_range must be finite and start < end",
                    s.key
                ),
            });
        }
        Ok(())
    }

    /// `Input` structural checks: a non-empty `param` name, and finite,
    /// ordered `min <= max` bounds — a spec that can never accept a
    /// value (or carries NaN bounds) is invalid.
    fn check_input(i: &InputSpec) -> Result<(), ViewError> {
        if i.param.is_empty() {
            return Err(ViewError::InvalidSpec {
                detail: format!("input {} has an empty command param name", i.key),
            });
        }
        let invalid = match i.value {
            InputValueSpec::Integer { min, max } => {
                matches!((min, max), (Some(lo), Some(hi)) if lo > hi)
            }
            InputValueSpec::Number { min, max } => {
                min.is_some_and(|m| !m.is_finite())
                    || max.is_some_and(|m| !m.is_finite())
                    || matches!((min, max), (Some(lo), Some(hi)) if lo > hi)
            }
            InputValueSpec::Text => false,
        };
        if invalid {
            return Err(ViewError::InvalidSpec {
                detail: format!("input {} value bounds are invalid", i.key),
            });
        }
        Ok(())
    }

    fn push_event(&mut self, e: ViewEvent) {
        if self.events.len() >= MAX_VIEW_EVENTS {
            // Coalescible events evict first; when none remain the
            // oldest event is dropped even when non-droppable — the
            // backlog bound is hard. A dropped `Intent` means the
            // command was never delivered: retire its routing and
            // mark its pending record delivery-lost so the command
            // reads `Timeout` instead of pending forever, and any
            // late receipt routes as unrouted.
            let droppable = self.events.iter().position(|queued| match &queued.event {
                ViewEvent::Gesture { event, .. } => event.is_coalescible(),
                ViewEvent::Intent { intent, .. } => crate::behavior::is_droppable(intent),
                _ => false,
            });
            let evicted = match droppable {
                Some(pos) => self.events.remove(pos),
                None => self.events.pop_front(),
            };
            if let Some(QueuedViewEvent {
                event: ViewEvent::Intent { command_id, .. },
                ..
            }) = evicted
            {
                self.retire_undelivered_intent(&command_id);
            }
        }
        // Capture at enqueue: detach/remount can precede the next drain.
        let intent_origin =
            (matches!(e, ViewEvent::Intent { .. }) && self.spec.is_some() && !self.text_detached)
                .then_some(ViewIntentOrigin {
                    view: self.view_id,
                    attach_epoch: self.attach_epoch,
                    generation: self.generation,
                });
        self.events.push_back(QueuedViewEvent {
            event: e,
            intent_origin,
        });
    }

    /// Retires a command whose `Intent` event was dropped by the event
    /// backlog before delivery: the receipt-routing entry is removed
    /// (a late receipt now reads unrouted) and the owner binding's
    /// pending record is marked delivery-lost so an unresolved
    /// receipt-expecting command surfaces `Timeout` rather than
    /// pending forever. Settled records are untouched.
    fn retire_undelivered_intent(&mut self, command_id: &CommandId) {
        let owner = self.command_index.remove(command_id);
        self.selection_undo.remove(command_id);
        if let Some(owner) = owner {
            if let Some(draft) = self.drafts.get_mut(&ComponentKey(owner.clone()))
                && draft.is_pending(command_id)
            {
                draft.abandon();
            }
            if let Some(binding) = self.bindings.get_mut(&owner) {
                binding.expire_command(command_id);
            }
            return;
        }
        // The index entry may already be gone (retention evicted it);
        // command ids are binding-namespaced, so a scan finds the
        // unique owner when the record is still pending.
        for binding in self.bindings.values_mut() {
            if binding.expire_command(command_id) {
                break;
            }
        }
    }

    /// Reconcile outcome for one `(key, node)` pair.
    fn reconcile_action(mounted: Option<&Mounted>, node: &ComponentSpec) -> ReconcileAction {
        match mounted {
            None => ReconcileAction::Mount,
            Some(m) if m.kind != node.kind() => ReconcileAction::KindSwap,
            Some(m) if m.spec == *node => ReconcileAction::Unchanged,
            Some(m) => {
                // Same kind, changed props → updated; identity
                // preserved unless the control contract changed.
                let contract_changed = match (m.spec.control(), node.control()) {
                    (Some(a), Some(b)) => {
                        a.descriptor != b.descriptor
                            || a.detach_policy != b.detach_policy
                            || a.unsupported != b.unsupported
                            || a.control_id != b.control_id
                    }
                    (None, None) => false,
                    _ => true,
                };
                ReconcileAction::Updated { contract_changed }
            }
        }
    }

    /// Resolves the mounted key owning `control_id`; falls back to a
    /// key synthesized from the id when the control is already gone.
    /// Spec validation rejects distinct components sharing a command
    /// owner id, so every match is the same logical node — possibly
    /// mounted under a tab alias as well as its canonical key. The
    /// canonical mount (map key == spec key) is authoritative for
    /// detach/unmount attribution; aliases are only a fallback.
    fn key_for_control(&self, control_id: &str) -> ComponentKey {
        let mut alias: Option<ComponentKey> = None;
        for (key, m) in &self.mounted {
            if m.control
                .as_ref()
                .is_none_or(|c| c.control_id != control_id)
            {
                continue;
            }
            if m.spec.key() == key {
                return key.clone();
            }
            if alias.as_ref().is_none_or(|a| key < a) {
                alias = Some(key.clone());
            }
        }
        alias.unwrap_or_else(|| ComponentKey(control_id.to_string()))
    }

    /// Command-bearing kinds must name the target (and action) of the
    /// intents they emit.
    fn check_command(node: &ComponentSpec) -> Result<(), ViewError> {
        let invalid = match node {
            ComponentSpec::Button(b) => b.target.is_empty() || b.action.is_empty(),
            ComponentSpec::TextArea(i) => i.target.is_empty() || i.action.is_empty(),
            ComponentSpec::Input(i) => i.target.is_empty() || i.action.is_empty(),
            ComponentSpec::Table(t) => t.selection.as_ref().is_some_and(|s| s.target.is_empty()),
            ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
                t.selection.as_ref().is_some_and(|s| s.target.is_empty())
            }
            _ => false,
        };
        if invalid {
            return Err(ViewError::InvalidSpec {
                detail: format!(
                    "{} {} has an empty command target or action",
                    node.kind(),
                    node.key()
                ),
            });
        }
        Ok(())
    }

    fn check_tabs(t: &TabsSpec) -> Result<(), ViewError> {
        if t.tabs.is_empty() {
            return Err(ViewError::InvalidSpec {
                detail: format!("tabs {} has no tabs", t.key),
            });
        }
        if t.active >= t.tabs.len() {
            return Err(ViewError::InvalidSpec {
                detail: format!(
                    "tabs {} active {} out of range {}",
                    t.key,
                    t.active,
                    t.tabs.len()
                ),
            });
        }
        Ok(())
    }

    fn check_split(node: &ComponentSpec) -> Result<(), ViewError> {
        match node {
            ComponentSpec::DockSplit { split, splitter }
                if split.children.len() != 2 || !splitter.valid() =>
            {
                return Err(ViewError::InvalidSpec {
                    detail: format!("invalid splitter binding on {}", split.key),
                });
            }
            ComponentSpec::Split(s) | ComponentSpec::DockSplit { split: s, .. }
                if s.fraction(0).is_none() =>
            {
                return Err(ViewError::InvalidSpec {
                    detail: format!(
                        "split {} needs at least two children and a finite ratio strictly between zero and one",
                        s.key
                    ),
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// Per-node structural checks: kind payload bounds and descriptor rules.
    fn check_node(node: &ComponentSpec) -> Result<(), ViewError> {
        Self::check_viz(node)?;
        Self::check_command(node)?;
        Self::check_split(node)?;
        match node {
            ComponentSpec::Tabs(t) => Self::check_tabs(t)?,
            ComponentSpec::DockTabs { tabs, drag } => {
                Self::check_tabs(tabs)?;
                drag.validate(tabs)?;
            }
            ComponentSpec::Toggle(c) => {
                let d = &c.descriptor;
                let binary = d.min.total_cmp(&0.0).is_eq()
                    && d.max.total_cmp(&1.0).is_eq()
                    && d.step == Some(1.0)
                    && matches!(
                        d.mapping,
                        None | Some(crate::behavior::ValueMappingSpec::Linear)
                    );
                if !binary {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "toggle {} descriptor must be the fixed binary range \
                                 {{min: 0, max: 1, step: 1}} with linear mapping",
                            c.key
                        ),
                    });
                }
            }
            ComponentSpec::NativeSlot(n) => {
                if let Some([w, h]) = n.min_size
                    && (!w.is_finite() || !h.is_finite() || w < 0.0 || h < 0.0)
                {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("native_slot {} min_size invalid", n.key),
                    });
                }
            }
            ComponentSpec::Table(t) => {
                if t.rows.len() > MAX_TABLE_ROWS || t.columns.len() > MAX_TABLE_COLUMNS {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "table {} is {}x{} (> {MAX_TABLE_ROWS} rows or > {MAX_TABLE_COLUMNS} columns)",
                            t.key,
                            t.rows.len(),
                            t.columns.len()
                        ),
                    });
                }
                if t.rows.iter().any(|row| row.len() != t.columns.len()) {
                    return Err(ViewError::InvalidSpec {
                        detail: format!(
                            "table {} row cell count != columns {}",
                            t.key,
                            t.columns.len()
                        ),
                    });
                }
                let non_finite = t
                    .rows
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|v| matches!(v, CellValue::Number(n) if !n.is_finite()));
                if non_finite {
                    return Err(ViewError::InvalidSpec {
                        detail: format!("table {} has a non-finite cell", t.key),
                    });
                }
            }
            ComponentSpec::TextArea(s)
                if s.document_id.trim().is_empty() || s.text.len() > s.max_bytes =>
            {
                return Err(ViewError::InvalidSpec {
                    detail: format!("{}: invalid document identity or size", s.key),
                });
            }
            ComponentSpec::Input(i) => Self::check_input(i)?,
            _ => {}
        }
        if let Some(c) = node.control() {
            let issues = validate_descriptor(&c.descriptor);
            if !issues.is_empty() {
                let detail = issues
                    .iter()
                    .map(|i| i.detail.clone())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(ViewError::InvalidSpec {
                    detail: format!("control {} descriptor: {detail}", c.key),
                });
            }
        }
        Ok(())
    }

    fn register_control(&mut self, spec: &ControlSpec) {
        let control_id = spec
            .control_id
            .clone()
            .unwrap_or_else(|| spec.key.0.clone());
        let options = InteractionControlOptions {
            control_id: control_id.clone(),
            descriptor: Some(spec.descriptor.clone()),
            ports: self.ports.get(&control_id).cloned(),
            target: spec.target.clone(),
            origin_view: Some(format!("view-{}", self.view_id.get())),
            unsupported: spec.unsupported,
            detach_policy: Some(spec.detach_policy),
            terminated_gesture_history: None,
        };
        let events = self.dispatcher.register(options);
        for event in events {
            self.emit_gesture(&spec.key, event);
        }
        let namespace = self.binding_namespace(&control_id);
        self.bindings
            .entry(control_id.clone())
            .or_insert_with(|| CommandBinding::new(namespace));
        // A binding that survived re-registration (descriptor change)
        // still holds the last accepted projection — re-apply it to
        // the fresh control so the controlled display restores the
        // last observed truth through the new descriptor's mapper
        // instead of sitting at the default until the next push.
        let observed = self
            .bindings
            .get(&control_id)
            .and_then(|b| b.state().last_observed)
            .and_then(|p| crate::behavior::projection_value_input(&p.value));
        if let Some(input) = observed
            && let Some(control) = self.dispatcher.control_mut(&control_id)
        {
            control.apply_external(input);
        }
    }

    /// Command-id namespace for `control_id` under this host's
    /// attach epoch and the current mount epoch. `unmount` drops
    /// the bindings wholesale and dropping the host drops the whole
    /// runtime instance, so the two epoch segments keep minted ids
    /// distinct from both dead mounts and dead host instances —
    /// stale receipts then miss the `command_index` instead of
    /// resolving onto a recycled id.
    fn binding_namespace(&self, control_id: &str) -> String {
        format!(
            "view-{}:a{}:m{}:{}",
            self.view_id.get(),
            self.attach_epoch,
            self.mount_epoch,
            control_id
        )
    }

    /// Ends the control's gesture and drops it from the dispatcher. Its
    /// command routing survives: a contract change re-registers the same
    /// control, and its in-flight receipts must still settle.
    fn detach_control(&mut self, meta: &ControlMeta) {
        let events = self.dispatcher.unregister(&meta.control_id);
        for event in events {
            self.emit_gesture(&meta.spec.key, event);
        }
    }

    /// Removes a control for good: detaches it and releases its receipt
    /// routing, so late receipts for its commands miss the index.
    fn unregister_control(&mut self, meta: &ControlMeta) {
        self.detach_control(meta);
        self.command_index
            .retain(|_, owner| owner != &meta.control_id);
    }

    /// Routes one emitted interaction event through the intent
    /// pipeline: recorded as `Gesture`, translated to a bound
    /// `Intent` when it is a gesture-boundary event. The binding key
    /// is the event's own `control_id` (authoritative) — the mounted
    /// meta only supplies the fallback target.
    fn emit_gesture(&mut self, key: &ComponentKey, event: InteractionEvent) {
        let control_id = event.meta().control_id.clone();
        let fallback = self.mounted.get(key).and_then(|m| {
            m.control
                .as_ref()
                .filter(|c| c.control_id == control_id)
                .and_then(|c| c.spec.target.clone())
        });
        if let Some(intent) = intent_from_gesture(&event, fallback.as_ref()) {
            self.emit_intent(&control_id, intent);
        }
        self.push_event(ViewEvent::Gesture {
            key: key.clone(),
            event,
        });
    }

    /// Liveness class of one `command_index` entry for retention:
    /// dead entries (no live record — previews, evicted records,
    /// missing bindings) evict first, then settled, then unresolved
    /// non-receipt commands; unresolved receipt-expecting commands
    /// are protected last.
    fn command_ledger_state(
        &self,
        command_id: &CommandId,
        owner: &ControlId,
    ) -> crate::behavior::RecordLedgerState {
        use crate::behavior::RecordLedgerState as S;
        self.bindings
            .get(owner)
            .map_or(S::Dead, |b| b.record_ledger_state(command_id))
    }

    /// Bounds `command_index` at [`MAX_COMMAND_INDEX`]. The victim is
    /// the lowest-liveness-class entry, ties broken by lexicographically
    /// smallest `command_id` for determinism. When every entry awaits a
    /// receipt the bound yields — dropping one would strand a command
    /// the consumer may still answer (the same honesty as
    /// `MAX_PENDING_RECORDS`).
    fn evict_command_index(&mut self) {
        use crate::behavior::RecordLedgerState as S;
        while self.command_index.len() > MAX_COMMAND_INDEX {
            let victim = self
                .command_index
                .iter()
                .map(|(id, owner)| (self.command_ledger_state(id, owner), id.clone()))
                .min();
            match victim {
                Some((state, id)) if state < S::LiveExpect => {
                    self.command_index.remove(&id);
                }
                // All entries are live receipt-expecting: yield.
                _ => break,
            }
        }
    }

    /// Binds `intent` to `control_id`'s command binding, records the
    /// command for receipt routing, and emits the `Intent` event.
    fn emit_intent(&mut self, control_id: &str, intent: CommandIntent) -> CommandId {
        let namespace = self.binding_namespace(control_id);
        let binding = self
            .bindings
            .entry(control_id.to_string())
            .or_insert_with(|| CommandBinding::new(namespace));
        let (command_id, expect_receipt) = binding.dispatch(intent.clone(), None);
        self.command_index
            .insert(command_id.clone(), control_id.to_string());
        self.evict_command_index();
        self.push_event(ViewEvent::Intent {
            intent,
            command_id: command_id.clone(),
            expect_receipt,
        });
        command_id
    }

    fn action_intent(
        &mut self,
        key: &ComponentKey,
        target: LogicalTarget,
        action: &str,
        params: Option<serde_json::Value>,
    ) -> CommandIntent {
        self.action_sequence = self
            .action_sequence
            .checked_add(1)
            .expect("ViewHost action sequence exhausted (2^64 actions)");
        CommandIntent::Action {
            target,
            control_id: key.0.clone(),
            sequence: self.action_sequence,
            origin_view: Some(format!("view-{}", self.view_id.get())),
            action: action.to_string(),
            source: None,
            params,
        }
    }

    fn set_selected(&mut self, key: &ComponentKey, row: Option<usize>) {
        if let Some(m) = self.mounted.get_mut(key) {
            m.selected = clamp_selection(row, &m.spec);
        }
    }

    /// Command-owner key for an intent minted through the mounted
    /// surface `key`: the spec's canonical owner id, so a component
    /// alias-mounted under a tab key shares one binding — and one
    /// receipt-routing owner — with its canonical mount. Falls back to
    /// the surface key for specs that never mint commands.
    fn owner_key_for(&self, key: &ComponentKey) -> String {
        self.mounted
            .get(key)
            .and_then(|m| spec_binding_id(&m.spec))
            .unwrap_or_else(|| key.0.clone())
    }

    /// Moves the displayed selection of `key` to `index` and emits its
    /// `Action` intent. The previous selection is kept for a rejected or
    /// unsupported receipt to restore.
    fn emit_selection(
        &mut self,
        key: &ComponentKey,
        target: LogicalTarget,
        (action, params): (&str, serde_json::Value),
        index: usize,
    ) {
        let previous = self.mounted.get(key).and_then(|m| m.selected);
        let intent = self.action_intent(key, target, action, Some(params));
        self.set_selected(key, Some(index));
        let owner = self.owner_key_for(key);
        let command_id = self.emit_intent(&owner, intent);
        self.selection_undo
            .insert(command_id, (key.clone(), previous));
    }

    /// Drops a removed component's routing state: its control, or its
    /// action binding's receipt index entries, and any selection undo.
    fn release(&mut self, m: &Mounted) {
        let key = m.spec.key();
        self.selection_undo.retain(|_, (owner, _)| owner != key);
        if let Some(meta) = &m.control {
            self.unregister_control(meta);
        } else if let Some(id) = action_binding_id(&m.spec) {
            self.command_index.retain(|_, owner| owner != &id);
        }
    }

    /// Mounts a spec on an empty host. Returns the ops emitted.
    ///
    /// # Errors
    /// [`ViewError::InvalidSpec`] when the spec fails validation.
    ///
    /// # Panics
    /// On `u64` generation/mount-epoch exhaustion (2^64) — unreachable
    /// in practice; an honest failure beats silently wrapping the order.
    pub fn mount(&mut self, spec: ViewSpec) -> Result<Vec<ProjectionOp>, ViewError> {
        let flat = Self::validate_spec(&spec)?;
        if self.spec.is_some() {
            let generation = self.generation;
            return self.update(spec, generation);
        }
        self.generation = self
            .generation
            .checked_add(1)
            .expect("ViewHost generation exhausted (2^64 mounts/detaches)");
        self.mount_epoch = self
            .mount_epoch
            .checked_add(1)
            .expect("ViewHost mount epoch exhausted (2^64 mounts)");
        let mut ops = Vec::new();
        for (key, node) in &flat {
            ops.push(ProjectionOp::Mounted {
                key: (*key).clone(),
            });
            if let Some(c) = node.control() {
                self.register_control(c);
            }
            self.mounted.insert((*key).clone(), mounted_node(node));
        }
        self.text_detached = false;
        self.sync_drafts(&flat);
        self.spec = Some(spec);
        for op in &ops {
            self.push_event(ViewEvent::Op(op.clone()));
        }
        Ok(ops)
    }

    /// Reconciles a new spec against the mounted tree by key:
    /// new keys `Mounted`, changed same-key props `Updated`
    /// (identity preserved — in-flight gestures keep running when
    /// the descriptor is unchanged), missing keys `Removed`
    /// (gestures end per detach policy), and kind swaps become
    /// `Removed`+`Mounted`.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] when `generation` is stale;
    /// [`ViewError::NotMounted`] when the host has no mounted tree
    /// (`update` is not a remount entry — go through
    /// [`ViewHost::mount`]); [`ViewError::InvalidSpec`] when the new
    /// spec fails validation. On error the mounted tree is untouched.
    pub fn update(
        &mut self,
        spec: ViewSpec,
        generation: u64,
    ) -> Result<Vec<ProjectionOp>, ViewError> {
        self.check_gen(generation)?;
        // `update` reconciles a mounted tree only — an unmounted host
        // must remount through `mount`, which bumps the namespace
        // epoch. Otherwise a current-gen caller could resurrect the
        // dead mount epoch and re-mint its command ids, letting stale
        // receipts correlate onto the new bindings.
        if self.spec.is_none() {
            return Err(ViewError::NotMounted);
        }
        let flat = Self::validate_spec(&spec)?;
        self.check_text_projections(&flat)?;
        self.advance_splitter_session();
        let mut ops = Vec::new();
        let next_keys: std::collections::HashSet<ComponentKey> =
            flat.iter().map(|(k, _)| (*k).clone()).collect();

        // Removed keys first — detach semantics must not be confused
        // with an update on the surviving tree.
        // `mounted` is a HashMap: sort so the op order is independent of
        // the hash seed (same spec transition → same ops, every run).
        let mut removed: Vec<ComponentKey> = self
            .mounted
            .keys()
            .filter(|k| !next_keys.contains(*k))
            .cloned()
            .collect();
        removed.sort();
        for key in removed {
            if let Some(m) = self.mounted.remove(&key) {
                self.release(&m);
            }
            ops.push(ProjectionOp::Removed { key });
        }

        for &(key, node) in &flat {
            match Self::reconcile_action(self.mounted.get(key), node) {
                ReconcileAction::Unchanged => {}
                ReconcileAction::Updated { contract_changed } => {
                    if contract_changed {
                        // unregister+register: detach semantics.
                        if let Some(m) = self.mounted.get(key)
                            && let Some(meta) = &m.control
                        {
                            let meta = meta.clone();
                            self.detach_control(&meta);
                        }
                        if let Some(c) = node.control() {
                            self.register_control(c);
                        }
                    }
                    ops.push(ProjectionOp::Updated { key: key.clone() });
                    if let Some(m) = self.mounted.get_mut(key) {
                        let mut next = mounted_node(node);
                        if let (
                            ComponentSpec::Tabs(old) | ComponentSpec::DockTabs { tabs: old, .. },
                            ComponentSpec::Tabs(new) | ComponentSpec::DockTabs { tabs: new, .. },
                        ) = (&m.spec, node)
                        {
                            if new.selection.is_some()
                                && old.active == new.active
                                // A reorder must never reuse the old numeric index
                                // or let a delayed receipt select a different view.
                                && (!matches!(node, ComponentSpec::DockTabs { .. })
                                    || old.selection == new.selection)
                                && m.selected.is_some_and(|i| i < new.tabs.len())
                            {
                                next.selected = m.selected;
                            } else {
                                // The spec now owns the displayed tab. Still route old
                                // receipts to the binding, but never let them undo it.
                                self.selection_undo.retain(|_, (owner, _)| owner != key);
                            }
                        }
                        *m = next;
                    }
                }
                ReconcileAction::Mount | ReconcileAction::KindSwap => {
                    if let Some(m) = self.mounted.remove(key) {
                        self.release(&m);
                        ops.push(ProjectionOp::Removed { key: key.clone() });
                    }
                    ops.push(ProjectionOp::Mounted { key: key.clone() });
                    if let Some(c) = node.control() {
                        self.register_control(c);
                    }
                    self.mounted.insert(key.clone(), mounted_node(node));
                }
            }
        }
        self.sync_drafts(&flat);
        self.spec = Some(spec);
        for op in &ops {
            self.push_event(ViewEvent::Op(op.clone()));
        }
        Ok(ops)
    }

    /// Unmounts the whole tree: every key is `Unmounted`, all
    /// gestures end per their detach policy, and bindings detach.
    pub fn unmount(&mut self) -> Vec<ProjectionOp> {
        let events = self
            .dispatcher
            .detach_all(crate::behavior::CancelReason::UNMOUNT);
        let keys = self.mounted_keys();
        for event in events {
            // Attribute the event to its control's key.
            let key = self.key_for_control(&event.meta().control_id);
            self.emit_gesture(&key, event);
        }
        self.drafts.clear();
        self.mounted.clear();
        self.spec = None;
        self.dispatcher = InteractionDispatcher::new();
        // Unmount is terminal for this mount epoch: stale bindings are
        // dropped so a remount starts from a clean generation. The
        // projection floors deliberately survive — they are the
        // cross-epoch correlation guard that keeps a delayed
        // pre-remount projection from landing on the fresh bindings.
        self.bindings.clear();
        self.command_index.clear();
        self.selection_undo.clear();
        let ops: Vec<ProjectionOp> = keys
            .into_iter()
            .map(|key| ProjectionOp::Unmounted { key })
            .collect();
        for op in &ops {
            self.push_event(ViewEvent::Op(op.clone()));
        }
        ops
    }

    /// Detaches the view (dock transfer / window hide): every in-flight
    /// gesture ends per its detach policy, bindings go `stale`, and the
    /// generation bumps so late inputs are rejected. The tree stays
    /// mounted — reattach continues from the same spec.
    ///
    /// # Panics
    /// On `u64` generation/sequence-counter exhaustion (2^64) —
    /// unreachable in practice; an honest failure beats silently
    /// wrapping the order.
    pub fn detach(&mut self, reason: &str) -> u64 {
        self.text_detached = true;
        for draft in self.drafts.values_mut() {
            draft.abandon();
        }
        let events = self.dispatcher.detach_all(reason);
        for event in events {
            let key = self.key_for_control(&event.meta().control_id);
            self.emit_gesture(&key, event);
        }
        for b in self.bindings.values_mut() {
            b.detach();
        }
        // Detached bindings absorb late replies; the index is dropped
        // so stale ids never reach a re-attached epoch.
        self.command_index.clear();
        self.selection_undo.clear();
        self.generation = self
            .generation
            .checked_add(1)
            .expect("ViewHost generation exhausted (2^64 mounts/detaches)");
        self.generation
    }

    /// Re-attaches a detached view (same `ViewInstanceId`, new epoch
    /// already minted by `detach`). Bindings accept replies again.
    pub fn attach(&mut self) {
        self.text_detached = false;
        for b in self.bindings.values_mut() {
            b.attach();
        }
    }

    /// Dispatch an input to a mounted control. Returns the emitted
    /// interaction events (also recorded in the event stream along
    /// with any minted intents).
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for inputs minted under a dead
    /// epoch; [`ViewError::UnknownComponent`] for unmounted keys.
    pub fn dispatch_input(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        input: ControlInput,
    ) -> Result<Vec<InteractionEvent>, ViewError> {
        self.check_gen(generation)?;
        let Some(m) = self.mounted.get(key) else {
            return Err(ViewError::UnknownComponent { key: key.clone() });
        };
        let Some(meta) = m.control.clone() else {
            // Non-control components accept no inputs.
            return Ok(Vec::new());
        };
        let events = self.dispatcher.dispatch(&meta.control_id, input);
        for event in &events {
            self.emit_gesture(key, event.clone());
        }
        Ok(events)
    }

    /// Selects `row` of the selectable `Table` `key`. The display moves
    /// to `row` at once; the emitted `Action` intent
    /// (`action` = [`TABLE_SELECT_ACTION`], `params` = `{"row": row}`)
    /// settles through its receipt. A rejected or unsupported receipt
    /// restores the previous row.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for a dead epoch;
    /// [`ViewError::UnknownComponent`] for an unmounted key;
    /// [`ViewError::InvalidInput`] when `key` is not a selectable table
    /// or `row` is outside it. Rejected inputs emit nothing.
    pub fn select_row(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        row: usize,
    ) -> Result<(), ViewError> {
        self.check_gen(generation)?;
        let m = self
            .mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let (target, rows) = match &m.spec {
            ComponentSpec::Table(t) => match &t.selection {
                Some(selection) => (selection.target.clone(), t.rows.len()),
                None => return Err(invalid_input(key, "table is not selectable")),
            },
            _ => return Err(invalid_input(key, "component is not a table")),
        };
        if row >= rows {
            return Err(invalid_input(
                key,
                format!("row {row} is outside {rows} rows"),
            ));
        }
        self.emit_selection(
            key,
            target,
            (TABLE_SELECT_ACTION, serde_json::json!({ "row": row })),
            row,
        );
        Ok(())
    }

    /// Selects tab `index` of the `Tabs` `key`, as a tab-header press does.
    /// The display moves to `index` at once; the emitted `Action` intent
    /// (`action` = [`TAB_SELECT_ACTION`], `params` = `{"index": index}`)
    /// settles through its receipt. A rejected or unsupported receipt
    /// restores the previous tab.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for a dead epoch;
    /// [`ViewError::UnknownComponent`] for an unmounted key;
    /// [`ViewError::InvalidInput`] when `key` is not a selectable tab strip
    /// or `index` is outside it. Rejected inputs emit nothing.
    pub fn select_tab(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        index: usize,
    ) -> Result<(), ViewError> {
        self.check_gen(generation)?;
        let m = self
            .mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let (target, tabs) = match &m.spec {
            ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
                match &t.selection {
                    Some(selection) => (selection.target.clone(), t.tabs.len()),
                    None => return Err(invalid_input(key, "tabs are not selectable")),
                }
            }
            _ => return Err(invalid_input(key, "component is not tabs")),
        };
        if index >= tabs {
            return Err(invalid_input(
                key,
                format!("tab {index} is outside {tabs} tabs"),
            ));
        }
        self.emit_selection(
            key,
            target,
            (TAB_SELECT_ACTION, serde_json::json!({ "index": index })),
            index,
        );
        Ok(())
    }

    /// Presses the `Button` `key`: emits one discrete `Action` intent
    /// carrying the spec's target, action, and params. Its phase follows
    /// the command receipt.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for a dead epoch;
    /// [`ViewError::UnknownComponent`] for an unmounted key;
    /// [`ViewError::InvalidInput`] when `key` is not a button.
    pub fn invoke(&mut self, generation: u64, key: &ComponentKey) -> Result<(), ViewError> {
        self.check_gen(generation)?;
        let m = self
            .mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let ComponentSpec::Button(b) = &m.spec else {
            return Err(invalid_input(key, "component is not a button"));
        };
        let (target, action, params) = (b.target.clone(), b.action.clone(), b.params.clone());
        let intent = self.action_intent(key, target, &action, params);
        let owner = self.owner_key_for(key);
        self.emit_intent(&owner, intent);
        Ok(())
    }

    /// Mints one discrete `Action` intent carrying user-entered
    /// `params` on `target`/`action` for the mounted component `key` —
    /// the runtime counterpart of a spec-declared `Button` press
    /// (Issue #944). `params` is serialized through the
    /// [`CommandParams`] typed profile. Whether the consumer admits
    /// params for `target` is consumer-side policy — the host
    /// transports, it does not admit.
    ///
    /// The intent's `control_id` is the component key; receipts route
    /// through `key`'s command binding like any other `Action`.
    /// Returns the minted [`CommandId`] for correlation.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for a dead epoch;
    /// [`ViewError::UnknownComponent`] for an unmounted key;
    /// [`ViewError::InvalidInput`] when `params` contains a value with
    /// no wire representation (a non-finite number). Rejected inputs
    /// emit nothing.
    pub fn dispatch_action(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        target: LogicalTarget,
        action: &str,
        params: Option<CommandParams>,
    ) -> Result<CommandId, ViewError> {
        self.check_gen(generation)?;
        self.mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let params = params
            .map(|p| {
                p.to_value()
                    .ok_or_else(|| invalid_input(key, "params contain a non-finite number"))
            })
            .transpose()?;
        let intent = self.action_intent(key, target, action, params);
        let owner = self.owner_key_for(key);
        Ok(self.emit_intent(&owner, intent))
    }

    /// Submits the entered `text` of the `Input` `key` (Issue #999) —
    /// the runtime-value counterpart of a `Button` press: the spec
    /// supplies `target`/`action`/`param`, the caller supplies the
    /// value. The text is parsed and bounded per the spec's `value`
    /// contract, then carried as `params = {"<param>": <value>}` on one
    /// discrete `Action` intent through the typed [`CommandParams`]
    /// profile. Its phase follows the command receipt. Returns the
    /// minted [`CommandId`] for correlation.
    ///
    /// # Errors
    /// [`ViewError::StaleGeneration`] for a dead epoch;
    /// [`ViewError::UnknownComponent`] for an unmounted key;
    /// [`ViewError::InvalidInput`] when `key` is not an input, when
    /// `text` does not parse to the spec's value kind, or when the
    /// parsed value is outside its declared bounds. Rejected inputs
    /// emit nothing.
    pub fn submit_input(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        text: &str,
    ) -> Result<CommandId, ViewError> {
        self.check_gen(generation)?;
        let m = self
            .mounted
            .get(key)
            .ok_or_else(|| ViewError::UnknownComponent { key: key.clone() })?;
        let ComponentSpec::Input(i) = &m.spec else {
            return Err(invalid_input(key, "component is not an input"));
        };
        let (target, action, param_name, param) = (
            i.target.clone(),
            i.action.clone(),
            i.param.clone(),
            i.value.parse(key, text)?,
        );
        let mut params = CommandParams::new();
        params.insert(param_name, param);
        let params = params
            .to_value()
            .ok_or_else(|| invalid_input(key, "params contain a non-finite number"))?;
        let intent = self.action_intent(key, target, &action, Some(params));
        let owner = self.owner_key_for(key);
        Ok(self.emit_intent(&owner, intent))
    }

    /// Runtime availability override for one control (e.g. a view-level
    /// disabled state). Cancels in-flight gestures on unavailable.
    ///
    /// # Errors
    /// [`ViewError::UnknownComponent`] for unmounted/non-control keys.
    pub fn set_availability(
        &mut self,
        key: &ComponentKey,
        flags: AvailabilityFlags,
    ) -> Result<Vec<InteractionEvent>, ViewError> {
        let Some(m) = self.mounted.get(key) else {
            return Err(ViewError::UnknownComponent { key: key.clone() });
        };
        let Some(meta) = m.control.clone() else {
            return Err(ViewError::UnknownComponent { key: key.clone() });
        };
        let events = self
            .dispatcher
            .control_mut(&meta.control_id)
            .map_or_default(|c| c.set_availability(flags));
        for event in &events {
            self.emit_gesture(key, event.clone());
        }
        Ok(events)
    }

    /// Whether the component's primary user input is currently enabled.
    ///
    /// This is the host-side authority renderers and input-target oracles
    /// must use instead of re-deriving availability from individual spec
    /// fields: value controls include runtime `set_availability`
    /// overrides, command/input surfaces (`Button`/`Input`/`NativeSlot`)
    /// are enabled while mounted, and `Table`/`Tabs` are input-enabled only when their
    /// selection contract exists. Non-interactive components return
    /// `Some(false)`; an unmounted key returns `None`.
    #[must_use]
    pub fn input_enabled(&self, key: &ComponentKey) -> Option<bool> {
        let m = self.mounted.get(key)?;
        Some(match &m.spec {
            ComponentSpec::Button(_)
            | ComponentSpec::Input(_)
            | ComponentSpec::NativeSlot(_)
            | ComponentSpec::DockSplit { .. } => true,
            ComponentSpec::TextArea(t) => {
                !self.text_detached && self.drafts.get(&t.key).is_some_and(TextDraft::editable)
            }
            ComponentSpec::Table(t) => t.selection.is_some(),
            ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
                t.selection.is_some()
            }
            ComponentSpec::Fader(_)
            | ComponentSpec::Seek(_)
            | ComponentSpec::Knob(_)
            | ComponentSpec::Toggle(_) => m
                .control
                .as_ref()
                .and_then(|meta| self.dispatcher.control(&meta.control_id))
                .is_some_and(crate::behavior::InteractionControl::is_available),
            _ => false,
        })
    }

    /// The gesture currently owned by this mounted control, if any.
    /// Drivers use this after reconciliation instead of duplicating the
    /// host's control re-registration predicate.
    #[must_use]
    pub fn active_gesture_id(&self, key: &ComponentKey) -> Option<&crate::behavior::GestureId> {
        let meta = self.mounted.get(key)?.control.as_ref()?;
        self.dispatcher
            .control(&meta.control_id)?
            .active_gesture_id()
    }

    /// Current display snapshot for a mounted component.
    #[must_use]
    pub fn observe(&self, key: &ComponentKey) -> Option<ComponentSnapshot> {
        let m = self.mounted.get(key)?;
        let control = m
            .control
            .as_ref()
            .and_then(|c| self.dispatcher.control(&c.control_id));
        let binding = m.binding_id().and_then(|id| self.bindings.get(&id));
        Some(ComponentSnapshot {
            display: control.map(crate::behavior::InteractionControl::value),
            committed: control.map(crate::behavior::InteractionControl::committed_value),
            phase: binding.map_or(CommandPhase::Idle, CommandBinding::phase),
            observed: binding.and_then(|b| b.state().last_observed),
            selected: m.selected,
            mounted: true,
        })
    }

    /// The per-control command binding, when one exists.
    #[must_use]
    pub fn binding(&self, control_id: &str) -> Option<&CommandBinding> {
        self.bindings.get(control_id)
    }

    /// Mutable access to a per-control binding (receipts/projections).
    pub fn binding_mut(&mut self, control_id: &str) -> Option<&mut CommandBinding> {
        self.bindings.get_mut(control_id)
    }

    /// Routes a consumer receipt to the binding that minted the
    /// command. The IPC envelope correlates by `command_id` alone, so
    /// the dispatch-time index resolves the owning control. Returns
    /// `false` when no index entry or binding exists for the id
    /// (unknown, or stale after detach/unregister). A receipt that
    /// *routes* but fails the binding's generation/dedup guards is
    /// absorbed inside `on_receipt` and still returns `true`.
    pub fn apply_receipt(&mut self, receipt: &CommandReceipt) -> bool {
        let Some(owner) = self.command_index.get(&receipt.command_id).cloned() else {
            return false;
        };
        let Some(binding) = self.bindings.get_mut(&owner) else {
            return false;
        };
        binding.on_receipt(receipt);
        if let Some(draft) = self.drafts.get_mut(&ComponentKey(owner)) {
            draft.receipt(receipt);
        }
        if matches!(
            receipt.status,
            ReceiptStatus::Rejected | ReceiptStatus::Unsupported
        ) {
            self.command_index.remove(&receipt.command_id);
        }
        self.settle_selection(receipt);
        true
    }

    /// Settles an optimistic row or tab selection on its command's receipt:
    /// a terminal failure restores the previous selection, and any terminal
    /// status releases the undo record. `accepted`/`queued` keep it.
    fn settle_selection(&mut self, receipt: &CommandReceipt) {
        if matches!(
            receipt.status,
            ReceiptStatus::Accepted | ReceiptStatus::Queued
        ) {
            return;
        }
        let Some((key, previous)) = self.selection_undo.remove(&receipt.command_id) else {
            return;
        };
        if matches!(
            receipt.status,
            ReceiptStatus::Rejected | ReceiptStatus::Unsupported
        ) {
            self.set_selected(&key, previous);
        }
    }

    /// Routes an authoritative state projection to `control_id`'s
    /// binding. The wire payload is opaque JSON — adapters decode the
    /// consumer's projection envelope into this call. Returns `false`
    /// when no binding exists for `control_id` (unmounted or
    /// never-registered), when the binding is detached, or when the
    /// projection is stale — dropped honestly, never fabricated into
    /// state.
    ///
    /// **Correlation contract.** Two guards order projections per
    /// `control_id`:
    ///
    /// - `projection_floors` — the host-level high-water mark of
    ///   accepted revisions, kept for the whole attach epoch
    ///   (survives `unmount`/`detach`/`update`). A projection that
    ///   does not advance past the floor under the shared
    ///   `revision_advances` ordering is dropped before reaching the
    ///   binding, so a delayed pre-remount projection cannot land
    ///   once on a fresh binding.
    /// - `CommandBinding::on_projection` — the in-binding
    ///   `last_observed` guard, which additionally enforces ordering
    ///   within one binding lifetime and the `attached` gate.
    ///
    /// `Revision` must therefore be a monotonic ordering token per
    /// `control_id` for the host's attach-epoch lifetime; remounting
    /// does not reset it. A consumer that resets a revision domain
    /// must do so across an attach-epoch boundary (a new `ViewHost`)
    /// — the same boundary that already namespaces command ids.
    /// Ordering *across* hosts, and revision monotonicity itself,
    /// remain the delivery path's obligation (the envelope carries
    /// no epoch segment yet — deferred wire-protocol decision).
    ///
    /// An accepted projection also drives the controlled display:
    /// [`crate::behavior::projection_value_input`] decodes the
    /// payload into an absolute [`crate::behavior::ValueInput`] and
    /// [`crate::behavior::InteractionControl::apply_external`] writes
    /// it through the control's mapper — staged while a gesture is
    /// active (preview wins), committed immediately while idle, and
    /// silent (no events, no intents) in both cases. The three display
    /// states stay distinct: `display`/`committed` are the controlled
    /// display, receipts are `applied` progress, and `observed` is
    /// the authoritative [`StateProjection`] itself.
    pub fn apply_projection(
        &mut self,
        control_id: &str,
        projection: &StateProjection<serde_json::Value>,
    ) -> bool {
        if self
            .projection_floors
            .get(control_id)
            .is_some_and(|floor| !crate::behavior::revision_advances(floor, &projection.revision))
        {
            return false;
        }
        let accepted = self
            .bindings
            .get_mut(control_id)
            .is_some_and(|b| b.on_projection(projection));
        if accepted {
            self.projection_floors
                .insert(control_id.to_string(), projection.revision.clone());
            if let Some(input) = crate::behavior::projection_value_input(&projection.value)
                && let Some(control) = self.dispatcher.control_mut(control_id)
            {
                control.apply_external(input);
            }
        }
        accepted
    }

    /// Routes one wire [`Event`] into this host — the single decode
    /// path shared by every driver adapter (Issue #464).
    ///
    /// `Result` replies decode through [`CommandReceipt::from_result`]
    /// into [`Self::apply_receipt`]; `Notify` payloads decode as
    /// `{control_id, revision, value, provenance?}` into
    /// [`Self::apply_projection`]. `Job`/`Lifecycle`/`Error` events
    /// have no view route and return `false`. The return value
    /// reports whether the event reached a live binding — unrouted
    /// events are dropped honestly, never fabricated into state.
    pub fn deliver_event(&mut self, event: &Event) -> bool {
        match event {
            Event::Result { .. } => CommandReceipt::from_result(event)
                .is_some_and(|receipt| self.apply_receipt(&receipt)),
            Event::Notify { data, .. } => {
                let Some(control_id) = data.get("control_id").and_then(serde_json::Value::as_str)
                else {
                    return false;
                };
                let Some(revision) = data
                    .get("revision")
                    .and_then(|v| serde_json::from_value::<Revision>(v.clone()).ok())
                else {
                    return false;
                };
                let provenance = data
                    .get("provenance")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                self.apply_projection(
                    control_id,
                    &StateProjection {
                        revision,
                        value: data
                            .get("value")
                            .cloned()
                            .unwrap_or(serde_json::Value::Null),
                        provenance,
                    },
                )
            }
            _ => false,
        }
    }

    /// Drains the recorded event stream without the optional intent origin.
    pub fn drain_events(&mut self) -> Vec<ViewEvent> {
        self.events.drain(..).map(|queued| queued.event).collect()
    }

    /// Discard queued origin claims before this host is bound to a new
    /// adapter window. Preserves legacy event payloads and ordering;
    /// intents generated before binding are not evidence of that window.
    pub fn retire_queued_intent_origins(&mut self) {
        for queued in &mut self.events {
            queued.intent_origin = None;
        }
    }

    /// Drain the same bounded stream, retaining the identity captured at
    /// intent enqueue time. An event is consumed through only one drain.
    pub fn drain_events_with_origin(&mut self) -> Vec<QueuedViewEvent> {
        self.events.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::behavior::{InputSource, ValueInput};

    fn view_id() -> ViewInstanceId {
        ViewInstanceId::new(7).expect("nonzero")
    }

    fn fader(key: &str) -> ComponentSpec {
        ComponentSpec::Fader(ControlSpec {
            key: ComponentKey::from(key),
            control_id: None,
            target: Some(format!("mixer.{key}")),
            descriptor: ValueDescriptor {
                default_value: Some(50.0),
                ..ValueDescriptor::ranged(0.0, 100.0)
            },
            orientation: Orientation::Vertical,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Slider),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    fn panel(children: Vec<ComponentSpec>) -> ViewSpec {
        ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey::from("root"),
                title: Some("root".to_string()),
                children,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec {
                    role: Some(A11yRole::Group),
                    ..Default::default()
                },
            }),
        }
    }

    #[test]
    fn mount_update_unmount_ops() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let ops = host
            .mount(panel(vec![fader("a"), fader("b")]))
            .expect("mount");
        let kinds: Vec<&'static str> = ops
            .iter()
            .map(|op| match op {
                ProjectionOp::Mounted { .. } => "mounted",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, vec!["mounted", "mounted", "mounted"]);
        // Same-key prop change → Updated, identity preserved.
        let mut spec = panel(vec![fader("a"), fader("b")]);
        if let ComponentSpec::Panel(p) = &mut spec.root {
            p.title = Some("renamed".to_string());
        }
        let ops = host.update(spec, host.generation()).expect("update");
        assert!(matches!(ops[0], ProjectionOp::Updated { .. }));
        // Removed key.
        let ops = host
            .update(panel(vec![fader("a")]), host.generation())
            .expect("update");
        assert!(
            ops.iter()
                .any(|op| matches!(op, ProjectionOp::Removed { key } if key.0 == "b"))
        );
        let ops = host.unmount();
        assert!(
            ops.iter()
                .all(|op| matches!(op, ProjectionOp::Unmounted { .. }))
        );
        assert_eq!(host.mounted_keys(), [] as [ComponentKey; 0]);
    }

    #[test]
    fn stale_generation_rejected() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let stale = host.generation() + 99;
        let err = host
            .dispatch_input(
                stale,
                &ComponentKey::from("a"),
                ControlInput::Begin {
                    gesture_id: "g".to_string(),
                    source: InputSource::from(InputSource::POINTER),
                    origin_view: None,
                    target: None,
                    at: None,
                    modifiers: None,
                    seq: None,
                },
            )
            .unwrap_err();
        assert!(matches!(err, ViewError::StaleGeneration { .. }));
    }

    #[test]
    fn gesture_intent_flow() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let generation = host.generation();
        host.dispatch_input(
            generation,
            &ComponentKey::from("a"),
            ControlInput::Begin {
                gesture_id: "g1".to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            generation,
            &ComponentKey::from("a"),
            ControlInput::Preview {
                gesture_id: "g1".to_string(),
                value: ValueInput::Normalized(0.7),
                modifiers: None,
                seq: None,
            },
        )
        .expect("preview");
        let events = host
            .dispatch_input(
                generation,
                &ComponentKey::from("a"),
                ControlInput::Commit {
                    gesture_id: "g1".to_string(),
                    value: None,
                    modifiers: None,
                    seq: None,
                },
            )
            .expect("commit");
        assert!(matches!(events[0], InteractionEvent::Commit { .. }));
        let stream = host.drain_events();
        let intents: Vec<&CommandIntent> = stream
            .iter()
            .filter_map(|e| match e {
                ViewEvent::Intent { intent, .. } => Some(intent),
                _ => None,
            })
            .collect();
        assert_eq!(intents.len(), 3); // begin + preview + commit
        assert!(matches!(intents[2], CommandIntent::Commit { .. }));
    }

    #[test]
    fn remove_cancels_gesture() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("mount");
        let generation = host.generation();
        host.dispatch_input(
            generation,
            &ComponentKey::from("a"),
            ControlInput::Begin {
                gesture_id: "g1".to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.update(panel(vec![fader("b")]), generation)
            .expect("update");
        let stream = host.drain_events();
        // The removed control's gesture must be safely cancelled.
        assert!(stream.iter().any(|e| matches!(
            e,
            ViewEvent::Gesture {
                event: InteractionEvent::Cancel { .. },
                ..
            }
        )));
    }

    fn commit_intent_id(host: &mut ViewHost, key: &str, gesture: &str) -> CommandId {
        host.dispatch_input(
            host.generation(),
            &ComponentKey::from(key),
            ControlInput::Begin {
                gesture_id: gesture.to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            host.generation(),
            &ComponentKey::from(key),
            ControlInput::Commit {
                gesture_id: gesture.to_string(),
                value: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("commit");
        host.drain_events()
            .into_iter()
            .filter_map(|e| match e {
                ViewEvent::Intent {
                    intent: CommandIntent::Commit { .. },
                    command_id,
                    ..
                } => Some(command_id),
                _ => None,
            })
            .next_back()
            .expect("commit intent minted")
    }

    fn receipt(command_id: CommandId, status: ReceiptStatus) -> CommandReceipt {
        CommandReceipt {
            command_id,
            status,
            revision: Some(Revision::Num(1)),
            detail: None,
        }
    }

    #[test]
    fn remount_absorbs_stale_receipts() {
        // Same stable key + ViewInstance across unmount/remount: the
        // new mount epoch must mint distinct command ids so a
        // pre-unmount receipt can never advance the new epoch's head.
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let old_commit = commit_intent_id(&mut host, "a", "g1");
        host.unmount();
        host.mount(panel(vec![fader("a")])).expect("remount");
        let new_commit = commit_intent_id(&mut host, "a", "g2");

        assert_ne!(old_commit, new_commit);
        // The pre-unmount receipt is stale: index miss → absorbed,
        // the new head stays pending rather than being faked applied.
        assert!(!host.apply_receipt(&receipt(old_commit.clone(), ReceiptStatus::Applied)));
        assert_eq!(
            host.binding("a").expect("binding").phase(),
            CommandPhase::Pending
        );
        assert_eq!(
            host.binding("a").expect("binding").state().last_receipt,
            None
        );

        // The receipt minted under the new epoch still settles normally.
        assert!(host.apply_receipt(&receipt(new_commit, ReceiptStatus::Applied)));
        assert_eq!(
            host.binding("a").expect("binding").phase(),
            CommandPhase::Applied
        );
    }

    #[test]
    fn update_reregister_keeps_binding_epoch() {
        // Removed + re-added through `update` is NOT a remount: the
        // binding survives, its counter keeps minting unique ids in
        // the same epoch, and receipts for the re-added control's
        // fresh commands still settle. The epoch boundary is
        // `unmount`, not per-registration.
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("mount");
        let first_commit = commit_intent_id(&mut host, "a", "g1");
        let generation = host.generation();
        host.update(panel(vec![fader("b")]), generation)
            .expect("remove a");
        host.update(panel(vec![fader("a"), fader("b")]), generation)
            .expect("re-add a");
        let second_commit = commit_intent_id(&mut host, "a", "g2");

        assert_ne!(first_commit, second_commit);
        // Same epoch → namespace segment stays `m1`; the counter
        // continues (begin `:3`, commit `:4`) rather than restarting.
        assert!(second_commit.ends_with(":4"), "got {second_commit}");
        // Pre-removal receipt was index-cleared at unregister → stale.
        assert!(!host.apply_receipt(&receipt(first_commit, ReceiptStatus::Applied)));
        // The re-registered control's own receipt settles normally.
        assert!(host.apply_receipt(&receipt(second_commit, ReceiptStatus::Applied)));
        assert_eq!(
            host.binding("a").expect("binding").phase(),
            CommandPhase::Applied
        );
    }

    fn seek(key: &str, max: f64) -> ComponentSpec {
        ComponentSpec::Seek(ControlSpec {
            key: ComponentKey::from(key),
            control_id: None,
            target: Some(format!("transport.{key}")),
            descriptor: ValueDescriptor::ranged(0.0, max),
            orientation: Orientation::Horizontal,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Slider),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    #[test]
    fn descriptor_update_widens_seek_range_without_remount() {
        // Project length change: the same Seek key is re-spec'd with a
        // wider descriptor through `update`. The projection that lands
        // after the update may exceed the old maximum — proof that the
        // dispatcher now maps through the new range.
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![seek("transport_seek", 240.0)]))
            .expect("mount");
        let generation = host.generation();
        host.update(panel(vec![seek("transport_seek", 600.0)]), generation)
            .expect("range update");
        assert_eq!(host.generation(), generation, "update keeps the epoch");
        host.apply_projection("transport_seek", &projection(serde_json::json!(300.0), 1));
        assert!((display_plain(&host, "transport_seek") - 300.0).abs() < 1e-9);
    }

    #[test]
    fn descriptor_update_keeps_in_flight_receipt_routing() {
        // The control is re-registered with a new range while its commit
        // is still pending. The re-registration is a contract change, not
        // a removal: the receipt for that commit must still settle.
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![seek("transport_seek", 240.0)]))
            .expect("mount");
        let commit = commit_intent_id(&mut host, "transport_seek", "g1");
        let generation = host.generation();
        host.update(panel(vec![seek("transport_seek", 600.0)]), generation)
            .expect("range update");
        assert!(host.apply_receipt(&receipt(commit, ReceiptStatus::Applied)));
        assert_eq!(
            host.binding("transport_seek").expect("binding").phase(),
            CommandPhase::Applied
        );
    }

    #[test]
    fn fresh_host_same_logical_id_absorbs_stale_receipts() {
        // Drop → recreate a ViewHost for the same logical
        // ViewInstanceId (layout restore / move): the runtime
        // instances are distinct epochs, so a receipt minted against
        // the dead host can never resolve inside the new one.
        let mut epochs = AttachEpochAllocator::new();
        let mut first = ViewHost::new(view_id(), epochs.mint());
        first.mount(panel(vec![fader("a")])).expect("mount");
        let dead_commit = commit_intent_id(&mut first, "a", "g1");
        drop(first);

        let mut second = ViewHost::new(view_id(), epochs.mint());
        second.mount(panel(vec![fader("a")])).expect("mount");
        let live_commit = commit_intent_id(&mut second, "a", "g2");

        assert_ne!(dead_commit, live_commit);
        assert!(!second.apply_receipt(&receipt(dead_commit, ReceiptStatus::Applied)));
        assert_eq!(
            second.binding("a").expect("binding").phase(),
            CommandPhase::Pending
        );
        assert!(second.apply_receipt(&receipt(live_commit, ReceiptStatus::Applied)));
        assert_eq!(
            second.binding("a").expect("binding").phase(),
            CommandPhase::Applied
        );
    }

    #[test]
    fn attach_epoch_allocator_mints_monotonic_epochs() {
        let mut epochs = AttachEpochAllocator::new();
        let a = epochs.mint();
        let b = epochs.mint();
        let c = epochs.mint();
        assert_eq!((a.get(), b.get(), c.get()), (1, 2, 3));
    }

    #[test]
    fn update_on_unmounted_host_cannot_remount_dead_epoch() {
        // `update` is not a remount entry — an unmounted host has no
        // tree to reconcile, so the caller must go through `mount`
        // (the epoch boundary). Without the guard a current-gen
        // `update` silently remounted under the dead mount epoch,
        // re-minting the same command ids so stale receipts
        // correlated onto live bindings again.
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let dead_commit = commit_intent_id(&mut host, "a", "g1");
        host.unmount();

        // A caller holding the *current* generation still cannot
        // resurrect the dead namespace through `update`.
        let err = host
            .update(panel(vec![fader("a")]), host.generation())
            .expect_err("update on an unmounted host must fail");
        assert!(matches!(err, ViewError::NotMounted));

        // A virgin host cannot `update`-mount under epoch 0 either —
        // the first mount must go through `mount` so the namespace
        // epoch is established explicitly.
        let mut virgin = ViewHost::new(view_id(), AttachEpoch::new(2));
        let err = virgin
            .update(panel(vec![fader("a")]), virgin.generation())
            .expect_err("update on a never-mounted host must fail");
        assert!(matches!(err, ViewError::NotMounted));

        // The only remount path is `mount`: bumped epoch, fresh
        // namespace — the dead mount's receipt still cannot resolve.
        host.mount(panel(vec![fader("a")])).expect("remount");
        let live_commit = commit_intent_id(&mut host, "a", "g2");
        assert_ne!(dead_commit, live_commit);
        assert!(!host.apply_receipt(&receipt(dead_commit, ReceiptStatus::Applied)));
        assert!(host.apply_receipt(&receipt(live_commit, ReceiptStatus::Applied)));
    }

    fn projection(value: serde_json::Value, revision: u64) -> StateProjection<serde_json::Value> {
        StateProjection {
            revision: Revision::Num(revision),
            value,
            provenance: None,
        }
    }

    fn display_plain(host: &ViewHost, key: &str) -> f64 {
        host.observe(&ComponentKey::from(key))
            .and_then(|s| s.display)
            .expect("display")
            .plain
    }

    #[test]
    fn projection_updates_controlled_display_when_idle() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let key = ComponentKey::from("a");
        assert_eq!(display_plain(&host, "a"), 50.0);
        // Idle external nonzero update: observed lands AND the
        // controlled display follows — the renderer's
        // `snap.display.normalized` now paints the truth.
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 80.0}), 1)));
        let snap = host.observe(&key).expect("snapshot");
        assert!((snap.display.expect("display").plain - 80.0).abs() < 1e-9);
        assert!((snap.committed.expect("committed").plain - 80.0).abs() < 1e-9);
        assert!(snap.observed.is_some());
        assert_eq!(snap.phase, CommandPhase::Observed);
        // The write is silent — no gesture events, no intents (the
        // controlled-write loop stays closed).
        assert!(
            !host
                .drain_events()
                .iter()
                .any(|e| matches!(e, ViewEvent::Intent { .. } | ViewEvent::Gesture { .. }))
        );
    }

    #[test]
    fn projection_defers_to_gesture_preview() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let generation = host.generation();
        let key = ComponentKey::from("a");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Begin {
                gesture_id: "g1".to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Preview {
                gesture_id: "g1".to_string(),
                value: ValueInput::Normalized(0.7),
                modifiers: None,
                seq: None,
            },
        )
        .expect("preview");
        // An authoritative write mid-gesture is accepted into
        // `observed` but the preview keeps winning the display.
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 30.0}), 1)));
        assert!((display_plain(&host, "a") - 70.0).abs() < 1e-9);
        let snap = host.observe(&key).expect("snapshot");
        assert!(snap.observed.is_some());
        // Commit: the staged truth lands as the committed display —
        // the last observed state wins once the gesture ends.
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Commit {
                gesture_id: "g1".to_string(),
                value: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("commit");
        assert!((display_plain(&host, "a") - 30.0).abs() < 1e-9);
    }

    #[test]
    fn projection_lands_after_gesture_cancel() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let generation = host.generation();
        let key = ComponentKey::from("a");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Begin {
                gesture_id: "g1".to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Cancel {
                gesture_id: "g1".to_string(),
                reason: None,
                seq: None,
            },
        )
        .expect("cancel");
        // Cancel restores the committed value; with the gesture over,
        // the next projection applies immediately while idle.
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 30.0}), 1)));
        assert!((display_plain(&host, "a") - 30.0).abs() < 1e-9);
    }

    #[test]
    fn projection_staged_during_cancelled_gesture_lands() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let generation = host.generation();
        let key = ComponentKey::from("a");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Begin {
                gesture_id: "g1".to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Preview {
                gesture_id: "g1".to_string(),
                value: ValueInput::Normalized(0.7),
                modifiers: None,
                seq: None,
            },
        )
        .expect("preview");
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 30.0}), 1)));
        assert!((display_plain(&host, "a") - 70.0).abs() < 1e-9);
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Cancel {
                gesture_id: "g1".to_string(),
                reason: None,
                seq: None,
            },
        )
        .expect("cancel");
        // The staged truth lands on cancel — the display shows the
        // last observed value, not the aborted preview nor the stale
        // pre-gesture committed.
        assert!((display_plain(&host, "a") - 30.0).abs() < 1e-9);
    }

    #[test]
    fn stale_projection_leaves_display_untouched() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 80.0}), 2)));
        assert!((display_plain(&host, "a") - 80.0).abs() < 1e-9);
        // Older and equal revisions are dropped before touching the
        // display — a delayed answer never overwrites a newer truth.
        assert!(!host.apply_projection("a", &projection(serde_json::json!({"plain": 10.0}), 1)));
        assert!(!host.apply_projection("a", &projection(serde_json::json!({"plain": 90.0}), 2)));
        assert!((display_plain(&host, "a") - 80.0).abs() < 1e-9);
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 90.0}), 3)));
        assert!((display_plain(&host, "a") - 90.0).abs() < 1e-9);
    }

    #[test]
    fn undecodable_projection_records_observed_only() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let key = ComponentKey::from("a");
        // A non-control-value payload is still authoritative truth:
        // the binding records `observed`, but the display is not
        // guessed at — no unconditional `f64` interpretation.
        assert!(host.apply_projection("a", &projection(serde_json::json!("loudness"), 1)));
        let snap = host.observe(&key).expect("snapshot");
        assert!(snap.observed.is_some());
        assert_eq!(snap.phase, CommandPhase::Observed);
        assert!((display_plain(&host, "a") - 50.0).abs() < 1e-9);
    }

    #[test]
    fn detached_binding_absorbs_projection_until_reattach() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 80.0}), 1)));
        host.detach("dock-transfer");
        // Detached: the projection is absorbed — no observed write,
        // no display write.
        assert!(!host.apply_projection("a", &projection(serde_json::json!({"plain": 90.0}), 2)));
        assert!((display_plain(&host, "a") - 80.0).abs() < 1e-9);
        host.attach();
        // Reattach: the next advancing projection lands normally.
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 95.0}), 3)));
        assert!((display_plain(&host, "a") - 95.0).abs() < 1e-9);
    }

    #[test]
    fn reregister_restores_last_observed_display() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({"plain": 80.0}), 1)));
        assert!((display_plain(&host, "a") - 80.0).abs() < 1e-9);
        let generation = host.generation();
        // Remove + re-add through `update`: the binding survives with
        // its last observed projection, and the fresh control
        // restores the display through the (unchanged) mapper.
        host.update(panel(vec![fader("b")]), generation)
            .expect("remove a");
        host.update(panel(vec![fader("a"), fader("b")]), generation)
            .expect("re-add a");
        assert!((display_plain(&host, "a") - 80.0).abs() < 1e-9);
    }

    fn toggle(key: &str) -> ComponentSpec {
        ComponentSpec::Toggle(ControlSpec {
            key: ComponentKey::from(key),
            control_id: None,
            target: Some(format!("mix.{key}.on")),
            descriptor: ValueDescriptor {
                default_value: Some(0.0),
                step: Some(1.0),
                ..ValueDescriptor::ranged(0.0, 1.0)
            },
            orientation: Orientation::Horizontal,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Switch),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    fn meter(key: &str) -> ComponentSpec {
        ComponentSpec::Meter(MeterSpec {
            key: ComponentKey::from(key),
            channels: 1,
            channel_levels: vec![vec![MeterBin {
                start: 0,
                end: 480,
                peak: 0.8,
                rms: 0.5,
                count: 480,
            }]],
            viewport: 0..480,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Img),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    fn time_axis(key: &str) -> ComponentSpec {
        ComponentSpec::TimeAxis(TimeAxisSpec {
            key: ComponentKey::from(key),
            viewport: 0..480,
            ticks: vec![
                AxisTick {
                    at: 0.0,
                    label: "0:00".into(),
                    major: true,
                },
                AxisTick {
                    at: 240.0,
                    label: "1 bar".into(),
                    major: false,
                },
                AxisTick {
                    at: 479.5,
                    label: "end".into(),
                    major: true,
                },
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Img),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    #[test]
    fn new_kinds_mount() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let knob = ComponentSpec::Knob(ControlSpec {
            key: ComponentKey::from("cutoff"),
            control_id: None,
            target: Some("filter.cutoff".into()),
            descriptor: ValueDescriptor {
                default_value: Some(0.5),
                ..ValueDescriptor::ranged(0.0, 1.0)
            },
            orientation: Orientation::Vertical,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Slider),
                label: Some("cutoff".into()),
                ..Default::default()
            },
        });
        host.mount(panel(vec![
            knob,
            toggle("gate"),
            meter("lvl"),
            time_axis("ruler"),
        ]))
        .expect("mount");
        let keys = host.mounted_keys();
        assert_eq!(keys.len(), 5);
        // Every mounted key observes a snapshot — controls carry a
        // display, viz kinds carry none but stay observable.
        for key in &keys {
            assert!(host.observe(key).is_some(), "{key} observable");
        }
        // The spec tree round-trips the new kinds with stable keys.
        let root = host.spec().expect("spec").root.clone();
        if let ComponentSpec::Panel(p) = root {
            let kinds: Vec<&'static str> = p.children.iter().map(ComponentSpec::kind).collect();
            assert_eq!(kinds, vec!["knob", "toggle", "meter", "time_axis"]);
        } else {
            panic!("root must be panel");
        }
    }

    #[test]
    fn toggle_requires_binary_descriptor() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let bad = ComponentSpec::Toggle(ControlSpec {
            key: ComponentKey::from("bad"),
            control_id: None,
            target: None,
            descriptor: ValueDescriptor::ranged(0.0, 10.0),
            orientation: Orientation::Horizontal,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        let err = host
            .mount(panel(vec![bad]))
            .expect_err("reject non-binary toggle");
        assert!(matches!(err, ViewError::InvalidSpec { .. }));
    }

    #[test]
    fn meter_and_time_axis_reject_unbounded_payloads() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let too_many_ticks = ComponentSpec::TimeAxis(TimeAxisSpec {
            key: ComponentKey::from("ruler"),
            viewport: 0..1,
            ticks: (0..=MAX_TIME_AXIS_TICKS)
                .map(|_| AxisTick {
                    at: 0.0,
                    label: String::new(),
                    major: false,
                })
                .collect(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        assert!(matches!(
            host.mount(panel(vec![too_many_ticks])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let nan_tick = ComponentSpec::TimeAxis(TimeAxisSpec {
            key: ComponentKey::from("ruler"),
            viewport: 0..1,
            ticks: vec![AxisTick {
                at: f64::NAN,
                label: "x".into(),
                major: true,
            }],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        assert!(matches!(
            host.mount(panel(vec![nan_tick])),
            Err(ViewError::InvalidSpec { .. })
        ));
        // Meter channel mismatch.
        let mut m = meter("lvl");
        if let ComponentSpec::Meter(spec) = &mut m {
            spec.channel_levels.push(vec![]);
        }
        assert!(matches!(
            host.mount(panel(vec![m])),
            Err(ViewError::InvalidSpec { .. })
        ));
    }

    fn label(key: &str, text: &str) -> ComponentSpec {
        ComponentSpec::Label(LabelSpec {
            key: ComponentKey::from(key),
            text: text.into(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    fn table(key: &str, rows: Vec<Vec<Option<CellValue>>>) -> ComponentSpec {
        ComponentSpec::Table(TableSpec {
            key: ComponentKey::from(key),
            columns: vec!["stage".into(), "state".into(), "ms".into()],
            rows,
            selection: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                label: Some(key.into()),
                ..A11ySpec::default()
            },
        })
    }

    fn spectrogram(key: &str, rows: usize, columns: Vec<SpectrogramColumn>) -> ComponentSpec {
        ComponentSpec::Spectrogram(SpectrogramSpec {
            key: ComponentKey::from(key),
            viewport: 0..200,
            rows,
            magnitude_range: 0.0..1.0,
            columns,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec {
                role: Some(A11yRole::Img),
                label: Some(key.to_string()),
                ..Default::default()
            },
        })
    }

    fn cell_texts(row: &A11yNode) -> Vec<Option<String>> {
        row.children
            .iter()
            .map(|c| c.value.as_ref().map(ToString::to_string))
            .collect()
    }

    #[test]
    fn table_keeps_row_and_column_order_and_missing_cells() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let rows = vec![
            vec![
                Some(CellValue::Text("decode".into())),
                None,
                Some(CellValue::Number(12.5)),
            ],
            vec![
                None,
                Some(CellValue::Text("running".into())),
                Some(CellValue::Number(3.0)),
            ],
        ];
        host.mount(panel(vec![table("events", rows)]))
            .expect("mount");
        let node = host
            .a11y_node(&ComponentKey::from("events"))
            .expect("table a11y");
        assert_eq!(node.role, A11yRole::Table);
        assert_eq!(node.name.as_deref(), Some("events"));
        let [header, first, second] = node.children.as_slice() else {
            panic!("header row plus two data rows");
        };
        assert!(
            header
                .children
                .iter()
                .all(|c| c.role == A11yRole::ColumnHeader)
        );
        assert_eq!(
            cell_texts(header),
            vec![
                Some("stage".into()),
                Some("state".into()),
                Some("ms".into())
            ]
        );
        assert_eq!(
            cell_texts(first),
            vec![Some("decode".into()), None, Some("12.5".into())]
        );
        assert_eq!(
            cell_texts(second),
            vec![None, Some("running".into()), Some("3".into())]
        );
        assert!(first.children.iter().all(|c| c.role == A11yRole::Cell));
    }

    #[test]
    fn table_rejects_bad_arity_non_finite_and_oversized_payloads() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let short_row = table("t", vec![vec![None, None]]);
        assert!(matches!(
            host.mount(panel(vec![short_row])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let nan_cell = table(
            "t",
            vec![vec![None, None, Some(CellValue::Number(f64::NAN))]],
        );
        assert!(matches!(
            host.mount(panel(vec![nan_cell])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let too_many_rows = table(
            "t",
            (0..=MAX_TABLE_ROWS)
                .map(|_| vec![None, None, None])
                .collect(),
        );
        assert!(matches!(
            host.mount(panel(vec![too_many_rows])),
            Err(ViewError::InvalidSpec { .. })
        ));
    }

    #[test]
    fn label_a11y_defaults_to_text_role_and_keeps_text() {
        let node = label("status", "Running").a11y_node().expect("label a11y");
        assert_eq!(node.role, A11yRole::Text);
        assert_eq!(node.value, Some(CellValue::Text("Running".into())));
        assert_eq!(label("status", "x").kind(), "label");
        assert_eq!(table("events", vec![]).kind(), "table");
    }

    #[test]
    fn mounted_label_and_table_observe_and_reconcile_by_key() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            label("status", "Running"),
            table("events", vec![]),
        ]))
        .expect("mount");
        assert!(host.observe(&ComponentKey::from("events")).is_some());
        assert!(host.a11y_node(&ComponentKey::from("status")).is_some());
        assert!(host.a11y_node(&ComponentKey::from("missing")).is_none());
        let generation = host.generation();
        let ops = host
            .update(panel(vec![label("status", "Done")]), generation)
            .expect("reconcile");
        assert!(ops.contains(&ProjectionOp::Removed {
            key: ComponentKey::from("events"),
        }));
    }

    fn rows(n: usize) -> Vec<Vec<Option<CellValue>>> {
        vec![vec![None, None, None]; n]
    }

    fn selectable_table(key: &str, rows: Vec<Vec<Option<CellValue>>>) -> ComponentSpec {
        ComponentSpec::Table(TableSpec {
            key: ComponentKey::from(key),
            columns: vec!["stage".into(), "state".into(), "ms".into()],
            rows,
            selection: Some(TableSelectionSpec {
                target: "jobs".into(),
            }),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    fn button(
        key: &str,
        target: &str,
        action: &str,
        params: Option<serde_json::Value>,
    ) -> ComponentSpec {
        ComponentSpec::Button(ButtonSpec {
            key: ComponentKey::from(key),
            label: "Run".into(),
            target: target.into(),
            action: action.into(),
            params,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    /// Drains the stream and returns each minted `Action` intent with its
    /// command id, in order.
    fn action_intents(host: &mut ViewHost) -> Vec<(CommandIntent, CommandId)> {
        host.drain_events()
            .into_iter()
            .filter_map(|e| match e {
                ViewEvent::Intent {
                    intent: intent @ CommandIntent::Action { .. },
                    command_id,
                    ..
                } => Some((intent, command_id)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn table_row_selection_emits_action_and_observes_selected_row() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("jobs");
        host.select_row(host.generation(), &key, 1).expect("select");

        let intents = action_intents(&mut host);
        assert_eq!(intents.len(), 1);
        match &intents[0].0 {
            CommandIntent::Action {
                target,
                control_id,
                action,
                params,
                ..
            } => {
                assert_eq!(target, "jobs");
                assert_eq!(control_id, "jobs");
                assert_eq!(action, TABLE_SELECT_ACTION);
                assert_eq!(params.as_ref(), Some(&serde_json::json!({ "row": 1 })));
            }
            other => panic!("expected action, got {other:?}"),
        }
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(snap.selected, Some(1));
        assert_eq!(snap.phase, CommandPhase::Pending);
    }

    #[test]
    fn selection_rejects_inputs_that_do_not_apply_without_emitting() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            table("static", rows(2)),
            selectable_table("jobs", rows(2)),
            label("status", "ok"),
            button("run", "run.start", "start", None),
        ]))
        .expect("mount");
        host.drain_events();
        let generation = host.generation();
        assert!(matches!(
            host.select_row(generation, &ComponentKey::from("static"), 0),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_row(generation, &ComponentKey::from("jobs"), 2),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_row(generation, &ComponentKey::from("status"), 0),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_row(generation, &ComponentKey::from("missing"), 0),
            Err(ViewError::UnknownComponent { .. })
        ));
        assert!(matches!(
            host.invoke(generation, &ComponentKey::from("jobs")),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_row(generation + 1, &ComponentKey::from("jobs"), 0),
            Err(ViewError::StaleGeneration { .. })
        ));
        assert_eq!(action_intents(&mut host), Vec::new());
        assert_eq!(
            host.observe(&ComponentKey::from("jobs"))
                .expect("snapshot")
                .selected,
            None
        );
    }

    #[test]
    fn rejected_selection_restores_the_previous_row() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("jobs");

        host.select_row(host.generation(), &key, 0)
            .expect("select 0");
        let first = action_intents(&mut host)[0].1.clone();
        assert!(host.apply_receipt(&receipt(first, ReceiptStatus::Applied)));
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(0));

        host.select_row(host.generation(), &key, 2)
            .expect("select 2");
        let second = action_intents(&mut host)[0].1.clone();
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(2));
        assert!(host.apply_receipt(&receipt(second, ReceiptStatus::Rejected)));
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(snap.selected, Some(0), "rejected selection restores row 0");
        assert_eq!(snap.phase, CommandPhase::Rejected);
    }

    #[test]
    fn accepted_and_applied_selection_keep_the_row() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("jobs");

        host.select_row(host.generation(), &key, 1).expect("select");
        let id = action_intents(&mut host)[0].1.clone();
        host.apply_receipt(&receipt(id.clone(), ReceiptStatus::Accepted));
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(
            (snap.selected, snap.phase),
            (Some(1), CommandPhase::Accepted)
        );
        host.apply_receipt(&receipt(id, ReceiptStatus::Applied));
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(
            (snap.selected, snap.phase),
            (Some(1), CommandPhase::Applied)
        );
    }

    #[test]
    fn table_update_keeps_selection_only_while_the_row_exists() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        let key = ComponentKey::from("jobs");
        host.select_row(host.generation(), &key, 2).expect("select");
        let generation = host.generation();
        host.update(panel(vec![selectable_table("jobs", rows(3))]), generation)
            .expect("same rows");
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(2));
        let generation = host.generation();
        host.update(panel(vec![selectable_table("jobs", rows(2))]), generation)
            .expect("shrink");
        assert_eq!(host.observe(&key).expect("snapshot").selected, None);
    }

    #[test]
    fn rejected_selection_does_not_restore_a_row_the_table_lost() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("jobs");

        host.select_row(host.generation(), &key, 2)
            .expect("select 2");
        let first = action_intents(&mut host)[0].1.clone();
        host.apply_receipt(&receipt(first, ReceiptStatus::Applied));
        host.select_row(host.generation(), &key, 0)
            .expect("select 0");
        let second = action_intents(&mut host)[0].1.clone();
        let generation = host.generation();
        host.update(panel(vec![selectable_table("jobs", rows(2))]), generation)
            .expect("shrink");
        assert!(host.apply_receipt(&receipt(second, ReceiptStatus::Rejected)));
        assert_eq!(
            host.observe(&key).expect("snapshot").selected,
            None,
            "row 2 no longer exists, so it is not restored"
        );
    }

    #[test]
    fn selection_is_dropped_when_the_table_becomes_read_only() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![selectable_table("jobs", rows(3))]))
            .expect("mount");
        let key = ComponentKey::from("jobs");
        host.select_row(host.generation(), &key, 1).expect("select");
        let generation = host.generation();
        host.update(panel(vec![table("jobs", rows(3))]), generation)
            .expect("read-only");
        assert_eq!(host.observe(&key).expect("snapshot").selected, None);
        assert!(matches!(
            host.select_row(host.generation(), &key, 0),
            Err(ViewError::InvalidInput { .. })
        ));
    }

    fn tabs(key: &str, count: usize, active: usize, selectable: bool, body: &str) -> ComponentSpec {
        ComponentSpec::Tabs(TabsSpec {
            key: ComponentKey::from(key),
            active,
            tabs: (0..count)
                .map(|i| TabSpec {
                    key: ComponentKey(format!("{key}.tab{i}")),
                    title: format!("Tab {i}"),
                    child: Box::new(label(&format!("{key}.label{i}"), body)),
                })
                .collect(),
            selection: selectable.then(|| TabsSelectionSpec {
                target: "mixer".into(),
            }),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    #[test]
    fn tab_select_emits_action_and_observes_displayed_tab() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("mixer_tabs", 3, 0, true, "")]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("mixer_tabs");
        host.select_tab(host.generation(), &key, 2)
            .expect("select tab");

        let intents = action_intents(&mut host);
        assert_eq!(intents.len(), 1);
        match &intents[0].0 {
            CommandIntent::Action {
                target,
                control_id,
                action,
                params,
                ..
            } => {
                assert_eq!(target, "mixer");
                assert_eq!(control_id, "mixer_tabs");
                assert_eq!(action, TAB_SELECT_ACTION);
                assert_eq!(params.as_ref(), Some(&serde_json::json!({ "index": 2 })));
            }
            other => panic!("expected action, got {other:?}"),
        }
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(snap.selected, Some(2));
        assert_eq!(snap.phase, CommandPhase::Pending);
    }

    #[test]
    fn tab_selection_rejects_inputs_that_do_not_apply_without_emitting() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            tabs("fixed", 2, 0, false, ""),
            tabs("mixer_tabs", 2, 0, true, ""),
        ]))
        .expect("mount");
        host.drain_events();
        let generation = host.generation();
        assert!(matches!(
            host.select_tab(generation, &ComponentKey::from("fixed"), 1),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_tab(generation, &ComponentKey::from("mixer_tabs"), 2),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.select_tab(generation, &ComponentKey::from("missing"), 0),
            Err(ViewError::UnknownComponent { .. })
        ));
        assert!(matches!(
            host.select_tab(generation + 1, &ComponentKey::from("mixer_tabs"), 0),
            Err(ViewError::StaleGeneration { .. })
        ));
        assert_eq!(action_intents(&mut host).len(), 0);
        let snap = host
            .observe(&ComponentKey::from("mixer_tabs"))
            .expect("snapshot");
        assert_eq!(snap.selected, Some(0));
    }

    #[test]
    fn rejected_tab_selection_restores_the_previous_tab() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("mixer_tabs", 3, 0, true, "")]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("mixer_tabs");
        let generation = host.generation();
        host.select_tab(generation, &key, 1).expect("first");
        let first = action_intents(&mut host).remove(0).1;
        host.select_tab(generation, &key, 2).expect("second");
        let second = action_intents(&mut host).remove(0).1;

        assert!(host.apply_receipt(&receipt(second, ReceiptStatus::Rejected)));
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(1));
        assert!(host.apply_receipt(&receipt(first, ReceiptStatus::Applied)));
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(1));
    }

    #[test]
    fn tab_update_supersedes_rollback_but_still_routes_receipts() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("strip", 3, 0, true, "")]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("strip");
        let generation = host.generation();
        host.select_tab(generation, &key, 2).expect("select");
        let old = action_intents(&mut host).remove(0).1;
        assert!(host.apply_receipt(&receipt(old.clone(), ReceiptStatus::Queued)));
        host.update(panel(vec![tabs("strip", 3, 1, true, "")]), generation)
            .expect("new authoritative active");
        assert!(host.apply_receipt(&receipt(old, ReceiptStatus::Rejected)));
        let snap = host.observe(&key).expect("snapshot");
        assert_eq!(snap.selected, Some(1));
        assert_eq!(snap.phase, CommandPhase::Rejected);
    }

    #[test]
    fn tab_update_to_spec_driven_ignores_old_selections() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("strip", 3, 0, true, "")]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("strip");
        let generation = host.generation();
        host.select_tab(generation, &key, 1).expect("first");
        let first = action_intents(&mut host).remove(0).1;
        assert!(host.apply_receipt(&receipt(first, ReceiptStatus::Applied)));
        host.select_tab(generation, &key, 2).expect("second");
        let second = action_intents(&mut host).remove(0).1;
        host.update(panel(vec![tabs("strip", 3, 0, false, "")]), generation)
            .expect("disable selection");
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(0));
        assert!(host.apply_receipt(&receipt(second, ReceiptStatus::Unsupported)));
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(0));
    }

    #[test]
    fn tab_update_preserves_rollback_for_unrelated_changes() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("strip", 3, 0, true, "a")]))
            .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("strip");
        let generation = host.generation();
        host.select_tab(generation, &key, 2).expect("select");
        let pending = action_intents(&mut host).remove(0).1;
        host.update(panel(vec![tabs("strip", 3, 0, true, "b")]), generation)
            .expect("content update");
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(2));
        assert!(host.apply_receipt(&receipt(pending, ReceiptStatus::Rejected)));
        assert_eq!(host.observe(&key).expect("snapshot").selected, Some(0));
    }

    #[test]
    fn tab_update_adopts_a_new_active_tab_and_keeps_the_displayed_one() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs("mixer_tabs", 3, 0, true, "a")]))
            .expect("mount");
        let key = ComponentKey::from("mixer_tabs");
        let generation = host.generation();
        host.select_tab(generation, &key, 2).expect("select");
        let selected = |host: &ViewHost| host.observe(&key).expect("snapshot").selected;

        // Same authoritative `active`: the displayed tab survives an
        // unrelated change to the strip's content.
        host.update(panel(vec![tabs("mixer_tabs", 3, 0, true, "b")]), generation)
            .expect("content update");
        assert_eq!(selected(&host), Some(2));

        // A new authoritative `active` replaces the displayed tab.
        host.update(panel(vec![tabs("mixer_tabs", 3, 1, true, "b")]), generation)
            .expect("active update");
        assert_eq!(selected(&host), Some(1));

        // A displayed tab the strip no longer has falls back to `active`.
        host.select_tab(generation, &key, 2).expect("select last");
        host.update(panel(vec![tabs("mixer_tabs", 2, 1, true, "b")]), generation)
            .expect("shrink");
        assert_eq!(selected(&host), Some(1));
    }

    #[test]
    fn button_invoke_emits_spec_target_action_and_params() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![button(
            "run",
            "run.start",
            "start",
            Some(serde_json::json!({ "dataset": "ds-1" })),
        )]))
        .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("run");
        host.invoke(host.generation(), &key).expect("invoke");

        let intents = action_intents(&mut host);
        assert_eq!(intents.len(), 1);
        match &intents[0].0 {
            CommandIntent::Action {
                target,
                control_id,
                action,
                params,
                ..
            } => {
                assert_eq!(target, "run.start");
                assert_eq!(control_id, "run");
                assert_eq!(action, "start");
                assert_eq!(
                    params.as_ref(),
                    Some(&serde_json::json!({ "dataset": "ds-1" }))
                );
            }
            other => panic!("expected action, got {other:?}"),
        }
        let id = intents[0].1.clone();
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Pending
        );
        host.apply_receipt(&receipt(id.clone(), ReceiptStatus::Accepted));
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Accepted
        );
        host.apply_receipt(&receipt(id, ReceiptStatus::Applied));
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Applied
        );

        let a11y = host.a11y_node(&key).expect("a11y tree");
        assert_eq!(a11y.role, A11yRole::Button);
        assert_eq!(a11y.name.as_deref(), Some("Run"));
    }

    #[test]
    fn intent_origin_preserves_old_generation_until_drained_after_remount() {
        let spec = || panel(vec![button("run", "run.start", "start", None)]);
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(spec()).unwrap();
        assert!(host.drain_events_with_origin().into_iter().all(|event| {
            let (event, origin) = event.into_parts();
            matches!(event, ViewEvent::Op(_)) && origin.is_none()
        }));
        let key = ComponentKey::from("run");
        let old_generation = host.generation();
        host.invoke(old_generation, &key).unwrap();

        host.unmount();
        host.mount(spec()).unwrap();
        host.invoke(host.generation(), &key).unwrap();
        let pending: Vec<_> = host
            .drain_events_with_origin()
            .into_iter()
            .filter_map(|queued| match queued.into_parts() {
                (ViewEvent::Intent { command_id, .. }, origin) => {
                    Some((command_id, origin.unwrap()))
                }
                (_, None) => None,
                _ => panic!("non-intent has origin"),
            })
            .collect();
        assert_eq!(pending.len(), 2);
        assert_ne!(pending[0].0, pending[1].0);
        assert_eq!(pending[0].1.generation(), old_generation);
        assert_eq!(pending[1].1.generation(), host.generation());
        assert!(!pending[0].1.matches(&host));
        assert!(pending[1].1.matches(&host));
        assert!(host.drain_events().is_empty());
    }

    #[test]
    fn intent_origin_requires_original_attachment_at_equal_generation() {
        let spec = || panel(vec![button("run", "run.start", "start", None)]);
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let mut other = ViewHost::new(view_id(), AttachEpoch::new(2));
        host.mount(spec()).unwrap();
        other.mount(spec()).unwrap();
        assert_eq!(host.generation(), other.generation());
        let key = ComponentKey::from("run");
        host.invoke(host.generation(), &key).unwrap();
        let origin = host
            .drain_events_with_origin()
            .into_iter()
            .find_map(|queued| queued.into_parts().1)
            .unwrap();
        assert_eq!(origin.view(), view_id());
        assert_eq!(origin.attach_epoch(), AttachEpoch::new(1));
        assert!(origin.matches(&host));
        assert!(!origin.matches(&other));
        host.detach("remount-test");
        assert!(!origin.matches(&host));
        host.attach();
        assert!(!origin.matches(&host));
        host.invoke(host.generation(), &key).unwrap();
        assert_eq!(action_intents(&mut host).len(), 1, "legacy drain unchanged");
        assert!(host.drain_events_with_origin().is_empty());
    }

    #[test]
    fn retiring_origins_keeps_payloads_in_order_and_stamps_only_fresh_input() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let key = ComponentKey::from("run");
        host.mount(panel(vec![button("run", "run.start", "start", None)]))
            .unwrap();
        host.drain_events();
        host.invoke(host.generation(), &key).unwrap();
        host.retire_queued_intent_origins();
        host.invoke(host.generation(), &key).unwrap();
        let pending: Vec<_> = host
            .drain_events_with_origin()
            .into_iter()
            .map(QueuedViewEvent::into_parts)
            .collect();
        assert!(matches!(
            pending.as_slice(),
            [(ViewEvent::Intent { command_id: earlier, .. }, None),
             (ViewEvent::Intent { command_id: later, .. }, Some(origin))]
              if earlier != later && origin.matches(&host)
        ));
        assert!(host.drain_events().is_empty());
    }

    #[test]
    fn button_and_selection_specs_require_a_target_and_an_action() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        assert!(matches!(
            host.mount(panel(vec![button("run", "", "start", None)])),
            Err(ViewError::InvalidSpec { .. })
        ));
        assert!(matches!(
            host.mount(panel(vec![button("run", "run.start", "", None)])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let mut table = selectable_table("jobs", rows(1));
        if let ComponentSpec::Table(t) = &mut table {
            t.selection = Some(TableSelectionSpec {
                target: String::new(),
            });
        }
        assert!(matches!(
            host.mount(panel(vec![table])),
            Err(ViewError::InvalidSpec { .. })
        ));
    }

    #[test]
    fn removed_action_components_drop_their_receipt_routing() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            selectable_table("jobs", rows(2)),
            button("run", "run.start", "start", None),
        ]))
        .expect("mount");
        host.drain_events();
        host.select_row(host.generation(), &ComponentKey::from("jobs"), 0)
            .expect("select");
        host.invoke(host.generation(), &ComponentKey::from("run"))
            .expect("invoke");
        let ids: Vec<CommandId> = action_intents(&mut host)
            .into_iter()
            .map(|(_, id)| id)
            .collect();

        let generation = host.generation();
        host.update(panel(vec![label("status", "idle")]), generation)
            .expect("remove both");
        for id in ids {
            assert!(!host.apply_receipt(&receipt(id, ReceiptStatus::Applied)));
        }
    }

    fn input(
        key: &str,
        target: &str,
        action: &str,
        param: &str,
        value: InputValueSpec,
    ) -> ComponentSpec {
        ComponentSpec::Input(InputSpec {
            key: ComponentKey::from(key),
            label: key.into(),
            target: target.into(),
            action: action.into(),
            param: param.into(),
            value,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    #[test]
    fn input_submit_emits_spec_target_action_and_typed_params() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![input(
            "ppqn",
            "syn.project",
            "ppqn",
            "new_ppqn",
            InputValueSpec::Integer {
                min: Some(1),
                max: Some(32767),
            },
        )]))
        .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("ppqn");
        host.submit_input(host.generation(), &key, "480")
            .expect("submit");

        let intents = action_intents(&mut host);
        assert_eq!(intents.len(), 1);
        match &intents[0].0 {
            CommandIntent::Action {
                target,
                control_id,
                action,
                params,
                ..
            } => {
                assert_eq!(target, "syn.project");
                assert_eq!(control_id, "ppqn");
                assert_eq!(action, "ppqn");
                assert_eq!(
                    params.as_ref(),
                    Some(&serde_json::json!({ "new_ppqn": 480 }))
                );
            }
            other => panic!("expected action, got {other:?}"),
        }
        let id = intents[0].1.clone();
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Pending
        );
        host.apply_receipt(&receipt(id.clone(), ReceiptStatus::Accepted));
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Accepted
        );
        host.apply_receipt(&receipt(id, ReceiptStatus::Applied));
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Applied
        );

        let a11y = host.a11y_node(&key).expect("a11y tree");
        assert_eq!(a11y.role, A11yRole::SpinButton);
        assert_eq!(a11y.name.as_deref(), Some("ppqn"));
    }

    #[test]
    fn input_submit_number_and_text_kinds_emit_their_typed_params() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            input(
                "ratio",
                "mixer.gain",
                "set",
                "ratio",
                InputValueSpec::Number {
                    min: Some(0.0),
                    max: Some(1.0),
                },
            ),
            input(
                "note",
                "session.meta",
                "rename",
                "title",
                InputValueSpec::Text,
            ),
        ]))
        .expect("mount");
        host.drain_events();
        let generation = host.generation();

        host.submit_input(generation, &ComponentKey::from("ratio"), "0.5")
            .expect("submit number");
        host.submit_input(generation, &ComponentKey::from("note"), " take 2 ")
            .expect("submit text");
        let intents = action_intents(&mut host);
        assert_eq!(intents.len(), 2);
        let CommandIntent::Action { params, .. } = &intents[0].0 else {
            panic!("expected action");
        };
        assert_eq!(params.as_ref(), Some(&serde_json::json!({ "ratio": 0.5 })));
        let CommandIntent::Action { params, .. } = &intents[1].0 else {
            panic!("expected action");
        };
        assert_eq!(
            params.as_ref(),
            Some(&serde_json::json!({ "title": " take 2 " })),
            "text submits verbatim — no trimming"
        );

        let a11y = host
            .a11y_node(&ComponentKey::from("note"))
            .expect("a11y tree");
        assert_eq!(a11y.role, A11yRole::TextBox);
    }

    #[test]
    fn input_submit_rejects_out_of_range_and_unparseable_without_emitting() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![
            input(
                "ppqn",
                "syn.project",
                "ppqn",
                "new_ppqn",
                InputValueSpec::Integer {
                    min: Some(1),
                    max: Some(32767),
                },
            ),
            input(
                "ratio",
                "mixer.gain",
                "set",
                "ratio",
                InputValueSpec::Number {
                    min: Some(0.0),
                    max: Some(1.0),
                },
            ),
            button("run", "run.start", "start", None),
        ]))
        .expect("mount");
        host.drain_events();
        let key = ComponentKey::from("ppqn");
        let ratio = ComponentKey::from("ratio");
        let generation = host.generation();

        // Out-of-range integer bounds.
        for text in ["0", "32768"] {
            assert!(
                matches!(
                    host.submit_input(generation, &key, text),
                    Err(ViewError::InvalidInput { .. })
                ),
                "{text} must be rejected"
            );
        }
        // Unparseable entries: non-integer text, a decimal on an integer
        // kind, and the empty string.
        for text in ["abc", "480.5", ""] {
            assert!(
                matches!(
                    host.submit_input(generation, &key, text),
                    Err(ViewError::InvalidInput { .. })
                ),
                "{text:?} must be rejected"
            );
        }
        // Non-finite numbers have no wire representation.
        for text in ["NaN", "inf", "1e400"] {
            assert!(
                matches!(
                    host.submit_input(generation, &ratio, text),
                    Err(ViewError::InvalidInput { .. })
                ),
                "{text:?} must be rejected"
            );
        }
        // Out-of-range and wrong-kind targets, stale generation,
        // unknown key.
        assert!(matches!(
            host.submit_input(generation, &ratio, "1.5"),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.submit_input(generation, &ComponentKey::from("run"), "go"),
            Err(ViewError::InvalidInput { .. })
        ));
        assert!(matches!(
            host.submit_input(generation + 1, &key, "480"),
            Err(ViewError::StaleGeneration { .. })
        ));
        assert!(matches!(
            host.submit_input(generation, &ComponentKey::from("missing"), "1"),
            Err(ViewError::UnknownComponent { .. })
        ));
        assert_eq!(action_intents(&mut host), Vec::new());
        assert_eq!(
            host.observe(&key).expect("snapshot").phase,
            CommandPhase::Idle,
            "rejected inputs mint no command"
        );
    }

    #[test]
    fn removed_input_drops_its_receipt_routing() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![input(
            "ppqn",
            "syn.project",
            "ppqn",
            "new_ppqn",
            InputValueSpec::Integer {
                min: None,
                max: None,
            },
        )]))
        .expect("mount");
        host.drain_events();
        host.submit_input(host.generation(), &ComponentKey::from("ppqn"), "960")
            .expect("submit");
        let id = action_intents(&mut host)[0].1.clone();

        let generation = host.generation();
        host.update(panel(vec![label("status", "idle")]), generation)
            .expect("remove input");
        assert!(!host.apply_receipt(&receipt(id, ReceiptStatus::Applied)));
    }

    #[test]
    fn input_specs_require_target_action_param_and_ordered_bounds() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let bounded = InputValueSpec::Integer {
            min: Some(1),
            max: Some(32767),
        };
        for (target, action, param) in [
            ("", "ppqn", "new_ppqn"),
            ("syn.project", "", "new_ppqn"),
            ("syn.project", "ppqn", ""),
        ] {
            assert!(
                matches!(
                    host.mount(panel(vec![input("ppqn", target, action, param, bounded)])),
                    Err(ViewError::InvalidSpec { .. })
                ),
                "empty field must be rejected"
            );
        }
        for value in [
            InputValueSpec::Integer {
                min: Some(2),
                max: Some(1),
            },
            InputValueSpec::Number {
                min: Some(1.0),
                max: Some(0.0),
            },
            InputValueSpec::Number {
                min: Some(f64::NAN),
                max: None,
            },
        ] {
            assert!(
                matches!(
                    host.mount(panel(vec![input(
                        "ppqn",
                        "syn.project",
                        "ppqn",
                        "new_ppqn",
                        value
                    )])),
                    Err(ViewError::InvalidSpec { .. })
                ),
                "invalid bounds must be rejected"
            );
        }
    }

    #[test]
    fn input_spec_serde_round_trip() {
        let spec = input(
            "ppqn",
            "syn.project",
            "ppqn",
            "new_ppqn",
            InputValueSpec::Integer {
                min: Some(1),
                max: Some(32767),
            },
        );
        let json = serde_json::to_value(&spec).expect("serialize");
        assert_eq!(json["type"], "input");
        assert_eq!(
            json["value"],
            serde_json::json!({ "kind": "integer", "min": 1, "max": 32767 })
        );
        assert_eq!(
            serde_json::from_value::<ComponentSpec>(json).expect("deserialize"),
            spec
        );

        // Unbounded numeric kinds omit the bound keys; text carries none.
        for value in [
            InputValueSpec::Integer {
                min: None,
                max: None,
            },
            InputValueSpec::Number {
                min: Some(0.0),
                max: None,
            },
            InputValueSpec::Text,
        ] {
            let spec = input("in", "t", "a", "p", value);
            let json = serde_json::to_value(&spec).expect("serialize");
            assert_eq!(
                serde_json::from_value::<ComponentSpec>(json).expect("deserialize"),
                spec
            );
        }
        let text_json = serde_json::to_value(input("in", "t", "a", "p", InputValueSpec::Text))
            .expect("serialize");
        assert_eq!(text_json["value"], serde_json::json!({ "kind": "text" }));
    }

    #[test]
    fn spectrogram_keeps_gap_cells_and_rejects_unbounded_payloads() {
        let column = |start, end, count, magnitudes: Vec<f64>| SpectrogramColumn {
            start,
            end,
            count,
            magnitudes,
        };
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![spectrogram(
            "spec",
            2,
            vec![
                column(0, 100, 100, vec![f64::NAN, 0.5]),
                column(100, 200, 0, vec![0.0, 0.0]),
            ],
        )]))
        .expect("NaN magnitude and count==0 column are valid payload");
        let ComponentSpec::Panel(p) = host.spec().expect("spec").root.clone() else {
            panic!("root must be panel");
        };
        let ComponentSpec::Spectrogram(s) = &p.children[0] else {
            panic!("spectrogram child");
        };
        assert!(s.columns[0].magnitudes[0].is_nan(), "NaN gap is retained");
        assert_eq!(s.columns[1].count, 0, "count==0 column is retained");

        let bad_rows = spectrogram("spec", 2, vec![column(0, 1, 1, vec![0.5])]);
        assert!(matches!(
            host.mount(panel(vec![bad_rows])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let too_many_cells = spectrogram(
            "spec",
            1,
            (0..=MAX_SPECTROGRAM_CELLS)
                .map(|i| column(i as u64, i as u64 + 1, 1, vec![0.0]))
                .collect(),
        );
        assert!(matches!(
            host.mount(panel(vec![too_many_cells])),
            Err(ViewError::InvalidSpec { .. })
        ));
        let mut inverted = spectrogram("spec", 1, vec![]);
        if let ComponentSpec::Spectrogram(s) = &mut inverted {
            s.magnitude_range = 1.0..1.0;
        }
        assert!(matches!(
            host.mount(panel(vec![inverted])),
            Err(ViewError::InvalidSpec { .. })
        ));
    }

    fn value() -> crate::behavior::ControlValue {
        crate::behavior::ControlValue {
            plain: 0.0,
            normalized: 0.0,
        }
    }

    fn preview_intent(seq: u64) -> CommandIntent {
        CommandIntent::Preview {
            target: "t".into(),
            control_id: "a".into(),
            sequence: seq,
            gesture_id: "g".into(),
            origin_view: None,
            atomic: false,
            value: value(),
        }
    }

    fn begin_intent(seq: u64) -> CommandIntent {
        CommandIntent::Begin {
            target: "t".into(),
            control_id: "a".into(),
            sequence: seq,
            gesture_id: "g".into(),
            origin_view: None,
            atomic: false,
            value: value(),
        }
    }

    fn action_intent_cmd(seq: u64) -> CommandIntent {
        CommandIntent::Action {
            target: "t".into(),
            control_id: "a".into(),
            sequence: seq,
            origin_view: None,
            action: "act".into(),
            source: None,
            params: None,
        }
    }

    fn begin_input(gesture: &str) -> ControlInput {
        ControlInput::Begin {
            gesture_id: gesture.to_string(),
            source: InputSource::from(InputSource::POINTER),
            origin_view: None,
            target: None,
            at: None,
            modifiers: None,
            seq: None,
        }
    }

    fn commit_input(gesture: &str) -> ControlInput {
        ControlInput::Commit {
            gesture_id: gesture.to_string(),
            value: None,
            modifiers: None,
            seq: None,
        }
    }

    #[test]
    fn command_index_bounded_dead_entries_evict_first() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        host.drain_events();
        // Preview intents mint ids but are never tracked — dead weight
        // in the routing index that must not grow without bound.
        for i in 0..(MAX_COMMAND_INDEX + 100) as u64 {
            host.emit_intent("a", preview_intent(i));
            host.drain_events();
        }
        assert_eq!(host.command_index.len(), MAX_COMMAND_INDEX);
    }

    #[test]
    fn command_index_protects_in_flight_and_evicts_deterministically() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        host.drain_events();
        // 600 receipt-expecting commands: every entry is live
        // in-flight, so the bound yields rather than strand them.
        let mut ids = Vec::new();
        for i in 0..600u64 {
            ids.push(host.emit_intent("a", action_intent_cmd(i)));
            host.drain_events();
        }
        assert_eq!(host.command_index.len(), 600);

        // Settle the first 100 — their records keep the entries
        // routable but make them eviction candidates.
        for id in &ids[..100] {
            assert!(host.apply_receipt(&receipt(id.clone(), ReceiptStatus::Applied)));
        }
        // One more dispatch pushes the index over the cap; the settled
        // records are evicted from the binding first, so those entries
        // classify dead and go before any live in-flight command.
        let extra = host.emit_intent("a", action_intent_cmd(600));
        ids.push(extra);
        host.drain_events();
        assert_eq!(host.command_index.len(), MAX_COMMAND_INDEX);
        assert_eq!(
            ids[..100]
                .iter()
                .filter(|id| host.command_index.contains_key(*id))
                .count(),
            11
        );
        // A settled entry that survived still routes (absorbed as
        // equal-rank); an evicted one reads unrouted.
        let survivor = ids[..100]
            .iter()
            .find(|id| host.command_index.contains_key(*id))
            .expect("a settled survivor")
            .clone();
        assert!(host.apply_receipt(&receipt(survivor, ReceiptStatus::Applied)));
        assert!(!host.apply_receipt(&receipt(ids[0].clone(), ReceiptStatus::Applied)));

        // Drain the remaining dead entries, then prove class order:
        // a fresh non-receipt command evicts itself before any
        // receipt-expecting entry.
        for i in 601..612u64 {
            ids.push(host.emit_intent("a", action_intent_cmd(i)));
            host.drain_events();
        }
        assert_eq!(host.command_index.len(), MAX_COMMAND_INDEX);
        let non_expect = host.emit_intent("a", begin_intent(999));
        host.drain_events();
        assert_eq!(host.command_index.len(), MAX_COMMAND_INDEX);
        assert!(!host.command_index.contains_key(&non_expect));
        assert!(host.command_index.contains_key(&ids[599]));
    }

    #[test]
    fn event_backlog_drop_retires_undelivered_intent() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        host.drain_events();
        let generation = host.generation();
        host.dispatch_input(generation, &ComponentKey::from("a"), begin_input("g1"))
            .expect("begin");
        host.dispatch_input(generation, &ComponentKey::from("a"), commit_input("g1"))
            .expect("commit");
        let commit_id = host
            .binding("a")
            .expect("binding")
            .state()
            .pending_command_id
            .clone()
            .expect("pending commit");

        // Flood the backlog with non-droppable ops until the queued
        // commit Intent is pushed out the front.
        for _ in 0..(MAX_VIEW_EVENTS + 100) {
            host.push_event(ViewEvent::Op(ProjectionOp::Mounted {
                key: ComponentKey::from("filler"),
            }));
        }
        assert!(!host.events.iter().any(|queued| matches!(
            &queued.event,
            ViewEvent::Intent { command_id, .. } if *command_id == commit_id
        )));
        // Delivery was lost: routing is gone, the record reads
        // Timeout, and a late receipt routes as unrouted.
        assert!(!host.command_index.contains_key(&commit_id));
        let binding = host.binding("a").expect("binding");
        assert_eq!(binding.phase(), CommandPhase::Timeout);
        assert!(binding.state().timed_out);
        assert!(!host.apply_receipt(&receipt(commit_id, ReceiptStatus::Applied)));
    }

    #[test]
    fn event_backlog_drop_leaves_settled_command_alone() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        host.drain_events();
        let generation = host.generation();
        host.dispatch_input(generation, &ComponentKey::from("a"), begin_input("g1"))
            .expect("begin");
        host.dispatch_input(generation, &ComponentKey::from("a"), commit_input("g1"))
            .expect("commit");
        let commit_id = host
            .binding("a")
            .expect("binding")
            .state()
            .pending_command_id
            .clone()
            .expect("pending commit");
        assert!(host.apply_receipt(&receipt(commit_id.clone(), ReceiptStatus::Applied)));
        assert_eq!(
            host.binding("a").expect("binding").phase(),
            CommandPhase::Applied
        );

        for _ in 0..(MAX_VIEW_EVENTS + 100) {
            host.push_event(ViewEvent::Op(ProjectionOp::Mounted {
                key: ComponentKey::from("filler"),
            }));
        }
        // The command already answered: dropping its undelivered
        // Intent copy must not fabricate a timeout.
        let binding = host.binding("a").expect("binding");
        assert_eq!(binding.phase(), CommandPhase::Applied);
        assert!(!binding.state().timed_out);
        assert!(!host.apply_receipt(&receipt(commit_id, ReceiptStatus::Rejected)));
    }

    #[test]
    fn duplicate_command_owner_id_rejected() {
        let mut a = fader("a");
        let mut b = fader("b");
        if let ComponentSpec::Fader(c) = &mut a {
            c.control_id = Some("shared".into());
        }
        if let ComponentSpec::Fader(c) = &mut b {
            c.control_id = Some("shared".into());
        }
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let err = host.mount(panel(vec![a, b])).unwrap_err();
        assert!(
            matches!(&err, ViewError::InvalidSpec { detail } if detail.contains("duplicate command owner")),
            "unexpected error: {err}"
        );

        // An action component's key-derived owner collides with an
        // explicit control_id just the same.
        let mut c = fader("c");
        if let ComponentSpec::Fader(spec) = &mut c {
            spec.control_id = Some("btn".into());
        }
        let err = host
            .mount(panel(vec![c, button("btn", "t", "act", None)]))
            .unwrap_err();
        assert!(matches!(err, ViewError::InvalidSpec { .. }));

        // Distinct owners still mount.
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("distinct owners mount");
    }

    fn tabs_with_child(child: ComponentSpec) -> ComponentSpec {
        ComponentSpec::Tabs(TabsSpec {
            key: ComponentKey::from("tabs"),
            active: 0,
            tabs: vec![TabSpec {
                key: ComponentKey::from("tabs.t0"),
                title: "T".into(),
                child: Box::new(child),
            }],
            selection: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    #[test]
    fn image_binding_requires_the_painted_child_key_not_its_tab_header_alias() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        let child = ComponentSpec::ImageSlot(crate::image::ImageSlotSpec {
            key: "picture".into(),
            size: None,
            fit: crate::image::ImageFit::Contain,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        host.mount(panel(vec![tabs_with_child(child)])).unwrap();
        assert!(host.has_image_slot(&"picture".into()));
        assert!(host.mounted_keys().contains(&"tabs.t0".into()));
        assert!(!host.has_image_slot(&"tabs.t0".into()));
    }

    #[test]
    fn tab_alias_shares_owner_and_attributes_canonically() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        // The same node mounted under the tab key and its own key is
        // one logical component — not a duplicate owner.
        host.mount(panel(vec![tabs_with_child(fader("vol"))]))
            .expect("alias mount");
        assert!(host.mounted_keys().contains(&ComponentKey::from("vol")));
        assert!(host.mounted_keys().contains(&ComponentKey::from("tabs.t0")));

        // A gesture detach must attribute to the canonical key, not
        // whichever alias the hash map happens to yield first.
        let generation = host.generation();
        host.dispatch_input(generation, &ComponentKey::from("vol"), begin_input("g1"))
            .expect("begin");
        host.unmount();
        let stream = host.drain_events();
        assert!(stream.iter().any(|e| matches!(
            e,
            ViewEvent::Gesture {
                key,
                event: InteractionEvent::Cancel { .. },
            } if key.0 == "vol"
        )));
    }

    #[test]
    fn alias_invocation_uses_canonical_command_owner() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![tabs_with_child(button(
            "btn", "t", "act", None,
        ))]))
        .expect("alias mount");
        // Invoking through the tab alias must mint under the canonical
        // owner id — the same binding and receipt-routing domain as the
        // canonical mount — never the alias surface key, which lives
        // outside the deduplicated owner space.
        let generation = host.generation();
        host.invoke(generation, &ComponentKey::from("tabs.t0"))
            .expect("invoke via alias");
        host.drain_events();
        assert!(!host.command_index.is_empty());
        assert!(host.command_index.values().all(|owner| owner == "btn"));
        assert!(host.binding("btn").is_some());
        assert!(host.binding("tabs.t0").is_none());
    }

    #[test]
    fn projection_floor_rejects_stale_revision_across_remount() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        let key = ComponentKey::from("a");
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 90.0 }), 10)));
        assert!((display_plain(&host, "a") - 90.0).abs() < 1e-9);

        host.unmount();
        host.mount(panel(vec![fader("a")])).expect("remount");
        // The fresh binding has no `last_observed`, but the floor
        // still holds rev 10: a delayed pre-remount projection must
        // not land even once.
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 10.0 }), 5)));
        let snap = host.observe(&key).expect("snapshot");
        assert!(snap.observed.is_none());
        assert!((display_plain(&host, "a") - 50.0).abs() < 1e-9);

        // An advancing revision lands normally and moves the floor.
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 95.0 }), 11)));
        assert!((display_plain(&host, "a") - 95.0).abs() < 1e-9);
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 20.0 }), 10)));
    }

    #[test]
    fn projection_floor_survives_control_absent_remount() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 90.0 }), 10)));
        // Remount a spec that does not carry `a` at all, then bring it
        // back — the floor is keyed by control_id and outlives both
        // the binding and the spec that owned it.
        host.unmount();
        host.mount(panel(vec![fader("b")])).expect("mount b");
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 90.0 }), 11)));
        host.unmount();
        host.mount(panel(vec![fader("a")])).expect("remount a");
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 10.0 }), 9)));
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 95.0 }), 11)));
    }

    #[test]
    fn projection_orders_across_detach_attach() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 60.0 }), 5)));
        host.detach("dock-transfer");
        // Detached bindings absorb projections; the dropped rev 8
        // must not move the floor either.
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 80.0 }), 8)));
        host.attach();
        // rev 6 still advances the surviving floor (5): the detached
        // drop did not pin the floor at 8.
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 65.0 }), 6)));
        // Ordering reversal against the new floor is rejected.
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 55.0 }), 5)));
        assert!((display_plain(&host, "a") - 65.0).abs() < 1e-9);
    }

    #[test]
    fn projection_floors_are_independent_per_control() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 90.0 }), 10)));
        assert!(host.apply_projection("b", &projection(serde_json::json!({ "plain": 20.0 }), 3)));
        // `a`'s floor does not leak into `b`: b's own low floor still
        // accepts revisions below a's high-water mark.
        assert!(host.apply_projection("b", &projection(serde_json::json!({ "plain": 25.0 }), 4)));
        assert!(!host.apply_projection("b", &projection(serde_json::json!({ "plain": 15.0 }), 3)));
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 10.0 }), 9)));
        // A remount keeps both floors independent as well.
        host.unmount();
        host.mount(panel(vec![fader("a"), fader("b")]))
            .expect("remount");
        assert!(!host.apply_projection("a", &projection(serde_json::json!({ "plain": 10.0 }), 9)));
        // b's floor survived at 4: rev 4 no longer advances, rev 5 does.
        assert!(!host.apply_projection("b", &projection(serde_json::json!({ "plain": 30.0 }), 4)));
        assert!(host.apply_projection("b", &projection(serde_json::json!({ "plain": 30.0 }), 5)));
        assert!((display_plain(&host, "b") - 30.0).abs() < 1e-9);
    }

    #[test]
    fn deliver_event_drops_stale_projection_after_remount() {
        let mut host = ViewHost::new(view_id(), AttachEpoch::new(1));
        host.mount(panel(vec![fader("a")])).expect("mount");
        assert!(host.apply_projection("a", &projection(serde_json::json!({ "plain": 90.0 }), 10)));
        host.unmount();
        host.mount(panel(vec![fader("a")])).expect("remount");
        // The wire decode path enforces the same floor.
        let stale = Event::Notify {
            seq: 1,
            data: serde_json::json!({
                "control_id": "a",
                "revision": 5,
                "value": { "plain": 10.0 },
            }),
        };
        assert!(!host.deliver_event(&stale));
        let fresh = Event::Notify {
            seq: 2,
            data: serde_json::json!({
                "control_id": "a",
                "revision": 11,
                "value": { "plain": 95.0 },
            }),
        };
        assert!(host.deliver_event(&fresh));
        assert!((display_plain(&host, "a") - 95.0).abs() < 1e-9);
    }
}
