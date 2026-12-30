import { StrictMode, useEffect } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geist/wght.css";
import "@fontsource-variable/gabarito/wght.css";
import "@fontsource/ubuntu-mono/latin-400.css";
import "./styles/tokens.css";
import "./ui/ui.css";
import "./motion/motion.css";
import { AuthGate } from "./ui/AuthGate";
import { CrashGuard } from "./ui/CrashGuard";
import { installTips } from "./ui/tip";
import { WindowButtons, useWindowDrag } from "./ui/WindowBar";
import { Shell } from "./Shell";
import { token } from "../api";
import { store } from "./store/clientStore";
import { worldRuns } from "./world/support";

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

/** Text laid out before its font is here sends WebKit looking for a stand-in, which takes it far longer than loading ours. */
function fontsFirst(): Promise<unknown> {
  if (typeof document === "undefined" || !document.fonts?.load) return Promise.resolve();
  const fonts = ['400 14px "Geist Variable"', '600 20px "Gabarito Variable"'].map((f) =>
    document.fonts.load(f).catch(() => undefined),
  );
  return Promise.race([Promise.all(fonts), new Promise((r) => setTimeout(r, 150))]);
}

function isRoomPath(pathname: string): boolean {
  return pathname === "/" || pathname === "" || pathname.startsWith("/bot/");
}

export function mountNext(root: HTMLElement): Promise<void> {
  // The first paint takes the page a third of a second. The bots and their chats are on their way meanwhile.
  if (token() !== null) store.start();
  // On room routes only, warm 3D assets in parallel with fonts/API when WebGL2 is available (0 KB on non-3D routes or no-GPU hosts).
  if (token() !== null && isRoomPath(window.location.pathname) && worldRuns()) {
    void import("./world/engine");
    void import("./world/roomLight").then((m) => m.fetchRoomLight());
  }
  return fontsFirst().then(() => {
    createRoot(root).render(
      <StrictMode>
        <Frame />
      </StrictMode>,
    );
  });
}
