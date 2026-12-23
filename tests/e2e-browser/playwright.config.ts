import { defineConfig, devices } from "@playwright/test";

// One local stack (seed.ts) shared by every spec; specs run one at a time because each joins the
// same show and measures audio.
export default defineConfig({
  testDir: ".",
  testMatch: /.*\.spec\.ts$/,
  globalSetup: "./seed.ts",
  workers: 1,
  fullyParallel: false,
  retries: 0,
  timeout: 240_000,
  expect: { timeout: 20_000 },
  reporter: [["list"]],
  outputDir: "../../target/e2e-browser/results",
  use: {
    ...devices["Desktop Chrome"],
    viewport: { width: 1440, height: 900 },
    launchOptions: {
      args: [
        // The talk keys are pressed by the test, not a person: no gesture gate on WebAudio or <audio>.
        "--autoplay-policy=no-user-gesture-required",
        // The node's ICE candidate is 127.0.0.1.
        "--allow-loopback-in-peer-connection",
        "--use-fake-ui-for-media-stream",
      ],
    },
  },
  projects: [{ name: "chromium" }],
});
