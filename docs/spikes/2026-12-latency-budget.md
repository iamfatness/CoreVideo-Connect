# Connect latency budget spike (Task 1), 2026-12-23

The spike measured where the time goes in Connect's server-mixed audio path before the mixer design
is locked (spec goal 4). The code is on branch `spike/latency` under `spikes/latency/` and is never
merged. Raw per-session results are in `spikes/latency/results/*/analysis.txt`, and the pooled tables
are in `spikes/latency/results/aggregate.txt`.

## Headline

- **Network + server path, native wired client (loopback): p50 29.1 ms, p95 33.9 ms** (149 bursts)
  with the spec defaults: Opus VOIP with FEC, 10 ms frames, 10 ms tick, and no extra server buffering.
  That figure includes 10 ms of codec framing and 13 ms of Opus lookahead (6.5 ms for each of two
  encodes).
- **The 50 ms wired-native mouth-to-ear goal is not reachable on this box with the current design.**
  The path alone takes about 34 ms at p95. WASAPI shared mode adds about 32 ms on the render side and
  up to about 5 ms on the capture side, and the client jitter buffer adds at least 20 ms. The composed
  p95 is about 100 ms. Even the best measured configuration (Opus low-delay, a 10 ms client buffer and
  a lean render buffer) composes to about 70 ms at p95. See "Is 50 ms wired-native reachable?".
- **Chrome honours `a=ptime:10` in the answer.** With it, Chrome sent 10 ms packets in 4 of 4
  sessions. Without it, Chrome sent 20 ms packets even though `minptime=10` was in the fmtp.
- **Proposed CI gate (Task 7): `server_path_p95_ms = 44`**, which is the measured p95 of 33.9 ms plus
  10, rounded up.

## What was and was not measured

Everything ran on one Windows 11 PC (Intel AX211 Wi-Fi; the I226-V Ethernet adapter is not present).

| Path | Measured? |
|---|---|
| Native to native over loopback (127.0.0.1) | Yes: 10 sessions, talker phase swept across the tick, 149 bursts |
| Native and Chrome over the machine's LAN IP (10.0.0.72) | Yes, but Windows keeps traffic to its own IP inside the host, so this is a second in-host path, **not a wire** |
| Chrome over loopback | **No.** Chrome does not gather 127.0.0.1 candidates, so ICE never connected. All browser sessions used the LAN IP |
| Real wired LAN between two machines | **No.** There is no second machine and no wired NIC |
| Wi-Fi client, phone hotspot | **No.** Deferred to Task 11 (live proof) |
| Native device I/O | Device-reported only: cpal/WASAPI stream timestamps and engine periods. No acoustic loop, and no sound was played on the owner's devices |
| Chrome device I/O | getStats `totalPlayoutDelay` only. The fake mic means Chrome's capture path was not measured |
| Chrome talker, capture to server | **No.** The fake-mic start time is unknown. Only server-in to listener was measured |

## Method

- **Probe.** The ZComms chirp with the Task 3 parameters verbatim: 40 ms burst, 8 ms ramps,
  500 to 3500 Hz, -12 dBFS, -45 dBFS bed, 2000 ms period, alternating up and down sweeps. The
  detector is a normalised |xcorr| (FFT overlap-save), min_peak 0.15, PSR at least 3, 2 ms guard,
  parabolic sub-sample peak. The port was checked against an exact-onset test.
- **Server.** One str0m 0.26 peer per WebSocket, each on its own UDP socket and thread. The mixer
  thread runs a 10 ms tick on absolute deadlines (`timeBeginPeriod(1)`, `THREAD_PRIORITY_TIME_CRITICAL`,
  `sleep` plus a 300 µs spin). Each tick it decodes all pending packets, takes 10 ms per input from a
  FIFO jitter buffer, mixes everyone except the listener (no channels), and encodes stereo Opus at
  64 kbit/s with 10 ms frames. The network thread is woken with a 1-byte datagram, so a send never
  waits on a socket timeout.
- **Native client.** A software mic generates the probe and encodes on absolute 10 ms deadlines,
  aligned to the server tick plus a chosen phase. It decodes each packet the moment it arrives, with
  no client buffer.
- **Chrome.** A throwaway profile with the fake mic set to the probe WAV (`--use-file-for-fake-audio-capture`)
  and tab audio muted. The page records getStats every 250 ms and
  `getSynchronizationSources()` every 1 to 4 ms.
- **Clocks.** Every process uses the system clock. Chrome was aligned by an NTP-style WebSocket
  ping: the offset was under 0.07 ms and the RTT 0.2 ms.
- **Legs per burst.**
  - **E:** the talker's capture time of the onset sample.
  - **U:** the onset in the server's decoded uplink, stamped at packet arrival.
  - **M:** the onset in the listener's mix as it leaves the encoder.
  - **D:** the onset at the listener. For native this is arrival plus its index in the packet. For
    Chrome it is the NetEq decode time from the synchronization source.
  - The legs are L1 = U−E, L2 = M−U (server) and L3 = D−M. Percentiles are nearest-rank.
- **Tick phase.** The talker's phase against the server tick is random for a real client but fixed
  for a whole session on one box. The native runs therefore swept the phase in 1 ms steps; the pooled
  numbers stand for a random-phase client.

## Results per client type

### Native wired (loopback; LAN IP gives the same result)

| | p50 | p95 | max | n |
|---|---|---|---|---|
| **Network + server path E→D, loopback** | **29.12** | **33.93** | 41.80 | 149 |
| Network + server path E→D, LAN IP | 28.92 | 34.28 | 42.05 | 79 |
| L1 talker → server (10 ms framing + 6.5 ms lookahead + network) | 16.73 | 16.98 | 26.72 | 149 |
| L2 server (jitter buffer + tick wait + decode/mix/encode) | 5.54 | 10.46 | 18.48 | 149 |
| L3 server → listener (6.5 ms lookahead + network) | 6.64 | 6.95 | 7.12 | 149 |
| Opus RESTRICTED_LOWDELAY on both encodes, E→D | 20.89 | 25.01 | 28.75 | 75 |
| Server jitter buffer pinned to 10 ms, E→D | 38.88 | 42.10 | 42.14 | 45 |

L2 tracks the phase almost exactly, at about 10 ms minus the phase. When a packet occasionally lands
just after a tick (arrival-jitter spikes up to 10 ms, a few per 30 s session), the FIFO slips one frame
and stays there until the drain catches up. That slip is what puts p95 at 10.5 ms rather than 9.5 ms.
Network legs on loopback are about 0.1 to 0.3 ms.

Device I/O (device-reported, WASAPI shared mode through cpal 0.18; silent streams):

| | p50 | p95 | Notes |
|---|---|---|---|
| Capture, callback − first-sample capture (HD60 S+ capture card) | 9.2 | 14.9 | One 480-frame period per callback. Overlaps the 10 ms codec framing already counted in L1 |
| Render, playback − callback (monitor HDMI and GoXLR Game) | 32.0 | 32.0 | cpal keeps the whole 1056-frame (22 ms) buffer full, plus about 10 ms stream latency |
| Engine period, all 14 active endpoints | 10 ms default = 10 ms minimum | | IAudioClient3 offers nothing below 10 ms on this box. Exclusive-mode minimum is 3 ms |

### Native Wi-Fi

Not measured (Task 11).

### Browser wired (Chrome 10 ms ptime, LAN IP in-host)

| Native talker → Chrome listener | p50 | p95 | n |
|---|---|---|---|
| E → Chrome NetEq decode (sync source), measured | 46.03 | 50.47 | 158 |
| of which L3 server → NetEq decode | 22.13 | 23.79 | 158 |
| Chrome `jitterBufferDelay/jitterBufferEmittedCount` (per 1 s) | 30.0 | 30.0 | 312 |
| Chrome `jitterBufferTargetDelay` (per 1 s) | 20.0 | 20.0 | |
| E → NetEq emission, composed (native E→D + 30 ms jitter buffer) | ≈ 59 | ≈ 64 | |
| Device I/O: Chrome `totalPlayoutDelay/totalSamplesCount` (GoXLR Game) | 41.96 | 41.97 | 312 |

| Chrome talker (fake mic) | p50 | p95 | n |
|---|---|---|---|
| Server-in → native listener (U→D) | 16.61 | 17.90 | 164 |
| Server-in → Chrome listener NetEq decode | 34.63 | 40.08 | 84 |
| L2 server with a Chrome talker | 10.05 | 11.31 | 164 |
| Chrome capture → server | not measured | | |

Uplink arrival jitter from Chrome is p95 1.6 to 2.1 ms, max 8 to 11.5 ms. From the native client it is
p95 about 0.4 ms. Chrome also sends empty RTP padding packets about every 5 s (17 to 19 per 40 s);
the mixer must ignore these. Decoding them as packet-loss concealment pushed 120 ms of fill into the
buffer in the first run.

The synchronization-source time marks the packet leaving NetEq's packet buffer (decode), not the
samples leaving the sync buffer. That explains why it reads about 14 ms of Chrome-side delay while
getStats reports 30 ms. The composed row uses the getStats figure, which is the conservative one.

### Browser Wi-Fi

Not measured (Task 11).

## Server-side numbers

| | Value |
|---|---|
| Tick wake lateness | p95 ≤ 0.28 ms per session, max 1.84 ms over all 27 sessions |
| Tick work (4 peers: decode, mix, 4 stereo encodes, logging) | p95 ≤ 0.84 ms, max 3.74 ms. **0 overruns** in all sessions |
| Opus decode per 10 ms mono packet | p50 9 to 25 µs, p95 20 to 50 µs |
| Opus encode per 10 ms stereo 64 kbit/s frame | p50 58 to 83 µs, p95 120 to 200 µs |
| Mixer → network-thread handoff (waker) | p50 0.02 to 0.06 ms, max 1.6 ms |
| Server jitter-buffer depth at tick (incl. the frame being consumed) | native p95 10 to 20 ms, Chrome p95 20 to 30 ms |
| Underruns at 0 extra buffering | native 1 to 15 per 30 to 40 s session, Chrome 0 to 9 per 40 s |
| Opus lookahead | VOIP 312 samples (6.5 ms) per encode, RESTRICTED_LOWDELAY 120 samples (2.5 ms) |

## Decisions this supports

1. **Server jitter target bounds.** Native wired senders need almost no buffering (p95 arrival jitter
   0.4 ms), but rare 10 ms scheduling spikes do occur. Chrome senders jitter p95 about 2 ms, max about
   11 ms.
   - Recommendation: an adaptive buffer whose low-latency floor is "consume at the first tick after
     arrival" (0 extra), growing by one frame on underrun and draining back after 0.5 s without one.
     Cap it at 30 ms.
   - A fixed 10 ms floor costs exactly 10 ms at p50 (38.9 versus 29.1 ms) and did not remove the
     occasional underrun.
   - The spec's "10 to 30 ms" is right as a range for browsers and Wi-Fi, but the wired low-latency
     floor should be 0 extra.
2. **10 ms frames in Chrome: yes, but only if the answer carries `a=ptime:10`.** `minptime=10` alone
   gives 20 ms. Chrome's receive side handles 10 ms stereo frames with no loss, and its NetEq holds
   about 30 ms (target 20 ms).
3. **CI gate for Task 7: `tests/latency-budget.toml`: `server_path_p95_ms = 44`.**
   - This is the measured 33.93 ms p95 plus 10, for Opus VOIP+FEC, 10 ms frames, a 0-extra server
     buffer, loopback, and random talker phase.
   - It uses the same definition as Task 7: emit = capture time of the onset sample, receive =
     decoded at arrival, with the client's playout buffer subtracted.
   - If Task 6 adopts a fixed 10 ms server floor instead, the gate becomes 53 (42.10 + 10).
4. **The mixer must drop empty (padding-only) RTP payloads** before decode.
5. **Codec mode is a latency lever.** VOIP plus FEC costs 13 ms in lookahead across the two encodes;
   RESTRICTED_LOWDELAY costs 5 ms (measured 8.2 ms lower at p50) but has no in-band FEC.

## Is 50 ms wired-native reachable?

**No, not with the current design on Windows WASAPI shared mode with a 10 ms engine period.** The
budget below is composed from measured parts; the alignment row is analytic.

| Component | Default design, p95 | Best measured levers, p95 |
|---|---|---|
| Network + server path (includes 10 ms framing, lookahead, tick wait) | 33.9 | 25.0 (low-delay Opus) |
| Capture beyond the 10 ms period (device-reported 14.9 − 10) | ≈ 5 | ≈ 5 |
| Client jitter buffer | 20 (Task 7, spec minimum) | 10 |
| Wait for the render callback (0 to 10 ms, analytic) | 9.5 | 9.5 |
| Render buffer + stream latency | 32 (cpal measured) | ≈ 20 (one period queued + about 10 ms stream latency, inferred) |
| **Mouth-to-ear, wired native** | **≈ 100** | **≈ 70** |

To get under 50 ms would need all of these together:

- device periods of 3 ms or less (WASAPI exclusive mode, an IAudioClient3-capable driver, or ASIO;
  macOS CoreAudio can probably run small buffers, which was not measured);
- low-delay Opus (losing FEC);
- a client buffer of about 5 ms on wired;
- render scheduling aligned to packet arrival.

That is a design change, not tuning. Per the brief's stop condition, these numbers go to the owner
before Task 4.

**Owner ruling, 2026-12-23:** the LAN release gate is 75 ms p95 for wired native clients on normal
audio settings, which needs the native clients to trim the defaults (render buffer of one device
period instead of cpal's full buffer, 20 ms client jitter buffer); about 88 ms composes from the parts
above with only the render trim, so the client buffer and render alignment matter. An opt-in
low-latency mode (all four levers above) aims at 50 ms and is published separately, not gated.

## Limitations

- About 15 bursts per phase, 30 to 40 s sessions, about 25 minutes of runs. No stability claim is made
  beyond that window.
- Loopback only: no real NIC, switch or Wi-Fi.
- CI-runner headroom is unmeasured: the 10 ms margin in the gate was derived on this box with a
  time-critical tick thread; shared GitHub runners may need more bursts or a recorded noise allowance.
- Device numbers are what WASAPI reports, not acoustic measurements.
- Chrome's synchronization-source time is in whole milliseconds on Chrome's own clock (about ±1 ms).
