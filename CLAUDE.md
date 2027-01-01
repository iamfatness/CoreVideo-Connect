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
- Phase 1 plan (feeds, IFB, tally, pro keys, management in Manage): `docs/superpowers/plans/2026-12-24-connect-phase1-manage-features.md`
- Signed-in joins plan (Manage SSO, Your shows): `docs/superpowers/plans/2026-12-24-connect-signed-in-joins.md`
- Phase 2 plan (connect-core + iPhone, with a dedicated iPad layout in the same app per owner 2026-12-26): `docs/superpowers/plans/2026-12-25-connect-phase2-core-iphone.md`
- iPhone and iPad panel design (owner-approved mockups, comms-domain check, VoiceOver plan): `docs/design/iphone-panel.md`
- Owner guide, build, sign and install the iPhone app: `docs/apple/iphone-build-sign-install.md`
- Product brief (users, rulings, brand commitments): `PRODUCT.md`
- Phase 4 plan (Windows desktop app: connect-desk, WASAPI and ASIO, APM, raw-input PTT, WinUI 3, feed publishing, tally bridge): `docs/superpowers/plans/2027-01-01-connect-phase4-windows.md`
- Desktop panel design, Windows and Mac (owner-approved 2027-01-01 mockups: floating key panel, sizes, pop-ups, tray and menu bar, setup): `docs/design/desktop-panel.md`

## Layout

- `crates/connect-proto/` wire messages and show config types (serde), TypeScript export (ts-rs).
  `PROTOCOL_VERSION = 2` (feeds, IFBs, roles view, tally, pro-key messages). The v2 config fields
  (`feeds`, `ifbs`, `ifb_duck_db`, `slug` (the platform show slug, tally show name; absent = `None`), member `role`/`feeds`/`ifb_talk`/`controller`/`all_talk`/`tally_pin`)
  default to nothing granted (duck -12 dB) when absent, so a pre-v2 config parses and grants the same.
  The Worker serves them resolved from role templates and member overrides (`services/connect/src/roles.ts`); the
  node acts on every v2 client message (see `connect-server` below).
  `FeedListen` `level_db`/`pan` are optional on the wire (left out or null = the feed assign's value;
  the node hands the mixer's `feed_listen` NaN for that; a value present must be finite).
  `tests/web_version.rs` fails unless `web/src/net/session.ts` says the same `PROTOCOL_VERSION`
- `crates/chirp/` chirp probe signal and matched-filter detector (port of ZComms `src/audio/signal.*`,
  `correlator.*`) for isolation and latency tests; CLI `chirp gen --seconds N out.wav`,
  `chirp detect [--channel N] in.wav` (one onset in seconds per line). Its tests build libopus from
  source (`opus` dev-dependency), so CMake and a C compiler must be on PATH. `tests/reject.rs` proves steady
  tones, click trains, clipped square waves and speech-like noise bursts are never detected (raw and
  through Opus), which the isolation gates rely on
- `crates/connect-mixer/` pure per-listener mix-minus mixer (no I/O): sessions, talk keys, listens,
  private calls, program feeds (`src/feeds.rs`: listen-only, published by the feed's publisher member,
  one feed track per session, so publishing another feed releases the one it held; `Busy` only while
  another session holds the feed; per-listener level and pan; never heard by the publisher's own
  person; summed after voice), IFB (`src/ifb.rs`: a keyed IFB is a 0 dB centre route into its talent
  member's ear under the loudest-route rule, and ducks every feed that talent hears by `ifb_duck_db`,
  ramped linearly across one 10 ms tick both ways; like the voice route, the talent's own self keying
  never ducks it), pro keys (`src/keys.rs`, spec 7: `all_talk` talks on every channel the member may
  talk on while down or latched, only with the member's `all_talk`, dropped when config revokes it;
  `mic_kill` by a `controller` member's session, never self, clears the target's channel, all-talk, IFB
  and call keys (calls stay up) and holds it `killed`, so it is never transmitting, never in
  `talking()` and never removed by the node's keyed-silence liveness rule, until its next Down/Latch
  on any key or call key down; it keeps listening and publishing its feed; `call_signal` recipients
  are every other session, not the sender's self, whose member has listen on the channel, listening
  or not; `reply_target` is updated inside `mix`'s per-listener route loop from talkers this tick:
  the loudest route on a channel the listener may talk on, or an active call carrying the talker
  (call wins only when strictly louder; ties: lower channel/call id, then lower session), kept when
  nobody talks, cleared when the call ends or talk on that channel is revoked), -1 dBFS limiter.
  `mix(voice, feeds, out)`
  takes the mic and feed-track frames separately. Every route comes only from the show config.
  Listeners whose mix is identical this tick (same listen set, gains and pans, same feed listens,
  levels and pans; no own voice or feed, no call, no IFB keyed to their member, no duck) share one mix
  and limiter (`Stream::Shared(id)`, `Mixer::shared_mix`, `shared_origin`; spec 6), so the node
  encodes once per distinct mix. A session joins a shared mix already in use only after its own
  output and the mix were both under -50 dBFS for 5 ticks (`QUIET_TICKS`; after 2 the decoded switch
  still differs by -23 dBFS, after 5 by -90 dBFS; else it stays on its own mix: a stream
  switch clicks); a new shared mix continues one stream's encoder. `tests/shared.rs` proves sharing
  changes no sample and no reply target (while limiting, only the limiter gain) and the switch rule;
  `tests/isolation.rs` also counts listeners that heard through a shared mix.
  `tests/isolation.rs` is the zero-tolerance gate (10,000 random shows with channels, calls, up to 4
  feeds and 3 IFBs, all-talk keys, mic kills, call signals and multi-talker ticks: nobody hears a
  channel, call, IFB or feed they are not assigned to, at the expected gain including the settled
  duck; a killed session never transmits; call signal recipients and every reply target match an
  independent model after every tick; it prints per-path coverage counts and fails if a feed, IFB or
  pro-key path is reached in fewer than 50 cases); `tests/alloc.rs` proves `mix` allocates nothing once warm (feeds
  published, an IFB keyed and released); `benches/mix.rs` times one tick at 100 sessions, 32 channels,
  10 talkers, and again with 8 feeds and 2 IFBs keyed (budget under 1 ms; CI prints it). The workspace
  builds this crate at `opt-level = 3` in dev so the proptest stays quick
- `crates/connect-auth/` join-token verification for nodes: hand-parsed ES256 compact JWS (`typ: cj+jwt`,
  `aud: connect-node`, life <= 120 s, 60 s skew), Connect JWKS parse/fetch, per-node `jti` replay set.
  Mirrors the platform verifier's checks (`cvp-platform-core/services/platform/src/verify/`)
- `crates/connect-server/` the mixer node (lib + `connect-server` binary). tokio runs `GET /ws` (one task
  per WebSocket; first message `Hello`, any join error is `Error` then close), `GET /healthz`,
  `POST /internal/drain|undrain`, `GET /internal/stats` (node secret), one config poller per show (version every 2 s) and the node report
  loop. One shared non-blocking UDP socket; its `udp-rx` thread routes STUN to sessions by ICE ufrag and
  everything else by remote address; an address is bound to a session only after its `Rtc` accepted a
  STUN check from it (MESSAGE-INTEGRITY verified), at most 8 per session, and never moved away from a
  connected session that accepted a datagram from it within the last 10 s (`ADDR_HOLD`). One media thread per show owns its str0m `Rtc`s (ICE-lite, Opus only, answer
  carries `a=ptime:10`), jitter buffers (`media/jitter.rs`: 0-extra floor, +1 frame per underrun, -1
  after 0.5 s, cap 3; a stream that stops and goes idle gives back the frame its final underrun added), Opus decoders/encoders and the `Mixer`, and ticks every 10 ms on absolute
  deadlines (Windows: `timeBeginPeriod(1)`, time-critical threads; macOS: Mach time-constraint
  threads, see Real-time scheduling below); encodes (one per shared mix, one
  per session that mixes alone; libopus via `opusic-sys`, state copied on stream moves so a
  listener's Opus stream stays continuous, `media/codec.rs`) run on a rayon pool.
  Commands go in on a crossbeam channel; everything a client is told comes back on its own bounded
  tokio mpsc, in order. Padding-only RTP is dropped before decode, and the jitter buffer skips the
  sequence numbers it took (a missing number whose next packet continues the RTP time without a gap
  held no audio: Chrome probes with padding on the audio SSRCs when transport-cc is negotiated,
  interleaved with the frames at a talk onset, and concealing those numbers smeared every onset;
  e2e `padding_probes_never_cost_a_burst`). An offer has one audio m-line
  (voice: mic up, mix down) or two (`media/rtc.rs` `prepare_offer`, by SDP order: voice, then the
  feed uplink, made `sendonly` from the client so it is answered `recvonly`; more than two, no
  `a=mid`, or a feed line offered `recvonly`/`inactive` is refused). The feed m-line
  (`media/feed.rs`) has its own jitter buffer and Opus decoder, created only while the session
  publishes (`FeedPublish`; refused `NotPermitted` without a feed m-line); the feed input map handed
  to `mix` has an entry exactly for publishing sessions, and feed packets of a session that does not
  publish are dropped. Protocol v2 messages map one to one onto the mixer (`FeedListen`,
  `FeedPublish`, `IfbKey`, `AllTalk`, `CallSignal`, `MicKill`); a refusal is `Error { NotPermitted }`
  (`Busy` for a feed another session publishes) and the session stays. `CallSignal`: one per 3 s
  per member (another device of the same member included; more: `RateLimited`), sent to the
  mixer's recipients. `MicKill`: `MicKilled` to every session, and the target's Downs and Latches
  (call key down too) are dropped for 500 ms (`KILL_GUARD`) so a press in flight cannot undo it, each drop answered with `MicKilled` again so its panel re-clears; a
  killed session is never transmitting, so the keyed-silence rule never removes it, and its feed
  keeps publishing. Status messages are filtered per member: `Talking` channels to its view, `ifbs`
  to IFBs it may key or is the talent of; `FeedState` (feeds with a publisher) to feeds in its view;
  each at most every 100 ms per show, only on change. `ReplyTarget` per session, at most every
  100 ms, only on change (a target naming a session that has left stays until the next talker:
  replying still keys that channel). Tally (`src/tally.rs`): a session whose member has a
  `tally_pin` gets `Tally { state }` by the node rule (`tally_state`: `NoSignal` unless the show's
  last tally message is under 6 s old counting its `ageMs`, `live`, and knows the PIN; then
  `Program` / `Preview` / `Clear`), re-evaluated on each feed message, join or config change and at
  least every 100 ms, sent only on change; a member without a PIN gets `Tally { state: None }` once.
  Per running show `tally::follow` subscribes only while some member has a PIN (closed when the last
  is removed), resubscribes only when the show's `slug` (`ShowConfig.slug`, its tally show name)
  changes (on every config version bump when an older Worker sends no slug), and after a source ends. `HttpTallySource` holds one WebSocket per show to the
  Worker's `GET /internal/shows/:id/tally` with the node secret (wss with rustls/aws-lc-rs, webpki
  roots), checks every message against the tally contract (bad message: logged, `NoSignal`),
  reconnects with backoff 0.5, 1, 2, 4, 5 s, waits a 429's `retry-after` (the tally service allows
  16 internal sockets per show), backs off 30 s then 60 s after a lasting refusal (any other 4xx,
  500, 502; warned once, then debug while it repeats), asks `state` after 4 s quiet and reconnects
  after 10 s (only tally text counts as liveness, never ping, pong or binary);
  `StaticTallySource` (`publish`, `silence`) drives tests (`tests/tally.rs`, which also runs a fake
  Worker relay). `start`/`run` take the tally source; `main.rs` and `devnode` build `HttpTallySource`
  from `CONNECT_WORKER_URL` and the node secret. Sessions are removed (keys and
  calls released) when the WebSocket closes, the client stops reading (a write stalls 15 s, or its
  queue fills), a keyed session with connected media sends no audio for 3 s, or media never connects
  within 20 s. A publishing session whose feed m-line carries no audio for 3 s stops publishing
  (`FeedState` to every listener); the session stays. A media-thread panic closes every session of the show (Error `Internal`) and the next
  join starts a new thread. Join tokens must name the show's org. Config: `CONNECT_*` env vars (`ServerConfig::from_env`); plain HTTP is
  loopback-only (TLS terminates in front). `run_for_test` starts an in-process node for e2e tests and returns a `TestNode` (addresses, `Stats`) that shuts it down on drop.
  Its tests enable connect-auth's `insecure-test-key` and `insecure-loopback-http` (plain http to a loopback JWKS) in `[dev-dependencies]` only; the binary refuses
  to start if the test key is trusted. `tests/e2e.rs` holds the release gates, run by
  `cargo test --workspace` (about 3 minutes, one test at a time behind a lock): party-line and
  private-call isolation through the real codec (zero tolerance: any chirp detection, or a signal above
  -60 dBFS RMS, at a listener who must not hear fails; an allowed listener may miss at most 10%),
  server-path latency (60 bursts, talker phase swept across the tick, p95 within
  `tests/latency-budget.toml` `server_path_p95_ms`; prints p50/p95, shown in CI by `--show-output`) and 5% uplink loss (90% still detected, no sample
  outside [-1, 1]). Phase 1 gates on a seven-member show (one feed, one IFB, all-talk, a
  controller), same zero-tolerance rules: `feed_isolation_through_codec` (the publisher's chirp feed
  reaches exactly its assigned listeners; the publisher itself, though assigned, and everyone else
  detect nothing; again after a mic kill of the publisher), `ifb_isolation_through_codec` (only the
  talent hears the IFB), `ifb_ducks_feed_through_codec` (a 1 kHz feed tone at the talent falls
  12 +/- 1.5 dB while the IFB is keyed and is back within 1.5 dB within 50 ms of key up),
  `all_talk_heard_on_each_channel` (every listener of each talk channel hears; a channel the talker
  may only listen to does not), `mic_kill_silences_latched_talker` (heard while latched, nothing from
  20 ms after the kill although the talker keeps sending, never disconnected),
  `downlink_is_continuous_in_silence` (a listener on a silent show gets a downlink packet for every
  10 ms of RTP time for 10 s: no gap, no DTX; connect-core's `MediaLost` rule relies on it). The harness check
  `loopback_downlink_loses_no_frame` (four clients, 20 s, no gap in the node's RTP time at any of
  them) guards the test client's socket reader. A must-hear line prints which bursts were missed (the
  first ones: warm-up; a run: a stall; scattered: loss). Talkers run one at a time: `detect_onsets` merges overlapping probes
- `crates/connect-rt/` real-time thread policy for the client threads (the test client's and
  connect-core's): `realtime_thread() -> bool` (Windows time-critical; Apple, macOS and iOS
  (`target_vendor = "apple"`), the Mach time-constraint policy, 10 ms period, 3 ms computation;
  Linux: default scheduling, false; refused: one stderr line, false), `hires_process()` (Windows
  `timeBeginPeriod(1)`), `sleep_until(deadline, spin_us)` (absolute deadline, spins the last
  `spin_us`). Moved unchanged from the test client (PRs #19, #30); the node keeps its own
  (`media/clock.rs`, adaptive spin, Linux `SCHED_FIFO`)
- `crates/connect-core/` the shared native client core (spec 8; lib + staticlib; phase 2 plan). Task 1:
  `src/audio/` the client audio path (`RATE = 48_000`, `FRAME = 480`). `AudioPipe::new(JitterConfig)`
  returns the pipe and its two device ends: `CaptureEnd::push(mono, first_sample_host_ns)` stages
  480-sample `CapturedFrame { pcm, host_ns, probe }`s into a 20-frame (200 ms) rtrb ring and unparks the
  registered uplink thread (`register_uplink`) per frame; on a headset route with sidetone on it
  also writes `mono * gain` into a sidetone ring (4096 + 480 samples; render keeps at most one callback queued). `RenderEnd::pull(lr, host_ns)` copies
  interleaved stereo from a 200 ms render ring, writes silence for what is missing (an underrun,
  counted once playback began), adds sidetone (headset route only, in the Comms ear, at most one
  callback queued) and unparks the playout thread (`register_playout`). The IO side is atomics and
  rtrb only: `tests/audio.rs` `render_callback_never_allocates` (counting allocator, 10 s at 240
  frames) pins zero allocations. The four-function C ABI (`audio/ffi.rs`, `CcAudio::new(capture,
  render)`): `cc_audio_capture`, `cc_audio_render`, `cc_audio_set_latency`, `cc_audio_set_route`
  (`CC_ROUTE_HEADSET = 0`, `SPEAKER = 1`, `BLUETOOTH = 2`, unknown = speaker); 1..=4096 frames,
  never unwinds (refused or faulted calls write silence and count `faults`). The pipe side:
  `take_frame`, `push_packet(seq, ts, payload)` into the `Jitter`, `fill()` (the `Playout`: pop,
  decode (`DownDecoder`: FEC from the next packet for a lost frame, PLC otherwise and on an
  underrun), drop a quiet frame when the jitter drains, mix `Tones`, `EarFold`, keep at least one
  device period (largest render callback of the last ~1 s, at least 5 ms, so one large callback deepens the ring for 1-2 s, not the session) in the render ring), `set_jitter`,
  `reset` (between sessions: rings, jitter, decoder, tones), `set_ear`, `set_sidetone_db`, `ring`,
  `signal`, `stats`, `latency`. `Jitter` (`audio/jitter.rs`, plan decision 6): frames placed by
  RTP time (seq and timestamp extended across wrap; a sequence number taken by padding is never a
  gap), primes to `target_ms` at a stream start, an underrun once playing grows the target 10 ms (to
  `max_ms`; the playout conceals, so the depth really grows), after 200 frames without one the first
  frame under -50 dBFS is dropped and the target falls 10 ms (never below `min_ms`), a burst more
  than 40 ms over the target is trimmed to it, `Pop::Lost { next }` carries the next payload for
  FEC; `JitterConfig::WIRED = {10, 60}` (wired network and wired route), `DEFAULT = {20, 60}`.
  Downlink buffering is `target_ms` + one device period (5 ms at the iPhone's IO buffer).
  `UpEncoder` (mono VOIP 32 kbit/s, FEC on at 5% loss, DTX off), `EarFold` (Both bit-exact; Left/Right
  fold (L + R) / 2 into one ear; 480-sample linear ramp), `Tones` (ring and call signal as
  `web/src/ui/ring.ts` and `signal.ts`: ring 10 ms ramps, signal 8 ms), `SoftDevice` (a real-time
  thread on absolute deadlines feeding the capture end from a source and recording what it
  rendered with host times; `SoftDevice::lockstep` + `step()` runs one cycle on the caller's
  thread on the device clock only, which the probe test uses so it never depends on CI wall time;
  for tests and tools). Tones sound only once the downlink has primed. `host_ns(Instant)` is the core's host clock
  (process epoch). `tests/audio.rs` also covers encoder settings, every jitter rule, odd device
  frame counts (256, 1024, 441: exact uplink frames, continuous render, 0 underruns after warm-up)
  and a probe through `SoftDevice` + playout (every burst detected). Its tests build libopus
  (CMake). `uniffi` (pinned exactly in the workspace) scaffolding is set up for the later tasks.
  Task 2, `src/session.rs` + `src/net/`: `Session::join(node_ws, token, ice, opts, pipe, events)
  -> Result<Session, (JoinError, AudioPipe)>` (blocking; runs its own one-worker tokio runtime
  `cc-ctl`; call it off async workers) and `close(self) -> AudioPipe`: the pipe comes back on every
  error and on close. `MediaOptions { jitter, connect_window (10 s), test: TestNet }`,
  `JoinError { Refused(ErrorCode), MediaTimeout, Network }`, `SessionEvent { Msg(ServerMsg),
  Closed(CloseReason { WsClosed, MediaLost }) }` on a `std::sync::mpsc::Sender`, a close at most once and
  only after `join` returned `Ok` (`CloseGate`: one during the join fails the join; our own close is
  never reported); `close()`/drop block up to 500 ms for the WebSocket close plus the thread joins;
  `send(ClientMsg)`, `set_tx` (the local talk gate), `set_ear`/`ring`/`signal`/`set_sidetone_db`
  (commands to the playout thread), `node_clock()`, `welcome()`. Join: `ws://` only to a loopback
  node, `wss://` with rustls (aws-lc-rs, `rustls-platform-verifier`, `__rustls-tls`, no bundled
  roots); `Hello`/`Welcome` (an `Error` is `Refused`), then ICE + DTLS within the connect window
  (`MediaTimeout`). `net/control.rs`: the reader reads the whole time (pongs to the `NodeClock`,
  the rest to `events`), the writer sends and pings every 2 s. `net/clock.rs` `NodeClock`
  (`on_pong`, `to_node_ms(Instant)`, `rtt_ms()`, `pongs()`: offset of the minimum-RTT pong of the
  last 10 s; client times are `host_ns` in ms). `net/peer.rs`: one `SendRecv` audio m-line, socket
  bound `0.0.0.0:0`, host candidates from `if-addrs` (IPv4 non-loopback; loopback only for a
  loopback node), str0m reordering off, a datagram's destination is the address the OS routes to
  its source from. `net/threads.rs`, each at real-time priority (`connect_rt`): `cc-sock-rx`
  (blocking `recv_from`, no timeout; a receive error other than a Windows ICMP reset waits 20 ms
  before the next try, so a defunct socket never spins a real-time thread) -> channel -> `cc-net` (owns the `Rtc`, woken by a 1-byte
  datagram from a loopback waker socket; writes uplink frames; hands downlink frames to the
  playout; `MediaLost` = no downlink RTP for 3 s after connecting), `cc-uplink` (unparked by the
  capture end per frame; encodes while tx is on; RTP time follows the capture clock),
  `cc-playout` (unparked by the render end and per packet; jitter + render ring). The pipe is
  split for the session (`AudioPipe::split` -> `UplinkSide` + `PlayoutSide`, `from_sides`), one
  side per thread, no lock. `tests/session_e2e.rs` (node from `run_for_test`, the node tests'
  `common` module by `#[path]`, cores on a 240-frame `SoftDevice`, one test at a time): hears its
  channel (>= 90%), isolated from the other (0 detections, < -60 dBFS; positive control),
  sends nothing with tx off, core-path latency (60 bursts, phase swept, emit = test client
  capture of the onset, receive = the core device's render time of it, `JitterConfig::WIRED`,
  p95 within `tests/latency-budget.toml` `core_path_p95_ms = 60`: server gate 44 + wired jitter floor 10 +
  one 5 ms IO period, rounded up), 5% uplink loss (>= 90%), node clock within 2 ms on loopback,
  no socket read timeout, no `Closed` before `join` returns (node gone during the join),
  a listen-only never-keyed session stays up 62 s (ICE consent), and close reasons (node shutdown -> `WsClosed`; downlink dropped 3 s
  -> `MediaLost`; bad token -> `Refused(BadToken)` with the pipe, which joins again).
  Task 3, TURN (`src/net/turn.rs`, spec 8 "TURN in the core"): every URL in `ice`
  (`TurnUrl::parse`: `turn:host[:port][?transport=udp|tcp]` -> Udp/Tcp 3478, `turns:host[:port]` ->
  Tls 5349 by default, any port, so the node's `turns:host:443` needs nothing here) is resolved before `Hello` and gets one allocation, all in parallel with the direct
  path. Relayed candidates go to str0m in the Worker's URL order (= preference: UDP, TCP, TLS 5349,
  TLS 443; str0m ranks by add order): a ready relay waits until every relay before it was added or
  died, or until one deadline 2 s after `cc-net` starts (`RELAY_HOLD`, `relays_to_add`; holds never
  stack). Cost: on a network that silently drops UDP (its Allocate is not failed for ~39 s) every join
  that relays over TCP/TLS waits that 2 s once (e2e `silently_dropped_udp_costs_the_join_one_hold_at_most`:
  only the 443 front answers, live within 3 s; 2.3 s locally); e2e `late_udp_allocate_still_nominates_the_udp_relay`
  (`TestNet::RelayOnlyLateUdpTurn`, UDP Allocate dropped for 1.2 s) -> `RelayUdp`; media that connects by none of them within the 10 s connect window is
  `JoinError::MediaTimeout` (the client maps it to `MediaBlocked`, no retry). `TurnAlloc` is sans-IO
  over `turn-client-proto =0.8.0` (checked against decision 3: RFC 8656 long-term credentials,
  ChannelBind with 4-byte stream padding and its own stream framing, and TLS by the core's own
  `rustls::ClientConnection` from the session's platform-verifier config, so no in-house client);
  its schedule: Refresh at lifetime - 60 s, CreatePermission at 240 s, ChannelBind at 540 s.
  `cc-net` owns every allocation: TURN over UDP shares the media socket and `cc-sock-rx` (datagrams
  from a TURN server's address are unwrapped), TCP and TLS servers get a detached `cc-turn-tcp` /
  `cc-turn-tls` thread each that connects (5 s) and reads the stream blocking, no timeout, handing
  raw bytes to `cc-net`, which owns TLS and framing; each stream's writes go through a `cc-turn-tx`
  thread (`StreamWriter`: `cc-net` only queues, never blocks; over 16 KiB unwritten the stream is
  congested and `cc-net` drops what it would relay on it, before TLS, until it drains). The channel
  into `cc-net` is bounded (1024: a reader that outruns it waits). A relayed address becomes a str0m
  relayed candidate as the allocation comes up; a transmit from it is wrapped (first send to a peer
  asks for its permission and channel), and the relay's peer data is fed to str0m as received on the
  relayed address. `Session::media_path()` (`MediaPath { Direct, RelayUdp, RelayTcp, RelayTls }`,
  from the source of the media actually sent) feeds `ClientState::Live { path }` (Task 6). An
  IPv6-only network (cellular NAT64) has no IPv4 host candidate and works through TURN alone.
  Credentials never print: `IceServer` and `TurnAlloc` have redacted `Debug`, nothing logs (the
  crate's `tracing` events stay silent unless an app installs a subscriber; an app that does must
  filter `turn_client_proto=warn`, `stun_proto=warn`: their TRACE events print the TURN username).
  CI step `core build has no test-roots feature` (`cargo tree -p connect-core -e normal,build`)
  keeps the test roots out of product builds; it also checks the `bindgen` build and every workspace
  crate depending on connect-core (normal or build edges; Task 6), and (Task 7) the three Apple targets (`--target aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-apple-darwin`). `TestNet`
  (`#[doc(hidden)]`): `RelayOnly` (no host candidate), `BlockUdp` (every UDP send dropped),
  `BlockAll` (nothing sent, no stream opened). Feature `test-roots` (`net::add_test_root`) trusts
  extra roots for TLS; only `tests/turn_e2e.rs` enables it, never `build-core.sh` or a product build.
  `tests/turn_e2e.rs` (only with `CONNECT_TURN_TEST=1`; Docker on Linux): coturn from
  `infra/node/images.env` `COTURN_IMAGE`, `--network host`, `tests/turn/coturn.conf.tmpl` (the node's
  config on loopback, `allow-loopback-peers`, `allowed-peer-ip=127.0.0.1`, lifetime 600 s), a CA +
  leaf from rcgen, credentials minted as `turn.ts` does: relay-only UDP hears and is heard (>= 90%),
  UDP blocked -> `RelayTcp`, UDP blocked with only TLS -> `RelayTls` (core path p95 printed, not
  gated), `tls_443_only_when_everything_else_blocked` (the Worker's four URLs, coturn's own ports moved
  so only the node's 443 front answers: the node's Caddy image, built from `infra/node/caddy` when
  missing, running the node's own `infra/node/Caddyfile` with the ACME issuer swapped for the test
  certificate, on 8443 -> `RelayTls`, >= 90% both ways), everything blocked -> `MediaTimeout` 10-11 s after the join started, and a 660 s
  relay-only session across the 540 s refresh and the first lifetime's end keeps hearing.
  `turn-client-proto` ignores a Refresh answer granting under 600 s (its minimum lifetime), so a
  server capping allocations below 10 min would lose the relay at expiry (then `MediaLost`); the
  node's coturn grants the 1800 s the client asks (default max 3600). The path is the nominated
  pair's: set from the DTLS handshake's pair at connect, then from the media sent.
  Task 4, `src/panel/` the panel model: a line-for-line port of `web/src/state/panel.ts`
  (`PanelState` field for field, snake_case, records as `BTreeMap`; `PanelEvent` every TS variant, same
  JSON, plus native-only `RouteLost` = `release_all` and `Cancel { channel }` / `CallCancel { call }` /
  `ReplyCancel` (a held key's touch ended without a lift: that key off if momentary, never the tap latch,
  nothing else changes); `PanelState::initial(&Welcome, Mic)`, `reduce`, `outbound`,
  `tx_enabled`, the TS helpers in snake_case; times are f64 ms from the caller, no clock). `PanelInput`
  (UniFFI enum, the user events without `at`; `PanelEvent::input(i, at)`) and `snapshot(&PanelState, now)`
  -> `PanelSnapshot` (UniFFI record: strips in show order with talker names and signal flash, calls,
  ringing, feeds listen side, IFB keys, reply, crew with talking/mic-killed, tally, killed-by) are what
  Swift sees (derives only; exported functions come with the client object). **Change `panel.ts` and
  `connect-core/src/panel` together and regenerate the parity fixture**: `web/src/state/parity.test.ts`
  drives the TS reducer through 12 scripts and writes `tests/fixtures/panel-parity.json`
  (`REGENERATE=1 npm test -w web -- parity`; without it the test fails when the file is stale);
  `tests/panel.rs` `parity_fixture_matches` replays every event in Rust and must match the outbound
  messages, Gate 1 and the serialized state after each one (numbers by value; a NaN `level_db` or `pan`
  in an event is written as null and read back as NaN; every `at` must be finite). `tests/panel.rs` also ports every `panel.test.ts` test under the
  same name, plus `route_lost_releases_every_key`, `snapshot_orders_strips_by_show` and
  `event_storm_never_panics` (20,000 random events with unknown ids and non-finite numbers).
  Task 6, `src/api.rs` the Connect Worker client, answer for answer as `web/src/net/join.ts` and
  `me.ts`: `place_guest(origin, code, name, rejoin) -> GuestPlacement { placement, rejoin }`
  (`POST /api/guest`, the code only in the JSON body; 202 waits `retry_after_s` (15 when unusable)
  until waiting would pass 180 s -> `NotStarted`; 429 waits `Retry-After` (60) within the same 180 s;
  503 `AtCapacity` never retried; 404 `LinkInvalid`, except a refused `rejoin` on a fresh join falls
  back to `{code, name}` once (a reconnect's re-placement never does); 409 `LinkUsedUp`; 400
  `NameRefused`/`LinkInvalid`), `place_signed_in(origin, app_session, show) -> Placement`
  (`POST /api/join {show}`, `Authorization: ConnectApp <session>`, never a cookie; 401 `SignedOut`, 403
  `NotOnShow`, 409 `NotOpen`, 503 `at_capacity` or else `ServerError`), `Placement { node, token, ice }`
  (`parse_ice` as web `parseIce`; `node` is the Worker's answer through `connect_proto::node_socket_url`,
  the rule web `socketUrl` and `connect-load` share: `https://` -> `wss://`, `http://` -> `ws://` on
  loopback only, `wss://` and loopback `ws://` kept, trailing `/` stripped and `/ws` appended, anything
  else `ServerError`; `control::check_url` gates it again on connect), `PlaceError` ->
  `StopReason` (`From<&PlaceError>`). `Worker` (`with_pace` takes a `Pace`, the clock waits run on;
  tests use a virtual one) is reqwest 0.12 HTTP/1.1 over the core's own rustls config
  (`use_preconfigured_tls`, feature `rustls-tls-no-provider`: no ring, no bundled roots), no cookies,
  proxies or redirects, 15 s per request; `https://` only, `http://` on loopback (`InsecureOrigin`).
  UniFFI account calls (async; the HTTP runs on a one-worker `cc-api` runtime, the future only waits):
  `redeem_app_code(origin, code, verifier) -> AppSession { session, person_name, expires_at }` (400
  `InvalidCode`), `fetch_me(origin, app_session) -> Me { person_name, multi_org, shows: [MeShow] }` (401
  `SignedOut`), `sign_out` (204), errors `AccountError { SignedOut, InvalidCode, Unavailable, Network }`.
  `src/client.rs` `ConnectClient` (UniFFI object, the plan's shared interface; `probe_start`/`probe_stop`
  from Task 12): one tokio runtime (2 workers, `cc-client`) and one client task owning the
  `PanelState` and the live `Session`; `input(PanelInput)` and session messages go through `reduce`, then
  `set_tx(tx_enabled)` before the `outbound` messages (a released key stops audio before the node hears
  it); `ClientListener` (`on_state(ClientState)`, `on_panel(PanelSnapshot)` coalesced to at most one per
  33 ms and only on change, `on_rejoin(code, rejoin)`) is called only from that task, never from a
  real-time thread or IO callback. The `AudioPipe` lives in the client (decision 16) and moves into each
  join through an attempt task (`Session::join`/`close` in `spawn_blocking`); `audio_port()` is one
  `AudioPort` (`raw()` = `CcAudio *`) for the client's whole life. States: `Placing`, `Starting {
  retry_after_s }`, `Connecting`, `Live { path }`, `Reconnecting { attempt }`, `Stopped { reason }`
  (`Left`, `SignedOut`, `NotOnShow`, `NotOpen`, `AtCapacity`, `LinkInvalid`, `NameRefused`,
  `UpdateRequired`, `ServerError`, `GaveUp`, `MediaBlocked`; after any of them a new `join_*` starts
  over. `NameRefused` (the Worker's 400 `error: "name"`) is the guest's to fix: as the web returns to
  the join form with the name marked, the app asks for another name and calls `join_guest` again).
  A first join that is retried shows `Placing` again, never `Reconnecting`. Reconnect on `Closed(WsClosed|MediaLost)` or a network change
  (`network_changed()`/`set_network()`, one rejoin 1 s after the first change, ignored unless live):
  `ConnectionLost` on the panel, the session closed, placed again by the same path (guest: the rejoin
  credential), first try at once, then backoff 0.5, 1, 2, 4, 5 s; 180 s -> `GaveUp` (checked
  between tries, so a join in flight may finish first: at most one connect window more). Final: `MediaTimeout`
  -> `MediaBlocked` (never retried, except once on a reconnect when `network_changed`/`set_network` arrived during that attempt: owner ruling 2026-12-26; a first join never), `BadVersion` -> `UpdateRequired` (also a mid-session `reload`),
  `NotAMember`/`NotPermitted` -> `NotOnShow`, `ShowFull` -> `AtCapacity`, and every placement error but
  no-answer (and a server error on a reconnect: a Manage outage never ends a show). `Draining` re-places
  once per try. After the new `Welcome` the panel keeps the held listens (on, level) and feed listens and
  sends each to the node; never a key. `route_changed(route, lost_previous)` (`cc_audio_set_route` too;
  lost -> `RouteLost`, every key off), `audio_interrupted(true)` (`RouteLost`, then listen-only until
  `false`, or until the show ends: `stop` and `leave` clear the flag, never `join`, so a report sent
  just before a join holds; final review I1), `set_mic(bool)` (`Mic` on the panel; listen-only when false). Jitter floor of the next join:
  `JitterConfig::WIRED` when `set_network(Wired)` and the route is `Headset`, else `DEFAULT`; a route
  change off the headset mid-session (or during the join, checked again at Live) raises the live floor to 20 ms at once
  (`Session::raise_jitter_floor`, an `AudioCmd` to `cc-playout`, a clamp: raised only, never lowered
  mid-session; Review Focus 2). A panic in `Session::join` or `close` loses the pipe: the client
  stops with `ServerError` and refuses every later join (never a session wired to no device). `Ear`
  and `MediaPath` are UniFFI enums. `src/bin/uniffi-bindgen.rs` (`uniffi_bindgen_main`, feature `bindgen`
  = `uniffi/cli`, never in the library build; CI clippies it). `tests/api.rs` (wiremock): every status
  above, the 180 s give-up on the virtual clock, the body and header checks, plain http refused.
  `tests/client_e2e.rs` (in-process node, a wiremock Worker minting fresh test tokens, a recording
  WebSocket proxy that drops connections and refuses the next `Hello` on demand, the `AudioPort` driven
  through the C ABI by a 5 ms device thread; one test at a time): Live with snapshots, talk gating
  (node `audio_packets`), network change rejoin with listens restored, a burst giving one placement,
  jitter floor per network and route, draining, signed out, bad version, rejoin credential, leave
  (Unlatch, roster gone within 1 s), media blocked (no request in 30 s), interruption (also during
  reconnect; one reported in a show that was left does not outlive it, one reported between shows
  holds into the next join), route loss and mic loss through the client, a refused name then a new name, the live floor
  raised on headset loss, the backoff spacing and `GaveUp` (`ClientOptions::give_up` shortened), a
  reconnect media timeout retried once after a network change and final without one, and
  every callback on `cc-client` over 20 s
  Task 12, the on-device latency probe (decision 17's model, named as a model): `src/audio/tap.rs`
  `ProbeGen` (the chirp probe, `chirp::SignalParams::default()`: 40 ms bursts every 2000 ms, the first
  500 ms after probe start, alternating up/down, on the -45 dBFS bed) replaces the capture in
  `CaptureEnd::push` while probe mode is on (no sidetone then) and pushes each burst's first-sample host
  time to an emission ring; `RenderEnd::pull` copies each callback's output (mono (L+R)/2) and a `Mark
  {host_ns, frames}` to the tap rings while recording; all rings preallocated with the pipe
  (`AudioPipe::with_tap` also returns the `ProbeTap`; `ProbeSwitch` `arm` / `generating` / `stop_recording`
  / `release(generation)`, atomics in `Ctl`). `CapturedFrame.probe` (every sample the probe): the uplink
  sends a frame only when it matches probe mode now (`UplinkSide::sendable`, checked before tx), so the
  mic is never sent in probe mode and the probe never outside it. `src/probe.rs`: `ProbeReport`
  (UniFFI record, serde; JSON = `probe_report_json`), `pair(talker, listener) -> PairStats {n, missed,
  p50_ms, p95_ms, max_ms}` (first heard in `[E, E + 1000 ms)`, nearest rank), `emitted_node_ms` (capture
  host time - input latency) and `heard_node_ms` (render host time + output latency) through `NodeClock`
  (`host_ms_to_node_ms`, `last_rtt_ms`); `ProbeRun`: the `cc-probe` thread (normal priority, never a
  real-time or IO thread) drains the rings every 50 ms, runs `detect_onsets` on 4 s windows keeping 1 s
  of overlap (a burst taken once: half a period apart), maps with the latest clock the client task
  feeds it every 33 ms, and samples the jitter target (`Ctl::jitter_target_ms`, stored by each playout
  fill), pong RTTs and render underruns. A device recording a probe drains its jitter at
  `PROBE_QUIET_DBFS` (-40 dBFS, between the probe's -45 dBFS bed and its bursts; `Jitter::drain_below`)
  instead of -50 (`QUIET_DBFS`, unchanged outside probe mode): the bed decodes at about -51 dBFS, right
  at -50, so without it whether a probe drains depended on the codec build. Measured (fix round 1): a
  drain to the WIRED floor (10 ms) underruns on the very next pop and the target returns to 20, in
  probe mode and outside it, so `jitter_target_ms_p95` is 20 on the WIRED path. Task 13 (owner
  acceptance, plan amended 2026-12-30) judges only the paired p95 <= 75 ms end to end and missed <=
  10%; a wired report reading "Jitter p95 20.0 ms" is expected. If it fails, the first lever is "drop a
  quiet frame only when the next is buffered" (`audio/jitter.rs` / `playout.rs`, lets the 10 ms floor
  hold), then the IO buffer, then the workgroup join. Probe is in every build: gate it (Debug only, or
  a confirm naming the channel) before any crew build. `host_ns` is the Mach host clock on Apple (`connect_rt::mach_host_ns`:
  `clock_gettime(CLOCK_UPTIME_RAW)`, read beside the epoch `Instant`; never `mach_absolute_time`, a
  required-reason API the privacy manifest does not declare and the Release symbol check refuses), so `AudioTimeStamp` host times, pings and the probe
  share one clock. Client: `probe_start(talk_channel)` only while live: every key off, probe mode on,
  the channel latched once the capture is the probe (again after each reconnect; never after a route
  loss, interruption or mic kill), every keying input refused (`keys_on`); `probe_stop()` (sync, joins
  `cc-probe`) and leave/stop: every key off and tx off before the mic is back (`release`), the report
  (None when none ran). `audio::PortDevice` drives a client's `AudioPort` through the C ABI on the
  softdev's real-time cycles. `src/bin/connect-probe.rs`: `run --link <url> --name <n> [--talk <ch>]
  --seconds <s> --out <json>` (wired network, headset route, silence as the mic; https links, http on
  loopback) and `pair <talker.json> <listener.json>` (one line of JSON). `tests/probe_e2e.rs` (two
  clients on an in-process node, each on a 240-frame `PortDevice` with a 440 Hz "mic", WIRED floor): A
  probes on 1 and B on 2 a second later for 60 s, each recording the other; both directions n >= 27,
  missed <= 10%, p95 <= `core_path_p95_ms` (local: about 37 and 44 ms, constant), each listener's
  `jitter_target_ms_p95` printed (diagnostic only since the final review I2: a hosted runner's stalls
  hold it above the steady WIRED floor + 10 for seconds without moving the latency), every failure
  naming the listener's jitter p95 and render underruns; and the latch never
  outlives probe mode (keys refused while probing, unlatched by stop and by leave). Unit tests: `pair_*`,
  `node_clock_mapping_subtracts_input_latency_adds_output_latency`, and `audio::tap` (probe frames
  only, emissions to the sample, a straddling frame is not a probe frame, stale release ignored, render
  tap marks); `tests/audio.rs` `probe_mode_never_allocates_on_the_io_callbacks` (60 s in probe mode
  through the C ABI: zero allocations, 30 bursts, every callback tapped)
  Task 7, `examples/core-testnode.rs` (dev only, builds with the dev-dependencies, so it trusts the
  committed test key; loopback only): `run_for_test` with a two-channel show (guest `mb_c1` talks and
  listens on 1, listens on 2) and an axum `POST /api/guest` answering `{node, token, ice: []}` with a
  fresh test token; prints one line `{"origin","code"}` and exits when its stdin closes. The Swift FFI
  e2e (`FFITests`) runs it from `target/debug/examples/core-testnode` (or `CONNECT_TESTNODE`)
- `apple/` the Apple side (phase 2 plan Task 7 on; iOS 17.4+, macOS 14+ Apple Silicon only; no signing
  in the repo or CI: the owner signs on their own Mac). `apple/scripts/build-core.sh` (`set -euo
  pipefail`, sources `~/.cargo/env` for Xcode build phases, unsets `SDKROOT`, adds the three rustup
  targets when missing; fails if `cargo tree -p connect-core --target <t> -e normal,build` shows
  `test-roots`): `cargo build -p connect-core --lib --release --locked` for `aarch64-apple-ios`,
  `aarch64-apple-ios-sim`, `aarch64-apple-darwin` (`IPHONEOS_DEPLOYMENT_TARGET=17.4`,
  `MACOSX_DEPLOYMENT_TARGET=14.0`), the Swift bindings with the pinned `uniffi-bindgen` (`cargo run -p
  connect-core --features bindgen --bin uniffi-bindgen -- generate --library
  target/aarch64-apple-darwin/release/libconnect_core.a --language swift --no-format`), then
  `xcodebuild -create-xcframework` -> `apple/build/ConnectCoreFFI.xcframework` (slices `ios-arm64`,
  `ios-arm64-simulator`, `macos-arm64`; static `libconnect_core.a`, `connect_coreFFI.h` and
  `module.modulemap` = module `connect_coreFFI`) and `apple/build/generated/connect_core.swift`. aws-lc-sys
  0.48 needs no bindgen for `aarch64-apple-ios-sim`: without its `all-bindings`/`ssl` feature every
  non-FIPS target uses the crate's pregenerated `universal` crypto bindings (neither
  `AWS_LC_SYS_EXTERNAL_BINDGEN` nor the `bindgen` feature). SwiftPM takes targets inside the package
  root only, so the script stages both into `apple/ConnectKit` (`Frameworks/ConnectCoreFFI.xcframework`,
  `Sources/ConnectCore/connect_core.swift`; APFS clones; git-ignored with `build/` and
  `**/Local.xcconfig` in `apple/.gitignore`). `apple/ConnectKit` (Swift package, tools 5.10, Swift 5
  language mode; platforms `.iOS("17.4")`, `.macOS(.v14)`): binary target `ConnectCoreFFI`; `ConnectCore`
  (the generated bindings: `ConnectClient`, `ClientListener`, `ClientState`, `StopReason`, `PanelInput`,
  `PanelSnapshot`, `LinkState`, ...; links Security, CoreFoundation, libiconv); `ConnectAudioC`
  (`include/connect_audio.h` declares the four `cc_audio_*` functions and `CC_ROUTE_*`; `io_callbacks.c`:
  `cc_input_proc` / `cc_render_proc` `AURenderCallback`s with refCon `CcIoContext { AudioUnit unit; CcAudio
  *audio; AudioBufferList *scratch; }` from `cc_io_context_create(unit, audio)` (scratch preallocated for
  4096 mono float frames; free with `cc_io_context_destroy` after the unit stops): input =
  `AudioUnitRender` into the scratch then `cc_audio_capture`, render = `cc_audio_render` straight into an
  interleaved stereo float `ioData` (any other layout renders silence and counts a fault); host time =
  `AudioTimeStamp.mHostTime` in ns, 0 when not valid; never allocate, lock, log or call Swift);
  `ConnectKit`: `@MainActor PanelStore: ObservableObject` (`@Published panel: PanelSnapshot?`, `state:
  ClientState`, idle `.stopped(.left)` before a join; it is the `ClientListener`: each callback hops to the
  main queue in order; `rejoinHandler(code, rejoin)`), `LinkPolicy.parse(_:allowAnyHTTPSOrigin:) ->
  GuestLink? { origin, code }` (`https://connect.corevideo.io/j#<code>` only, code from the fragment, 22-256
  chars `[A-Za-z0-9_-]`, any query refused, other https origins only when allowed (Debug, LAN lab;
  IPv6 literal hosts refused), `http` never), `KeychainStore` (`set/get/delete(account:)`, generic passwords under service
  `io.corevideo.connect`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, not synchronizable, data
  protection keychain on macOS too; `set` updates in place and adds only when there is no item, so a kill
  mid-write never loses the credential). IO teardown order (header): unit stop + uninitialize, then
  `cc_io_context_destroy`, then release the `AudioPort` (the context holds a raw `CcAudio *`). Generated names never clash with Swift/SwiftUI (no `Link`, `View`
  or `State` type). Tests (`swift test`, macOS host): `FFITests` (core-testnode: `joinGuest` -> `.live`
  with 2 strips, `.press(channel: 1)` -> strip 1 `.held`, `leave()` -> `.stopped(.left)`, with a 5 ms
  software device on the C ABI; `cc_render_proc` fills an interleaved buffer), `LinkPolicyTests`,
  `KeychainStoreTests` (item attributes always; the round trip skips on `errSecMissingEntitlement`: the
  data protection keychain needs a signed host, which an unsigned `swift test` on macOS is not).
  Task 9 adds to ConnectKit (platform neutral, so `swift test` covers it on the macOS host and the
  `apple` job again on the iOS simulator): `AudioRoutePolicy.decide(outputs:inputs:) -> RouteDecision
  { route, voiceProcessing, mode: SessionMode }` over `AudioPortKind` (iOS overload on
  `[AVAudioSession.Port]`, `SessionMode.avMode`): any output with an acoustic path (built-in receiver or
  speaker, AirPlay/HDMI/car = `.other`) -> `.speaker` + VPIO + `.voiceChat`; Bluetooth HFP/LE/A2DP ->
  `.bluetooth`, no VPIO; headphones, headset mic, USB audio, line out -> `.headset`, no VPIO; no output
  -> by input; only wired ports give `.headset` (the core's 10 ms floor); `categoryOptions` =
  `[.allowBluetoothHFP, .defaultToSpeaker]` (`.allowBluetooth` before Swift 6.2). `ClientControl` (the
  `ConnectClient` methods the app drives; `ConnectClient` conforms). `AudioSessionCoordinator` (`@MainActor`,
  `status: AudioStatus` idle/running/interrupted/resumeNeeded, over `AudioEngineControl` and
  `AudioSessionDriver` protocols): `start(micPermission:)` sends `set_mic` first (permission granted and
  an input present; again only when that changes), activates, `route_changed`, starts the unit, then
  `audio_interrupted(false)` (final review I1: an interruption left over from a show that ended during
  a call never keeps the next show listen-only); a failed start (a call still holds the session: iOS
  refuses the activation) joins anyway with `audio_interrupted(true)` and "Resume". Interruption began ->
  `audio_interrupted(true)` before the unit stops; ended (with or without `shouldResume`) -> reactivate,
  start, `audio_interrupted(false)`; refused in the background -> `resumeNeeded`, one automatic retry on
  the next foreground, then the Resume action; an interruption with no end event (iOS may suspend the
  app during a call) reactivates once on returning to the foreground, a refusal there leaves
  `resumeNeeded` (the UI shows "Audio interrupted" always with Resume). Route change: `oldDeviceUnavailable` ->
  `route_changed(route, lostPrevious: true)` before the rebuild; another change that needs a new unit ->
  `route_changed(.., false)` + `releaseAll` before the rebuild; a change that keeps the decision only
  reports latency; never a rejoin. Media services lost -> keys released, unit stopped; reset -> session
  and unit rebuilt.
  `JoinFlow.joinGuest` (`set_ear` and `set_sidetone_db` first, then `set_mic` and the audio start,
  then the join). `CommsPrefs` (UserDefaults: `connect.ear` = `both|left|right`, the web's key and
  values, default Both; `connect.sidetone` = dB, absent = off, clamped to -40..0; `connect.torch`, off
  by default) and `TorchPolicy.lit` (program only, switched on, foreground only); `ClientControl` has
  `setEar` / `setSidetoneDb` (Task 10). `NetworkPathPolicy` /
  `PathSample` / `PathChange` (`apply(sample, to: client)`): `set_network(kind)` only when the interface
  type changes (wired, Wi-Fi, cellular, other; no connectivity is not a kind); `network_changed()` when
  the type stays but the path changed: connectivity back after a gap, other interfaces (name and index)
  or gateways; identical repeats are nothing. ConnectAudioC adds `cc_io_install_callbacks(ctx)` (input
  callback on bus 1, render callback on bus 0), `cc_io_install_callbacks_mono` with
  `cc_render_mono_proc` (a mono output bus: the core's stereo into a preallocated buffer, folded to
  (L + R) / 2), `cc_io_context_render_count`, `cc_io_context_take_input_peak` (the
  context is a private `CcIoContextImpl` with relaxed atomics behind the public `CcIoContext`). Tests add
  `RoutePolicyTests`, `InterruptionTests`, `JoinFlowTests` (`testMicDeniedJoinsListenOnly`),
  `NetworkPathPolicyTests`, `CommsPrefsTests` (fakes in `Fakes.swift` log every call in order).
  Task 11 adds the app's sign-in: `AppSignIn` (`start(provider:)`: verifier and state each 32 bytes
  from `SecRandomCopyBytes` as 43 base64url chars, `app_challenge = base64url(SHA256(verifier))`,
  `https://connect.corevideo.io/auth/signin?provider=<p>&app=1&app_challenge=C&app_state=S` in a
  `WebAuthenticating` sheet (`SystemWebAuthenticator`: `ASWebAuthenticationSession` with callback
  `.https(host: "connect.corevideo.io", path: "/app/signed-in")`, `prefersEphemeralWebBrowserSession =
  false`, one at a time); the callback must be https on that host and path with exactly one `state`
  equal to S (constant-time compare over equal lengths) before anything else is read, then `error`
  -> `.failed`, else exactly one 43-char `code`; cancel -> `.cancelled`; `redeem_app_code`
  (`InvalidCode`/`SignedOut` -> `.failed`, `Network`/`Unavailable` -> `.unavailable`), then the session
  into the Keychain (a store failure calls `sign_out` and fails); `isStrayCallback(url)`: any
  `/app/signed-in` path), `SessionStore` (Keychain account `app-session`: one JSON item `{session,
  person_name, expires_at}`; malformed is deleted; never logged, never in UserDefaults; `AppSession`'s
  description, debug description and mirror redact the session, as connect-core's `Debug` does),
  `SecretStore` (`KeychainStore` conforms), `AccountAPI` (`.live` = the core's `redeem_app_code`,
  `fetch_me`, `sign_out`), `Account` (`@MainActor ObservableObject`: `stage` `.signIn` / `.shows`,
  `personName`, `me`, `status` `.signInFailed` / `.unavailable`, `signingIn`; init restores the stored
  session, one past `expires_at` is deleted without a fetch; `refresh()`: `fetch_me` SignedOut ->
  `sessionEnded()` (item deleted, sign-in card; `sessionEnded(signedOut: true)` from a signed-in
  client's `Stopped { SignedOut }` also sets `status` `.signedOut`, "Signed out" on the card, cleared
  by the next sign-in), other errors keep the session with `.unavailable`;
  answers from before a `sessionEnded` or `cancelPendingRefresh` (a Join started) are dropped;
  `refreshWhileVisible(sleep:)` every `refreshInterval` = 10 s; `signOut()` deletes the item first,
  then `sign_out` whatever it answers; guest rejoin items are never touched),
  `JoinFlow.joinSignedIn` (same order as the guest join), `ClientControl.joinSignedIn`. Tests:
  `AppSignInTests` (S256 with the RFC 7636 vector, the URL, every state/callback refusal never
  redeems, error and cancel, the Keychain item after redeem and nothing in UserDefaults, the account
  stages, sign out keeps guest rejoins, the 10 s refresh, late answers dropped)
- `apple/ConnectiPhone/` the universal iPhone and iPad app (phase 2 plan Tasks 9 and 10). `project.yml`
  (XcodeGen; `Sources`, `Tests`, `UITests` are synchronized folders, so adding a file needs no
  regeneration) generates the committed `ConnectiPhone.xcodeproj` (targets ConnectiPhone,
  ConnectiPhoneTests (hosted), ConnectiPhoneUITests; scheme ConnectiPhone; local package ../ConnectKit).
  `Config/Base.xcconfig` (project level: `DEVELOPMENT_TEAM = 42394L3353`, automatic signing, iOS 17.4,
  `TARGETED_DEVICE_FAMILY = 1,2`, Swift 5 mode, `CONNECT_ASSOCIATED_DOMAIN_MODE` empty, `#include?
  "Local.xcconfig"`, forced empty in Release); `Config/Local.xcconfig.example` (`?mode=developer`);
  `Info.plist` (bundle `io.corevideo.connect`, display name Connect, `UIBackgroundModes = audio`, the
  microphone and local network strings, iPhone portrait, iPad all four); `ConnectiPhone.entitlements`
  (`applinks:` and `webcredentials:connect.corevideo.io$(CONNECT_ASSOCIATED_DOMAIN_MODE)`);
  `ITSAppUsesNonExemptEncryption` = NO (standard protocols only: exempt), `PrivacyInfo.xcprivacy`
  (UserDefaults CA92.1; FileTimestamp C617.1 for the `stat` / `fstat` / `fstatat` / `lstat` the Rust
  standard library links into the Release device binary (CI checks the symbols); no tracking, no
  collected data). Sources: `App/`
  (`ConnectApp`: `onOpenURL`, `onContinueUserActivity`, scene phase, `delaysContentTouches` off;
  `RootView`: the panel, the guest join (`guestForm`), Your shows or the sign-in card (by
  `Account.stage`), theme, "Leave <show>?"; `AppModel`: one `Account` (Task 11: `JoinTarget` guest
  or signed-in show; `joinSignedIn` from Your shows on the production origin, `joiningShow` until live
  or stopped; `Stopped { SignedOut }` of a signed-in join -> `account.sessionEnded()`, the panel's
  "Signed out" bar has "Sign in" (`signInAgain`); `signOut` leaves a signed-in show first; `open`
  ignores any `/app/signed-in` URL (never redeemed, never pasted); a signed-in stop before live is
  Your shows' status), one `PanelStore`, one `Backend`
  (client + `AudioSessionCoordinator` + meter) per origin, guest link and remembered name, `RejoinStore`
  (Keychain account `guest-rejoin.<sha256(code)>`), `NWPathMonitor` -> `NetworkPathPolicy` ->
  `set_network` / `network_changed`, audio stopped on every `Stopped`, momentary keys released off the foreground, Release
  accepts only `https://connect.corevideo.io/j#` links, Debug any https origin; the Comms ear, sidetone
  and torch preferences (`CommsPrefs`; ear and sidetone to the core at once and before every join);
  the torch lit by `TorchPolicy` from the panel's tally and the scene phase; `Torch`: `AVCaptureDevice`
  torch only (no capture session, no camera permission), `flash(on:)`; `Fixtures.swift`, Debug
  only: `-fixture panel-busy|panel-idle|panel-talking|panel-nomic|media-blocked|audio-interrupted|panel-pro|panel-tally-program|panel-tally-nosignal|panel-killed|panel-ringing`,
  `-theme light|dark`, `-fixture-open-link <url>`, `-reduce-motion YES`, `-fixture-keep-defaults YES`
  (the fixtures' defaults suite is cleared at every launch otherwise), `-fixture-expect-ear <ear>` (the
  join is refused unless that ear reached the client first), `-fixture-signal-flash <s>`,
  `-fixture-rebuild-on-press YES` or `-fixture-rebuild-on-second-all-press YES` (bumps `AppModel.layoutGeneration` mid-hold; `-fixture-rebuild-delay <s>`), `-all-double-tap-gap <s>`, `-fixture-kill-on-all-press YES`,
  `-fixture-ring-timeout <s>`, `-fixture-answer-delay <s>`, `-fixture-active-call YES`,
  `-fixture-second-finger-ifb YES`, `-fixture-end-call-on-press YES` run a `PreviewClient` (emulates the core's
  panel model for every `PanelInput`) and a `PreviewTorch` with no network or audio; the account
  fixtures `-fixture signin|shows-mixed|shows-single|shows-empty|session-expired|signed-out-reconnect|signed-out-before-live`
  (`-fixture-signin failed|cancel`, `-fixture-signin-status failed`, `-fixture-guest-form YES`, `-fixture-open-link <url>`) run
  `FixtureAccountServer`, `PreviewWebAuthenticator` and an in-memory `FixtureSecretStore`, never the
  Keychain), `Audio/` (`AudioEngine`:
  one IO unit, `kAudioUnitSubType_VoiceProcessingIO` or `RemoteIO`, 48 kHz float, interleaved stereo out
  and mono in; on a VPIO route the modes are tried in order VPIO stereo, VPIO mono
  (`cc_render_mono_proc`), Remote IO, the one used logged (`mode`; `UnitCalls` injectable for tests), `MaximumFramesPerSlice` 4096, `rebuild` on the same `AudioPort`, teardown stop ->
  uninitialize -> `cc_io_context_destroy` -> dispose; `AudioSessionController`: `.playAndRecord`,
  48 kHz and 5 ms preferred, `cc_audio_set_latency` after each activation and route change,
  notifications forwarded to the coordinator), `Views/` (`JoinView`, `PanelView` with `PhonePanel` and
  `PadPanel` by `horizontalSizeClass` (iPad: 3 columns landscape, 2 portrait), `StripRow` (iPhone row,
  iPad `StripTile`, `TalkKey`: press/release as touches happen, `@GestureState` so a cancelled touch
  releases; VoiceOver activation = latch; a received call signal flashes 3 s (static under Reduce
  Motion), then holds until a tap on the strip; "Call" in the strip's context menu and VoiceOver
  actions sends one), `StatusBars` (`PanelStatus.items`; "Mic off · <who>" with OK), `Theme` (the web's OKLCH
  tokens, light and dark, with IFB, call and tally colours; system font on text styles), Task 10:
  `KeysRow` (`PressRelease` press/release gesture over the `KeyTouch` state machine; a touch the system cancels or a key whose view goes away sends that key's cancel (`Cancel`, `CallCancel`, `ReplyCancel`, or the never-latching IFB / All release), never a tap and never another key, `KeyFace`, `ReplyKey` (binds at the press, tap
  latches), `AllKey` over `AllTalkTaps` (any hold releases on lift; a double tap latches at its second lift when both presses were taps, a press while latched unlatches; a cancelled or torn-down touch releases, never latches and is not a tap), `IfbKey` (named by talent, hold only),
  `IfbRow`, `KeysDock`, `EqualRows` layout), `CallBar` (call bars with the call talk key and Hang up;
  `IncomingCallCard`: CALL, DECLINE / ANSWER ("ANSWERING" until active), docked with the calls; the
  panel stays live while it rings and the card stays until the node ends the call), `FeedsSection` (`FeedRow` iPhone, `FeedTile` iPad:
  listen, level, "No source", "Duck"), `TallyEdge` (6 pt edge on program / preview, `TallyBar` iPhone and
  iPad portrait, `TallyChip` iPad landscape; "No signal" dashed, never a colour), `CrewRow`
  (`CrewPills` "CALL" row, `CrewList` "CREW" sidebar; call, Mic off for controllers), `SettingsSheet`
  (`EarPicker` Both / Left / Right on the panel; the sheet: Sidetone and its level, Torch on a device
  with one, Leave, Sign out when signed in ("Sign out?")), Task 11: `SignInView` (Google, Microsoft,
  "Sign-in failed", guest link + JOIN to the guest join; `JoinView` has Back), `ShowsView` (top bar
  with the person's name and Sign out; live card with the large JOIN first, next time, org names
  only when multi-org, "No shows"; `.task` refresh every 10 s while active and no Join in flight;
  `ShowTime` "Today 9:30 PM" / weekday date time)). Layouts: iPhone keys row and calls docked at the foot; iPad landscape sidebar
  (IFB, CREW, calls, REPLY, ALL-TALK); iPad portrait IFB + CALL strip and REPLY / ALL-TALK. Tests: `AudioEngineSmokeTests` (simulator,
  real unit: renders, stops, VPIO -> Remote IO -> VPIO on one port), `KeyTouchTests` (press, release or cancel; a cancel is never a release; `AllTalkTaps`: a double tap latches at the second lift, a tap then a hold releases, a cancelled first or second press never latches), `AudioEngineFallbackTests` (VPIO
  stereo refused -> VPIO mono; VPIO refused -> Remote IO; everything refused throws), `KeychainHostTests` (round trip in
  the app host; skips on `errSecMissingEntitlement`), `PanelUITests` (fixtures; on an iPad in landscape
  and portrait: strips, tap latches and press unlatches, accessibility audit on busy/idle/talking dark
  and light (and audio-interrupted), listen-only keys disabled, universal link while live asks before
  leaving (Cancel stays, Leave joins the new link), audio interrupted offers Resume, media blocked),
  `ProPanelUITests` (Task 10: Reply binds at the press, All talk: any hold releases on lift, a double tap latches, a mic kill during a hold leaves it off; a tap then a hold stays momentary; a held key released (never latched, also within 260 ms) when the layout is rebuilt, All talk's second tap too; an ended call's held TALK lets go of that key only; IFB
  keys, incoming call over the live panel (Answering, still answerable after the ring timeout), call signal flash then held (Reduce Motion: static), feeds, tally edge and chip,
  torch only when enabled, controller Mic off, killed bar, Comms ear persists and reaches the core
  before the join, the audit on every pro fixture dark and light at the default size and Dynamic Type
  XL), `ShowsUITests` (Task 11: live first with the large Join, scheduled time, org names only when
  multi-org, "No shows", refresh every 10 s, Join in one tap, Sign out (top bar and Settings), sign
  in, failed and cancelled sign-in, guest link from the sign-in card, stray `/app/signed-in` ignored,
  expired session -> sign-in card, `Stopped { SignedOut }` mid-reconnect -> "Signed out" + "Sign in",
  before live -> the sign-in card with "Signed out",
  the audit on every account screen dark and light at the default size and XL); the audit and wait
  helpers are in `UITestSupport.swift`.
  Design: `docs/design/iphone-panel.md`; owner guide: `docs/apple/iphone-build-sign-install.md`.
  Task 12: `Sources/Probe/ProbeView.swift` (Settings > Probe, a button over the header's trailing edge so
  the sheet keeps its height (a row of its own grew the iPad's medium sheet and `testTorchOnlyWhenEnabled`'s
  tap stopped landing), opening full screen (a sheet over the iPad's
  form sheet left the dimmed panel's text and the clipped foot in the audit): Talk (Off or a channel the
  member may talk on, the first by default), Start/Stop (only while live), Share JSON (`ShareLink` of
  `ProbeFile`, `probe.json`), the last report's numbers (`ProbeNumbers`: full-width 44 pt rows; an
  adaptive `LazyVGrid` failed the audit's Dynamic Type and clipping checks), Done; Done or the view going away stops the probe, as does the show stopping); `ClientControl` gains `probeStart(talkChannel:)` and
  `probeStop()`; the preview client latches the probe channel and returns `Fixture.probeReport`
  (`-fixture-probe-report YES` shows it at once); `ProbeUITests` (behaviour in one orientation: default
  channel, Start/Stop, numbers, Share, Done mid-run leaves the talk key unlatched; the audit on the Probe
  screen dark and light, default and XL, every orientation).
  `apple/scripts/pick-simulators.py` (CI: newest iOS runtime with an iPhone and an iPad) and
  `package-scheme.py` (the package's `-Package` scheme)
- `crates/connect-testclient/` headless test client (test-only crate, never in a node build): joins over
  the WebSocket (read by a background task the whole time), str0m peer, Opus mono 32 kbit/s 10 ms FEC
  uplink from a software mic on absolute 10 ms deadlines sending the chirp probe, downlink decoded at
  arrival with a fixed 20 ms playout buffer, seeded uplink packet loss; talker, network and
  socket-reader threads at real-time priority (at default priority a loaded 4-core Windows runner
  held uplink frames up to 10 ms, the node's jitter buffer concealed them and isolation gates missed
  bursts); the socket is read by its own thread with a blocking receive and no timeout (Windows
  drops a UDP datagram that arrives as a `SO_RCVTIMEO` receive times out: one downlink frame every
  few seconds per client); `sign_test_token` signs join
  tokens with the fixture key. `join_with_feed` also offers the feed m-line (`sendonly`), which
  `start_feed_probe` / `start_feed_tone(hz, dbfs)` / `stop_feed` drive from a second talker thread
  (Opus mono 64 kbit/s 10 ms FEC, as the panel sends program audio). Uplink RTP is written with
  str0m's direct API (the client numbers its packets); `set_onset_padding(n)` sends `n` padding-only
  packets interleaved with each probe burst's first frames, as Chrome does with transport-cc. Latency definition (the spike's): emit = capture time of the onset
  sample, receive = decoded at arrival, playout buffer subtracted
- `tests/fixtures/` test-only Connect signing key (`connect-test-key.jwk.json`, never trusted in production)
  and signed join-token vectors (`join-tokens.json`) shared by the Rust verifier and the Worker signer tests.
  Regenerate the vectors with `cargo test -p connect-auth --features insecure-test-key --test fixtures -- --ignored regenerate_fixtures`;
  `fixtures_are_current` fails when the file is stale. That key is refused (whatever its kid) unless the
  `insecure-test-key` feature is on; only tests enable it (`cargo test -p connect-auth --features insecure-test-key`,
  a separate CI step), never a node build. Likewise `insecure-loopback-http` (off by default): without it `fetch_jwks` is https-only
  (`tests/loopback_refused.rs` pins that); `tests/fetch.rs` needs both features, and CI fails if `cargo tree -p connect-server` shows either on connect-auth
- `web/src/protocol/` generated TypeScript bindings, committed; never edit by hand
- `web/` the React + Vite web client (npm workspace), built to `web/dist`, which the Worker serves
  (`assets` in `wrangler.jsonc`: SPA fallback, `/api/*`, `/internal/*`, `/.well-known/*` always run the
  Worker first). Design: `docs/design/web-panel.md` (owner's pick, Direction A "Running lights";
  mockup in `docs/design/mockups/`). Guest join `/j#<code>`: the code is read from the fragment only and
  posted in a JSON body (`src/net/join.ts`: 202 "Starting" retried after `retry_after_s` for up to
  3 minutes, 503 "Show full" never looped, 429 waits `retry-after`, a node `Draining` refusal re-joins
  through the Worker once; the `rejoin` credential is kept per tab in sessionStorage by code and sent on every
later placement, so reconnects never spend a use). `src/net/session.ts` `ConnectSession` (WSS control read continuously,
  2 s pings, WebRTC peer with two audio transceivers: voice `sendrecv` and the feed uplink `sendonly`,
  whose encoding stays inactive until `setFeedTrack` puts a track on it; the offer is munged by
  `src/net/sdp.ts` per m-section: Opus `maxaveragebitrate` 32000 on voice, 64000 on the feed, and
  transport-cc left out (`rtcp-fb:<pt or *> transport-cc` and its extmap, with or without a
  direction; with it a second active audio stream made Chrome damage a talker's voice:
  9-11 of 15 bursts heard; evidence and likely mechanism in sdp.ts); `NotPermitted`, `Busy` and `RateLimited` errors never end the session); `src/net/media.ts`
  `getFeedInput` captures a feed input with echo cancellation, noise suppression and AGC off;
  `src/state/panel.ts` pure reducer (ported line for line to `connect-core/src/panel`: change both
  together and regenerate `tests/fixtures/panel-parity.json` with `REGENERATE=1 npm test -w web -- parity`),
  `outbound(prev, next)` derives every message sent and `txEnabled` is Gate 1 (mic track on only while a
  talk, IFB or all-talk key is down/latched or a call key is down); listen levels are clamped finite to
  -60..=6, feed pan to -1..=1 (a feed listen sends level and pan only once moved here: left out = the
  assign's). Phase 1 panel (design: `docs/design/web-panel.md` "Phase 1 additions"): Keys row (Reply,
  bound at press to the node's `ReplyTarget` and released on that key whatever the target is by then;
  All talk and IFB keys held only, Shift latches; one IFB key per IFB, named by its talent; on phone
  widths and landscape phones the Keys row rides in the sticky dock as compact 48 px keys, names wrapped
  (up to three lines), never truncated), Feeds row (listen, level, pan,
  "No source" when not live; the publisher's input, Publish and input meter, "Input blocked" / "No
  input" / "In use"; one publish change at a time; App re-publishes after a reconnect and retries
  once after 1 s on `Busy`), tally edge (`src/ui/TallyEdge.tsx`: red program / green preview 6 px
  viewport frame and top-bar chip, a neutral dashed "No signal" chip, never a colour from stale data or
  a lost link), the talent's IFB chip and "Duck" on its feeds, a Call key per talk strip (received: one
  three-beep tone, `src/ui/signal.ts`, a 3 s flash, then held until the strip is clicked or talked on;
  sent: one per 3 s, a `RateLimited` refusal shown on the key), the crew row always in the page (calls
  too) with a pill lit while that person transmits and the controller's "Mic off" on each pill, and
  `MicKilled` for this session drops every key and shows the kill bar ("Mic off · <name>") over the top
  bar until the next press (the node's re-sent `MicKilled` clears again). Private calls are blue,
  green is only tally preview and small health signs.
  Keyboard: 1-9 strips 1-9, 0 / - / = strips 10-12, Shift latches, a tap under 260 ms latches; R reply,
  A all-talk (Shift+A latches), Z X C V B N M IFB keys 1-7 (`src/ui/keys.ts`); Esc (and
  the live bar's Off) drops every talk and call key (`release_all`); Backquote talks on the active private
  call. The dock (top bar + live bar, alert bars; on phones, portrait or landscape by height, the
  compact Keys row) is sticky, and calls lie in a call bar fixed over the foot of the page, so a call
  moves no strip or key (`comms.spec.ts`); an incoming call rings
  (`src/ui/ring.ts`, WebAudio on the panel's output device, unlocked on the page's first gesture) and
  flags the tab title for up to 30 s (`ringingFrom`); a ring the browser will not play falls back to a
  pulsing call row and flipping title (`data-ring-audible="no"`). The dock is capped at half the screen;
  the call row is compact (48 px keys) on phones and short screens.
  Comms ear (owner 2026-12-24, `src/net/ear.ts`, `src/ui/EarPicker.tsx`): a Both / Left / Right radio
  group on the join card and, compact (headphones icon, group named for screen readers), in the live
  panel's top bar, where it switches mid-show with no reconnect (radios never count as typing, so the
  talk keys keep working with it focused); one setting, kept per device in localStorage `connect.ear` (default Both). Both plays the
  panel's `<audio>` element untouched; Left / Right mute it (it stays attached: Chrome feeds a remote
  track to Web Audio only while an element holds it) and play the mix folded to mono (1-channel
  speakers downmix) into one merger input, 10 ms gain ramps, on the context's `setSinkId` (or a
  MediaStreamDestination element where the context cannot pick an output); until the context runs the
  stereo element keeps playing (never silence). Ring and call-signal tones follow the ear (`toEar`).
  `ear.spec.ts` checks the radio group, the graph's gains, persistence across reload, the live switch,
  the join card inside 360 / 390 px viewports (16 px gutters), shots + axe.
  `src/testhooks.ts` (chirp mic, a feed input as the chirp or a 1 kHz -20 dBFS tone, remote-mix recorder) is built only by `vite build --mode e2e` into
  `target/e2e-web/dist`, never into `web/dist`. Signed in (plan Task 6, design "Signed-in joins"):
  `/` signed out is the sign-in card ("Google" / "Microsoft", links to `/auth/signin?provider=…`),
  `/signin/failed` the same card titled "Sign-in failed"; signed in it is Your shows
  (`src/pages/Shows.tsx`; `src/net/me.ts` `fetchMe` (401 `signed_out`, anything else `unavailable`),
  `nextTime`, `signOut`): the Worker's order, live rows with the large Join, open scheduled rows an
  outlined Join and their time, the rest their time or nothing, org names only when `multi_org`,
  "No shows", refreshed every 10 s while visible (30 s hidden) and on visibilitychange/focus, only the
  latest answer used and none after a Join started (`latestOnly`, `meStage`); the guest join card has a "Sign in" link. A Join enters the same
  panel (the person's name in the top bar; Leave returns to Your shows); `placeSignedIn`
  (`src/net/join.ts`: `POST /api/join {show}`, same-origin credentials, no Authorization; 202/503/429
  as guests, 401 `signed_out`, 403 `not_on_show`, 409 `not_open` as not started, other 503 a server
  error) places it and every reconnect; a reconnect refused as signed out stops with "Signed out" and
  a Sign in action, "Not on this show" with no action (`src/ui/stopped.ts`); signed in, the name stays
  in the panel's top bar on phones. No explanatory UI copy (owner rule)
- `tests/e2e-browser/` Playwright (Chromium) browser e2e: `seed.ts` builds the e2e web bundle, the
  `devnode` example and the chirp CLI, starts `wrangler dev` (fresh local D1, test key allowed,
  `STATIC_NODE_URL` at the node), the dev harness beside it (a wrangler dev registry private to the run)
  and the node, and seeds a 12-channel show, five guest members (A Producer: IFB, all-talk, controller; B and talent
  T hear the Program feed D publishes; T has tally PIN 1685), the feed, the IFB and their one-use guest
  links through the harness (ConnectAdmin, as Manage calls it), with the Worker's `TALLY_DEV_URL` at the
  harness's fake tally and `PLATFORM_DEV_URL` at its fake Manage SSO: two crew persons (`seed.persons`,
  crew 1 Jo Park talks and listens on 1, crew 2 Ana Ruiz listens on 1) on the e2e show, which is
  scheduled live for the run (static mode places nothing); crew 1 is also on a show opening within 2 h,
  one days away, one unscheduled and, in a second org, a live show (`seed.crewShows`); crew 2 is in the
  e2e org only; scratch in `target/e2e-browser/`. Links are one-use. Specs: `isolation` (A latches 1; B on 1 hears at least
  90% of bursts; C on 2 only: zero detections and nothing above -60 dBFS RMS while A talks, then a
  positive control: A talks on 2 and C hears it), `rejoin` (one-use link: the connection drops, the panel reconnects
  through the rejoin credential and hears again), `comms` (Off and Esc, sticky dock on a phone, ring + title,
  full-size call key on Backquote), `no_mic` (listen-only, keys
  disabled, still hears), `latency` (30 bursts A to B, p50/p95 to `test-results/latency.json`, reported not
  gated), `a11y` (axe on join, Starting, Show full and the panel idle, talking, in a call, connection lost and audio
  did not connect, light and dark; phase 1: Keys row, Feeds row, IFB ear, tally edges, call signal and
  mic-killed alert, desktop and phone: no serious or critical violations; screenshots in
  `target/e2e-browser/shots/`), `feeds` (D publishes the chirp feed; B assigned hears at least 90%; C
  unassigned: zero detections, under -60 dBFS, then a positive control; a panel that publishes and
  talks at once is heard on 15 of 15 bursts; the feed goes "No source" when D stops or closes),
  `ifb` (A holds the IFB key: talent T hears at least 90%, T's -20 dBFS feed tone falls 12 +/- 2 dB
  and comes back, C hears nothing, positive control), `tally` (fake tally program,
  preview, clear; "No signal" within 7 s of the source going quiet and at once when it is not live),
  `signin` (fake Manage: sign in as crew 1, live show first with the large Join, join in one tap and
  hear A on 1; a late /api/me answer never replaces the panel; crew 2 never sees the second org's show and its join is 403; sign-out in a second tab
  leaves the panel hearing A for 10 s on the same session; the next reconnect stops "Signed out";
  a second person on the same browser sees only their shows; axe on the sign-in card, failed,
  Your shows with, without and with three live shows (all on a 360 px screen), empty, the signed-in
  panel and "Signed out" are in `a11y`),
  `prokeys` (call signal flash, tone once, held until clicked or talked on; mic kill clears B's
  latched keys and they stay cleared, also from a controller in a call or a ring; reply
  binds to the last talker, all-talk lights every talk strip and never latches on a tap), `ear` (Comms ear radio group, Both by default, arrow keys; Left / Right reach the panel graph as
  ear gains 1/0 and 0/1 with the element muted, Both the plain element; remembered across reload; the live panel's
  group switches Left, Right, Both mid-session on one session; the join card fits 360 and 390 px with 16 px
  gutters; join card and live panel shots desktop and phone, dark and light, with axe)
- `tools/lan-lab/` the LAN lab (plan Task 12, decision 18; macOS only, `README.md` there):
  `lan-lab.sh [--ip <LAN IPv4>] [--host <name>]` builds devnode and connect-probe (release), starts
  wrangler dev (127.0.0.1:8787, `ALLOW_TEST_KEY=1`, `STATIC_NODE_URL=https://<host>:8443`, node secrets
  random per run via `openssl rand` (never committed),
  `PUBLIC_ORIGIN=https://<host>:8444`, local D1 in `target/lan-lab/`), the dev harness (8788), devnode
  (`CONNECT_HTTP_ADDR=127.0.0.1:8080`, `CONNECT_UDP_ADDR=0.0.0.0:3479`, `CONNECT_PUBLIC_IP=<LAN IP>`) and
  Caddy (`Caddyfile.tmpl`: `tls internal`, `:8444 -> 8787`, `:8443 -> 8080`, no port 80) on
  `<LocalHostName>.local`; `seed.ts` (node type stripping, ESM through `package.json`) seeds a
  two-channel show and two one-use guest links (iPhone: talk 1, listen 2; Reference: talk 2, listen 1)
  into `target/lan-lab/links.json`; prints them and Caddy's root path; Ctrl-C stops every process tree.
  `.github/workflows/lan-lab.yml` (advisory, never required; pushes touching the lab or the probe CLI,
  and on demand): shellcheck, the lab on a macOS runner, `caddy trust`, both links joined by two
  `connect-probe run`s for 30 s and paired both ways
- `tests/dev-harness/` dev-only Worker `corevideo-connect-dev-harness`: `POST /rpc/<method> {caller, args}`
  on loopback to the `ConnectAdmin` entrypoint (allowlist = its methods), for local seeding and the
  Playwright seed, and the fake CVP tally (`src/fakeTally.ts`, Durable Object `FAKE_TALLY` per show
  name): `GET /tally/<show>/watch-all` (WebSocket, the internal stream contract, 16 sockets then 429
  retry-after 30) and `POST /tally/<show>/publish` (one internal message as text, schema-checked, sent
  verbatim; on connect the last one with its age moved on, stale after 5 s), and the fake Manage SSO
  (`src/fakePlatform.ts`, one Durable Object `FAKE_PLATFORM`; signed-in joins plan Task 5):
  `GET /platform/authorize` (R67's parameters for client `connect`; any other `redirect_uri` than
  `<connect_origin>/auth/callback` or a bad parameter is a 400 page, never a redirect; signs in as the
  person set by `POST /platform/as {person_id}`, 409 when none; 303 with a 60 s single-use code),
  `POST /platform/rpc/redeem|access|revoke` (PlatformSso's bodies and answers; PKCE and redirect_uri
  checked, a code spent whatever follows), `GET /platform/jwks.json` (kid `platform-test-1`, the
  test-only `tests/fixtures/platform-test-key.jwk.json`) and `POST /platform/seed {persons, orgs,
  memberships, connect_origin}` (replaces everything; one C1 person token per membership with
  `connect`, product `["connect"]`, `iss` `<harness origin>/platform`). Connect uses it only through
  `PLATFORM_DEV_URL` (a loopback origin) with `ALLOW_TEST_KEY = "1"`: authorize, RPC over HTTP, the
  JWKS (the one loopback http JWKS allowed) and the issuer then all come from the harness
  (`src/web/platform.ts`); set without the test key, or not a loopback origin, `/auth/*`, `/api/me` and
  `/api/join` answer 500 misconfigured; `wrangler.jsonc` says `""`; nothing under `services/connect/src`
  imports `tests/` (`connect_src_never_imports_the_dev_harness`, on the `TEST_CONNECT_SRC` binding). Never deployed: no routes, `workers_dev: false`, `preview_urls: false`, 404 to any
  non-loopback host (all pinned by `services/connect/test/harness.test.ts`). vitest bundles it with
  esbuild as an auxiliary worker (`TEST_HARNESS` binding) for the relay and fake platform tests
- `crates/connect-server/examples/devnode.rs` local development node: the server binary's `main`, but it
  trusts the committed test key and fetches a loopback http JWKS (examples build with dev-dependencies, which enable `insecure-test-key` and `insecure-loopback-http`) and refuses a non-loopback Worker
  or a `CONNECT_NODE_ID`. Never a node build; the `connect-server` binary still refuses the test key
- `services/connect/` the Connect Worker (Cloudflare Workers + D1, wrangler 4.176.0; npm workspace of the
  root `package.json`). Show config, guest links (128-bit codes, only SHA-256 stored, uses counted by one
  conditional UPDATE and only on a `200`), signed-in joins (platform person access tokens verified by
  `src/platform-verify/`, a verbatim copy of `cvp-platform-core` `services/platform/src/verify/` at the
  commit named in each file header: never edit it, re-copy it), ES256 join tokens (`src/sign.ts`), JWKS,
  node reads (`/internal/shows/:id/config|version`, the resolved v2 `ShowConfig`), the tally relay
  (`src/tally.ts`, `GET /internal/shows/:id/tally`: same node-secret rule, WebSocket upgrade only
  (426), unknown show 404, archived 409; passes through the `TALLY` binding's
  (`corevideo-tally`, entrypoint `TallyInternal`) `/<slug>/watch-all` stream untouched under the slug
  stored now; authorized at the upgrade only: the 101 is passed through, so a node whose placement
  ends or whose show is archived mid-run keeps its open stream (that same show) until it closes it
  itself, when its last PIN-bound member or the show goes; a 429 is passed on with its retry-after; `TALLY_DEV_URL` (the dev harness fake) replaces
  the binding only with `ALLOW_TEST_KEY = "1"`, else 500 misconfigured; in vitest the binding is
  `test/stubs/tally.js`, which serves the fixture and names the path it was asked in `x-stub-path`;
  `tests/fixtures/tally-watch-all.json` is a verbatim copy of cvp-platform-core
  `services/tally/test-fixtures/tally-watch-all.json` (re-copy, never edit)). Signed-in joins also
  need `connect` in the token's products (403 otherwise; `CONNECT_PRODUCT` is typed against the vendored
  `PERSON_PRODUCTS`, which lists `connect` since the platform's Connect change), and refuse an archived show or a person
  who left the crew. **No admin key and no admin HTTP route** (owner 2026-12-23): Manage administers
  Connect only through the `ConnectAdmin` entrypoint (`src/rpc.ts`, a `WorkerEntrypoint` with no
  `fetch`, reached over a service binding; contract `src/adminApi.ts`, self-contained, copied verbatim
  into Manage). Every org method checks `caller.org_id === show.org_id` and org role owner/admin (else exactly
  `{ok:false,status:403,error:"forbidden"}`); a stored show of another org answers like an unknown
  show (getShow disabled, others 404 `not_enabled`, enableShow 409 `conflict` as for an own enabled
  show), and every write is guarded on the stored org (a show never changes org). Then it reconciles
  the platform show (name, slug, archived) and the crew (a crew past 100 members: 409
  `crew_too_large`, never truncated; getShow and removeGuest still run), then writes
  (`src/showAdmin.ts`). Server methods need `platform_admin`. Archived shows are never scheduled.
  Show model (`migrations/0005_manage.sql`, which deleted every phase 0 show): shows keyed by the
  platform show id; seven role templates per show (`SEED_ROLES`, Producer, Director, TD, Camera,
  Talent, A1, Stage; crew role picks the default, Director by hand only) seeded with four channels on
  `enableShow`; per-member overrides; feeds and IFBs. Crew reconcile never cuts audio: a person who
  leaves the crew while the show is live is marked gone (kept in the node config, refused joins,
  hidden from Manage) and purged when the placement ends (cron) or at once when nothing is live.
  Invited crew (Add crew plan, `migrations/0007_invited_members.sql`): Manage's crew list also carries
  open org invites (`{invite_id, name, email, crew_role}`) and, on people, `from_invite` (the invite
  they accepted). Each invite is a member row `kind 'invited'` (`invite` = the `i_` id, no person):
  producers prepare role, overrides and tally PIN; it is never in the node config (`resolveConfig`),
  cannot join, take a guest link, publish a feed or be IFB talent, and is validated as the person it
  would become (`prospectiveConfig`). Only `from_invite` carries it over (same member id and
  settings, the accepter's name; names and emails are never matched): whoever accepts the link
  inherits the prepared settings. `invite` stays on the person row as provenance, unique per show
  across kinds, so a stale Manage call still listing the invite keeps that row. An invite that
  leaves the list (expired, revoked, lapsed) drops its row and parks its settings in
  `parked_invited` under (show, email); a later invite for the same show and email restores them
  (`restored_at`, logged without the email). Parked settings go when restored, replaced, the show is
  archived, or 90 days after parking (`PARK_TTL_S`, cron `purgeParked`). Invite emails
  (`members.email`, `parked_invited.email`) are PII held by Connect: never logged, shown only in the
  Manage admin view, kept only as above. The invite email is also the Invited row's name
  (`members.name`, from Manage's entry) until the person accepts and the row takes their name.
  Every row counts toward the 100-member cap (`AdminShow.members_total`). Any later table rebuild uses 0007's holding-table recipe (copy out,
  DROP, CREATE, copy back; never RENAME, which leaves deferred foreign-key violations).
  An archived show refuses guest links (404) and signed-in joins (403). A guest `200` also returns `rejoin` (128-bit,
only its SHA-256 in `guest_rejoins`, bound to link + member + name, 12 h); `POST /api/guest {code, rejoin}`
re-mints a token without consuming a use, even on a used-up link, while the link is unrevoked and unexpired
and its member is still that guest_link member; anything else is 404 like a bad code. Join code sees only `Placer` (`src/placer.ts`):
  `StaticPlacer` while `STATIC_NODE_URL` is set (local dev, e2e; the static `NODE_SECRET` then reads every
  show), otherwise the capacity placer (`src/alloc/`, Task 12). `/api/guest`, `/api/join` and node bootstrap
  are rate limited per IP (`JOIN_LIMIT`, 1200 a minute); `/auth/*` and `/api/me` have their own `AUTH_LIMIT` (300 a minute per
  IP, keys `auth:<ip>` and `me:<ip>`, owner 2026-12-24). Web sign-in (signed-in joins plan Task 3,
  `src/web/`): `GET /auth/signin[?provider=google|microsoft]` stores a pending login
  (`web_logins`, `migrations/0006_web_sessions.sql`: SHA-256 of a 256-bit `state`, the PKCE verifier
  sealed under that state, 10 min) and 302s to `${PLATFORM_ISSUER}/sso/authorize` (client `connect`,
  `redirect_uri` always `${PUBLIC_ORIGIN}/auth/callback`, S256), setting `__Host-cc_login` = state;
  `GET /auth/callback` goes on only when query `state` equals that cookie (constant time) and one
  `DELETE ... RETURNING` spends its login row, then redeems the code over the `PLATFORM_SSO` binding
  (`corevideo-platform`, entrypoint `PlatformSso`; `src/web/platform.ts`, 5 s timeout, a throw =
  platform unavailable; `src/ssoApi.ts` is a verbatim copy of the platform contract, re-copy never
  edit), ends any session already on the request (its grant revoked best effort under `waitUntil`, never
  holding the redirect; if storing the new session then fails, the new grant is revoked too), and sets `__Host-cc_session` (fresh
  256-bit id; HttpOnly, Secure, SameSite=Lax, Path=/) then 303 `/`; any failure 303 `/signin/failed`,
  or `/` when a live session is already there (replay). `web_sessions` keeps SHA-256(id) and the grant
  plus per-org person tokens AES-GCM-sealed under HKDF(id) with AAD = row id hash, person and expiry
  (`src/web/seal.ts`; a relabelled row does not open and is deleted), 12 h idle (`last_seen_at` is
  touched at most every 5 min, so a session idle by the clock can end up to 5 min before 12 h of
  true inactivity), absolute min(7 days, grant expiry); expired or unsealable rows are deleted on
  load and by the minute cron. `POST /auth/signout` needs Origin = `PUBLIC_ORIGIN` (else 403), ends
  the session and revokes the grant best effort (204 either way). Every `/auth/*` answer is
  `no-store`, `no-referrer`; no code, state, verifier, grant, token or session id in a body or log, and an error this
  Worker did not raise is logged by class name only (`src/web/errors.ts`: a known own message, else the class name when it matches
  `^[A-Za-z]{1,40}$`, else `Error`). Every
  failed callback clears `__Host-cc_login`; duplicate or lowercase look-alike cookies are ignored.
  In vitest the binding is `test/stubs/platform.js` (answers set with `testSet`); unit tests use
  `FakePlatform` (`test/helpers.ts`). Your shows and session joins (plan Task 4, `src/web/me.ts`):
  `GET /api/me` (`AUTH_LIMIT` per IP, key `me:<ip>`) asks Manage (`access`) and saves the tokens,
  except within 60 s of the last refresh (`web_sessions.refreshed_at`) while every cached token has
  >= 120 s left (Manage down: cached tokens with >= 60 s left, else 503 `platform_unavailable`;
  `invalid_grant`: session ended, 401 `signed_out`), verifies each token with the platform JWKS
  (dropped and logged unless it names this person and the org it is filed under) and lists
  `myShowRows` (`src/db.ts`: present person member, not archived, org with a token) filtered by each
  token's `connect` product and `shows`, ordered live (live placement, or started and not ended) by
  name, scheduled by `starts_at`, the rest by name; `joinable` is owner ruling 1 (live placement, or
  from `starts_at - 7200` until `ends_at`, or until 12 h after `starts_at` when there is no end, which
  is also when such a show stops being reported live; unscheduled only when placed; under `STATIC_NODE_URL`
  nothing is placed, so only scheduled shows open). `POST /api/join` with no `Authorization` header
  is the session path: no session 401 `signed_out`, Origin = `PUBLIC_ORIGIN` else 403, the show's
  org token from the cache when every cached token has >= 120 s left (else refreshed as above), one
  refresh when the session holds no token for that org, then verify (`sub` = session person; no JWKS: 503 `platform_unavailable`, the one 503 code here), the
  personJoin member checks (403), 409 `not_open` when not joinable (no placement asked), then
  `personJoin` unchanged; the bearer path is unchanged. `PlatformJwksCache.get(db)` upserts every
  good fetch into `platform_jwks` and, when the isolate has no usable set and the fetch fails, verifies
  on the stored set (re-checked, at most 7 days old, its age logged). A grant revoked at Manage (or a
  suspended person) can still join on a cached token for up to its hour (plan decision 6): only the
  next refresh learns of it. Session end (sign-out, `invalid_grant`) never touches a
  show, member or placement. Native app sign-in (phase 2 plan Task 5, `src/web/app.ts`, `src/web/aasa.ts`,
  `migrations/0009_app_sessions.sql`): `GET /auth/signin?app=1&app_challenge=C&app_state=S` (C = the app's
  S256 challenge, S its state, each exactly 43 base64url chars; half an app sign-in or a malformed value
  is 400) is the same Manage round trip with `{C,S}` in `web_logins.app`; without `app_challenge` and
  `app_state` it is the web flow byte for byte. The callback picks the app branch from the login row,
  never the query, and returns before the web-session block: it never loads, ends or revokes a web
  session on the browser and sets no session cookie; it 303s `/app/signed-in?code=<256-bit>&state=S`
  (failures after the login row is read, and a code-less return on the browser's own state, which
  spends only an app row in one `DELETE ... AND app IS NOT NULL RETURNING`, 303
  `/app/signed-in?error=failed&state=S`; a non-NULL `app` that will not parse fails closed to
  `/signin/failed`, never completing as a web sign-in) after storing `app_codes` (SHA-256 of the code, C, the redeemed
  grant sealed under HKDF(code) with AAD hash|C|expiry, 60 s; a store failure revokes the grant).
  `POST /api/app/token {code, verifier}` (verifier = 43 base64url chars, 32 random bytes; code likewise 43) spends the code first (DELETE ... RETURNING), then needs
  S256(verifier) = C (constant time) and an unexpired code, else 400 `invalid_grant` and the grant is
  revoked; success stores a fresh app session (`web_sessions.kind = 'app'`, same 12 h idle / 7 day
  life) and answers `{session, person:{id,name}, expires_at}`. `Authorization: ConnectApp <id>` is the
  app session on `/api/me` and `/api/join` (no Origin check: a header is not browser-ambient; 401
  `signed_out` without a cookie when not live); the cookie path loads only `kind='web'` rows and the
  header only `kind='app'`, so a credential never crosses; on `/api/me` any other Authorization header
  is 401 `unauthorized`; `/api/join` keeps every non-ConnectApp header on the bearer path.
  `POST /api/app/signout` (ConnectApp) ends the row and revokes the grant, 204 always. `/api/app/*` is
  on `AUTH_LIMIT` (`auth:<ip>`); `/api/app/*` and `/app/*` answers are `no-store`, `no-referrer`.
  `GET /app/signed-in` is a static page (title "Connect", no script, CSP `default-src 'none'`, never
  echoes the query): never 404, because Apple's AASA CDN can lag a deploy by hours. `GET
  /.well-known/apple-app-site-association` serves `applinks` (`/j` with a fragment) and `webcredentials`
  for `APPLE_APP_ID` (`42394L3353.io.corevideo.connect` in `wrangler.jsonc`; empty or malformed: 404);
  `/app/signed-in` is deliberately not an applink. `run_worker_first` includes `/app/*`. Expired app
  codes are swept by the minute cron (their grants are not revoked: the code that unseals them is
  gone; Manage expires them). Config writes validate the whole new `ShowConfig`
  (connect-proto `validate` rules plus Worker-only rules in `src/validate.ts`) and land as one
  version-guarded D1 batch that bumps `shows.version`. Capacity manager (`src/alloc/`, spec 5): one
  `Allocator` Durable Object per region (`alloc:<region>`) serializes every placement and node change; state
  is in D1 (`migrations/0002_capacity.sql`), and the money and never-on-air invariants are also conditional
  SQL (a placement only if it fits 70% of capacity counting reported sessions, one live placement per show,
  a node row only under `max_nodes`). Shows go best-fit on running nodes, else the stopped spare, else a
  launch (EC2 Query API signed with `aws4fetch`, launch template only; `infra/aws/`). A cron every minute
  ticks each region: scheduled starts 5 min early, show end 15 min after the last member, idle nodes drained
  then stopped (StopInstances only after the node answered `200 {drained: true}`), one stopped spare, extras
  terminated after 24 h, unhealthy after 3 missed reports, DNS (`n-<id>.NODE_DOMAIN`, TTL `DNS_TTL_S` 60)
  rewritten on start. `ready` only once the record was written this boot and, if its address changed
  (`nodes.dns_ip`/`dns_changed_at`, `migrations/0004_dns_settle.sql`), `DNS_SETTLE_S` (TTL + 10 s for
  propagation and write latency) has passed (cold-start DNS race); `starting` meanwhile, with
  `retry_after_s` = remaining wait. Nodes bootstrap with a single-use 10-minute code (user data) for a
  per-node secret (HMAC of `NODE_SECRET_KEY`, only its SHA-256 in D1) that reads only shows placed on that node. Tests run on
  `FakeCloud`/`FakeDns`/fake node endpoints only (`test/alloc/`). The committed test key signs only with
  `ALLOW_TEST_KEY = "1"` (`.dev.vars` and `vitest.config.ts`; `wrangler.jsonc` must say `"0"`, which
  vitest enforces); otherwise every route answers 500. Nothing is deployed without the owner's yes

The plan's "Shared interfaces" section is the contract between crates and services: the
`connect-proto` types (implemented here), the Connect join token, and the Node to Worker capacity
API (`POST /internal/nodes/:id/report` every 10 s; `POST /internal/drain` answers `200 {drained: true}`
only with zero sessions, after which the node refuses `Hello` with `ErrorCode::Draining`, else
`409 {sessions}`; `POST /internal/undrain`; the node secret and TURN secret come from
`POST /internal/nodes/bootstrap {code, caps?}` → `{node_id, secret, turn_secret}` (`caps`: what the image
serves, from `node.conf` `CONNECT_NODE_CAPS`; known `turns_443` sets `nodes.turns_443`, unknown names are
ignored, a malformed list is 400 before the code is claimed and `boot.sh` asks again without it); node `GET /internal/stats`; join
answers `{node, token, ice}`).
Change the plan and the code together.

Note: `cargo test --workspace` unifies connect-server's dev-dependency features, so connect-auth's
feature-off test (`test_key_refused.rs`) runs only in CI's separate `cargo test -p connect-auth` step.

The node binary reads its secret from `CONNECT_NODE_SECRET` in the environment; `infra/node/boot.sh`
fills it by calling `POST /internal/nodes/bootstrap {code, caps}` (the binary has no bootstrap client).

`infra/aws/` holds the Connect-only IAM policy (`iam-policy.json`, checked by `test/alloc/aws.test.ts`) and
the launch template and DNS notes. `infra/node/` is the cloud node (README there): `Dockerfile`
(multi-stage, distroless, `nonroot`), `boot.sh` (IMDSv2 user data -> bootstrap -> root-only
`/var/lib/corevideo-connect/node.env`; per boot `/run/corevideo-connect/{server.env,caddy.env,turnserver.conf}`),
`Caddyfile` (TLS-ALPN-01 on 443, `/ws` and `/internal/*` to 127.0.0.1:8080; TURN over TLS on 443, Task 3b:
Caddy terminates TLS, then the layer4 listener wrapper sends a connection whose first byte is 0x00-0x3f (a
STUN message) as plain TCP to coturn's 3478 on the private address (`caddy.env` `CONNECT_TURN_TCP`) and
lets everything else fall through to the HTTP server; `protocols h1`; ALPN `http/1.1 stun.turn`;
`matching_timeout 60s`; `{http.request.tls.*}` is empty behind the wrapper), `caddy/Dockerfile` (Caddy 2.11.9 + `github.com/mholt/caddy-l4` v0.1.3 by xcaddy,
base images by digest, built on the AMI builder), `turnserver.conf` (coturn,
REST shared secret, relays only to the node's own mixer, user-quota 64 / total-quota 1600: 4 allocations per peer connection),
`turn-certs.sh`, `systemd/` units (all three images baked into the AMI, `--pull=never`), `images.env` (coturn by digest; test-only AL2023 and Pebble), `build-ami.sh` and
`launch-template.sh` (AWS; `--dry-run` prints every call, `--yes` runs; neither: refuse), and
`test/boot-test.sh` (Docker only; CI job `node image`; also the 443 front: a real TLS-ALPN-01 issuance from
Pebble through it, then `test/turn443_probe.py`: a TURN Allocate with the node's name as SNI on 443, and HTTPS
and a WSS upgrade on the same port). TURN credentials for join answers: `src/turn.ts`
in the Worker (24 h, per node; `turns:<node>:443?transport=tcp` last only for a node with `nodes.turns_443`,
migration 0008, so an older image is never advertised it); the web client passes `ice` to its `RTCPeerConnection`
(`web/src/net/session.ts` `peerConfig`). Real-time scheduling: `crates/connect-server/src/media/clock.rs`
(Linux `SCHED_FIFO` for media and `udp-rx`, 1 µs timer slack on media, encode pool `SCHED_OTHER` (set, not inherited) sized
one per core (a media thread blocks while its encodes run); Windows time-critical, encode pool one step below; macOS Mach
time-constraint policy for media and `udp-rx` (no privilege needed; without it a 10 ms sleep wakes 10-70 ms late and the
e2e gates fail), encode pool user-interactive QoS; the test client's talker, network and socket-reader threads match (through `connect-rt`). Open item, phase 5: measure the encode
pool's `install()` wake latency on real Apple Silicon, release build (the macos-15-intel CI VM woke workers up to 100-170 ms
late); move macOS encodes to the media thread only if it shows there. Refused -> one warning, `rt` in
`/internal/stats`) and an adaptive spin (`Sleeper`: spins only the recent wake lateness plus 20 µs,
20-300 µs). Its test `media_role_holds_the_tick` holds the median tick wake under 1 ms, but under 5 ms on a
macOS VM (`sysctl kern.hv_vmm_present`; GitHub's macOS runners wake 1-3 ms late at the median): macOS real
time is measured on real Apple Silicon, not CI VMs (owner rule, ruling in the test's comment). Capacity: `connect-load` (`crates/connect-testclient/src/bin/connect-load.rs`, `load.rs`)
and the local node `cargo run -p connect-server --example load-node` (trusts the test key; examples
build with dev-dependencies). `connect-load run` prints encodes per tick (from `/internal/stats`
`encodes`; `phase_ns` times each tick phase); `--limit-pct` and `--require <n>` make it a pass/fail
gate; `--distinct-mixes` gives every client its own mix (worst case: capacity depends on mix diversity, numbers in `infra/node/README.md`). `cargo run --release -p connect-server --example encbench` times one downlink encode.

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

Apple (macOS with Xcode; rustup adds the iOS and macOS targets):

```sh
apple/scripts/build-core.sh                       # apple/build/ConnectCoreFFI.xcframework + generated Swift
swift build --package-path apple/ConnectKit
cargo build -p connect-core --example core-testnode
swift test --package-path apple/ConnectKit        # FFI e2e, LinkPolicy, Keychain, route policy, interruptions
xcodebuild build -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone \
  -destination generic/platform=iOS CODE_SIGNING_ALLOWED=NO
xcodebuild test -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone \
  -destination "platform=iOS Simulator,name=<an iPhone or iPad>" CODE_SIGNING_ALLOWED=NO
xcodegen generate --spec apple/ConnectiPhone/project.yml   # after changing project.yml; commit the project
```

Signing and installing on a device is the owner's, on their Mac: `docs/apple/iphone-build-sign-install.md`.

The Worker (Node 24, from the repo root):

```sh
npm ci
npm run typecheck -w services/connect
npm test -w services/connect          # vitest in the Workers runtime, local D1
```

The web client and its browser e2e (from the repo root; Playwright needs Chromium once:
`npx playwright install chromium` in `tests/e2e-browser`, and cargo on PATH):

```sh
npm run typecheck -w web
npm test -w web                        # vitest: reducer, SDP munging, join flow
npm run build -w web                   # web/dist, served by the Worker
cd tests/e2e-browser && npx playwright test   # about 3 minutes
```

After changing `services/connect/wrangler.jsonc`, regenerate `worker-configuration.d.ts` with
`npm run types -w services/connect` (CI runs `wrangler types --check`). Local dev: copy
`services/connect/.dev.vars.example` to `.dev.vars`, apply migrations with
`npx wrangler d1 migrations apply corevideo-connect --local`, then `npm run dev -w services/connect`. Seed
and administer it through the dev harness (`tests/dev-harness`, never deployed): in a second terminal
`npx wrangler dev -c tests/dev-harness/wrangler.jsonc --port 8788`, then
`POST http://127.0.0.1:8788/rpc/<ConnectAdmin method> {caller, args}` (as `tests/e2e-browser/seed.ts` does).
For tally, set `TALLY_DEV_URL=http://127.0.0.1:8788/tally` in `.dev.vars` (the `TALLY` binding stays
unresolved under `wrangler dev`) and publish with `POST http://127.0.0.1:8788/tally/<slug>/publish`
`{"v":1,"status":"live","program":[…],"preview":[…],"known":[…],"ageMs":0}`.
For sign-in, `.dev.vars` sets `PLATFORM_DEV_URL=http://127.0.0.1:8788` and
`PUBLIC_ORIGIN=http://localhost:8787`; seed the fake Manage with `POST http://127.0.0.1:8788/platform/seed`
`{"connect_origin":"http://localhost:8787","persons":[…],"orgs":[…],"memberships":[{"person_id","org_id","products":["connect"],"shows":null}]}`,
pick who signs in with `POST /platform/as {"person_id":"p_…"}`, and enable shows with that person in the crew
(a show needs a schedule to open: nothing is placed under `STATIC_NODE_URL`). Run Connect with
`npm run dev -w services/connect -- --local-upstream localhost:8787`: otherwise `wrangler dev` takes the
route (connect.corevideo.io) as the upstream and rewrites the browser's same-host `Origin` to it, and
the session path's Origin check refuses every signed-in join and sign-out (`seed.ts` passes the same flag).
The harness answers only on loopback, has no routes, workers.dev or preview URLs, and binds the
running Connect session through wrangler's dev registry. Production has no admin path but Manage.

CI (`.github/workflows/ci.yml`) runs fmt, clippy, tests and the mixer bench on ubuntu, windows and macos, and the `worker`
job (ubuntu: npm ci, `wrangler types --check`, typecheck, test), and the `web` job (ubuntu: web typecheck,
unit tests and build, then the Playwright browser e2e; latency printed and uploaded with the logs and
screenshots as the `e2e-browser` artifact), and the `node image` job (ubuntu: builds `infra/node/Dockerfile`, never
pushed, and runs `infra/node/test/boot-test.sh`), and the `node capacity smoke` job (ubuntu: release
`load-node` pinned to 2 CPUs, `connect-load --step 100 --max 100 --limit-pct 1 --require 100`; the code
before shared encoders failed it; then 60 clients with `--distinct-mixes --require 60`), and the `core turn` job
(ubuntu, gating: pulls the pinned coturn image, builds the node's Caddy image, `CONNECT_TURN_TEST=1 cargo test -p connect-core --features
test-roots --test turn_e2e -- --show-output`), and the Apple jobs (phase 2 plan Task 7): `changes` (ubuntu:
`apple=true` when the branch's diff against main (`origin/main...HEAD`; on main, against the previous head)
touches `apple/`, `crates/connect-core`, `connect-rt`, `connect-proto`, `chirp`, `Cargo.toml`, `Cargo.lock`,
`rust-toolchain.toml` or `ci.yml`), `iPhone app compiles` (macos-latest, **required**, never
`continue-on-error`: `cargo build -p connect-core --target aarch64-apple-ios` and `--target
aarch64-apple-ios-sim`, `apple/scripts/build-core.sh`, `swift build --package-path apple/ConnectKit`,
`xcodebuild build -project apple/ConnectiPhone/ConnectiPhone.xcodeproj -scheme ConnectiPhone -destination
generic/platform=iOS CODE_SIGNING_ALLOWED=NO`) and `apple` (macos-latest, advisory, 150 min timeout: the XcodeGen check
(XcodeGen 2.49.1 by release zip and SHA-256 regenerates the project; any difference is recorded, the
committed project restored for the builds, the generated one uploaded as the `ConnectiPhone.xcodeproj`
artifact, and the last step fails), build-core.sh, `cargo build -p connect-core --example core-testnode`,
`swift test --package-path apple/ConnectKit`, a virtual audio device (BlackHole 2ch; the runner has none),
simulators from `xcrun simctl list devices available -j` (`pick-simulators.py`: an iPhone and an iPad of
the newest runtime; booted, microphone granted), ConnectKit's tests on the iPhone simulator
(`xcodebuild test` of the package scheme), the app's `xcodebuild test` on the iPhone and on the iPad,
a Release build for devices with its required-reason API symbols (fails on a category the privacy
manifest does not declare), the Debug app's symbols (informational), `.xcresult` bundles and the
XCFramework uploaded as artifacts), both `needs: changes` and skipped through `if:`
when `apple=false` (GitHub counts a job skipped by its condition as passing for a required check).
`iPhone app compiles` fails closed: `if: !cancelled() && (needs.changes.result != 'success' ||
apple == 'true')` and a first step that exits 1 when `changes` did not succeed (a job skipped because a
dependency failed would read as passing too). Its `swift build` compiles ConnectKit for the macOS host only;
the iOS compile of ConnectKit's Swift and C (and the link of the Rust static library into an iOS app) is
the app's `xcodebuild -destination generic/platform=iOS`, which must stay in that job. No build phase runs
`build-core.sh` (Xcode's user-script sandboxing): CI runs it first, the owner guide says to run it. The path filter covers connect-core and its normal dependencies, not
`core-testnode`'s dev-only inputs (`connect-server`, `connect-testclient`, `connect-auth`,
`connect-server/tests/common`): a change there that breaks the Swift FFI e2e does not trigger the advisory
`apple` job (ubuntu's `clippy --all-targets` still compiles the example).
`.github/workflows/rerun-mac-capacity.yml` (`workflow_run` of ci; `actions: write`, `checks: read`; no
checkout, no secrets, event fields through env only) re-runs only the `iPhone app compiles` job
(`POST /actions/jobs/{id}/rerun`), at most twice per run, when it was cancelled with no runner and its
check run carries GitHub's "not acquired by Runner" annotation (a cancel by hand or by a newer push has a
different one), and the run is still its branch's newest push run. A failed gating job is never retried by
it. Accepted race: a push landing between the newest-run check and the re-run can be cancelled by the
re-run (it re-enters ci's concurrency group).
**CI rule (owner 2026-12-25):** ubuntu, windows, worker, web, core turn and `iPhone app compiles` gate
merges; everything else on macOS (the rust matrix leg, `apple`, later audio e2e, simulator unit and UI
tests) is advisory. Gate on those job checks, not the workflow conclusion: when no macOS runner is
acquired for an advisory job the run reads `failure`. `iPhone app compiles` must be a required status
check in main's branch protection (owner step).
Rust is pinned to 1.100.1 (`rust-toolchain.toml` and CI); bump both together. Actions are pinned by commit SHA.

## Global constraints

- Opus 48 kHz. Uplink mono, 10 ms frames, ~32 kbit/s, in-band FEC on, DTX off. Downlink stereo personal
  mix, 10 ms frames, ~64 kbit/s.
- Mixer tick 10 ms (480 samples at 48 kHz). Server jitter buffer 0-30 ms extra (floor = play at the
  first tick after arrival); client 20-60 ms. Server SDP answer carries `a=ptime:10`; padding-only RTP
  packets are dropped before decode and their sequence numbers are never concealed as lost frames. LAN gate 75 ms p95 wired native (spike: docs/spikes/2026-12-latency-budget.md).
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
