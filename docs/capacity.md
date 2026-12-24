# Node capacity (measured)

Measured 2026-12-23 against production (us-east-1), plan Task 11 step 3, spec section 5 "Slots".

**Result: 40 members per node** (`c7i.large`, one show). The node holds tick overruns at or under
0.1% of ticks with 40 clients and passes it at 60, twice. `servers settings --capacity 40` is set.
Capacity is below 143, so the per-show member limit is lowered to floor(40 × 0.7) = **28**
(`connect-proto` `MAX_MEMBERS` and the Worker's `validate.ts`), as the spec requires.

## Node

- EC2 `c7i.large` (2 vCPU, 4 GiB), us-east-1, launched by the Worker's capacity manager from launch
  template `lt-0ddbe26a9e165fbc5` (node `bizysdnb2yhnvity`, a fresh launch for this measurement; it
  hosted nothing else). AL2023, connect-server in Docker.
- `/internal/stats` reported `rt: realtime`: the media and udp-rx threads got `SCHED_FIFO` inside the
  container on the AL2023 kernel (this was unverified before).

## Method

`connect-load run --worker https://connect.corevideo.io --codes <one load show>` from the
developer PC over the internet (not from a second EC2 instance, as the plan first said: tick
overruns are counted on the node, so the client's location does not change the verdict as long as
the client keeps up; its limits are below).

- One load show (`s_connectload00001`, org `o_connectloadtest0`): one channel, every member talks and
  listens on it, guest slots 100 so the show is placed alone on an empty node (the node measured).
  It had 100 members when measured; clients past the member count reuse a member.
- One client in ten latches talk and sends real Opus (mono, 32 kbit/s, 10 ms, FEC on) every 10 ms;
  the rest listen. Every listener hears every talker, so the node decodes, mixes and encodes a
  personal mix for every client every tick.
- Each step: join the extra clients, settle 10 s, then compare the node's tick and overrun counters
  over a 120 s window. A tick overruns when it ends after its 10 ms deadline. Stop at the first step
  above 0.1% overruns or with a lost client.

## Results

| Clients (talking) | Ticks in window | Overruns | Overrun % | Lowest listener rx | Verdict |
|---|---|---|---|---|---|
| 20 (2) | 12 013 | 0 | 0.000% | 99.9 pkt/s | pass |
| 40 (4) | 12 015 | 0 | 0.000% | 99.9 pkt/s | pass |
| 40 (4), repeat | 12 016 | 0 | 0.000% | 99.9 pkt/s | pass |
| 60 (6) | 12 015 | 19 | 0.158% | 99.8 pkt/s | fail |
| 60 (6), repeat | 12 015 | 17 | 0.141% | 99.8 pkt/s | fail |
| 100 (10) | 10 396 | 9 957 | 95.8% | 38.3 pkt/s | fail (collapse) |

At 100 clients the node reported `cpu` 0.51 (one of two vCPUs busy: the show's media thread) and
fell behind so far that it resynced its tick schedule (10 396 ticks in a 120 s window instead of
12 000). The knee is between 40 and 60; 60 misses the line only just, 100 collapses.

## The client side was not the limit

- PC: 28 logical CPUs; downlink 389 Mbit/s, uplink 33 Mbit/s (Cloudflare speed test, same evening).
- At 100 clients the load is about 90 listeners × ~70 kbit/s down (about 6 Mbit/s) and 10 talkers ×
  ~45 kbit/s up, a small fraction of either link, and the passing steps show 99.8-99.9 pkt/s per
  listener (100 is lossless).

## Limits of the method

- **One show per node.** The measured node ran one show, so one media thread did all the mixing.
  A node running several smaller shows runs one media thread per show on 2 vCPUs with one encode
  thread, so its total may differ (likely higher until the cores are shared). Not measured: under
  `max_nodes 2` with the owner's test node in use, a second load show could not be placed on the
  measured node. The per-show limit (28) is what this measurement does settle.
- **Worst-case show shape.** Everyone listens to one channel with 1 in 10 talking. Shows where few
  members talk at once mix less.
- **Step size 20.** The true knee is somewhere in 40-59; 40 is the last measured passing step.
- Internet path from one PC; one evening; one instance (EC2 neighbours vary).

## Placement detail found while measuring

A show whose members are all guest links reserves only its guest slots (guest-link members are not
crew), so a 100-member load show with guest slots 0 reserved one slot and was placed on the owner's
running node. `connect-load setup` now gives load shows the maximum guest slots so they are placed
alone on an empty node; that show (`s_connectload00000`) was never loaded.

## Reproduce

```
connect-load setup --worker https://connect.corevideo.io --first 1 --shows 1 --out target/proof/codes.json
connect-load run --worker https://connect.corevideo.io --codes target/proof/codes.json --start 20 --step 20 --max 100
```

`CONNECT_ADMIN_KEY` for setup; `CONNECT_LOAD_NODE_SECRET` (the measured node's secret, derived from
`NODE_SECRET_KEY` as in `infra/node/README.md`) for run. Revoke the links afterwards with
`connect-load teardown`.
