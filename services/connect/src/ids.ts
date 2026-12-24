// Random identifiers and guest codes (lower-case RFC 4648 base32, no padding).

const B32 = "abcdefghijklmnopqrstuvwxyz234567";

export function base32(bytes: Uint8Array): string {
  let out = "";
  let bits = 0;
  let acc = 0;
  for (const b of bytes) {
    acc = (acc << 8) | b;
    bits += 8;
    while (bits >= 5) {
      out += B32[(acc >>> (bits - 5)) & 31];
      bits -= 5;
    }
    acc &= (1 << bits) - 1;
  }
  if (bits > 0) out += B32[(acc << (5 - bits)) & 31];
  return out;
}

const random = (n: number) => crypto.getRandomValues(new Uint8Array(n));

/** A guest code: 128 random bits, 26 base32 characters. Only its SHA-256 is stored. */
export const newGuestCode = () => base32(random(16));
/** Shape of a guest code as typed (case-insensitive; normalize with toLowerCase first). */
export const GUEST_CODE = /^[a-z2-7]{26}$/;

/** `gl_` + 16 base32 (80 random bits). */
export const newLinkId = () => "gl_" + base32(random(10));

/** SHA-256 of a guest code, lower-case hex. */
export async function codeHash(code: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(code)));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** A member id: `mb_` + 16 base32 (80 random bits). */
export const newMemberId = () => "mb_" + base32(random(10));
