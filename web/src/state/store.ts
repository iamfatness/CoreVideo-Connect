// The live panel store: runs the reducer, then switches the mic track (Gate 1) and sends what
// changed. The track goes off before a key-up is sent, so the node never hears a released key.
import type { ClientMsg } from "../protocol/ClientMsg";
import { outbound, panelReducer, txEnabled, type PanelEvent, type PanelState } from "./panel";

export class PanelStore {
  private listeners = new Set<() => void>();

  constructor(
    private state: PanelState,
    private readonly send: (m: ClientMsg) => void,
    private readonly setTransmit: (on: boolean) => void,
  ) {
    setTransmit(txEnabled(state));
  }

  get = (): PanelState => this.state;

  subscribe = (l: () => void): (() => void) => {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  };

  dispatch = (e: PanelEvent): void => {
    const prev = this.state;
    const next = panelReducer(prev, e);
    if (next === prev) return;
    this.state = next;
    this.setTransmit(txEnabled(next));
    for (const m of outbound(prev, next)) this.send(m);
    for (const l of this.listeners) l();
  };
}
