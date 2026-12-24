// Guest join (/j#<code>) through the Worker, then the panel. The code is read from the URL fragment
// only and travels in a POST body, never in a URL.
import { useCallback, useEffect, useRef, useState } from "react";
import { browserPlaceDeps, connectGuest, JoinFailure, placeGuest, type JoinStatus } from "./net/join";
import { canPickOutput, getMic, listDevices, stopStream } from "./net/media";
import { ConnectSession, SessionError, type SessionEnd } from "./net/session";
import { JoinCard, StartingCard, StateCard, type MicChoice } from "./pages/Join";
import { Panel, type LinkView } from "./pages/Panel";
import { linkCode } from "./net/link";
import { initialPanel, type PanelState } from "./state/panel";
import { PanelStore } from "./state/store";

declare global {
  interface Window {
    /** Set by testhooks.ts in e2e builds only. */
    __connectHooks?: { session: (s: ConnectSession) => void };
  }
}

type Stage =
  | { kind: "join"; busy: string | null; status: string | null; nameError: boolean }
  | { kind: "starting"; since: number }
  | { kind: "final"; title: string; retry: boolean }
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
        return { stop: "Update required" };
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
  const [live, setLive] = useState<{ session: ConnectSession | null; store: PanelStore } | null>(null);
  const [link, setLink] = useState<LinkView>({ kind: "up" });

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
    }
    session.onMessage((msg) => store.dispatch({ type: "server", msg, at: Date.now() }));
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
      setLink({ kind: "stopped", status: e.code === "not_a_member" ? "Not on this show" : "Update required" });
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

  const leave = () => {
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
        onLeave={leave}
        onRetry={retryNow}
        onAllowMic={() => void acquireMic()}
      />
    );
  }
  if (stage.kind === "starting") return <StartingCard since={stage.since} />;
  if (stage.kind === "final") return <StateCard title={stage.title} action={stage.retry ? "Try again" : undefined} onAction={() => void join()} />;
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
      busy={j.busy}
      status={j.status}
      nameError={j.nameError}
      onJoin={() => void join()}
    />
  );
}
