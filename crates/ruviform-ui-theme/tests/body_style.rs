use ruviform_ui_theme::{
    ThemeResolver, TokenDocument,
    body_style::{BodyStyle, BodyStyleError},
};
use serde_json::{Value, json};
fn resolve(body: &Value, mode: &str) -> Result<Option<BodyStyle>, BodyStyleError> {
    let json = json!({
        "$extensions":{"dev.ruviform.dtcg-profile":{"profile":"rvf-dtcg-profile.v1","layer":"product","id":"test","modes":["light","dark"]}},
        "font":{"w":{"$type":"fontWeight","$value":"semi-bold"}},
        "view":{"body":body}
    });
    let doc = TokenDocument::from_json(&json.to_string()).unwrap();
    BodyStyle::from_theme(&ThemeResolver::resolve(&[doc], mode).unwrap())
}
#[test]
fn body_requires_explicit_roles_and_checks_partial_declarations() {
    assert_eq!(resolve(&json!({}), "light"), Ok(None));
    let style = resolve(
        &json!({"weight":{"$type":"fontWeight","$value":"{font.w}"}}),
        "dark",
    )
    .unwrap()
    .unwrap();
    assert_eq!(style.weight(), Some(600));
    assert_eq!(
        (style.family(), style.size(), style.line_height()),
        (None, None, None)
    );
    for mode in ["dark", "light"] {
        for size in [12, 14] {
            let style = resolve(
                &json!({
                    "family":{"$type":"fontFamily","$value":["system-ui","Segoe UI","sans-serif"]},
                    "weight":{"$type":"fontWeight","$value":400},
                    "size":{"$type":"dimension","$value":{"value":size,"unit":"px"}},
                    "lineHeight":{"$type":"number","$value":1.5}
                }),
                mode,
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                style.family().unwrap(),
                ["system-ui", "Segoe UI", "sans-serif"]
            );
            assert_eq!(style.weight(), Some(400));
            assert_eq!(
                style.size().unwrap().value * style.line_height().unwrap(),
                if size == 12 { 18.0 } else { 21.0 }
            );
        }
    }
}
#[test]
fn body_rejection_contains_the_role_and_not_the_supplied_text() {
    use BodyStyleError as E;
    for (key, bad, want) in [
        (
            "size",
            json!({"$type":"number","$value":1}),
            E::WrongType("view.body.size"),
        ),
        (
            "size",
            json!({"$type":"dimension","$value":{"value":-2,"unit":"rem"}}),
            E::InvalidValue("view.body.size"),
        ),
        (
            "lineHeight",
            json!({"$type":"number","$value":0}),
            E::InvalidValue("view.body.lineHeight"),
        ),
        (
            "family",
            json!({"$type":"fontFamily","$value":["valid","  "]}),
            E::InvalidValue("view.body.family"),
        ),
    ] {
        let mut body = json!({"weight":{"$type":"fontWeight","$value":400}});
        body[key] = bad;
        assert_eq!(resolve(&body, "dark"), Err(want));
    }
}
