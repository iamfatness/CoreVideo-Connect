// GET /.well-known/apple-app-site-association (phase 2 plan Task 5, decision 12). Universal links for
// guest links (`/j` with a fragment, the code never in a query) and the `webcredentials` association
// the iPhone app's ASWebAuthenticationSession https callback (/app/signed-in) needs. /app/signed-in
// is deliberately not an applink: it never opens the app outside its own sign-in session.
// APPLE_APP_ID (wrangler.jsonc) is `<Team ID>.<bundle id>`; empty or malformed: 404. Served as
// application/json with no redirect (Apple's CDN refuses redirects).

const APP_ID_RE = /^[A-Z0-9]{10}\.[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/;

export function aasaResponse(env: Env, method: string): Response | null {
  const id = env.APPLE_APP_ID;
  if (typeof id !== "string" || !APP_ID_RE.test(id)) return null;
  const body = JSON.stringify({
    applinks: { details: [{ appIDs: [id], components: [{ "/": "/j", "#": "?*" }] }] },
    webcredentials: { apps: [id] },
  });
  return new Response(method === "HEAD" ? null : body, { status: 200, headers: { "content-type": "application/json", "cache-control": "max-age=3600" } });
}
