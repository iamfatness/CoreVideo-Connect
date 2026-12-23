# CoreVideo Connect

Connect is a production IP intercom for web, iPhone, Mac and Windows. A Rust server mixes a personal
stereo feed for every listener across up to 128 channels, clients connect over encrypted WebRTC, and a
Cloudflare Worker runs shows, members, guest links and node capacity. For talkback to people inside a
Zoom meeting, see [ZComms](https://github.com/iamfatness/ZComms).

- [Approved design](docs/superpowers/specs/2026-12-19-corevideo-connect-design.md)
- [Server and web implementation plan](docs/superpowers/plans/2026-12-19-connect-phase0-server-web.md)

## Build

Install Rust stable with [rustup](https://rustup.rs) (the repo's `rust-toolchain.toml` selects it) and CMake (the
`chirp` tests build libopus from source), then:

```sh
cargo build --workspace
cargo test --workspace
```

Join-token fixture vectors (`tests/fixtures/join-tokens.json`) are generated from the test-only key with
`cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures`.

The Connect Worker (`services/connect`) needs Node 24: from the repo root, `npm ci`, then
`npm run typecheck -w services/connect` and `npm test -w services/connect`. Its capacity manager runs mixer
nodes on AWS EC2; the IAM policy and launch template notes are in [infra/aws](infra/aws/README.md).

After changing a `connect-proto` type, regenerate the committed TypeScript bindings in
`web/src/protocol/` with `cargo test -p connect-proto --features export-ts`.
