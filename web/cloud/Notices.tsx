import { useEffect, useState } from "react";
import type { NoticeState, Wish } from "../../mobile/src/noticeLogic";
import { host, rpc } from "./embedded";
import { touch } from "./feel";
import { Sheet } from "./Sheet";

/** What this phone may tell the person about while the app is closed. The phone keeps these, not the computer. */
export function Notices({ computer, bot, older, close }: { computer: string; /** Who rings when a call is tried. */ bot: { id: string; name: string }; older: () => void; close: () => void }) {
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
  async function change(next: Partial<Wish>) {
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
  async function tryIt() {
    setProblem("");
    touch("tick");
    try {
      await rpc("tryCall", { host: host?.active, bot: bot.id, name: bot.name });
    } catch (e) {
      setProblem(e instanceof Error ? e.message : "Couldn’t ring. Try again.");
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
          {now.fullScreen !== undefined && (
            <>
              <button type="button" className="ph-item" role="switch" aria-checked={on && now.calls} disabled={!on} onClick={() => void change({ calls: !now.calls })}>
                <span>Bots may call me<small>Your phone rings when one needs a decision, or when you ask to be called. You pick up and talk it through.</small></span><i className="ph-switch" aria-hidden />
              </button>
              {on && now.calls && (
                <>
                  <button type="button" className="ph-item" onClick={() => void tryIt()}>
                    <span>Try a call<small>{bot.name} rings now, and nothing is decided</small></span>
                  </button>
                  {!now.fullScreen && (
                    <button type="button" className="ph-item" onClick={() => void rpc("askFullScreen").catch(() => undefined)}>
                      <span>Show calls on the locked screen<small>Android asks you to allow this. Without it a call is a banner at the top.</small></span>
                    </button>
                  )}
                  <p className="ph-note">Whoever picks up this phone can answer. Payments, sign-ins and secrets are never settled in a call, and nobody calls in your quiet hours.</p>
                </>
              )}
            </>
          )}
          {on && !now.battery && (
            <button type="button" className="ph-item" onClick={() => void rpc("askBattery").catch(() => undefined)}>
              <span>Let them come on time<small>Android holds them back while the phone sleeps. Allow Taskmaster to run in the background.</small></span>
            </button>
          )}
          <p className="ph-note">{now.reach
            ? "All of it comes straight from " + computer + ", with no service in between. Android shows a small, silent line while the app listens."
            : "Pair this phone again with the code on your computer. The cloud connection alone can’t bring notifications."}</p>
        </>
      )}
      {problem && <p className="cloud-banner" role="alert">{problem}</p>}
    </Sheet>
  );
}
