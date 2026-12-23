import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig(({ mode }) => ({
  plugins: [react()],
  build: {
    // `vite build --mode e2e` (Playwright) goes to its own directory, so a test build never sits in
    // web/dist, which the Worker serves.
    outDir: mode === "e2e" ? "../target/e2e-web/dist" : "dist",
    emptyOutDir: true,
    sourcemap: mode === "e2e",
  },
  test: {
    include: ["src/**/*.test.ts"],
    environment: "node",
  },
}));
