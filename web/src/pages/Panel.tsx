import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ConnectSession } from "../net/session";
import { meter } from "../net/media";
import { activeCall, canTalk, ringingFrom, stripChannel } from "../state/panel";
import type { PanelStore } from "../state/store";
import { CallRows } from "../ui/CallRow";
import { Leave, Link, LinkOff, Mark, Mic, MicOff } from "../ui/icons";
import { stripForCode } from "../ui/keys";
import { Ringer, ringLabel } from "../ui/ring";
import { Tile } from "../ui/Tile";

/** The control link as the operator sees it. */
export type LinkView =
  | { kind: "up" }
  | { kind: "reconnecting"; attempt: number }
  | { kind: "media" }
  | { kind: "stopped"; status: string };

type Props = {
  store: PanelStore;
  session: ConnectSession | null;
  myName: string;
  mic: { stream: MediaStream; label: string } | { why: "denied" | "absent" };
  link: LinkView;
  sinkId: string;
  onLeave: () => void;
  onRetry: () => void;
  onAllowMic: () => void;
};

/** Hold to talk on the active private call (the key left of 1; tap under 260 ms latches). */
const CALL_KEY_CODE = "Backquote";

const typing = (t: EventTarget | null) =>
  t instanceof HTMLElement && (t.isContentEditable || t.matches("input:not([type=range]):not([type=button]), select, textarea"));

export function Panel({ store, session, myName, mic, link, sinkId, onLeave, onRetry, onAllowMic }: Props) {
  const s = useSyncExternalStore(store.subscribe, store.get);
  const appRef = useRef<HTMLDivElement>(null);
  const audioRef = useRef<HTMLAudioElement>(null);
  const [rtt, setRtt] = useState<number | null>(null);
  const micStream = "stream" in mic ? mic.stream : null;

  // Keyboard: talk keys on the whole page; Esc is Off; Backquote talks on the active call.
  useEffect(() => {
    let callHeld: number | null = null;
    const down = (e: KeyboardEvent) => {
      if (e.code === "Escape") {
        // Off works from anywhere, even mid-typing: the way out of every open mic.
        store.dispatch({ type: "release_all" });
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey || typing(e.target)) return;
      if (e.code === CALL_KEY_CODE) {
        e.preventDefault();
        const call = activeCall(store.get());
        if (e.repeat || call === null) return;
        callHeld = call;
        store.dispatch({ type: "call_press", call, at: performance.now() });
        return;
      }
      const n = stripForCode(e.code);
      if (n === null) return;
      const ch = stripChannel(store.get(), n);
      if (ch === null) return;
      e.preventDefault();
      if (e.repeat) return;
      store.dispatch(e.shiftKey ? { type: "latch", channel: ch } : { type: "press", channel: ch, at: performance.now() });
    };
    const up = (e: KeyboardEvent) => {
      if (e.code === CALL_KEY_CODE && callHeld !== null) {
        store.dispatch({ type: "call_release", call: callHeld, at: performance.now() });
        callHeld = null;
        return;
      }
      const n = stripForCode(e.code);
      const ch = n === null ? null : stripChannel(store.get(), n);
      if (ch !== null) store.dispatch({ type: "release", channel: ch, at: performance.now() });
    };
    const blur = () => store.dispatch({ type: "release_momentary" });
    const hidden = () => document.visibilityState === "hidden" && blur();
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("blur", blur);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("blur", blur);
      document.removeEventListener("visibilitychange", hidden);
    };
  }, [store]);

  // The personal mix.
  useEffect(() => {
    const a = audioRef.current;
    if (!a) return;
    a.srcObject = session?.remoteAudio ?? null;
    if (session) void a.play().catch(() => {});
  }, [session]);
  useEffect(() => {
    const a = audioRef.current as (HTMLAudioElement & { setSinkId?: (id: string) => Promise<void> }) | null;
    // "" is the system default output.
    if (a?.setSinkId) void a.setSinkId(sinkId).catch(() => {});
  }, [sinkId, session]);

  useEffect(() => {
    if (!micStream || !appRef.current) return;
    return meter(micStream, appRef.current);
  }, [micStream]);

  useEffect(() => {
    const id = setInterval(() => setRtt(session?.rtt ?? null), 1000);
    return () => clearInterval(id);
  }, [session]);

  // Incoming call: ring (on the panel's output device) and flag the tab title until it is answered,
  // declined, ended or RING_TIMEOUT_MS passes.
  const [now, setNow] = useState(() => Date.now());
  const incoming = s.calls.some((c) => c.dir === "in" && c.state === "ringing");
  useEffect(() => {
    if (!incoming) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, [incoming]);
  const ringer = useRef<Ringer | null>(null);
  useEffect(() => () => ringer.current?.close(), []);
  const caller = ringingFrom(s, now);
  const ringing = caller !== null;
  const sinkRef = useRef(sinkId);
  sinkRef.current = sinkId;
  const [ringAudible, setRingAudible] = useState(true);
  useEffect(() => {
    if (!ringing) {
      ringer.current?.stop();
      setRingAudible(true);
      return;
    }
    ringer.current ??= new Ringer();
    let alive = true;
    void ringer.current.start(sinkRef.current).then((audible) => alive && setRingAudible(audible));
    return () => {
      alive = false;
    };
  }, [ringing]);
  // Re-checked every tick while ringing: a gesture can unlock audio mid-ring.
  useEffect(() => {
    if (ringing && ringer.current) setRingAudible(ringer.current.audible);
  }, [now, ringing]);
  // The output device can change mid-ring.
  useEffect(() => {
    if (ringer.current?.ringing) void ringer.current.setSink(sinkId);
  }, [sinkId]);
  // Tab title while ringing; when the ring cannot be heard it flips, so the tab itself pulses.
  const silentRing = ringing && !ringAudible;
  useEffect(() => {
    if (!ringing) return;
    const base = document.title;
    const label = ringLabel(caller ?? "");
    const full = `${label} · ${base}`;
    document.title = full;
    let flip = false;
    const id = silentRing
      ? setInterval(() => {
          flip = !flip;
          document.title = flip ? label : full;
        }, 800)
      : undefined;
    return () => {
      clearInterval(id);
      document.title = base;
    };
  }, [ringing, caller, silentRing]);

  const name = (sess: number) => s.roster.find((r) => r.session === sess)?.name ?? "";
  const keyed = s.channels.filter((c) => s.talk[c.channel.id]).map((c) => c.channel.name);
  const callKeyed = s.calls.filter((c) => c.key).map((c) => name(c.peer));
  const liveLabel = [...keyed, ...callKeyed].join(" + ");
  const up = s.link === "up" && link.kind === "up";

  return (
    <div
      ref={appRef}
      className="app"
      data-live={liveLabel ? "on" : "off"}
      data-link={up ? "up" : "down"}
      data-mic={micStream ? "ok" : "none"}
      data-ring={ringing ? "on" : "off"}
      data-ring-audible={silentRing ? "no" : "yes"}
    >
      <audio ref={audioRef} autoPlay />
      {/* The dock never scrolls away: mic state, alerts and calls stay in view (esp. on a phone). */}
      <div className="dock">
        <header className="top">
          <div className="brand">
            <Mark />
            <h1 className="show">{s.showName}</h1>
          </div>
          <span className="me">
            <b>{myName}</b>
          </span>
          <span className="spacer" />
          <span className="keys" aria-hidden="true">
            <kbd>1</kbd>–<kbd>9</kbd> Talk <kbd>⇧</kbd> Latch <kbd>Esc</kbd> Off
          </span>
          {micStream ? (
            <span className="chip" data-testid="mic-chip">
              <Mic />
              <b>{"label" in mic ? mic.label : ""}</b>
              <span className="meter" aria-hidden="true">
                <i />
              </span>
            </span>
          ) : (
            <span className="chip status-bad" data-testid="mic-chip">
              <MicOff />
              <b className="status-bad">Listen only</b>
            </span>
          )}
          {up ? (
            <span className="chip">
              <span className="status-ok">
                <Link />
              </span>
              <b>{rtt === null ? "—" : `${Math.round(rtt)} ms`}</b>
            </span>
          ) : (
            <span className="chip">
              <span className="status-bad">
                <LinkOff />
              </span>
              <b>Offline</b>
            </span>
          )}
          <button className="leave" type="button" aria-label="Leave" onClick={onLeave}>
            <Leave />
            <span>Leave</span>
          </button>
          <div className="livebar" role="status" aria-hidden={liveLabel ? undefined : "true"}>
            <Mic />
            <span>Mic on</span>
            <span data-live-label>{liveLabel}</span>
            <span className="meter" aria-hidden="true">
              <i />
            </span>
            <button className="off" type="button" aria-keyshortcuts="Escape" onClick={() => store.dispatch({ type: "release_all" })}>
              Off
            </button>
          </div>
        </header>
        {link.kind === "reconnecting" && (
          <div className="alertbar bad" role="alert">
            <LinkOff />
            <span>Reconnecting · attempt {link.attempt}</span>
            <button className="btn" type="button" onClick={onRetry}>
              Retry now
            </button>
          </div>
        )}
        {link.kind === "media" && (
          <div className="alertbar bad" role="alert">
            <LinkOff />
            <span>Audio did not connect</span>
            <button className="btn" type="button" onClick={onRetry}>
              Retry
            </button>
          </div>
        )}
        {link.kind === "stopped" && (
          <div className="alertbar bad" role="alert">
            <LinkOff />
            <span>{link.status}</span>
            <button className="btn" type="button" onClick={onRetry}>
              Retry
            </button>
          </div>
        )}
        {!micStream && (
          <div className="alertbar bad" role="alert">
            <MicOff />
            <span>{"why" in mic && mic.why === "absent" ? "No mic" : "Mic blocked"}</span>
            <button className="btn" type="button" onClick={onAllowMic}>
              Allow mic
            </button>
          </div>
        )}
        {s.calls.length > 0 && <CallRows calls={s.calls} roster={s.roster} me={s.session} canCall={up} micOk={up && s.mic === "ok"} dispatch={store.dispatch} />}
      </div>
      {s.calls.length === 0 && <CallRows calls={s.calls} roster={s.roster} me={s.session} canCall={up} micOk={up && s.mic === "ok"} dispatch={store.dispatch} />}
      <main className="grid">
        {s.channels.map((c, i) => {
          const id = c.channel.id;
          const sessions = s.talking[id] ?? [];
          return (
            <Tile
              key={id}
              strip={i + 1}
              view={c}
              talk={s.talk[id]}
              canTalk={canTalk(s, id)}
              listen={s.listen[id]}
              talkers={sessions
                .filter((x) => x !== s.session)
                .map(name)
                .filter(Boolean)
                .join(", ")}
              active={sessions.length > 0}
              micMissing={!micStream}
              dispatch={store.dispatch}
            />
          );
        })}
      </main>
    </div>
  );
}
