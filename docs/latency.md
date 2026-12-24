# Mouth-to-ear latency, browser to browser (measured)

Measured 2026-12-23 against production: Worker `https://connect.corevideo.io`, mixer nodes EC2
`c7i.large` in us-east-1 (AWS N. Virginia). Plan Task 11 step 5, spec goal 4 (reported, not gated).

What the number is: **network + server + browser buffers, excluding device I/O**. The talker page
emits a chirp burst every 2 s; the emit time is the burst's onset on the talker's audio clock, the
receive time is the onset detected in the listener's recorded remote mix, and both pages map their
audio clocks to the wall clock through `getOutputTimestamp`. So it covers the talker's WebRTC
encoder and send path, the network to the node, the node's jitter buffer, mixer tick and encoder, the
network to the listener, and the listener's jitter buffer and WebAudio graph. It excludes the
microphone and speaker hardware and drivers.

## Clients

- Both browsers: Playwright Chromium (Desktop Chrome profile) on one Windows 11 PC on a home
  connection in the US Eastern time zone, two separate browser contexts (two peers, two TURN/ICE
  sessions), joined through one-use guest links of a test show of their own (`s_e2eprodproof0000`).
- Path from that PC to the node: TCP connect time 40-86 ms (5 samples). Downlink 389 Mbit/s, uplink
  33 Mbit/s. A to B crosses that path twice (A up to the node, the node down to B).
- Only the page code is the e2e build (chirp mic, PCM recorder: `CONNECT_E2E_ORIGIN` remote mode,
  `tests/e2e-browser/seed.ts`); the Worker, the capacity manager, the node, TURN and the network are
  production.
- The owner was connected to the same node (one session in another show) during these runs.
- A phone-hotspot client (the plan's second network) and the owner's two-browser manual check were
  not part of this run.

## Results (30 bursts each, A talks on channel 1, B listens)

| Path | ICE path (selected local candidate) | Heard | p50 | p95 | min | max |
|---|---|---|---|---|---|---|
| Direct (UDP to the node) | A srflx/udp, B srflx/udp | 30/30 | 158.0 ms | 178.0 ms | 145.0 ms | 178.0 ms |
| B through TURN on the node | A srflx/udp, B relay/udp | 29/30 | 153.6 ms | 195.2 ms | 135.1 ms | 195.7 ms |
| A and B through TURN | A relay/udp, B relay/udp | 29/30 | 172.3 ms | 239.2 ms | 131.5 ms | 249.2 ms |

"relay" rows were forced with `iceTransportPolicy: "relay"` (`CONNECT_E2E_RELAY`), so the browser
could use nothing but TURN. Chrome reports the selected candidate as `prflx` with `relayProtocol:
udp` and the node's TURN URL: the node learns the relayed address from the connectivity check itself,
because coturn relays to the node's own public IP (the EC2 hairpin that was unverified before). This
proves TURN on the node works: browsers that cannot reach UDP 40000 directly still join and hear.

The network share is about the PC's round trip to us-east-1 (40-86 ms for the two legs together),
so server and browser buffers account for roughly 70-110 ms of the direct p50. The relay rows add
one coturn hop each way on the same machine; their spread is within the run-to-run noise of a home
connection, so read them as "same order", not as a TURN cost.

A relay-only run that followed several relay-only joins by the same members within a few minutes
failed: the peers never connected and the node logged "media did not connect". The same run passed
once about 15 minutes had gone by. The likely cause is coturn's `user-quota=8`
(`infra/node/turnserver.conf`): Chrome takes three allocations per peer (TURN over UDP, TCP and TLS)
and does not release them when a browser context is closed, so the member's fourth or fifth join
within the allocation lifetime (10 minutes) is refused. coturn's log is not on the serial console,
so this is inferred from the timing, not read from coturn. A person who reconnects a few times
behind a firewall that allows only TURN could hit it.

## Isolation through production

`isolation.spec.ts` passed on both nodes:

| Node | Clients | B on channel 1 | C on channel 2 only | Control (A on 2, C hears) |
|---|---|---|---|---|
| `xw3pxz3ytccwlhyo` (show `s_e2eprodproof0000`) | direct | 15/15 bursts | 0 detections, max -97.4 dBFS | 9/10 |
| `xw3pxz3ytccwlhyo` | A, B, C all relay-only | 13/14 bursts | 0 detections, max -98.4 dBFS | 8/10 |
| `bizysdnb2yhnvity` (show `s_e2eautoscale0000`, placed by the capacity manager on the second node) | direct | 15/15 bursts | 0 detections, max -97.4 dBFS | 10/10 |

## Capacity manager, live (capacity set to 6 for the check, `max_nodes` 2)

The owner's node `xw3pxz3ytccwlhyo` was kept on for the owner's own phone test, so it counted as
the first node (its live shows reserved 9 slots, over the 4 that 70% of 6 allows).

- **Second node.** Show `s_e2eautoscale0000` (guest slots 3) did not fit the first node; the
  capacity manager started the stopped spare `bizysdnb2yhnvity` and placed it there. Isolation
  passed on it (table above). A third show (`s_e2eautoscale0001`, guest slots 3) did not fit
  either node: the join answered `503 at_capacity` and the `at_capacity` alert said `max_nodes`; no
  third instance was launched. (The plan's "two shows of 3 members with guest slots 0" needs crew
  members, which join signed-in; phase 0 joins are guest links, so guest slots 3 stood in.)
- **Drain and stop.** After the last member of the load show left (20:56 EST) the show ended after
  the 15-minute grace, the node drained and was stopped at 21:12. It happened again for the
  autoscale show: last member left 21:37, stopping at 21:53, stopped by 21:54.
- **A connected member keeps the node.** Three members left at 21:19:58 and one stayed (a
  `connect-load` listener). At 21:37, 17 minutes later, the node was still running with the show
  live and 1 session. The member was then dropped and the node stopped 16 minutes after that.

## Cold start (stopped node to first audio): first join fails

`coldstart.spec.ts` against the stopped node, 2026-12-24 03:11 UTC, with Chrome's net log and the
authoritative DNS answer logged every second:

| Time (UTC) | Event |
|---|---|
| 03:11:20.9 | A presses Join; `/api/guest` answers 202 (starting) |
| 03:11:35.6 | node boots, `connect-server up` with its new public IP 54.89.86.71 |
| 03:11:39.8 | A's next poll: 200 ready |
| 03:11:40.0 | Chrome resolves the node name: the old IP 32.198.122.117 (the previous boot's) |
| 03:11:43 | the authoritative server (`jewel.ns.cloudflare.com`) first answers the new IP |
| 03:11:55 | the WebSocket never opened; the client gives up after 15 s: "No connection" |
| 03:12:10, 03:12:26, 03:12:41 | Join pressed again three times: Chrome's host cache still holds the old IP, each fails the same way |

**Stopped to ready: 19 s. Stopped to first audio: not reached within 80 s.** The Worker answers
`ready` as soon as its DNS write returns, a few seconds before Cloudflare's authoritative servers
serve the new A record, so the first joiner resolves (and caches for the 60 s TTL) the address the
node had before it was stopped. It happened on both cold starts tried (21:12 and 21:54 EST); the
21:12 one is the same failure. A warm join on the same node, once DNS had caught up: ready 1.6 s,
first audio 3.4 s. A fresh launch (first boot, a name nobody had resolved) did not hit it: the load
show's node went from launch to ready in 62 s and joined at once.

Not fixed here (it needs a Worker deploy): the Worker should mark a restarted node ready only once
its name resolves to the new IP at the authoritative servers (or the client should retry the node
connection for about a minute before giving up). Until then the first joiner of a show on a stopped
node sees "No connection" and must wait about a minute before Join works.

## Reproduce

```
CONNECT_URL=https://connect.corevideo.io CONNECT_ADMIN_KEY=... node tests/e2e-browser/remote-seed.ts --out target/e2e-remote/seed.json
cd tests/e2e-browser
CONNECT_E2E_ORIGIN=https://connect.corevideo.io CONNECT_E2E_SEED=../../target/e2e-remote/seed.json npx playwright test isolation latency
CONNECT_E2E_RELAY=b ... npx playwright test latency       # B relay-only
CONNECT_E2E_NETLOG=../../target/proof/netlog.json ... npx playwright test coldstart   # node stopped first
```

Each fresh browser context spends one one-use link (the counter sits beside the seed file).
