//! Opt-in observation of the real fixture's existing hide/show cycle.
//! Never promotes a root, repaints GPUI or records screenshots. Only
//! counters from the bounded, owned container are returned to the runner.
use super::{
    ChildWindowFacts, EDITOR_COLOR_VISIBLE_FRACTION, PluginFormat, editor_color_fraction, osmut,
    osoccl, ospix,
};
use ospix::ScreenRect;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ATTEMPTS: u32 = 16;
const INTERVAL: Duration = Duration::from_millis(25);
const DEADLINE: Duration = Duration::from_secs(2);

pub(super) fn enabled() -> bool {
    std::env::var_os("RUVIFORM_DOCK_COMPARE_UNASSISTED").as_deref()
        == Some(std::ffi::OsStr::new("1"))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    inside: u64,
    area: u64,
    outside: u64,
}
impl Counts {
    fn accepted(&self, visible: bool) -> bool {
        self.area > 0
            && self.outside == 0
            && if visible {
                editor_color_fraction(self.inside, self.area) >= EDITOR_COLOR_VISIBLE_FRACTION
            } else {
                self.inside == 0
            }
    }
}
fn count(
    format: PluginFormat,
    outer: ScreenRect,
    inner: ScreenRect,
    rgba: &[u8],
) -> Option<Counts> {
    let width = usize::try_from(outer.width).ok()?;
    let height = usize::try_from(outer.height).ok()?;
    if width == 0 || height == 0 || width.checked_mul(height)?.checked_mul(4)? != rgba.len() {
        return None;
    }
    let left = usize::try_from(i64::from(inner.left) - i64::from(outer.left)).ok()?;
    let top = usize::try_from(i64::from(inner.top) - i64::from(outer.top)).ok()?;
    let right = left.checked_add(usize::try_from(inner.width).ok()?)?;
    let bottom = top.checked_add(usize::try_from(inner.height).ok()?)?;
    if right > width || bottom > height || left == right || top == bottom {
        return None;
    }
    let mut result = Counts {
        area: u64::from(inner.width) * u64::from(inner.height),
        ..Counts::default()
    };
    for (i, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
        if format.is_editor_color(pixel[0], pixel[1], pixel[2]) {
            if (left..right).contains(&(i % width)) && (top..bottom).contains(&(i / width)) {
                result.inside += 1;
            } else {
                result.outside += 1;
            }
        }
    }
    Some(result)
}

pub(super) struct Probe {
    format: PluginFormat,
    parent: u64,
    bounds: ScreenRect,
    original: ScreenRect,
}
impl Probe {
    pub(super) fn start(
        format: PluginFormat,
        parent: Option<u64>,
        children: &[ChildWindowFacts],
        steps: &mut Vec<Value>,
    ) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let [child] = children else {
            blocked(steps, "before", "expected one editor child");
            return None;
        };
        let found = parent.and_then(|parent| {
            Some(Self {
                format,
                parent,
                bounds: ospix::window_screen_rect(parent).ok()?,
                original: ospix::window_screen_rect(child.hwnd).ok()?,
            })
        });
        let Some(probe) = found else {
            blocked(steps, "before", "missing live parent/child bounds");
            return None;
        };
        probe.sample("before", Some(child.hwnd), steps);
        Some(probe)
    }
    pub(super) fn hidden(&self, steps: &mut Vec<Value>) {
        self.sample("hidden", None, steps);
    }
    pub(super) fn shown(&self, children: &[ChildWindowFacts], steps: &mut Vec<Value>) {
        if let [child] = children {
            self.sample("shown", Some(child.hwnd), steps);
        } else {
            blocked(steps, "shown", "expected exactly one reattached editor");
        }
    }
    fn stable(&self, child: Option<u64>, region: ScreenRect) -> bool {
        let hwnd = child.unwrap_or(self.parent);
        let facts = osoccl::probe(hwnd);
        facts.supported
            && facts.child.alive
            && facts.child_rect == Some(if child.is_some() { region } else { self.bounds })
            && facts.child.visible
            && facts.child.disabled == Some(false)
            && !facts.hits.is_empty()
            && (child.is_none() || facts.parent == Some(self.parent))
            && facts
                .root_exstyle
                .is_some_and(|s| !s.topmost() && !s.layered())
            && facts
                .hits
                .iter()
                .all(|hit| hit.window.as_ref().is_some_and(|r| r.hwnd == hwnd))
            && ospix::window_screen_rect(self.parent).ok() == Some(self.bounds)
    }
    fn sample(&self, phase: &str, child: Option<u64>, steps: &mut Vec<Value>) {
        let mut region = self.original;
        if let Some(hwnd) = child {
            // Drain only this fixture child's pending paint on its owner
            // thread, as the existing screen oracle does. No GPUI redraw.
            let _ = osmut::drain_paint(hwnd);
            let Ok(rect) = ospix::window_screen_rect(hwnd) else {
                blocked(steps, phase, "child not placed");
                return;
            };
            region = rect;
        }
        let started = Instant::now();
        let mut consecutive = 0;
        for attempt in 1..=ATTEMPTS {
            if attempt > 1 {
                std::thread::sleep(INTERVAL);
            }
            if !self.stable(child, region) {
                blocked(steps, phase, "occluded, promoted, unsupported or moved");
                return;
            }
            let Ok(frame) = ospix::capture_screen_rect(self.bounds) else {
                blocked(steps, phase, "screen read unavailable");
                return;
            };
            if frame.backend != "win32-bitblt-screen"
                || (frame.width, frame.height) != (self.bounds.width, self.bounds.height)
                || !self.stable(child, region)
            {
                blocked(steps, phase, "unstable or non-screen capture");
                return;
            }
            let Some(stats) = count(self.format, self.bounds, region, &frame.rgba) else {
                blocked(steps, phase, "invalid or out-of-parent frame");
                return;
            };
            consecutive = if stats.accepted(child.is_some()) {
                consecutive + 1
            } else {
                0
            };
            let expired = started.elapsed() >= DEADLINE;
            if consecutive >= 2 || attempt == ATTEMPTS || expired {
                steps.push(json!({
                    "step":"idle_screen",
                    "phase":phase,
                    "verdict":if consecutive>=2 && !expired{"pass"}else{"fail"},
                    "backend":frame.backend,
                    "color":self.format.editor_color_key(),
                    "area":stats.area,
                    "inside":stats.inside,
                    "outside":stats.outside,
                    "attempts":attempt,
                    "consecutive":consecutive
                }));
                return;
            }
        }
    }
}
fn blocked(steps: &mut Vec<Value>, phase: &str, reason: &str) {
    steps.push(json!({"step":"idle_screen","phase":phase,"verdict":"not_run","reason":reason}));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_color_does_not_accept_a_stale_rectangle_or_spill() {
        let parent = ScreenRect {
            left: -100,
            top: -10,
            width: 4,
            height: 2,
        };
        let child = ScreenRect {
            left: -99,
            top: -10,
            width: 2,
            height: 2,
        };
        for (format, color) in [
            (PluginFormat::Vst3, [0, 255, 0, 255]),
            (PluginFormat::Clap, [0, 0, 255, 255]),
        ] {
            let mut pixels = [0; 32];
            assert!(
                count(format, parent, child, &pixels)
                    .unwrap()
                    .accepted(false)
            );
            for pixel in [1, 2] {
                pixels[pixel * 4..pixel * 4 + 4].copy_from_slice(&color);
            }
            let visible = count(format, parent, child, &pixels).unwrap();
            assert_eq!(
                visible,
                Counts {
                    inside: 2,
                    area: 4,
                    outside: 0
                }
            );
            assert!(visible.accepted(true));
            assert!(!visible.accepted(false));
            pixels[..4].copy_from_slice(&color);
            let leaked = count(format, parent, child, &pixels).unwrap();
            assert!(!leaked.accepted(true));
            assert!(!leaked.accepted(false));
            assert_eq!(leaked.outside, 1);
            assert!(count(format, parent, child, &pixels[..31]).is_none());
            assert!(
                count(
                    format,
                    parent,
                    ScreenRect {
                        left: -101,
                        ..child
                    },
                    &pixels
                )
                .is_none()
            );
        }
    }
}
