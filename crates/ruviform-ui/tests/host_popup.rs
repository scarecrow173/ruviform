use ruviform_ui::{
    HostPopupAnchor, HostPopupSpec, LogicalRect, LogicalSize, PhysicalRect, PopupAnchorPoint,
    PopupAnchorVisibility, PopupGravity, PopupOffset, PopupPlacementError, PopupPlacementFrame,
    WindowId, place_host_popup,
};

fn rect(x: f64, y: f64, width: f64, height: f64) -> LogicalRect {
    LogicalRect {
        x,
        y,
        width,
        height,
    }
}

fn frame(x: i32, y: i32, width: u32, height: u32, scale_factor: f64) -> PopupPlacementFrame {
    PopupPlacementFrame {
        owner_physical_rect: PhysicalRect {
            x,
            y,
            width,
            height,
        },
        scale_factor,
    }
}

fn window_spec() -> HostPopupSpec {
    HostPopupSpec::menu(
        HostPopupAnchor::WindowRect {
            window: WindowId::new(1).unwrap(),
            rect: rect(10.0, 20.0, 100.0, 30.0),
        },
        LogicalSize::new(200, 100),
    )
}

#[test]
fn dropdown_places_at_bottom_left_in_physical_pixels() {
    let placement = place_host_popup(
        &window_spec(),
        frame(100, 200, 800, 600, 1.0),
        rect(10.0, 20.0, 100.0, 30.0),
        None,
    )
    .unwrap();
    assert_eq!(
        placement.physical_rect,
        PhysicalRect {
            x: 110,
            y: 250,
            width: 200,
            height: 100,
        }
    );
    assert_eq!(placement.logical_rect, rect(110.0, 250.0, 200.0, 100.0));
    assert_eq!(placement.anchor_visibility, PopupAnchorVisibility::Visible);
}

#[test]
fn scale_factor_converts_anchor_and_size_without_drift() {
    let placement = place_host_popup(
        &window_spec(),
        frame(150, 300, 1200, 900, 1.5),
        rect(10.0, 20.0, 100.0, 30.0),
        None,
    )
    .unwrap();
    assert_eq!(
        placement.physical_rect,
        PhysicalRect {
            x: 165,
            y: 375,
            width: 300,
            height: 150,
        }
    );
    assert_eq!(placement.logical_rect, rect(110.0, 250.0, 200.0, 100.0));
}

#[test]
fn offset_is_applied_after_anchor_resolution() {
    let mut spec = window_spec();
    spec.offset = PopupOffset { x: 4.0, y: 6.0 };
    let placement = place_host_popup(
        &spec,
        frame(100, 200, 800, 600, 1.0),
        rect(10.0, 20.0, 100.0, 30.0),
        None,
    )
    .unwrap();
    assert_eq!(placement.physical_rect.x, 114);
    assert_eq!(placement.physical_rect.y, 256);
    assert_eq!(placement.logical_rect.x, 114.0);
    assert_eq!(placement.logical_rect.y, 256.0);
}

#[test]
fn clip_reports_partial_and_full_anchor_visibility() {
    let partial = place_host_popup(
        &window_spec(),
        frame(100, 200, 800, 600, 1.0),
        rect(10.0, 20.0, 100.0, 30.0),
        Some(rect(0.0, 0.0, 60.0, 600.0)),
    )
    .unwrap();
    assert_eq!(
        partial.anchor_visibility,
        PopupAnchorVisibility::PartiallyClipped
    );
    let full = place_host_popup(
        &window_spec(),
        frame(100, 200, 800, 600, 1.0),
        rect(10.0, 20.0, 100.0, 30.0),
        Some(rect(500.0, 0.0, 20.0, 20.0)),
    )
    .unwrap();
    assert_eq!(full.anchor_visibility, PopupAnchorVisibility::FullyClipped);
}

#[test]
fn gravity_centers_edge_aligned_popups() {
    let mut spec = window_spec();
    spec.anchor_point = PopupAnchorPoint::Bottom;
    spec.gravity = PopupGravity::Bottom;
    let placement = place_host_popup(
        &spec,
        frame(100, 200, 800, 600, 1.0),
        rect(10.0, 20.0, 100.0, 30.0),
        None,
    )
    .unwrap();
    // Anchor bottom center is x=160; half of the 200-wide popup is
    // subtracted because the bottom edge anchor is horizontally centered.
    assert_eq!(placement.physical_rect.x, 60);
    assert_eq!(placement.physical_rect.y, 250);
}

#[test]
fn invalid_input_is_typed() {
    assert_eq!(
        place_host_popup(
            &window_spec(),
            frame(0, 0, 800, 600, 0.0),
            rect(0.0, 0.0, 10.0, 10.0),
            None,
        ),
        Err(PopupPlacementError::InvalidScale)
    );
    let mut spec = window_spec();
    spec.size = LogicalSize::new(0, 10);
    assert_eq!(
        place_host_popup(
            &spec,
            frame(0, 0, 800, 600, 1.0),
            rect(0.0, 0.0, 10.0, 10.0),
            None,
        ),
        Err(PopupPlacementError::InvalidGeometry)
    );
}

#[test]
fn zero_width_point_anchor_is_visible_inside_clip() {
    let mut spec = window_spec();
    spec.anchor_point = PopupAnchorPoint::TopLeft;
    spec.gravity = PopupGravity::BottomRight;
    let point_anchor = rect(10.0, 20.0, 0.0, 0.0);
    let visible = place_host_popup(
        &spec,
        frame(100, 200, 800, 600, 1.0),
        point_anchor,
        Some(rect(0.0, 0.0, 20.0, 30.0)),
    )
    .unwrap();
    assert_eq!(visible.anchor_visibility, PopupAnchorVisibility::Visible);
    let hidden = place_host_popup(
        &spec,
        frame(100, 200, 800, 600, 1.0),
        point_anchor,
        Some(rect(20.0, 0.0, 20.0, 30.0)),
    )
    .unwrap();
    assert_eq!(
        hidden.anchor_visibility,
        PopupAnchorVisibility::FullyClipped
    );
}
