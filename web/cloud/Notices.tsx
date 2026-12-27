import { useEffect, useState } from "react";
import type { NoticeState } from "../../mobile/src/noticeLogic";
import { rpc } from "./embedded";
import { touch } from "./feel";
import { Sheet } from "./Sheet";

/** What this phone may tell the person about while the app is closed. The phone keeps these, not the computer. */
export function Notices({ computer, older, close }: { computer: string; older: () => void; close: () => void }) {
  const [now, setNow] = useState<NoticeState | null>();
  const [problem, setProblem] = useState("");
  useEffect(() => {
    const read = () => void rpc<NoticeState | null>("noticeState").then(setNow, (e) => setProblem(e instanceof Error ? e.message : "Couldn’t read this."));
    read();
    // Back from Android's own settings, the answer there may be another one.
    window.addEventListener("pageshow", read);
    return () => window.removeEventListener("pageshow", read);
  }, []);
  useEffect(() => {
    // An iPhone goes the older way, with the system's own dialog.
    if (now === null) { close(); older(); }
  }, [now]);
  async function change(next: { on?: boolean; said?: boolean }) {
    if (!now) return;
    const before = now;
    setProblem("");
    setNow({ ...now, ...next });
    touch("tick");
    try {
      setNow(await rpc<NoticeState>("changeNotices", next));
    } catch (e) {
      setNow(before);
      setProblem(e instanceof Error ? e.message : "Couldn’t change this. Try again.");
    }
  }
  if (!now && !problem) return null;
  const on = Boolean(now?.on && now.allowed);
  return (
    <Sheet title="Notifications" close={close}>
      {now && (
        <>
          <button type="button" className="ph-item" role="switch" aria-checked={on} disabled={!now.reach} onClick={() => void change({ on: !on })}>
            <span>Tell me about my bots<small>When one needs you, is done, or couldn’t finish</small></span><i className="ph-switch" aria-hidden />
          </button>
          <button type="button" className="ph-item" role="switch" aria-checked={on && now.said} disabled={!on} onClick={() => void change({ said: !now.said })}>
            <span>Progress messages too<small>What a bot tells you on the way, without a sound</small></span><i className="ph-switch" aria-hidden />
          </button>
          {on && !now.battery && (
            <button type="button" className="ph-item" onClick={() => void rpc("askBattery").catch(() => undefined)}>
              <span>Let them come on time<small>Android holds them back while the phone sleeps. Allow Taskmaster to run in the background.</small></span>
            </button>
          )}
          <p className="ph-note">{now.reach
            ? "They come straight from " + computer + ", with no service in between. Android shows a small, silent line while the app listens."
            : "Pair this phone again with the code on your computer. The cloud connection alone can’t bring notifications."}</p>
        </>
      )}
      {problem && <p className="cloud-banner" role="alert">{problem}</p>}
    </Sheet>
  );
}
