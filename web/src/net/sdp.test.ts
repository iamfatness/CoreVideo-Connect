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
    const before = OFFER.split("\r\n");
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

  it("munge_without_opus_is_identity", () => {
    const offer = OFFER.replace("opus/48000/2", "foo/48000/2");
    expect(mungeOffer(offer)).toBe(offer);
  });
});
