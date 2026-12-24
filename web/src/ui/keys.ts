// Keyboard map (owner ruling): 1-9 talk on strips 1-9, 0 / - / = on strips 10-12. Held is
// momentary, Shift+key latches, a tap shorter than 260 ms latches (state/panel.ts TAP_LATCH_MS).

const CODES: Record<string, number> = {
  Digit0: 10,
  Numpad0: 10,
  Minus: 11,
  NumpadSubtract: 11,
  Equal: 12,
};
for (let n = 1; n <= 9; n++) {
  CODES[`Digit${n}`] = n;
  CODES[`Numpad${n}`] = n;
}

/** The strip (1-12) a physical key talks on, or null. */
export function stripForCode(code: string): number | null {
  return CODES[code] ?? null;
}

const LABELS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="];

/** The key cap for strip `n`, or null past strip 12. */
export function keyLabel(n: number): string | null {
  return LABELS[n - 1] ?? null;
}

// Phase 1 panel keys (docs/design/web-panel.md keyboard map). Never an F-key and never a phase 0 key
// (1-9, 0, -, =, `, Esc, Shift). R and A are mnemonic; the IFB keys run along the bottom letter row
// from the left, where the left hand rests while the right is on the pointer.

/** Reply: hold talks to the last talker routed to this panel (tap latches, as a talk key). */
export const REPLY_CODE = "KeyR";
/** All-talk: hold only; Shift+A latches it on purpose (a tap never does). */
export const ALL_TALK_CODE = "KeyA";

const IFB_CODES = ["KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM"];
const IFB_LABELS = ["Z", "X", "C", "V", "B", "N", "M"];

/** The IFB key position (1-based, the member's IFB order) a physical key keys, or null. */
export function ifbForCode(code: string): number | null {
  const i = IFB_CODES.indexOf(code);
  return i < 0 ? null : i + 1;
}

/** The key cap for IFB key `n`, or null past the seventh. */
export function ifbKeyLabel(n: number): string | null {
  return IFB_LABELS[n - 1] ?? null;
}
