import { describe, expect, it } from "vitest";
import { ALL_TALK_CODE, ifbForCode, ifbKeyLabel, keyLabel, REPLY_CODE, stripForCode } from "./keys";

describe("keyboard map", () => {
  it("phase_1_keys_never_collide_with_strip_or_reserved_keys", () => {
    const reserved = new Set(["Backquote", "Escape", "ShiftLeft", "ShiftRight"]);
    const codes = [REPLY_CODE, ALL_TALK_CODE, "KeyZ", "KeyX", "KeyC", "KeyV", "KeyB", "KeyN", "KeyM"];
    for (const c of codes) {
      expect(stripForCode(c), c).toBeNull();
      expect(reserved.has(c), c).toBe(false);
      expect(/^F\d+$/.test(c), c).toBe(false);
    }
    expect(new Set(codes).size).toBe(codes.length);
    expect(ifbForCode("KeyZ")).toBe(1);
    expect(ifbForCode("KeyM")).toBe(7);
    expect(ifbForCode(REPLY_CODE)).toBeNull();
    expect(ifbKeyLabel(1)).toBe("Z");
    expect(ifbKeyLabel(8)).toBeNull();
    expect(keyLabel(12)).toBe("=");
  });
});
