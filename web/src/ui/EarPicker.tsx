// Comms ear: Both / Left / Right, a three-way segmented control (native radios, so arrow keys move
// the choice and a screen reader hears a radio group named "Comms ear").
import { EAR_LABEL, EARS, type Ear } from "../net/ear";

export function EarPicker({ ear, onEar }: { ear: Ear; onEar: (e: Ear) => void }) {
  return (
    <fieldset className="field comms-ear" role="radiogroup" aria-labelledby="ear-l" data-testid="comms-ear">
      <legend id="ear-l">Comms ear</legend>
      <div className="seg">
        {EARS.map((e) => (
          <label key={e} className="seg-opt">
            <input type="radio" name="comms-ear" value={e} checked={ear === e} onChange={() => onEar(e)} />
            <span>{EAR_LABEL[e]}</span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
