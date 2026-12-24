//! WebSocket control: `GET /ws`, one task per connection. The first message must be `Hello`; any
//! join error is sent as `Error` and the socket closed. After `Welcome`, client messages become
//! media-thread commands and the session's queue is forwarded to the socket.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use connect_proto::{
    ClientMsg, ErrorCode, MAX_LEVEL_DB, MIN_LEVEL_DB, MemberId, PROTOCOL_VERSION, ServerMsg,
    SessionId,
};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::media::{Cmd, OUT_QUEUE, Outbound, rtc};
use crate::session::{Node, Refused, Reservation, ShowRuntime};

/// Largest control message (an SDP offer is a few kB).
const MAX_MESSAGE: usize = 64 * 1024;
/// `Hello` must arrive this soon after the upgrade.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// The server pings this often...
const PING_EVERY: Duration = Duration::from_secs(5);
/// ...and drops a socket that has sent nothing (not even a pong) for this long.
const IDLE_LIMIT: Duration = Duration::from_secs(15);
/// A write to the client that takes longer than this means the client has stopped reading: the
/// session is dropped. Without it a stalled reader would block its task (and its pings) forever.
const SEND_TIMEOUT: Duration = IDLE_LIMIT;
/// How long a closing socket waits for the client's close frame.
const CLOSE_LINGER: Duration = Duration::from_secs(5);
/// The media thread answers `Add` within this.
const ADD_TIMEOUT: Duration = Duration::from_secs(5);

pub fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .route("/healthz", get(|| async { "ok" }))
        .merge(crate::nodeagent::routes())
        .with_state(node)
}

async fn upgrade(State(node): State<Arc<Node>>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| connection(node, socket))
}

type Tx = SplitSink<WebSocket, Message>;
type Rx = SplitStream<WebSocket>;

/// Writes one frame; `false` when the socket failed or the write took longer than [`SEND_TIMEOUT`].
async fn write(tx: &mut Tx, m: Message) -> bool {
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, tx.send(m)).await,
        Ok(Ok(()))
    )
}

async fn send(tx: &mut Tx, m: &ServerMsg) -> bool {
    match serde_json::to_string(m) {
        Ok(json) => write(tx, Message::Text(json.into())).await,
        Err(_) => false,
    }
}

/// Sends `last` (if any) and a close frame, then waits for the client's close (or the linger time)
/// before dropping the socket. Dropping a TCP socket with unread input makes the OS reset it, and a
/// reset can discard what the client has not read yet: the final `Error` would be lost.
async fn close(mut tx: Tx, mut rx: Rx, last: Option<ServerMsg>) {
    if let Some(m) = last
        && !send(&mut tx, &m).await
    {
        // The client is not reading: no goodbye can reach it.
        return;
    }
    if !write(&mut tx, Message::Close(None)).await {
        return;
    }
    let _ = tokio::time::timeout(CLOSE_LINGER, async {
        while let Some(Ok(m)) = rx.next().await {
            if let Message::Close(_) = m {
                break;
            }
        }
    })
    .await;
    let _ = tokio::time::timeout(CLOSE_LINGER, tx.close()).await;
}

async fn fail(tx: Tx, rx: Rx, code: ErrorCode, message: &str) {
    close(tx, rx, Some(error(code, message))).await;
}

fn error(code: ErrorCode, message: &str) -> ServerMsg {
    ServerMsg::Error {
        code,
        message: message.into(),
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Reads the next text message, skipping pings and pongs. `None`: closed, broken or binary.
async fn next_text(rx: &mut Rx) -> Option<String> {
    loop {
        match rx.next().await? {
            Ok(Message::Text(t)) => return Some(t.to_string()),
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            Ok(Message::Binary(_) | Message::Close(_)) | Err(_) => return None,
        }
    }
}

struct Joined {
    session: SessionId,
    reservation: Reservation,
    runtime: Arc<ShowRuntime>,
    out: mpsc::Receiver<Outbound>,
    /// Cancelled by the media thread when it lets the session go.
    gone: CancellationToken,
}

async fn connection(node: Arc<Node>, socket: WebSocket) {
    let (tx, mut rx) = socket.split();
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, next_text(&mut rx)).await {
        Ok(Some(t)) => t,
        _ => return fail(tx, rx, ErrorCode::Internal, "expected hello").await,
    };
    let joined = match serde_json::from_str::<ClientMsg>(&hello) {
        Ok(ClientMsg::Hello {
            v,
            token,
            sdp_offer,
        }) => join(&node, v, &token, &sdp_offer).await,
        _ => Err((ErrorCode::Internal, "expected hello")),
    };
    match joined {
        Ok(j) => serve(node, tx, rx, j).await,
        Err((code, message)) => fail(tx, rx, code, message).await,
    }
}

async fn join(
    node: &Arc<Node>,
    v: u32,
    token: &str,
    sdp_offer: &str,
) -> Result<Joined, (ErrorCode, &'static str)> {
    if v != PROTOCOL_VERSION {
        return Err((ErrorCode::BadVersion, "unsupported protocol version"));
    }
    // Before the token is spent: a draining node sends the client straight back to the Worker.
    if node.is_draining() {
        return Err((ErrorCode::Draining, "node is draining"));
    }
    let claims = node
        .verify(token)
        .await
        .map_err(|_| (ErrorCode::BadToken, "join token refused"))?;
    let reservation = node.admit(&claims.show).map_err(|r| match r {
        Refused::Draining => (ErrorCode::Draining, "node is draining"),
        Refused::Full => (ErrorCode::ShowFull, "show is full"),
    })?;
    let runtime = reservation.show.runtime(node).await.map_err(|e| {
        tracing::warn!(show = %claims.show, "show unavailable: {e:#}");
        (ErrorCode::Internal, "show unavailable")
    })?;
    // The token's org must be the show's: a token minted for another org's show of the same id
    // (or a confused issuer) never joins.
    if runtime.org() != claims.org || !runtime.has_member(&claims.sub) {
        return Err((ErrorCode::NotAMember, "not a member of this show"));
    }
    let candidate = node.env.local;
    let offer = sdp_offer.to_owned();
    let accepted = tokio::task::spawn_blocking(move || rtc::accept_offer(&offer, candidate))
        .await
        .map_err(|_| (ErrorCode::Internal, "offer failed"))?
        .map_err(|e| {
            tracing::info!("offer refused: {e:#}");
            (ErrorCode::Internal, "SDP offer refused")
        })?;
    let session = node.next_session();
    let (out_tx, out_rx) = mpsc::channel(OUT_QUEUE);
    let (reply, answered) = oneshot::channel();
    let gone = CancellationToken::new();
    let member: MemberId = claims.sub.clone();
    runtime
        .cmd
        .send(Cmd::Add {
            session,
            member: member.clone(),
            rtc: Box::new(accepted.rtc),
            ufrag: accepted.ufrag,
            sdp_answer: accepted.answer,
            voice_mid: accepted.voice,
            feed_mid: accepted.feed,
            out: out_tx.clone(),
            gone: gone.clone(),
            reply,
        })
        .map_err(|_| (ErrorCode::Internal, "show stopped"))?;
    match tokio::time::timeout(ADD_TIMEOUT, answered).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(ErrorCode::NotAMember))) => {
            return Err((ErrorCode::NotAMember, "not a member of this show"));
        }
        _ => {
            let _ = runtime.cmd.send(Cmd::Remove { session });
            return Err((ErrorCode::Internal, "join failed"));
        }
    }
    reservation
        .show
        .register(session, member, claims.name.clone(), out_tx);
    tracing::info!(session, show = %claims.show, member = %claims.sub, "joined");
    Ok(Joined {
        session,
        reservation,
        runtime,
        out: out_rx,
        gone,
    })
}

/// What to do after a client message.
enum Next {
    Go,
    /// Send this error, then close.
    Close(ServerMsg),
}

fn command(session: SessionId, m: ClientMsg) -> Result<Cmd, Box<ServerMsg>> {
    Ok(match m {
        ClientMsg::Hello { .. } => {
            return Err(Box::new(error(ErrorCode::NotPermitted, "already joined")));
        }
        ClientMsg::Key { channel, action } => Cmd::Key {
            session,
            channel,
            action,
        },
        ClientMsg::Listen {
            channel,
            on,
            level_db,
        } => {
            // Carried review item: never hand the mixer a NaN or out-of-range level.
            if !level_db.is_finite() || !(MIN_LEVEL_DB..=MAX_LEVEL_DB).contains(&level_db) {
                return Err(Box::new(error(
                    ErrorCode::NotPermitted,
                    "level_db outside -60..=6",
                )));
            }
            Cmd::Listen {
                session,
                channel,
                on,
                level_db,
            }
        }
        ClientMsg::CallStart { to } => Cmd::CallStart { session, to },
        ClientMsg::CallAnswer { call } => Cmd::CallAnswer { session, call },
        ClientMsg::CallEnd { call } => Cmd::CallEnd { session, call },
        ClientMsg::CallKey { call, down } => Cmd::CallKey {
            session,
            call,
            down,
        },
        ClientMsg::Ping { .. } => unreachable!("answered on the socket"),
        ClientMsg::FeedListen {
            feed,
            on,
            level_db,
            pan,
        } => {
            // Left out (or null): the feed assign's value, which the mixer takes as NaN. A value
            // that is there must be a finite number; the mixer clamps it to range.
            if level_db.is_some_and(|v| !v.is_finite()) || pan.is_some_and(|v| !v.is_finite()) {
                return Err(Box::new(error(
                    ErrorCode::NotPermitted,
                    "level_db and pan must be finite",
                )));
            }
            Cmd::FeedListen {
                session,
                feed,
                on,
                level_db: level_db.unwrap_or(f32::NAN),
                pan: pan.unwrap_or(f32::NAN),
            }
        }
        ClientMsg::FeedPublish { feed, on } => Cmd::FeedPublish { session, feed, on },
        ClientMsg::IfbKey { ifb, action } => Cmd::IfbKey {
            session,
            ifb,
            action,
        },
        ClientMsg::AllTalk { action } => Cmd::AllTalk { session, action },
        ClientMsg::CallSignal { channel } => Cmd::CallSignal { session, channel },
        ClientMsg::MicKill { session: target } => Cmd::MicKill { session, target },
    })
}

async fn on_text(tx: &mut Tx, j: &Joined, text: &str) -> Next {
    let m = match serde_json::from_str::<ClientMsg>(text) {
        Ok(m) => m,
        Err(_) => return Next::Close(error(ErrorCode::Internal, "malformed message")),
    };
    if let ClientMsg::Ping { t } = m {
        send(
            tx,
            &ServerMsg::Pong {
                t,
                server_t: now_ms(),
            },
        )
        .await;
        return Next::Go;
    }
    match command(j.session, m) {
        Ok(cmd) => {
            if j.runtime.cmd.send(cmd).is_err() {
                return Next::Close(error(ErrorCode::Internal, "show stopped"));
            }
        }
        Err(e) => {
            send(tx, &e).await;
        }
    }
    Next::Go
}

async fn serve(node: Arc<Node>, mut tx: Tx, mut rx: Rx, mut j: Joined) {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut heard = Instant::now();
    let last: Option<ServerMsg> = loop {
        tokio::select! {
            m = rx.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Text(t))) => {
                        if let Next::Close(e) = on_text(&mut tx, &j, &t).await {
                            break Some(e);
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Binary(_))) => {
                        break Some(error(ErrorCode::Internal, "binary messages are not part of the protocol"));
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break None,
                }
            }
            o = j.out.recv() => match o {
                Some(Outbound::Msg(m)) => {
                    if !send(&mut tx, &m).await {
                        break None;
                    }
                }
                Some(Outbound::Close(m)) => break Some(m),
                // The media thread dropped the session (or stopped).
                None => break None,
            },
            _ = ping.tick() => {
                if heard.elapsed() > IDLE_LIMIT {
                    tracing::info!(session = j.session, "control socket idle; closing");
                    break None;
                }
                if !write(&mut tx, Message::Ping(Vec::new().into())).await {
                    break None;
                }
            }
            _ = j.gone.cancelled() => {
                // The media thread let the session go. Deliver what it queued (its goodbye, when
                // the queue had room) and leave.
                let mut last = None;
                while let Ok(o) = j.out.try_recv() {
                    match o {
                        Outbound::Msg(m) => {
                            if !send(&mut tx, &m).await {
                                break;
                            }
                        }
                        Outbound::Close(m) => {
                            last = Some(m);
                            break;
                        }
                    }
                }
                break last;
            }
            _ = node.shutdown.cancelled() => break Some(error(ErrorCode::Draining, "node shutting down")),
        }
    };
    // Release keys and calls first, then the roster and the place on the show.
    let _ = j.runtime.cmd.send(Cmd::Remove { session: j.session });
    j.reservation.show.unregister(j.session);
    tracing::info!(session = j.session, "left");
    drop(j);
    close(tx, rx, last).await;
}
