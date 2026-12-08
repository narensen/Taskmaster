import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import "@fontsource-variable/geist";
import "@fontsource-variable/manrope";
import "@fontsource/ubuntu-mono/latin-400.css";
import "@fontsource/ubuntu-mono/latin-700.css";
import { App } from "./App";
import { Router } from "./router";
import { queryClient } from "./query";
import "./styles.css";

/** Block accidental browser/trackpad pinch-zoom, Ctrl/Cmd+wheel zoom, and native zoom hotkeys without stopping app shortcuts. */
function installZoomLock() {
  const w = window as unknown as { __tmZoomLocked?: boolean };
  if (w.__tmZoomLocked) return;
  w.__tmZoomLocked = true;
  document.addEventListener(
    "wheel",
    (e) => {
      if (e.ctrlKey || e.metaKey) e.preventDefault();
    },
    { passive: false, capture: true },
  );
  document.addEventListener(
    "keydown",
    (e) => {
      if (
        (e.ctrlKey || e.metaKey) &&
        (e.key === "+" ||
          e.key === "-" ||
          e.key === "=" ||
          e.key === "_" ||
          e.key === "0" ||
          e.code === "NumpadAdd" ||
          e.code === "NumpadSubtract" ||
          e.code === "Numpad0" ||
          e.code === "Equal" ||
          e.code === "Minus")
      ) {
        e.preventDefault();
      }
    },
    { capture: true },
  );
  for (const ev of ["gesturestart", "gesturechange", "gestureend"] as const) {
    document.addEventListener(ev, (e) => e.preventDefault(), { passive: false, capture: true });
  }
  for (const ev of ["touchstart", "touchmove"] as const) {
    document.addEventListener(
      ev,
      (e) => {
        if (e.touches && e.touches.length > 1 && e.cancelable) e.preventDefault();
      },
      { passive: false, capture: true },
    );
  }
}

installZoomLock();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <Router>
        <App />
      </Router>
    </QueryClientProvider>
  </StrictMode>,
);
