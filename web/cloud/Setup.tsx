import { BatteryCharging, Bell, Check, Mic, PhoneCall, Rocket, Signal, Smartphone } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { NoticeState, SetupStep } from "../../mobile/src/noticeLogic";
import { host, rpc } from "./embedded";
import { Face, type Portrait } from "./Face";
import { touch } from "./feel";
import { Sheet } from "./Sheet";

const WHAT: Record<SetupStep, { icon: typeof Bell; name: string; why: string }> = {
  notify: { icon: Bell, name: "Notifications", why: "When a bot needs you or is done" },
  mic: { icon: Mic, name: "Microphone", why: "To talk, and to answer a call" },
  calls: { icon: PhoneCall, name: "Calls from your bots", why: "When you ask for one, or a bot needs a decision" },
  screen: { icon: Smartphone, name: "Calls on the locked screen", why: "Android opens a page. Switch Taskmaster on there." },
  battery: { icon: BatteryCharging, name: "Work in the background", why: "So a call arrives while the phone sleeps" },
  data: { icon: Signal, name: "Data in the background", why: "Data Saver is on and cuts the line to your computer" },
  maker: { icon: Rocket, name: "Start by itself", why: "Your phone keeps a list of its own. Allow Taskmaster there." },
};

/** Everything Android wants to be asked before a bot can reach this phone at any time, in one go. Only what is missing is shown. */
export function Setup({ state, bot, close }: { state: NoticeState; bot: Portrait; close: () => void }) {
  const [steps] = useState(state.setup ?? []);
  const [open, setOpen] = useState<SetupStep[]>(steps);
  const [now, setNow] = useState<SetupStep>();
  const [asked, setAsked] = useState(false);
  const [problem, setProblem] = useState("");
  const alive = useRef(true);
  useEffect(() => () => { alive.current = false; }, []);
  const settled = asked && !now;

  async function all() {
    setProblem("");
    touch("tick");
    let left = open;
    for (const step of steps) {
      if (!left.includes(step)) continue;
      setNow(step);
      try {
        // Android asks, or opens its page. The answer comes when the person is back here.
        left = (await rpc<NoticeState | null>("setUp", step))?.setup ?? left;
      } catch {
        // They stayed away for long. What they did there is read with the next step.
      }
      if (!alive.current) return;
      setOpen(left);
    }
    setNow(undefined);
    setAsked(true);
    touch(left.some((s) => steps.includes(s)) ? "tick" : "good");
    void rpc("setUp", "done").catch(() => undefined);
  }
  async function tryIt() {
    setProblem("");
    try {
      await rpc("tryCall", { host: host?.active, bot: bot.id, name: bot.name });
    } catch (e) {
      setProblem(e instanceof Error ? e.message : "Couldn’t ring. Try again.");
    }
  }
  const missing = steps.filter((s) => open.includes(s));
  const ready = settled && !missing.length;
  return (
    <Sheet title={ready ? "All set" : "Let your bots reach you"} close={close} className="ph-setup">
      <div className="ph-setup-top">
        <Face bot={bot} size={76} state={now ? "working" : "rest"} />
        <p>{ready ? bot.name + " can call you any time, also while the phone sleeps."
          : settled ? "Android still holds this back. You can go on without it, but a call may come late or not at all."
          : bot.name + " can then call you, and you can talk with the screen off. Android asks one thing after the other."}</p>
      </div>
      <ol className="ph-steps">
        {steps.map((step) => {
          const { icon: Icon, name, why } = WHAT[step];
          const state = now === step ? "now" : missing.includes(step) ? (asked ? "missing" : "open") : "done";
          return (
            <li key={step} data-state={state} aria-current={state === "now" ? "step" : undefined}>
              <i aria-hidden><Icon size={19} /><Check size={19} strokeWidth={3} /></i>
              <span>{name}<small>{state === "missing" ? "Not allowed yet" : why}</small></span>
              {state === "done" && <span className="ph-only-read">Allowed</span>}
            </li>
          );
        })}
      </ol>
      {problem && <p className="cloud-banner" role="alert">{problem}</p>}
      <div className="ph-setup-keys">
        <button type="button" className="cloud-primary" disabled={Boolean(now)} onClick={() => (ready ? close() : void all())}>{now ? "Waiting for Android…" : ready ? "Done" : settled ? "Ask again" : "Allow all of it"}</button>
        {ready ? <button type="button" className="ph-quiet" onClick={() => void tryIt()}>Try a call</button>
          : <button type="button" className="ph-quiet" disabled={Boolean(now)} onClick={close}>{settled ? "Go on without" : "Not now"}</button>}
      </div>
      <p className="ph-note">Whoever picks up this phone can answer a call. Payments, sign-ins and secrets are never settled in one. You can change all of this under Connections.</p>
    </Sheet>
  );
}

/** Looks once as the app opens, and again when the person comes back to it. */
export function useSetup() {
  const [state, setState] = useState<NoticeState>();
  const asking = useRef(false);
  useEffect(() => {
    if (!host) return;
    const look = () => {
      if (asking.current) return;
      void rpc<NoticeState | null>("noticeState").then((now) => {
        if (!now?.ask || !now.setup?.length || asking.current) return;
        asking.current = true;
        setState(now);
      }).catch(() => undefined);
    };
    look();
    window.addEventListener("pageshow", look);
    return () => window.removeEventListener("pageshow", look);
  }, []);
  const close = useCallback(() => {
    asking.current = false;
    setState(undefined);
    // "Not now" holds for a day.
    void rpc("setUp", "later").catch(() => undefined);
  }, []);
  return { state, close };
}
