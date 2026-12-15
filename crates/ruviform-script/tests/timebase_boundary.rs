use std::collections::BTreeMap;

use ruviform_script::{
    CanonicalError, CodecError, Rational, ScriptValue, TimeDomainId, canonical_value,
    definition_digest, dematerialize, materialize,
};

fn time(den: i64) -> ScriptValue {
    ScriptValue::Time {
        domain: TimeDomainId::new("sample"),
        timebase: Rational::new(6, den),
        count: i64::MAX,
    }
}

#[test]
fn rejects_zero_denominator_on_decode() {
    let malformed = time(0);
    assert!(matches!(
        dematerialize(materialize(&malformed)),
        Err(CodecError::MalformedTag { .. })
    ));
}

#[test]
fn rejects_zero_denominator_on_commitment() {
    let malformed = time(0);
    assert!(matches!(
        canonical_value(&malformed),
        Err(CanonicalError::Unsupported { .. })
    ));
    assert!(
        definition_digest(&ScriptValue::Record(BTreeMap::from([(
            "time".into(),
            malformed
        ),])))
        .is_err()
    );
}

#[test]
fn valid_timebase_keeps_unreduced_fraction_and_exact_bytes() {
    let value = time(-4);
    let transport = materialize(&value);
    assert_eq!(dematerialize(transport.clone()).unwrap(), value);
    assert_eq!(
        canonical_value(&value).unwrap(),
        canonical_value(&transport).unwrap()
    );
    assert_eq!(
        canonical_value(&value).unwrap(),
        r#"{"$rv":"time","count":9223372036854775807,"domain":"sample","timebase":{"den":-4,"num":6}}"#,
    );
}
