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
    }
  }
}

await applyD1Migrations(env.DB, env.TEST_MIGRATIONS);
