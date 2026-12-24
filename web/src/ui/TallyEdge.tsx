// Tally for the source this member is bound to (camera operators, talent). Broadcast standard: red =
// program, green = preview. The tally page's own red / yellow / green-off-air scheme is deliberately
// not copied (plan decision 13). Program and preview draw a 6 px frame inside the viewport, readable
// from across a desk, plus a chip in the top bar; "No signal" is a chip in the alert style with no
// frame (a colour is never shown from stale data); clear shows nothing. The chip keeps its slot while
// bound, so the top bar never reflows when the state changes.

import type { TallyState } from "../protocol/TallyState";

/** `data-tally` values: what tests and CSS read. */
export const tallyAttr = (t: TallyState | null): string | undefined => (t === null ? undefined : t === "no_signal" ? "no-signal" : t);

export function TallyFrame({ tally }: { tally: TallyState | null }) {
  if (tally !== "program" && tally !== "preview") return null;
  return <div className="tally-frame" data-tally={tally} aria-hidden="true" />;
}

export function TallyChip({ tally }: { tally: TallyState | null }) {
  if (tally === null) return null;
  const label = tally === "program" ? "On air" : tally === "preview" ? "Preview" : tally === "no_signal" ? "No signal" : "";
  return (
    <span className="chip tally" data-tally={tallyAttr(tally)} data-testid="tally-chip" role="status" aria-hidden={label ? undefined : "true"}>
      <i aria-hidden="true" />
      <b>{label}</b>
    </span>
  );
}
