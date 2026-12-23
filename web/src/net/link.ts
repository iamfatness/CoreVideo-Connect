/** The guest code from a URL fragment (`#<code>`): "" when absent, null when malformed (e.g. `#%E0`). */
export function linkCode(hash: string): string | null {
  try {
    return decodeURIComponent(hash.replace(/^#/, "")).trim();
  } catch {
    return null;
  }
}
