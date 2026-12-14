//! C2.2 replay of one complete, unmodified left gesture. No live capture.
//! Reject the entire trace before sending anything if it escaped the surface,
//! lost capture, changed generation or could leave the child holding a button.
use crate::dock_routing::Route;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Geometry {
    pub(crate) display: (i32, i32),
    pub(crate) container: (i32, i32),
    pub(crate) editor_origin: (i32, i32),
    pub(crate) editor: (i32, i32),
    pub(crate) dpi: [u32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Down,
    Move,
    Up,
    Lost,
}

#[derive(Clone, Debug)]
pub(crate) struct Sample {
    pub(crate) route: Route,
    pub(crate) action: Action,
    pub(crate) client: (i32, i32),
    pub(crate) buttons: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) action: Action,
    pub(crate) surface: (i32, i32),
    pub(crate) child: (i32, i32),
}

// Full-client stretch: convert dimensionless position between measured
// client grids. Each extent already incorporates its window's DPI. The
// runner maps one wire unit to one container-client pixel. Applying a
// DPI multiplier again would double-scale the coordinates.
fn axis(pos: i32, source: i32, target: i32, origin: i32, child: i32) -> Option<(i32, i32)> {
    if !(0..source).contains(&pos) || target <= 0 {
        return None;
    }
    let pixel = i32::try_from(i64::from(pos) * i64::from(target) / i64::from(source)).ok()?;
    let local = pixel.checked_sub(origin)?;
    ((0..child).contains(&local) && i16::try_from(local).is_ok()).then_some((pixel, local))
}

pub(crate) fn plan(
    active: &Route,
    g: Geometry,
    trace: &[Sample],
    drag: bool,
) -> Result<Vec<Step>, &'static str> {
    if g.dpi.contains(&0) {
        return Err("unknown DPI");
    }
    let mut steps = Vec::new();
    let mut held = false;
    let mut done = false;
    for s in trace {
        if !active.accepts(&s.route) {
            return Err("stale gesture");
        }
        match s.action {
            Action::Lost if held => return Err("capture lost"),
            Action::Lost => continue,
            Action::Move if !held => continue,
            Action::Down if !held && !done => held = true,
            Action::Up if held => {
                held = false;
                done = true;
            }
            Action::Move => {}
            _ => return Err("unbalanced gesture"),
        }
        if s.buttons != u32::from(held) {
            return Err("unexpected button or modifier");
        }
        let (x, cx) = axis(
            s.client.0,
            g.display.0,
            g.container.0,
            g.editor_origin.0,
            g.editor.0,
        )
        .ok_or("outside x")?;
        let (y, cy) = axis(
            s.client.1,
            g.display.1,
            g.container.1,
            g.editor_origin.1,
            g.editor.1,
        )
        .ok_or("outside y")?;
        steps.push(Step {
            action: s.action,
            surface: (x, y),
            child: (cx, cy),
        });
        if steps.len() > 64 {
            return Err("trace too long");
        }
    }
    if !done || held {
        return Err("missing release");
    }
    let moved = steps
        .iter()
        .any(|s| s.action == Action::Move && s.child != steps[0].child);
    if (!drag && steps.first().map(|s| s.child) != steps.last().map(|s| s.child)) || moved != drag {
        return Err("unexpected click/drag shape");
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_plugin_core::PluginHandle;
    fn fixture() -> (Route, Geometry, Vec<Sample>) {
        let r = Route::begin(PluginHandle::new(1, 0), 12);
        let g = Geometry {
            display: (1200, 900),
            container: (800, 600),
            editor_origin: (10, 20),
            editor: (790, 580),
            dpi: [144, 96, 96],
        };
        let t = [
            (Action::Move, (0, 0), 0),
            (Action::Down, (600, 450), 1),
            (Action::Move, (1199, 899), 1),
            (Action::Up, (1199, 899), 0),
        ]
        .map(|(action, client, buttons)| Sample {
            route: r.clone(),
            action,
            client,
            buttons,
        })
        .to_vec();
        (r, g, t)
    }

    #[test]
    fn scaled_drag_and_click_use_measured_editor_origin_without_double_scaling() {
        let (r, g, mut trace) = fixture();
        let p = plan(&r, g, &trace, true).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].surface, (400, 300));
        assert_eq!(p[0].child, (390, 280));
        assert_eq!(p[2].child, (789, 579));
        trace.remove(2);
        trace[2].client = trace[1].client;
        assert_eq!(plan(&r, g, &trace, false).unwrap().len(), 2);
    }

    #[test]
    fn partial_or_stale_trace_never_reaches_the_wire() {
        let (r, g, mut trace) = fixture();
        for point in [(-1, 0), (0, -1), (1200, 540), (600, 900), (0, 0)] {
            trace[2].client = point;
            assert!(plan(&r, g, &trace, true).is_err());
        }
        trace[2].action = Action::Lost;
        assert_eq!(plan(&r, g, &trace, true), Err("capture lost"));
        assert_eq!(plan(&r, g, &trace[..2], false), Err("missing release"));
        assert_eq!(
            plan(
                &r,
                Geometry {
                    dpi: [96, 0, 144],
                    ..g
                },
                &trace,
                true
            ),
            Err("unknown DPI")
        );
        r.retire();
        assert_eq!(plan(&r, g, &trace, true), Err("stale gesture"));
    }
}
