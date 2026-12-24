// The sealed session blob (src/web/seal.ts): AES-GCM-256 under HKDF-SHA256 of the session id, so a
// D1 copy without the cookie reads nothing, and any change to the blob or a different id fails.
import { describe, expect, it } from "vitest";
import { seal, unseal, type SessionPayload } from "../src/web/seal";
import { b64url } from "./helpers";

const id = () => b64url(crypto.getRandomValues(new Uint8Array(32)));
const payload = (): SessionPayload => ({
  grant: "G".repeat(43),
  grant_expires_at: 1_900_604_800,
  person_name: "Ada Director",
  orgs: [{ org_id: "o_AAAAAAAAAAAAAAAA", org_name: "Booth Org", token: "eyJ.token.sig", exp: 1_900_003_600 }],
});

function b64urlDecode(s: string): Uint8Array {
  const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (s.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

describe("seal", () => {
  it("round_trip", async () => {
    const k = id();
    const p = payload();
    const sealed = await seal(k, p);
    expect(sealed).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(sealed).not.toContain(p.grant);
    expect(sealed).not.toContain(p.orgs[0]!.token);
    expect(await unseal(k, sealed)).toEqual(p);
  });

  it("wrong_id_null", async () => {
    const sealed = await seal(id(), payload());
    expect(await unseal(id(), sealed)).toBeNull();
    expect(await unseal("", sealed)).toBeNull();
  });

  it("tampered_ciphertext_null", async () => {
    const k = id();
    const sealed = await seal(k, payload());
    const bytes = b64urlDecode(sealed);
    // A flipped bit in the IV, in the ciphertext, and in the tag.
    for (const at of [0, 20, bytes.length - 1]) {
      const t = bytes.slice();
      t[at]! ^= 1;
      expect(await unseal(k, b64url(t)), `byte ${at}`).toBeNull();
    }
    // Truncated, empty, not base64url.
    expect(await unseal(k, sealed.slice(0, -4))).toBeNull();
    expect(await unseal(k, "")).toBeNull();
    expect(await unseal(k, "!!!!")).toBeNull();
    expect(await unseal(k, b64url(bytes.slice(0, 12)))).toBeNull();
  });

  it("two_seals_differ", async () => {
    const k = id();
    const p = payload();
    const a = await seal(k, p);
    const b = await seal(k, p);
    expect(a).not.toBe(b);
    // A fresh 12-byte IV each time.
    expect(b64urlDecode(a).slice(0, 12)).not.toEqual(b64urlDecode(b).slice(0, 12));
    expect(await unseal(k, a)).toEqual(p);
    expect(await unseal(k, b)).toEqual(p);
  });

  it("unseal_refuses_a_sealed_value_of_the_wrong_shape", async () => {
    const k = id();
    // A blob that decrypts but is not a SessionPayload is null, never a partial session.
    const bad = await seal(k, { grant: 1 } as unknown as SessionPayload);
    expect(await unseal(k, bad)).toBeNull();
  });
});
