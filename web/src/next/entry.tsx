import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geist";
import "@fontsource/ubuntu-mono/latin-400.css";
import "./styles/tokens.css";
import "./ui/ui.css";
import { AuthGate } from "./ui/AuthGate";
import { Shell } from "./Shell";

export function mountNext(root: HTMLElement) {
  createRoot(root).render(
    <StrictMode>
      <AuthGate>
        <Shell />
      </AuthGate>
    </StrictMode>,
  );
}
