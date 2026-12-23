//! Join-token verification against the shared fixture vectors, plus the stateful checks
//! (replay, JWKS swap) the vectors cannot express.

mod common;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use common::*;
use connect_auth::{AuthError, JoinClaims, Jwks, Verifier};
use serde_json::Value;

fn vectors_file() -> Value {
    serde_json::from_str(&std::fs::read_to_string(vectors_path()).expect("read join-tokens.json"))
        .expect("join-tokens.json")
}

fn fixture_jwks() -> Jwks {
    Jwks::from_json(fixture_jwks_json().as_bytes()).expect("fixture jwks")
}

fn verifier() -> Verifier {
    Verifier::new(fixture_jwks(), ISS)
}

fn ok_claims() -> JoinClaims {
    JoinClaims {
        sub: SUB.into(),
        show: SHOW.into(),
        org: ORG.into(),
        name: NAME.into(),
        iat: T,
        exp: T + 120,
        jti: JTI.into(),
    }
}

fn outcome(r: &Result<JoinClaims, AuthError>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(e) => e.name().into(),
    }
}

/// Verifies one named vector with a fresh verifier (JWKS taken from the vectors file itself).
fn check(name: &str) {
    let file = vectors_file();
    let jwks = Jwks::from_json(file["jwks"].to_string().as_bytes()).expect("vectors jwks");
    let mut verifier = Verifier::new(jwks, file["iss"].as_str().unwrap());
    let vector = file["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("no vector {name}"));
    let token = vector["token"].as_str().unwrap();
    let now_s = vector["now_s"].as_u64().unwrap();
    let expect = vector["expect"].as_str().unwrap();
    let got = verifier.verify(token, now_s);
    assert_eq!(outcome(&got), expect, "vector {name}: {got:?}");
    if let Ok(c) = got {
        assert_eq!(c.iat + 120, c.exp);
        let mut want = ok_claims();
        if name == "name_40_multibyte" {
            want.name = "\u{e9}".repeat(40);
        }
        assert_eq!(c, want, "vector {name} claims");
    }
}

macro_rules! vector_tests {
    ($($name:ident),* $(,)?) => {
        $( #[test] fn $name() { check(stringify!($name)); } )*
        const VECTOR_TESTS: &[&str] = &[$(stringify!($name)),*];
    };
}

vector_tests!(
    valid,
    expiry_boundary_last_second,
    iat_future_boundary,
    signature_high_s,
    name_40_multibyte,
    unknown_claim_ignored,
    expired,
    expired_long_ago,
    iat_in_future,
    iat_future_boundary_plus_one,
    lifetime_over_120,
    lifetime_one_hour,
    exp_equals_iat,
    exp_before_iat,
    iat_float,
    iat_exponent,
    iat_negative,
    exp_string,
    exp_missing,
    iat_missing,
    exp_above_safe_integer,
    wrong_aud,
    aud_array,
    aud_missing,
    aud_case,
    wrong_iss,
    iss_trailing_slash,
    iss_missing,
    iss_not_string,
    wrong_typ,
    typ_platform_access_token,
    typ_case,
    typ_missing,
    alg_none,
    alg_none_unsigned,
    alg_hs256,
    alg_es384,
    alg_lowercase,
    alg_missing,
    unknown_kid,
    kid_missing,
    kid_not_string,
    header_crit,
    header_jwk_embedded,
    header_jku,
    header_duplicate_alg,
    header_not_object,
    bad_signature,
    signature_other_key,
    payload_tampered,
    signature_der,
    signature_63_bytes,
    signature_65_bytes,
    signature_zero,
    signature_non_canonical_base64,
    name_over_40,
    name_empty,
    name_untrimmed,
    name_control_char,
    name_bidi_override,
    name_missing,
    sub_wrong_prefix,
    sub_bad_chars,
    sub_missing,
    show_wrong_prefix,
    show_missing,
    org_wrong_prefix,
    org_missing,
    jti_short,
    jti_long,
    jti_non_canonical,
    jti_number,
    jti_missing,
    payload_duplicate_aud,
    payload_not_object,
    payload_invalid_utf8,
    payload_bom,
    two_segments,
    four_segments,
    empty_token,
    padded_segment,
    standard_base64_alphabet,
    header_non_canonical_base64,
    whitespace,
    too_long,
);

#[test]
fn every_vector_has_a_test() {
    let file = vectors_file();
    let in_file: BTreeSet<String> = file["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap().to_owned())
        .collect();
    let tested: BTreeSet<String> = VECTOR_TESTS.iter().map(|s| s.to_string()).collect();
    assert_eq!(in_file, tested);
}

#[test]
fn every_error_variant_appears_in_the_vectors_except_replayed() {
    let file = vectors_file();
    let seen: BTreeSet<String> = file["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["expect"].as_str().unwrap().to_owned())
        .collect();
    for e in AuthError::ALL {
        if matches!(e, AuthError::Replayed | AuthError::JwksUnavailable) {
            continue;
        }
        assert!(seen.contains(e.name()), "no vector expects {}", e.name());
    }
}

#[test]
fn valid_token_verifies_once_then_replayed() {
    let mut v = verifier();
    let token = valid_token(T, JTI);
    assert_eq!(v.verify(&token, NOW), Ok(ok_claims()));
    assert_eq!(v.verify(&token, NOW), Err(AuthError::Replayed));
    assert_eq!(v.verify(&token, NOW + 30), Err(AuthError::Replayed));
    // A different token with the same jti (re-signed, different name) is the same join.
    let mut c = claim_members(T, T + 120);
    set(&mut c, "name", q("Someone else"));
    let other = token_with(&fixture_key(), KID, &c);
    assert_eq!(v.verify(&other, NOW), Err(AuthError::Replayed));
    // A high-S twin of the first token carries the same jti.
    let parts: Vec<&str> = token.split('.').collect();
    let file = vectors_file();
    let high_s = file["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "signature_high_s")
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(high_s.starts_with(&format!("{}.{}.", parts[0], parts[1])));
    assert_eq!(v.verify(&high_s, NOW), Err(AuthError::Replayed));
    // A fresh jti is a fresh join.
    let fresh = valid_token(T, "EBESExQVFhcYGRobHB0eHw");
    assert!(v.verify(&fresh, NOW).is_ok());
}

#[test]
fn rejected_tokens_are_not_remembered() {
    let mut v = verifier();
    // Right jti, wrong audience: must not burn the jti for the real token.
    let mut c = claim_members(T, T + 120);
    set(&mut c, "aud", q("connect-worker"));
    let bad = token_with(&fixture_key(), KID, &c);
    assert_eq!(v.verify(&bad, NOW), Err(AuthError::BadAud));
    // Forged signature with the right jti.
    let forged = token_with(&other_key(3), KID, &claim_members(T, T + 120));
    assert_eq!(v.verify(&forged, NOW), Err(AuthError::BadSignature));
    assert_eq!(v.remembered(), 0);
    assert_eq!(v.verify(&valid_token(T, JTI), NOW), Ok(ok_claims()));
    assert_eq!(v.remembered(), 1);
}

#[test]
fn replay_set_forgets_after_exp() {
    let mut v = verifier();
    let t0 = Instant::now();
    let token = valid_token(T, JTI);
    assert!(v.verify_at(&token, NOW, t0).is_ok());
    assert_eq!(v.remembered(), 1);
    // Held for as long as the token could pass the expiry check (exp + 60 s skew).
    let last_ok_s = T + 120 + 59;
    let held = Duration::from_secs(last_ok_s - NOW);
    assert_eq!(
        v.verify_at(&token, last_ok_s, t0 + held),
        Err(AuthError::Replayed)
    );
    assert_eq!(v.remembered(), 1);
    // Once the token can no longer verify, the jti is dropped and the token reads as expired.
    let gone_s = T + 120 + 60;
    let gone = t0 + Duration::from_secs(gone_s - NOW);
    assert_eq!(v.verify_at(&token, gone_s, gone), Err(AuthError::Expired));
    assert_eq!(v.remembered(), 0);
}

#[test]
fn replay_set_survives_wall_clock_stepping_back() {
    let mut v = verifier();
    let t0 = Instant::now();
    let token = valid_token(T, JTI);
    assert!(v.verify_at(&token, NOW, t0).is_ok());
    // Wall clock jumps an hour ahead (purge time for the wall clock), monotonic time barely moves.
    let other = valid_token(T + 3600, "EBESExQVFhcYGRobHB0eHw");
    assert!(
        v.verify_at(&other, T + 3600 + 1, t0 + Duration::from_secs(1))
            .is_ok()
    );
    // Wall clock steps back: the first token is inside its window again, and still single use.
    assert_eq!(
        v.verify_at(&token, NOW + 1, t0 + Duration::from_secs(2)),
        Err(AuthError::Replayed)
    );
}

#[test]
fn jwks_swap_keeps_working_for_new_kid() {
    let mut v = verifier();
    assert!(v.verify(&valid_token(T, JTI), NOW).is_ok());

    // Rotation: publish the new key alongside the old one, then retire the old one.
    let new_key = other_key(42);
    let both = jwks_json(&[
        public_jwk(&fixture_key(), KID),
        public_jwk(&new_key, "connect-test-2"),
    ]);
    v.set_jwks(Jwks::from_json(both.as_bytes()).unwrap());
    let mut c = claim_members(T, T + 120);
    set(&mut c, "jti", q("EBESExQVFhcYGRobHB0eHw"));
    let new_token = token_with(&new_key, "connect-test-2", &c);
    assert!(v.verify(&new_token, NOW).is_ok());
    let mut c2 = claim_members(T, T + 120);
    set(&mut c2, "jti", q("ICEiIyQlJicoKSorLC0uLw"));
    assert!(v.verify(&token_with(&fixture_key(), KID, &c2), NOW).is_ok());

    let only_new = jwks_json(&[public_jwk(&new_key, "connect-test-2")]);
    v.set_jwks(Jwks::from_json(only_new.as_bytes()).unwrap());
    let mut c3 = claim_members(T, T + 120);
    set(&mut c3, "jti", q("MDEyMzQ1Njc4OTo7PD0-Pw"));
    assert_eq!(
        v.verify(&token_with(&fixture_key(), KID, &c3), NOW),
        Err(AuthError::UnknownKid)
    );
    let mut c4 = claim_members(T, T + 120);
    set(&mut c4, "jti", q("QEFCQ0RFRkdISUpLTE1OTw"));
    assert!(
        v.verify(&token_with(&new_key, "connect-test-2", &c4), NOW)
            .is_ok()
    );

    // The swap kept the replay set.
    assert_eq!(v.verify(&new_token, NOW), Err(AuthError::Replayed));
    assert_eq!(v.remembered(), 4);
}

#[test]
fn name_over_40_chars_is_bad_claims() {
    let mut v = verifier();
    let mut c = claim_members(T, T + 120);
    set(&mut c, "name", q(&"n".repeat(41)));
    assert_eq!(
        v.verify(&token_with(&fixture_key(), KID, &c), NOW),
        Err(AuthError::BadClaims)
    );
    let mut c = claim_members(T, T + 120);
    set(&mut c, "name", q(&"n".repeat(40)));
    assert!(v.verify(&token_with(&fixture_key(), KID, &c), NOW).is_ok());
}

#[test]
fn issuer_is_the_one_configured() {
    let mut v = Verifier::new(fixture_jwks(), "https://box.local");
    assert_eq!(v.verify(&valid_token(T, JTI), NOW), Err(AuthError::BadIss));
}

#[test]
fn key_with_same_kid_twice_is_unknown_kid() {
    let jwks = jwks_json(&[
        public_jwk(&fixture_key(), KID),
        public_jwk(&other_key(5), KID),
    ]);
    let mut v = Verifier::new(Jwks::from_json(jwks.as_bytes()).unwrap(), ISS);
    assert_eq!(
        v.verify(&valid_token(T, JTI), NOW),
        Err(AuthError::UnknownKid)
    );
}

#[test]
fn extreme_now_does_not_overflow() {
    let mut v = verifier();
    assert_eq!(
        v.verify(&valid_token(T, JTI), u64::MAX),
        Err(AuthError::Expired)
    );
    assert_eq!(
        v.verify(&valid_token(T, JTI), 0),
        Err(AuthError::IatInFuture)
    );
}
