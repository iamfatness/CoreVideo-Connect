// Offer munging (spec: Opus 48 kHz, uplink mono 10 ms frames with in-band FEC, downlink stereo).
// The Opus fmtp lines change and transport-wide congestion control is left out; every other line
// is passed through byte for byte.
//
// Why no transport-cc: with a second active audio stream (the feed publishing, or even an idle
// active encoding) a talker's voice reached listeners with some bursts weak or smeared: the browser
// specs heard 9-11 of 15 bursts. Leaving transport-cc out of the offer brings it to 15 of 15
// (2026-12-24, feeds.spec.ts "publisher that also talks"); Chrome's stats showed no loss either way.
// Most likely mechanism (inferred, not traced in the node): transport-cc turns on Chrome's send-side
// bandwidth estimation for audio, which probes with padding-only RTP on the audio SSRCs; those take
// RTP sequence numbers, the node drops padding before its jitter buffer, and the buffer counts each
// as a lost frame (FEC or concealment, then a standing frame dropped). The panel sends fixed-rate
// Opus (32 / 64 kbit/s) and needs no estimate. The offer has
// one audio m-line per transceiver, in order: voice (mic up ~32 kbit/s, mix down), then the feed
// uplink (program audio, ~64 kbit/s). Each m-section gets its own fmtp line: under BUNDLE both
// sections share the Opus payload type, so the parameters are set per section, never globally.

/** Parameters forced on every Opus fmtp line, in this order. DTX stays off (never set). */
const OPUS_PARAMS: ReadonlyArray<readonly [string, string]> = [
  ["ptime", "10"],
  ["minptime", "10"],
  ["useinbandfec", "1"],
  ["stereo", "1"],
  ["sprop-stereo", "0"],
];
/** `maxaveragebitrate` by audio m-line: voice, then feed (spec: feed Opus mono 64 kbit/s). */
const BITRATES = ["32000", "64000"];

/** Sets the Opus fmtp parameters above (adding the line after the Opus rtpmap when absent). */
export function mungeOffer(sdp: string): string {
  const eol = sdp.includes("\r\n") ? "\r\n" : "\n";
  const lines = sdp.split(eol);
  // Session part, then one chunk per m-section.
  const sections: string[][] = [[]];
  for (const l of lines) {
    if (l.startsWith("m=")) sections.push([]);
    sections[sections.length - 1]!.push(l);
  }
  let audio = 0;
  const out: string[] = [...sections[0]!];
  for (const sec of sections.slice(1)) {
    if (!sec[0]!.startsWith("m=audio")) {
      out.push(...sec);
      continue;
    }
    const rate = BITRATES[Math.min(audio, BITRATES.length - 1)]!;
    audio++;
    out.push(...mungeSection(sec, rate));
  }
  // No Opus anywhere: nothing of ours to send, the offer is passed through untouched.
  if (!lines.some((l) => OPUS_RTPMAP.test(l))) return sdp;
  return out.filter((l) => !TRANSPORT_CC.test(l)).join(eol);
}

const OPUS_RTPMAP = /^a=rtpmap:\d+ opus\/48000(\/\d+)?$/i;
/** The transport-wide congestion control feedback and header extension lines. */
/** Any payload type or the wildcard (`rtcp-fb:*`); an extmap with or without a direction
 *  (`extmap:3/sendrecv`). */
const TRANSPORT_CC = /^a=(rtcp-fb:(\d+|\*) transport-cc|extmap:\d+(\/\w+)? \S*transport-wide-cc\S*)$/;

function mungeSection(lines: string[], rate: string): string[] {
  const pts = new Set<string>();
  for (const l of lines) {
    const m = /^a=rtpmap:(\d+) opus\/48000(\/\d+)?$/i.exec(l);
    if (m) pts.add(m[1]!);
  }
  if (pts.size === 0) return lines;
  const seen = new Set<string>();
  const out: string[] = [];
  for (const l of lines) {
    const f = /^a=fmtp:(\d+) (.*)$/.exec(l);
    if (f && pts.has(f[1]!)) {
      seen.add(f[1]!);
      out.push(`a=fmtp:${f[1]} ${withParams(f[2]!, rate)}`);
      continue;
    }
    out.push(l);
  }
  // An Opus payload without an fmtp line gets one right after its rtpmap.
  for (const pt of pts) {
    if (seen.has(pt)) continue;
    const i = out.findIndex((l) => l.toLowerCase().startsWith(`a=rtpmap:${pt} opus/48000`));
    out.splice(i + 1, 0, `a=fmtp:${pt} ${withParams("", rate)}`);
  }
  return out;
}

function withParams(params: string, rate: string): string {
  const all = [...OPUS_PARAMS, ["maxaveragebitrate", rate] as const];
  const kept = params
    .split(";")
    .map((p) => p.trim())
    .filter((p) => p !== "" && !all.some(([k]) => p.toLowerCase().startsWith(`${k}=`)));
  return [...kept, ...all.map(([k, v]) => `${k}=${v}`)].join(";");
}
