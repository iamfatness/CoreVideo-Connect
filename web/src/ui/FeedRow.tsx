// The Feeds row: one card per program feed this member may hear or publish. Listening is the quiet
// normal state (as on a strip); a feed without a source is loud ("No source", dashed, dimmed), and a
// feed ducked under an IFB says so. A publisher picks the input and presses Publish.

import { useEffect, useRef, type CSSProperties } from "react";
import { meter } from "../net/media";
import type { FeedView } from "../protocol/FeedView";
import { MAX_LEVEL_DB, MIN_LEVEL_DB, type FeedListen, type PanelEvent } from "../state/panel";
import { Ear, EarOff, Program } from "./icons";

const fmtDb = (db: number) => `${db > 0 ? "+" : db < 0 ? "−" : ""}${Math.abs(Math.round(db))} dB`;
const fmtPan = (p: number) => (Math.abs(p) < 0.005 ? "C" : `${p < 0 ? "L" : "R"} ${Math.round(Math.abs(p) * 100)}`);

export type FeedRowProps = {
  feeds: FeedView[];
  listen: Record<number, FeedListen>;
  live: number[];
  publishing: number | null;
  busy: number | null;
  /** An IFB is keyed into this member's ear: every feed it hears is ducked. */
  ducked: boolean;
  inputs: MediaDeviceInfo[];
  feedInput: string;
  onFeedInput: (deviceId: string) => void;
  canPublish: boolean;
  onPublish: (feed: number, on: boolean) => void;
  /** The publisher's capture, metered on its card while publishing. */
  meterStream: MediaStream | null;
  /** Why the last publish did not start ("Input blocked", "No input"), or null. */
  status: string | null;
  dispatch: (e: PanelEvent) => void;
};

/** The feed input's level while publishing (the same meter as the mic chip). */
function InputMeter({ stream }: { stream: MediaStream }) {
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => (ref.current ? meter(stream, ref.current) : undefined), [stream]);
  return (
    <span className="meter" ref={ref} aria-hidden="true">
      <i />
    </span>
  );
}

export function FeedRow(p: FeedRowProps) {
  if (p.feeds.length === 0) return null;
  return (
    <section className="row feedsrow" aria-label="Feeds">
      <h2>Feeds</h2>
      <ul className="feeds">
        {p.feeds.map((f) => {
          const l = p.listen[f.id];
          const isLive = p.live.includes(f.id);
          const mine = p.publishing === f.id;
          const level = l?.level_db ?? f.level_db;
          const pan = l?.pan ?? f.pan;
          const pct = ((level - MIN_LEVEL_DB) / (MAX_LEVEL_DB - MIN_LEVEL_DB)) * 100;
          const status = mine ? (isLive ? "Sending" : "No audio") : isLive ? "Live" : "No source";
          const bad = !isLive;
          return (
            <li
              key={f.id}
              className="feed"
              data-feed={f.id}
              data-live={isLive ? "on" : "off"}
              data-listening={l?.on ? "on" : "off"}
              data-publishing={mine ? "on" : "off"}
              data-ducked={p.ducked && l?.on ? "on" : "off"}
              style={{ "--c": f.color } as CSSProperties}
              aria-label={f.name}
            >
              <header>
                <span className="sw" aria-hidden="true">
                  <Program />
                </span>
                <h3>{f.name}</h3>
                {p.ducked && l?.on && <span className="duck">Duck</span>}
                <span className={`fstate${bad ? " status-bad" : ""}`} role="status">
                  <i aria-hidden="true" />
                  {status}
                </span>
              </header>
              {l && (
                <div className="lis">
                  <button
                    className="ear"
                    type="button"
                    aria-label={`Listen ${f.name}`}
                    aria-pressed={l.on ? "true" : "false"}
                    onClick={() => p.dispatch({ type: "feed_listen", feed: f.id, on: !l.on })}
                  >
                    <span className="on">
                      <Ear />
                    </span>
                    <span className="off">
                      <EarOff />
                    </span>
                  </button>
                  <input
                    type="range"
                    className="lvl"
                    min={MIN_LEVEL_DB}
                    max={MAX_LEVEL_DB}
                    step={1}
                    value={Math.round(level)}
                    aria-label={`${f.name} level`}
                    aria-valuetext={fmtDb(level)}
                    style={{ "--v": `${pct}%` } as CSSProperties}
                    onChange={(e) => p.dispatch({ type: "feed_level", feed: f.id, level_db: Number(e.currentTarget.value) })}
                  />
                  <input
                    type="range"
                    className="pan"
                    min={-100}
                    max={100}
                    step={5}
                    value={Math.round(pan * 100)}
                    aria-label={`${f.name} pan`}
                    aria-valuetext={fmtPan(pan)}
                    style={{ "--v": `${(pan + 1) * 50}%` } as CSSProperties}
                    onChange={(e) => p.dispatch({ type: "feed_pan", feed: f.id, pan: Number(e.currentTarget.value) / 100 })}
                  />
                  <output className="panv" aria-hidden="true">
                    {fmtPan(pan)}
                  </output>
                </div>
              )}
              {f.publish && (
                <div className="pub">
                  <select aria-label={`${f.name} input`} value={p.feedInput} disabled={mine} onChange={(e) => p.onFeedInput(e.currentTarget.value)}>
                    <option value="">Default</option>
                    {p.inputs.map((d) => (
                      <option key={d.deviceId} value={d.deviceId}>
                        {d.label || "Input"}
                      </option>
                    ))}
                  </select>
                  <button
                    className="btn publish"
                    type="button"
                    aria-pressed={mine ? "true" : "false"}
                    aria-disabled={p.canPublish ? undefined : "true"}
                    onClick={() => p.canPublish && p.onPublish(f.id, !mine)}
                  >
                    Publish
                  </button>
                  {mine && p.meterStream && <InputMeter stream={p.meterStream} />}
                  {!mine && (p.busy === f.id || p.status) && <span className="status-bad pubstate">{p.busy === f.id ? "In use" : p.status}</span>}
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
