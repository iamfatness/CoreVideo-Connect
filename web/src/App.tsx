// Guest join (/j#<code>) through the Worker, then the panel. The code is read from the URL fragment
// only and travels in a POST body, never in a URL.
import { useCallback, useEffect, useRef, useState } from "react";
import { browserPlaceDeps, connectGuest, JoinFailure, placeGuest, type JoinStatus } from "./net/join";
import { readEar, saveEar, type Ear, type EarGains } from "./net/ear";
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
  | { kind: "final"; title: string; retry: boolean; reload?: boolean }
  | { kind: "panel" };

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
  const code = linkCode(location.hash);
  const [stage, setStage] = useState<Stage>({ kind: "join", busy: null, status: null, nameError: false });
  const [name, setName] = useState(readName);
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

  useEffect(() => {
    void acquireMic();
  }, [acquireMic]);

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
        const p = placeGuest(code ?? "", nameRef.current.trim(), browserPlaceDeps(onStatus), { fresh: first });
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
          setLink({ kind: "stopped", status: f.stop });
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
    saveName(name.trim());
    setStage({ kind: "join", busy: "Joining", status: null, nameError: false });
    try {
      const s = await joinOnce((st) => {
        if (epoch.current !== mine) return;
        if (st.kind === "starting") setStage({ kind: "starting", since: st.since });
        else if (st.kind === "rate_limited") setStage({ kind: "join", busy: "Busy", status: null, nameError: false });
      }, true);
      if (epoch.current !== mine) {
        s.close();
        return;
      }
      attach(s, null);
    } catch (e) {
      if (epoch.current !== mine) return;
      const f = failure(e);
      setStage("stop" in f ? { kind: "final", title: f.stop, retry: false } : f.stage);
    }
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
    setStage({ kind: "join", busy: null, status: null, nameError: false });
  };

  if (code === null) return <StateCard title="Link not valid" />;
  if (!code) return <StateCard title="No link" />;

  if (stage.kind === "panel" && live) {
    return (
      <Panel
        store={live.store}
        session={live.session}
        myName={name.trim()}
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
    return <StateCard title={stage.title} action={stage.retry ? "Try again" : undefined} onAction={() => void join()} />;
  }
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
