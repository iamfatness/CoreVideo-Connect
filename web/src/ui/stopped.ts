// What the "stopped" alert bar offers (the panel's reconnect was refused for good).
// "Not on this show" offers nothing: retrying cannot succeed, and Leave is in the top bar.
export type StoppedLink = { kind: "stopped"; status: string; reload?: boolean; signIn?: boolean };

export function stoppedAction(link: StoppedLink): "retry" | "signin" | "none" {
  if (link.signIn) return "signin";
  if (link.status === "Not on this show") return "none";
  return "retry";
}
