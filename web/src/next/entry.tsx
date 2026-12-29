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
  const fonts = ['400 14px "Geist Variable"', '600 20px "Gabarito Variable"', '400 14px "Ubuntu Mono"'].map((f) => document.fonts.load(f).catch(() => undefined));
  return Promise.race([Promise.all(fonts), new Promise((r) => setTimeout(r, 150))]);
}

export function mountNext(root: HTMLElement) {
  // The first paint takes the page a third of a second. The bots and their chats are on their way meanwhile.
  if (token() !== null) store.start();
  void fontsFirst().then(() => createRoot(root).render(
    <StrictMode>
      <Frame />
    </StrictMode>,
  ));
  if (token() !== null && worldRuns()) {
    void import("./world/engine");
    void import("./world/roomLight").then((m) => m.fetchRoomLight());
  }
}
