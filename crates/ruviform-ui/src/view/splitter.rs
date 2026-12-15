//! A single-use press ticket. Only release emits an action; dropping the
//! ticket cancels without changing the host's selection or the dock model.
use super::{
    AttachEpoch, CommandId, ComponentKey, ComponentSpec, ViewError, ViewHost, ViewInstanceId,
    invalid_input,
};
use crate::dock::DockPath;
use serde::{Deserialize, Serialize};

/// Action consumed by [`crate::DockProjection::resize`].
pub const SPLITTER_RESIZE_ACTION: &str = "dock.resize";

/// Per-pane logical sizes along the split axis, first (left/top) then
/// second. Bounds constrain adjustments, never implicitly mutate a layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitterLimits {
    /// Strictly positive minima.
    pub minimum: [f64; 2],
    /// Optional finite inclusive caps, each at least its minimum.
    pub maximum: [Option<f64>; 2],
}

impl From<[f64; 2]> for SplitterLimits {
    fn from(minimum: [f64; 2]) -> Self {
        Self {
            minimum,
            maximum: [None; 2],
        }
    }
}

/// Readable position of one measured interactive splitter. Values are
/// first-pane logical lengths. A restored position can be outside the
/// feasible interval until the user adjusts it after a window resize.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SplitterRange {
    /// Adjustment axis (horizontal means moving left/right).
    pub axis: crate::Axis,
    /// Total logical length of both panes.
    pub extent: f64,
    /// First-pane length before the adjustment.
    pub current: f64,
    /// Smallest allowed first pane.
    pub minimum: f64,
    /// Largest allowed first pane.
    pub maximum: f64,
}

fn no_caps(caps: &[Option<f64>; 2]) -> bool {
    caps.iter().all(Option::is_none)
}

/// Projection-owned metadata for an interactive binary split.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockSplitterSpec {
    pub(crate) path: DockPath,
    pub(crate) generation: u64,
    pub(crate) minimum: [f64; 2],
    #[serde(default, skip_serializing_if = "no_caps")]
    pub(crate) maximum: [Option<f64>; 2],
}

impl DockSplitterSpec {
    pub(super) fn valid(&self) -> bool {
        self.minimum.iter().zip(self.maximum).all(|(&min, max)| {
            min.is_finite() && min > 0.0 && max.is_none_or(|m| m.is_finite() && m >= min)
        })
    }

    fn fractions(&self, extent: f64) -> Option<(f64, f64)> {
        let [first, second] = self.minimum;
        if !self.valid() || !extent.is_finite() || first + second >= extent {
            return None;
        }
        let [max_first, max_second] = self.maximum;
        if let (Some(a), Some(b)) = (max_first, max_second)
            && a + b <= extent
        {
            return None;
        }
        let low = (first / extent).max(1.0 - max_second.unwrap_or(extent) / extent);
        let high = (1.0 - second / extent).min(max_first.unwrap_or(extent) / extent);
        (0.0 < low && low < high && high < 1.0).then_some((low, high))
    }

    /// Exact range used by the preview and release reducer. A point,
    /// impossible intersection or invalid geometry is not interactive.
    #[must_use]
    pub fn range(&self, axis: crate::Axis, ratio: f64, extent: f64) -> Option<SplitterRange> {
        let (low, high) = self.fractions(extent)?;
        (ratio > 0. && ratio < 1.).then_some(SplitterRange {
            axis,
            extent,
            current: ratio * extent,
            minimum: low * extent,
            maximum: high * extent,
        })
    }

    /// Resolve a logical pointer on this split's axis within its measured
    /// container. Also the availability check: an unusable range has no hitbox.
    #[must_use]
    pub fn ratio(&self, origin: f64, extent: f64, pointer: f64) -> Option<f64> {
        let (low, high) = self.fractions(extent)?;
        let ratio = (pointer - origin) / extent;
        ratio.is_finite().then(|| ratio.clamp(low, high))
    }

    pub(crate) fn target(&self, key: &ComponentKey, session: u64, sequence: u64) -> String {
        format!("{key}:resize:{}:{session}:{sequence}", self.generation)
    }
}

/// Non-cloneable input session. Use [`Self::preview`] for a transient
/// indicator, then [`Self::release`] once, or drop it to cancel.
#[derive(Debug)]
pub struct SplitterDrag {
    view: ViewInstanceId,
    epoch: AttachEpoch,
    generation: u64,
    key: ComponentKey,
    binding: DockSplitterSpec,
    session: u64,
    origin: f64,
    extent: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Resize {
    pub path: DockPath,
    pub session: u64,
    pub origin: f64,
    pub extent: f64,
    pub pointer: f64,
}

impl ViewHost {
    pub(super) fn advance_splitter_session(&mut self) {
        self.splitter_session = self
            .splitter_session
            .checked_add(1)
            .expect("ViewHost splitter session exhausted");
    }

    /// Start a drag on a mounted splitter using its actual logical-pixel
    /// axis origin and length. Another press or a spec update supersedes it.
    /// Invalid geometry and passive splits are not interactive.
    pub fn begin_splitter(
        &mut self,
        generation: u64,
        key: &ComponentKey,
        binding: &DockSplitterSpec,
        origin: f64,
        extent: f64,
    ) -> Result<SplitterDrag, ViewError> {
        self.check_gen(generation)?;
        let Some(ComponentSpec::DockSplit { split, splitter }) =
            self.mounted.get(key).map(|m| &m.spec)
        else {
            return Err(invalid_input(key, "not an interactive split"));
        };
        if split.key != *key
            || splitter != binding
            || splitter.ratio(origin, extent, origin).is_none()
        {
            return Err(invalid_input(key, "invalid splitter key or bounds"));
        }
        let binding = splitter.clone();
        self.advance_splitter_session();
        Ok(SplitterDrag {
            view: self.view_id,
            epoch: self.attach_epoch,
            generation,
            key: key.clone(),
            binding,
            session: self.splitter_session,
            origin,
            extent,
        })
    }
}

impl SplitterDrag {
    /// Whether the ticket still belongs to this live host and spec.
    #[must_use]
    pub fn is_current(&self, host: &ViewHost) -> bool {
        self.view == host.view_id
            && self.epoch == host.attach_epoch
            && self.generation == host.generation
            && self.session == host.splitter_session
            && host.spec().is_some()
    }

    /// Temporary first-pane fraction, with no action, receipt or model mutation.
    #[must_use]
    pub fn preview(&self, pointer: f64) -> Option<f64> {
        self.binding.ratio(self.origin, self.extent, pointer)
    }

    /// Consume the ticket on pointer-up and emit one ordinary, receipt-routed
    /// action. A different host, superseded press or stale mount emits nothing.
    pub fn release(self, host: &mut ViewHost, pointer: f64) -> Result<CommandId, ViewError> {
        host.check_gen(self.generation)?;
        if !self.is_current(host) || self.preview(pointer).is_none() {
            return Err(invalid_input(
                &self.key,
                "stale or invalid splitter release",
            ));
        }
        let params = Resize {
            path: self.binding.path.clone(),
            session: self.session,
            origin: self.origin,
            extent: self.extent,
            pointer,
        };
        let sequence = host
            .action_sequence
            .checked_add(1)
            .ok_or_else(|| invalid_input(&self.key, "exhausted action sequence"))?;
        let target = self.binding.target(&self.key, self.session, sequence);
        let intent = host.action_intent(
            &self.key,
            target,
            SPLITTER_RESIZE_ACTION,
            Some(
                serde_json::to_value(params)
                    .map_err(|_| invalid_input(&self.key, "invalid geometry"))?,
            ),
        );
        Ok(host.emit_intent(&self.key.0, intent))
    }
}
