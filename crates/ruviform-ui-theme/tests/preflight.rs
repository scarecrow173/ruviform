use ruviform_ui_theme::{
    TokenError,
    preflight::{FindingKind as K, inspect_document_json},
};

#[test]
fn decoded_duplicates_and_irregular_shapes_are_seen_before_value_conversion() {
    for (source, want) in [
        (
            r#"{"a":{"$type":"number","$value":1,"$value":2}}"#,
            vec![("/a/$value", K::DuplicateMember)],
        ),
        (
            r#"{"a":{"b":{"$value":2},"$value":1}}"#,
            vec![("/a/b", K::MixedTokenGroup)],
        ),
        (
            r#"{"$type":"number","$value":42}"#,
            vec![("/$value", K::RootValue)],
        ),
        (
            r#"{"a.b":{"$type":"number","$value":3}}"#,
            vec![("/a.b", K::NonPortableName)],
        ),
        (
            r##"{"a":{"$ref":"#/x/$value"}}"##,
            vec![("/a/$ref", K::UnsupportedInV1)],
        ),
        (
            r#"{"a":{"\u0062":1,"b":2,"b":3},"~a/b":[{"z":null,"z":false}]}"#,
            vec![
                ("/a/b", K::DuplicateMember),
                ("/~0a~1b/0/z", K::DuplicateMember),
            ],
        ),
        (
            r#"{"$extensions":{"some.thing":{"$ref":false,"name":0,"name":1}},"$description":{"v.1":true}}"#,
            vec![("/$extensions/some.thing/name", K::DuplicateMember)],
        ),
        (
            r#"{"k{":{"$root":{},"$extends":{}},"k{":2}"#,
            vec![
                ("/k{", K::DuplicateMember),
                ("/k{", K::NonPortableName),
                ("/k{/$extends", K::UnsupportedInV1),
                ("/k{/$root", K::UnsupportedInV1),
            ],
        ),
        (
            r#"{"a":{"$type":"number","value":{"$value":1}},"b":{"value":{"$value":"{a.value}"}}}"#,
            vec![],
        ),
        (
            r#"{"space":{"$value":{"value":1.5,"unit":"px"}},"color":{"$value":{"colorSpace":"srgb","components":[0.1,0.2,0.3]}}}"#,
            vec![],
        ),
    ] {
        let out = inspect_document_json(source).unwrap();
        let got: Vec<_> = out.iter().map(|f| (f.pointer.as_str(), f.kind)).collect();
        assert_eq!(got, want);
    }
    for invalid in ["{", "{} null"] {
        assert!(matches!(
            inspect_document_json(invalid),
            Err(TokenError::MalformedJson { line: 1, .. })
        ));
    }
}
