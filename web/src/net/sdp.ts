// Offer munging (spec: Opus 48 kHz, uplink mono 10 ms frames ~32 kbit/s with in-band FEC, downlink
// stereo). Only the Opus fmtp line changes; every other line is passed through byte for byte.

/** Parameters forced on the Opus fmtp line, in this order. DTX stays off (never set). */
const OPUS_PARAMS: ReadonlyArray<readonly [string, string]> = [
  ["ptime", "10"],
  ["minptime", "10"],
  ["useinbandfec", "1"],
  ["stereo", "1"],
  ["sprop-stereo", "0"],
  ["maxaveragebitrate", "32000"],
];

/** Sets the Opus fmtp parameters above (adding the line after the Opus rtpmap when absent). */
export function mungeOffer(sdp: string): string {
  const eol = sdp.includes("\r\n") ? "\r\n" : "\n";
  const lines = sdp.split(eol);
  const pts = new Set<string>();
  for (const l of lines) {
    const m = /^a=rtpmap:(\d+) opus\/48000(\/\d+)?$/i.exec(l);
    if (m) pts.add(m[1]!);
  }
  if (pts.size === 0) return sdp;

  const seen = new Set<string>();
  const out: string[] = [];
  for (const l of lines) {
    const f = /^a=fmtp:(\d+) (.*)$/.exec(l);
    if (f && pts.has(f[1]!)) {
      seen.add(f[1]!);
      out.push(`a=fmtp:${f[1]} ${withParams(f[2]!)}`);
      continue;
    }
    out.push(l);
  }
  // An Opus payload without an fmtp line gets one right after its rtpmap.
  for (const pt of pts) {
    if (seen.has(pt)) continue;
    const i = out.findIndex((l) => l.toLowerCase().startsWith(`a=rtpmap:${pt} opus/48000`));
    out.splice(i + 1, 0, `a=fmtp:${pt} ${withParams("")}`);
  }
  return out.join(eol);
}

function withParams(params: string): string {
  const kept = params
    .split(";")
    .map((p) => p.trim())
    .filter((p) => p !== "" && !OPUS_PARAMS.some(([k]) => p.toLowerCase().startsWith(`${k}=`)));
  return [...kept, ...OPUS_PARAMS.map(([k, v]) => `${k}=${v}`)].join(";");
}
