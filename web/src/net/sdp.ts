// Offer munging (spec: Opus 48 kHz, uplink mono 10 ms frames with in-band FEC, downlink stereo).
// Only the Opus fmtp lines change; every other line is passed through byte for byte. The offer has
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
  return out.join(eol);
}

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
