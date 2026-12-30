//! CoreVideo Connect wire protocol and show config types.
//!
//! Everything a client, node or Worker exchanges is defined here once. The TypeScript
//! bindings in `web/src/protocol/` are generated from these types and committed; regenerate
//! them with `cargo test -p connect-proto --features export-ts`.

mod config;
mod msg;
mod node_url;

use std::path::Path;

pub use config::*;
pub use msg::*;
pub use node_url::{is_loopback, node_socket_url};

/// Version a client sends in `Hello { v }`. A node refuses any other with `BadVersion`.
pub const PROTOCOL_VERSION: u32 = 2;

/// Platform show id.
pub type ShowId = String;
/// Member id: `"mb_"` + 16 base32 characters.
pub type MemberId = String;
/// Server-assigned per connection.
pub type SessionId = u32;
/// Channel id, `1..=128`.
pub type ChannelId = u16;
/// Server-assigned per call.
pub type CallId = u32;
/// Program feed id, `1..=64`.
pub type FeedId = u16;
/// IFB id, `1..=32`.
pub type IfbId = u16;

/// Writes the TypeScript bindings for every protocol type into `dir`, one file per type.
///
/// Large integers (`u64`) are emitted as `number`, matching what `serde_json` puts on the wire.
pub fn export_ts_bindings(dir: &Path) -> Result<(), ts_rs::ExportError> {
    use ts_rs::TS;
    let cfg = ts_rs::Config::new()
        .with_out_dir(dir)
        .with_large_int("number");
    ClientMsg::export_all(&cfg)?;
    ServerMsg::export_all(&cfg)?;
    ShowConfig::export_all(&cfg)?;
    Ok(())
}
