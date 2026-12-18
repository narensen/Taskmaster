import { useState } from "react";
import { ChevronDown, Check, Plus, Settings2, FolderClock } from "lucide-react";
import { host, native } from "./embedded";
import { profiles, select } from "./session";
import type { MachineProfile } from "../../mobile/src/types";

export function Connections({
  profile,
  name,
  project,
}: {
  profile: MachineProfile;
  name: string;
  project?: string;
}) {
  const [open, setOpen] = useState(false);
  const [projects, showProjects] = useState(false);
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
