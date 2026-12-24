//! Node state shared by the WebSocket tasks: admission (draining, per-show session count), the
//! running shows, their rosters, config polling and tally following, and join-token verification.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use connect_auth::{AuthError, JoinClaims, Verifier, fetch_jwks};
use connect_proto::{MemberId, RosterEntry, ServerMsg, SessionId, ShowConfig, ShowId};
use crossbeam_channel::Sender;
use tokio_util::sync::CancellationToken;

use crate::config::ServerConfig;
use tokio::sync::mpsc;

use crate::media::{self, Cmd, MediaEnv, OutTx, Outbound};
use crate::showsource::ShowSource;
use crate::tally::{self, TallyNeed, TallySource};

/// Most sessions on one show (devices, not members: one member may join from several).
pub const MAX_SESSIONS_PER_SHOW: usize = 100;
/// Show config version poll while a show has sessions (Review Focus 3).
pub const CONFIG_POLL: Duration = Duration::from_secs(2);
/// Periodic JWKS refresh.
pub const JWKS_REFRESH: Duration = Duration::from_secs(300);
/// Least time between refreshes triggered by an unknown `kid` (key rotation).
const JWKS_KICK_MIN: Duration = Duration::from_secs(30);
/// A show source call taking longer than this counts as failed.
const SOURCE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Node {
    pub cfg: ServerConfig,
    pub shows: Arc<dyn ShowSource>,
    pub tally: Arc<dyn TallySource>,
    pub env: MediaEnv,
    pub shutdown: CancellationToken,
    verifier: Mutex<Verifier>,
    last_jwks_kick: Mutex<Option<Instant>>,
    admission: Mutex<Admission>,
    next_session: AtomicU32,
}

#[derive(Default)]
struct Admission {
    draining: bool,
    shows: HashMap<ShowId, Slot>,
}

struct Slot {
    /// Sessions joined or joining.
    reserved: usize,
    show: Arc<ShowHandle>,
}

/// A show this node is mixing (or starting to).
pub struct ShowHandle {
    pub id: ShowId,
    /// The running media thread, if any. A dead one (stopped or panicked) is replaced on the next
    /// join; `starting` makes concurrent joins wait for one start instead of racing.
    runtime: Mutex<Option<Arc<ShowRuntime>>>,
    starting: tokio::sync::Mutex<()>,
    roster: Mutex<BTreeMap<SessionId, Registered>>,
}

struct Registered {
    member: MemberId,
    name: String,
    /// Weak: only the media thread holds a session's queue open, so when it lets the session go
    /// the WebSocket task sees the queue close.
    out: mpsc::WeakSender<Outbound>,
}

/// A started show: its media thread and current config.
pub struct ShowRuntime {
    pub cmd: Sender<Cmd>,
    config: Mutex<ShowConfig>,
    /// The config's version and whether any member has a tally PIN ([`tally::follow`]).
    tally_need: tokio::sync::watch::Sender<TallyNeed>,
    stop: CancellationToken,
    alive: Arc<AtomicBool>,
}

impl ShowRuntime {
    /// The org the show belongs to (a join token must name the same one).
    pub fn org(&self) -> String {
        self.config.lock().unwrap().org.clone()
    }

    /// Whether the media thread is still running.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn has_member(&self, member: &str) -> bool {
        self.config
            .lock()
            .unwrap()
            .members
            .iter()
            .any(|m| m.id == member)
    }

    fn stop(&self) {
        self.stop.cancel();
        let _ = self.cmd.send(Cmd::Stop);
    }
}

/// Why a join could not be admitted.
pub enum Refused {
    Draining,
    Full,
}

/// One admitted (joining or joined) session's place on a show. Dropping it gives the place back;
/// the last one out stops the show.
pub struct Reservation {
    node: Arc<Node>,
    pub show: Arc<ShowHandle>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let stop = {
            let mut a = self.node.admission.lock().unwrap();
            let Some(slot) = a.shows.get_mut(&self.show.id) else {
                return;
            };
            if !Arc::ptr_eq(&slot.show, &self.show) {
                return;
            }
            slot.reserved -= 1;
            if slot.reserved == 0 {
                a.shows.remove(&self.show.id);
                true
            } else {
                false
            }
        };
        if stop && let Some(rt) = self.show.runtime.lock().unwrap().take() {
            rt.stop();
        }
    }
}

fn validated(id: &ShowId, cfg: ShowConfig) -> Result<ShowConfig> {
    if &cfg.show != id {
        bail!("config is for show {}, not {id}", cfg.show);
    }
    connect_proto::validate(&cfg).map_err(|e| anyhow::anyhow!("invalid show config: {e}"))?;
    Ok(cfg)
}

impl Node {
    pub fn new(
        cfg: ServerConfig,
        shows: Arc<dyn ShowSource>,
        tally: Arc<dyn TallySource>,
        verifier: Verifier,
        env: MediaEnv,
        shutdown: CancellationToken,
    ) -> Node {
        Node {
            cfg,
            shows,
            tally,
            env,
            shutdown,
            verifier: Mutex::new(verifier),
            last_jwks_kick: Mutex::new(None),
            admission: Mutex::new(Admission::default()),
            next_session: AtomicU32::new(1),
        }
    }

    pub fn next_session(&self) -> SessionId {
        self.next_session.fetch_add(1, Ordering::Relaxed)
    }

    pub fn is_draining(&self) -> bool {
        self.admission.lock().unwrap().draining
    }

    /// Takes a place on `show`, atomically with the drain check.
    pub fn admit(self: &Arc<Self>, show: &ShowId) -> Result<Reservation, Refused> {
        let mut a = self.admission.lock().unwrap();
        if a.draining {
            return Err(Refused::Draining);
        }
        let slot = a.shows.entry(show.clone()).or_insert_with(|| Slot {
            reserved: 0,
            show: Arc::new(ShowHandle {
                id: show.clone(),
                runtime: Mutex::new(None),
                starting: tokio::sync::Mutex::new(()),
                roster: Mutex::new(BTreeMap::new()),
            }),
        });
        if slot.reserved >= MAX_SESSIONS_PER_SHOW {
            return Err(Refused::Full);
        }
        slot.reserved += 1;
        Ok(Reservation {
            node: self.clone(),
            show: slot.show.clone(),
        })
    }

    /// Drain: succeeds (and refuses every later `Hello`) only with no session joined or joining.
    /// `Err(n)`: `n` sessions are on the node.
    pub fn drain(&self) -> Result<(), usize> {
        let mut a = self.admission.lock().unwrap();
        let n: usize = a.shows.values().map(|s| s.reserved).sum();
        if n > 0 {
            return Err(n);
        }
        a.draining = true;
        Ok(())
    }

    pub fn undrain(&self) {
        self.admission.lock().unwrap().draining = false;
    }

    /// Joined sessions per show (for the capacity manager).
    pub fn sessions_per_show(&self) -> BTreeMap<ShowId, usize> {
        let a = self.admission.lock().unwrap();
        a.shows
            .iter()
            .map(|(id, s)| (id.clone(), s.show.roster.lock().unwrap().len()))
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    /// Stops every show (node shutdown).
    pub fn stop_all(&self) {
        let a = self.admission.lock().unwrap();
        for s in a.shows.values() {
            if let Some(rt) = s.show.runtime.lock().unwrap().as_ref() {
                rt.stop();
            }
        }
    }

    /// Verifies a join token now. An unknown `kid` refreshes the JWKS (at most every 30 s) and tries
    /// once more, so a key rotation does not refuse joins until the periodic refresh.
    pub async fn verify(&self, token: &str) -> Result<JoinClaims, AuthError> {
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let r = self.verifier.lock().unwrap().verify(token, now_s);
        if r != Err(AuthError::UnknownKid) {
            return r;
        }
        let kick = {
            let mut last = self.last_jwks_kick.lock().unwrap();
            let due = last.is_none_or(|t| t.elapsed() >= JWKS_KICK_MIN);
            if due {
                *last = Some(Instant::now());
            }
            due
        };
        if kick && self.refresh_jwks().await {
            return self.verifier.lock().unwrap().verify(token, now_s);
        }
        r
    }

    /// Fetches the JWKS and installs it, unless it has no usable key: then the previous set stays
    /// (an empty or all-bad answer must not refuse every join) and the failure is logged loudly.
    pub async fn refresh_jwks(&self) -> bool {
        match fetch_jwks(self.cfg.jwks_url.as_str()).await {
            Ok(jwks) if jwks.usable_count() > 0 => {
                self.verifier.lock().unwrap().set_jwks(jwks);
                true
            }
            Ok(jwks) => {
                let kids: Vec<&str> = jwks.kids().collect();
                tracing::error!(
                    url = %self.cfg.jwks_url,
                    ?kids,
                    "JWKS fetched but holds no usable ES256 key; KEEPING THE PREVIOUS KEY SET"
                );
                false
            }
            Err(e) => {
                tracing::warn!(url = %self.cfg.jwks_url, "JWKS refresh failed: {e}");
                false
            }
        }
    }
}

impl ShowHandle {
    fn live_runtime(&self) -> Option<Arc<ShowRuntime>> {
        self.runtime
            .lock()
            .unwrap()
            .as_ref()
            .filter(|rt| rt.is_alive())
            .cloned()
    }

    /// The show's runtime, starting it (config fetch, media thread, config poller, tally follower)
    /// on first use, or
    /// again when the last media thread has died.
    pub async fn runtime(self: &Arc<Self>, node: &Arc<Node>) -> Result<Arc<ShowRuntime>> {
        if let Some(rt) = self.live_runtime() {
            return Ok(rt);
        }
        let _starting = self.starting.lock().await;
        if let Some(rt) = self.live_runtime() {
            return Ok(rt);
        }
        if let Some(dead) = self.runtime.lock().unwrap().take() {
            tracing::error!(show = %self.id, "media thread is gone; starting a new one");
            dead.stop();
        }
        let cfg = tokio::time::timeout(SOURCE_TIMEOUT, node.shows.config(&self.id))
            .await
            .context("show config timed out")??;
        let cfg = validated(&self.id, cfg)?;
        let media = media::spawn(&self.id, &cfg, node.env.clone())?;
        let (tally_need, need_rx) = tokio::sync::watch::channel(TallyNeed::of(&cfg));
        let rt = Arc::new(ShowRuntime {
            cmd: media.cmd,
            config: Mutex::new(cfg),
            tally_need,
            stop: node.shutdown.child_token(),
            alive: media.alive,
        });
        tokio::spawn(poll_config(node.clone(), self.id.clone(), rt.clone()));
        tokio::spawn(tally::follow(
            node.tally.clone(),
            self.id.clone(),
            need_rx,
            rt.cmd.clone(),
            rt.stop.clone(),
        ));
        *self.runtime.lock().unwrap() = Some(rt.clone());
        Ok(rt)
    }

    /// Adds a joined session to the roster. Only a weak handle on `out` is kept.
    pub fn register(&self, session: SessionId, member: MemberId, name: String, out: OutTx) {
        let out = out.downgrade();
        self.roster
            .lock()
            .unwrap()
            .insert(session, Registered { member, name, out });
        self.send_roster();
    }

    pub fn unregister(&self, session: SessionId) {
        if self.roster.lock().unwrap().remove(&session).is_some() {
            self.send_roster();
        }
    }

    /// Sends the roster to every session of the show.
    fn send_roster(&self) {
        let roster = self.roster.lock().unwrap();
        let sessions: Vec<RosterEntry> = roster
            .iter()
            .map(|(&session, r)| RosterEntry {
                session,
                member: r.member.clone(),
                name: r.name.clone(),
            })
            .collect();
        for r in roster.values() {
            if let Some(out) = r.out.upgrade() {
                let _ = out.try_send(Outbound::Msg(ServerMsg::Roster {
                    sessions: sessions.clone(),
                }));
            }
        }
    }
}

/// Polls the show's config version every 2 s while it runs; a newer valid config goes to the mixer
/// and to the tally follower (a version bump resubscribes; the last PIN removed unsubscribes).
async fn poll_config(node: Arc<Node>, show: ShowId, rt: Arc<ShowRuntime>) {
    let mut every = tokio::time::interval(CONFIG_POLL);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    every.tick().await;
    loop {
        tokio::select! {
            _ = rt.stop.cancelled() => return,
            _ = every.tick() => {}
        }
        let have = rt.config.lock().unwrap().version;
        let version = match tokio::time::timeout(SOURCE_TIMEOUT, node.shows.version(&show)).await {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                tracing::warn!(%show, "config version poll failed: {e:#}");
                continue;
            }
            Err(_) => {
                tracing::warn!(%show, "config version poll timed out");
                continue;
            }
        };
        if version <= have {
            continue;
        }
        let cfg = match tokio::time::timeout(SOURCE_TIMEOUT, node.shows.config(&show)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::warn!(%show, version, "config fetch failed: {e:#}");
                continue;
            }
            Err(_) => {
                tracing::warn!(%show, version, "config fetch timed out");
                continue;
            }
        };
        let cfg = match validated(&show, cfg) {
            Ok(c) if c.version > have => c,
            Ok(_) => continue,
            Err(e) => {
                tracing::error!(%show, version, "REFUSING show config, keeping version {have}: {e:#}");
                continue;
            }
        };
        if rt.stop.is_cancelled() {
            return;
        }
        if rt
            .cmd
            .send(Cmd::ApplyConfig(Box::new(cfg.clone())))
            .is_err()
        {
            return;
        }
        rt.tally_need.send_replace(TallyNeed::of(&cfg));
        *rt.config.lock().unwrap() = cfg;
    }
}
