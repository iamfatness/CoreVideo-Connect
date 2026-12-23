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
