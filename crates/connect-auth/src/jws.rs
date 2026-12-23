//! Compact JWS (RFC 7515) parsing and ES256 verification, by hand. Mirrors the platform's
//! `services/platform/src/verify/jws.ts` and `jwk.ts`: ES256 only, header exactly
//! `{alg, typ, kid}`, key chosen by `kid` from the JWKS (never from the token), strict base64url,
//! signature raw r||s (64 bytes).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::Signature;
use p256::ecdsa::signature::Verifier as _;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};

use crate::AuthError;
use crate::jwks::Jwks;

/// Longest compact JWS accepted, in bytes (join tokens are well under 1 KiB).
pub const MAX_JWS_LEN: usize = 8192;

/// Strict base64url: URL-safe alphabet only, no padding, canonical (unused trailing bits zero, so
/// each byte string has exactly one encoding). `None` on any deviation.
pub(crate) fn b64url_decode(value: &str) -> Option<Vec<u8>> {
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    // URL_SAFE_NO_PAD refuses padding and non-zero trailing bits; the re-encode check makes the
    // canonical-form rule independent of that engine configuration.
    let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
    (URL_SAFE_NO_PAD.encode(&bytes) == value).then_some(bytes)
}

/// Splits a compact JWS into its three non-empty base64url-alphabet segments.
fn split_compact(jws: &str) -> Option<[&str; 3]> {
    if jws.len() > MAX_JWS_LEN {
        return None;
    }
    let mut parts = jws.split('.');
    let out = [parts.next()?, parts.next()?, parts.next()?];
    if parts.next().is_some() {
        return None;
    }
    let segment_ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    out.iter().all(|s| segment_ok(s)).then_some(out)
}

/// A JSON object whose members are all distinct. Duplicate names are refused rather than resolved
/// (JavaScript keeps the last, other parsers the first: a token must mean one thing everywhere).
struct UniqueObject(Map<String, Value>);

impl<'de> Deserialize<'de> for UniqueObject {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = UniqueObject;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<UniqueObject, A::Error> {
                let mut out = Map::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    if out.insert(k, v).is_some() {
                        return Err(serde::de::Error::custom("duplicate member"));
                    }
                }
                Ok(UniqueObject(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// base64url -> UTF-8 (strict, no BOM) -> JSON, which must be an object with distinct members.
pub(crate) fn decode_json_object(segment: &str) -> Option<Map<String, Value>> {
    let bytes = b64url_decode(segment)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    serde_json::from_str::<UniqueObject>(text).ok().map(|o| o.0)
}

/// Verifies an ES256 compact JWS signed by a key in `jwks` with header `typ` and returns the
/// payload object. Claims are not checked here.
pub(crate) fn verify_jws(
    jws: &str,
    jwks: &Jwks,
    typ: &str,
) -> Result<Map<String, Value>, AuthError> {
    let [h, p, s] = split_compact(jws).ok_or(AuthError::Malformed)?;
    let header = decode_json_object(h).ok_or(AuthError::Malformed)?;
    if header.get("alg").and_then(Value::as_str) != Some("ES256") {
        return Err(AuthError::BadAlg);
    }
    if header.get("typ").and_then(Value::as_str) != Some(typ) {
        return Err(AuthError::WrongType);
    }
    // No other header members (no crit, jwk, jku, x5u, x5c, b64, ...): Connect never sets them.
    if header
        .keys()
        .any(|k| k != "alg" && k != "typ" && k != "kid")
    {
        return Err(AuthError::Malformed);
    }
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .ok_or(AuthError::UnknownKid)?;
    let key = jwks.key(kid)?;
    let sig = b64url_decode(s).ok_or(AuthError::BadSignature)?;
    if sig.len() != 64 {
        return Err(AuthError::BadSignature);
    }
    // from_slice refuses r or s of zero or >= n. High-S is accepted, as WebCrypto does.
    let sig = Signature::from_slice(&sig).map_err(|_| AuthError::BadSignature)?;
    let signing_input = &jws.as_bytes()[..h.len() + 1 + p.len()];
    key.verify(signing_input, &sig)
        .map_err(|_| AuthError::BadSignature)?;
    decode_json_object(p).ok_or(AuthError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64url_is_strict() {
        assert_eq!(b64url_decode(""), Some(vec![]));
        assert_eq!(b64url_decode("AA"), Some(vec![0]));
        assert_eq!(b64url_decode("AB"), None, "trailing bits");
        assert_eq!(b64url_decode("AA=="), None, "padding");
        assert_eq!(b64url_decode("A"), None, "length 1 mod 4");
        assert_eq!(b64url_decode("+/8"), None, "standard alphabet");
        assert_eq!(b64url_decode("-_8"), Some(vec![0xfb, 0xff]));
        assert_eq!(b64url_decode("AA AA"), None);
    }

    #[test]
    fn split_requires_three_non_empty_segments() {
        assert!(split_compact("a.b.c").is_some());
        assert!(split_compact("a.b.").is_none());
        assert!(split_compact(".b.c").is_none());
        assert!(split_compact("a.b").is_none());
        assert!(split_compact("a.b.c.d").is_none());
        assert!(split_compact("a.b.c=").is_none());
        assert!(split_compact(&format!("a.b.{}", "c".repeat(MAX_JWS_LEN))).is_none());
    }

    #[test]
    fn json_objects_must_have_distinct_members() {
        let enc = |s: &str| URL_SAFE_NO_PAD.encode(s);
        assert!(decode_json_object(&enc(r#"{"a":1,"b":2}"#)).is_some());
        assert!(decode_json_object(&enc(r#"{"a":1,"a":1}"#)).is_none());
        assert!(decode_json_object(&enc(r#"[1]"#)).is_none());
        assert!(decode_json_object(&enc(r#"null"#)).is_none());
        assert!(decode_json_object(&enc(r#"{"a":1} x"#)).is_none());
    }
}
