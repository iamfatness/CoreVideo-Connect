// Guest join (/j#<code>) through the Worker, then the panel. The code is read from the URL fragment
// only and travels in a POST body, never in a URL. Signed in (/, signed-in joins plan Task 6): the
// sign-in card, then Your shows, a Join into the same panel; every reconnect is a signed-in join
// again (placeSignedIn). /signin/failed is the sign-in card again, its buttons the retry.
import { useCallback, useEffect, useRef, useState } from "react";
import { browserPlaceDeps, connectGuest, JoinFailure, placeGuest, placeSignedIn, type JoinStatus } from "./net/join";
import { readEar, saveEar, type Ear, type EarGains } from "./net/ear";
import { fetchMe, latestOnly, meRefreshMs, meStage, signOut, type Me, type MeStageLike } from "./net/me";
import { ShowsPage, SignInCard } from "./pages/Shows";
import { canPickOutput, getFeedInput, getMic, listDevices, stopStream } from "./net/media";
import { ConnectSession, SessionError, type SessionEnd } from "./net/session";
import { JoinCard, StartingCard, StateCard, type MicChoice } from "./pages/Join";
import { Panel, type LinkView } from "./pages/Panel";
import { linkCode } from "./net/link";
import { initialPanel, type PanelState } from "./state/panel";
import { PanelStore } from "./state/store";

declare global {
  interface Window {
    /** Set by testhooks.ts in e2e builds only. */
    __connectHooks?: {
      session: (s: ConnectSession) => void;
      /** The panel's Comms ear routing, read by the e2e. */
      ear?: (read: () => { ear: Ear; gains: EarGains; elementMuted: boolean; ctx: string | null; source: boolean }) => void;
    };
  }
}

/** The feed this panel publishes. `retry`: a re-publish after a reconnect may wait 1 s and try once
 *  more when the node still holds the feed for the old session ("available", then "waiting"). */
type FeedCapture = { feed: number; stream: MediaStream; retry: "none" | "available" | "waiting" };

type Stage =
  | { kind: "join"; busy: string | null; status: string | null; nameError: boolean }
  | { kind: "starting"; since: number }
  | { kind: "final"; title: string; retry: boolean; reload?: boolean; then?: "signin" | "shows" }
  | { kind: "panel" }
  // Signed in only:
  | { kind: "loading" }
  | { kind: "signin" }
  | { kind: "shows"; joining: string | null; status: string | null };

/** Guest (a link's code) or signed in (the session cookie). */
type Mode = { kind: "guest"; code: string } | { kind: "signed_in" };


const NAME_KEY = "connect.name";
const readName = () => {
  try {
    return localStorage.getItem(NAME_KEY) ?? "";
  } catch {
    return "";
  }
};
const saveName = (v: string) => {
  try {
    localStorage.setItem(NAME_KEY, v);
  } catch {
    /* per-viewer convenience only */
  }
};

/** Reconnect delay before attempt n (1-based): 1, 2, 4, 8, then every 10 s. */
const backoff = (n: number) => Math.min(10_000, 1000 * 2 ** (n - 1));

type Failure = { stage: Stage } | { stop: string };

/** What a failed join means for the operator. */
function failure(e: unknown): Failure {
  const join = (status: string): Failure => ({ stage: { kind: "join", busy: null, status, nameError: false } });
  const final = (title: string, retry: boolean): Failure => ({ stage: { kind: "final", title, retry } });
  if (e instanceof JoinFailure) {
    switch (e.reason) {
      case "not_started":
        return final("Not started", true);
      case "at_capacity":
        return final("Show full", true);
      case "link_invalid":
        return { stop: "Link not valid" };
      case "link_used_up":
        return { stop: "Link used up" };
      case "name_refused":
        return { stage: { kind: "join", busy: null, status: null, nameError: true } };
      case "server_error":
        return join("Server error");
      case "network":
        return join("No connection");
      case "signed_out":
        return { stop: "Signed out" };
      case "not_on_show":
        return { stop: "Not on this show" };
    }
  }
  if (e instanceof SessionError) {
    switch (e.code) {
      case "show_full":
        return final("Show full", true);
      case "not_a_member":
        return { stop: "Not on this show" };
      case "bad_version":
        return { stage: { kind: "final", title: "Update required", retry: false, reload: true } };
      case "draining":
        return join("Server unavailable");
      case "bad_token":
        return join("Join refused");
      case "network":
      case "timeout":
        return join("No connection");
      default:
        return join("Server error");
    }
  }
  return join("Server error");
}

export function App() {
  if (location.pathname === "/signin/failed") return <SignInCard failed />;
  // Guest links are /j#<code> (any path with a fragment stays a guest link, as before).
  if (location.pathname.startsWith("/j") || location.hash !== "") {
    const code = linkCode(location.hash);
    if (code === null) return <StateCard title="Link not valid" />;
    if (!code) return <StateCard title="No link" />;
    return <Connect mode={{ kind: "guest", code }} />;
  }
  return <Connect mode={{ kind: "signed_in" }} />;
}

/** "Server unavailable" keeps the list already shown (Your shows) and has none otherwise. */
const me0 = (st: Stage, me: Me | null): Me | null => (st.kind === "shows" ? me : null);

function Connect({ mode }: { mode: Mode }) {
  const [stage, setStage] = useState<Stage>(mode.kind === "guest" ? { kind: "join", busy: null, status: null, nameError: false } : { kind: "loading" });
  const [name, setName] = useState(readName);
  /** Signed in: the person and their shows (GET /api/me). */
  const [me, setMe] = useState<Me | null>(null);
  /** Signed in: the show joined (every reconnect joins it again). */
  const showRef = useRef<string | null>(null);
  const [signingOut, setSigningOut] = useState(false);
  const [mic, setMic] = useState<MicChoice>(null);
  const [inputs, setInputs] = useState<MediaDeviceInfo[]>([]);
  const [outputs, setOutputs] = useState<MediaDeviceInfo[] | null>(null);
  const [sinkId, setSinkId] = useState("");
  /** Comms ear, remembered on this device. */
  const [ear, setEarState] = useState<Ear>(() => readEar());
  const setEar = (e: Ear) => {
    setEarState(e);
    saveEar(e);
  };
  const [live, setLive] = useState<{ session: ConnectSession | null; store: PanelStore } | null>(null);
  const [link, setLink] = useState<LinkView>({ kind: "up" });
  /** The feed input chosen for publishing ("" = default). */
  const [feedInput, setFeedInput] = useState("");
  /** The feed this panel publishes and its capture: kept across reconnects, so program audio
   *  resumes on the new session without the operator pressing Publish again. */
  const feedRef = useRef<FeedCapture | null>(null);
  /** The capture's stream for the publisher's meter, and why the last publish did not start. */
  const [feedStream, setFeedStream] = useState<MediaStream | null>(null);
  const [feedStatus, setFeedStatus] = useState<string | null>(null);
  /** One publish change at a time: a second press while capturing is ignored (no overlapping captures). */
  const publishBusy = useRef(false);
  const setFeed = (f: FeedCapture | null) => {
    feedRef.current = f;
    setFeedStream(f?.stream ?? null);
  };

  const micRef = useRef<MicChoice>(null);
  micRef.current = mic;
  const sessionRef = useRef<ConnectSession | null>(null);
  const storeRef = useRef<PanelStore | null>(null);
  /** Bumped on leave and on every new connect, so stale async work stops. */
  const epoch = useRef(0);
  const wake = useRef<(() => void) | null>(null);

  const micStream = () => {
    const m = micRef.current;
    return m && "stream" in m ? m.stream : null;
  };

  const acquireMic = useCallback(async (deviceId?: string) => {
    const r = await getMic(deviceId);
    const old = micStream();
    if (r.ok) {
      const track = r.stream.getAudioTracks()[0]!;
      const choice: MicChoice = { stream: r.stream, deviceId: track.getSettings().deviceId ?? deviceId ?? "" };
      setMic(choice);
      micRef.current = choice;
      track.addEventListener("ended", () => {
        if (micStream() !== r.stream) return;
        const gone: MicChoice = { why: "absent" };
        setMic(gone);
        micRef.current = gone;
        storeRef.current?.dispatch({ type: "mic", ok: false });
      });
      if (sessionRef.current) await sessionRef.current.setMic(track);
      storeRef.current?.dispatch({ type: "mic", ok: true });
      if (old && old !== r.stream) stopStream(old);
      const d = await listDevices();
      setInputs(d.inputs);
      setOutputs(canPickOutput() ? d.outputs : null);
    } else if (!old) {
      setMic({ why: r.why });
      micRef.current = { why: r.why };
    }
  }, []);

  // Guests pick their mic on the join card; signed in, the mic is asked for once Your shows is up, so
  // a Join is one tap to talking.
  const wantMic = mode.kind === "guest" || me !== null;
  useEffect(() => {
    if (wantMic && micRef.current === null) void acquireMic();
  }, [acquireMic, wantMic]);

  /** Only the latest /api/me answer counts, and none once a Join started (meReq.cancel()). */
  const meReq = useRef(latestOnly()).current;
  const stageRef = useRef(stage);
  stageRef.current = stage;

  /**
   * Signed in: asks the Worker for the person and their shows; signed out, the sign-in card. A late
   * answer (a newer request, or a Join since) is dropped, and an answer never lands on the panel, a
   * join in flight or "Starting" (meStage).
   */
  const loadMe = useCallback(async () => {
    const t = meReq.begin();
    const r = await fetchMe((url, init) => fetch(url, init));
    if (!meReq.current(t)) return;
    const next = meStage(stageRef.current as MeStageLike, r);
    if (!next) return;
    setMe(r === "signed_out" ? null : r === "unavailable" ? me0(stageRef.current, meRef.current) : r);
    stageRef.current = next as Stage;
    setStage(next as Stage);
  }, [meReq]);
  const meRef = useRef(me);
  meRef.current = me;

  useEffect(() => {
    if (mode.kind === "signed_in") void loadMe();
  }, [mode.kind, loadMe]);

  // While Your shows is on screen (and no Join is in flight) it follows shows opening and going live:
  // every 10 s while the page is visible (30 s hidden), and at once when it becomes visible or focused.
  const onShows = stage.kind === "shows" && stage.joining === null;
  useEffect(() => {
    if (!onShows) return;
    let timer: ReturnType<typeof setTimeout>;
    const schedule = () => {
      clearTimeout(timer);
      timer = setTimeout(tick, meRefreshMs(document.visibilityState));
    };
    const tick = () => {
      void loadMe();
      schedule();
    };
    const wakeUp = () => {
      if (document.visibilityState === "visible") tick();
      else schedule();
    };
    schedule();
    document.addEventListener("visibilitychange", wakeUp);
    window.addEventListener("focus", wakeUp);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", wakeUp);
      window.removeEventListener("focus", wakeUp);
    };
  }, [onShows, loadMe]);

  const nameRef = useRef(name);
  nameRef.current = name;

  const attach = (session: ConnectSession, prev: PanelState | null) => {
    const store = new PanelStore(
      initialPanel(session.welcome, micStream() ? "ok" : "none"),
      (m) => session.send(m),
      (on) => session.setTransmit(on),
    );
    // A reconnect keeps the operator's listens and levels.
    if (prev) {
      for (const [k, l] of Object.entries(prev.listen)) {
        const ch = Number(k);
        store.dispatch({ type: "level", channel: ch, level_db: l.level_db });
        store.dispatch({ type: "listen", channel: ch, on: l.on });
      }
      // Feed listens too (level and pan only where the operator moved them).
      for (const [k, l] of Object.entries(prev.feedListen)) {
        const feed = Number(k);
        if (l.set) {
          store.dispatch({ type: "feed_level", feed, level_db: l.level_db });
          store.dispatch({ type: "feed_pan", feed, pan: l.pan });
        }
        store.dispatch({ type: "feed_listen", feed, on: l.on });
      }
    }
    session.onMessage((msg) => store.dispatch({ type: "server", msg, at: Date.now() }));
    // The node refused or dropped the publish (Busy, the grant removed): release the capture. After a
    // reconnect the node may still hold the feed for the old session for a moment: one retry, 1 s on.
    store.subscribe(() => {
      const f = feedRef.current;
      if (!f || storeRef.current !== store) return;
      const st = store.get();
      if (st.publishing === f.feed || f.retry === "waiting") return;
      if (st.feedBusy === f.feed && f.retry === "available") {
        f.retry = "waiting";
        setTimeout(() => {
          if (feedRef.current !== f || storeRef.current !== store) return;
          f.retry = "none";
          store.dispatch({ type: "feed_publish", feed: f.feed, on: true });
        }, 1000);
        return;
      }
      setFeed(null);
      void session.setFeedTrack(null).catch(() => {});
      stopStream(f.stream);
    });
    // A reconnect resumes publishing on the new session.
    const f = feedRef.current;
    setFeed(null);
    if (f && f.stream.getAudioTracks().some((t) => t.readyState === "live")) {
      session
        .setFeedTrack(f.stream.getAudioTracks()[0]!)
        .then(() => {
          if (storeRef.current !== store) return stopStream(f.stream);
          // Watched before the publish goes out: the dispatch updates the state before listeners run.
          setFeed({ feed: f.feed, stream: f.stream, retry: "available" });
          store.dispatch({ type: "feed_publish", feed: f.feed, on: true });
          if (store.get().publishing !== f.feed) {
            setFeed(null);
            stopStream(f.stream);
          }
        })
        .catch(() => stopStream(f.stream));
    } else if (f) {
      stopStream(f.stream);
    }
    sessionRef.current = session;
    storeRef.current = store;
    setLive({ session, store });
    setLink({ kind: "up" });
    setStage({ kind: "panel" });
    window.__connectHooks?.session(session);
    const mine = epoch.current;
    session.onEnd((e) => {
      if (epoch.current === mine) void lostRef.current(e);
    });
  };

  /**
   * Places and joins. `fresh` (the person pressed Join) may fall back to the name when a stored
   * rejoin is refused; every other placement (reconnects, the Draining re-place) only rejoins.
   */
  const joinOnce = (onStatus: (s: JoinStatus) => void, fresh: boolean) => {
    let first = fresh;
    return connectGuest(
      () => {
        if (mode.kind === "signed_in") return placeSignedIn(showRef.current ?? "", browserPlaceDeps(onStatus));
        const p = placeGuest(mode.code, nameRef.current.trim(), browserPlaceDeps(onStatus), { fresh: first });
        first = false;
        return p;
      },
      (node, token, ice) => ConnectSession.join(node, token, micStream(), ice),
    );
  };

  const lost = async (e: SessionEnd) => {
    const mine = ++epoch.current;
    const store = storeRef.current;
    const prev = store?.get() ?? null;
    store?.dispatch({ type: "connection_lost" });
    sessionRef.current = null;
    setLive((l) => (l ? { session: null, store: l.store } : l));
    if (e.kind === "error" && e.media) {
      setLink({ kind: "media" });
      return;
    }
    if (e.kind === "error" && (e.code === "not_a_member" || e.code === "bad_version")) {
      setLink(e.code === "not_a_member" ? { kind: "stopped", status: "Not on this show" } : { kind: "stopped", status: "Update required", reload: true });
      return;
    }
    for (let attempt = 1; epoch.current === mine; attempt++) {
      setLink({ kind: "reconnecting", attempt });
      await new Promise<void>((r) => {
        const t = setTimeout(r, backoff(attempt));
        wake.current = () => {
          clearTimeout(t);
          r();
        };
      });
      wake.current = null;
      if (epoch.current !== mine) return;
      try {
        const s = await joinOnce(() => {}, false);
        if (epoch.current !== mine) {
          s.close();
          return;
        }
        attach(s, prev);
        return;
      } catch (err) {
        if (epoch.current !== mine) return;
        const f = failure(err);
        if ("stop" in f) {
          setLink({ kind: "stopped", status: f.stop, ...(f.stop === "Signed out" ? { signIn: true } : {}) });
          return;
        }
        if (f.stage.kind === "final" && f.stage.reload) {
          setLink({ kind: "stopped", status: f.stage.title, reload: true });
          return;
        }
      }
    }
  };

  const lostRef = useRef(lost);
  lostRef.current = lost;

  const join = async () => {
    const mine = ++epoch.current;
    const signedIn = mode.kind === "signed_in";
    // A /api/me answer still in flight must not land once the Join has started.
    meReq.cancel();
    if (!signedIn) saveName(name.trim());
    const show = showRef.current;
    const busy = (b: string): Stage => (signedIn ? { kind: "shows", joining: show, status: null } : { kind: "join", busy: b, status: null, nameError: false });
    setStage(busy("Joining"));
    try {
      const s = await joinOnce((st) => {
        if (epoch.current !== mine) return;
        if (st.kind === "starting") setStage({ kind: "starting", since: st.since });
        else if (st.kind === "rate_limited") setStage(busy("Busy"));
      }, true);
      if (epoch.current !== mine) {
        s.close();
        return;
      }
      attach(s, null);
    } catch (e) {
      if (epoch.current !== mine) return;
      const f = failure(e);
      if (!signedIn) {
        setStage("stop" in f ? { kind: "final", title: f.stop, retry: false } : f.stage);
        return;
      }
      // Signed in: a stop names what happened and leads back (Sign in, or Your shows); a status the
      // person can retry goes on Your shows.
      if ("stop" in f) setStage({ kind: "final", title: f.stop, retry: false, then: f.stop === "Signed out" ? "signin" : "shows" });
      else if (f.stage.kind === "join") setStage({ kind: "shows", joining: null, status: f.stage.status ?? "Server error" });
      else setStage(f.stage);
    }
  };

  /** Signed in: Join on a row of Your shows. */
  const joinShow = (show: string) => {
    showRef.current = show;
    void join();
  };

  const doSignOut = async () => {
    setSigningOut(true);
    const ok = await signOut((url, init) => fetch(url, init));
    setSigningOut(false);
    if (!ok) {
      setStage((st) => (st.kind === "shows" ? { ...st, status: "Sign-out failed" } : st));
      return;
    }
    setMe(null);
    setStage({ kind: "signin" });
  };

  const retryNow = () => {
    if (wake.current) {
      wake.current();
      return;
    }
    // Media failed or stopped: start the reconnect loop again.
    void lost({ kind: "closed" });
  };

  /** Publish on: capture the input (no speech processing), put it on the feed uplink, then tell the
   *  node (the node drops a publisher whose feed carries no audio for 3 s). Off: the reverse. One
   *  change at a time; a replaced capture is always stopped; a refused input says why. */
  const publish = async (feed: number, on: boolean) => {
    const session = sessionRef.current;
    const store = storeRef.current;
    if (!session || !store || publishBusy.current) return;
    publishBusy.current = true;
    try {
      const old = feedRef.current;
      if (!on) {
        store.dispatch({ type: "feed_publish", feed, on: false });
        if (old) {
          setFeed(null);
          await session.setFeedTrack(null).catch(() => {});
          stopStream(old.stream);
        }
        return;
      }
      setFeedStatus(null);
      const r = await getFeedInput(feedInput);
      if (!r.ok) {
        setFeedStatus(r.why === "denied" ? "Input blocked" : "No input");
        return;
      }
      if (sessionRef.current !== session || storeRef.current !== store) {
        stopStream(r.stream);
        return;
      }
      try {
        await session.setFeedTrack(r.stream.getAudioTracks()[0]!);
      } catch {
        stopStream(r.stream);
        setFeedStatus("No input");
        return;
      }
      // Watched before the publish goes out (the store updates its state before listeners run).
      setFeed({ feed, stream: r.stream, retry: "none" });
      store.dispatch({ type: "feed_publish", feed, on: true });
      if (store.get().publishing !== feed) {
        setFeed(null);
        await session.setFeedTrack(null).catch(() => {});
        stopStream(r.stream);
      }
      if (old && old.stream !== r.stream) stopStream(old.stream);
    } finally {
      publishBusy.current = false;
    }
  };

  const leave = () => {
    const f = feedRef.current;
    setFeed(null);
    setFeedStatus(null);
    if (f) stopStream(f.stream);
    epoch.current++;
    wake.current?.();
    sessionRef.current?.close();
    sessionRef.current = null;
    storeRef.current = null;
    setLive(null);
    if (mode.kind === "signed_in") {
      setStage({ kind: "loading" });
      stageRef.current = { kind: "loading" };
      void loadMe();
      return;
    }
    setStage({ kind: "join", busy: null, status: null, nameError: false });
  };

  if (stage.kind === "panel" && live) {
    return (
      <Panel
        store={live.store}
        session={live.session}
        myName={mode.kind === "signed_in" ? (me?.person.name ?? "") : name.trim()}
        signedIn={mode.kind === "signed_in"}
        mic={mic && "stream" in mic ? { stream: mic.stream, label: inputs.find((d) => d.deviceId === mic.deviceId)?.label || "Mic" } : { why: mic && "why" in mic ? mic.why : "absent" }}
        link={link}
        sinkId={sinkId}
        ear={ear}
        onEar={setEar}
        onLeave={leave}
        onRetry={retryNow}
        onAllowMic={() => void acquireMic()}
        inputs={inputs}
        feedInput={feedInput}
        onFeedInput={setFeedInput}
        onPublish={(feed, on) => void publish(feed, on)}
        feedStream={feedStream}
        feedStatus={feedStatus}
      />
    );
  }
  if (stage.kind === "starting") return <StartingCard since={stage.since} />;
  if (stage.kind === "final") {
    if (stage.reload) return <StateCard title={stage.title} action="Reload" onAction={() => location.reload()} />;
    if (stage.then === "signin") return <StateCard title={stage.title} action="Sign in" onAction={() => setStage({ kind: "signin" })} />;
    const back = () => {
      setStage({ kind: "loading" });
      stageRef.current = { kind: "loading" };
      void loadMe();
    };
    if (stage.then === "shows" && !stage.retry) return <StateCard title={stage.title} action="Back" onAction={back} />;
    if (stage.then === "shows") return <StateCard title={stage.title} action="Try again" onAction={back} />;
    return <StateCard title={stage.title} action={stage.retry ? "Try again" : undefined} onAction={() => void join()} />;
  }
  if (stage.kind === "loading") return <main className="gate" aria-busy="true" />;
  if (stage.kind === "signin") return <SignInCard />;
  if (stage.kind === "shows" && me) {
    return <ShowsPage me={me} joining={stage.joining} status={stage.status} signingOut={signingOut} onJoin={joinShow} onSignOut={() => void doSignOut()} />;
  }
  if (mode.kind === "signed_in") return <main className="gate" aria-busy="true" />;
  const j = stage.kind === "join" ? stage : { busy: null, status: null, nameError: false };
  return (
    <JoinCard
      name={name}
      onName={setName}
      mic={mic}
      inputs={inputs}
      onMic={(id) => void acquireMic(id)}
      onAllowMic={() => void acquireMic()}
      outputs={outputs}
      sinkId={sinkId}
      onSink={setSinkId}
      ear={ear}
      onEar={setEar}
      busy={j.busy}
      status={j.status}
      nameError={j.nameError}
      onJoin={() => void join()}
    />
  );
}
