# CoreVideo Connect

Connect is a production IP intercom for web, iPhone, Mac and Windows: crew talk and listen on up to 128
channels through a Rust server that builds a personal stereo mix for every listener, reached over
WebRTC (Opus, DTLS-SRTP) with a WSS control channel. A Cloudflare Worker is the control plane (shows,
members, guest links, join tokens, node capacity), and a React web client is the first panel. It is the
intercom in the CoreVideo ecosystem (Pro, platform accounts, tally, remote) and a standalone Unity
Intercom replacement. For talkback to people inside a Zoom meeting, see ZComms, not this repo.

## Documents

- Design (approved): `docs/superpowers/specs/2026-12-19-corevideo-connect-design.md`
- Phase 0 plan (server + web): `docs/superpowers/plans/2026-12-19-connect-phase0-server-web.md`

## Layout

- `crates/connect-proto/` wire messages and show config types (serde), TypeScript export (ts-rs)
- `crates/chirp/` chirp probe signal and matched-filter detector (port of ZComms `src/audio/signal.*`,
  `correlator.*`) for isolation and latency tests; CLI `chirp gen --seconds N out.wav`,
  `chirp detect [--channel N] in.wav` (one onset in seconds per line). Its tests build libopus from
  source (`opus` dev-dependency), so CMake and a C compiler must be on PATH. `tests/reject.rs` proves steady
  tones, click trains, clipped square waves and speech-like noise bursts are never detected (raw and
  through Opus), which the isolation gates rely on
- `crates/connect-mixer/` pure per-listener mix-minus mixer (no I/O): sessions, talk keys, listens,
  private calls, -1 dBFS limiter. Channel access comes only from the show config. `tests/isolation.rs`
  is the zero-tolerance gate (10,000 random shows: nobody hears a channel or call they are not
  assigned to); `tests/alloc.rs` proves `mix` allocates nothing once warm; `benches/mix.rs` times one
  tick at 100 sessions, 32 channels, 10 talkers (budget under 1 ms; CI prints it). The workspace builds
  this crate at `opt-level = 3` in dev so the proptest stays quick
- `crates/connect-auth/` join-token verification for nodes: hand-parsed ES256 compact JWS (`typ: cj+jwt`,
  `aud: connect-node`, life <= 120 s, 60 s skew), Connect JWKS parse/fetch, per-node `jti` replay set.
  Mirrors the platform verifier's checks (`cvp-platform-core/services/platform/src/verify/`)
- `crates/connect-server/` the mixer node (lib + `connect-server` binary). tokio runs `GET /ws` (one task
  per WebSocket; first message `Hello`, any join error is `Error` then close), `GET /healthz`,
  `POST /internal/drain|undrain`, one config poller per show (version every 2 s) and the node report
  loop. One shared non-blocking UDP socket; its `udp-rx` thread routes STUN to sessions by ICE ufrag and
  everything else by remote address; an address is bound to a session only after its `Rtc` accepted a
  STUN check from it (MESSAGE-INTEGRITY verified), at most 8 per session. One media thread per show owns its str0m `Rtc`s (ICE-lite, Opus only, answer
  carries `a=ptime:10`), jitter buffers (`media/jitter.rs`: 0-extra floor, +1 frame per underrun, -1
  after 0.5 s, cap 3), Opus decoders/encoders and the `Mixer`, and ticks every 10 ms on absolute
  deadlines (Windows: `timeBeginPeriod(1)`, time-critical threads); encodes run on a rayon pool.
  Commands go in on a crossbeam channel; everything a client is told comes back on its own bounded
  tokio mpsc, in order. Padding-only RTP is dropped before decode. Sessions are removed (keys and
  calls released) when the WebSocket closes, the client stops reading (a write stalls 15 s, or its
  queue fills), a keyed session with connected media sends no audio for 3 s, or media never connects
  within 20 s. A media-thread panic closes every session of the show (Error `Internal`) and the next
  join starts a new thread. Join tokens must name the show's org. Config: `CONNECT_*` env vars (`ServerConfig::from_env`); plain HTTP is
  loopback-only (TLS terminates in front). `run_for_test` starts an in-process node for e2e tests and returns a `TestNode` (addresses, `Stats`) that shuts it down on drop.
  Its tests enable connect-auth's `insecure-test-key` in `[dev-dependencies]` only; the binary refuses
  to start if the test key is trusted. `tests/e2e.rs` holds the release gates, run by
  `cargo test --workspace` (about 2 minutes, one test at a time behind a lock): party-line and
  private-call isolation through the real codec (zero tolerance: any chirp detection, or a signal above
  -60 dBFS RMS, at a listener who must not hear fails; an allowed listener may miss at most 10%),
  server-path latency (60 bursts, talker phase swept across the tick, p95 within
  `tests/latency-budget.toml`; prints p50/p95, shown in CI by `--show-output`) and 5% uplink loss (90% still detected, no sample
  outside [-1, 1]). Talkers run one at a time: `detect_onsets` merges overlapping probes
- `crates/connect-testclient/` headless test client (test-only crate, never in a node build): joins over
  the WebSocket (read by a background task the whole time), str0m peer, Opus mono 32 kbit/s 10 ms FEC
  uplink from a software mic on absolute 10 ms deadlines sending the chirp probe, downlink decoded at
  arrival with a fixed 20 ms playout buffer, seeded uplink packet loss; `sign_test_token` signs join
  tokens with the fixture key. Latency definition (the spike's): emit = capture time of the onset
  sample, receive = decoded at arrival, playout buffer subtracted
- `tests/fixtures/` test-only Connect signing key (`connect-test-key.jwk.json`, never trusted in production)
  and signed join-token vectors (`join-tokens.json`) shared by the Rust verifier and the Worker signer tests.
  Regenerate the vectors with `cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures`;
  `fixtures_are_current` fails when the file is stale. That key is refused (whatever its kid) unless the
  `insecure-test-key` feature is on; only tests enable it (`cargo test -p connect-auth --features insecure-test-key`,
  a separate CI step), never a node build
- `web/src/protocol/` generated TypeScript bindings, committed; never edit by hand
- `services/connect/` the Connect Worker (Cloudflare Workers + D1, wrangler 4.176.0; npm workspace of the
  root `package.json`). Show config, guest links (128-bit codes, only SHA-256 stored, uses counted by one
  conditional UPDATE and only on a `200`), signed-in joins (platform person access tokens verified by
  `src/platform-verify/`, a verbatim copy of `cvp-platform-core` `services/platform/src/verify/` at the
  commit named in each file header: never edit it, re-copy it), ES256 join tokens (`src/sign.ts`), JWKS,
  node reads (`/internal/shows/:id/config|version`) and the phase 0 bootstrap admin API
  (`ADMIN_KEY`, CLI `scripts/admin.ts`; deleted in phase 1). Join code sees only `Placer` (`src/placer.ts`):
  `StaticPlacer` while `STATIC_NODE_URL` is set (local dev, e2e; the static `NODE_SECRET` then reads every
  show), otherwise the capacity placer (`src/alloc/`, Task 12). `/api/guest`, `/api/join` and node bootstrap
  are rate limited per IP (`JOIN_LIMIT`, 1200 a minute) Config writes validate the whole new `ShowConfig`
  (connect-proto `validate` rules plus Worker-only rules in `src/validate.ts`) and land as one
  version-guarded D1 batch that bumps `shows.version`. Capacity manager (`src/alloc/`, spec 5): one
  `Allocator` Durable Object per region (`alloc:<region>`) serializes every placement and node change; state
  is in D1 (`migrations/0002_capacity.sql`), and the money and never-on-air invariants are also conditional
  SQL (a placement only if it fits 70% of capacity counting reported sessions, one live placement per show,
  a node row only under `max_nodes`). Shows go best-fit on running nodes, else the stopped spare, else a
  launch (EC2 Query API signed with `aws4fetch`, launch template only; `infra/aws/`). A cron every minute
  ticks each region: scheduled starts 5 min early, show end 15 min after the last member, idle nodes drained
  then stopped (StopInstances only after the node answered `200 {drained: true}`), one stopped spare, extras
  terminated after 24 h, unhealthy after 3 missed reports, DNS (`n-<id>.NODE_DOMAIN`, TTL 60) rewritten on
  start. Nodes bootstrap with a single-use 10-minute code (user data) for a per-node secret (HMAC of
  `NODE_SECRET_KEY`, only its SHA-256 in D1) that reads only shows placed on that node. Tests run on
  `FakeCloud`/`FakeDns`/fake node endpoints only (`test/alloc/`). The committed test key signs only with
  `ALLOW_TEST_KEY = "1"` (`.dev.vars` and `vitest.config.ts`; `wrangler.jsonc` must say `"0"`, which
  vitest enforces); otherwise every route answers 500. Nothing is deployed without the owner's yes

The plan's "Shared interfaces" section is the contract between crates and services: the
`connect-proto` types (implemented here), the Connect join token, and the Node to Worker capacity
API (`POST /internal/nodes/:id/report` every 10 s; `POST /internal/drain` answers `200 {drained: true}`
only with zero sessions, after which the node refuses `Hello` with `ErrorCode::Draining`, else
`409 {sessions}`; `POST /internal/undrain`; the node secret comes from `POST /internal/nodes/bootstrap {code}`).
Change the plan and the code together.

Note: `cargo test --workspace` unifies connect-server's dev-dependency features, so connect-auth's
feature-off test (`test_key_refused.rs`) runs only in CI's separate `cargo test -p connect-auth` step.

The node binary reads its secret from `CONNECT_NODE_SECRET` in the environment; Task 11's boot script
fills it by calling `POST /internal/nodes/bootstrap {code}` (the binary has no bootstrap client).

`infra/aws/` holds the Connect-only IAM policy (`iam-policy.json`, checked by `test/alloc/aws.test.ts`) and
the launch template and DNS notes. Further crates, `web/` (client) and `infra/node/` arrive with later plan
tasks; see the plan's file structure.

## Build and test

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

After changing any `connect-proto` type, regenerate the TypeScript bindings and commit them:

```sh
cargo test -p connect-proto --features export-ts
```

`ts_bindings_are_current` fails whenever `web/src/protocol/` does not match the Rust types.

The Worker (Node 24, from the repo root):

```sh
npm ci
npm run typecheck -w services/connect
npm test -w services/connect          # vitest in the Workers runtime, local D1
```

After changing `services/connect/wrangler.jsonc`, regenerate `worker-configuration.d.ts` with
`npm run types -w services/connect` (CI runs `wrangler types --check`). Local dev: copy
`services/connect/.dev.vars.example` to `.dev.vars`, apply migrations with
`npx wrangler d1 migrations apply corevideo-connect --local`, then `npm run dev -w services/connect`; drive
it with `CONNECT_URL=... CONNECT_ADMIN_KEY=... npm run admin -w services/connect -- <command>`.

CI (`.github/workflows/ci.yml`) runs fmt, clippy, tests and the mixer bench on ubuntu, windows and macos, and the `worker`
job (ubuntu: npm ci, `wrangler types --check`, typecheck, test). ubuntu, windows and worker gate merges; the macOS job is advisory (`continue-on-error`). Gate on the ubuntu, windows and worker
job checks, not the workflow conclusion: when no macOS runner is acquired the run reads `failure`.
Rust is pinned to 1.100.1 (`rust-toolchain.toml` and CI); bump both together. Actions are pinned by commit SHA.

## Global constraints

- Opus 48 kHz. Uplink mono, 10 ms frames, ~32 kbit/s, in-band FEC on, DTX off. Downlink stereo personal
  mix, 10 ms frames, ~64 kbit/s.
- Mixer tick 10 ms (480 samples at 48 kHz). Server jitter buffer 0-30 ms extra (floor = play at the
  first tick after arrival); client 20-60 ms. Server SDP answer carries `a=ptime:10`; padding-only RTP
  packets are dropped before decode. LAN gate 75 ms p95 wired native (spike: docs/spikes/2026-12-latency-budget.md).
- Up to 128 channels and 100 members per show.
- WebRTC DTLS-SRTP on every media path, WSS on control; **no unencrypted mode exists** (local dev uses
  `ws://localhost` only; the server refuses non-loopback plain WS).
- Channel access is enforced in the mixer from show config, **never from client claims**.
- Talk gating twice: the client sends audio only while a key is down/latched, and the mixer ignores
  input from anyone not keyed.
- Platform tokens: ES256 JWTs from `https://manage.corevideo.io/.well-known/jwks.json`, verified with the
  platform's own `src/verify/` code (vendored, not rewritten).
- Rust code must build and test on Linux, Windows and macOS (the same server later runs in the Windows
  and Mac box). Linux is a server host only, never a product platform.
- Merge as we go: each PR branches from fresh `main` and merges before the next starts. Never stack.
- Visual design of the web panel is approved by the owner on mockups before the UI is built (spec 7).
- Production deploys, DNS and AWS changes need the owner's explicit yes.
- **Never on air:** nothing stops a node that has sessions. Stopping needs both the allocator's view
  (no live show) and the node's own drain answer (zero sessions). Live shows are never moved.
- Capacity numbers: place against 70% of measured node capacity, refuse joins above 100%; maximum node
  count default 10; one stopped spare per region; show start lead 5 min; idle grace 15 min; extra
  stopped nodes terminated after 24 h; node reports every 10 s, unhealthy after 3 missed.
- Commit attribution: end commit messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Working rules

- **Merge as we go.** One PR at a time, branched from fresh `main`, merged before the next starts. Never
  stack PRs.
- Keep this file and the README current in the same change that alters layout, commands or rules.
