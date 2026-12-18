import { useEffect, useState } from "react";
import { ChevronDown, Check, Plus, Settings2, FolderClock } from "lucide-react";
import { host, native } from "./embedded";
import { profiles, select } from "./session";
import type { MachineProfile } from "../../mobile/src/types";

export function Connections({
  client,
  profile,
  name,
  project,
}: {
  client: import("../../mobile/src/transport/client").TaskmasterClient;
  profile: MachineProfile;
  name: string;
  project?: string;
}) {
  const [open, setOpen] = useState(false);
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
  return (
    <>
      <button
        className="cloud-switch"
        aria-expanded={open}
        aria-label={"Connections · " + name}
        onClick={() => setOpen(true)}
      >
        <span>{name}</span>
        <ChevronDown size={15} />
      </button>
      {open && (
        <div className="cloud-veil" onClick={() => setOpen(false)}>
          <section
            className="cloud-sheet"
            role="dialog"
            aria-label="Connections"
            onClick={(e) => e.stopPropagation()}
          >
            <header>
              <h2>Connections</h2>
              <button onClick={() => setOpen(false)}>Done</button>
            </header>
            {list.map((p) => (
              <button
                key={p.id}
                onClick={() => {
                  setOpen(false);
                  if (p.id !== profile.id) {
                    if (host) native("switch", p.id);
                    else select(p.id);
                  }
                }}
              >
                <span>
                  {p.name}
                  <small>{p.cloud ? "Supabase Cloud" : "Direct HTTPS"}</small>
                </span>
                {profile.id === p.id && <Check size={18} />}
              </button>
            ))}
            <button
              onClick={() =>
                host ? native("pair") : location.assign("/?pair=1")
              }
            >
              <Plus size={18} />
              Pair another computer
            </button>
            <button role="switch" aria-checked={fast} onClick={() => {
              try { localStorage.setItem(key, fast ? "0" : "1"); } catch { /* session only */ }
              setFast(!fast);
            }}>
              <span>PersonaPlex fast start<small>{failed && fast ? "Preparation failed. Check your computer." : "Prepare for 45 seconds on open · Uses GPU memory"}</small></span>
              {fast ? "On" : "Off"}
            </button>
            {host ? (
              <>
                <button onClick={() => native("devices")}>
                  <FolderClock size={18} />
                  Projects & devices
                </button>
                <button onClick={() => native("menu")}>
                  <Settings2 size={18} />
                  More tools
                </button>
              </>
            ) : (
              project && (
                <button onClick={() => showProjects(!projects)}>
                  <FolderClock size={18} />
                  Projects {projects && <small>{project}</small>}
                </button>
              )
            )}
          </section>
        </div>
      )}
    </>
  );
}
