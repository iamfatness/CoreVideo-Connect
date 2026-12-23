import "@fontsource/barlow/400.css";
import "@fontsource/barlow/500.css";
import "@fontsource/barlow/600.css";
import "@fontsource/barlow/700.css";
import "@fontsource/barlow-semi-condensed/600.css";
import "@fontsource/barlow-semi-condensed/700.css";
import "./ui/styles.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { installAudioUnlock } from "./ui/ring";

async function boot() {
  // Test builds only (`vite build --mode e2e`): the constant folds away in a production build, and
  // testhooks.ts is never bundled into web/dist.
  if (import.meta.env.MODE === "e2e") await import("./testhooks");
  // The call ring's audio unlocks on the page's first gesture (the Join click counts).
  installAudioUnlock();
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
void boot();
