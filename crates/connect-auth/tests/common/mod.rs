//! Test-only signer and fixture helpers shared by the integration tests.
//!
//! Production code never signs; only these tests (and the fixture generator in `fixtures.rs`) do.

#![allow(dead_code)]

use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::Value;

pub const ISS: &str = "https://connect.corevideo.io";
pub const AUD: &str = "connect-node";
pub const TYP: &str = "cj+jwt";
pub const KID: &str = "connect-test-1";

/// Fixed issue time for every fixture vector (2027-01-15T08:00:00Z).
pub const T: u64 = 1_800_000_000;
/// `now_s` for vectors that are not about time.
pub const NOW: u64 = T + 10;

pub const SUB: &str = "mb_abcdefghijklmnop";
pub const SHOW: &str = "s_Qm9vdGhTaG93SWQx";
pub const ORG: &str = "o_T3JnSWRGaXh0dXJl";
pub const NAME: &str = "Camera 3";
/// 16 bytes, base64url.
pub const JTI: &str = "AAECAwQFBgcICQoLDA0ODw";

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

pub fn vectors_path() -> PathBuf {
    fixtures_dir().join("join-tokens.json")
}

pub fn key_path() -> PathBuf {
    fixtures_dir().join("connect-test-key.jwk.json")
}

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn b64_decode(s: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(s).expect("fixture base64url")
}

/// The fixture private key (test only).
pub fn fixture_private_jwk() -> Value {
    serde_json::from_str(&std::fs::read_to_string(key_path()).expect("read fixture key"))
        .expect("fixture key json")
}

pub fn fixture_key() -> SigningKey {
    let jwk = fixture_private_jwk();
    let d = b64_decode(jwk["d"].as_str().expect("d"));
    let key = SigningKey::from_slice(&d).expect("fixture d");
    // The stored public half must match the private scalar.
    let point = key.verifying_key().to_encoded_point(false);
    assert_eq!(b64(point.x().unwrap()), jwk["x"].as_str().unwrap());
    assert_eq!(b64(point.y().unwrap()), jwk["y"].as_str().unwrap());
    key
}

/// A second, deterministic key for JWKS-swap and wrong-key tests.
pub fn other_key(seed: u8) -> SigningKey {
    let mut d = [0u8; 32];
    d[31] = seed;
    d[0] = 0x11;
    SigningKey::from_slice(&d).expect("other key")
}

/// Public JWK (`kty, crv, x, y, kid, alg, use`) for `key`.
pub fn public_jwk(key: &SigningKey, kid: &str) -> Value {
    let point = key.verifying_key().to_encoded_point(false);
    serde_json::json!({
        "kty": "EC",
        "crv": "P-256",
        "x": b64(point.x().unwrap()),
        "y": b64(point.y().unwrap()),
        "kid": kid,
        "alg": "ES256",
        "use": "sig",
    })
}

pub fn jwks_json(keys: &[Value]) -> String {
    serde_json::json!({ "keys": keys }).to_string()
}

pub fn fixture_jwks_json() -> String {
    jwks_json(&[public_jwk(&fixture_key(), KID)])
}

/// Deterministic (RFC 6979) ES256 signature over `signing_input`, raw r||s.
pub fn sign_raw(key: &SigningKey, signing_input: &[u8]) -> Signature {
    key.sign(signing_input)
}

/// Compact JWS over the exact header and payload bytes given.
pub fn sign_bytes(key: &SigningKey, header: &[u8], payload: &[u8]) -> String {
    let input = format!("{}.{}", b64(header), b64(payload));
    let sig = sign_raw(key, input.as_bytes());
    format!("{input}.{}", b64(&sig.to_bytes()))
}

/// JSON string literal.
pub fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// A JSON object written member by member, in order, values as raw JSON (duplicates allowed).
pub fn obj(members: &[(&str, String)]) -> String {
    let body: Vec<String> = members
        .iter()
        .map(|(k, v)| format!("{}:{v}", q(k)))
        .collect();
    format!("{{{}}}", body.join(","))
}

pub fn header_members() -> Vec<(&'static str, String)> {
    vec![("alg", q("ES256")), ("typ", q(TYP)), ("kid", q(KID))]
}

pub fn claim_members(iat: u64, exp: u64) -> Vec<(&'static str, String)> {
    vec![
        ("iss", q(ISS)),
        ("aud", q(AUD)),
        ("sub", q(SUB)),
        ("show", q(SHOW)),
        ("org", q(ORG)),
        ("name", q(NAME)),
        ("iat", iat.to_string()),
        ("exp", exp.to_string()),
        ("jti", q(JTI)),
    ]
}

/// Replaces (or appends) member `k` in `members`.
pub fn set(members: &mut Vec<(&'static str, String)>, k: &'static str, v: String) {
    match members.iter_mut().find(|(n, _)| *n == k) {
        Some(m) => m.1 = v,
        None => members.push((k, v)),
    }
}

pub fn remove(members: &mut Vec<(&'static str, String)>, k: &str) {
    members.retain(|(n, _)| *n != k);
}

/// A correctly signed token with the standard header and the given claims.
pub fn token_with(key: &SigningKey, kid: &str, claims: &[(&str, String)]) -> String {
    let mut h = header_members();
    set(&mut h, "kid", q(kid));
    sign_bytes(key, obj(&h).as_bytes(), obj(claims).as_bytes())
}

/// The standard valid token, issued at `iat` with jti `jti`.
pub fn valid_token(iat: u64, jti: &str) -> String {
    let mut c = claim_members(iat, iat + 120);
    set(&mut c, "jti", q(jti));
    token_with(&fixture_key(), KID, &c)
}
