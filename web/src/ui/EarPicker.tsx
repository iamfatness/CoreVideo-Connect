// Comms ear: Both / Left / Right, a three-way segmented control (native radios, so arrow keys move
// the choice and a screen reader hears a radio group named "Comms ear"). The join card shows it as
// a field; the live panel's top bar as a compact chip (ear icon, the group named for screen readers).
import { EAR_LABEL, EARS, type Ear as EarChoice } from "../net/ear";
import { Ear } from "./icons";

type Props = { ear: EarChoice; onEar: (e: EarChoice) => void; compact?: boolean };

export function EarPicker({ ear, onEar, compact = false }: Props) {
  const name = compact ? "comms-ear-live" : "comms-ear";
  const options = EARS.map((e) => (
    <label key={e} className="seg-opt">
      <input type="radio" name={name} value={e} checked={ear === e} onChange={() => onEar(e)} />
      <span>{EAR_LABEL[e]}</span>
    </label>
  ));
  if (compact) {
    return (
      <div className="chip earchip" role="radiogroup" aria-label="Comms ear" data-testid="comms-ear-live" data-ear={ear}>
        <Ear />
        <div className="seg seg-sm">{options}</div>
      </div>
    );
  }
  return (
    <fieldset className="field comms-ear" role="radiogroup" aria-labelledby="ear-l" data-testid="comms-ear">
      <legend id="ear-l">Comms ear</legend>
      <div className="seg">{options}</div>
    </fieldset>
  );
}
