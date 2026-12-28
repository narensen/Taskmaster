import { useEffect, useState } from "react";
import { ChevronDown, Trash2 } from "lucide-react";
import { host, native } from "./embedded";
import { profiles, select } from "./session";
import type { MachineProfile } from "../../mobile/src/types";
import { Face, type Portrait } from "./Face";
import { BellPic, ComputerPic, FolderPic, PairPic, ToolsPic, VoicePic, WordsPic } from "./Icons";
import { Notices } from "./Notices";
import { Sheet } from "./Sheet";
import { AppVersion } from "./AppVersion";

export function Connections({
  client,
  profile,
  name,
  front,
  project,
  state,
  status,
  online,
  route,
  way,
  alerts,
  persona,
  leave,
}: {
  client: import("../../mobile/src/transport/client").TaskmasterClient;
  profile: MachineProfile;
  name: string;
  /** The bot in front, who waves from the phone in the picture. */
  front: Portrait;
  project?: string;
  state: string;
  status: string;
  online: boolean;
  /** The road in use now. */
  route?: "direct" | "cloud";
  /** Whether that road goes through a relay just now. */
  way?: "straight" | "relay";
  alerts: () => void;
  persona: () => void;
  leave?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [notices, setNotices] = useState(false);
  const [projects, showProjects] = useState(false);
  const key = "tm.voice.warm." + profile.id;
  const [fast, setFast] = useState(() => {
    try { return localStorage.getItem(key) === "1"; } catch { return false; }
  });
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!fast) return;
    let alive = true, last = 0;
    // One preparation on open or foreground, never a periodic GPU reservation.
    const prepare = () => {
      if (document.hidden || Date.now() - last < 45000) return;
      last = Date.now();
      setFailed(false);
      void client.prepareVoice().catch(() => { if (alive) setFailed(true); });
    };
    prepare();
    document.addEventListener("visibilitychange", prepare);
    return () => { alive = false; document.removeEventListener("visibilitychange", prepare); };
  }, [fast, client]);
  const list =
    host?.hosts ??
    profiles().map((p) => ({
      id: p.id,
      name: p.name,
      cloud: true,
      direct: false,
    }));
  const away = (then: () => void) => () => { setOpen(false); then(); };
  const others = list.filter((p) => p.id !== profile.id);
  const forgets = Boolean(host?.forgets);
  const how = state === "error" ? "Not connected" : state === "off" ? "Asleep or offline" : route === "direct"
    ? way === "relay" ? "Connected through a relay that can’t read it" : "Connected directly" : route ? "Through the cloud" : status;
  return (
    <>
      <button type="button" className="cloud-switch" aria-expanded={open} aria-label={"Connections · " + name} onClick={() => setOpen(true)}>
        <i data-state={state} aria-hidden />
        <span>{name}</span>
        {state !== "live" && <small>{status}</small>}
        <ChevronDown size={15} aria-hidden />
      </button>
      {notices && <Notices computer={name} bot={front} older={alerts} close={() => setNotices(false)} />}
      {open && (
        <Sheet title="Connections" close={() => setOpen(false)} className="ph-links">
          <section className="ph-link" data-state={state} aria-label={name + ". " + how}>
            <Road bot={front} hue={hueOf(profile.id)} state={state} cloud={route === "cloud" || way === "relay"} />
            <h3>{name}</h3>
            <p><i data-state={state} aria-hidden />{how}{status !== "Live" && status !== how ? " · " + status : ""}</p>
          </section>
          {others.length > 0 && <h3 className="ph-links-head">Other computers</h3>}
          {others.map((p) => (
            <div className="ph-other" key={p.id}>
              <button type="button" className="ph-item" aria-label={"Switch to " + p.name} onClick={away(() => { if (host) native("switch", p.id); else select(p.id); })}>
                <ComputerPic hue={hueOf(p.id)} />
                <span>{p.name}<small>{p.cloud && p.direct ? "Direct and cloud" : p.cloud ? "Through the cloud" : "Direct"}</small></span>
                <b>Switch</b>
              </button>
              {forgets && <button type="button" className="ph-round" aria-label={"Remove " + p.name} onClick={() => native("forget", p.id)}><Trash2 size={18} aria-hidden /></button>}
            </div>
          ))}
          <div className="ph-tiles">
            <button type="button" onClick={away(() => (host ? native("pair") : location.assign("/?pair=1")))}><PairPic size={34} /><span>Pair another computer</span></button>
            <button type="button" disabled={!online && !host} onClick={away(host ? () => setNotices(true) : alerts)}><BellPic size={34} /><span>Notifications<small>When a bot needs you or is done</small></span></button>
            {host && <button type="button" onClick={away(() => native("assistant"))}><WordsPic size={34} /><span>Type to Assistant<small>{host.play ? "Alarms and reminders" : "Alarms, reminders, your day"}</small></span></button>}
            <button type="button" disabled={!online} onClick={away(persona)}><VoicePic size={34} /><span>Call PersonaPlex<small>Conversation only</small></span></button>
            {host ? (
              <>
                <button type="button" onClick={away(() => native("devices"))}><FolderPic size={34} /><span>Projects & devices</span></button>
                <button type="button" onClick={away(() => native("menu"))}><ToolsPic size={34} /><span>More tools</span></button>
              </>
            ) : project && <button type="button" onClick={() => showProjects(!projects)}><FolderPic size={34} /><span>Projects{projects && <small>{project}</small>}</span></button>}
          </div>
          <button
            type="button" className="ph-item" role="switch" aria-checked={fast}
            onClick={() => {
              try { localStorage.setItem(key, fast ? "0" : "1"); } catch { /* session only */ }
              setFast(!fast);
            }}
          >
            <span>PersonaPlex fast start<small>{failed && fast ? "Preparation failed. Check your computer." : "Ready for 45 seconds after opening. Uses GPU memory."}</small></span>
            <i className="ph-switch" aria-hidden />
          </button>
          {host?.updates && <AppVersion computer={name} />}
          {forgets ? (
            <div className="ph-forget">
              <button type="button" className="ph-quiet" onClick={() => native("forget", profile.id)}>Remove {name}</button>
              {others.length > 0 && <button type="button" className="ph-quiet" onClick={() => native("forget", "all")}>Remove all {list.length} computers</button>}
            </div>
          ) : leave && <div className="ph-forget"><button type="button" className="ph-quiet" onClick={away(leave)}>Forget computer</button></div>}
        </Sheet>
      )}
    </>
  );
}

/** Every computer keeps its own colour. */
function hueOf(id: string) {
  let n = 7;
  for (const c of id) n = (n * 31 + c.charCodeAt(0)) % 3600;
  return [18, 205, 268, 150, 330, 42][n % 6]!;
}

/** The phone, the computer and the road between them. Words run along it only while they can. */
function Road({ bot, hue, state, cloud }: { bot: Portrait; hue: number; state: string; cloud: boolean }) {
  return (
    <div className="ph-road" aria-hidden>
      <svg viewBox="0 0 320 132" preserveAspectRatio="xMidYMax slice">
        <circle cx="262" cy="30" r="17" fill="#fff4c4" opacity=".85" />
        <path d="M0 108c50-22 96-20 150-8s112 12 170-10v42H0Z" fill="var(--hill-far)" />
        <path d="M0 122c70-16 120-10 170-4s100 4 150-8v22H0Z" fill="var(--hill)" />
        <path className="ph-road-line" d={cloud ? "M78 78C104 34 128 34 158 38S214 40 232 66" : "M78 82C120 52 184 52 230 72"} />
        <path className="ph-road-run" d={cloud ? "M78 78C104 34 128 34 158 38S214 40 232 66" : "M78 82C120 52 184 52 230 72"} />
        {cloud && <path d="M136 50a11 11 0 0 1 2-21 15 15 0 0 1 28-3 12 12 0 0 1 16 24Z" fill="#fff" />}
        <g>
          <rect x="42" y="58" width="34" height="60" rx="8" fill="#2b2740" /><rect x="45" y="61" width="28" height="54" rx="5.500" fill="var(--bot-accent)" />
          <path d="M45 66.500a5.500 5.500 0 0 1 5.500-5.500H64L45 98V66.500Z" fill="#fff" fillOpacity=".22" />
        </g>
      </svg>
      <span className="ph-road-face"><Face bot={bot} size={30} /></span>
      <span className="ph-road-pc"><ComputerPic size={92} hue={hue} awake={state !== "off" && state !== "error"} /></span>
    </div>
  );
}
