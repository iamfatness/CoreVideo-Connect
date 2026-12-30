//! The node's WebSocket URL from a Worker join answer's `node`: one rule for every client (web
//! `socketUrl` in `web/src/net/session.ts`, connect-core's placements, connect-testclient's
//! `connect-load`).
//!
//! - `https://` becomes `wss://`; `wss://` stays.
//! - `http://` becomes `ws://`, and `ws://` stays, on loopback only (`localhost`, 127.0.0.0/8,
//!   `::1`).
//! - A trailing `/` is stripped and `/ws` appended: the Worker answers `https://n-<id>.<domain>`
//!   (capacity placer) or `STATIC_NODE_URL` as set (dev, e2e, the LAN lab).
//!
//! Anything else is refused (`None`).

use url::{Host, Url};

/// A loopback host (`localhost`, 127.0.0.0/8, `::1`).
pub fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// The WebSocket URL of the node a Worker answered with, or `None` when the rule refuses it.
pub fn node_socket_url(node: &str) -> Option<Url> {
    let mut u = Url::parse(node).ok()?;
    let scheme = match u.scheme() {
        "https" | "wss" => "wss",
        "http" | "ws" if is_loopback(&u) => "ws",
        _ => return None,
    };
    // Special scheme to special scheme: always allowed.
    u.set_scheme(scheme).ok()?;
    let path = format!("{}/ws", u.path().trim_end_matches('/'));
    u.set_path(&path);
    Some(u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(node: &str) -> Option<String> {
        node_socket_url(node).map(String::from)
    }

    #[test]
    fn worker_placement_becomes_wss_slash_ws() {
        // The capacity placer's answer (services/connect/src/alloc/allocator.ts `url`).
        assert_eq!(
            ws("https://n-abcdefghijklmnop.connect.corevideo.io").as_deref(),
            Some("wss://n-abcdefghijklmnop.connect.corevideo.io/ws")
        );
        assert_eq!(
            ws("https://n.example/").as_deref(),
            Some("wss://n.example/ws")
        );
        assert_eq!(
            ws("https://lab.local:8443").as_deref(),
            Some("wss://lab.local:8443/ws")
        );
        assert_eq!(
            ws("https://n.example/base/").as_deref(),
            Some("wss://n.example/base/ws")
        );
    }

    #[test]
    fn wss_and_loopback_ws_keep_their_scheme() {
        assert_eq!(ws("wss://n.example").as_deref(), Some("wss://n.example/ws"));
        // As web `socketUrl`: the path always gains `/ws`.
        assert_eq!(
            ws("wss://n.example/ws").as_deref(),
            Some("wss://n.example/ws/ws")
        );
        assert_eq!(
            ws("ws://127.0.0.1:9").as_deref(),
            Some("ws://127.0.0.1:9/ws")
        );
        assert_eq!(
            ws("http://127.0.0.1:9").as_deref(),
            Some("ws://127.0.0.1:9/ws")
        );
        assert_eq!(
            ws("http://localhost:8080/").as_deref(),
            Some("ws://localhost:8080/ws")
        );
        assert_eq!(ws("http://[::1]:9").as_deref(), Some("ws://[::1]:9/ws"));
    }

    #[test]
    fn plain_off_loopback_and_other_schemes_are_refused() {
        assert_eq!(ws("http://n.example"), None);
        assert_eq!(ws("ws://n.example/ws"), None);
        assert_eq!(ws("http://192.168.1.5:8080"), None);
        assert_eq!(ws("ftp://n.example"), None);
        assert_eq!(ws("turn:n.example:3478"), None);
        assert_eq!(ws("n.example"), None);
        assert_eq!(ws(""), None);
    }
}
