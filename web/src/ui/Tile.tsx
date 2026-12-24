import { memo, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";
import type { ChannelView } from "../protocol/ChannelView";
import { MAX_LEVEL_DB, MIN_LEVEL_DB, type PanelEvent, type Talk } from "../state/panel";
import { Ear, EarOff, Flash, MicOff } from "./icons";
import { keyLabel } from "./keys";

export type TileProps = {
  strip: number;
  view: ChannelView;
  talk: Talk | undefined;
  canTalk: boolean;
  listen: { on: boolean; level_db: number } | undefined;
  /** Names of the others talking on this channel. */
  talkers: string;
  /** Anyone (this member included) talking on it. */
  active: boolean;
  micMissing: boolean;
  /** Who called this strip with a call signal not yet acknowledged ("" when unknown), or null. */
  signalFrom: string | null;
  /** The signal is in its first 3 s (flashing); after that it holds steady until acknowledged. */
  signalFlashing: boolean;
  /** The node refused this panel's last call signal on this strip (rate limited). */
  signalRefused: boolean;
  /** This panel sent a call signal on the strip within the last 3 s (the Call key is held off). */
  signalSent: boolean;
  /** The Call key may be pressed (the member may talk here, the link is up, not within 3 s of the last). */
  canSignal: boolean;
  dispatch: (e: PanelEvent) => void;
};

const fmtDb = (db: number) => `${db > 0 ? "+" : db < 0 ? "−" : ""}${Math.abs(Math.round(db))} dB`;

function TileView({ strip, view, talk, canTalk, listen, talkers, active, micMissing, signalFrom, signalFlashing, signalRefused, signalSent, canSignal, dispatch }: TileProps) {
  const ch = view.channel.id;
  const name = view.channel.name;
  const key = keyLabel(strip);
  const level = listen?.level_db ?? view.level_db;
  const pct = ((level - MIN_LEVEL_DB) / (MAX_LEVEL_DB - MIN_LEVEL_DB)) * 100;

  const down = (e: PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 || !canTalk) return;
    e.preventDefault();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* capture is best effort */
    }
    dispatch({ type: "press", channel: ch, at: performance.now() });
  };
  const up = () => dispatch({ type: "release", channel: ch, at: performance.now() });
  const keys = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== " " && e.key !== "Enter") return;
    e.preventDefault();
    if (e.repeat || !canTalk) return;
    dispatch({ type: "latch", channel: ch });
  };

  return (
    <section
      className="tile"
      data-strip={strip}
      data-channel={ch}
      data-active={active ? "on" : "off"}
      data-listening={listen?.on ? "on" : "off"}
      data-talk={view.talk ? "yes" : "no"}
      data-signal={signalFrom === null ? "off" : signalFlashing ? "flash" : "on"}
      onClick={signalFrom !== null ? () => dispatch({ type: "signal_ack", channel: ch }) : undefined}
      style={{ "--c": view.channel.color } as CSSProperties}
      aria-label={`${strip} ${name}`}
    >
      <header>
        <span className="num" aria-hidden="true">
          {strip}
        </span>
        <h2>{name}</h2>
        {key && <kbd aria-hidden="true">{key}</kbd>}
      </header>
      <div className="whorow">
        <p className="who" aria-live="polite">
          {talkers || (signalFrom !== null ? (signalFrom ? `Call · ${signalFrom}` : "Call") : "")}
        </p>
        {view.talk && (
          <button
            className="sig"
            type="button"
            aria-label={`Call ${name}`}
            aria-pressed={signalSent && !signalRefused ? "true" : "false"}
            data-refused={signalRefused ? "on" : "off"}
            aria-disabled={canSignal ? undefined : "true"}
            onClick={() => canSignal && dispatch({ type: "call_signal", channel: ch, at: performance.now() })}
          >
            <Flash />
            <span>Call</span>
          </button>
        )}
      </div>
      {view.talk ? (
        <button
          className="talk"
          type="button"
          aria-pressed={talk ? "true" : "false"}
          aria-disabled={canTalk ? undefined : "true"}
          aria-keyshortcuts={key ? `${key} Shift+${key}` : undefined}
          onPointerDown={down}
          onPointerUp={up}
          onPointerCancel={up}
          onLostPointerCapture={up}
          onKeyDown={keys}
          onContextMenu={(e) => e.preventDefault()}
        >
          {micMissing && <MicOff />}
          <span>
            Talk<span className="vh"> {name}</span>
          </span>
          <small>{talk?.mode === "latched" ? "Latched" : talk ? "Talking" : ""}</small>
        </button>
      ) : null}
      <div className="lis">
        <button
          className="ear"
          type="button"
          aria-label={`Listen ${name}`}
          aria-pressed={listen?.on ? "true" : "false"}
          disabled={!listen}
          onClick={() => listen && dispatch({ type: "listen", channel: ch, on: !listen.on })}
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
          min={MIN_LEVEL_DB}
          max={MAX_LEVEL_DB}
          step={1}
          value={Math.round(level)}
          disabled={!listen}
          aria-label={`${name} level`}
          aria-valuetext={fmtDb(level)}
          style={{ "--v": `${pct}%` } as CSSProperties}
          onChange={(e) => dispatch({ type: "level", channel: ch, level_db: Number(e.currentTarget.value) })}
        />
      </div>
    </section>
  );
}

export const Tile = memo(TileView);
