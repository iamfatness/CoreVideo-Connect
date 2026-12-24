// What of a thrown value may be logged. Our own messages listed here are safe; anything else
// (thrown by the platform across the binding, D1, the runtime) is logged by its class name only, and
// only when that name is a plain identifier: a message or a name could carry a value.

const KNOWN_MESSAGES = new Set([
  "platform redeem timed out",
  "platform access timed out",
  "platform revoke timed out",
  "PLATFORM_SSO service binding missing",
  "grant already expired",
]);

const NAME_RE = /^[A-Za-z]{1,40}$/;

export function errorLabel(e: unknown): string {
  if (e instanceof Error) {
    if (KNOWN_MESSAGES.has(e.message)) return e.message;
    return NAME_RE.test(e.name) ? e.name : "Error";
  }
  return "non-error";
}
