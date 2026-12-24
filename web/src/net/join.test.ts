import { describe, expect, it } from "vitest";
import { connectGuest, GIVE_UP_MS, JoinFailure, memoryRejoinStore, parseIce, placeGuest, type JoinStatus, type PlaceDeps } from "./join";
import { peerConfig, SessionError } from "./session";

type Reply = { status: number; body?: unknown; headers?: Record<string, string> };

function fakeWorker(replies: Reply[]) {
  const calls: { url: string; body: unknown }[] = [];
  let t = 0;
  const statuses: JoinStatus[] = [];
  const deps: PlaceDeps = {
    fetch: async (url, init) => {
      calls.push({ url: String(url), body: JSON.parse(String(init?.body)) });
      const r = replies.shift();
      if (!r) throw new Error("no more replies");
      return new Response(r.body === undefined ? null : JSON.stringify(r.body), { status: r.status, headers: r.headers });
    },
    sleep: async (ms) => {
      t += ms;
    },
    now: () => t,
    onStatus: (s) => statuses.push(s),
    rejoin: memoryRejoinStore(),
  };
  return { deps, calls, statuses, clock: () => t };
}

describe("placeGuest", () => {
  it("join_posts_code_in_body_never_in_url", async () => {
    const w = fakeWorker([{ status: 200, body: { node: "wss://n-1.example", token: "tok" } }]);
    await expect(placeGuest("abc", "Sam", w.deps)).resolves.toEqual({ node: "wss://n-1.example", token: "tok", ice: [] });
    expect(w.calls).toEqual([{ url: "/api/guest", body: { code: "abc", name: "Sam" } }]);
  });

  it("join_202_shows_starting_and_retries_after_retry_after_s", async () => {
    const w = fakeWorker([
      { status: 202, body: { status: "starting", retry_after_s: 15 } },
      { status: 202, body: { status: "starting", retry_after_s: 15 } },
      { status: 200, body: { node: "wss://n-1.example", token: "tok" } },
    ]);
    await expect(placeGuest("abc", "Sam", w.deps)).resolves.toEqual({ node: "wss://n-1.example", token: "tok", ice: [] });
    expect(w.calls.length).toBe(3);
    expect(w.clock()).toBe(30_000);
    const starting = w.statuses.filter((s) => s.kind === "starting");
    expect(starting.length).toBe(2);
    expect(starting[0]).toEqual({ kind: "starting", since: 0 });
  });

  it("join_202_gives_up_after_3_minutes", async () => {
    const w = fakeWorker(Array.from({ length: 40 }, () => ({ status: 202, body: { status: "starting", retry_after_s: 15 } })));
    const err = await placeGuest("abc", "Sam", w.deps).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(JoinFailure);
    expect((err as JoinFailure).reason).toBe("not_started");
    expect(GIVE_UP_MS).toBe(180_000);
    expect(w.clock()).toBeLessThanOrEqual(GIVE_UP_MS);
    expect(w.calls.length).toBe(13);
  });

  it("join_503_shows_at_capacity_no_retry_loop", async () => {
    const w = fakeWorker([{ status: 503, body: { status: "at_capacity" } }]);
    const err = await placeGuest("abc", "Sam", w.deps).catch((e: unknown) => e);
    expect((err as JoinFailure).reason).toBe("at_capacity");
    expect(w.calls.length).toBe(1);
    expect(w.clock()).toBe(0);
  });

  it("join_429_honours_retry_after", async () => {
    const w = fakeWorker([
      { status: 429, body: { error: "rate_limited" }, headers: { "retry-after": "60" } },
      { status: 200, body: { node: "wss://n-1.example", token: "tok" } },
    ]);
    await placeGuest("abc", "Sam", w.deps);
    expect(w.clock()).toBe(60_000);
    expect(w.statuses.some((s) => s.kind === "rate_limited")).toBe(true);
  });

  it("join_terminal_errors_are_named", async () => {
    for (const [status, reason] of [
      [404, "link_invalid"],
      [409, "link_used_up"],
      [400, "name_refused"],
      [500, "server_error"],
    ] as const) {
      const w = fakeWorker([{ status, body: { error: status === 400 ? "name" : "x" } }]);
      const err = await placeGuest("abc", "Sam", w.deps).catch((e: unknown) => e);
      expect((err as JoinFailure).reason).toBe(reason);
      expect(w.calls.length).toBe(1);
    }
  });
});

describe("connectGuest", () => {
  it("draining_error_rejoins_through_worker_once", async () => {
    let placed = 0;
    const joined: string[] = [];
    const place = async () => ({ node: `wss://n-${++placed}.example`, token: `tok${placed}`, ice: [] as RTCIceServer[] });
    const session = { id: "s" };
    const join = async (node: string) => {
      joined.push(node);
      if (node === "wss://n-1.example") throw new SessionError("draining", "node is draining");
      return session;
    };
    await expect(connectGuest(place, join)).resolves.toBe(session);
    expect(placed).toBe(2);
    expect(joined).toEqual(["wss://n-1.example", "wss://n-2.example"]);

    // Draining twice: fails after exactly one re-join.
    placed = 0;
    joined.length = 0;
    const always = async (node: string) => {
      joined.push(node);
      throw new SessionError("draining", "node is draining");
    };
    const err = await connectGuest(place, always).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(SessionError);
    expect((err as SessionError).code).toBe("draining");
    expect(placed).toBe(2);

    // Any other refusal is not retried.
    placed = 0;
    const full = async () => {
      throw new SessionError("show_full", "show is full");
    };
    await expect(connectGuest(place, full)).rejects.toBeInstanceOf(SessionError);
    expect(placed).toBe(1);
  });
});

describe("guest rejoin", () => {
  const OK = (rejoin?: string) => ({ status: 200, body: { node: "wss://n-1.example", token: "tok", ...(rejoin ? { rejoin } : {}) } });

  it("rejoin_is_stored_per_code_and_sent_on_every_replace", async () => {
    const w = fakeWorker([OK("r".repeat(26)), OK(), OK()]);
    await placeGuest("abc", "Sam", w.deps);
    expect(w.deps.rejoin.get("abc")).toBe("r".repeat(26));
    expect(w.deps.rejoin.get("other")).toBeNull();
    // Every later placement for this code rejoins: no name, no use spent.
    await placeGuest("abc", "Sam", w.deps, { fresh: false });
    await placeGuest("abc", "Sam", w.deps);
    expect(w.calls.map((c) => c.body)).toEqual([
      { code: "abc", name: "Sam" },
      { code: "abc", rejoin: "r".repeat(26) },
      { code: "abc", rejoin: "r".repeat(26) },
    ]);
    expect(w.calls.every((c) => c.url === "/api/guest")).toBe(true);
  });

  it("rejoin_refused_on_replace_is_link_invalid_and_clears_it", async () => {
    const w = fakeWorker([OK("r".repeat(26)), { status: 404, body: { error: "not_found" } }]);
    await placeGuest("abc", "Sam", w.deps);
    const err = await placeGuest("abc", "Sam", w.deps, { fresh: false }).catch((e: unknown) => e);
    expect((err as JoinFailure).reason).toBe("link_invalid");
    expect(w.deps.rejoin.get("abc")).toBeNull();
    expect(w.calls.length).toBe(2);
  });

  it("rejoin_refused_on_a_fresh_join_falls_back_to_the_name", async () => {
    const w = fakeWorker([{ status: 404, body: { error: "not_found" } }, OK("s".repeat(26))]);
    w.deps.rejoin.set("abc", "r".repeat(26));
    await placeGuest("abc", "Sam", w.deps);
    expect(w.calls.map((c) => c.body)).toEqual([
      { code: "abc", rejoin: "r".repeat(26) },
      { code: "abc", name: "Sam" },
    ]);
    expect(w.deps.rejoin.get("abc")).toBe("s".repeat(26));
  });

  it("draining_rejoin_sends_the_rejoin_credential", async () => {
    const w = fakeWorker([OK("r".repeat(26)), OK()]);
    let n = 0;
    const join = async (node: string) => {
      if (n++ === 0) throw new SessionError("draining", "node is draining");
      return node;
    };
    let fresh = true;
    await connectGuest(() => {
      const p = placeGuest("abc", "Sam", w.deps, { fresh });
      fresh = false;
      return p;
    }, join);
    expect(w.calls.map((c) => c.body)).toEqual([
      { code: "abc", name: "Sam" },
      { code: "abc", rejoin: "r".repeat(26) },
    ]);
  });
});

// TURN relay (services/connect src/turn.ts): the join answer's `ice` reaches the peer connection,
// on a first join, on a rejoin and on the Draining re-place.
describe("ice servers", () => {
  const TURN = {
    urls: ["turn:n-a.connect.test:3478?transport=udp", "turn:n-a.connect.test:3478?transport=tcp", "turns:n-a.connect.test:5349?transport=tcp"],
    username: "1900086400:mb_abcdefghijklmnop",
    credential: "c2VjcmV0",
  };

  it("join_answer_ice_is_returned_and_given_to_the_peer_connection", async () => {
    const w = fakeWorker([{ status: 200, body: { node: "wss://n-1.example", token: "tok", ice: [TURN], rejoin: "r".repeat(26) } }]);
    const p = await placeGuest("abc", "Sam", w.deps);
    expect(p.ice).toEqual([TURN]);
    expect(peerConfig(p.ice)).toEqual({ bundlePolicy: "max-bundle", rtcpMuxPolicy: "require", iceServers: [TURN] });
    expect(peerConfig([]).iceServers).toEqual([]);
  });

  it("rejoin_answer_ice_is_used_too", async () => {
    const w = fakeWorker([
      { status: 200, body: { node: "wss://n-1.example", token: "t1", ice: [], rejoin: "r".repeat(26) } },
      { status: 200, body: { node: "wss://n-2.example", token: "t2", ice: [TURN] } },
    ]);
    const seen: [string, RTCIceServer[]][] = [];
    let n = 0;
    const join = async (node: string, _token: string, ice: RTCIceServer[]) => {
      seen.push([node, ice]);
      if (n++ === 0) throw new SessionError("draining", "node is draining");
      return node;
    };
    let fresh = true;
    await connectGuest(() => {
      const p = placeGuest("abc", "Sam", w.deps, { fresh });
      fresh = false;
      return p;
    }, join);
    expect(w.calls[1]!.body).toEqual({ code: "abc", rejoin: "r".repeat(26) });
    expect(seen).toEqual([
      ["wss://n-1.example", []],
      ["wss://n-2.example", [TURN]],
    ]);
  });

  it("malformed_ice_is_dropped_not_fatal", () => {
    expect(parseIce(undefined)).toEqual([]);
    expect(parseIce("turn:x")).toEqual([]);
    expect(
      parseIce([
        TURN,
        { urls: "turn:one.test:3478" },
        { urls: ["https://evil.test", "javascript:alert(1)"] },
        { urls: ["turn:x.test"], username: 5 },
        null,
        "turn:x",
        { urls: ["turn:ok.test", 7] },
      ]),
    ).toEqual([TURN, { urls: ["turn:one.test:3478"] }, { urls: ["turn:ok.test"] }]);
  });
});
