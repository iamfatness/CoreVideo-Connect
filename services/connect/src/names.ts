// Display names that go into join tokens (and so onto every roster). The node's verifier
// (crates/connect-auth) accepts 1-40 Unicode scalar values, already trimmed, with no control (Cc) or
// bidi-control characters. Names arrive from guests (POST body) and, later, from platform person
// profiles the Worker does not control, so both are normalized here before anything is signed.

/** Longest display name, in Unicode scalar values (connect-auth MAX_NAME_CHARS). */
export const MAX_NAME_CHARS = 40;

/**
 * Removed everywhere: Cc (controls), Cf (format: bidi embeddings, overrides, isolates and marks,
 * zero-width space, BOM, ...) except U+200D ZERO WIDTH JOINER (emoji sequences), and the
 * line/paragraph separators U+2028/U+2029. The bidi controls are Cf already; they are listed too so
 * the rule reads against the verifier's list.
 */
const STRIP = /(?!\u200d)[\p{Cc}\p{Cf}\u2028\u2029\u202a-\u202e\u2066-\u2069\u200e\u200f\u061c]/gu;

function clean(s: string): string {
  return s.replace(STRIP, "").trim();
}

const scalars = (s: string) => [...s].length;

/**
 * At least one scalar that shows: outside Cf, Mn, Me, Zs and Default_Ignorable_Code_Point (ZWJ,
 * variation selectors, CGJ, Hangul fillers, ...), and not U+2800 BRAILLE PATTERN BLANK. A name made
 * only of those renders as a blank roster line.
 */
const VISIBLE = /[^\p{Cf}\p{Mn}\p{Me}\p{Zs}\p{Default_Ignorable_Code_Point}\u2800]/u;
const hasVisible = (s: string) => VISIBLE.test(s);

/**
 * A guest's typed name: trimmed and stripped. Null (answer 400) when it is not a string, is not
 * well-formed UTF-16 (lone surrogates), is empty or longer than 40 scalars after normalization, or
 * has nothing visible (see VISIBLE).
 */
export function normalizeGuestName(v: unknown): string | null {
  return normalizeLabel(v, MAX_NAME_CHARS);
}

/** The guest-name rule with another length limit (show names, 80). Admin-written names use it too. */
export function normalizeLabel(v: unknown, max: number): string | null {
  if (typeof v !== "string" || !v.isWellFormed() || v.length > 1024) return null;
  const s = clean(v);
  const n = scalars(s);
  return n >= 1 && n <= max && hasVisible(s) ? s : null;
}

/**
 * A name the Worker does not control (platform profile, stored member name): never refused, only
 * repaired. Lone surrogates become U+FFFD, then the same stripping and trimming as guest names, then
 * truncation to 40 scalars (and a second trim, since a cut can land before a space). Returns "" when
 * nothing visible is left; callers substitute their own fallback ("Member" for signed-in joins).
 */
export function normalizeProfileName(v: string): string {
  const s = [...clean(v.toWellFormed())].slice(0, MAX_NAME_CHARS).join("").trim();
  return hasVisible(s) ? s : "";
}

/** Whether `s` already satisfies the verifier's name rule (the signer's last check). */
export function isTokenName(s: unknown): s is string {
  return typeof s === "string" && s.isWellFormed() && clean(s) === s && scalars(s) >= 1 && scalars(s) <= MAX_NAME_CHARS && hasVisible(s);
}
