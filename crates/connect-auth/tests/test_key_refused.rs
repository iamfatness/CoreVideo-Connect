//! Without the `insecure-test-key` feature (every node build), the committed test key is never
//! trusted: a JWKS holding it has no usable key and fixture-signed tokens are `UnknownKid`.
//! Runs in the plain `cargo test -p connect-auth`; with the feature on it compiles to nothing.

#![cfg(not(feature = "insecure-test-key"))]

mod common;

use common::*;
use connect_auth::{AuthError, Jwks, Verifier};

#[test]
fn fixture_key_is_refused_without_the_feature() {
    let jwks = Jwks::from_json(fixture_jwks_json().as_bytes()).unwrap();
    assert_eq!(jwks.usable_count(), 0);
    let mut v = Verifier::new(jwks, ISS);
    assert_eq!(
        v.verify(&valid_token(T, JTI), NOW),
        Err(AuthError::UnknownKid)
    );
}

#[test]
fn fixture_key_is_refused_under_another_kid() {
    let jwks =
        Jwks::from_json(jwks_json(&[public_jwk(&fixture_key(), "prod-1")]).as_bytes()).unwrap();
    let mut v = Verifier::new(jwks, ISS);
    let token = token_with(&fixture_key(), "prod-1", &claim_members(T, T + 120));
    assert_eq!(v.verify(&token, NOW), Err(AuthError::UnknownKid));
}

#[test]
fn committed_vectors_are_all_refused_without_the_feature() {
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(vectors_path()).unwrap()).unwrap();
    let jwks = Jwks::from_json(file["jwks"].to_string().as_bytes()).unwrap();
    let mut v = Verifier::new(jwks, ISS);
    for vector in file["vectors"].as_array().unwrap() {
        let got = v.verify(
            vector["token"].as_str().unwrap(),
            vector["now_s"].as_u64().unwrap(),
        );
        assert!(
            got.is_err(),
            "{} verified without the feature",
            vector["name"]
        );
    }
}
