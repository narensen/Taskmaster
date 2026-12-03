import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClientProvider } from "@tanstack/react-query";
import "@fontsource/inter/latin-400.css";
import "@fontsource/inter/latin-500.css";
import "@fontsource/inter/latin-600.css";
import { App } from "./App";
import { Router } from "./router";
import { queryClient } from "./query";
import "./styles.css";

// Disable accidental pinch-to-zoom, Ctrl/Cmd+wheel zoom, and Ctrl/Cmd +/-/0 zoom across all pages.
window.addEventListener(
  "wheel",
  (e) => {
    if (e.ctrlKey || e.metaKey) e.preventDefault();
  },
  { passive: false },
);
window.addEventListener(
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
        e.code === "Numpad0")
    ) {
      e.preventDefault();
    }
  },
  { capture: true },
);
for (const ev of ["gesturestart", "gesturechange", "gestureend"] as const) {
  window.addEventListener(ev, (e) => e.preventDefault(), { passive: false });
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <Router>
        <App />
      </Router>
    </QueryClientProvider>
  </StrictMode>,
);
