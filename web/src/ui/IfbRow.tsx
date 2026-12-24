// IFB, both ends. The producer side: one key per IFB this member may key, named by its talent (the
// person the operator is looking for), the IFB's own name under it, hotkeys Z X C V B N M. The talent
// side: an "IFB" chip in the top bar, solid in the IFB colour with the names talking into the ear,
// while any IFB to this member is keyed (its program feeds show "Duck" at the same time).

import type { IfbView } from "../protocol/IfbView";
import type { PanelEvent, Talk } from "../state/panel";
import { Ear } from "./icons";
import { ifbKeyLabel } from "./keys";
import { PanelKey } from "./ProKeys";

export type IfbKeysProps = {
  ifbs: IfbView[];
  keys: Record<number, Talk>;
  /** IFBs someone else keys now. */
  busy: Set<number>;
  canKey: boolean;
  dispatch: (e: PanelEvent) => void;
};

export function IfbKeys({ ifbs, keys, busy, canKey, dispatch }: IfbKeysProps) {
  return (
    <>
      {ifbs.map((f, i) => (
        <PanelKey
          key={f.id}
          className="ifb"
          testId={`ifb-${f.id}`}
          label={f.talent || f.name}
          prefix="IFB"
          sub={f.talent ? f.name : ""}
          on={keys[f.id]}
          active={busy.has(f.id)}
          enabled={canKey}
          cap={ifbKeyLabel(i + 1)}
          icon={<Ear />}
          onPress={(at) => dispatch({ type: "ifb_press", ifb: f.id, at })}
          onRelease={(at) => dispatch({ type: "ifb_release", ifb: f.id, at })}
          onLatch={() => dispatch({ type: "ifb_latch", ifb: f.id })}
        />
      ))}
    </>
  );
}

/** The talent's IFB indication: who is in my ear now. Nothing while no IFB to me is keyed. */
export function IfbEar({ names }: { names: string[] | null }) {
  if (names === null) return null;
  const who = names.filter(Boolean).join(", ");
  return (
    <span className="chip ifbear" data-testid="ifb-ear" role="status">
      <Ear />
      <b>IFB</b>
      {who && <span className="ifbwho">{who}</span>}
    </span>
  );
}
