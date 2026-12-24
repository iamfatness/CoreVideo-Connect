// Test-only stand-in for the CVP tally Worker (cvp-platform-core services/tally), auxiliary worker
// `corevideo-tally` in vitest.config.ts so Connect's TALLY binding resolves in tests. Its
// TallyInternal entrypoint serves the committed fixture messages (tests/fixtures/tally-watch-all.json,
// passed in as the FIXTURE binding): GET /<show>/snapshot answers the first one, GET
// /<show>/watch-all upgrades to a WebSocket and sends them all in order.
import { WorkerEntrypoint } from "cloudflare:workers";

export class TallyInternal extends WorkerEntrypoint {
  fetch(req) {
    const messages = JSON.parse(this.env.FIXTURE);
    const m = /^\/([a-z0-9-]{3,48})\/(snapshot|watch-all)$/.exec(new URL(req.url).pathname);
    if (!m) return new Response("not found", { status: 404 });
    if (m[2] === "snapshot") return Response.json(messages[0]);
    if (req.headers.get("upgrade") !== "websocket") return new Response("upgrade required", { status: 426 });
    const [client, server] = Object.values(new WebSocketPair());
    server.accept();
    for (const msg of messages) server.send(JSON.stringify(msg));
    return new Response(null, { status: 101, webSocket: client });
  }
}

export default {
  fetch() {
    return new Response("not found", { status: 404 });
  },
};
