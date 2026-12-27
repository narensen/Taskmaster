// Connect: everything that reaches this daemon, in one place.
//
// - Pair a device: a one-time link and QR code. Opening it on a phone or another computer
//   signs that device in, with nothing to type.
// - Devices: every paired device, named, with when it was last seen, rename and revoke.
// - Machines: other Taskmaster daemons, added by pasting their pairing link.
// - Agents: a token and copy-paste setup so Claude Code, Codex or any MCP client can start,
//   watch and steer runs here.

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Bot, Check, ChevronDown, Cloud, Copy, ExternalLink, Globe, KeyRound, Laptop, Link2, LogOut, Monitor, Pencil, Plug, RefreshCw, Server, Smartphone, Trash2, Wifi } from "lucide-react";
import { isDesktop } from "../desktop";
import { SelectMenu } from "../components/SelectMenu";
import {
  api,
  callAt,
  deviceLabel,
  pairAt,
  type ConnectRoute,
  type ConnectView,
  type Device,
  type DeviceKind,
  type Health,
  type PairingOffer,
  type RunSummary,
  type SupabasePairResult,
  type SupabasePhone,
} from "../api";
import { ProjectTransfer } from "../components/ProjectTransfer";
import { QrCode } from "../components/QrCode";
import { ago } from "../format";
import { toast } from "../overlay";
import { setPrefs, usePrefs, type OtherDaemon } from "../prefs";
import "./Devices.css";
import { Problem, useLoad } from "../ui";

const ROUTE_NAME: Record<ConnectRoute["kind"], string> = {
  "this-computer": "This computer",
  "local-network": "Local network",
  tailscale: "Tailscale",
  public: "Public HTTPS",
  network: "Network",
  anywhere: "Any network",
};

function isLoopback(value: string): boolean {
  return /^(https?:\/\/)?(\[::1\]|localhost|127\.0\.0\.1)(?::|\/|$)/i.test(value);
}

/** Origin a phone can open, matching the non-loopback pairing routes. */
function relayOrigin(routes: ConnectRoute[] | undefined): string {
  for (const route of routes ?? []) {
    if (route.kind === "this-computer" || !route.url || isLoopback(route.url)) continue;
    try {
      return new URL(route.url).origin;
    } catch {
      continue;
    }
  }
  return window.location.origin;
}

const KIND_NAME: Record<DeviceKind, string> = {
  phone: "Phone",
  browser: "Browser",
  desktop: "Desktop app",
  machine: "Another machine",
  agent: "Outside agent",
};

function KindIcon({ kind }: { kind: DeviceKind | string }) {
  const props = { size: 15, strokeWidth: 1.7, "aria-hidden": true } as const;
  if (kind === "phone") return <Smartphone {...props} />;
  if (kind === "desktop") return <Monitor {...props} />;
  if (kind === "machine") return <Server {...props} />;
  if (kind === "agent") return <Bot {...props} />;
  return <Laptop {...props} />;
}

async function copy(text: string, what: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast(`${what} copied`, undefined, 2000);
    return true;
  } catch {
    toast(`${what} was not copied`, "Select it and copy it by hand.");
    return false;
  }
}

function CopyButton({ text, what, testId }: { text: string; what: string; testId?: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      className="ghost small connect-copy"
      data-testid={testId}
      onClick={async () => {
        if (!await copy(text, what)) return;
        setDone(true);
        window.setTimeout(() => setDone(false), 1500);
      }}
    >
      {done ? <Check size={13} aria-hidden /> : <Copy size={13} aria-hidden />}
      {done ? "Copied" : "Copy"}
    </button>
  );
}

function Card({ id, icon, title, note, children, status }: { status?: string; id: string; icon: ReactNode; title: string; note?: ReactNode; children: ReactNode }) {
  const advanced = ["devices", "cloud-supabase", "machines", "agents"].includes(id);
  const heading = <h2 className="section-title connect-title" id={`h-${id}`}>{icon}{title}</h2>;
  const description = note && <p className="muted small">{note}</p>;
  const body = <div className="settings-body">{children}</div>;
  return (
    <section className="settings-section connect-card" id={id} tabIndex={-1} aria-labelledby={`h-${id}`}>
      {advanced ? (
        <details className="device-disclosure">
          <summary>{heading}{status && <span className="device-summary">{status}</span>}<ChevronDown size={16} aria-hidden /></summary>
          {description}
          {body}
        </details>
      ) : (
        <>
          <div className="settings-head">{heading}{description}</div>
          {body}
        </>
      )}
    </section>
  );
}

function revealDeviceSection(section: HTMLElement) {
  const disclosure = section.querySelector<HTMLDetailsElement>(":scope > details");
  if (disclosure) disclosure.open = true;
  section.focus({ preventScroll: true });
  section.scrollIntoView({ block: "start" });
}

/** Where this daemon can be reached, and one-click buttons to open LAN or Tailscale access. */
function Reach({ view, onChange }: { view: ConnectView | null; onChange: () => Promise<void> | void }) {
  const [busy, setBusy] = useState<"local" | "lan" | "tailscale" | null>(null);
  const [error, setError] = useState<unknown>(null);
  if (!view) return null;
  const mode = view.network_mode ?? (view.only_this_computer ? "local" : "lan");
  const switchable = mode !== "all";
  const switchMode = async (next: "local" | "lan" | "tailscale") => {
    setBusy(next);
    setError(null);
    try {
      await api.setConnectNetwork(next);
      await onChange();
      toast(
        next === "lan" ? "LAN connected" : next === "tailscale" ? "Tailscale connected" : "Disconnected from network",
        next === "local" ? "Only this computer can reach Taskmaster now." : undefined,
        3000,
      );
    } catch (err) {
      setError(err);
    } finally {
      setBusy(null);
    }
  };
  return (
    <div className="connect-reach" data-testid="connect-reach">
      <div className="connect-reach-main">
        <span className="connect-reach-label">
          <Wifi size={13} aria-hidden /> Network access
        </span>
        {view.routes.map((route) => (
          <span key={route.url} className={`connect-route kind-${route.kind}`} title={route.url}>
            <span className="connect-route-kind">{ROUTE_NAME[route.kind]}</span>
            <span className="mono">{route.address}</span>
          </span>
        ))}
      </div>
      {switchable && (
        <div className="connect-reach-actions" data-testid="connect-only-here">
          {view.only_this_computer && <span className="muted small">To pair a phone, choose a trusted network first.</span>}
          <div className="connect-reach-buttons">
            {mode !== "lan" && (
              <button type="button" className="small" disabled={busy !== null} onClick={() => void switchMode("lan")} data-testid="connect-lan">
                {busy === "lan" ? "Connecting…" : "Use local network"}
              </button>
            )}
            {mode !== "tailscale" && (
              <button type="button" className="small" disabled={busy !== null} onClick={() => void switchMode("tailscale")} data-testid="connect-tailscale">
                {busy === "tailscale" ? "Connecting…" : "Use Tailscale"}
              </button>
            )}
            {!view.only_this_computer && view.can_disconnect !== false && (
              <button type="button" className="ghost small" disabled={busy !== null} onClick={() => void switchMode("local")} data-testid="connect-local">
                {busy === "local" ? "Disconnecting…" : "Disconnect"}
              </button>
            )}
          </div>
        </div>
      )}
      <Problem error={error && "Couldn’t change network access. Check the network and try again."} />
    </div>
  );
}

function useNow(active: boolean) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active]);
  return now;
}

function PairCard({ view, devices, onChange }: { view: ConnectView | null; devices: Device[] | null; onChange: () => void }) {
  const [label, setLabel] = useState("");
  const [kind, setKind] = useState<DeviceKind>("phone");
  const [offer, setOffer] = useState<PairingOffer | null>(null);
  const [route, setRoute] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const seenAt = useRef<number | null>(null);
  const now = useNow(!!offer);
  const left = offer ? Math.max(0, Math.round((Date.parse(offer.expires_at) - now) / 1000)) : 0;
  const expired = !!offer && left === 0;

  // A device that pairs while the link is shown: say so, and put the link away.
  useEffect(() => {
    if (!devices) return;
    // Agent tokens are made on this page too; only a device that opened the link counts.
    const people = devices.filter((d) => d.kind !== "agent");
    if (!offer) {
      seenAt.current = people.length;
      return;
    }
    if (seenAt.current !== null && people.length > seenAt.current) {
      const newest = [...people].sort((a, b) => (b.created || "").localeCompare(a.created || ""))[0];
      toast("Paired", newest ? `${newest.label} is signed in.` : "A new device is signed in.", 4000);
      setOffer(null);
    }
    seenAt.current = people.length;
  }, [devices, offer]);

  const make = async () => {
    setBusy(true);
    setError(null);
    try {
      const made = await api.createPairing({ label: label.trim(), kind });
      setOffer(made);
      // The link a phone can open: the first route that is not this computer.
      const away = made.links.findIndex((l) => l.kind !== "this-computer");
      setRoute(away >= 0 ? away : 0);
      onChange();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  const link = offer?.links[route];
  return (
    <Card
      id="pair"
      icon={<Link2 size={15} aria-hidden />}
      title="Pair a device"
      note="Create a one-time link or QR code. It expires in 10 minutes."
    >
      <div className="connect-form">
        <label className="connect-field">
          <span>Name</span>
          <input value={label} onChange={(e) => setLabel(e.target.value)} placeholder="My phone" maxLength={60} data-testid="pair-label" />
        </label>
        <div className="connect-field">
          <span>Device type</span>
          <SelectMenu
            ariaLabel="Device kind"
            value={kind}
            options={(["phone", "browser", "desktop", "machine"] as const).map((k) => ({ value: k, label: KIND_NAME[k] }))}
            onChange={(v) => setKind(v as DeviceKind)}
          />
        </div>
        <button type="button" className="primary small" disabled={busy} onClick={() => void make()} data-testid="pair-make">
          {busy ? "Making…" : offer ? "Make another" : "Create device link"}
        </button>
      </div>
      <Problem error={error && "Couldn’t create a pairing link. Try again."} />
      {offer && link && (
        <div className={`connect-offer ${expired ? "expired" : ""}`} data-testid="pair-offer">
          <QrCode value={link.url} label={`QR code for the pairing link to ${link.address}`} />
          <div className="connect-offer-side">
            {offer.links.length > 1 && (
              <div className="connect-routes" role="radiogroup" aria-label="Which address the device uses">
                {offer.links.map((l, i) => (
                  <button key={l.url} type="button" role="radio" aria-checked={i === route} className={`connect-route-pick ${i === route ? "on" : ""}`} onClick={() => setRoute(i)}>
                    {ROUTE_NAME[l.kind]}
                  </button>
                ))}
              </div>
            )}
            <div className="connect-cmd-row">
              <code className="mono clip" data-testid="pair-link">
                {link.url}
              </code>
              <CopyButton text={link.url} what="Pairing link" testId="pair-copy" />
            </div>
            <p className="muted small">
              {expired ? (
                "This link expired. Make another."
              ) : (
                <>
                  Good once · expires in {Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}
                  {offer.label ? <> · pairs as “{offer.label}”</> : null}
                </>
              )}
            </p>
            {link.kind === "this-computer" && (
              <p className="small connect-warn">Only a browser on this computer can open this address. {view?.only_this_computer ? "Enable network access above and make a new link." : "Pick another address for a phone."}</p>
            )}
            <p className="muted small">Treat the link like a password: anyone who opens it first gets in.</p>
          </div>
        </div>
      )}
    </Card>
  );
}

function DeviceRow({ device, onChange }: { device: Device; onChange: () => void }) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(device.label);
  const [arming, setArming] = useState(false);
  useEffect(() => {
    if (!arming) return;
    const timer = window.setTimeout(() => setArming(false), 5000);
    return () => window.clearTimeout(timer);
  }, [arming]);
  const save = async () => {
    setEditing(false);
    if (!name.trim() || name.trim() === device.label) return;
    try {
      await api.renameDevice(device.id, name.trim());
      onChange();
    } catch {
      toast("Not renamed", "Check your connection and try again.");
    }
  };
  const revoke = async () => {
    if (!arming) {
      setArming(true);
      return;
    }
    try {
      await api.revokeDevice(device.id);
      toast("Revoked", `${device.label} is signed out.`, 3000);
      onChange();
    } catch {
      toast("Not revoked", "Check your connection and try again.");
    }
  };
  return (
    <li className="connect-device" data-testid="device-row" data-kind={device.kind}>
      <span className="connect-device-icon">
        <KindIcon kind={device.kind} />
      </span>
      <span className="connect-device-main">
        {editing ? (
          <input
            autoFocus
            value={name}
            maxLength={60}
            aria-label="Device name"
            onChange={(e) => setName(e.target.value)}
            onBlur={() => void save()}
            onKeyDown={(e) => {
              if (e.key === "Enter") void save();
              if (e.key === "Escape") {
                setName(device.label);
                setEditing(false);
              }
            }}
          />
        ) : (
          <span className="connect-device-name">
            {device.label}
            {device.current && <span className="muted small">This device</span>}
          </span>
        )}
        <span className="muted small">
          {KIND_NAME[device.kind] ?? device.kind}
          {device.created ? ` · paired ${ago(device.created)}` : ""}
          {device.last_seen ? ` · seen ${ago(device.last_seen)}` : ""}
        </span>
        <div className="row gap wrap" style={{ marginTop: 4 }} data-testid="device-scopes">
          {(["read", "runs:write", "approve", "admin"] as const).map((sc) => {
            const list = device.scopes ?? ["read", "runs:write", "approve", "admin"];
            const active = list.includes(sc);
            return (
              <button
                key={sc}
                type="button"
                className={`chip small ${active ? "on" : ""}`}
                aria-pressed={active}
                disabled={active && list.length === 1 && sc === "read"}
                title={`Toggle ${sc} permission`}
                onClick={() => {
                  const next = active ? list.filter((x) => x !== sc) : [...list, sc];
                  void api
                    .setDeviceScopes(device.id, next.length ? next : ["read"])
                    .then(() => {
                      toast("Updated permissions", `${device.label}: ${(next.length ? next : ["read"]).join(", ")}`);
                      onChange();
                    })
                    .catch(() => toast("Couldn’t update permissions", "Refresh the device list and try again."));
                }}
              >
                {{ read: "Read", "runs:write": "Manage runs", approve: "Approve", admin: "Admin" }[sc]}
              </button>
            );
          })}
        </div>
      </span>
      <span className="connect-device-actions">
        <button type="button" className="icon" aria-label={`Rename ${device.label}`} title="Rename" onClick={() => setEditing(true)}>
          <Pencil size={13} />
        </button>
        <button type="button" className={`ghost small ${arming ? "danger" : ""}`} data-testid="device-revoke" onClick={() => void revoke()}>
          <Trash2 size={13} aria-hidden /> {arming ? (device.current ? "Sign this device out" : "Confirm revoke") : "Revoke"}
        </button>
      </span>
    </li>
  );
}

function DevicesCard({ devices, error, onChange }: { devices: Device[] | null; error: unknown; onChange: () => void }) {
  const people = (devices ?? []).filter((d) => d.kind !== "agent");
  return (
    <Card
      id="devices"
      icon={<Smartphone size={15} aria-hidden />}
      title="Signed-in devices"
      status={error ? "Unavailable" : !devices ? "Loading…" : `${people.length} device${people.length === 1 ? "" : "s"}`}
      note="Revoke access to sign a device out immediately."
    >
      <Problem error={error && "Couldn’t load signed-in devices."} onRetry={onChange} />
      {!devices && !error && <p role="status">Loading devices…</p>}
      {devices && people.length === 0 && <p className="muted small">Paired phones, browsers and computers will appear here.</p>}
      <ul className="connect-devices" data-testid="devices">
        {people.map((d) => (
          <DeviceRow key={d.id} device={d} onChange={onChange} />
        ))}
      </ul>
    </Card>
  );
}

interface MachineState {
  health: Health;
  runs: RunSummary[];
}

function MachineRow({ daemon }: { daemon: OtherDaemon }) {
  const p = usePrefs();
  const state = useLoad<MachineState>(
    async () => {
      const [health, list] = await Promise.all([callAt<Health>(daemon.url, daemon.token, "/api/health"), callAt<{ runs: RunSummary[] }>(daemon.url, daemon.token, "/api/runs")]);
      return { health, runs: list.runs };
    },
    [daemon.url, daemon.token],
    15000,
  );
  const runs = state.data?.runs ?? [];
  const working = runs.filter((r) => r.active).length;
  const needs = runs.filter((r) => (r.pending_approvals ?? 0) > 0 || (r.phase === "awaiting_approval" && !r.active)).length;
  const online = !!state.data && !state.error;
  return (
    <li className="connect-device" data-testid="machine-row">
      <span className={`connect-dot ${online ? "on" : state.loading ? "" : "off"}`} aria-label={online ? "online" : "offline"} />
      <span className="connect-device-main">
        <span className="connect-device-name mono">{daemon.url.replace(/^https?:\/\//, "")}</span>
        <span className="muted small">
          {state.loading && !state.data
            ? "Checking…"
            : online
              ? `v${state.data!.health.version} · ${runs.length} run${runs.length === 1 ? "" : "s"}${working ? ` · ${working} working` : ""}${needs ? ` · ${needs} need${needs === 1 ? "s" : ""} you` : ""}`
              : "Not reachable now. It may be asleep, or on another network."}
        </span>
      </span>
      <span className="connect-device-actions">
        <button type="button" className="icon" aria-label="Check again" title="Check again" onClick={() => void state.reload()}>
          <RefreshCw size={13} />
        </button>
        <a className="button ghost small" href={daemon.url} target="_blank" rel="noreferrer">
          <ExternalLink size={13} aria-hidden /> Open
        </a>
        <button type="button" className="ghost small" onClick={() => setPrefs({ daemons: p.daemons.filter((d) => d.url !== daemon.url) })}>
          Remove
        </button>
      </span>
    </li>
  );
}

function MachinesCard() {
  const p = usePrefs();
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const add = async () => {
    setBusy(true);
    setError(null);
    try {
      const paired = await pairAt(link, `${deviceLabel().label} · Taskmaster`);
      setPrefs({ daemons: [...p.daemons.filter((d) => d.url !== paired.url), { url: paired.url, token: paired.token, pinned: false }] });
      setLink("");
      toast("Machine added", paired.url, 3000);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Card
      id="machines"
      icon={<Server size={15} aria-hidden />}
      title="Other machines"
      note="On the other computer, open Devices and choose Another machine. Paste its pairing link here."
    >
      <form
        className="connect-form"
        onSubmit={(e) => {
          e.preventDefault();
          void add();
        }}
      >
        <input className="grow" value={link} onChange={(e) => setLink(e.target.value)} placeholder="http://100.x.y.z:8737/pair#code=…" aria-label="Pairing link from another machine" data-testid="machine-link" spellCheck={false} />
        <button type="submit" className="small" disabled={busy || !link.trim()} data-testid="machine-add">
          {busy ? "Adding…" : "Add machine"}
        </button>
      </form>
      <Problem error={error && "Couldn’t add this machine. Check its address and use a fresh pairing link."} />
      {p.daemons.length > 0 && (
        <ul className="connect-devices">
          {p.daemons.map((d) => (
            <MachineRow key={d.url} daemon={d} />
          ))}
        </ul>
      )}
    </Card>
  );
}

type Client = "claude" | "codex" | "vscode" | "cursor" | "windsurf" | "zed" | "curl";

function snippet(client: Client, url: string, token: string): string {
  switch (client) {
    case "claude":
      return `claude mcp add --transport http taskmaster ${url} --header "Authorization: Bearer ${token}"`;
    case "codex":
      return `# ~/.codex/config.toml\n[mcp_servers.taskmaster]\nurl = "${url}"\nbearer_token_env_var = "TASKMASTER_TOKEN"\n\n# then, in the shell that runs codex:\nexport TASKMASTER_TOKEN=${token}`;
    case "vscode":
      return JSON.stringify(
        {
          "//": "Save to .vscode/mcp.json",
          servers: { taskmaster: { type: "http", url, headers: { Authorization: `Bearer ${token}` } } },
        },
        null,
        2,
      );
    case "cursor":
      return JSON.stringify(
        {
          "//": "Save to ~/.cursor/mcp.json",
          mcpServers: { taskmaster: { url, headers: { Authorization: `Bearer ${token}` } } },
        },
        null,
        2,
      );
    case "windsurf":
      return JSON.stringify(
        {
          "//": "Save to ~/.codeium/windsurf/mcp_config.json",
          mcpServers: { taskmaster: { serverUrl: url, headers: { Authorization: `Bearer ${token}` } } },
        },
        null,
        2,
      );
    case "zed":
      return JSON.stringify(
        {
          "//": "Add to ~/.config/zed/settings.json",
          context_servers: { taskmaster: { url, headers: { Authorization: `Bearer ${token}` } } },
        },
        null,
        2,
      );
    case "curl":
      return `curl -s ${url} -H "Authorization: Bearer ${token}" -H "content-type: application/json" -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'`;
  }
}

const CLIENTS: { id: Client; label: string }[] = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "vscode", label: "VS Code" },
  { id: "cursor", label: "Cursor" },
  { id: "windsurf", label: "Windsurf" },
  { id: "zed", label: "Zed" },
  { id: "curl", label: "curl" },
];

function AgentsCard({ view, devices, onChange }: { view: ConnectView | null; devices: Device[] | null; onChange: () => void }) {
  const [label, setLabel] = useState("Claude Code");
  const [minted, setMinted] = useState<{ token: string; id: string } | null>(null);
  const [client, setClient] = useState<Client>("claude");
  const [route, setRoute] = useState(0);
  const [reveal, setReveal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [test, setTest] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const routes = view?.routes ?? [];
  const activeRoute = routes[route] ? route : 0;
  const base = routes[activeRoute]?.url ?? (view ? view.mcp_url.replace(/mcp$/, "") : "");
  const url = `${base}mcp`;
  const agents = (devices ?? []).filter((d) => d.kind === "agent");
  const token = minted?.token ?? "<token>";
  const shown = useMemo(() => snippet(client, url, token), [client, url, token]);
  const masked = minted && !reveal ? shown.split(minted.token).join(`${minted.token.slice(0, 6)}…`) : shown;
  const skillCommand = `mkdir -p ~/.claude/skills/taskmaster && curl -fsS ${base}skill.md -o ~/.claude/skills/taskmaster/SKILL.md`;

  const mint = async () => {
    setBusy(true);
    setError(null);
    setTest(null);
    try {
      const made = await api.mintAgent(label.trim() || "Outside agent");
      setMinted({ token: made.token, id: made.id });
      onChange();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };
  const check = async () => {
    if (!minted) return;
    setTest("Checking…");
    try {
      const response = await fetch(url, {
        method: "POST",
        signal: AbortSignal.timeout(10000),
        headers: { "content-type": "application/json", authorization: `Bearer ${minted.token}` },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
      });
      const body = (await response.json().catch(() => null)) as { result?: { tools?: unknown[] } } | null;
      setTest(response.ok && body?.result?.tools ? `It works: ${body.result.tools.length} tools.` : `It answered ${response.status}.`);
    } catch {
      setTest(`Cannot reach ${url} from this browser.`);
    }
  };

  return (
    <Card
      id="agents"
      icon={<Plug size={15} aria-hidden />}
      title="Outside agents"
      note="Give an MCP client permission to start and manage runs here. Each agent gets a separate token you can revoke."
    >
      <div className="connect-form">
        <label className="connect-field grow">
          <span>Agent</span>
          <input value={label} onChange={(e) => setLabel(e.target.value)} maxLength={60} data-testid="agent-label" />
        </label>
        {routes.length > 1 && (
          <div className="connect-field">
            <span>It runs on</span>
            <SelectMenu
              ariaLabel="Where the agent runs"
              value={String(activeRoute)}
              onChange={(v) => setRoute(Number(v))}
              options={routes.map((r, i) => ({
                value: String(i),
                label: r.kind === "this-computer" ? "This computer" : `Another machine (${ROUTE_NAME[r.kind].toLowerCase()})`,
              }))}
            />
          </div>
        )}
        <button type="button" className="primary small" disabled={busy} onClick={() => void mint()} data-testid="agent-make">
          {busy ? "Making…" : minted ? "Make another token" : "Make a token"}
        </button>
      </div>
      <Problem error={error && "Couldn’t create an agent token. Try again."} />
      <div className="connect-mcp">
        <div className="tabs connect-clients" role="group" aria-label="Agent setup format">
          {CLIENTS.map((c) => (
            <button key={c.id} type="button" aria-pressed={client === c.id} className={client === c.id ? "on" : ""} onClick={() => setClient(c.id)}>
              {c.label}
            </button>
          ))}
        </div>
        <pre className="connect-snippet mono" data-testid="agent-snippet">
          {masked}
        </pre>
        <div className="connect-cmd-row">
          {minted ? (
            <>
              <CopyButton text={shown} what="Setup" testId="agent-copy" />
              <button type="button" className="ghost small" onClick={() => setReveal((v) => !v)}>
                {reveal ? "Hide token" : "Show token"}
              </button>
              <button type="button" className="ghost small" onClick={() => void check()} data-testid="agent-test">
                Test it
              </button>
              {test && (
                <span className="small" data-testid="agent-test-result">
                  {test}
                </span>
              )}
            </>
          ) : (
            <span className="muted small">Make a token to fill this in. It is shown once.</span>
          )}
        </div>
        {minted && <p className="small connect-warn">Copy it now: the token is not shown again. Anyone with it can start runs here.</p>}
        <div className="connect-skill" data-testid="agent-skill">
          <div className="connect-subhead">Teach it the tools</div>
          <p className="muted small">
            A skill tells the agent when to use Taskmaster and to stop if its token is missing. Claude Code reads skills from{" "}
            <code>~/.claude/skills</code>; other agents take the{" "}
            <a href={`${base}skill.md`} target="_blank" rel="noreferrer">
              same file
            </a>{" "}
            wherever they read instructions.
          </p>
          <pre className="connect-snippet mono">{skillCommand}</pre>
          <div className="connect-cmd-row">
            <CopyButton text={skillCommand} what="Skill install" testId="agent-skill-copy" />
          </div>
        </div>
        {routes[activeRoute]?.kind === "this-computer" && routes.length === 1 && (
          <p className="muted small">The address is this computer's, so the agent must run here. Enable network access above for an agent on another machine.</p>
        )}
      </div>
      {agents.length > 0 && (
        <>
          <div className="connect-subhead">Connected agents</div>
          <ul className="connect-devices">
            {agents.map((d) => (
              <DeviceRow key={d.id} device={d} onChange={onChange} />
            ))}
          </ul>
        </>
      )}
    </Card>
  );
}

function SupabasePhoneRow({ phone, onRevoke }: { phone: SupabasePhone; onRevoke: () => void }) {
  const [arming, setArming] = useState(false);
  useEffect(() => {
    if (!arming) return;
    const t = window.setTimeout(() => setArming(false), 5000);
    return () => window.clearTimeout(t);
  }, [arming]);
  const handleRevoke = async () => {
    if (!arming) {
      setArming(true);
      return;
    }
    try {
      await api.revokeSupabasePhone(phone.id);
      toast("Phone revoked", `${phone.label} can no longer reach this machine via Supabase.`, 3000);
      onRevoke();
    } catch {
      toast("Could not revoke", "Check your connection and try again.");
    }
  };
  return (
    <li className="connect-device">
      <Smartphone size={15} strokeWidth={1.7} aria-hidden />
      <div className="grow">
        <div className="connect-device-name">{phone.label}</div>
        <div className="muted small">
          Cloud phone · paired {ago(phone.created_at)}
          {phone.last_seen_at ? <> · seen {ago(phone.last_seen_at)}</> : null}
        </div>
      </div>
      <button
        type="button"
        className={`ghost small ${arming ? "connect-danger" : ""}`}
        onClick={() => void handleRevoke()}
      >
        <Trash2 size={13} aria-hidden />
        {arming ? "Revoke now" : "Revoke"}
      </button>
    </li>
  );
}

function SupabaseCard({ routes }: { routes: ConnectRoute[] | undefined }) {
  const status = useLoad(api.supabase, [], 10_000);
  const s = status.data;
  const [url, setUrl] = useState("");
  const [pubKey, setPubKey] = useState("");
  const [secretKey, setSecretKey] = useState("");
  const [machineName, setMachineName] = useState("");
  const [phoneLabel, setPhoneLabel] = useState("");
  const [busy, setBusy] = useState(false);
  const [pairing, setPairing] = useState<SupabasePairResult | null>(null);
  const [phoneHttps, setPhoneHttps] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);
  useEffect(() => {
    if (!pairing) return;
    if (!s?.enabled || pairing.supabase_url !== s.url || pairing.machine_id !== s.machine_id) {
      setPairing(null);
      return;
    }
    const timer = window.setTimeout(() => setPairing(null), Math.max(0, Date.parse(pairing.expires_at) - Date.now()));
    return () => window.clearTimeout(timer);
  }, [pairing, s?.enabled, s?.url, s?.machine_id]);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    if (!s) return;
    if (!url && s.url) setUrl(s.url);
    if (!pubKey && s.publishable_key) setPubKey(s.publishable_key);
    if (!machineName && s.machine_name) setMachineName(s.machine_name);
  }, [s?.url, s?.publishable_key, s?.machine_name]);

  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      setPairing(null);
      const updated = await api.configureSupabase({
        url: url.trim(),
        publishable_key: pubKey.trim(),
        secret_key: secretKey.trim() || undefined,
        machine_name: machineName.trim() || undefined,
        enabled: Boolean(secretKey.trim() || s?.has_secret_key),
      });
      status.setData(updated);
      setSecretKey("");
      toast(
        "Supabase relay saved",
        !updated.has_secret_key
          ? "Sync is off until you add a Secret Key."
          : updated.schema_ready && updated.online && !updated.last_error
            ? "Relay is synced and ready."
            : "Check the relay status for the next step.",
      );
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  const copySql = async () => {
    try {
      const { sql } = await api.supabaseMigration();
      copy(sql, "Supabase SQL migration");
    } catch {
      toast("Could not load SQL", "Check your connection and try again.");
    }
  };

  const syncNow = async () => {
    setBusy(true);
    setError(null);
    try {
      const updated = await api.syncSupabase();
      status.setData(updated);
      toast(
        updated.online && updated.schema_ready && !updated.last_error ? "Supabase synced" : "Sync incomplete",
        !updated.has_secret_key ? "Sync is off until you add a Secret Key." : updated.online && updated.schema_ready && !updated.last_error ? "Machine snapshot updated." : "The relay is not connected.",
      );
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async (clear = false) => {
    setBusy(true);
    setError(null);
    try {
      setPairing(null);
      const updated = await api.disconnectSupabase(clear);
      setConfirmClear(false);
      setSecretKey("");
      status.setData(updated);
      toast(clear ? "Relay paused and saved key removed" : "Supabase relay paused");
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  const makePhone = async () => {
    setBusy(true);
    setError(null);
    try {
      const label = phoneLabel.trim() || "Phone";
      const route = phoneHttps.trim().replace(/\/+$/, "");
      if (route && !/^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(route)) throw Error("Use a direct HTTPS origin.");
      const made = await api.pairSupabase({ label });
      if (route) {
        const direct = await api.createPairing({ label, kind: "phone" });
        made.pair_fragment += "&" + new URLSearchParams({ https: route, device: direct.code });
      }
      setPairing(made);
      void status.reload();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  const origin = relayOrigin(routes);
  // A pairing fragment grants access. Only use a trusted, build-configured origin.
  const hosted = import.meta.env.VITE_TASKMASTER_PHONE_ORIGIN as string | undefined;
  const cloudOrigin = hosted && /^https:\/\/[a-z0-9.-]+$/i.test(hosted) ? hosted : null;
  const phoneBase = cloudOrigin ?? (isLoopback(origin) ? "taskmaster://pair" : `${origin}/phone`);
  const phonePairUrl = pairing ? phoneBase + pairing.pair_fragment : "";
  const relayTouched = Boolean(s && (s.enabled || s.url.trim() || s.publishable_key.trim() || s.configured));
  const changedProject = Boolean(s?.has_secret_key && url.trim().replace(/\/+$/, "") !== s.url);
  const invalidPublicKey = /^(sb_secret_|eyJ)/.test(pubKey.trim());
  const relayState = !s ? null
    : !s.has_secret_key ? (relayTouched ? "sync-off" : null)
    : !s.enabled ? "paused"
    : !s.schema_ready && s.missing_tables.length ? "sql"
    : s.last_error ? "error"
    : s.online && s.schema_ready ? "connected" : "waiting";
  const relayLabel = status.error ? "Unavailable" : !s ? "Checking…"
    : relayState === "connected" ? "Connected"
    : relayState === "paused" ? "Paused"
    : relayState === "sql" ? "Setup SQL needed"
    : relayState === "error" ? "Sync failed"
    : relayState === "waiting" ? "Waiting for sync"
    : relayState === "sync-off" ? "Key required" : "Set up";

  return (
    <Card
      id="cloud-supabase"
      icon={<Cloud size={15} aria-hidden />}
      title="Cloud relay (Supabase)"
      status={relayLabel}
      note="Sync runs, screen previews and phone commands through your Supabase project. Keep this computer running."
    >
      <Problem error={status.error && "Couldn’t load relay settings."} onRetry={status.reload} />
      {s && relayState && (
        <div className={`relay-state relay-${relayState}`} data-testid="supabase-state" data-state={relayState}>
          <p className="relay-state-line">
            <strong>
              {relayState === "connected" && "Connected"}
              {relayState === "waiting" && "Waiting"}
              {relayState === "error" && "Error"}
              {relayState === "sql" && "Setup SQL needed"}
              {relayState === "sync-off" && "Sync is off"}
              {relayState === "paused" && "Relay paused"}
            </strong>
            {s.machine_name ? <span> · {s.machine_name}</span> : null}
          </p>
          {relayState === "sync-off" && (
            <p className="small">The Secret Key is empty, so this laptop does not sync runs, screens, or phone commands. Paste a Secret Key and choose Connect Supabase.</p>
          )}
          {relayState === "waiting" && (
            <p className="small">The project is saved. The relay is waiting for the first successful sync.</p>
          )}
          {relayState === "connected" && (
            <p className="small">Last sync {s.last_sync_at ? new Date(s.last_sync_at).toLocaleString() : "confirmed"} · {s.paired_phones.length} paired · {s.bucket_ready ? "Screen storage ready" : "Screen sync off. Check that taskmaster-screens is private and accessible."}</p>
          )}
          {relayState === "error" && (
            <p className="small connect-warn">The relay couldn’t connect. Check the project URL, keys and database permissions, then sync again.</p>
          )}
          {relayState === "sql" && (
            <p className="small">
              Run the latest setup SQL in the Supabase SQL Editor, then select Sync now.
            </p>
          )}
          {relayState === "paused" && <p className="small">The relay is paused. Connect Supabase to turn sync back on.</p>}
          {(relayState === "sql" || relayState === "connected" || relayState === "waiting" || relayState === "error") && (
            <div className="row gap wrap">
              <button type="button" className="ghost small" onClick={() => void copySql()} data-testid="supabase-copy-sql">
                <Copy size={13} aria-hidden /> Copy setup SQL
              </button>
              {s.sql_editor_url && (
                <a className="ghost small row gap" href={s.sql_editor_url} target="_blank" rel="noreferrer">
                  SQL Editor <ExternalLink size={12} aria-hidden />
                </a>
              )}
            </div>
          )}
        </div>
      )}

      <form className="connect-form connect-stack relay-settings" onSubmit={(e) => void save(e)}>
        <label className="connect-field">
          <span>Project URL</span>
          <input
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder="https://xxxx.supabase.co"
            className="mono"
            autoComplete="off"
            data-testid="supabase-url"
          />
        </label>
        <label className="connect-field">
          <span>Publishable key</span>
          <input
            type="password"
            value={pubKey}
            onChange={(e) => setPubKey(e.target.value)}
            placeholder="sb_publishable_…"
            className="mono"
            autoComplete="off"
            data-testid="supabase-pub-key"
          />
        </label>
        <label className="connect-field">
          <span>Secret Key {s?.has_secret_key ? "(saved in vault)" : relayTouched ? "(leave empty and sync stays off)" : "(optional until you connect)"}</span>
          <input
            type="password"
            value={secretKey}
            onChange={(e) => setSecretKey(e.target.value)}
            placeholder={s?.has_secret_key ? "Stored securely — leave blank to keep" : "sb_secret_…"}
            className="mono"
            autoComplete="new-password"
            data-testid="supabase-secret-key"
          />
        </label>
        <label className="connect-field">
          <span>Computer name</span>
          <input
            value={machineName}
            onChange={(e) => setMachineName(e.target.value)}
            placeholder="Work laptop"
            maxLength={64}
            data-testid="supabase-machine-name"
          />
        </label>
        <div className="connect-stack-actions">
          <button type="submit" className="primary" disabled={busy || !s || changedProject || invalidPublicKey || !url.trim() || !pubKey.trim()} data-testid="supabase-save">
            {busy ? "Updating…" : !s?.has_secret_key && !secretKey.trim() ? "Save setup" : s?.enabled ? "Save and sync" : "Connect Supabase"}
          </button>
          {s?.enabled && (
            <>
              <button type="button" className="ghost small" disabled={busy} onClick={() => void syncNow()}>
                <RefreshCw size={13} aria-hidden /> Sync now
              </button>
              <button type="button" className="ghost small" disabled={busy} onClick={() => void disconnect()}>
                Pause relay
              </button>
            </>
          )}
        </div>
      </form>

      <Problem error={error && "Couldn’t update the relay. Check the project details and try again."} />

      {invalidPublicKey && <p role="alert">Use the sb_publishable_ key here. Keep the secret key in its own field.</p>}
      {changedProject && <p role="alert">Remove the saved key before switching projects. Then enter both keys for the new project.</p>}
      {s?.has_secret_key && <div className="row gap wrap relay-clear">
        {confirmClear ? <>
          <span>Pause sync and remove this computer’s stored key? Cloud data stays in Supabase.</span>
          <button disabled={busy} onClick={() => void disconnect(true)}>Remove key</button>
          <button className="ghost" onClick={() => setConfirmClear(false)}>Cancel</button>
        </> : <button className="ghost small" onClick={() => setConfirmClear(true)}>Remove saved key…</button>}
      </div>}
      {s && relayState === "connected" && !status.error && (
        <div className="connect-sub" style={{ marginTop: 14 }}>
          <div className="connect-subhead">Pair a cloud phone</div>
          <div className="connect-form">
            <label className="connect-field">
              <span>Phone Name</span>
              <input
                value={phoneLabel}
                onChange={(e) => setPhoneLabel(e.target.value)}
                placeholder="iPhone / Pixel"
                maxLength={60}
              />
            </label>
            <label className="connect-field">
              <span>Also pair direct HTTPS on Android (optional)</span>
              <input type="url" value={phoneHttps} placeholder="https://computer.example.com" onChange={e => { setPhoneHttps(e.target.value); setPairing(null); }} />
            </label>
            <button type="button" className="primary small" disabled={busy || changedProject} onClick={() => void makePhone()} data-testid="supabase-pair-btn">
              Create pairing QR
            </button>
          </div>
          {cloudOrigin ? <p className="small">
            Scan with your phone camera, then tap <strong>Connect this phone</strong>. Bookmark{" "}
            <a href={cloudOrigin} target="_blank" rel="noreferrer">{new URL(cloudOrigin).hostname}</a> to return on Wi-Fi or mobile data.
          </p> : <p className="small">Scan the QR in Taskmaster Mobile to connect through Supabase.</p>}
          {pairing && !changedProject && (
            <div className="connect-offer" style={{ marginTop: 10 }}>
              <QrCode value={phonePairUrl} size={264} label="QR code to pair phone via Supabase" />
              <div className="connect-offer-side">
                <div className="connect-cmd-row">
                  <code className="mono clip">{`${phoneBase}#pair=…`}</code>
                  <CopyButton text={phonePairUrl} what="Phone pair link" />
                </div>
                <p className="muted small">
                  Pair by {new Date(pairing.expires_at).toLocaleTimeString()}.
                </p>
                <p className="muted small">Keep the QR and link private. Both contain the phone password.</p>
                <button className="ghost small" onClick={() => setPairing(null)}>Hide pairing link</button>
              </div>
            </div>
          )}
          {s.paired_phones.length > 0 && (
            <ul className="connect-devices" style={{ marginTop: 10 }}>
              {s.paired_phones.map((p) => (
                <SupabasePhoneRow key={p.id} phone={p} onRevoke={() => void status.reload()} />
              ))}
            </ul>
          )}
        </div>
      )}
    </Card>
  );
}

/** Direct password login, signed sessions, and public HTTPS URL (no Tailscale required). */
function DirectLoginCard({ onChange }: { onChange: () => void }) {
  const status = useLoad(api.authStatus, []);
  const sessions = useLoad(api.authSessions, []);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [currentPassword, setCurrentPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [publicUrl, setPublicUrl] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    if (status.data?.public_url !== undefined) {
      setPublicUrl(status.data.public_url ?? "");
    }
    if (status.data?.username_hint) {
      setUsername((prev) => prev || status.data?.username_hint || "");
    }
  }, [status.data]);

  const reloadAll = async () => {
    await Promise.all([status.reload(), sessions.reload()]);
    onChange();
  };

  const setup = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy("setup");
    setError(null);
    try {
      const me = deviceLabel();
      await api.authSetup({
        username: username.trim(),
        password,
        label: me.label,
        kind: me.kind,
        public_url: publicUrl.trim() || undefined,
      });
      setPassword("");
      await reloadAll();
      toast("Direct login enabled", "Sign in remotely with username and password over HTTPS.");
    } catch (err) {
      setError(err);
    } finally {
      setBusy(null);
    }
  };

  const rotate = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy("rotate");
    setError(null);
    try {
      await api.authChangePassword({
        current_password: currentPassword,
        new_password: newPassword,
        revoke_other_sessions: true,
      });
      setCurrentPassword("");
      setNewPassword("");
      await reloadAll();
      toast("Password rotated", "Other login sessions were revoked.");
    } catch (err) {
      setError(err);
    } finally {
      setBusy(null);
    }
  };

  const savePublicUrl = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy("url");
    setError(null);
    try {
      await api.authSetPublicUrl(publicUrl.trim() || null);
      await reloadAll();
      toast(publicUrl.trim() ? "Public HTTPS URL saved" : "Public URL cleared");
    } catch (err) {
      setError(err);
    } finally {
      setBusy(null);
    }
  };

  const signOut = async () => {
    setBusy("logout");
    try {
      await api.authLogout();
    } catch {
      // ignore network error on logout
    }
    localStorage.removeItem("taskmaster.token");
    window.dispatchEvent(new Event("taskmaster-auth"));
    setBusy(null);
  };

  const st = status.data;
  const activeSessions = sessions.data?.sessions ?? [];
  if (!st) return (
    <Card id="direct-auth" icon={<KeyRound size={15} aria-hidden />} title="Remote sign-in">
      {status.error
        ? <Problem error="Couldn’t check remote sign-in." onRetry={status.reload} />
        : <p role="status">Checking sign-in…</p>}
    </Card>
  );

  return (
    <Card
      id="direct-auth"
      icon={<KeyRound size={15} aria-hidden />}
      title="Remote sign-in"
      note="Set an owner password to sign in from another device. Use HTTPS for access over the internet."
    >
      <div className="stack" data-testid="direct-auth-card">
        <div className="row between wrap gap">
          <span className="small">
            Status:{" "}
            <strong>
              {st?.configured ? `Enabled (${st.username_hint ?? "owner"})` : "Not configured"}
            </strong>
            {st?.public_url && (
              <>
                {" "}
                · <span className="mono">{st.public_url}</span>
              </>
            )}
          </span>
          <button type="button" className="ghost small" onClick={() => void signOut()} disabled={busy !== null} data-testid="sign-out-btn">
            <LogOut size={13} aria-hidden /> Sign out
          </button>
        </div>

        {!st?.configured ? (
          <form className="ops-form-grid" onSubmit={(e) => void setup(e)} data-testid="connect-auth-setup">
            <input
              className="mono"
              aria-label="Owner username" autoComplete="username" placeholder="Owner username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              data-testid="connect-auth-username"
            />
            <input
              type="password"
              aria-label="Password, at least 8 characters" autoComplete="new-password" placeholder="Password, at least 8 characters"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              data-testid="connect-auth-password"
            />
            <input
              className="mono ops-span-full"
              aria-label="Public HTTPS URL (optional)" autoComplete="url" placeholder="Public HTTPS URL (optional)"
              value={publicUrl}
              onChange={(e) => setPublicUrl(e.target.value)}
              data-testid="connect-auth-public-url"
            />
            <div className="ops-span-full row end">
              <button
                className="primary small"
                disabled={!username.trim() || password.length < 8 || busy !== null}
                data-testid="connect-auth-save"
              >
                {busy === "setup" ? "Enabling…" : "Enable password login"}
              </button>
            </div>
          </form>
        ) : (
          <>
            <form className="row gap wrap" onSubmit={(e) => void savePublicUrl(e)}>
              <input
                className="grow mono"
                aria-label="Public HTTPS URL" autoComplete="url" placeholder="Public HTTPS URL"
                value={publicUrl}
                onChange={(e) => setPublicUrl(e.target.value)}
                data-testid="connect-auth-public-url"
              />
              <button className="small" disabled={busy !== null} data-testid="connect-public-url-save">
                {busy === "url" ? "Saving…" : "Save public URL"}
              </button>
            </form>
            <details>
              <summary className="small muted">Rotate password & active login sessions ({activeSessions.length})</summary>
              <div className="stack" style={{ marginTop: 10 }}>
                <form className="ops-form-grid" onSubmit={(e) => void rotate(e)}>
                  <input
                    type="password"
                    aria-label="Current password" autoComplete="current-password" placeholder="Current password"
                    value={currentPassword}
                    onChange={(e) => setCurrentPassword(e.target.value)}
                  />
                  <input
                    type="password"
                    aria-label="New password, at least 8 characters" autoComplete="new-password" placeholder="New password, at least 8 characters"
                    value={newPassword}
                    onChange={(e) => setNewPassword(e.target.value)}
                  />
                  <div className="ops-span-full row end">
                    <button className="small" disabled={!currentPassword || newPassword.length < 8 || busy !== null}>
                      {busy === "rotate" ? "Rotating…" : "Rotate password"}
                    </button>
                  </div>
                </form>
                <Problem error={sessions.error && "Couldn’t load sessions."} onRetry={sessions.reload} />
                {activeSessions.length > 0 && (
                  <ul className="plain-list">
                    {activeSessions.map((s) => (
                      <li key={s.id} className="ops-row">
                        <div className="grow">
                          <strong>{s.label}</strong>{" "}
                          <span className="mono small muted">({s.kind}) · {s.username}</span>
                        </div>
                        <button
                          type="button"
                          className="small ghost"
                          aria-label={`Revoke ${s.label}`}
                          onClick={() => void api.authRevokeSession(s.id).then(() => sessions.reload()).catch(() => toast("Couldn’t revoke this session"))}
                        >
                          revoke
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </details>
          </>
        )}
        <Problem error={error && "Couldn’t update remote sign-in. Check your details and try again."} />
      </div>
    </Card>
  );
}

function ChromeExtensionCard({ view }: { view: ConnectView | null }) {
  const ext = useLoad(api.extensionStatus, [], 4000);
  const [offer, setOffer] = useState<PairingOffer | null>(null);
  const [busy, setBusy] = useState(false);
  const [blockedText, setBlockedText] = useState("");
  const [dirtyBlocked, setDirtyBlocked] = useState(false);

  const st = ext.data?.status ?? null;
  const installPath = ext.data?.install_path ?? null;

  useEffect(() => {
    if (st && !dirtyBlocked) {
      setBlockedText(st.config.blocked_domains.join("\n"));
    }
  }, [st, dirtyBlocked]);

  const localLink = useMemo(() => {
    if (!offer) return null;
    const localRoute = offer.links.find((l) => l.kind === "this-computer") ?? offer.links[0];
    if (localRoute) return localRoute.url;
    const base = view?.routes.find((r) => r.kind === "this-computer")?.url ?? window.location.origin + "/";
    return `${base.replace(/\/+$/, "")}/pair#code=${offer.code}`;
  }, [offer, view]);

  const generatePair = async () => {
    setBusy(true);
    try {
      const created = await api.createPairing({ label: "Chrome Extension", kind: "browser", ttl_secs: 600 });
      setOffer(created);
    } catch {
      toast("Couldn’t create a Chrome extension pairing code");
    } finally {
      setBusy(false);
    }
  };

  const togglePaused = async () => {
    if (!st) return;
    setBusy(true);
    try {
      await api.extensionConfig({ paused: !st.paused });
      await ext.reload();
      toast(st.paused ? "Chrome extension resumed" : "Chrome extension paused", undefined, 2000);
    } catch {
      toast("Couldn’t update Chrome extension pause state");
    } finally {
      setBusy(false);
    }
  };

  const toggleConfirm = async () => {
    if (!st) return;
    setBusy(true);
    try {
      await api.extensionConfig({ confirm_sensitive_actions: !st.config.confirm_sensitive_actions });
      await ext.reload();
    } catch {
      toast("Couldn’t update confirmation rule");
    } finally {
      setBusy(false);
    }
  };

  const saveBlocked = async () => {
    setBusy(true);
    try {
      const blocked_domains = blockedText
        .split(/\r?\n|,/)
        .map((s) => s.trim())
        .filter(Boolean);
      await api.extensionConfig({ blocked_domains });
      setDirtyBlocked(false);
      await ext.reload();
      toast("Blocked domains saved", undefined, 2000);
    } catch {
      toast("Couldn’t save blocked domains");
    } finally {
      setBusy(false);
    }
  };

  const statusLine = !st
    ? "Checking…"
    : st.connected
      ? st.paused
        ? `Paused · ${st.tab_count} ${st.tab_count === 1 ? "tab" : "tabs"}`
        : `Connected · ${st.browser_name ?? "Chrome"} · ${st.tab_count} ${st.tab_count === 1 ? "tab" : "tabs"}`
      : "Not connected";

  return (
    <Card
      id="chrome-extension"
      icon={<Globe size={16} strokeWidth={1.7} aria-hidden />}
      title="Chrome extension"
      note="Let bots inspect and act in your signed-in Chrome tabs with approval gates for sensitive actions."
    >
      <div className="stack" data-testid="connect-chrome-extension">
        <div className="row gap wrap" style={{ alignItems: "center", justifyContent: "space-between" }}>
          <span className="small" data-testid="chrome-extension-status">{statusLine}</span>
          <div className="row gap">
            {st?.connected && (
              <button
                type="button"
                className="small ghost"
                disabled={busy}
                onClick={() => void togglePaused()}
                data-testid="chrome-extension-pause"
              >
                {st.paused ? "Resume control" : "Pause control"}
              </button>
            )}
            <button
              type="button"
              className="small"
              disabled={busy}
              onClick={() => void generatePair()}
              data-testid="chrome-extension-pair"
            >
              {offer ? "New pairing link" : "Create pairing link"}
            </button>
          </div>
        </div>

        {installPath && (
          <div className="row gap wrap" style={{ alignItems: "center" }}>
            <span className="small muted">Load unpacked in chrome://extensions:</span>
            <code className="small mono grow" style={{ wordBreak: "break-all" }}>{installPath}</code>
            <CopyButton text={installPath} what="Extension folder path" testId="chrome-extension-copy-path" />
          </div>
        )}

        {localLink && offer && (
          <div className="stack" style={{ paddingTop: 6, borderTop: "1px solid var(--line)" }}>
            <span className="small muted">Paste this one-time pairing link or code into the Taskmaster Chrome popup:</span>
            <div className="row gap wrap" style={{ alignItems: "center" }}>
              <code className="small mono grow" style={{ wordBreak: "break-all" }} data-testid="chrome-extension-pair-link">
                {localLink}
              </code>
              <CopyButton text={localLink} what="Extension pairing link" testId="chrome-extension-copy-link" />
              <CopyButton text={offer.code} what="Extension pairing code" testId="chrome-extension-copy-code" />
            </div>
          </div>
        )}

        {st?.connected && st.tabs.length > 0 && (
          <details>
            <summary className="small muted">Open Chrome tabs ({st.tabs.length})</summary>
            <ul className="plain-list" style={{ marginTop: 6 }}>
              {st.tabs.slice(0, 12).map((tab) => (
                <li key={tab.id} className="ops-row">
                  <span className={tab.active ? "small" : "small muted"} style={{ fontWeight: tab.active ? 600 : 400 }}>
                    {tab.title || tab.url}
                  </span>
                </li>
              ))}
            </ul>
          </details>
        )}

        {st && (
          <details>
            <summary className="small muted">Safety rules &amp; blocked domains</summary>
            <div className="stack" style={{ marginTop: 8 }}>
              <label className="row gap small" style={{ alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={st.config.confirm_sensitive_actions}
                  disabled={busy}
                  onChange={() => void toggleConfirm()}
                />
                <span>Ask for approval before checkout, send, publish, or delete actions</span>
              </label>
              <textarea
                rows={3}
                className="mono small"
                aria-label="Blocked domains"
                placeholder="One domain per line, e.g. bank.example.com"
                value={blockedText}
                onChange={(e) => {
                  setBlockedText(e.target.value);
                  setDirtyBlocked(true);
                }}
              />
              <div className="row end">
                <button type="button" className="small ghost" disabled={busy || !dirtyBlocked} onClick={() => void saveBlocked()}>
                  Save blocked domains
                </button>
              </div>
            </div>
          </details>
        )}
      </div>
    </Card>
  );
}

function T3CodeCard() {
  const status = useLoad(api.t3CodeStatus, []);
  const [endpoint, setEndpoint] = useState("http://127.0.0.1:3773/mcp");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);

  const info = status.data?.t3_code;
  const [phoneUrl, setPhoneUrl] = useState<string>();
  const phoneOrigin = import.meta.env.VITE_TASKMASTER_PHONE_ORIGIN as string | undefined;
  async function savePhone(url: string) {
    setBusy(true);
    setFailure("");
    try {
      await api.configureT3Phone(url.trim(), phoneOrigin || "");
      await status.reload();
      setPhoneUrl(undefined);
      toast(url.trim() ? "Phone sign-in enabled" : "Phone sign-in disabled");
    } catch (e) {
      setFailure(e instanceof Error ? e.message : "Could not save phone settings.");
    } finally {
      setBusy(false);
    }
  }
  const [login, setLogin] = useState("");
  const [failure, setFailure] = useState("");
  const [attempt, setAttempt] = useState("");
  const reload = status.reload;
  useEffect(() => {
    if (!attempt) return;
    let stopped = false;
    // One outstanding wait per active login, independent of the number of MCP tools.
    async function watch() {
      while (!stopped) {
        const { state } = await api.waitForT3Login(attempt);
        if (stopped) return;
        if (state === "pending") continue;
        setAttempt("");
        setLogin("");
        if (state === "connected") {
          setToken("");
          await reload();
          toast("T3 Code connected");
        } else {
          setFailure(state === "cancelled" ? "Sign-in cancelled. Connect again when you’re ready."
            : state === "expired" ? "Sign-in expired. Connect again to get a new link."
            : "T3 Code could not verify access. Check that MCP is enabled and try again.");
        }
        return;
      }
    }
    void watch().catch(() => {
      if (stopped) return;
      setAttempt("");
      setFailure("Lost contact with Taskmaster. Select Sync after approval to check access.");
    });
    return () => { stopped = true; };
  }, [attempt, reload]);

  async function signIn() {
    setBusy(true);
    setFailure("");
    try {
      setAttempt("");
      setLogin("");
      const result = await api.signInLocalT3(isDesktop());
      const url = new URL(result.authorize_url);
      if (url.origin !== "http://127.0.0.1:3773" || url.pathname !== "/oauth/mcp/authorize") {
        throw new Error("Unexpected authorization URL");
      }
      setLogin(url.href);
      setAttempt(result.login_id ?? "");
      if (!result.opened) window.open(url.href, "_blank", "noopener,noreferrer");
    } catch {
      setFailure("Open T3 Code on this computer and try again.");
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => {
    if (info?.endpoint) setEndpoint(info.endpoint);
  }, [info?.endpoint]);

  const save = async () => {
    setBusy(true);
    try {
      await api.connectT3Code({
        endpoint: endpoint.trim() || undefined,
        authorization: token.trim() || undefined,
      });
      setToken("");
      setFailure("");
      setLogin("");
      await status.reload();
      toast("T3 Code MCP saved");
    } catch (e) {
      setFailure(e instanceof Error ? e.message : "Reconnect to T3 Code.");
      await status.reload();
      toast("Could not verify the T3 Code connection", e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const sync = async () => {
    setBusy(true);
    try {
      await api.syncT3Code();
      setFailure("");
      setLogin("");
      await status.reload();
      toast("T3 Code MCP synced");
    } catch (e) {
      setFailure(e instanceof Error ? e.message : "Reconnect to T3 Code.");
      await status.reload();
      toast("Could not sync T3 Code MCP", e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const issue = failure || (!login && info?.connection_error);
  const local = isDesktop() || ["localhost", "127.0.0.1", "[::1]"].includes(window.location.hostname);
  const rejected = issue && issue.includes("not authorized (401)");
  const count = info?.discovered_tools.length ?? 0;
  const connected = !issue && !login && !!info?.mcp_reachable && count > 0;
  const label = login ? "Waiting for approval" : issue ? "Reconnect" : status.error ? "Unavailable"
    : !info ? "Checking…" : !info.mcp_reachable ? "Offline" : connected
      ? `Connected · ${count} ${count === 1 ? "tool" : "tools"}` : "Needs sync";

  return (
    <section id="t3-code" className="t3-panel" aria-labelledby="t3-heading" tabIndex={-1}>
      <div className="t3-heading">
        <span className="t3-mark" aria-hidden>T3</span>
        <div>
          <h2 id="t3-heading">T3 Code MCP</h2>
          <span role="status" className="t3-state">{connected && <Check size={14} aria-hidden />}{label}</span>
        </div>
      </div>
      <p>{login ? "Approve access in T3 Code on this computer. " + (attempt ? "This page updates automatically." : "Then select Sync.")
        : connected ? "Ask a coding bot to “Open T3” or send a task to a thread. No screen control needed."
        : !local ? "Start sign-in on the computer running Taskmaster, or use Connect T3 Code in your paired phone’s Inbox."
        : "Open T3 Code on this computer, then connect to let coding bots work directly with your threads."}</p>
      {issue && <p role="alert">{rejected ? "T3 Code rejected the saved token. Sign in again to restore access." : issue}</p>}
      <div className="t3-actions">
        {connected ? <a className="t3-action" href="/bots">Open Bots</a>
          : login ? <a className="t3-action" href={login} target="_blank" rel="noreferrer">Authorize in T3 Code <ExternalLink size={14} aria-hidden /></a>
          : !local ? null : <button className="t3-action" type="button" disabled={busy} onClick={() => void signIn()}>
              Connect local T3 Code <ExternalLink size={14} aria-hidden />
            </button>}
        {attempt ? <button type="button" className="ghost" disabled={busy} onClick={() => void signIn()}>Restart sign-in</button>
          : <button type="button" className="ghost" disabled={busy} onClick={() => void sync()}>
              <RefreshCw size={14} aria-hidden /> Sync
            </button>}
      </div>
      <div className="t3-options">
        {(phoneOrigin || info?.phone_login) && (
          <details>
            <summary>Phone sign-in · {info?.phone_login ? "Enabled" : "Off"}</summary>
            <div className="stack" style={{ gap: 8 }}>
              <p className="small muted">Paste this computer’s HTTPS MCP URL from T3 Connect. Paired phones can start sign-in from Inbox at {phoneOrigin || info?.phone_login?.phone_origin}.</p>
              <input type="url" aria-label="T3 Connect MCP URL" placeholder="https://…/mcp"
                value={phoneUrl ?? info?.phone_login?.mcp_url ?? ""} onChange={(e) => setPhoneUrl(e.target.value)} />
              <div className="row gap wrap">
                <button type="button" className="small" disabled={busy || !phoneOrigin || !phoneUrl?.trim()}
                  onClick={() => void savePhone(phoneUrl || "")}>Save phone sign-in</button>
                {info?.phone_login && <button type="button" className="small ghost" disabled={busy}
                  onClick={() => void savePhone("")}>Disable</button>}
              </div>
            </div>
          </details>
        )}
        <details>
          <summary>Advanced connection</summary>
          <p className="small muted">For a custom MCP server, enter a local or HTTPS address and its token.</p>
          <div className="connect-form">
            <label className="connect-field">
              Endpoint
              <input
                type="text"
                aria-label="T3 Code MCP endpoint"
                value={endpoint}
                onChange={(e) => setEndpoint(e.target.value)}
                placeholder="http://127.0.0.1:3773/mcp"
              />
            </label>
            <label className="connect-field">
              Bearer token
              <input
                type="password"
                aria-label="T3 Code MCP bearer token"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder={info?.configured ? "Paste new token to refresh after T3 restart…" : "T3 Code MCP token"}
              />
            </label>
            <button type="button" className="small" disabled={busy || !!attempt} onClick={() => void save()}>
              Save
            </button>
          </div>
        </details>
      </div>
    </section>
  );
}

export function Connect() {
  const view = useLoad(api.connect, []);
  const devices = useLoad(api.devices, [], 5000);
  // The palette can jump between sections without remounting Devices.
  const ready = !!view.data;
  useEffect(() => {
    if (!ready) return;
    const showSection = () => {
      if (window.location.pathname !== "/connect") return;
      const id = window.location.hash.slice(1);
      if (!id) return;
      const section = document.getElementById(id);
      if (!section?.matches(".device-sections > section")) return;
      revealDeviceSection(section);
    };
    showSection();
    window.addEventListener("popstate", showSection);
    window.addEventListener("hashchange", showSection);
    return () => {
      window.removeEventListener("popstate", showSection);
      window.removeEventListener("hashchange", showSection);
    };
  }, [ready]);
  const jumpTo = (event: React.MouseEvent<HTMLAnchorElement>) => {
    const href = event.currentTarget.getAttribute("href") ?? "";
    if (!href.startsWith("#")) return;
    event.preventDefault();
    const id = href.slice(1);
    const section = document.getElementById(id);
    if (!section?.matches(".device-sections > section")) return;
    const next = `${window.location.pathname}${window.location.search}#${id}`;
    if (`#${id}` !== window.location.hash) window.history.pushState(null, "", next);
    revealDeviceSection(section);
  };
  const reload = () => {
    void view.reload();
    void devices.reload();
  };
  return (
    <div className="page connect-page">
      <header className="page-head">
        <div className="grow">
          <h1>Devices</h1>
        </div>
        <nav className="connect-jump" aria-label="Device sections">
          <a href="#t3-code" onClick={jumpTo}>T3 Code</a>
          <a href="#pair" onClick={jumpTo}>Pair</a>
          <a href="#devices" onClick={jumpTo}>Signed in</a>
          <a href="#transfer" onClick={jumpTo}>Transfer</a>
          <a href="#chrome-extension" onClick={jumpTo}>Chrome</a>
          <a href="#cloud-supabase" onClick={jumpTo}>Cloud relay</a>
        </nav>
      </header>
      <Problem error={view.error && "Couldn’t load network access."} onRetry={view.reload} />
      {view.loading && !view.data && <p role="status">Checking network access…</p>}
      <Reach view={view.data} onChange={() => view.reload()} />
      <div className="device-sections">
        <PairCard view={view.data} devices={devices.data} onChange={reload} />
        <T3CodeCard />
        <DevicesCard devices={devices.data} error={devices.error} onChange={reload} />
        <ProjectTransfer />
        <ChromeExtensionCard view={view.data} />
        <DirectLoginCard onChange={reload} />
        <SupabaseCard routes={view.data?.routes} />
        <MachinesCard />
        <AgentsCard view={view.data} devices={devices.data} onChange={reload} />
      </div>
    </div>
  );
}
