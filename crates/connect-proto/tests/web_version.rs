//! The web panel sends `Hello { v }` from its own constant; a protocol bump must change both.

#[test]
fn web_protocol_version_matches() {
    let web = include_str!("../../../web/src/net/session.ts");
    let want = format!(
        "export const PROTOCOL_VERSION = {};",
        connect_proto::PROTOCOL_VERSION
    );
    assert!(
        web.contains(&want),
        "web/src/net/session.ts must say `{want}` (connect-proto PROTOCOL_VERSION)"
    );
}
