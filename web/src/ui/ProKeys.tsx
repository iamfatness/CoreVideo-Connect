// The Keys row: Reply, All talk and the IFB keys (IfbRow.tsx). Each is a talk-class key
// (same shape, press and hold, Space/Enter on focus latches): only the colour and the second line say
// which. The row is present exactly when the member has one of them, so it never appears or vanishes
// with activity and nothing under it moves.

import type { CSSProperties, KeyboardEvent, PointerEvent, ReactNode } from "react";
import type { Reply } from "../protocol/Reply";
import type { PanelEvent, Talk } from "../state/panel";
import { Broadcast, Reply as ReplyIcon } from "./icons";

type KeyProps = {
  className: string;
  label: string;
  /** Read before the visible label (visually hidden), e.g. "IFB" before the talent's name. The
   *  accessible name is the key's own text, so it always contains what is seen. */
  prefix?: string;
  sub: string;
  on: Talk | null | undefined;
  enabled: boolean;
  active?: boolean;
  cap: string | null;
  icon: ReactNode;
  color?: string;
  onPress: (at: number) => void;
  onRelease: (at: number) => void;
  onLatch: () => void;
  testId?: string;
  /** Reply with a bound target: the compact (phone dock) key shows the target, not the label. */
  hasTarget?: boolean;
};

export function PanelKey(p: KeyProps) {
  const down = (e: PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 || !p.enabled) return;
    e.preventDefault();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* capture is best effort */
    }
    p.onPress(performance.now());
  };
  const up = () => p.onRelease(performance.now());
  const keys = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== " " && e.key !== "Enter") return;
    e.preventDefault();
    if (e.repeat || !p.enabled) return;
    p.onLatch();
  };
  const state = p.on?.mode === "latched" ? "Latched" : p.on ? "Talking" : p.sub;
  return (
    <button
      className={`talk pkey ${p.className}`}
      type="button"
      data-testid={p.testId}
      data-active={p.active ? "on" : "off"}
      data-target={p.hasTarget ? "yes" : undefined}
      aria-pressed={p.on ? "true" : "false"}
      aria-disabled={p.enabled ? undefined : "true"}
      aria-keyshortcuts={p.cap ? `${p.cap} Shift+${p.cap}` : undefined}
      style={p.color ? ({ "--c": p.color } as CSSProperties) : undefined}
      onPointerDown={down}
      onPointerUp={up}
      onPointerCancel={up}
      onLostPointerCapture={up}
      onKeyDown={keys}
      onContextMenu={(e) => e.preventDefault()}
    >
      {p.icon}
      <span className="pk-label">
        {p.prefix && <span className="vh">{p.prefix} </span>}
        {p.label}
      </span>
      <small>{state}</small>
      {p.cap && <kbd aria-hidden="true">{p.cap}</kbd>}
    </button>
  );
}

export type ProKeysProps = {
  reply: Reply | null;
  /** Name of the session the reply goes to ("" when it has left), and what it keys. */
  replyWho: string;
  replyWhat: string;
  replyColor: string | undefined;
  replyEnabled: boolean;
  /** The key the reply press holds now (shows as on). */
  replyOn: Talk | null;
  showReply: boolean;
  allTalkGrant: boolean;
  allTalk: Talk | null;
  /** The IFB keys (IfbRow), after Reply and All talk. */
  children?: ReactNode;
  hasIfbs: boolean;
  canKey: boolean;
  /** Phone: compact 48 px keys in the sticky dock (R37). */
  compact?: boolean;
  dispatch: (e: PanelEvent) => void;
};

export function ProKeys(p: ProKeysProps) {
  if (!p.showReply && !p.allTalkGrant && !p.hasIfbs) return null;
  const target = [p.replyWho, p.replyWhat].filter(Boolean).join(" · ");
  return (
    <section className={p.compact ? "row keysrow compact" : "row keysrow"} aria-label="Keys">
      <h2>Keys</h2>
      <div className="pkeys">
        {p.showReply && (
          <PanelKey
            className="reply"
            testId="reply"
            hasTarget={p.reply !== null}
            label="Reply"
            sub={p.reply ? target : "—"}
            on={p.replyOn}
            enabled={p.canKey && p.replyEnabled}
            cap="R"
            icon={<ReplyIcon />}
            color={p.replyColor}
            onPress={(at) => p.dispatch({ type: "reply_press", at })}
            onRelease={(at) => p.dispatch({ type: "reply_release", at })}
            onLatch={() => {
              const at = performance.now();
              p.dispatch({ type: "reply_press", at });
              p.dispatch({ type: "reply_release", at });
            }}
          />
        )}
        {p.allTalkGrant && (
          <PanelKey
            className="alltalk"
            testId="all-talk"
            label="All talk"
            sub=""
            on={p.allTalk}
            enabled={p.canKey}
            cap="A"
            icon={<Broadcast />}
            onPress={(at) => p.dispatch({ type: "all_press", at })}
            onRelease={(at) => p.dispatch({ type: "all_release", at })}
            onLatch={() => p.dispatch({ type: "all_latch" })}
          />
        )}
        {p.children}
      </div>
    </section>
  );
}
