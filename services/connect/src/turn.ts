// TURN relay credentials for the join answer (`ice`, RTCIceServer[]). Every cloud node runs coturn
// beside the mixer (infra/node/turnserver.conf) with the TURN REST API scheme
// (draft-uberti-behave-turn-rest, coturn `use-auth-secret`): username `<expiry>:<member>`,
// credential base64(HMAC-SHA1(shared secret, username)). The shared secret is per node, derived
// like the node secret from NODE_SECRET_KEY (so the Worker stores nothing new), and handed to the
// node once, in its bootstrap answer (`turn_secret`). A credential therefore works only on the node
// it was minted for, and only until its expiry.
//
// Nodes not named n-<id>.<NODE_DOMAIN> (the static node of local dev and e2e) get no TURN servers.
//
// TURN over TLS on 443 (owner 2026-12-25: networks that allow only 443): a node whose image serves
// it on its 443 front (infra/node/Caddyfile) declared `turns_443` at bootstrap (nodes.turns_443);
// only such a node gets the fourth URL, last, so clients on an open network never prefer it and an
// older node is never advertised a port that would not answer.

import { turnSecret } from "./alloc/nodes";

/** Credential life, seconds. TURN allocations are refreshed against the same credential for the
 * whole session, so it must outlive the longest show day: 24 h (the TURN REST draft's default). */
export const TURN_TTL_S = 86_400;
/** coturn ports (infra/node/turnserver.conf; the security group opens them). */
export const TURN_PORT = 3478;
export const TURNS_PORT = 5349;
/** TURN over TLS through the node's 443 front (Caddy proxies it to coturn's TCP listener). */
export const TURNS_443_PORT = 443;

export type IceServer = { urls: string[]; username: string; credential: string };

const enc = new TextEncoder();

function b64(bytes: ArrayBuffer): string {
  let s = "";
  for (const b of new Uint8Array(bytes)) s += String.fromCharCode(b);
  return btoa(s);
}

async function hmacSha1(key: string, msg: string): Promise<ArrayBuffer> {
  const k = await crypto.subtle.importKey("raw", enc.encode(key), { name: "HMAC", hash: "SHA-1" }, false, ["sign"]);
  return crypto.subtle.sign("HMAC", k, enc.encode(msg));
}

/** A TURN REST credential for `user` under `secret`, valid until `now + ttl`. */
export async function turnCredential(secret: string, user: string, now: number, ttl = TURN_TTL_S): Promise<{ username: string; credential: string }> {
  const username = `${now + ttl}:${user}`;
  return { username, credential: b64(await hmacSha1(secret, username)) };
}

/** The node id of a cloud node URL (`https://n-<id>.<domain>`), or null for any other node. */
export function cloudNodeId(nodeUrl: string, domain: string): string | null {
  let u: URL;
  try {
    u = new URL(nodeUrl);
  } catch {
    return null;
  }
  const suffix = `.${domain.toLowerCase()}`;
  const host = u.hostname.toLowerCase();
  if (!domain || !host.endsWith(suffix)) return null;
  const label = host.slice(0, -suffix.length);
  const m = /^n-([a-z2-7]{16})$/.exec(label);
  return m ? m[1]! : null;
}

/**
 * The join answer's `ice` for `user` placed on `nodeUrl`: the node's coturn over UDP, TCP and TLS,
 * and TLS on 443 last when the node serves it.
 */
export async function iceServers(env: Pick<Env, "NODE_SECRET_KEY" | "NODE_DOMAIN" | "DB">, nodeUrl: string, user: string, now: number): Promise<IceServer[]> {
  const id = cloudNodeId(nodeUrl, env.NODE_DOMAIN);
  if (id === null) return [];
  const host = new URL(nodeUrl).hostname.toLowerCase();
  const { username, credential } = await turnCredential(await turnSecret(env.NODE_SECRET_KEY, id), user, now);
  const urls = [`turn:${host}:${TURN_PORT}?transport=udp`, `turn:${host}:${TURN_PORT}?transport=tcp`, `turns:${host}:${TURNS_PORT}?transport=tcp`];
  // A failed read (a Worker deployed before migration 0008, or D1 trouble) costs only the 443 URL,
  // never the join; it is logged loudly so the missing migration is seen.
  try {
    const node = await env.DB.prepare("SELECT turns_443 FROM nodes WHERE id = ?1").bind(id).first<{ turns_443: number }>();
    if (node?.turns_443 === 1) urls.push(`turns:${host}:${TURNS_443_PORT}?transport=tcp`);
  } catch (e) {
    console.error(JSON.stringify({ msg: "ice: nodes.turns_443 unreadable (migration 0008 applied?); no 443 URL", node: id, error: String(e) }));
  }
  return [{ urls, username, credential }];
}
