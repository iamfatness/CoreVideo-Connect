//! Without the `insecure-loopback-http` feature (every node build) `fetch_jwks` is https-only:
//! plain http to loopback is refused before any connection is made. With the feature on this
//! compiles to nothing (tests/fetch.rs covers the allowed path).

#![cfg(not(feature = "insecure-loopback-http"))]

use connect_auth::{AuthError, fetch_jwks};

#[tokio::test]
async fn loopback_http_is_refused_without_the_feature() {
    for url in [
        "http://127.0.0.1:1/.well-known/jwks.json",
        "http://localhost:1/jwks.json",
        "http://[::1]:1/jwks.json",
    ] {
        assert_eq!(
            fetch_jwks(url).await.err(),
            Some(AuthError::JwksUnavailable),
            "{url}"
        );
    }
}
