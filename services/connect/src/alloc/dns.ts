// DNS for node names (n-<id>.<NODE_DOMAIN>): one A record per node, DNS only (not proxied), TTL DNS_TTL_S,
// rewritten whenever the node's public IP changes on start. CloudflareDns uses a token scoped to the
// zone's DNS records; FakeDns records calls for tests.

/**
 * TTL of every node record, in seconds. After a record's address changes, a resolver or browser may
 * keep answering the old address for this long, so a node whose address changed is handed to
 * clients only once this much time has passed since the write (allocator `dnsWaitS`, with margin: DNS_SETTLE_S).
 */
export const DNS_TTL_S = 60;

/**
 * How long after a record's address changed a node waits before `ready`: the TTL plus 10 s, because
 * dns_changed_at is stamped with the handler's `now` (taken before the cloud listing and the
 * Cloudflare GET/PUT) and the authoritative servers served a new record ~4 s after the write.
 */
export const DNS_SETTLE_S = DNS_TTL_S + 10;

export interface Dns {
  setA(name: string, ip: string): Promise<void>;
}

export class DnsConfigError extends Error {}

const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
const NODE_LABEL = /^n-[a-z2-7]{16}$/;
const ZONE_ID = /^[0-9a-f]{32}$/;

/** True for `n-<16 base32>.<domain>` exactly: the only names the Worker ever writes. */
export function isNodeName(name: string, domain: string): boolean {
  const dot = name.indexOf(".");
  return dot > 0 && NODE_LABEL.test(name.slice(0, dot)) && name.slice(dot + 1) === domain;
}

export class CloudflareDns implements Dns {
  constructor(
    private readonly o: { zoneId: string; token: string; domain: string; fetch?: typeof fetch },
  ) {
    if (!ZONE_ID.test(o.zoneId)) throw new DnsConfigError("CF_ZONE_ID is not a zone id");
    if (typeof o.token !== "string" || o.token.length < 20) throw new DnsConfigError("CF_DNS_TOKEN missing");
  }

  private async api(method: string, path: string, body?: unknown): Promise<unknown> {
    const f = this.o.fetch ?? fetch;
    const res = await f(`https://api.cloudflare.com/client/v4/zones/${this.o.zoneId}${path}`, {
      method,
      headers: { authorization: `Bearer ${this.o.token}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body),
      redirect: "manual",
      signal: AbortSignal.timeout(10_000),
    });
    const text = await res.text();
    let j: { success?: boolean; result?: unknown } = {};
    try {
      j = JSON.parse(text) as typeof j;
    } catch {
      /* fall through */
    }
    if (!res.ok || j.success !== true) throw new Error(`cloudflare dns ${method} ${res.status}`);
    return j.result;
  }

  async setA(name: string, ip: string): Promise<void> {
    if (!isNodeName(name, this.o.domain)) throw new DnsConfigError(`refusing to write a non-node name`);
    if (!IPV4.test(ip)) throw new DnsConfigError("not an IPv4 address");
    const found = (await this.api("GET", `/dns_records?type=A&name=${encodeURIComponent(name)}`)) as { id: string }[];
    const record = { type: "A", name, content: ip, ttl: DNS_TTL_S, proxied: false };
    const first = Array.isArray(found) ? found[0] : undefined;
    if (first && typeof first.id === "string") await this.api("PUT", `/dns_records/${encodeURIComponent(first.id)}`, record);
    else await this.api("POST", "/dns_records", record);
  }
}

export class FakeDns implements Dns {
  readonly records = new Map<string, string>();
  readonly calls: { name: string; ip: string }[] = [];
  fail = 0;
  async setA(name: string, ip: string): Promise<void> {
    this.calls.push({ name, ip });
    if (this.fail > 0) {
      this.fail -= 1;
      throw new Error("fake dns failure");
    }
    this.records.set(name, ip);
  }
}
