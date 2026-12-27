import { StrictMode, useEffect } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geist/wght.css";
import "@fontsource-variable/gabarito/wght.css";
import "@fontsource/ubuntu-mono/latin-400.css";
import "./styles/tokens.css";
import "./ui/ui.css";
import { AuthGate } from "./ui/AuthGate";
import { CrashGuard } from "./ui/CrashGuard";
import { installTips } from "./ui/tip";
import { WindowButtons, useWindowDrag } from "./ui/WindowBar";
import { Shell } from "./Shell";

function Frame() {
  useWindowDrag();
  useEffect(installTips, []);
  return (
    <>
      <CrashGuard place="app">
        <AuthGate>
          <Shell />
        </AuthGate>
      </CrashGuard>
      <WindowButtons />
    </>
  );
}

export function mountNext(root: HTMLElement) {
  createRoot(root).render(
    <StrictMode>
      <Frame />
    </StrictMode>,
  );
}
