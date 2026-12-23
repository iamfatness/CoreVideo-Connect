//! Join-token fixture vectors: `tests/fixtures/join-tokens.json` at the repo root.
//!
//! The vectors are built here from the test-only key in `tests/fixtures/connect-test-key.jwk.json`.
//! Signatures are deterministic (RFC 6979), so the build is reproducible. Regenerate after changing
//! a vector:
//!
//! ```sh
//! cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures
//! ```
//!
//! `fixtures_are_current` fails whenever the committed file differs from what this builds.

mod common;

use common::*;
use p256::ecdsa::Signature;
use serde_json::{Value, json};

struct Vector {
    name: &'static str,
    description: &'static str,
    token: String,
    now_s: u64,
    /// "ok" or the exact `AuthError` variant name.
    expect: &'static str,
}

fn v(
    name: &'static str,
    description: &'static str,
    token: String,
    now_s: u64,
    expect: &'static str,
) -> Vector {
    Vector {
        name,
        description,
        token,
        now_s,
        expect,
    }
}

/// Token with the standard header and claims after `edit`.
fn claims_token(edit: impl FnOnce(&mut Vec<(&'static str, String)>)) -> String {
    let mut c = claim_members(T, T + 120);
    edit(&mut c);
    token_with(&fixture_key(), KID, &c)
}

/// Token with the standard claims and the header after `edit`, correctly signed.
fn header_token(edit: impl FnOnce(&mut Vec<(&'static str, String)>)) -> String {
    let mut h = header_members();
    edit(&mut h);
    sign_bytes(
        &fixture_key(),
        obj(&h).as_bytes(),
        obj(&claim_members(T, T + 120)).as_bytes(),
    )
}

fn std_header() -> String {
    obj(&header_members())
}

fn std_payload() -> String {
    obj(&claim_members(T, T + 120))
}

/// Standard header and payload with a replaced signature segment.
fn with_signature_segment(seg: &str) -> String {
    format!(
        "{}.{}.{seg}",
        b64(std_header().as_bytes()),
        b64(std_payload().as_bytes())
    )
}

fn signature_bytes() -> Signature {
    let input = format!(
        "{}.{}",
        b64(std_header().as_bytes()),
        b64(std_payload().as_bytes())
    );
    sign_raw(&fixture_key(), input.as_bytes())
}

fn high_s(sig: Signature) -> Signature {
    let low = sig.normalize_s().unwrap_or(sig);
    let (r, s) = low.split_scalars();
    Signature::from_scalars(r, -s).expect("high-s signature")
}

pub fn build_vectors() -> Value {
    let valid = valid_token(T, JTI);
    let parts: Vec<&str> = valid.split('.').collect();

    let mut vs = vec![
        // --- accepted ---
        v(
            "valid",
            "Well-formed join token, 120 s life, checked 10 s after issue.",
            valid.clone(),
            NOW,
            "ok",
        ),
        v(
            "expiry_boundary_last_second",
            "exp = now - 59: still inside the 60 s skew.",
            valid.clone(),
            T + 120 + 59,
            "ok",
        ),
        v(
            "iat_future_boundary",
            "iat = now + 60: the most clock skew allowed.",
            valid.clone(),
            T - 60,
            "ok",
        ),
        v(
            "signature_high_s",
            "Same token with s replaced by n - s. ECDSA accepts both (WebCrypto signers emit either); replay is stopped by jti, not signature bytes.",
            {
                let sig = high_s(signature_bytes());
                with_signature_segment(&b64(&sig.to_bytes()))
            },
            NOW,
            "ok",
        ),
        v(
            "name_40_multibyte",
            "Name of exactly 40 characters (80 UTF-8 bytes).",
            claims_token(|c| set(c, "name", q(&"\u{e9}".repeat(40)))),
            NOW,
            "ok",
        ),
        v(
            "unknown_claim_ignored",
            "Extra payload claim the verifier does not read.",
            claims_token(|c| set(c, "nonce", q("x"))),
            NOW,
            "ok",
        ),
        // --- time ---
        v(
            "expired",
            "exp = now - 60.",
            valid.clone(),
            T + 120 + 60,
            "Expired",
        ),
        v(
            "expired_long_ago",
            "Checked an hour after expiry.",
            valid.clone(),
            T + 3600,
            "Expired",
        ),
        v(
            "iat_in_future",
            "iat 2 minutes after now.",
            valid.clone(),
            T - 120,
            "IatInFuture",
        ),
        v(
            "iat_future_boundary_plus_one",
            "iat = now + 61.",
            valid.clone(),
            T - 61,
            "IatInFuture",
        ),
        v(
            "lifetime_over_120",
            "exp - iat = 121.",
            claims_token(|c| set(c, "exp", (T + 121).to_string())),
            NOW,
            "BadClaims",
        ),
        v(
            "lifetime_one_hour",
            "exp - iat = 3600 (a platform access-token life).",
            claims_token(|c| set(c, "exp", (T + 3600).to_string())),
            NOW,
            "BadClaims",
        ),
        v(
            "exp_equals_iat",
            "Zero lifetime.",
            claims_token(|c| set(c, "exp", T.to_string())),
            T,
            "BadClaims",
        ),
        v(
            "exp_before_iat",
            "exp earlier than iat.",
            claims_token(|c| set(c, "exp", (T - 1).to_string())),
            T,
            "BadClaims",
        ),
        v(
            "iat_float",
            "iat written as a JSON float.",
            claims_token(|c| set(c, "iat", format!("{T}.0"))),
            NOW,
            "BadClaims",
        ),
        v(
            "iat_exponent",
            "iat written with an exponent.",
            claims_token(|c| set(c, "iat", "1.8e9".into())),
            NOW,
            "BadClaims",
        ),
        v(
            "iat_negative",
            "Negative iat.",
            claims_token(|c| set(c, "iat", "-1".into())),
            NOW,
            "BadClaims",
        ),
        v(
            "exp_string",
            "exp as a string.",
            claims_token(|c| set(c, "exp", q(&(T + 120).to_string()))),
            NOW,
            "BadClaims",
        ),
        v(
            "exp_missing",
            "No exp.",
            claims_token(|c| remove(c, "exp")),
            NOW,
            "BadClaims",
        ),
        v(
            "iat_missing",
            "No iat.",
            claims_token(|c| remove(c, "iat")),
            NOW,
            "BadClaims",
        ),
        v(
            "exp_above_safe_integer",
            "iat and exp above 2^53 - 1.",
            {
                let big: u64 = 9_007_199_254_740_993;
                claims_token(|c| {
                    set(c, "iat", big.to_string());
                    set(c, "exp", (big + 60).to_string());
                })
            },
            NOW,
            "BadClaims",
        ),
        // --- audience and issuer ---
        v(
            "wrong_aud",
            "aud for another service.",
            claims_token(|c| set(c, "aud", q("connect-worker"))),
            NOW,
            "BadAud",
        ),
        v(
            "aud_array",
            "aud as an array holding the right value: the contract is a single string.",
            claims_token(|c| set(c, "aud", "[\"connect-node\"]".into())),
            NOW,
            "BadAud",
        ),
        v(
            "aud_missing",
            "No aud.",
            claims_token(|c| remove(c, "aud")),
            NOW,
            "BadAud",
        ),
        v(
            "aud_case",
            "aud differs in case.",
            claims_token(|c| set(c, "aud", q("Connect-Node"))),
            NOW,
            "BadAud",
        ),
        v(
            "wrong_iss",
            "Platform issuer instead of Connect.",
            claims_token(|c| set(c, "iss", q("https://manage.corevideo.io"))),
            NOW,
            "BadIss",
        ),
        v(
            "iss_trailing_slash",
            "Issuer with a trailing slash.",
            claims_token(|c| set(c, "iss", q("https://connect.corevideo.io/"))),
            NOW,
            "BadIss",
        ),
        v(
            "iss_missing",
            "No iss.",
            claims_token(|c| remove(c, "iss")),
            NOW,
            "BadIss",
        ),
        v(
            "iss_not_string",
            "iss as an array.",
            claims_token(|c| set(c, "iss", "[\"https://connect.corevideo.io\"]".into())),
            NOW,
            "BadIss",
        ),
        // --- header ---
        v(
            "wrong_typ",
            "typ JWT.",
            header_token(|h| set(h, "typ", q("JWT"))),
            NOW,
            "WrongType",
        ),
        v(
            "typ_platform_access_token",
            "typ of a platform access token.",
            header_token(|h| set(h, "typ", q("at+jwt"))),
            NOW,
            "WrongType",
        ),
        v(
            "typ_case",
            "typ in upper case.",
            header_token(|h| set(h, "typ", q("CJ+JWT"))),
            NOW,
            "WrongType",
        ),
        v(
            "typ_missing",
            "No typ.",
            header_token(|h| remove(h, "typ")),
            NOW,
            "WrongType",
        ),
        v(
            "alg_none",
            "alg none, with a valid ES256 signature segment present.",
            header_token(|h| set(h, "alg", q("none"))),
            NOW,
            "BadAlg",
        ),
        v(
            "alg_none_unsigned",
            "alg none with an empty signature segment.",
            format!(
                "{}.{}.",
                b64(obj(&[("alg", q("none")), ("typ", q(TYP)), ("kid", q(KID))]).as_bytes()),
                parts[1]
            ),
            NOW,
            "Malformed",
        ),
        v(
            "alg_hs256",
            "alg HS256 (key confusion), signature valid as ES256.",
            header_token(|h| set(h, "alg", q("HS256"))),
            NOW,
            "BadAlg",
        ),
        v(
            "alg_es384",
            "alg ES384.",
            header_token(|h| set(h, "alg", q("ES384"))),
            NOW,
            "BadAlg",
        ),
        v(
            "alg_lowercase",
            "alg es256.",
            header_token(|h| set(h, "alg", q("es256"))),
            NOW,
            "BadAlg",
        ),
        v(
            "alg_missing",
            "No alg.",
            header_token(|h| remove(h, "alg")),
            NOW,
            "BadAlg",
        ),
        v(
            "unknown_kid",
            "kid not in the JWKS.",
            header_token(|h| set(h, "kid", q("connect-test-9"))),
            NOW,
            "UnknownKid",
        ),
        v(
            "kid_missing",
            "No kid.",
            header_token(|h| remove(h, "kid")),
            NOW,
            "UnknownKid",
        ),
        v(
            "kid_not_string",
            "kid as a number.",
            header_token(|h| set(h, "kid", "1".into())),
            NOW,
            "UnknownKid",
        ),
        v(
            "header_crit",
            "Extra crit header member.",
            header_token(|h| set(h, "crit", "[\"exp\"]".into())),
            NOW,
            "Malformed",
        ),
        v(
            "header_jwk_embedded",
            "Header carries its own key (must never be trusted).",
            header_token(|h| set(h, "jwk", public_jwk(&other_key(7), KID).to_string())),
            NOW,
            "Malformed",
        ),
        v(
            "header_jku",
            "Header points at a key URL.",
            header_token(|h| set(h, "jku", q("https://attacker.example/jwks.json"))),
            NOW,
            "Malformed",
        ),
        v(
            "header_duplicate_alg",
            "alg twice; parsers disagree on which wins.",
            header_token(|h| h.insert(0, ("alg", q("none")))),
            NOW,
            "Malformed",
        ),
        v(
            "header_not_object",
            "Header is a JSON array.",
            sign_bytes(&fixture_key(), b"[\"ES256\"]", std_payload().as_bytes()),
            NOW,
            "Malformed",
        ),
        // --- signature ---
        v(
            "bad_signature",
            "Signature with one bit flipped.",
            {
                let mut sig = signature_bytes().to_bytes().to_vec();
                sig[10] ^= 0x01;
                with_signature_segment(&b64(&sig))
            },
            NOW,
            "BadSignature",
        ),
        v(
            "signature_other_key",
            "Signed by a key that is not in the JWKS, kid of the real key.",
            token_with(&other_key(7), KID, &claim_members(T, T + 120)),
            NOW,
            "BadSignature",
        ),
        v(
            "payload_tampered",
            "Payload changed after signing (name).",
            {
                let mut c = claim_members(T, T + 120);
                set(&mut c, "name", q("Director"));
                format!("{}.{}.{}", parts[0], b64(obj(&c).as_bytes()), parts[2])
            },
            NOW,
            "BadSignature",
        ),
        v(
            "signature_der",
            "Signature as ASN.1 DER instead of r||s.",
            with_signature_segment(&b64(signature_bytes().to_der().as_bytes())),
            NOW,
            "BadSignature",
        ),
        v(
            "signature_63_bytes",
            "Signature one byte short.",
            with_signature_segment(&b64(&signature_bytes().to_bytes()[..63])),
            NOW,
            "BadSignature",
        ),
        v(
            "signature_65_bytes",
            "Signature one byte long.",
            {
                let mut sig = signature_bytes().to_bytes().to_vec();
                sig.push(0);
                with_signature_segment(&b64(&sig))
            },
            NOW,
            "BadSignature",
        ),
        v(
            "signature_zero",
            "r = s = 0.",
            with_signature_segment(&b64(&[0u8; 64])),
            NOW,
            "BadSignature",
        ),
        v(
            "signature_non_canonical_base64",
            "Signature segment with non-zero unused trailing bits.",
            {
                let seg = parts[2];
                // 64 bytes -> 86 chars; the last char carries 4 unused bits. Set the lowest one.
                let last = seg.as_bytes()[85];
                const ALPHA: &[u8] =
                    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
                let idx = ALPHA.iter().position(|&c| c == last).unwrap();
                let tweaked = ALPHA[idx | 1] as char;
                format!("{}.{}.{}{}", parts[0], parts[1], &seg[..85], tweaked)
            },
            NOW,
            "BadSignature",
        ),
        // --- claims ---
        v(
            "name_over_40",
            "Name of 41 characters.",
            claims_token(|c| set(c, "name", q(&"a".repeat(41)))),
            NOW,
            "BadClaims",
        ),
        v(
            "name_empty",
            "Empty name.",
            claims_token(|c| set(c, "name", q(""))),
            NOW,
            "BadClaims",
        ),
        v(
            "name_untrimmed",
            "Name with a trailing space.",
            claims_token(|c| set(c, "name", q("Camera 3 "))),
            NOW,
            "BadClaims",
        ),
        v(
            "name_control_char",
            "Name with a newline.",
            claims_token(|c| set(c, "name", q("Camera\n3"))),
            NOW,
            "BadClaims",
        ),
        v(
            "name_bidi_override",
            "Name with U+202E RIGHT-TO-LEFT OVERRIDE.",
            claims_token(|c| set(c, "name", q("Camera \u{202e}3"))),
            NOW,
            "BadClaims",
        ),
        v(
            "name_missing",
            "No name.",
            claims_token(|c| remove(c, "name")),
            NOW,
            "BadClaims",
        ),
        v(
            "sub_wrong_prefix",
            "sub is a platform person id.",
            claims_token(|c| set(c, "sub", q("p_abcdefghijklmnop"))),
            NOW,
            "BadClaims",
        ),
        v(
            "sub_bad_chars",
            "sub with a slash.",
            claims_token(|c| set(c, "sub", q("mb_abc/def"))),
            NOW,
            "BadClaims",
        ),
        v(
            "sub_missing",
            "No sub.",
            claims_token(|c| remove(c, "sub")),
            NOW,
            "BadClaims",
        ),
        v(
            "show_wrong_prefix",
            "show without the s_ prefix.",
            claims_token(|c| set(c, "show", q("show1"))),
            NOW,
            "BadClaims",
        ),
        v(
            "show_missing",
            "No show.",
            claims_token(|c| remove(c, "show")),
            NOW,
            "BadClaims",
        ),
        v(
            "org_wrong_prefix",
            "org without the o_ prefix.",
            claims_token(|c| set(c, "org", q("org1"))),
            NOW,
            "BadClaims",
        ),
        v(
            "org_missing",
            "No org.",
            claims_token(|c| remove(c, "org")),
            NOW,
            "BadClaims",
        ),
        v(
            "jti_short",
            "jti of 15 bytes.",
            claims_token(|c| set(c, "jti", q(&b64(&[7u8; 15])))),
            NOW,
            "BadClaims",
        ),
        v(
            "jti_long",
            "jti of 17 bytes.",
            claims_token(|c| set(c, "jti", q(&b64(&[7u8; 17])))),
            NOW,
            "BadClaims",
        ),
        v(
            "jti_non_canonical",
            "jti whose unused trailing bits are set.",
            claims_token(|c| set(c, "jti", q("AAECAwQFBgcICQoLDA0ODx"))),
            NOW,
            "BadClaims",
        ),
        v(
            "jti_number",
            "jti as a number.",
            claims_token(|c| set(c, "jti", "42".into())),
            NOW,
            "BadClaims",
        ),
        v(
            "jti_missing",
            "No jti.",
            claims_token(|c| remove(c, "jti")),
            NOW,
            "BadClaims",
        ),
        // --- framing ---
        v(
            "payload_duplicate_aud",
            "aud twice in the payload.",
            claims_token(|c| c.insert(0, ("aud", q("connect-worker")))),
            NOW,
            "Malformed",
        ),
        v(
            "payload_not_object",
            "Payload is a JSON string.",
            sign_bytes(&fixture_key(), std_header().as_bytes(), b"\"hello\""),
            NOW,
            "Malformed",
        ),
        v(
            "payload_invalid_utf8",
            "Signed payload that is not UTF-8.",
            sign_bytes(
                &fixture_key(),
                std_header().as_bytes(),
                b"{\"iss\":\"\xff\"}",
            ),
            NOW,
            "Malformed",
        ),
        v(
            "payload_bom",
            "Payload starts with a UTF-8 byte order mark.",
            sign_bytes(
                &fixture_key(),
                std_header().as_bytes(),
                [b"\xef\xbb\xbf".as_slice(), std_payload().as_bytes()]
                    .concat()
                    .as_slice(),
            ),
            NOW,
            "Malformed",
        ),
        v(
            "two_segments",
            "No signature segment.",
            format!("{}.{}", parts[0], parts[1]),
            NOW,
            "Malformed",
        ),
        v(
            "four_segments",
            "Extra segment.",
            format!("{valid}.AA"),
            NOW,
            "Malformed",
        ),
        v(
            "empty_token",
            "Empty string.",
            String::new(),
            NOW,
            "Malformed",
        ),
        v(
            "padded_segment",
            "Signature segment with = padding.",
            format!("{valid}=="),
            NOW,
            "Malformed",
        ),
        v(
            "standard_base64_alphabet",
            "Header segment using + and / (standard alphabet).",
            {
                // A header whose base64url encoding contains '-' or '_'; swap them for '+' '/'.
                let h = obj(&[
                    ("alg", q("ES256")),
                    ("typ", q(TYP)),
                    ("kid", q(KID)),
                    ("x", q("\u{3ff}\u{3ff}??>>")),
                ]);
                let seg = b64(h.as_bytes());
                assert!(seg.contains('-') || seg.contains('_'));
                format!(
                    "{}.{}.{}",
                    seg.replace('-', "+").replace('_', "/"),
                    parts[1],
                    parts[2]
                )
            },
            NOW,
            "Malformed",
        ),
        v(
            "header_non_canonical_base64",
            "Header segment with non-zero unused trailing bits.",
            {
                let seg = parts[0];
                assert!(
                    matches!(seg.len() % 4, 2 | 3),
                    "header has unused trailing bits"
                );
                const ALPHA: &[u8] =
                    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
                let last = *seg.as_bytes().last().unwrap();
                let idx = ALPHA.iter().position(|&c| c == last).unwrap();
                let tweaked = ALPHA[idx | 1] as char;
                format!(
                    "{}{}.{}.{}",
                    &seg[..seg.len() - 1],
                    tweaked,
                    parts[1],
                    parts[2]
                )
            },
            NOW,
            "Malformed",
        ),
        v(
            "whitespace",
            "Token with a trailing newline.",
            format!("{valid}\n"),
            NOW,
            "Malformed",
        ),
        v(
            "too_long",
            "Correctly signed token longer than 8192 characters.",
            claims_token(|c| set(c, "pad", q(&"x".repeat(6200)))),
            NOW,
            "Malformed",
        ),
    ];

    // Every vector's name is unique.
    let mut names: Vec<&str> = vs.iter().map(|x| x.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), vs.len(), "duplicate vector name");

    let header_seg_ok = vs
        .iter()
        .find(|x| x.name == "header_non_canonical_base64")
        .unwrap();
    assert_ne!(header_seg_ok.token, valid);
    let too_long = vs.iter().find(|x| x.name == "too_long").unwrap();
    assert!(too_long.token.len() > 8192);

    let vectors: Vec<Value> = vs
        .drain(..)
        .map(|x| {
            json!({
                "name": x.name,
                "description": x.description,
                "token": x.token,
                "now_s": x.now_s,
                "expect": x.expect,
            })
        })
        .collect();

    let jwks: Value = serde_json::from_str(&fixture_jwks_json()).unwrap();
    json!({
        "about": "CoreVideo Connect join-token vectors (test key only, never trusted in production). Each vector: verify `token` at `now_s` against `jwks` with issuer `iss`; `expect` is \"ok\" or the exact connect-auth AuthError variant name. Ok vectors decode to `ok_claims`, except name_40_multibyte whose name is 40 x U+00E9. Stateful rules the vectors cannot show: an accepted jti is refused as Replayed until exp + skew_s. Regenerate: cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures",
        "iss": ISS,
        "aud": AUD,
        "typ": TYP,
        "max_lifetime_s": 120,
        "skew_s": 60,
        "max_token_len": 8192,
        "jwks": jwks,
        "ok_claims": {
            "sub": SUB, "show": SHOW, "org": ORG, "name": NAME, "iat": T, "exp": T + 120, "jti": JTI
        },
        "vectors": vectors,
    })
}

#[test]
fn refused_test_point_is_the_fixture_key() {
    let jwk = fixture_private_jwk();
    assert_eq!(jwk["x"], connect_auth::TEST_KEY_X);
    assert_eq!(jwk["y"], connect_auth::TEST_KEY_Y);
}

#[test]
fn fixtures_are_current() {
    let built = build_vectors();
    let text = std::fs::read_to_string(vectors_path()).expect(
        "tests/fixtures/join-tokens.json missing: run the ignored regenerate_fixtures test",
    );
    let committed: Value = serde_json::from_str(&text).expect("join-tokens.json is JSON");
    assert!(
        committed == built,
        "tests/fixtures/join-tokens.json is stale: cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures"
    );
}

#[test]
#[ignore = "writes tests/fixtures/join-tokens.json"]
fn regenerate_fixtures() {
    let mut text = serde_json::to_string_pretty(&build_vectors()).unwrap();
    text.push('\n');
    std::fs::write(vectors_path(), text).unwrap();
}
