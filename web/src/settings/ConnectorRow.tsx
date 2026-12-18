import { useMemo, useState } from "react";
import { ChevronDown, Trash2 } from "lucide-react";
import type { UseQueryResult } from "@tanstack/react-query";
import { api, type Bot, type BotsListResponse, type UserMcpServer } from "../api";
import { confirmDialog } from "../overlay";
import { McpAppFrame } from "../run/McpAppFrame";
import { Problem } from "../ui";

type Probe = Awaited<ReturnType<typeof api.probeMcp>>;
type Props = {
  server: UserMcpServer;
  names: string[];
  bots: UseQueryResult<BotsListResponse>;
  refresh: () => Promise<void>;
};

export function ConnectorRow({ server, names, bots, refresh }: Props) {
  const { name } = server;
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [check, setCheck] = useState<Probe>();
  const [widget, setWidget] = useState<{ uri: string; title: string }>();
  const [signIn, setSignIn] = useState("");
  const classes = useMemo(() => new Map(check?.classes?.map(c => [c.tool, c.class])), [check]);
  const status = !server.enabled ? "disabled" : busy === "check" ? "checking…" :
    check?.rug_pull_changed ? "tools changed" : server.health ?? "not checked";

  async function run(key: string, message: string, task: () => Promise<void>) {
    if (busy) return;
    setBusy(key);
    setError("");
    try {
      await task();
    } catch {
      setError(message);
    } finally {
      setBusy("");
    }
  }

  function probe() {
    setExpanded(true);
    void run("check", "Couldn’t check tools. Check the connection or sign in and try again.", async () => {
      setCheck(undefined);
      let checked = false;
      try {
        const result = await api.probeMcp(name);
        setCheck(result);
        setSignIn("");
        checked = true;
      } finally {
        try {
          await refresh();
        } catch {
          if (checked) setError("Tools checked, but the connector status didn’t refresh. Check tools again.");
        }
      }
    });
  }

  async function grant(bot: Bot, enabled: boolean) {
    const previous = bot.custom_mcps ?? [];
    const wildcard = previous.includes("*");
    if (wildcard && !await confirmDialog({
      title: "Choose connectors individually?",
      body: bot.name + " will keep the other configured connectors. Future connectors will need your permission.",
      confirmLabel: "Switch to individual access",
    })) return;
    const next = enabled ? [...previous, name] : (wildcard ? names : previous).filter(id => id.toLowerCase() !== name.toLowerCase());
    if (next.length > 24) {
      setError("Choose up to 24 connectors in the bot editor first.");
      return;
    }
    await run("grant", "Couldn’t change bot access. Review the current permissions and try again.", async () => {
      try {
        await api.updateBot(bot.id, { custom_mcps: next, expected_custom_mcps: previous });
        window.dispatchEvent(new Event("taskmaster-bots-changed"));
      } finally {
        await bots.refetch({ throwOnError: true });
      }
    });
  }

  async function remove() {
    if (!await confirmDialog({ title: "Remove " + name + "?", body: "This removes its configuration and saved credentials from this computer.", confirmLabel: "Remove", danger: true })) return;
    await run("remove", "Couldn’t remove this connector. Try again.", async () => {
      await api.removeMcp(name);
      await refresh();
    });
  }

  return (
    <li className="connector-row ops-row">
      <div className="connector-line">
        <button className="ghost connector-name" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          <ChevronDown size={15} aria-hidden /><strong>{name}</strong>
          <span>{server.transport === "sse" ? "SSE" : server.transport === "http" ? "HTTP" : "stdio"}</span>
        </button>
        <span role="status">{status}</span>
        <button type="button" disabled={!!busy || !server.enabled} onClick={probe}>
          {busy === "check" ? "Checking…" : "Check tools"}
        </button>
      </div>
      <div className="connector-meta">
        {server.url || server.command}
        {!!server.secret_env_keys.length && " · vaulted env: " + server.secret_env_keys.join(", ")}
        {server.pinned_schema_hash && " · schema pinned"}
      </div>
      {error && <Problem error={error} />}
      {expanded && <div className="connector-details">
        <div className="row gap wrap">
          {server.transport !== "stdio" && <>
            {(!server.oauth_connected || status === "needs sign-in") &&
              <button disabled={!!busy} onClick={() => void run("login", "Couldn’t start sign-in. Check the service and try again.", async () => {
                const { authorize_url } = await api.startMcpOAuth(name);
                setSignIn(authorize_url);
                window.open(authorize_url, "_blank", "noopener,noreferrer");
              })}>{status === "needs sign-in" ? "Reconnect" : "Sign in"}</button>}
            {server.oauth_connected && <button type="button" disabled={!!busy} onClick={() => void run("logout", "Couldn’t disconnect. Try again.", async () => {
              await api.disconnectMcpOAuth(name);
              setCheck(undefined);
              setSignIn("");
              await refresh();
            })}>Disconnect</button>}
          </>}
          <button className="ghost" disabled={!!busy} onClick={() => void remove()}><Trash2 size={14} aria-hidden />Remove</button>
        </div>
        {signIn && <p><a href={signIn} target="_blank" rel="noopener noreferrer">Finish sign-in</a>, then check tools again.</p>}

        <h3>Bot access</h3>
        {bots.isPending && <p role="status">Loading bots…</p>}
        {bots.error && <Problem error="Couldn’t load bot access." onRetry={() => void bots.refetch()} />}
        {!bots.error && <div className="connector-grants">
          {bots.data?.bots.map(bot => {
            const enabled = bot.custom_mcps?.some(id => id === "*" || id.toLowerCase() === name.toLowerCase()) ?? false;
            return <label key={bot.id}><input type="checkbox" checked={enabled}
              disabled={!!busy || bots.isFetching || (!enabled && !server.enabled)}
              onChange={e => void grant(bot, e.target.checked)} />{bot.name}</label>;
          })}
        </div>}
        {!!server.roles.length && !server.roles.includes("worker") && <p>Bots need the worker role on this connector.</p>}
        {check && <>
          <h3>Tools</h3>
          {check.rug_pull_changed && <p role="alert">Schema changed. Review the new tools before pinning this version.</p>}
          {!check.tools.length ? <p>This connector provides no tools.</p> : <p>Actions become drafts for review. Only mark a tool read-only if it cannot change or send anything.</p>}
          {check.tools.map(tool => {
            const read = classes.get(tool.name) === "read";
            const uri = tool._meta?.ui?.resourceUri;
            return <div className="connector-tool" key={tool.name}>
              <div><strong>{tool.name}</strong><p>{tool.description}</p></div>
              <label>
                <input type="checkbox" checked={read} aria-label={tool.name + " read-only"}
                  disabled={!!busy || !check.schema_hash || check.rug_pull_changed}
                  onChange={() => void run("class", "Couldn’t save this tool’s permissions. Check tools again.", async () => {
                    const { entry } = await api.setMcpToolClass(name, { tool: tool.name, class: read ? "outbound" : "read", schema_hash: check.schema_hash });
                    setCheck({ ...check, classes: [...(check.classes ?? []).filter(c => c.tool !== tool.name), entry] });
                  })} />Read-only
              </label>
              {uri && <button onClick={() => setWidget({ uri, title: name + " · " + tool.name })}>Launch UI</button>}
            </div>;
          })}
          {check.schema_hash && (check.rug_pull_changed || !server.pinned_schema_hash) &&
            <button disabled={!!busy} onClick={() => void run("pin", "Couldn’t pin the schema. Check tools again.", async () => {
              await api.pinMcpSchema(name, check.schema_hash);
              setCheck({ ...check, rug_pull_changed: false });
              await refresh();
            })}>Pin schema</button>}
        </>}
      </div>}
      {widget && <McpAppFrame server={name} resourceUri={widget.uri} title={widget.title} onClose={() => setWidget(undefined)} />}
    </li>
  );
}
