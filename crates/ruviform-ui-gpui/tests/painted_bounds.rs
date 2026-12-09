//! Issue #1245 consumer-side painted-bounds oracle tests.
//!
//! These are external-crate tests on purpose: they resolve targets through
//! the public `GpuiDriver` API by stable component key only, with no access
//! to renderer internals or component semantics beyond constructing the
//! fixture spec.

use ruviform_ui::behavior::{AvailabilityFlags, DetachPolicy, ValueDescriptor};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    A11ySpec, AttachEpoch, ButtonSpec, CellValue, ComponentKey, ComponentSpec,
    ComponentVisualState, ControlSpec, MeterBin, MeterSpec, NativeSlotSpec, Orientation, PanelSpec,
    TabSpec, TableSelectionSpec, TableSpec, TabsSpec, ViewHost, ViewSpec, WaveformBin,
    WaveformSpec,
};
use ruviform_ui::{WindowId, WindowSpec};
use ruviform_ui_gpui::{
    GpuiObserver, PaintedComponent, PaintedComponentStatus, PaintedInputTargetError, ViewMount,
};
use serde_json::{Value, json};

fn key(name: &str) -> ComponentKey {
    ComponentKey(name.to_string())
}

fn visual() -> ComponentVisualState {
    ComponentVisualState::default()
}

fn control(name: &str, orientation: Orientation) -> ControlSpec {
    ControlSpec {
        key: key(name),
        control_id: None,
        target: Some(format!("mixer.{name}")),
        descriptor: ValueDescriptor {
            default_value: Some(0.5),
            ..ValueDescriptor::ranged(0.0, 1.0)
        },
        orientation,
        detach_policy: DetachPolicy::Cancel,
        unsupported: false,
        visual: visual(),
        a11y: A11ySpec::default(),
    }
}

fn button(name: &str) -> ComponentSpec {
    ComponentSpec::Button(ButtonSpec {
        key: key(name),
        label: name.to_string(),
        target: format!("command.{name}"),
        action: "invoke".to_string(),
        params: None,
        visual: visual(),
        a11y: A11ySpec::default(),
    })
}

fn table(name: &str, selectable: bool) -> ComponentSpec {
    ComponentSpec::Table(TableSpec {
        key: key(name),
        columns: vec!["name".to_string(), "value".to_string()],
        rows: vec![vec![
            Some(CellValue::Text("row".to_string())),
            Some(CellValue::Number(1.0)),
        ]],
        selection: selectable.then(|| TableSelectionSpec {
            target: format!("select.{name}"),
        }),
        visual: visual(),
        a11y: A11ySpec::default(),
    })
}

fn waveform(name: &str) -> ComponentSpec {
    ComponentSpec::Waveform(WaveformSpec {
        key: key(name),
        sample_rate: 48_000,
        channels: 1,
        frames: 128,
        viewport: 0..128,
        channel_bins: vec![vec![WaveformBin {
            start: 0,
            end: 128,
            min: -0.5,
            max: 0.5,
            rms: 0.25,
            count: 128,
        }]],
        visual: visual(),
        a11y: A11ySpec::default(),
    })
}

fn meter(name: &str) -> ComponentSpec {
    ComponentSpec::Meter(MeterSpec {
        key: key(name),
        channels: 1,
        channel_levels: vec![vec![MeterBin {
            start: 0,
            end: 128,
            peak: 0.5,
            rms: 0.25,
            count: 128,
        }]],
        viewport: 0..128,
        visual: visual(),
        a11y: A11ySpec::default(),
    })
}

fn native_slot(name: &str) -> ComponentSpec {
    ComponentSpec::NativeSlot(NativeSlotSpec {
        key: key(name),
        min_size: Some([64.0, 64.0]),
        visual: visual(),
        a11y: A11ySpec::default(),
    })
}

fn panel(children: Vec<ComponentSpec>) -> ViewSpec {
    ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: key("root"),
            title: None,
            children,
            visual: visual(),
            a11y: A11ySpec::default(),
        }),
    }
}

fn host_for(spec: ViewSpec, instance: u64) -> ViewHost {
    let mut host = ViewHost::new(
        ViewInstanceId::new(instance).expect("nonzero"),
        AttachEpoch::new(1),
    );
    host.mount(spec).expect("mount fixture");
    host.drain_events();
    host
}

fn mount_host(observer: &mut GpuiObserver, host: ViewHost) -> WindowId {
    let window = observer
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .expect("create view window");
    observer.settle(|_, _| {});
    window
}

fn mount_spec(observer: &mut GpuiObserver, spec: ViewSpec, instance: u64) -> WindowId {
    mount_host(observer, host_for(spec, instance))
}

fn assert_current_geometry(painted: &PaintedComponent) {
    assert!(painted.visible, "{} visible", painted.component.0);
    assert!(painted.scale_factor > 0.0);
    let bounds = painted.bounds.expect("painted bounds");
    assert!(bounds.window_logical.width > 0.0);
    assert!(bounds.window_logical.height > 0.0);
    let capture = bounds.capture_physical;
    let logical = bounds.window_logical;
    for (actual, expected) in [
        (capture.x, logical.x * painted.scale_factor),
        (capture.y, logical.y * painted.scale_factor),
        (capture.width, logical.width * painted.scale_factor),
        (capture.height, logical.height * painted.scale_factor),
    ] {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }
}

fn target_json(painted: &PaintedComponent) -> Value {
    let bounds = painted.bounds.expect("target bounds");
    json!({
        "component": painted.component.0,
        "window": painted.window.get(),
        "status": painted.status.as_str(),
        "visible": painted.visible,
        "enabled": painted.enabled,
        "scale_factor": painted.scale_factor,
        "coordinate_space": painted.coordinate_space.as_str(),
        "capture_coordinate_space": painted.capture_coordinate_space.as_str(),
        "bounds": {
            "window_logical": {
                "x": bounds.window_logical.x,
                "y": bounds.window_logical.y,
                "width": bounds.window_logical.width,
                "height": bounds.window_logical.height,
            },
            "capture_physical": {
                "x": bounds.capture_physical.x,
                "y": bounds.capture_physical.y,
                "width": bounds.capture_physical.width,
                "height": bounds.capture_physical.height,
            },
        },
    })
}

fn rf1245_evidence_path() -> Option<std::path::PathBuf> {
    let raw = std::env::var("RUVIFORM_RF1245_EVIDENCE").ok()?;
    if raw.is_empty() {
        return None;
    }
    let path = std::path::PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    })
}

fn write_positive_evidence(window: WindowId, records: &[Value]) {
    let Some(path) = rf1245_evidence_path() else {
        return;
    };
    let document = json!({
        "schema": "rf1245-painted-bounds/v1",
        "issue": 1245,
        "lane": "cargo test -p ruviform-ui-gpui --features gpui-test --test painted_bounds",
        "window": window.get(),
        "coordinate_contract": {
            "window_logical": "origin at the window client area top-left; logical pixels",
            "capture_physical": "origin at the captured client-area image top-left; physical pixels; equals window_logical * scale_factor",
            "os_screen_input": "add the physical client origin from GpuiDriver::window_geometry to window_logical * scale_factor",
            "visible": "rendered in the active tree with nonzero current-frame bounds; not an OS occlusion claim",
        },
        "records": records,
    });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("evidence directory");
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&document).expect("json"),
    )
    .unwrap_or_else(|error| panic!("write evidence {}: {error}", path.display()));
}

#[test]
fn button_and_table_resolve_machine_readable_input_targets() {
    let mut observer = GpuiObserver::new();
    let window = mount_spec(
        &mut observer,
        panel(vec![
            button("project.save"),
            table("arrangement.table", true),
        ]),
        1245,
    );

    let mut machine_records = Vec::new();
    for component in [key("project.save"), key("arrangement.table")] {
        let painted = observer
            .driver()
            .painted_input_target(window, &component)
            .expect("ready input target");
        assert_eq!(painted.status, PaintedComponentStatus::Ready);
        assert!(painted.enabled);
        assert_eq!(painted.window, window);
        assert_eq!(painted.coordinate_space.as_str(), "window_client_logical");
        assert_eq!(
            painted.capture_coordinate_space.as_str(),
            "client_physical_pixels"
        );
        assert_current_geometry(&painted);

        let machine = target_json(&painted);
        assert_eq!(machine["component"], component.0);
        assert_eq!(machine["window"], window.get());
        assert_eq!(machine["status"], "ready");
        assert_eq!(machine["coordinate_space"], "window_client_logical");
        assert_eq!(
            machine["capture_coordinate_space"],
            "client_physical_pixels"
        );
        machine_records.push(machine);
    }
    write_positive_evidence(window, &machine_records);

    let legacy = observer
        .driver()
        .component_bounds(window)
        .expect("legacy component bounds");
    for component in [key("project.save"), key("arrangement.table")] {
        let rect = legacy
            .get(&component)
            .unwrap_or_else(|| panic!("{} in legacy bounds", component.0));
        assert!(rect.width > 0.0 && rect.height > 0.0);
    }
}

#[test]
fn negative_states_are_distinct_and_fail_closed() {
    let hidden_button = button("hidden.button");
    let hidden_table = table("hidden.table", true);
    let spec = panel(vec![
        table("readonly.table", false),
        native_slot("unbound.slot"),
        ComponentSpec::Tabs(TabsSpec {
            key: key("tabs"),
            active: 1,
            tabs: vec![
                TabSpec {
                    key: key("tab.edit"),
                    title: "Edit".to_string(),
                    child: Box::new(ComponentSpec::Panel(PanelSpec {
                        key: key("edit.panel"),
                        title: None,
                        children: vec![hidden_button, hidden_table],
                        visual: visual(),
                        a11y: A11ySpec::default(),
                    })),
                },
                TabSpec {
                    key: key("tab.empty"),
                    title: "Empty".to_string(),
                    child: Box::new(ComponentSpec::Panel(PanelSpec {
                        key: key("empty.panel"),
                        title: None,
                        children: vec![],
                        visual: visual(),
                        a11y: A11ySpec::default(),
                    })),
                },
            ],
            selection: None,
            visual: visual(),
            a11y: A11ySpec::default(),
        }),
    ]);
    let mut observer = GpuiObserver::new();
    let window = mount_spec(&mut observer, spec, 1246);

    for (name, want) in [
        ("missing", PaintedComponentStatus::NotMounted),
        ("hidden.button", PaintedComponentStatus::Hidden),
        ("hidden.table", PaintedComponentStatus::Hidden),
        ("readonly.table", PaintedComponentStatus::Disabled),
        ("unbound.slot", PaintedComponentStatus::NotYetPainted),
    ] {
        let component = key(name);
        let painted = observer
            .driver()
            .painted_component(window, &component)
            .expect("painted component record");
        assert_eq!(painted.status, want, "{name}");
        let error = observer
            .driver()
            .painted_input_target(window, &component)
            .expect_err("unavailable input target");
        match error {
            PaintedInputTargetError::Component { status, .. } => assert_eq!(status, want, "{name}"),
            other => panic!("{name} target error kind: {other:?}"),
        }
    }

    let readonly = observer
        .driver()
        .painted_component(window, &key("readonly.table"))
        .expect("readonly table record");
    assert!(
        readonly.visible,
        "disabled table can still be visibly painted"
    );
    assert!(!readonly.enabled);
    assert!(readonly.bounds.is_some());
}

#[test]
fn existing_control_and_viz_bounds_stay_available() {
    let mut observer = GpuiObserver::new();
    let window = mount_spec(
        &mut observer,
        panel(vec![
            ComponentSpec::Fader(control("gain", Orientation::Vertical)),
            ComponentSpec::Seek(control("seek", Orientation::Horizontal)),
            ComponentSpec::Knob(control("tone", Orientation::Vertical)),
            waveform("waveform"),
            meter("meter"),
        ]),
        1247,
    );

    let legacy = observer
        .driver()
        .component_bounds(window)
        .expect("legacy bounds");
    let painted = observer
        .driver()
        .painted_components(window)
        .expect("painted components");
    for name in ["gain", "seek", "tone", "waveform", "meter"] {
        let component = key(name);
        let rect = legacy
            .get(&component)
            .unwrap_or_else(|| panic!("{name} legacy bounds"));
        assert!(rect.width > 0.0 && rect.height > 0.0, "{name} legacy");
        let record = painted
            .get(&component)
            .unwrap_or_else(|| panic!("{name} painted record"));
        assert!(record.visible, "{name} visible");
        assert!(record.bounds.is_some(), "{name} structured bounds");
    }
    assert_eq!(painted[&key("gain")].status, PaintedComponentStatus::Ready);
    assert_eq!(
        painted[&key("waveform")].status,
        PaintedComponentStatus::Disabled
    );
}

#[test]
fn runtime_control_availability_is_reflected_in_target_resolution() {
    let spec = panel(vec![ComponentSpec::Fader(control(
        "disabled.gain",
        Orientation::Vertical,
    ))]);
    let mut host = host_for(spec, 1248);
    host.set_availability(
        &key("disabled.gain"),
        AvailabilityFlags {
            disabled: true,
            read_only: false,
            unsupported: false,
        },
    )
    .expect("disable control");
    host.drain_events();
    let mut observer = GpuiObserver::new();
    let window = mount_host(&mut observer, host);

    let painted = observer
        .driver()
        .painted_component(window, &key("disabled.gain"))
        .expect("disabled control record");
    assert_eq!(painted.status, PaintedComponentStatus::Disabled);
    assert!(painted.visible);
    assert!(!painted.enabled);
    assert!(painted.bounds.is_some());
    assert!(
        observer
            .driver()
            .painted_input_target(window, &key("disabled.gain"))
            .expect_err("disabled target")
            .to_string()
            .contains("disabled")
    );
}

#[cfg(windows)]
#[test]
fn bound_native_slot_bounds_stay_available() {
    use ruviform_ui::{
        LogicalRect, SlotCapabilities, SlotGeometry, SlotSpec, SlotVisibility, Support,
    };

    let mut observer = GpuiObserver::new();
    let view = ViewInstanceId::new(1249).expect("nonzero");
    let mut host = ViewHost::new(view, AttachEpoch::new(1));
    host.mount(panel(vec![native_slot("editor.slot")]))
        .expect("mount native slot fixture");
    host.drain_events();
    let window = observer
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .expect("create view window");

    let surface = observer.driver().surface();
    let slot = surface
        .declare_slot(SlotSpec {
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
                clip: Support::Supported,
                ..SlotCapabilities::default()
            },
        })
        .expect("declare native slot");
    observer
        .driver_mut()
        .bind_native_slot(window, key("editor.slot"), slot)
        .expect("bind native slot");
    observer.settle(|_, _| {});

    let component = key("editor.slot");
    let rect = observer
        .driver()
        .component_bounds(window)
        .expect("legacy bounds")
        .get(&component)
        .copied()
        .expect("native slot legacy bounds");
    assert!(rect.width > 0.0 && rect.height > 0.0);
    let painted = observer
        .driver()
        .painted_input_target(window, &component)
        .expect("native slot input target");
    assert_eq!(painted.status, PaintedComponentStatus::Ready);
    assert_current_geometry(&painted);
}
