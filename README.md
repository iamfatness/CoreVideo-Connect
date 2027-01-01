# CoreVideo Connect

Connect is a production IP intercom for web, iPhone, Mac and Windows. A Rust server mixes a personal
stereo feed for every listener across up to 128 channels, clients connect over encrypted WebRTC, and a
Cloudflare Worker runs shows, members, guest links and node capacity. For talkback to people inside a
Zoom meeting, see [ZComms](https://github.com/iamfatness/ZComms).

- [Approved design](docs/superpowers/specs/2026-12-19-corevideo-connect-design.md)
- [Server and web implementation plan](docs/superpowers/plans/2026-12-19-connect-phase0-server-web.md)
- [Phase 2 plan: connect-core and iPhone (one app with iPhone and iPad layouts)](docs/superpowers/plans/2026-12-25-connect-phase2-core-iphone.md)

## Build

Install Rust stable with [rustup](https://rustup.rs) (the repo's `rust-toolchain.toml` selects it) and CMake (`chirp`'s
tests and `connect-server` build libopus from source, and str0m's aws-lc crypto), then:

```sh
cargo build --workspace
cargo test --workspace
```

`cargo test --workspace` includes the end-to-end release gates (`crates/connect-server/tests/e2e.rs`,
about 2 minutes): channel and private-call isolation through Opus, server-path latency against
`tests/latency-budget.toml`, and 5% packet loss. They print what each listener detected and the
latency p50/p95; run them alone with `cargo test -p connect-server --test e2e -- --nocapture`.

Run a mixer node locally (plain WebSocket on loopback only; the JWKS and Worker URLs must be https or
loopback; plain-http JWKS fetches need the `insecure-loopback-http` feature, which only tests and the `devnode` example enable). A local `wrangler dev` signs join tokens with the committed test key, which the
`connect-server` binary refuses, so local development uses the `devnode` example (same node, test key
trusted, loopback Worker only):

```sh
CONNECT_HTTP_ADDR=127.0.0.1:8443 CONNECT_PUBLIC_IP=127.0.0.1 CONNECT_WORKER_URL=http://127.0.0.1:8787 CONNECT_JWKS_URL=http://127.0.0.1:8787/.well-known/jwks.json CONNECT_NODE_SECRET=dev-node-secret-at-least-32-characters cargo run -p connect-server --example devnode
```

Optional: `CONNECT_HTTP_ADDR` (default `127.0.0.1:8080`), `CONNECT_UDP_ADDR` (default `0.0.0.0:40000`),
`CONNECT_ISS` (default `https://connect.corevideo.io`), `CONNECT_NODE_ID` (set on capacity-managed cloud
nodes: enables the 10 s report and `/internal/drain`).

Join-token fixture vectors (`tests/fixtures/join-tokens.json`) are generated from the test-only key with
`cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures`.

The Connect Worker (`services/connect`) needs Node 24: from the repo root, `npm ci`, then
`npm run typecheck -w services/connect` and `npm test -w services/connect`. Its capacity manager runs mixer
nodes on AWS EC2; the IAM policy and launch template notes are in [infra/aws](infra/aws/README.md), and the
node image, boot, TURN and the AMI/launch-template scripts in [infra/node](infra/node/README.md).

The web client (`web/`, React + Vite) is built with `npm run build -w web` into `web/dist`, which the Worker
serves (`npm run dev -w services/connect`, seed a show through the dev harness as `CLAUDE.md` describes, then
open the guest link it returns, `http://localhost:8787/j#<code>`). Show settings live on the show in
manage.corevideo.io, which reaches Connect over a service binding; Connect has no admin HTTP API.
`npm test -w web` runs its unit tests; the browser end-to-end tests (Playwright Chromium: isolation, program
feeds, IFB, tally, pro keys, comms, rejoin, listen-only, latency, accessibility) run with `npx playwright test` in `tests/e2e-browser` and start their own Worker and
node. The panel design is in [docs/design/web-panel.md](docs/design/web-panel.md).

The shared native client core (`crates/connect-core`, for the iPhone, Mac and Windows apps) is a
Rust library and static library: the client audio path (capture and render device ends behind a
four-function C ABI, Opus, the adaptive jitter buffer, playout, Comms ear, key tones, sidetone), the
node session (WSS control, str0m media, TURN), the panel model, the Connect Worker client and
`ConnectClient`, the UniFFI object the apps drive (placement, panel, reconnect, the latency probe).
`cargo test -p connect-core` runs its tests (libopus builds with CMake). `connect-probe` (`cargo run -p
connect-core --release --bin connect-probe -- run|pair ...`) is the probe's far end with no device I/O
and pairs two probe reports; the LAN lab that puts Connect on a Mac for an iPhone, with TLS, is
[tools/lan-lab](tools/lan-lab/README.md).

On a Mac with Xcode, `apple/scripts/build-core.sh` builds it for the iPhone, the iPhone simulator and
Apple Silicon Macs into `apple/build/ConnectCoreFFI.xcframework` with its UniFFI Swift bindings, and
stages both into the `apple/ConnectKit` Swift package (iOS 17.4+, macOS 14+): the bindings, the
real-time audio callbacks in C, the panel store, guest link parsing and Keychain storage. Then
`swift build --package-path apple/ConnectKit`; for the tests, `cargo build -p connect-core --example
core-testnode` first, then `swift test --package-path apple/ConnectKit`.

The iPhone and iPad app is `apple/ConnectiPhone` (one universal app: full-width channel strips on the
iPhone, a tile grid on the iPad; the pro panel: Reply, All talk, IFB keys, calls, call signals,
feeds, tally edge and torch, the crew with a controller's Mic off, the Comms ear and sidetone; the
latency probe under Settings; background audio with the screen off; guest links pasted or opened as universal links). Its Xcode project is generated from `project.yml` with XcodeGen and committed; open
`apple/ConnectiPhone/ConnectiPhone.xcodeproj` after `build-core.sh`. `xcodebuild build -project
apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone -destination generic/platform=iOS
CODE_SIGNING_ALLOWED=NO` builds it unsigned; `xcodebuild test` with an iPhone or iPad simulator
destination runs its unit and UI tests. Nothing in the repo or CI signs: the app is signed on the
owner's Mac ([build, sign and install](docs/apple/iphone-build-sign-install.md)); the panel design is in
[docs/design/iphone-panel.md](docs/design/iphone-panel.md). CI's `iPhone app compiles` job (the one
required macOS check) builds all of this whenever a change touches `apple/`, the core or its crates;
every other macOS job (simulator tests included) is advisory.

After changing a `connect-proto` type, regenerate the committed TypeScript bindings in
`web/src/protocol/` with `cargo test -p connect-proto --features export-ts`.

## Licence

Copyright 2026-2027 John Wallace.

The source is published under the [Elastic License 2.0](LICENSE). You may use, copy, change and
share it, with three limits: you may not offer it to others as a hosted or managed service; you may
not move, change, disable or get around its licence keys or licence checks; and you may not remove
or hide licensing, copyright or other notices. Third-party components keep their own licences.
