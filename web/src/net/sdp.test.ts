import { describe, expect, it } from "vitest";
import { mungeOffer } from "./sdp";

// A Chrome audio-only offer (trimmed), CRLF line endings as Chrome produces them.
const OFFER = [
  "v=0",
  "o=- 4611731400430051336 2 IN IP4 127.0.0.1",
  "s=-",
  "t=0 0",
  "a=group:BUNDLE 0",
  "a=msid-semantic: WMS",
  "m=audio 9 UDP/TLS/RTP/SAVPF 111 63 9 0 8 13 110 126",
  "c=IN IP4 0.0.0.0",
  "a=rtcp:9 IN IP4 0.0.0.0",
  "a=ice-ufrag:abcd",
  "a=ice-pwd:0123456789abcdefghijklmn",
  "a=fingerprint:sha-256 AA:BB",
  "a=setup:actpass",
  "a=mid:0",
  "a=sendrecv",
  "a=rtcp-mux",
  "a=rtpmap:111 opus/48000/2",
  "a=rtcp-fb:111 transport-cc",
  "a=fmtp:111 minptime=10;useinbandfec=1",
  "a=rtpmap:63 red/48000/2",
  "a=fmtp:63 111/111",
  "a=rtpmap:9 G722/8000",
  "a=rtpmap:0 PCMU/8000",
  "a=rtpmap:8 PCMA/8000",
  "a=rtpmap:13 CN/8000",
  "a=rtpmap:110 telephone-event/48000",
  "a=rtpmap:126 telephone-event/8000",
  "",
].join("\r\n");

function fmtp(sdp: string, pt: string): Map<string, string> {
  const line = sdp.split("\r\n").find((l) => l.startsWith(`a=fmtp:${pt} `));
  expect(line, `fmtp line for ${pt}`).toBeDefined();
  return new Map(
    line!
      .slice(`a=fmtp:${pt} `.length)
      .split(";")
      .map((kv) => kv.trim().split("=") as [string, string]),
  );
}

describe("mungeOffer", () => {
  it("munge_sets_ptime_10_and_fec_and_stereo_receive", () => {
    const p = fmtp(mungeOffer(OFFER), "111");
    expect(p.get("ptime")).toBe("10");
    expect(p.get("minptime")).toBe("10");
    expect(p.get("useinbandfec")).toBe("1");
    expect(p.get("stereo")).toBe("1");
    expect(p.get("sprop-stereo")).toBe("0");
    expect(p.get("maxaveragebitrate")).toBe("32000");
    // Each parameter once, DTX never switched on.
    expect([...p.keys()].sort()).toEqual(["maxaveragebitrate", "minptime", "ptime", "sprop-stereo", "stereo", "useinbandfec"]);
  });

  it("munge_overrides_existing_values", () => {
    const offer = OFFER.replace("a=fmtp:111 minptime=10;useinbandfec=1", "a=fmtp:111 minptime=20;useinbandfec=0;stereo=0;usedtx=0");
    const p = fmtp(mungeOffer(offer), "111");
    expect(p.get("minptime")).toBe("10");
    expect(p.get("useinbandfec")).toBe("1");
    expect(p.get("stereo")).toBe("1");
    expect(p.get("usedtx")).toBe("0");
  });

  it("munge_leaves_non_opus_lines_untouched", () => {
    // transport-cc is left out on purpose (sdp.ts); every other line is kept as it was.
    const before = OFFER.split("\r\n").filter((l) => !l.includes("transport-cc"));
    const after = mungeOffer(OFFER).split("\r\n");
    expect(after.length).toBe(before.length);
    before.forEach((line, i) => {
      if (line.startsWith("a=fmtp:111 ")) return;
      expect(after[i]).toBe(line);
    });
    expect(mungeOffer(OFFER).endsWith("\r\n")).toBe(true);
  });

  it("munge_adds_fmtp_when_opus_has_none", () => {
    const offer = OFFER.replace("a=fmtp:111 minptime=10;useinbandfec=1\r\n", "");
    const out = mungeOffer(offer).split("\r\n");
    const i = out.indexOf("a=rtpmap:111 opus/48000/2");
    expect(out[i + 1]).toMatch(/^a=fmtp:111 /);
    expect(fmtp(out.join("\r\n"), "111").get("stereo")).toBe("1");
  });

  it("munge_sets_feed_mline_64k_voice_32k", () => {
    // Two bundled audio m-lines (voice sendrecv, feed sendonly) share Opus payload type 111.
    const lines = OFFER.split("\r\n");
    const m = lines.findIndex((l) => l.startsWith("m=audio"));
    const section = lines.slice(m, -1).map((l) => l.replace("a=mid:0", "a=mid:1").replace("a=sendrecv", "a=sendonly"));
    const two = [...lines.slice(0, -1).map((l) => l.replace("a=group:BUNDLE 0", "a=group:BUNDLE 0 1")), ...section, ""].join("\r\n");
    const out = mungeOffer(two).split("\r\n");
    const fm = out.filter((l) => l.startsWith("a=fmtp:111 "));
    expect(fm).toHaveLength(2);
    const params = (l: string) => new Map(l.slice("a=fmtp:111 ".length).split(";").map((kv) => kv.split("=") as [string, string]));
    const voice = params(fm[0]!);
    const feed = params(fm[1]!);
    expect(voice.get("maxaveragebitrate")).toBe("32000");
    expect(feed.get("maxaveragebitrate")).toBe("64000");
    for (const p of [voice, feed]) {
      expect(p.get("ptime")).toBe("10");
      expect(p.get("minptime")).toBe("10");
      expect(p.get("useinbandfec")).toBe("1");
      expect(p.get("stereo")).toBe("1");
      expect(p.get("sprop-stereo")).toBe("0");
    }
    // The feed line's fmtp stays inside the feed section.
    expect(out.indexOf(fm[1]!)).toBeGreaterThan(out.indexOf("a=mid:1"));
    // An m-line without an fmtp gets one in its own section.
    const bare = two.split("a=fmtp:111 minptime=10;useinbandfec=1\r\n").join("");
    const o2 = mungeOffer(bare).split("\r\n");
    const f2 = o2.filter((l) => l.startsWith("a=fmtp:111 "));
    expect(f2.map((l) => params(l).get("maxaveragebitrate"))).toEqual(["32000", "64000"]);
    expect(o2.indexOf(f2[1]!)).toBeGreaterThan(o2.indexOf("a=mid:1"));
  });

  it("munge_leaves_out_transport_cc", () => {
    const offer = OFFER.replace("a=rtcp-mux\r\n", "a=rtcp-mux\r\na=extmap:3 http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01\r\n");
    expect(offer).toContain("transport-wide-cc");
    expect(offer).toContain("a=rtcp-fb:111 transport-cc");
    const out = mungeOffer(offer);
    expect(out).not.toMatch(/transport-cc|transport-wide-cc/);
    expect(out).toContain("a=rtcp-mux");
    expect(out).toContain("a=rtpmap:111 opus/48000/2");
  });

  it("munge_leaves_out_wildcard_rtcp_fb_transport_cc", () => {
    const out = mungeOffer(OFFER.replace("a=rtcp-fb:111 transport-cc", "a=rtcp-fb:* transport-cc"));
    expect(out).not.toContain("transport-cc");
    expect(out).toContain("a=rtpmap:111 opus/48000/2");
  });

  it("munge_leaves_out_transport_cc_extmap_with_direction", () => {
    const offer = OFFER.replace("a=rtcp-mux\r\n", "a=rtcp-mux\r\na=extmap:3/sendrecv http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01\r\na=extmap:5/recvonly urn:ietf:params:rtp-hdrext:sdes:mid\r\n");
    const out = mungeOffer(offer);
    expect(out).not.toContain("transport-wide-cc");
    // Other header extensions, with a direction or not, stay.
    expect(out).toContain("a=extmap:5/recvonly urn:ietf:params:rtp-hdrext:sdes:mid");
  });

  it("munge_without_opus_is_identity", () => {
    const offer = OFFER.replace("opus/48000/2", "foo/48000/2");
    expect(mungeOffer(offer)).toBe(offer);
  });
});
