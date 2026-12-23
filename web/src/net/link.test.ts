import { describe, expect, it } from "vitest";
import { linkCode } from "./link";

describe("linkCode", () => {
  it("link_code_from_fragment_and_malformed_is_null", () => {
    expect(linkCode("#abcdefghijklmnopqrstuvwxyz")).toBe("abcdefghijklmnopqrstuvwxyz");
    expect(linkCode("")).toBe("");
    expect(linkCode("#")).toBe("");
    expect(linkCode("# abc ")).toBe("abc");
    // A malformed escape must not throw (it blanked the page): it is "Link not valid".
    expect(linkCode("#%E0")).toBeNull();
    expect(linkCode("#%")).toBeNull();
  });
});
