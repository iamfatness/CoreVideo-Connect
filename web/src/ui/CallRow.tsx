import { useEffect, useState, type PointerEvent } from "react";
import type { RosterEntry } from "../protocol/RosterEntry";
import type { Call, PanelEvent } from "../state/panel";
import { Hang, MicOff, Phone } from "./icons";

const mmss = (ms: number) => {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

function Clock({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, []);
  return <span>{mmss(now - since)}</span>;
}

type Props = {
  calls: Call[];
  roster: RosterEntry[];
  me: number;
  canCall: boolean;
  micOk: boolean;
  /** Render the crew row (always in the page, calls or not, so a controller's Mic off keys never
   *  go away); otherwise the call rows. */
  crew?: boolean;
  /** This member may kill other mics: each crew pill gets a Mic off key. */
  controller?: boolean;
  /** Sessions transmitting now (their pill is lit). */
  keyed?: Set<number>;
  /** Sessions killed in the last few seconds (the controller's confirmation). */
  killed?: Set<number>;
  dispatch: (e: PanelEvent) => void;
};

/** The crew row (`crew`), or one row per call. */
export function CallRows({ calls, roster, me, canCall, micOk, crew: crewRow = false, controller = false, keyed, killed, dispatch }: Props) {
  const name = (s: number) => roster.find((r) => r.session === s)?.name ?? "";
  if (crewRow) {
    const crew = roster.filter((r) => r.session !== me);
    return (
      <section className="row" aria-label="Crew">
        <h2>Crew</h2>
        {crew.length === 0 ? (
          <span className="crew-empty">—</span>
        ) : (
          <ul className="crew">
            {crew.map((p) => (
              <li key={p.session} className={controller ? "pp" : undefined} data-keyed={keyed?.has(p.session) ? "on" : "off"} data-killed={killed?.has(p.session) ? "on" : "off"}>
                <button
                  className="person"
                  type="button"
                  aria-label={`Call ${p.name}`}
                  aria-disabled={canCall ? undefined : "true"}
                  onClick={() => canCall && dispatch({ type: "call_start", to: p.session })}
                >
                  <span className="dot" aria-hidden="true" />
                  {p.name}
                </button>
                {controller && (
                  <button className="kill" type="button" aria-label={`Mic off ${p.name}`} aria-disabled={canCall ? undefined : "true"} onClick={() => canCall && dispatch({ type: "mic_kill", session: p.session })}>
                    <MicOff />
                    <span>Mic off</span>
                  </button>
                )}
              </li>
            ))}
          </ul>
        )}
      </section>
    );
  }
  return (
    <>
      {calls.map((c) => {
        const who = name(c.peer);
        if (c.state === "ringing" && c.dir === "in") {
          return (
            <section key={c.call} className="row" role="alert" aria-label={`Call from ${who}`}>
              <h2>Call</h2>
              <div className="call ringing">
                <Phone ring />
                <div>
                  <div className="who">{who}</div>
                </div>
                <div className="acts">
                  <button className="btn go" type="button" disabled={c.answering} onClick={() => dispatch({ type: "call_answer", call: c.call })}>
                    <Phone />
                    Answer
                  </button>
                  <button className="btn stop" type="button" onClick={() => dispatch({ type: "call_end", call: c.call })}>
                    Decline
                  </button>
                </div>
              </div>
            </section>
          );
        }
        const down = (e: PointerEvent<HTMLButtonElement>) => {
          if (e.button !== 0 || !micOk) return;
          e.preventDefault();
          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            /* best effort */
          }
          dispatch({ type: "call_press", call: c.call, at: performance.now() });
        };
        const up = () => dispatch({ type: "call_release", call: c.call, at: performance.now() });
        return (
          <section key={c.call} className="row" aria-label={`Call with ${who}`}>
            <h2>Call</h2>
            <div className="call">
              <Phone />
              <div>
                <div className="who">{who}</div>
                <div className="role">{c.state === "active" ? <Clock since={c.since} /> : "Calling"}</div>
              </div>
              <div className="acts">
                {c.state === "active" && (
                  <button
                    className="talk calltalk"
                    type="button"
                    aria-pressed={c.key ? "true" : "false"}
                    aria-disabled={micOk ? undefined : "true"}
                    aria-keyshortcuts="`"
                    onPointerDown={down}
                    onPointerUp={up}
                    onPointerCancel={up}
                    onLostPointerCapture={up}
                    onKeyDown={(e) => {
                      if (e.key !== " " && e.key !== "Enter") return;
                      e.preventDefault();
                      if (e.repeat || !micOk) return;
                      // Keyboard: a tap toggles (press + immediate release latches or unlatches).
                      const at = performance.now();
                      dispatch({ type: "call_press", call: c.call, at });
                      dispatch({ type: "call_release", call: c.call, at });
                    }}
                  >
                    <span>
                      Talk<span className="vh"> to {who}</span>
                    </span>
                    <small>{c.key?.mode === "latched" ? "Latched" : c.key ? "Talking" : ""}</small>
                    <kbd aria-hidden="true">`</kbd>
                  </button>
                )}
                <button className="btn stop" type="button" aria-label="Hang up" onClick={() => dispatch({ type: "call_end", call: c.call })}>
                  <Hang />
                  <span className="label">Hang up</span>
                </button>
              </div>
            </div>
          </section>
        );
      })}
    </>
  );
}
