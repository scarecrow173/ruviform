use ruviform_ui_theme::{
    ThemeResolver, TokenDocument,
    view_roles::{RoleKind, RoleStatus, inspect_view_theme},
};
use serde_json::{Value, json};

const EXPECTED: [&str; 17] = [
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

fn fixture() -> Value {
    let mut v = json!({"$extensions":{"dev.ruviform.dtcg-profile":{
        "profile":"rvf-dtcg-profile.v1","layer":"primitive","id":"base","modes":["light","dark"]
    }},"custom":{"ink":{"$type":"color","$value":"#123456","$extensions":{"dev.ruviform.modes":{"dark":"#010203"}}}}});
    for (i, key) in EXPECTED.iter().enumerate().rev() {
        let (group, name) = key.split_once('.').unwrap();
        v[group][name] = if i < 15 {
            json!({"$type":"color","$value":"{custom.ink}"})
        } else {
            json!({"$type":"dimension","$value":{"value":8,"unit":"px"}})
        };
    }
    v
}

fn report(v: &Value) -> ruviform_ui_theme::view_roles::ViewThemeReport {
    let doc = TokenDocument::from_json(&v.to_string()).unwrap();
    inspect_view_theme(&ThemeResolver::resolve(&[doc], "dark").unwrap())
}

#[test]
fn roles_are_stable_and_partial_themes_remain_usable() {
    let full = report(&fixture());
    assert!(full.is_complete());
    for (i, row) in full.rows.iter().enumerate() {
        assert_eq!(row.role.key(), EXPECTED[i]);
        assert_eq!(
            row.role.expected(),
            if i < 15 {
                RoleKind::Color
            } else {
                RoleKind::Length
            }
        );
        let (group, name) = EXPECTED[i].split_once('.').unwrap();
        let mut v = fixture();
        v[group].as_object_mut().unwrap().remove(name);
        let partial = report(&v);
        assert!(!partial.is_complete());
        let mut expected = full.clone();
        expected.rows[i].status = RoleStatus::Missing;
        assert_eq!(partial, expected);
    }
    let mut custom = fixture();
    for key in ["surface", "text", "accent", "state", "control", "viz"] {
        custom.as_object_mut().unwrap().remove(key);
    }
    let partial = report(&custom);
    assert!(
        partial.rows[..15]
            .iter()
            .all(|r| r.status == RoleStatus::Missing)
    );
    assert!(
        partial.rows[15..]
            .iter()
            .all(|r| r.status == RoleStatus::Bound)
    );

    let mut v = fixture();
    v["surface"]["bg"] = json!({"$type":"number","$value":1});
    v["space"]["sm"] = json!({"$type":"color","$value":"#111111"});
    let mut expected = full;
    expected.rows[0].status = RoleStatus::WrongType { actual: "number" };
    expected.rows[15].status = RoleStatus::WrongType { actual: "color" };
    assert!(!expected.is_complete());
    assert_eq!(report(&v), expected);
}
