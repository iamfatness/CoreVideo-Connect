import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { stoppedAction, type StoppedLink } from "../ui/stopped";
import type { ConnectSession } from "../net/session";
import { EarRouter, type Ear } from "../net/ear";
import { meter } from "../net/media";
import { activeCall, callSignalFlashing, callSignalFrom, canTalk, ifbToMe, keyedSessions, ringingFrom, SIGNAL_EVERY_MS, SIGNAL_FLASH_MS, stripChannel } from "../state/panel";
import type { PanelStore } from "../state/store";
import { CallRows } from "../ui/CallRow";
import { FeedRow } from "../ui/FeedRow";
import { Leave, Link, LinkOff, Mark, Mic, MicOff } from "../ui/icons";
import { IfbEar, IfbKeys } from "../ui/IfbRow";
import { ALL_TALK_CODE, ifbForCode, REPLY_CODE, stripForCode } from "../ui/keys";
import { ProKeys } from "../ui/ProKeys";
import { Ringer, ringLabel } from "../ui/ring";
import { Signaller } from "../ui/signal";
import { tallyAttr, TallyChip, TallyFrame } from "../ui/TallyEdge";
import { Tile } from "../ui/Tile";
import { EarPicker } from "../ui/EarPicker";

/** The control link as the operator sees it. */
export type LinkView =
  | { kind: "up" }
  | { kind: "reconnecting"; attempt: number }
  | { kind: "media" }
  | StoppedLink;

type Props = {
  /** Signed in: the person's name stays in the top bar on phones too. */
  signedIn?: boolean;
  store: PanelStore;
  session: ConnectSession | null;
  myName: string;
  mic: { stream: MediaStream; label: string } | { why: "denied" | "absent" };
  link: LinkView;
  sinkId: string;
  /** Comms ear (Both, or the whole mix folded to mono in one ear). */
  ear: Ear;
  onEar: (e: Ear) => void;
  onLeave: () => void;
  onRetry: () => void;
  onAllowMic: () => void;
  /** Audio inputs, for a feed's input. */
  inputs: MediaDeviceInfo[];
  feedInput: string;
  onFeedInput: (deviceId: string) => void;
  /** Start or stop publishing a feed (App owns the capture and the feed track). */
  onPublish: (feed: number, on: boolean) => void;
  /** The feed capture while publishing (the publisher's input meter). */
  feedStream: MediaStream | null;
  /** Why the last publish could not start ("Input blocked", "No input"), or null. */
  feedStatus: string | null;
};

/** Phones, portrait (the container query's 720 px) or landscape (short, as the compact call row):
 *  the pro keys move into the sticky dock as compact keys (R37). */
const PHONE = "(max-width: 720px), (max-height: 520px)";
function usePhone(): boolean {
  const [phone, setPhone] = useState(() => typeof matchMedia === "function" && matchMedia(PHONE).matches);
  useEffect(() => {
    if (typeof matchMedia !== "function") return;
    const m = matchMedia(PHONE);
    const on = () => setPhone(m.matches);
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  }, []);
  return phone;
}

/** Hold to talk on the active private call (the key left of 1; tap under 260 ms latches). */
const CALL_KEY_CODE = "Backquote";
/** A controller's Mic off key stays confirmed this long after the kill. */
const KILL_SHOWN_MS = 3_000;

const typing = (t: EventTarget | null) =>
  t instanceof HTMLElement && (t.isContentEditable || t.matches("input:not([type=range]):not([type=button]):not([type=radio]), select, textarea"));

export function Panel({ signedIn = false, store, session, myName, mic, link, sinkId, ear, onEar, onLeave, onRetry, onAllowMic, inputs, feedInput, onFeedInput, onPublish, feedStream, feedStatus }: Props) {
  const phone = usePhone();
  const s = useSyncExternalStore(store.subscribe, store.get);
  const appRef = useRef<HTMLDivElement>(null);
  const audioRef = useRef<HTMLAudioElement>(null);
  const sinkRef = useRef(sinkId);
  sinkRef.current = sinkId;
  const earRef = useRef(ear);
  earRef.current = ear;
  const [rtt, setRtt] = useState<number | null>(null);
  const micStream = "stream" in mic ? mic.stream : null;

  // Keyboard: talk keys on the whole page; Esc is Off; Backquote talks on the active call; R replies;
  // A is all-talk (held; Shift+A latches); Z X C V B N M key the IFBs (Shift latches).
  useEffect(() => {
    let callHeld: number | null = null;
    const ifbHeld = new Map<string, number>();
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
      if (e.code === REPLY_CODE) {
        e.preventDefault();
        if (!e.repeat) store.dispatch({ type: "reply_press", at: performance.now() });
        return;
      }
      if (e.code === ALL_TALK_CODE) {
        e.preventDefault();
        if (!e.repeat) store.dispatch(e.shiftKey ? { type: "all_latch" } : { type: "all_press", at: performance.now() });
        return;
      }
      const fi = ifbForCode(e.code);
      if (fi !== null) {
        const ifb = store.get().ifbs[fi - 1];
        if (!ifb) return;
        e.preventDefault();
        if (e.repeat) return;
        ifbHeld.set(e.code, ifb.id);
        store.dispatch(e.shiftKey ? { type: "ifb_latch", ifb: ifb.id } : { type: "ifb_press", ifb: ifb.id, at: performance.now() });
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
      if (e.code === REPLY_CODE) {
        store.dispatch({ type: "reply_release", at: performance.now() });
        return;
      }
      if (e.code === ALL_TALK_CODE) {
        store.dispatch({ type: "all_release", at: performance.now() });
        return;
      }
      const ifb = ifbHeld.get(e.code);
      if (ifb !== undefined) {
        ifbHeld.delete(e.code);
        store.dispatch({ type: "ifb_release", ifb, at: performance.now() });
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

  // The call bar lies over the foot of the page: its measured height (it grows with a second call, up
  // to 40% of the screen) is the grid's bottom padding (`--callbar`), so the last strip can always be
  // scrolled clear of it. Padding below the grid moves nothing above it.
  const callbarRef = useRef<HTMLDivElement>(null);
  const hasCalls = s.calls.length > 0;
  useEffect(() => {
    const app = appRef.current;
    const bar = callbarRef.current;
    if (!app) return;
    if (!bar) {
      app.style.setProperty("--callbar", "0px");
      return;
    }
    const set = () => app.style.setProperty("--callbar", `${Math.ceil(bar.getBoundingClientRect().height)}px`);
    set();
    const ro = new ResizeObserver(set);
    ro.observe(bar);
    return () => ro.disconnect();
  }, [hasCalls]);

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
    void earRouter.current?.setSink(sinkId);
  }, [sinkId, session]);
  // Comms ear: Left / Right fold the mix to mono in one ear (Web Audio); Both leaves the element as it is.
  const earRouter = useRef<EarRouter | null>(null);
  useEffect(() => {
    const r = new EarRouter();
    earRouter.current = r;
    void r.setSink(sinkRef.current);
    window.__connectHooks?.ear?.(() => ({ ear: r.choice, gains: r.gains, elementMuted: audioRef.current?.muted ?? false, ...r.debug }));
    return () => {
      r.close();
      earRouter.current = null;
    };
  }, []);
  useEffect(() => {
    earRouter.current?.attach(session?.remoteAudio ?? null, audioRef.current);
  }, [session]);
  useEffect(() => {
    earRouter.current?.setEar(ear);
    if (ringer.current) ringer.current.ear = ear;
  }, [ear]);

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
  const [ringAudible, setRingAudible] = useState(true);
  useEffect(() => {
    if (!ringing) {
      ringer.current?.stop();
      setRingAudible(true);
      return;
    }
    ringer.current ??= new Ringer();
    ringer.current.ear = earRef.current;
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

  // Call signals: each one received plays the tone once, flashes its strip for 3 s, then holds until
  // acknowledged (R41). The panel re-renders when a flash ends, when its own Call keys come back
  // after the 3 s limit, and when a controller's kill confirmation ends.
  const [clock, setClock] = useState(() => ({ wall: Date.now(), mono: performance.now() }));
  const tick = () => setClock({ wall: Date.now(), mono: performance.now() });
  const signaller = useRef<Signaller | null>(null);
  useEffect(() => () => signaller.current?.close(), []);
  const heardSignals = useRef(new Set<string>());
  const [tones, setTones] = useState(0);
  useEffect(() => {
    tick();
    let fresh = false;
    for (const [ch, sig] of Object.entries(s.signals)) {
      const k = `${ch}:${sig.at}:${sig.from}`;
      if (heardSignals.current.has(k)) continue;
      heardSignals.current.add(k);
      if (Date.now() - sig.at < SIGNAL_FLASH_MS) fresh = true;
    }
    if (fresh) {
      signaller.current ??= new Signaller();
      void signaller.current.play(sinkRef.current, earRef.current).then((audible) => audible && setTones((n) => n + 1));
    }
    const id = setTimeout(tick, SIGNAL_FLASH_MS + 50);
    return () => clearTimeout(id);
  }, [s.signals]);
  useEffect(() => {
    if (s.signalSentAt === null) return;
    tick();
    const id = setTimeout(tick, SIGNAL_EVERY_MS + 50);
    return () => clearTimeout(id);
  }, [s.signalSentAt]);
  useEffect(() => {
    if (Object.keys(s.kills).length === 0) return;
    tick();
    const id = setTimeout(tick, KILL_SHOWN_MS + 50);
    return () => clearTimeout(id);
  }, [s.kills]);

  const name = (sess: number) => s.roster.find((r) => r.session === sess)?.name ?? "";
  const keyed = s.channels.filter((c) => s.talk[c.channel.id]).map((c) => c.channel.name);
  const callKeyed = s.calls.filter((c) => c.key).map((c) => name(c.peer));
  const ifbKeyed = s.ifbs.filter((f) => s.ifbKeys[f.id]).map((f) => `IFB ${f.talent || f.name}`);
  const liveLabel = [...(s.allTalk ? ["All talk"] : []), ...keyed, ...ifbKeyed, ...callKeyed].join(" + ");
  const up = s.link === "up" && link.kind === "up";
  const canKey = up && s.mic === "ok";
  const transmitting = keyedSessions(s);
  const killedRecently = new Set(
    Object.entries(s.kills)
      .filter(([, at]) => clock.wall - at < KILL_SHOWN_MS)
      .map(([k]) => Number(k)),
  );
  const inEar = ifbToMe(s);
  const ducked = inEar.length > 0;
  const ifbBusy = new Set(
    Object.entries(s.ifbTalking)
      .filter(([, v]) => v.some((x) => x !== s.session))
      .map(([k]) => Number(k)),
  );
  const signalLocked = s.signalSentAt !== null && clock.mono - s.signalSentAt < SIGNAL_EVERY_MS;

  // Reply: who and what the key answers now. A target whose session left renders without a name.
  const r = s.reply;
  const replyCh = r?.type === "channel" ? s.channels.find((c) => c.channel.id === r.channel) : undefined;
  const replyCall = r?.type === "call" ? s.calls.find((c) => c.call === r.call && c.state === "active") : undefined;
  const replyWho = r ? name(r.from) : "";
  const replyWhat = replyCh ? replyCh.channel.name : r?.type === "call" ? "Call" : "";
  const replyEnabled = r?.type === "channel" ? canTalk(s, r.channel) : replyCall !== undefined;
  const held = s.replyHeld;
  const replyOn = held === null ? null : held.type === "channel" ? (s.talk[held.channel] ?? null) : (s.calls.find((c) => c.call === held.call)?.key ?? null);
  const showReply = s.channels.some((c) => c.talk);
  const reload = s.reload || (link.kind === "stopped" && link.reload === true);
  const killer = s.killedBy === null ? "" : name(s.killedBy);

  const proKeys = (
    <ProKeys
      reply={r}
      replyWho={replyWho}
      replyWhat={replyWhat}
      replyColor={replyCh?.channel.color}
      replyEnabled={replyEnabled}
      replyOn={replyOn}
      showReply={showReply}
      allTalkGrant={s.allTalkGrant}
      allTalk={s.allTalk}
      hasIfbs={s.ifbs.length > 0}
      canKey={canKey}
      compact={phone}
      dispatch={store.dispatch}
    >
      <IfbKeys ifbs={s.ifbs} keys={s.ifbKeys} busy={ifbBusy} canKey={canKey} dispatch={store.dispatch} />
    </ProKeys>
  );

  return (
    <div
      ref={appRef}
      className="app"
      data-live={liveLabel ? "on" : "off"}
      data-link={up ? "up" : "down"}
      data-mic={micStream ? "ok" : "none"}
      data-ring={ringing ? "on" : "off"}
      data-ring-audible={silentRing ? "no" : "yes"}
      data-tally={tallyAttr(s.tally)}
      data-killed={s.killedBy !== null ? "on" : "off"}
      data-signal-tones={tones}
    >
      <TallyFrame tally={s.tally} />
      <audio ref={audioRef} autoPlay />
      {/* The dock never scrolls away: mic state, alerts and calls stay in view (esp. on a phone). */}
      <div className="dock">
        <header className="top">
          <div className="brand">
            <Mark />
            <h1 className="show">{s.showName}</h1>
          </div>
          <span className={signedIn ? "me me-signed" : "me"} data-testid="me">
            <b>{myName}</b>
            {s.role && ` · ${s.role}`}
          </span>
          <TallyChip tally={s.tally} />
          <IfbEar names={ducked ? inEar.map(name) : null} />
          <span className="br" aria-hidden="true" />
          <span className="spacer" />
          <span className="keys" aria-hidden="true">
            <kbd>1</kbd>–<kbd>9</kbd> Talk <kbd>⇧</kbd> Latch <kbd>Esc</kbd> Off
          </span>
          <EarPicker ear={ear} onEar={onEar} compact />
          {micStream ? (
            <span className="chip micchip" data-testid="mic-chip">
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
          {/* Mic killed by a controller: over the top bar (nothing below moves), until the next press. */}
          {s.killedBy !== null && (
            <div className="killbar" role="alert">
              <MicOff />
              <span>{killer ? `Mic off · ${killer}` : "Mic off"}</span>
              <button className="ok" type="button" onClick={() => store.dispatch({ type: "kill_dismiss" })}>
                OK
              </button>
            </div>
          )}
        </header>
        {reload && (
          <div className="alertbar bad" role="alert">
            <LinkOff />
            <span>Update required</span>
            <button className="btn" type="button" onClick={() => location.reload()}>
              Reload
            </button>
          </div>
        )}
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
        {link.kind === "stopped" && !reload && (
          <div className="alertbar bad" role="alert">
            <LinkOff />
            <span>{link.status}</span>
            {stoppedAction(link) === "signin" && (
              <a className="btn" href="/">
                Sign in
              </a>
            )}
            {stoppedAction(link) === "retry" && (
              <button className="btn" type="button" onClick={onRetry}>
                Retry
              </button>
            )}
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
        {/* On a phone the pro keys ride in the dock (compact, R37), so IFB is never scrolled away. */}
        {phone && proKeys}
      </div>
      {/* Calls lie over the foot of the page (fixed, never scrolled away): starting or ending a call
          moves no strip and no key. */}
      {s.calls.length > 0 && (
        <div className="callbar" ref={callbarRef}>
          <CallRows calls={s.calls} roster={s.roster} me={s.session} canCall={up} micOk={canKey} dispatch={store.dispatch} />
        </div>
      )}
      {/* The crew stays in the page during calls too: a controller's Mic off keys never go away. */}
      <CallRows
        crew
        calls={s.calls}
        roster={s.roster}
        me={s.session}
        canCall={up}
        micOk={canKey}
        controller={s.controller}
        keyed={transmitting}
        killed={killedRecently}
        dispatch={store.dispatch}
      />
      {!phone && proKeys}
      <FeedRow
        feeds={s.feeds}
        listen={s.feedListen}
        live={s.feedLive}
        publishing={s.publishing}
        busy={s.feedBusy}
        ducked={ducked}
        inputs={inputs}
        feedInput={feedInput}
        onFeedInput={onFeedInput}
        canPublish={up}
        onPublish={onPublish}
        meterStream={feedStream}
        status={feedStatus}
        dispatch={store.dispatch}
      />
      <main className="grid">
        {s.channels.map((c, i) => {
          const id = c.channel.id;
          const sessions = s.talking[id] ?? [];
          const from = callSignalFrom(s, id);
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
              signalFrom={from === null ? null : name(from)}
              signalFlashing={callSignalFlashing(s, id, clock.wall)}
              signalRefused={s.signalRefused === id && signalLocked}
              signalSent={signalLocked && s.signalOut?.channel === id}
              canSignal={up && c.talk && !signalLocked}
              dispatch={store.dispatch}
            />
          );
        })}
      </main>
    </div>
  );
}
