//! `fetch_jwks` over a local HTTP server (no internet): status, size and URL policy.

mod common;

use common::*;
use connect_auth::{AuthError, Verifier, fetch_jwks};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serves one HTTP/1.1 response with `status` and `body` on 127.0.0.1, returns the base URL.
async fn serve_once(status: &'static str, body: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).await;
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = sock.write_all(head.as_bytes()).await;
        let _ = sock.write_all(&body).await;
        let _ = sock.shutdown().await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn fetches_and_verifies_with_loopback_jwks() {
    let base = serve_once("200 OK", fixture_jwks_json().into_bytes()).await;
    let jwks = fetch_jwks(&format!("{base}/.well-known/jwks.json"))
        .await
        .expect("fetch");
    let mut v = Verifier::new(jwks, ISS);
    assert!(v.verify(&valid_token(T, JTI), NOW).is_ok());
}

#[tokio::test]
async fn non_200_is_unavailable() {
    let base = serve_once("503 Service Unavailable", b"{}".to_vec()).await;
    assert_eq!(
        fetch_jwks(&format!("{base}/jwks.json")).await.err(),
        Some(AuthError::JwksUnavailable)
    );
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let base = serve_once("302 Found", Vec::new()).await;
    assert_eq!(
        fetch_jwks(&format!("{base}/jwks.json")).await.err(),
        Some(AuthError::JwksUnavailable)
    );
}

#[tokio::test]
async fn oversized_body_is_unavailable() {
    let mut body = fixture_jwks_json().into_bytes();
    body.extend(std::iter::repeat_n(b' ', 70 * 1024));
    let base = serve_once("200 OK", body).await;
    assert_eq!(
        fetch_jwks(&format!("{base}/jwks.json")).await.err(),
        Some(AuthError::JwksUnavailable)
    );
}

#[tokio::test]
async fn bad_json_is_malformed() {
    let base = serve_once("200 OK", b"{\"keys\": 1}".to_vec()).await;
    assert_eq!(
        fetch_jwks(&format!("{base}/jwks.json")).await.err(),
        Some(AuthError::Malformed)
    );
}

#[tokio::test]
async fn plain_http_off_loopback_is_refused_before_connecting() {
    for url in [
        "http://connect.corevideo.io/.well-known/jwks.json",
        "http://10.0.0.1/jwks.json",
        "http://localhost.attacker.example/jwks.json",
        "ftp://connect.corevideo.io/jwks.json",
        "not a url",
        "https://user:pw@connect.corevideo.io/jwks.json",
    ] {
        assert_eq!(
            fetch_jwks(url).await.err(),
            Some(AuthError::JwksUnavailable),
            "{url}"
        );
    }
}
