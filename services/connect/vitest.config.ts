import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-plugin";
import { buildSync } from "esbuild";
import { readdirSync, readFileSync } from "node:fs";
import { defineConfig } from "vitest/config";
import { parseJsonc } from "./test/jsonc.ts";

// ALLOW_TEST_KEY = "1" lets the committed test key sign. The deployable config must say "0".
const wranglerText = readFileSync("./wrangler.jsonc", "utf8");
const allowSettings = [...wranglerText.matchAll(/"ALLOW_TEST_KEY"\s*:\s*("[^"]*"|[^,\s}]+)/g)].map((m) => m[1]);
if (allowSettings.length !== 1 || allowSettings[0] !== '"0"') {
  throw new Error(`wrangler.jsonc must set ALLOW_TEST_KEY to "0" exactly once (found ${JSON.stringify(allowSettings)})`);
}

const fixtures = "../../tests/fixtures";

// Synthetic test-only values; they override any .dev.vars. None of these is a real secret. The
// signing key is the committed fixture key (kid connect-test-1), allowed only by ALLOW_TEST_KEY.
const TEST_SECRETS = {
  CONNECT_SIGNING_JWK: readFileSync(`${fixtures}/connect-test-key.jwk.json`, "utf8"),
  NODE_SECRET: "test-node-secret-not-a-secret-0123456789",
  NODE_SECRET_KEY: "test-node-secret-key-not-a-secret-012345",
  // Never used to reach AWS or Cloudflare: capacity tests run on FakeCloud / FakeDns / fake fetch.
  AWS_ACCESS_KEY_ID: "AKIDTESTNOTAREALKEY00",
  AWS_SECRET_ACCESS_KEY: "test-aws-secret-not-a-secret-0123456789",
  CF_DNS_TOKEN: "test-dns-token-not-a-secret-0123456789",
};
// Wrangler checks `secrets.required` before the bindings below apply.
Object.assign(process.env, TEST_SECRETS);

const migrations = await readD1Migrations("./migrations");

// Every file under src/ (path relative to src -> text), so harness.test.ts can prove nothing the
// Worker ships imports the dev harness or its fixtures.
const connectSrc = Object.fromEntries(
  (readdirSync("./src", { recursive: true, withFileTypes: true }) as import("node:fs").Dirent[])
    .filter((d) => d.isFile())
    .map((d) => {
      const full = `${d.parentPath}/${d.name}`.split(String.fromCharCode(92)).join("/");
      return [full.slice(full.indexOf("src/") + 4), readFileSync(full, "utf8")];
    }),
);

// The dev harness Worker (tests/dev-harness), bundled to one ES module, runs as an auxiliary worker
// so the fake tally (its Durable Object) is the relay's upstream in tally.test.ts. Its CONNECT
// binding is left unbound here: those tests call the harness's tally paths only.
const harnessBundle = buildSync({
  entryPoints: ["../../tests/dev-harness/src/index.ts"],
  bundle: true,
  format: "esm",
  platform: "neutral",
  target: "es2022",
  external: ["cloudflare:workers"],
  write: false,
}).outputFiles[0]!.text;
const wranglerConfig = parseJsonc(wranglerText) as { compatibility_date: string };

export default defineConfig({
  plugins: [
    cloudflareTest({
      wrangler: { configPath: "./wrangler.jsonc" },
      miniflare: {
        bindings: {
          ...TEST_SECRETS,
          ALLOW_TEST_KEY: "1",
          STATIC_NODE_URL: "wss://node.test",
          PLATFORM_JWKS_URL: "https://manage.test/.well-known/jwks.json",
          TEST_MIGRATIONS: migrations,
          TEST_JOIN_VECTORS: readFileSync(`${fixtures}/join-tokens.json`, "utf8"),
          TEST_IAM_POLICY: readFileSync("../../infra/aws/iam-policy.json", "utf8"),
          TEST_ADMIN_API_SRC: readFileSync("./src/adminApi.ts", "utf8"),
          TEST_WRANGLER_JSONC: wranglerText,
          TEST_HARNESS_WRANGLER_JSONC: readFileSync("../../tests/dev-harness/wrangler.jsonc", "utf8"),
          TEST_TALLY_FIXTURE: readFileSync(`${fixtures}/tally-watch-all.json`, "utf8"),
          TEST_CONNECT_SRC: JSON.stringify(connectSrc),
        },
        serviceBindings: { TEST_HARNESS: "corevideo-connect-dev-harness" },
        // A second, empty D1 for test/migrations.test.ts only (migrations on a populated database).
        d1Databases: { MIGRATE_DB: "connect-migrate-test" },
        // The TALLY binding (corevideo-tally, entrypoint TallyInternal) resolves to a stub serving the
        // committed fixture messages. Under `wrangler dev` it stays unresolved (TALLY_DEV_URL is used).
        workers: [
          {
            name: "corevideo-tally",
            modules: true,
            scriptPath: "./test/stubs/tally.js",
            compatibilityDate: wranglerConfig.compatibility_date,
            bindings: { FIXTURE: readFileSync(`${fixtures}/tally-watch-all.json`, "utf8") },
          },
          // The PLATFORM_SSO binding (corevideo-platform, entrypoint PlatformSso) resolves to a stub
          // whose answers the test sets (test/auth.test.ts binding_path_through_stub_worker).
          {
            name: "corevideo-platform",
            modules: true,
            scriptPath: "./test/stubs/platform.js",
            compatibilityDate: wranglerConfig.compatibility_date,
          },
          {
            name: "corevideo-connect-dev-harness",
            modules: [{ type: "ESModule", path: "harness.mjs", contents: harnessBundle }],
            compatibilityDate: wranglerConfig.compatibility_date,
            durableObjects: { FAKE_TALLY: "FakeTallyShow", FAKE_PLATFORM: "FakePlatformState" },
          },
        ],
      },
    }),
  ],
  test: {
    include: ["test/**/*.test.ts"],
    setupFiles: ["./test/setup.ts"],
  },
});
