import { useEffect, useState } from "react";
import { AudioLines, Bell, Check, ChevronDown, FolderClock, LogOut, MessageCircle, Plus, Settings2 } from "lucide-react";
import { host, native } from "./embedded";
import { profiles, select } from "./session";
import type { MachineProfile } from "../../mobile/src/types";
import { Notices } from "./Notices";
import { Sheet } from "./Sheet";

export function Connections({
  client,
  profile,
  name,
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
  return (
    <>
      <button type="button" className="cloud-switch" aria-expanded={open} aria-label={"Connections · " + name} onClick={() => setOpen(true)}>
        <i data-state={state} aria-hidden />
        <span>{name}</span>
        {state !== "live" && <small>{status}</small>}
        <ChevronDown size={15} aria-hidden />
      </button>
      {notices && <Notices computer={name} older={alerts} close={() => setNotices(false)} />}
      {open && (
        <Sheet title="Connections" close={() => setOpen(false)}>
          {list.map((p) => (
            <button
              type="button"
              className="ph-item"
              key={p.id}
              onClick={away(() => {
                if (p.id === profile.id) return;
                if (host) native("switch", p.id);
                else select(p.id);
              })}
            >
              <span>{p.name}<small>{p.id === profile.id && route ? (route === "direct" ? (way === "relay" ? "Connected through a relay that can’t read it" : "Connected directly") : p.direct ? "Through the cloud, until it is near again" : "Through the cloud") : p.cloud && p.direct ? "Direct and cloud" : p.cloud ? "Through the cloud" : "Direct"}{p.id === profile.id && status !== "Live" ? " · " + status : ""}</small></span>
              {profile.id === p.id && <Check size={18} aria-hidden />}
            </button>
          ))}
          <button type="button" className="ph-item" onClick={away(() => (host ? native("pair") : location.assign("/?pair=1")))}><Plus size={18} aria-hidden /><span>Pair another computer</span></button>
          <button type="button" className="ph-item" disabled={!online && !host} onClick={away(host ? () => setNotices(true) : alerts)}><Bell size={18} aria-hidden /><span>Notifications<small>When a bot needs you or is done</small></span></button>
          {host && <button type="button" className="ph-item" onClick={away(() => native("assistant"))}><MessageCircle size={18} aria-hidden /><span>Type to Assistant<small>Alarms, reminders and your day</small></span></button>}
          <button type="button" className="ph-item" disabled={!online} onClick={away(persona)}><AudioLines size={18} aria-hidden /><span>Call PersonaPlex<small>Conversation only</small></span></button>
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
          {host ? (
            <>
              <button type="button" className="ph-item" onClick={away(() => native("devices"))}><FolderClock size={18} aria-hidden /><span>Projects & devices</span></button>
              <button type="button" className="ph-item" onClick={away(() => native("menu"))}><Settings2 size={18} aria-hidden /><span>More tools</span></button>
            </>
          ) : (
            <>
              {project && <button type="button" className="ph-item" onClick={() => showProjects(!projects)}><FolderClock size={18} aria-hidden /><span>Projects {projects && <small>{project}</small>}</span></button>}
              {leave && <button type="button" className="ph-item" onClick={away(leave)}><LogOut size={18} aria-hidden /><span>Forget computer</span></button>}
            </>
          )}
        </Sheet>
      )}
    </>
  );
}
