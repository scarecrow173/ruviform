//! Independent mapper oracle: keys, field order and sentinels are deliberately
//! not derived from `ViewRole` or generated palette code.
use super::*;
use ruviform_ui_theme::generated::{audiolens_dark, synvelis_dark};
use serde_json::Value;

const KEYS: [&str; 17] = [
    "surface.bg",
    "surface.raised",
    "surface.border",
    "text.primary",
    "text.dim",
    "accent.primary",
    "state.error",
    "state.disabled",
    "control.track",
    "control.fill",
    "control.thumb",
    "viz.waveform",
    "viz.waveform_rms",
    "viz.baseline",
    "viz.cursor",
    "space.sm",
    "space.md",
];

fn fields(p: &ViewPalette) -> [[f32; 4]; 17] {
    let c = |h: Hsla| {
        let Rgba { r, g, b, a } = h.into();
        [r, g, b, a]
    };
    [
        c(p.surface_bg),
        c(p.surface_raised),
        c(p.border),
        c(p.text_primary),
        c(p.text_dim),
        c(p.accent),
        c(p.error),
        c(p.disabled),
        c(p.control_track),
        c(p.control_fill),
        c(p.control_thumb),
        c(p.viz_waveform),
        c(p.viz_waveform_rms),
        c(p.viz_baseline),
        c(p.viz_cursor),
        [p.space_sm; 4],
        [p.space_md; 4],
    ]
}

fn assert_color(observed: [f32; 4], expected: [u8; 4]) {
    for (v, byte) in observed.into_iter().zip(expected) {
        assert!(
            (v - f32::from(byte) / 255.0).abs() < 1e-5,
            "{observed:?} != {expected:?}"
        );
    }
}

fn layer(id: &str) -> Value {
    json!({"$extensions":{"dev.ruviform.dtcg-profile":{
        "profile":"rvf-dtcg-profile.v1","layer":"product","id":id,"modes":["light","dark"]
    }}})
}

fn color(i: u8) -> [u8; 4] {
    [16 + i, 70 + i, 180 - i, 255]
}
fn base() -> Value {
    let mut doc = layer("base");
    for (i, key) in KEYS.iter().enumerate() {
        let (g, k) = key.split_once('.').unwrap();
        doc[g][k] = if i < 15 {
            let [r, g, b, _] = color(u8::try_from(i).unwrap());
            json!({"$type":"color","$value":format!("#{r:02x}{g:02x}{b:02x}")})
        } else {
            json!({"$type":"dimension","$value":{"value":if i==15{5}else{11},"unit":"px"}})
        };
    }
    doc
}

fn resolve(layers: &[&Value], mode: &str) -> ResolvedTheme {
    let docs: Vec<_> = layers
        .iter()
        .map(|v| TokenDocument::from_json(&v.to_string()).unwrap())
        .collect();
    ThemeResolver::resolve(&docs, mode).unwrap()
}

fn read(layers: &[&Value], mode: &str) -> [[f32; 4]; 17] {
    fields(&ViewPalette::from_theme(&resolve(layers, mode)))
}

#[test]
fn seventeen_independent_palette_projections() {
    let doc = base();
    let before = read(&[&doc], "dark");
    let fallback = fields(&ViewPalette::fallback());
    for (i, key) in KEYS.iter().enumerate() {
        let (g, k) = key.split_once('.').unwrap();
        let mut change = layer("override");
        let dimension = if i == 15 { 7.5 } else { 13.25 };
        if i < 15 {
            assert_color(before[i], color(u8::try_from(i).unwrap()));
            change[g][k] = json!({"$type":"color","$value":"#d31c7280"});
        } else {
            assert_eq!(before[i], [if i == 15 { 5.0 } else { 11.0 }; 4]);
            change[g][k] = json!({"$type":"dimension","$value":{"value":dimension,"unit":"px"}});
        }
        let after = read(&[&doc, &change], "dark");
        let delta: Vec<_> = (0..17)
            .filter(|&j| before[j].map(f32::to_bits) != after[j].map(f32::to_bits))
            .collect();
        assert_eq!(delta, [i], "field {key}");
        if i < 15 {
            assert_color(after[i], [211, 28, 114, 128]);
        } else {
            assert_eq!(after[i], [dimension; 4]);
        }

        let mut missing = doc.clone();
        missing[g].as_object_mut().unwrap().remove(k);
        let mut expected = before;
        expected[i] = fallback[i];
        assert_eq!(read(&[&missing], "dark"), expected);
        missing[g][k] = json!({"$type":"number","$value":123});
        assert_eq!(read(&[&missing], "dark"), expected);
    }

    let mut extra = layer("extra");
    extra["unused"] = json!({"$type":"number","$value":2});
    assert_eq!(read(&[&doc, &extra], "dark"), before);
    extra["ref"]["cursor"] = json!({"$type":"color","$value":"#123456","$extensions":{"dev.ruviform.modes":{"dark":"#aabbcc"}}});
    extra["viz"]["cursor"] = json!({"$type":"color","$value":"{ref.cursor}"});
    for (mode, want) in [("dark", [170, 187, 204, 255]), ("light", [18, 52, 86, 255])] {
        let mut after = read(&[&doc, &extra], mode);
        assert_color(after[14], want);
        after[14] = before[14];
        assert_eq!(after, before);
    }
}

#[test]
fn control_priority_and_generated_fixtures_match_runtime() {
    let p = ViewPalette::from_theme(&resolve(&[&base()], "dark"));
    let ComponentSpec::Fader(mut spec) = fader_spec("test") else {
        unreachable!()
    };
    assert_eq!(
        control_colors(&p, &spec, false),
        (p.control_fill, p.control_thumb)
    );
    assert_eq!(
        control_colors(&p, &spec, true),
        (p.control_fill, p.viz_cursor)
    );
    spec.visual.error = Some("error".into());
    assert_eq!(control_colors(&p, &spec, true), (p.control_fill, p.error));
    for (disabled, read_only) in [(true, false), (false, true)] {
        spec.descriptor.disabled = disabled;
        spec.descriptor.read_only = read_only;
        assert_eq!(control_colors(&p, &spec, true), (p.disabled, p.disabled));
    }
    let sv = synvelis_dark::Theme::new();
    let al = audiolens_dark::Theme::new();
    for (name, theme) in [
        ("audiolens-dark", al.resolved_theme()),
        ("synvelis-dark", sv.resolved_theme()),
    ] {
        let path = format!(
            "{}/../ruviform-ui-test/fixtures/themes/{name}.dtcg.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let got = read(&[&doc], "dark");
        assert_eq!(got, fields(&ViewPalette::from_theme(theme)));
        assert_eq!(&got[15..], &[[4.0; 4], [8.0; 4]]);
    }
}

#[test]
fn spacing_projects_from_original_units_at_each_scale() {
    let mut len = ResolvedLength {
        value: 0.625,
        unit: LengthUnit::Rem,
        rounding: Rounding::None,
    };
    for (hint, want) in [
        (Rounding::None, 10.0),
        (Rounding::Nearest, 10.4),
        (Rounding::Floor, 9.6),
        (Rounding::Ceil, 10.4),
    ] {
        len.rounding = hint;
        assert!((project_spacing(len, 16.0, 1.25).unwrap() - want).abs() < 1e-5);
        assert_eq!(project_spacing(len, 16.0, 2.0), Some(10.0));
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(project_spacing(len, bad, 2.0), None);
        assert_eq!(project_spacing(len, 16.0, bad), None);
    }
    for bad in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
        assert_eq!(
            project_spacing(ResolvedLength { value: bad, ..len }, 16.0, 2.0),
            None
        );
    }
    let px = ResolvedLength {
        unit: LengthUnit::Px,
        value: 8.0,
        ..len
    };
    assert_eq!(project_spacing(px, 0.0, 2.0), Some(8.0));
    assert_eq!(
        project_spacing(ResolvedLength { value: 0.0, ..px }, 0.0, 2.0),
        Some(0.0)
    );
    assert_eq!(
        project_spacing(ResolvedLength { value: 0.5, ..len }, 20.0, 2.0),
        Some(10.0)
    );
    let mut extra = layer("scale");
    extra["ref"]["unit"] = json!({"$type":"dimension","$value":{"value":0.625,"unit":"rem"},"$extensions":{"dev.ruviform.rounding":"nearest"}});
    extra["space"]["sm"] = json!({"$type":"dimension","$value":"{ref.unit}"});
    let theme = resolve(&[&base(), &extra], "dark").with_scale(ruviform_ui_theme::ScaleContext {
        scale_factor: 1.25,
        rem_base_px: 16.0,
    });
    let mut palette = ViewPalette::from_theme(&theme);
    assert!((palette.space_sm - 10.4).abs() < 1e-5);
    let accent = palette.accent;
    let spacing = ViewSpacing::from_theme(&theme);
    for (scale, sm, md) in [
        (1.25, 10.4, 11.0),
        (2.0, 10.0, 11.0),
        (0.0, 4.0, 8.0),
        (1.25, 10.4, 11.0),
    ] {
        spacing.apply(&mut palette, scale);
        assert!((palette.space_sm - sm).abs() < 1e-5);
        assert_eq!(palette.space_md, md);
        assert_eq!(palette.accent, accent);
    }
}
