//! Connect's published signing keys (`GET https://connect.corevideo.io/.well-known/jwks.json`).
//!
//! Mirrors the platform's `keyFor` and `p256PublicJwk`: a key is found by `kid` only, exactly one
//! entry may carry that `kid`, and that entry must be a P-256 public key (`kty: "EC"`,
//! `crv: "P-256"`, canonical 32-byte `x` and `y` on the curve) whose `alg` and `use`, when present,
//! are `ES256` and `sig`. Other entries are only rejected when looked up, so one bad entry in a
//! rotation does not take the whole set down. A set holding any private key (`d`) is refused
//! outright: it means the signing key has been published.
//!
//! The committed test key (`tests/fixtures/connect-test-key.jwk.json`, public point
//! [`TEST_KEY_X`], [`TEST_KEY_Y`]) is refused whatever its `kid`, unless the crate is built with
//! the `insecure-test-key` feature, which only test builds enable. Its private half is public, so
//! a node that trusted it would admit anyone.

use std::time::Duration;

use p256::ecdsa::VerifyingKey;
use serde_json::Value;

use crate::AuthError;
use crate::jws::b64url_decode;

/// Most keys a JWKS may hold.
pub const MAX_KEYS: usize = 32;
/// Largest JWKS body `fetch_jwks` reads, bytes.
pub const MAX_JWKS_BYTES: usize = 64 * 1024;
/// Whole-request timeout for `fetch_jwks`.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// `x` of the committed test key (kid `connect-test-1`). Never trusted without `insecure-test-key`.
pub const TEST_KEY_X: &str = "ua5yCrP6PglOVRFHaZHG_tmk_kfWfv-bhWS3EgzYOo0";
/// `y` of the committed test key.
pub const TEST_KEY_Y: &str = "C_IO01P6gnmvFoacIetMgRKiDl4mdHhR0CHY_3lKHWg";

/// Whether `x` is the committed test key's and test keys are not allowed in this build.
///
/// Matches on `x` alone: the negated point `(x, p - y)` has private key `n - d`, which anyone can
/// compute from the committed `d`, so both points sharing that `x` are refused. `TEST_KEY_Y` only
/// pins which key this is.
fn is_refused_test_key(x: &[u8]) -> bool {
    if cfg!(feature = "insecure-test-key") {
        return false;
    }
    b64url_decode(TEST_KEY_X).is_some_and(|tx| tx == x)
}

#[derive(Clone, Debug)]
struct Entry {
    kid: String,
    /// `None` when the entry is not a usable ES256 P-256 public key.
    key: Option<VerifyingKey>,
}

/// A parsed JWKS. Build it with [`Jwks::from_json`] or [`fetch_jwks`].
#[derive(Clone, Debug)]
pub struct Jwks {
    entries: Vec<Entry>,
}

/// A canonical base64url P-256 coordinate (32 bytes, 43 characters).
fn coordinate(v: Option<&Value>) -> Option<Vec<u8>> {
    let s = v?.as_str()?;
    if s.len() != 43 {
        return None;
    }
    b64url_decode(s).filter(|b| b.len() == 32)
}

fn usable_key(o: &serde_json::Map<String, Value>) -> Option<VerifyingKey> {
    if o.get("kty")?.as_str()? != "EC" || o.get("crv")?.as_str()? != "P-256" {
        return None;
    }
    if o.get("alg").is_some_and(|a| a.as_str() != Some("ES256")) {
        return None;
    }
    if o.get("use").is_some_and(|u| u.as_str() != Some("sig")) {
        return None;
    }
    let x = coordinate(o.get("x"))?;
    let y = coordinate(o.get("y"))?;
    if is_refused_test_key(&x) {
        return None;
    }
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    // Refuses points not on the curve and the identity.
    VerifyingKey::from_sec1_bytes(&sec1).ok()
}

impl Jwks {
    /// Parses `{"keys": [...]}`. `Malformed` when the body is not that shape, holds more than
    /// [`MAX_KEYS`] entries, has a non-object entry, or any entry carries a private key `d`.
    pub fn from_json(bytes: &[u8]) -> Result<Jwks, AuthError> {
        let v: Value = serde_json::from_slice(bytes).map_err(|_| AuthError::Malformed)?;
        let keys = v
            .as_object()
            .and_then(|o| o.get("keys"))
            .and_then(Value::as_array)
            .ok_or(AuthError::Malformed)?;
        if keys.len() > MAX_KEYS {
            return Err(AuthError::Malformed);
        }
        let mut entries = Vec::with_capacity(keys.len());
        for k in keys {
            let o = k.as_object().ok_or(AuthError::Malformed)?;
            if o.contains_key("d") {
                return Err(AuthError::Malformed);
            }
            // An entry with no string kid can never be selected.
            let Some(kid) = o.get("kid").and_then(Value::as_str) else {
                continue;
            };
            entries.push(Entry {
                kid: kid.to_owned(),
                key: usable_key(o),
            });
        }
        Ok(Jwks { entries })
    }

    /// The key for `kid`: exactly one entry with that kid, and it must be usable.
    pub(crate) fn key(&self, kid: &str) -> Result<&VerifyingKey, AuthError> {
        let mut matches = self.entries.iter().filter(|e| e.kid == kid);
        match (matches.next(), matches.next()) {
            (Some(Entry { key: Some(k), .. }), None) => Ok(k),
            _ => Err(AuthError::UnknownKid),
        }
    }

    /// How many entries are usable ES256 keys. A JWKS refresh must keep the old set (not call
    /// [`crate::Verifier::set_jwks`]) when the new one has none: an empty or all-bad answer from
    /// the issuer would otherwise refuse every join.
    pub fn usable_count(&self) -> usize {
        self.entries.iter().filter(|e| e.key.is_some()).count()
    }

    /// Every `kid` in the set, usable or not (for logs).
    pub fn kids(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.kid.as_str())
    }
}

/// Whether `url` may be fetched: `https` only, and never with credentials in the URL. With the
/// `insecure-loopback-http` feature (local dev and tests, never a node build) plain `http` to a
/// loopback address is also allowed.
fn allowed_url(url: &str) -> Option<reqwest::Url> {
    let u = reqwest::Url::parse(url).ok()?;
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    #[cfg(feature = "insecure-loopback-http")]
    {
        let loopback = match u.host()? {
            url::Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
            url::Host::Ipv4(a) => a.is_loopback(),
            url::Host::Ipv6(a) => a.is_loopback(),
        };
        if u.scheme() == "http" && loopback {
            return Some(u);
        }
    }
    (u.scheme() == "https").then_some(u)
}

/// Without the feature the client refuses any non-https request outright; with it, the URL policy
/// in [`allowed_url`] has already decided.
fn https_only(url: &reqwest::Url) -> bool {
    cfg!(not(feature = "insecure-loopback-http")) || url.scheme() == "https"
}

/// Fetches and parses a JWKS. `JwksUnavailable` for a refused URL, a transport error, a non-200
/// answer (redirects are not followed) or a body over [`MAX_JWKS_BYTES`]; `Malformed` for a body
/// that is not a JWKS.
pub async fn fetch_jwks(url: &str) -> Result<Jwks, AuthError> {
    let url = allowed_url(url).ok_or(AuthError::JwksUnavailable)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(FETCH_TIMEOUT)
        .https_only(https_only(&url))
        // Straight to the issuer: no HTTP(S)_PROXY from the environment in the trust path.
        .no_proxy()
        .build()
        .map_err(|_| AuthError::JwksUnavailable)?;
    let mut res = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| AuthError::JwksUnavailable)?;
    if res.status() != reqwest::StatusCode::OK {
        return Err(AuthError::JwksUnavailable);
    }
    if res
        .content_length()
        .is_some_and(|n| n > MAX_JWKS_BYTES as u64)
    {
        return Err(AuthError::JwksUnavailable);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| AuthError::JwksUnavailable)? {
        if body.len() + chunk.len() > MAX_JWKS_BYTES {
            return Err(AuthError::JwksUnavailable);
        }
        body.extend_from_slice(&chunk);
    }
    Jwks::from_json(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The P-256 base point G: a valid public key that is not the test key.
    const X: &str = "axfR8uEsQkf4vOblY6RA8ncDfYEt6zOg9KE5RdiYwpY";
    const Y: &str = "T-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU";

    fn jwks(keys: &str) -> Result<Jwks, AuthError> {
        Jwks::from_json(format!(r#"{{"keys":[{keys}]}}"#).as_bytes())
    }

    fn key(extra: &str) -> String {
        format!(r#"{{"kty":"EC","crv":"P-256","x":"{X}","y":"{Y}","kid":"k1"{extra}}}"#)
    }

    #[test]
    fn parses_a_p256_key() {
        let j = jwks(&key(r#","alg":"ES256","use":"sig""#)).unwrap();
        assert!(j.key("k1").is_ok());
        assert_eq!(j.key("k2").err(), Some(AuthError::UnknownKid));
        assert_eq!(j.kids().collect::<Vec<_>>(), ["k1"]);
        // alg and use are optional.
        assert!(jwks(&key("")).unwrap().key("k1").is_ok());
    }

    #[test]
    fn unusable_entries_are_unknown_kid() {
        for extra in [
            r#","alg":"ES384""#,
            r#","alg":"HS256""#,
            r#","use":"enc""#,
            r#","alg":1"#,
        ] {
            assert_eq!(
                jwks(&key(extra)).unwrap().key("k1").err(),
                Some(AuthError::UnknownKid),
                "{extra}"
            );
        }
        let wrong = [
            key("").replace(r#""kty":"EC""#, r#""kty":"RSA""#),
            key("").replace("P-256", "P-384"),
            key("").replace(X, &X[..42]),
            // Off the curve: y changed.
            key("").replace(Y, "T-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfY"),
            // Non-canonical coordinate (trailing bits set).
            key("").replace(X, "axfR8uEsQkf4vOblY6RA8ncDfYEt6zOg9KE5RdiYwpZ"),
            // Identity / zero point.
            key("")
                .replace(X, &"A".repeat(43))
                .replace(Y, &"A".repeat(43)),
        ];
        for k in wrong {
            assert_eq!(
                jwks(&k).unwrap().key("k1").err(),
                Some(AuthError::UnknownKid),
                "{k}"
            );
        }
    }

    #[test]
    fn one_bad_entry_does_not_hide_the_others() {
        let other = key("").replace("k1", "k2").replace("P-256", "P-521");
        let j = jwks(&format!("{},{other}", key(""))).unwrap();
        assert!(j.key("k1").is_ok());
        assert_eq!(j.key("k2").err(), Some(AuthError::UnknownKid));
    }

    #[test]
    fn duplicate_kid_is_unknown() {
        let j = jwks(&format!("{},{}", key(""), key(""))).unwrap();
        assert_eq!(j.key("k1").err(), Some(AuthError::UnknownKid));
    }

    #[test]
    fn private_key_anywhere_refuses_the_set() {
        let private = key(r#","d":"AAAA""#).replace("k1", "k2");
        assert_eq!(
            jwks(&format!("{},{private}", key(""))).err(),
            Some(AuthError::Malformed)
        );
    }

    #[test]
    fn shape_errors_are_malformed() {
        for body in [
            "",
            "[]",
            "{}",
            r#"{"keys":{}}"#,
            r#"{"keys":[1]}"#,
            r#"{"keys":["k"]}"#,
        ] {
            assert_eq!(
                Jwks::from_json(body.as_bytes()).err(),
                Some(AuthError::Malformed),
                "{body}"
            );
        }
        let many = vec![key(""); MAX_KEYS + 1].join(",");
        assert_eq!(jwks(&many).err(), Some(AuthError::Malformed));
        // No kid: skipped, not an error.
        let no_kid = key("").replace(r#","kid":"k1""#, "");
        assert_eq!(jwks(&no_kid).unwrap().kids().count(), 0);
    }

    #[test]
    fn url_policy() {
        assert!(allowed_url("https://connect.corevideo.io/.well-known/jwks.json").is_some());
        // Loopback http is allowed only with the dev feature; a node build refuses it.
        for url in [
            "http://localhost:8787/.well-known/jwks.json",
            "http://127.0.0.1:8787/jwks.json",
            "http://[::1]:8787/jwks.json",
        ] {
            assert_eq!(
                allowed_url(url).is_some(),
                cfg!(feature = "insecure-loopback-http"),
                "{url}"
            );
        }
        assert!(allowed_url("http://connect.corevideo.io/jwks.json").is_none());
        assert!(allowed_url("http://localhost.attacker.example/jwks.json").is_none());
        assert!(allowed_url("http://10.0.0.1/jwks.json").is_none());
        assert!(allowed_url("https://a:b@connect.corevideo.io/jwks.json").is_none());
        assert!(allowed_url("file:///etc/passwd").is_none());
        assert!(allowed_url("jwks.json").is_none());
    }

    #[test]
    fn usable_count_counts_only_usable_keys() {
        assert_eq!(jwks(&key("")).unwrap().usable_count(), 1);
        assert_eq!(
            Jwks::from_json(br#"{"keys":[]}"#).unwrap().usable_count(),
            0
        );
        let bad = key("").replace("P-256", "P-384");
        assert_eq!(jwks(&bad).unwrap().usable_count(), 0);
        let two = format!("{},{}", key(""), bad.replace("k1", "k2"));
        assert_eq!(jwks(&two).unwrap().usable_count(), 1);
    }

    fn test_key_jwks(kid: &str) -> Jwks {
        let k = format!(
            r#"{{"kty":"EC","crv":"P-256","x":"{TEST_KEY_X}","y":"{TEST_KEY_Y}","kid":"{kid}"}}"#
        );
        jwks(&k).unwrap()
    }

    #[cfg(not(feature = "insecure-test-key"))]
    #[test]
    fn test_key_is_refused_under_any_kid() {
        for kid in ["connect-test-1", "prod-2027-01"] {
            let j = test_key_jwks(kid);
            assert_eq!(j.key(kid).err(), Some(AuthError::UnknownKid), "{kid}");
            assert_eq!(j.usable_count(), 0);
        }
    }

    #[cfg(feature = "insecure-test-key")]
    #[test]
    fn test_key_is_allowed_with_the_feature() {
        assert!(
            test_key_jwks("connect-test-1")
                .key("connect-test-1")
                .is_ok()
        );
    }
}
