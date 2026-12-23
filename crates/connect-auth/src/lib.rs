//! CoreVideo Connect join-token verification.
//!
//! Every mixer node uses [`Verifier`] to decide who may join a show. A join token is a compact JWS
//! issued by the Connect Worker:
//!
//! - header exactly `{"alg": "ES256", "typ": "cj+jwt", "kid": <Connect JWKS kid>}`;
//! - claims `iss` (the configured issuer, `https://connect.corevideo.io` in production),
//!   `aud = "connect-node"`, `sub` (MemberId), `show`, `org`, `name`, `iat`, `exp <= iat + 120`,
//!   `jti` (128-bit random, base64url);
//! - single use per node: an accepted `jti` is refused as [`AuthError::Replayed`] until the token
//!   could no longer verify anyway.
//!
//! The checks mirror the platform's reference verifier (`cvp-platform-core`
//! `services/platform/src/verify/jws.ts`, `jwk.ts`, `accessToken.ts`) and are stricter in places:
//! duplicate JSON members are refused, NumericDates must be JSON integers, the lifetime cap is
//! 120 s with no skew allowance, `aud` must be the single string `connect-node`, and `jti`, `name`
//! and the ids have exact shapes. No code path in this crate signs.
//!
//! # Fixtures
//!
//! `tests/fixtures/join-tokens.json` (repo root) holds signed vectors shared with the Worker's
//! signer tests, made with the test-only key `tests/fixtures/connect-test-key.jwk.json`.
//! Regenerate them with
//! `cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures`.

mod jwks;
mod jws;
mod replay;

use std::time::Instant;

use connect_proto::{MemberId, ShowId};
use serde::Serialize;
use serde_json::{Map, Value};

pub use jwks::{FETCH_TIMEOUT, Jwks, MAX_JWKS_BYTES, MAX_KEYS, TEST_KEY_X, TEST_KEY_Y, fetch_jwks};
pub use jws::MAX_JWS_LEN;

/// Production issuer of join tokens.
pub const CONNECT_ISS: &str = "https://connect.corevideo.io";
/// The only audience a node accepts.
pub const JOIN_AUD: &str = "connect-node";
/// The only JWS `typ` a node accepts.
pub const JOIN_TYP: &str = "cj+jwt";
/// Longest token life (`exp - iat`), seconds.
pub const MAX_LIFETIME_S: u64 = 120;
/// Clock skew allowed on `exp` and `iat`, seconds.
pub const SKEW_S: u64 = 60;
/// Longest display name, in Unicode scalar values.
pub const MAX_NAME_CHARS: usize = 40;
/// Longest `sub`, `show` or `org`, bytes.
pub const MAX_ID_LEN: usize = 64;
/// Largest NumericDate accepted (JavaScript's `Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Why a token was refused. Fixture vectors name these variants exactly (see [`AuthError::name`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum AuthError {
    /// Not a compact JWS this verifier can read: framing, base64url, JSON, size, or an
    /// unexpected header member.
    #[error("malformed token")]
    Malformed,
    /// Header `alg` is not `ES256`.
    #[error("algorithm is not ES256")]
    BadAlg,
    /// Header `typ` is not `cj+jwt`.
    #[error("token type is not cj+jwt")]
    WrongType,
    /// No single usable key in the JWKS for the header `kid`.
    #[error("unknown key id")]
    UnknownKid,
    /// The signature does not verify under the key.
    #[error("bad signature")]
    BadSignature,
    /// `exp <= now - 60`.
    #[error("token expired")]
    Expired,
    /// `iat > now + 60`.
    #[error("token issued in the future")]
    IatInFuture,
    /// `iss` is not the configured issuer.
    #[error("wrong issuer")]
    BadIss,
    /// `aud` is not the string `connect-node`.
    #[error("wrong audience")]
    BadAud,
    /// A claim is missing or out of shape, or the lifetime exceeds 120 s.
    #[error("bad claims")]
    BadClaims,
    /// This node already admitted a token with this `jti`.
    #[error("token already used")]
    Replayed,
    /// The JWKS could not be fetched (URL refused, transport, status, size).
    #[error("JWKS unavailable")]
    JwksUnavailable,
}

impl AuthError {
    /// Every variant, in declaration order.
    pub const ALL: [AuthError; 12] = [
        AuthError::Malformed,
        AuthError::BadAlg,
        AuthError::WrongType,
        AuthError::UnknownKid,
        AuthError::BadSignature,
        AuthError::Expired,
        AuthError::IatInFuture,
        AuthError::BadIss,
        AuthError::BadAud,
        AuthError::BadClaims,
        AuthError::Replayed,
        AuthError::JwksUnavailable,
    ];

    /// The variant name, as fixture vectors write it in `expect`.
    pub fn name(&self) -> &'static str {
        match self {
            AuthError::Malformed => "Malformed",
            AuthError::BadAlg => "BadAlg",
            AuthError::WrongType => "WrongType",
            AuthError::UnknownKid => "UnknownKid",
            AuthError::BadSignature => "BadSignature",
            AuthError::Expired => "Expired",
            AuthError::IatInFuture => "IatInFuture",
            AuthError::BadIss => "BadIss",
            AuthError::BadAud => "BadAud",
            AuthError::BadClaims => "BadClaims",
            AuthError::Replayed => "Replayed",
            AuthError::JwksUnavailable => "JwksUnavailable",
        }
    }
}

/// The verified claims of a join token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JoinClaims {
    pub sub: MemberId,
    pub show: ShowId,
    pub org: String,
    pub name: String,
    pub iat: u64,
    pub exp: u64,
    pub jti: String,
}

/// NumericDate as Connect writes it: a JSON integer in `0..=2^53-1` (no fraction, no exponent).
fn seconds(v: Option<&Value>) -> Option<u64> {
    v?.as_u64().filter(|&n| n <= MAX_SAFE_INTEGER)
}

/// `prefix` followed by 1+ base64url-alphabet characters, at most [`MAX_ID_LEN`] bytes in all.
fn id(v: Option<&Value>, prefix: &str) -> Option<String> {
    let s = v?.as_str()?;
    let rest = s.strip_prefix(prefix)?;
    let ok = s.len() <= MAX_ID_LEN
        && !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| s.to_owned())
}

/// Bidirectional embedding, override and isolate controls (they reorder a roster line).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

/// 1..=40 characters, already trimmed, no control or bidi-control characters.
fn display_name(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    let n = s.chars().count();
    let ok = (1..=MAX_NAME_CHARS).contains(&n)
        && s.trim() == s
        && !s.chars().any(|c| c.is_control() || is_bidi_control(c));
    ok.then(|| s.to_owned())
}

/// Exactly 128 bits, canonical base64url (22 characters).
fn jti(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    (s.len() == 22 && jws::b64url_decode(s).is_some_and(|b| b.len() == 16)).then(|| s.to_owned())
}

/// Claim checks, in the platform verifier's order (issuer, lifetime, expiry, issue time, claim
/// shapes), with the audience after the issuer.
fn check_claims(c: &Map<String, Value>, iss: &str, now_s: u64) -> Result<JoinClaims, AuthError> {
    if c.get("iss").and_then(Value::as_str) != Some(iss) {
        return Err(AuthError::BadIss);
    }
    if c.get("aud").and_then(Value::as_str) != Some(JOIN_AUD) {
        return Err(AuthError::BadAud);
    }
    let (Some(iat), Some(exp)) = (seconds(c.get("iat")), seconds(c.get("exp"))) else {
        return Err(AuthError::BadClaims);
    };
    if exp <= iat || exp - iat > MAX_LIFETIME_S {
        return Err(AuthError::BadClaims);
    }
    // exp <= now - 60, and iat > now + 60, without overflow (exp and iat are < 2^53).
    if exp + SKEW_S <= now_s {
        return Err(AuthError::Expired);
    }
    if iat > now_s.saturating_add(SKEW_S) {
        return Err(AuthError::IatInFuture);
    }
    let claims = (|| {
        Some(JoinClaims {
            sub: id(c.get("sub"), "mb_")?,
            show: id(c.get("show"), "s_")?,
            org: id(c.get("org"), "o_")?,
            name: display_name(c.get("name"))?,
            iat,
            exp,
            jti: jti(c.get("jti"))?,
        })
    })();
    claims.ok_or(AuthError::BadClaims)
}

/// Verifies join tokens for one node: holds the Connect JWKS, the expected issuer and the set of
/// `jti`s this node has admitted.
#[derive(Debug)]
pub struct Verifier {
    jwks: Jwks,
    iss: String,
    replay: replay::ReplaySet,
}

impl Verifier {
    /// A verifier trusting `jwks` for tokens from `iss` (use [`CONNECT_ISS`] in production).
    pub fn new(jwks: Jwks, iss: &str) -> Self {
        Verifier {
            jwks,
            iss: iss.to_owned(),
            replay: replay::ReplaySet::default(),
        }
    }

    /// Replaces the trusted keys (rotation). The replay set is kept.
    pub fn set_jwks(&mut self, jwks: Jwks) {
        self.jwks = jwks;
    }

    /// Verifies `token` at wall-clock `now_s` (Unix seconds) and, on success, records its `jti`
    /// so the same token is refused as [`AuthError::Replayed`] for as long as it could verify.
    pub fn verify(&mut self, token: &str, now_s: u64) -> Result<JoinClaims, AuthError> {
        self.verify_at(token, now_s, Instant::now())
    }

    /// [`Verifier::verify`] with an explicit monotonic instant (tests drive the replay clock).
    #[doc(hidden)]
    pub fn verify_at(
        &mut self,
        token: &str,
        now_s: u64,
        mono: Instant,
    ) -> Result<JoinClaims, AuthError> {
        self.replay.purge(now_s, mono);
        let payload = jws::verify_jws(token, &self.jwks, JOIN_TYP)?;
        let claims = check_claims(&payload, &self.iss, now_s)?;
        if self.replay.contains(&claims.jti) {
            return Err(AuthError::Replayed);
        }
        self.replay
            .insert(claims.jti.clone(), claims.exp + SKEW_S, now_s, mono);
        Ok(claims)
    }

    /// How many `jti`s are currently held.
    pub fn remembered(&self) -> usize {
        self.replay.len()
    }
}
