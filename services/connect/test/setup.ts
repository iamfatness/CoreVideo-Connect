// Runs before every test file: brings the local D1 up to the latest migration (idempotent).
import { applyD1Migrations, env } from "cloudflare:test";

declare global {
  namespace Cloudflare {
    interface Env {
      /** Migrations read in Node by vitest.config.ts. Test-only binding. */
      TEST_MIGRATIONS: import("cloudflare:test").D1Migration[];
      /** tests/fixtures/join-tokens.json, as text. Test-only binding. */
      TEST_JOIN_VECTORS: string;
      /** infra/aws/iam-policy.json, as text. Test-only binding. */
      TEST_IAM_POLICY: string;
      /** src/adminApi.ts source text. Test-only binding. */
      TEST_ADMIN_API_SRC: string;
      /** wrangler.jsonc text. Test-only binding. */
      TEST_WRANGLER_JSONC: string;
      /** tests/dev-harness/wrangler.jsonc text. Test-only binding. */
      TEST_HARNESS_WRANGLER_JSONC: string;
      /** Every file under src/ as {path: text} JSON. Test-only binding. */
      TEST_CONNECT_SRC: string;
      /** tests/fixtures/tally-watch-all.json, as text. Test-only binding. */
      TEST_TALLY_FIXTURE: string;
      /** A second, empty D1 (test/migrations.test.ts only). Test-only binding. */
      MIGRATE_DB: D1Database;
      /** The dev harness Worker (auxiliary in vitest.config.ts; its fake tally). Test-only binding. */
      TEST_HARNESS: Fetcher;
    }
  }
}

await applyD1Migrations(env.DB, env.TEST_MIGRATIONS);
