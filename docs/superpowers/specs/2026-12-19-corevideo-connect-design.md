# CoreVideo Connect: production intercom for web, iPhone, Mac and Windows

Status: **approved by the owner 2026-12-19; cloud capacity amended at the owner's request 2026-12-22; LAN latency target amended 2026-12-23 after the latency spike; iPhone, TURN and client jitter amended 2026-12-25 (owner, phase 2 plan); phase order, desktop ASIO and desktop feed publishing amended 2027-01-01 (owner, phase 4 plan)**.
Decisions marked **(owner)** were made by the owner in conversation; decisions marked **(call)** were
made by the designer and can be overruled.

## 1. Why

Unity Intercom is the software intercom most small and mid-size productions use: phones and computers
replace beltpacks and keypanels over IP. It has real gaps:

- **Server is Mac-only** and capped (58 or 63 users depending on which page you read; "each Mac server
  computer will have limits").
- **No browser client.** A guest or remote talent cannot join from a link.
- **No published latency or codec.** Independent reports: about 100 ms on a good LAN, plus about 200 ms
  Australia to a US cloud server.
- **Everything is an add-on.** $659.99 base (3 users, 1 group, 1 feed), then users, I/O ($259.99), tally
  ($659.99), channels ($789.99), feeds ($529.99), encryption via Pro ($599.99/year), Connect server
  linking ($659.99 per Mac). Cloud Standard is unencrypted.
- **Six channels on screen at a time**, a holdover from hardware panels.
- No public API; tally needs extra hardware for anything but ATEM.

CoreVideo already has the pieces a production intercom needs around it: CoreVideo Pro (program audio,
tally), the CoreVideo platform (one account, organisations, seats; spec `2026-12-19-corevideo-platform-design.md`
in the Pro repo), tally.corevideo.io, remote.corevideo.io, and ZComms (push-to-talk, latch, sidetone,
speexdsp echo cancellation, channel isolation proven live, and the chirp-probe end-to-end detector).
Connect is the intercom in that ecosystem and a standalone Unity replacement.

## 2. Goals, non-goals, anti-goals

**Customers (owner): all equally** — CVP show crews, broadcast and event crews, remote talent and guests.

Goals:

1. Full-duplex party-line intercom with talk/listen keys, latch and momentary, on **web, iPhone, Mac and
   Windows (owner)**.
2. First customer release includes **(owner)**: party lines, private calls, IFB with ducking, program
   feeds with per-feed volume, tally (CVP, ATEM, vMix, OBS), and hardware bridging (4-wire, 2-wire via
   an interface, Dante, audio interfaces).
3. **Hosted cloud plus a local box (owner)** on Windows or Mac running the same server code, for shows
   with poor or no internet. **The box links to the cloud (owner)** so venue crew and remote people share
   party lines, and keeps working when the internet drops.
4. **Measured, published latency.** Targets, mouth to ear, p95: **LAN 75 ms (owner 2026-12-23)**;
   same-region internet 120 ms; further = network round trip / 2 + 60 ms. Measured automatically with
   the ZComms chirp probe. The phase 0 latency spike (`docs/spikes/2026-12-latency-budget.md`) measured
   the server path at 34 ms p95 and composed wired-native mouth to ear at about 100 ms with default
   Windows shared-mode audio and about 70 ms tuned, so 50 ms is not reachable as a default. **75 ms
   requires the native clients to trim the defaults** (render buffer of one device period instead of
   cpal's full buffer, 20 ms client jitter buffer); it is unproven until the phase 3/4 native clients
   are measured, and the Windows and Mac clients are built to that budget.
   **Low-latency mode (owner 2026-12-23):** an opt-in setting on the native apps for wired LAN use,
   aiming at 50 ms: exclusive-mode audio device (WASAPI exclusive/ASIO on Windows, small CoreAudio
   buffers on Mac; the headset cannot be shared with other apps while it is on), Opus low-delay mode
   (no in-band FEC), minimum client buffers, and render scheduling aligned to packet arrival. Measured and published separately; not a release gate.
   **The gate applies to wired native clients (call).** Browser and iPhone-on-Wi-Fi are measured and
   published per client type, with their own numbers, and are not release gates.
   **iPhone (owner 2026-12-25):** pass/fail is 75 ms p95 end to end (device-reported I/O included) on
   wired only (wired Ethernet and a wired headset through a USB-C hub); Wi-Fi and Bluetooth are best
   effort, measured and published.
5. Encryption always on, every tier **(call)**.
6. All of a user's channels visible at once, no group paging **(call)**.
7. **Per seat, every feature included (owner)**: subscription per concurrent user plus a weekly event
   pass; the local box and box-to-cloud linking are included.
8. One CoreVideo account: sign-in, organisations and seats come from the platform.

Non-goals (first release) **(call)**: Android; Apple Watch; our own beltpack hardware; Stream Deck and
Bluetooth PTT buttons; GPIO; Linux as a product platform (Linux only as the cloud server host, as CI
runners are today); video.

Anti-goals — a release that does any of these has failed even if it works:

- **Someone hears a channel they are not assigned to**, or a private call leaks. Zero tolerance, gated
  like CVP outputs.
- **Audio drops because of a licence, platform or Stripe problem.** Never on air: enforcement only at join.
- Latency we have not measured, or a number on the website we cannot reproduce.
- An operator has to type IP addresses or open ports for a normal cloud show.

## 3. Owner decisions (2026-12-19)

| Topic | Decision |
|---|---|
| Customers | All equally: CVP crews, broadcast/event crews, remote talent/guests |
| Hosting | Cloud plus a local box (Windows/Mac), same server code |
| Box and cloud | Linked to the cloud so venue and remote people share the show; box keeps working offline |
| Desktop/mobile clients | Native, on one shared core: SwiftUI for iPhone + Mac, WinUI for Windows |
| First release scope | Party lines + private calls + IFB + program feeds + tally + hardware bridging |
| Pricing | Per seat (concurrent user), every feature included, plus weekly event pass |
| Audio path | Server mixes: one personal mix per listener |
| Offline joins | The box admits new joins with no internet: cached crew list, box-signed join tokens, local guest links |
| Box-cloud link scope | Everything crosses: party lines, private calls, IFB, feeds, tally, one roster; box runs the show while linked; LAN clients fail over to the cloud if the box dies |
| Event pass | Standalone (no subscription) or top-up for subscribers; expiry mid-show cuts nobody off |
| Dante | Customer's Dante Virtual Soundcard or Dante interface, seen as an ordinary audio device; native Dante SDK later if customers ask |
| Cloud capacity (2026-12-22) | Cloud servers start and stop on their own so idle time costs nothing; organisations share servers; each server has a member limit, shows are placed by capacity, and new AWS servers start when the running ones are full |
| Pro panel keys (2026-12-23) | First release adds call signal, reply key, remote mic kill and all-talk, after a comms-domain design review against professional intercom panels |
| LAN latency (2026-12-23) | Release gate 75 ms p95 for wired native apps on normal audio settings; opt-in low-latency mode (exclusive device, low-delay codec) aiming at 50 ms, published separately |
| Managing it (2026-12-22) | Everything from manage.corevideo.io: customers see shows and seats only; the owner gets a Servers page (platform admin) to watch and override |

## 4. Approaches considered

**Audio path (owner picked A):**

- **A. Server mixes.** Each talker sends one stream; the server builds a mix-minus per listener and sends
  one stream back. Bandwidth is 1 up + 1 down whatever the number of talkers. IFB ducking, feeds, hardware
  ports and the box-cloud link are just more mixer inputs and outputs. Costs server CPU (about 100 Opus
  encodes per 10 ms per show, fine on one box). This is how hardware matrices work.
- B. Forward streams (SFU, e.g. LiveKit), clients mix. Cheaper server, off the shelf; bandwidth grows with
  talkers, every client reimplements ducking and feeds, and bridging still needs a server mixer.
- C. Hybrid of A and B. Two audio paths to build and keep identical. Rejected.

**Clients (owner picked native on a shared core):** rejected a web app in a Tauri/Electron shell (browser
audio limits: latency, device routing, global PTT hotkeys) and Flutter/React Native (every audio feature
needs a native plugin per platform anyway).

**Hosting (owner picked cloud + box):** rejected cloud only (loses offline venue shows) and local only
(remote talent needs port forwarding).

## 5. Architecture

```
                    manage.corevideo.io (platform: people, orgs, seats, shows, JWKS)
                                   |  tokens verified locally
   connect.corevideo.io (Worker: show config, mixer allocation, web app)
                                   |
             +---------------------+----------------------+
             |                                            |
   Cloud mixer node (AWS, per region)            Local box (Windows/Mac, venue LAN)
   connect-server, many shows per node           connect-server, one show at a time
     ^      ^        ^                             ^      ^          ^
   web   iPhone  Mac/Windows                     clients  audio ports   link --> cloud node
                                                          (ASIO/WASAPI/CoreAudio, Dante DVS)
```

**One server binary, `connect-server` (call: Rust, tokio).** The same crate runs as the cloud mixer
(Linux container) and inside the local box app (Windows service with tray UI; macOS launchd agent with
menu-bar UI). Rust because the mixer is hard real time (no GC pauses) and the same audio code is reused
in the native client core.

**Transport: WebRTC everywhere (call).** Browsers require it; it gives DTLS-SRTP encryption, ICE/NAT
traversal and Opus for free. The server uses **str0m** (sans-IO Rust WebRTC), so the mixer owns its
clock and threads. Native clients use the same crate in the shared core. TURN over TCP/TLS 443 is the
fallback for locked-down networks (cloud only; coturn alongside each node, call).

**Control: one WebSocket per client to its mixer node** (versioned JSON messages, schema in
`protocol/`). Carries join, key state, private-call signalling, IFB, levels, tally, roster and
config changes. Key state also travels in-band so the mixer reacts within one tick.

**Shows (call).** A Connect show **is** the platform's Show record (same id, org, slug, crew
allow-list). Connect adds its config (channels, roles, feeds, ports, tally bindings) keyed by the
platform show id. That is what makes "Pro attached to the same show = tally with nothing typed" work.

**Show allocation (call).** `connect.corevideo.io` (Cloudflare Worker + D1, matching the platform's
build approach) holds Connect show config and places each live show on one cloud mixer node in the
region the show owner chose. A cloud-only show lives on exactly one node; clients get the node URL and a
short-lived join token from the Worker. A linked show runs on a box and one cloud node (section 9).

**Cloud hosting (call): AWS EC2 in us-east-1 first**, more regions as customers need them. Cloudflare
Workers cannot run a UDP real-time mixer; the platform's control plane stays on Cloudflare. AWS over
cheaper always-on hosts because a stopped EC2 instance costs only its disk, which suits start/stop;
revisit if the fleet ends up always on. Production deploys need the owner's yes, as for the platform.

### Cloud capacity (owner 2026-12-22; the numbers and mechanics are calls)

Customers never see servers: they schedule or start a show and join. The Connect Worker runs the
capacity manager.

- **Slots.** A node's capacity is the number of members it can mix with tick overruns under 0.1%,
  measured on the real instance type (phase 0). Shows are placed against 70% of that, leaving headroom
  for a show that grows; joins are refused (`ShowFull`) only above 100%. A show is limited to 100
  members, so one show always fits one node if capacity is at least 143; if the measurement comes in
  lower, the per-show limit is lowered to fit.
- **Reservation.** A show reserves its crew-list size plus its guest slots (show setting, default 5).
  A reservation bigger than 70% of a node gets an empty node to itself rather than being refused.
- **Placement.** One allocator per region (a Durable Object, so two placements can never race) puts a
  show on the running node with the least free space that still fits its reservation, so other nodes
  empty out and can stop. No room: start the stopped spare. No spare: launch a new node from the
  Connect launch template. **A show stays on its node from start to end; live shows are never moved.**
- **When nodes start.** A show with a start time is placed and its node started 5 minutes before.
  "Start show" (admin) or the first join of an unscheduled show places it at once; joiners see
  "Starting" and the client retries until the node is up (about a minute from stopped).
- **When nodes stop.** A show ends 15 minutes after its last member leaves, or at its scheduled end
  if nobody joined. A node with no live shows and none due in the next 30 minutes is drained, then
  stopped. Draining is two gates: the Worker asks the node to drain; the node agrees only with zero
  sessions and then refuses new joins (the client goes back to the Worker and is placed elsewhere);
  only then is the instance stopped. A stop never cuts audio (never on air).
- **Spare.** One stopped node per region is kept ready (disk cost only). Stopped nodes beyond the spare
  are terminated after 24 hours.
- **Health.** Nodes report every 10 s: sessions per show, tick overruns, CPU. A node that misses three
  reports gets no new shows and is flagged; it is never stopped automatically while it last reported
  sessions.
- **Cost limits.** A maximum node count (default 10) caps spend; at the cap a new show gets "at
  capacity" and the Servers page flags it. The AWS account's own instance quota is shown beside it,
  and an AWS billing alarm is set at an amount the owner picks.
- **Names and TLS.** Each node is `n-<id>.connect.corevideo.io`. The Worker rewrites its DNS record
  (DNS only, TTL 60) whenever the node's public IP changes on start; the node gets its own certificate
  on first boot and keeps it on disk across stop and start. A node is answered `ready` only when its
  record has been written for this boot and, if that write changed the address, at least one TTL
  plus 10 s (70 s, for propagation and write latency) has passed since, so no resolver or browser still holds the old address; until then joins
  get `starting` with `retry_after_s` set to the remaining wait. A warm node, one back on the same
  address, or a node's first record is not delayed.
- **Servers page (manage.corevideo.io, platform admin only).** Per node: region, state, shows on it,
  slots used and cap, health, hours and estimated cost this month. Actions: Start, Stop (refused while
  it has sessions), Keep on (exempt from idle stop), and the maximum node count. Built in the platform
  repo in Connect phase 1 against the Worker's admin API; phase 0 has the same actions in the admin CLI.
  "Keep on" across the fleet turns this into always-on servers with no code change.
  **Amended 2026-12-24 (owner 2026-12-23, "wire it all into Manage"):** the page calls the Connect
  Worker over a Cloudflare service binding (`ConnectAdmin` RPC entrypoint), not an HTTP admin API;
  the phase 0 admin key and `/api/admin/*` routes are deleted in phase 1.
- **Customer AWS accounts (phase 4a; owner 2026-12-24).** An org can run its servers in its own AWS
  account instead of CoreVideo's. AWS offers no third-party sign-in that grants access, so the org
  admin connects the account: Manage → Servers → "Use my AWS account" picks a region and opens a
  CloudFormation quick-create link in the customer's own AWS console. The stack creates a security
  group, a launch template on the Connect node image (shared to that account) and an IAM role that
  only CoreVideo's AWS principal can assume, with a per-org external ID, and only with the node
  permissions CoreVideo's own fleet uses (run, start, stop, terminate and describe instances tagged
  for Connect, from that launch template, on the allowed instance types). CoreVideo never holds the
  customer's AWS credentials; the Worker assumes the role (short-lived STS credentials) for each
  action. Manage detects the finished stack and shows the account as connected. From then on that
  org's shows are placed only on nodes in its account: the same capacity manager rules (placement,
  start/stop, drain, spare, health, never on air) run per account, with the customer's own node cap.
  Disconnecting is deleting the stack in AWS, which ends access at once; Manage then marks the
  account disconnected and refuses new show starts until it is reconnected or the org returns to
  CoreVideo's servers (live shows are not cut by anything CoreVideo does). The customer pays AWS
  directly for instances and data. Pricing (owner 2026-12-26): the seat price is the same as on
  CoreVideo's servers, with no discount for bringing an account; "Use my AWS account" is offered on
  the Nonprofit and Enterprise plans, the customers with AWS credits or committed spend. CoreVideo takes on sharing each new node image to connected accounts, surfacing the
  customer's AWS errors (quotas, service control policies, missing image) plainly on the Servers
  page, and a support path for them. Crew see no difference.
- **Shows bigger than one node (later).** The box-to-cloud link (section 9) reused between two cloud
  nodes: one show spans both, everyone still hears one mix, members on the second node gain one hop.
  Built only when a show actually nears node capacity.

## 6. Audio

- **Codec (call):** Opus 48 kHz. Uplink mono voice, 10 ms frames, ~32 kbit/s, in-band FEC on, DTX off.
  Downlink stereo personal mix, 10 ms frames, ~64 kbit/s (stereo so feeds and channels can be panned, as
  Unity pans feeds L/R).
- **Mixer tick:** 10 ms. Per tick: decode active inputs (keyed talkers, feeds, hardware ports, the cloud link),
  then for each listener sum the channels they listen to, minus their own voice, apply per-channel and
  per-feed gain, pan, priority ducking and IFB ducking, limit, encode. Listeners whose mix would be
  identical (same listen set, no own voice in it, same gains) share one encoder.
- **Talk gating:** a client sends audio only while a talk key is down or latched (track muted otherwise),
  and the mixer also ignores input from anyone not keyed on a channel. Two independent gates protect the
  "never hear what you shouldn't" anti-goal.
- **Jitter buffers:** adaptive. Server side 0-30 ms extra per input: the floor is "play at the first
  tick after arrival", growing one frame on underrun and draining back after 0.5 s without one (the
  spike showed a fixed 10 ms floor costs 10 ms and doesn't remove underruns). Client side 20-60 ms;
  native clients on a wired network with a wired audio route start at 10 ms (owner 2026-12-25), 20 ms on
  Wi-Fi, cellular or Bluetooth; low-latency mode pins both to the minimum.
- **Browser packet size:** the server's SDP answer carries `a=ptime:10`; Chrome sends 20 ms packets
  without it. Empty (padding-only) RTP packets are dropped before decode; the sequence numbers they
  take are skipped by the jitter buffer (the RTP time runs on without a gap), never concealed.
- **Echo, noise, gain:** browsers use their built-in processing. iPhone and Mac use Apple voice
  processing I/O. Windows uses WebRTC APM (AEC3, noise suppression, AGC) via the
  `webrtc-audio-processing` crate (call: replaces ZComms speexdsp, which measured 40.6 dB ERLE but is
  weaker on double talk). Sidetone is local, never round-tripped.
- **Hardware ports** (local box only) are mixer members like users: a 4-wire port has an input (talks
  into its channels) and an output (its own mix-minus). 2-wire party lines connect through an external
  2-wire/4-wire interface (e.g. Studio Technologies 545DR) and appear as 4-wire ports with a return trim.
  **Dante (owner):** through the customer's Dante Virtual Soundcard or a Dante audio interface, which
  appears as an ordinary ASIO/WASAPI/CoreAudio device. No Audinate SDK in the first release.

## 7. What users can do

Model (stored per show in the Connect Worker):

- **Channel** (party line): name, colour, number. Up to 128 per show.
- **Member**: a person, guest, hardware port or the cloud link. Per channel: talk, listen, both; default
  listen level; pan; priority listen. Amended 2026-12-24: an invited person is a member before they
  accept; settings carry over to whoever accepts the invite (the link is a bearer credential), the
  row taking their name; expired or revoked invites park settings for 90 days.
- **Roles (call):** templates of channel assignments (Producer, TD, Camera, Talent, A1, Stage). The
  platform's crew role (`td`, `a1`, `producer`, ...) picks the default template at join.
- **Private call:** member to member, off the party lines; ring, answer, hang up.
- **Call signal (owner 2026-12-23):** a member with talk on a channel can send a call signal on it:
  every listener's tile flashes and a short tone plays, so people with a headset off or a channel
  turned down notice. Rate-limited per member; shown on the roster as who called.
- **Reply key (owner 2026-12-23):** one key that talks back to whoever last spoke to you, on the
  channel or call they used, while held (latchable like any key). Only routes the member is allowed
  to talk on.
- **Remote mic kill (owner 2026-12-23):** roles marked as controllers (Producer, Director, TD by
  default) can drop another member's latched keys and mute their input until that member presses a
  key again. Logged on the roster; never disconnects anyone.
- **All-talk (owner 2026-12-23):** a key, given by role (Producer/Director by default), that talks on
  every channel the member may talk on at once.
- **IFB:** a feed path into a talent member's ear. An IFB key on a producer's panel talks into that
  talent's ear and ducks their program feed by a set amount (default 12 dB, call).
- **Program feeds:** listen-only sources (show audio, mix-minus, a director's return). Sources: a desktop
  client or the local box publishing an audio input as a feed (first release); CVP publishing program
  audio directly (later, own spec). Up to 64 per show; per-listener volume and pan.
- **Comms ear (owner 2026-12-24, "Comms ear: Both · Left · Right"):** a per-device panel setting so
  crew can put all of Connect's audio in one ear while a Zoom meeting plays in both. Left / Right fold
  the whole Connect output (channels, private calls, IFB, feeds, ring and call-signal tones) to mono in
  that ear only, the other ear silent; Both is the stereo mix unchanged (the default). Remembered on the
  device; client only, no server or protocol change. The native clients (phases 2-4) get the same setting.
- **Tally:** members are bound to a source (camera or input). States: program (red), preview (green),
  none. Sources: **CVP via tally.corevideo.io** (cloud side, no LAN needed; signed-in Pro attached to the
  same show = tally with nothing typed, matching the platform ruling); **ATEM, vMix, OBS** over the LAN
  through the local box, or through any signed-in Mac/Windows client that turns on "tally bridge"
  (call), which relays to the show's mixer. iPhone: full-screen colour edge, optional torch flash on program.
- **Panel layout:** all assigned channels at once, each a strip with talk and listen keys, level, and
  activity light; private calls, IFB keys and feeds in their own rows. Visual design is done with the
  owner per client, using mockups, before each client is built.
- **Admin page** (web, org admins): channels, roles, members, feeds, hardware ports, cloud link,
  tally bindings, guest links. Org, people and seats stay in manage.corevideo.io.
  **Amended 2026-12-24 (owner 2026-12-23, "wire it all into Manage"):** there is no Connect-hosted
  admin page. These settings live on the show in manage.corevideo.io (org admins), which calls the
  Connect Worker over the `ConnectAdmin` service binding; Connect re-checks the caller's org and role.
  The show's crew is the platform's: active members of the show's organisation with the `connect`
  product whose show allow-list permits the show (platform spec call 2: the allow-list lives on the
  membership). Phase 1 binds tally by **panelist number (PIN)**, the only source identity the CVP
  tally service publishes (a local CVP input gets one through a panelist link); tally's show name is
  the platform show's slug (platform spec 9.5). Role templates gain **Director** (seven in all), the
  default controller and all-talk role named above; it is picked by hand, no platform crew role maps
  to it. Tally colours stay red = program, green = preview (broadcast standard), deliberately unlike
  the panelist tally page's red / yellow / green-off-air scheme.

## 8. Clients

- **Shared native core, `connect-core` (call: Rust).** Network (str0m, WebSocket), Opus, jitter buffer,
  local sidetone and mix of key tones, state machine, reconnect. **TURN in the core (owner 2026-12-25):**
  every server in the join answer's `ice` (UDP relay, TCP, and TLS on 5349) is tried with the direct
  path; media that connects by none of them within 10 s stops as "Media blocked" (no retry loop). Bound to Swift with UniFFI and to C#
  through a C ABI. Platform code owns audio devices, AEC, UI, hotkeys and OS integration.
- **Web (call: TypeScript + React + Vite, served by the Connect Worker).** Join from a link; guests need
  no account. Browser WebRTC.
- **iPhone (SwiftUI, iOS 17.4+, owner 2026-12-25; 17.4 for the associated-domain sign-in callback).** Background audio mode keeps a live session running with the
  screen off; AirPods and wired headsets; page notifications (APNs) when the app is not running; tally
  edge and torch.
- **iPad (owner 2026-12-26): the same app with its own layout.** One universal app (bundle
  `io.corevideo.connect`), two layouts: iPhone (full-width channel strips, keys and calls docked at the
  foot) and a dedicated iPad layout in landscape (channel tile grid with a sidebar for IFB, crew calls,
  Reply and All talk) and portrait (two-column tiles, an IFB + call strip, Reply and All talk). Same
  core, same panel model, same sign-in; only the views differ. Approved mockup:
  https://claude.ai/artifact/M3KfWcKX3aXcpMyH6X564d.
- **Distribution (call):** iPhone through the App Store; Mac app and Mac box as a notarized direct
  download (the App Store sandbox blocks global hotkeys and the background box); Windows app and box as
  a signed installer, like CVP.
- **Mac (SwiftUI, macOS 14+, Apple Silicon only (owner 2026-12-25); mostly shared with iPhone).** Menu-bar presence, global PTT hotkeys,
  separate input/output device choice, float-on-top mini panel, tally bridge.
- **Windows (WinUI 3, Windows 10 22H2+, call; matches CVP).** Global PTT hotkeys that work while CVP or
  OBS has focus, WASAPI device choice, tray presence, mini panel, tally bridge. **Owner 2027-01-01:** also an
  ASIO device path (pro interfaces, Dante Virtual Soundcard) and feed publishing (a program feed from an
  input device or a loopback of an output device).

## 9. Local box and the cloud link

- The box is the same server packaged as an app on Windows or Mac, with a tray/menu-bar UI for status,
  audio ports and the cloud link. Clients on the LAN find it by mDNS and by the show's join link (the
  Worker hands out both the box and cloud addresses; clients prefer the box when reachable).
- The box signs in to the platform as a machine (product `connect-box`, no seat taken, venue lease 14
  days) so it works offline for two weeks, and caches the show config, crew list and platform public keys.

**Offline joins (owner: the box admits).** With no internet the box still lets new people in:

- **Crew:** the box caches the show's crew allow-list and each member's device public key from their
  last online sign-in. A known device proves possession of its key to the box; the box issues a
  short-lived join token signed with its own machine key. Mixers accept box-signed tokens only for shows
  assigned to that box.
- **Guests:** the box admin can create local guest links (QR code on the box UI) valid only on that box
  and only for that show, with expiry and max uses.
- **Revocation offline:** removing someone in the box UI disconnects them and blocks rejoin at once.
  Online revocations are pulled when the box reconnects. A person removed in manage.corevideo.io while
  the box is offline can still join that box until it reconnects or its 14-day lease ends (accepted
  risk, call; the box UI shows when it last synced).
- Security-critical: built subagent-driven with an adversarial reviewer, as for platform tokens.

**The link (owner: everything crosses).** A linked show behaves as one system:

- **While linked, the box runs the show** (authoritative config, roster, and mixing for venue members)
  and the cloud node hosts remote members. The nodes exchange per-channel audio for every party line in
  use on both sides (each side sends only its own talkers, so loops are impossible), private-call audio
  and signalling, IFB audio and duck commands, program feeds requested by the other side, tally state,
  and roster presence. One WebRTC connection carries the audio tracks; a control WebSocket carries the
  rest. Cross-site audio adds one hop of latency.
- **Internet drops:** venue members carry on untouched; remote members carry on among themselves on the
  cloud node with the last config. Each side shows the other's members as offline and a "link down"
  banner. On reconnect, audio resumes within one second.
- **Config edits while split (call):** the box wins. Edits made in the cloud while the link is down are
  held as pending and shown to the admin, who applies or drops them on reconnect. No silent merge.
- **Box dies (owner: fail over):** LAN clients that have internet reconnect to the cloud node for the
  same show within a few seconds, channels intact. When the box returns, clients move back at the next
  idle moment (no key held), never mid-talk.
- **Hardware ports and LAN-only tally** live on the box and go silent if the box dies; the clients and
  admin page say so.

## 10. Accounts, seats and licensing

- Sign-in is the CoreVideo platform's (Google, Microsoft). Connect is a new platform product, `connect`,
  with a seat pool like Pro and Edge.
- **A seat = one person connected to a live show (owner: per concurrent user).** The same person on
  phone and Mac at once is one seat (call). A join that fails holds nothing. Guests on a link use one of
  the show owner's seats. Hardware ports and the box-cloud link use none (call).
- **Counting (call):** the mixer counts and reports seats to the platform. This is a new kind of seat
  pool beside the platform's machine leases (a concurrent count reported by a service), built in the
  platform repo during Connect phase 6 with a short platform-spec addendum. A box counts offline joins
  locally and reports them on reconnect; offline it admits up to the seat count in its last-synced lease.
- **Event pass (owner):** 7 days from purchase, through Stripe. **Standalone or top-up (owner):** an
  organisation with no subscription can buy one for a one-off event, and a subscriber can add pass seats
  for a big show. When a pass expires mid-show nobody is disconnected; they cannot rejoin. A box lease
  carries the pass end date, so offline joins stop at the same moment.
- **Never on air (call, follows the platform):** seats are checked only when someone joins. A lapsed
  subscription or lowered seat count never disconnects a connected member.

## 11. Security

- WebRTC DTLS-SRTP on every media path; WSS on control; no unencrypted mode exists.
- Join tokens are short-lived, signed, show-scoped; the mixer verifies them locally with the platform
  JWKS. Guest links have expiry and max uses, and the admin can revoke them.
- Channel access is enforced in the mixer from show config, never from client claims.
- Tenant isolation: every record carries `org_id`; a node never mixes across shows.
- **AWS access (call):** the Worker's AWS key can only list instances, start, stop and terminate
  instances tagged as Connect nodes, and launch instances from the one Connect launch template (which
  fixes the instance type). It cannot touch anything else in the account. The node-count cap is
  enforced by the allocator. The Cloudflare DNS token edits only `connect.corevideo.io` records.
- **Node credentials (call):** each node has its own secret, obtained on first boot by exchanging a
  single-use, 10-minute bootstrap code from its launch data; only a hash is stored. A node can read
  config only for shows placed on it, and one node's secret can be revoked alone.
- Phase-end security review by fresh reviewers, as in the platform spec section 12.1.

## 12. Proof and release gate

- **Channel isolation tests (zero tolerance):** for every channel and private call, a chirp probe keyed
  in one member is detected only at members assigned to listen. Runs in CI against an in-process mixer
  and live against a cloud node and a box before each release.
- **Latency:** chirp-probe mouth-to-ear measurement (ZComms `tools/tap-detect`, ported) for each client
  type on LAN and same-region internet; p95 must meet section 2 goal 4. Numbers published only from
  these runs.
- **Soak:** 100 members, 32 channels, 8 feeds, 4 hours, no dropouts or drift; claims bounded by the run.
- **Capacity:** node capacity is measured on the real instance type by stepping load until tick
  overruns pass 0.1%; the capacity manager uses only that measured number. Live proof that a second
  node launches when the first is full and that idle nodes stop, with no session ever cut.
- **Network faults:** loss/jitter injection (5% loss, 40 ms jitter) stays intelligible; internet drop on
  the box leaves local channels unaffected.

## 13. Phases

Each phase lands on `main` in a few PRs, each merged before the next (merge as we go). Execution per
task follows the platform spec section 12.1 table.

| Phase | Delivers | Done when |
|---|---|---|
| 0 | Latency spike (full budget measured, browser and native), repo, protocol, `connect-server` mixer (party lines, private calls), web client, Connect Worker, platform sign-in and guest links, CI isolation and latency harness, capacity manager (placement, automatic start/stop and launch of AWS nodes), measured node capacity | Two browsers talk on two channels with isolation proven and latency measured on a cloud node; a full node causes a second to launch and idle nodes stop, with no session cut |
| 1 | Feeds, IFB, tally (CVP via tally service), admin page, roles, call signal, reply key, remote mic kill, all-talk, Servers page in manage.corevideo.io | A CVP show's producer IFBs talent while tally shows on air; the owner runs the fleet from the Servers page |
| 2 | `connect-core` + iPhone | iPhone member with headset meets latency target, keeps working with the screen off |
| 3 | Mac (runs after phase 4: owner 2027-01-01, Windows first) | Global PTT hotkey, device choice, tally bridge (ATEM/vMix/OBS) |
| 4 | Windows (runs before phase 3, owner 2027-01-01) | Same as Mac, PTT works while CVP has focus; ASIO devices and feed publishing from the desktop (owner 2027-01-01) |
| 4a | Customer AWS accounts (section 5, "Customer AWS accounts"): CloudFormation quick-create stack, cross-account role with external ID, node image sharing, per-account capacity manager, Manage connect/disconnect | An org connects its own AWS account from Manage, a show starts a node in that account and nowhere else, and deleting the stack stops new starts without cutting a live show |
| 5 | Local box (Windows, Mac), hardware ports, offline joins, cloud link (everything crosses), failover | Venue show with a 4-wire port and Dante, linked to a remote producer who IFBs venue talent; survives an internet pull (new crew still join) and a box kill (clients fail over) |
| 6 | Seats, event pass, Stripe, security review, website, first customer release | Section 12 gates pass on all clients |
| Later | Shows spanning two cloud nodes (cloud-to-cloud link) | When a show nears node capacity |

Owner steps: Apple developer account and App Store listing, Microsoft Store/signing, AWS account and
region, applying the scoped AWS policy and launch template, the billing-alarm amount, a Cloudflare DNS
token for `connect.corevideo.io`, `connect.corevideo.io` DNS, each production deploy, and the visual
design of each client.

## 14. Left to the builder

Message schema details; jitter-buffer algorithm; Opus encoder settings beyond those above; how mixer
threads are laid out; node image build; allocator internals beyond section 5; TURN deployment details; crate choices other than those named;
test-tool porting; exact Worker/D1 schema; error copy (reviewed with the owner at design time).
