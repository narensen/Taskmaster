import { useState, type FormEvent } from "react";
import { api, type McpTransport, type UserMcpServer } from "../api";
import { SelectMenu } from "../components/SelectMenu";
import { toast } from "../overlay";
import { Problem } from "../ui";
import "./CustomConnector.css";

export function CustomConnector({ servers, onSaved }: {
  servers: UserMcpServer[] | null;
  onSaved: () => Promise<unknown>;
}) {
  const [transport, setTransport] = useState<McpTransport>("stdio");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const remote = transport !== "stdio";

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (saving || !servers) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const field = (key: string) => String(data.get(key) ?? "").trim();
    const name = field("name");
    if (!/^[a-zA-Z0-9_-]+$/.test(name)) return setError("Use letters, numbers, hyphens or underscores for the server name.");
    if (servers.some(s => s.name === name)) return setError("A connector already uses this name. Choose another name.");
    if (!field(remote ? "url" : "command")) return setError(remote ? "Enter the server URL." : "Enter a command.");
    const secret_env: Record<string, string> = {};
    const key = field("key");
    if (key || field("secret")) {
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key) || !field("secret")) return setError("Provide both a valid environment variable name and its value.");
      secret_env[key] = String(data.get("secret"));
    }
    let headers: Record<string, string> | undefined;
    if (field("header")) {
      const match = /^([A-Za-z0-9_-]+):\s*(.+)$/.exec(field("header"));
      if (!match) return setError("Enter a header name followed by a colon and its value.");
      // Even custom header names outside the daemon's credential heuristics must be vaulted.
      const ref = "HEADER_" + match[1]!.replaceAll("-", "_").toUpperCase();
      if (key === ref) return setError("Choose a different variable name. This one is reserved for the header.");
      secret_env[ref] = match[2]!;
      headers = { [match[1]!]: "${" + ref + "}" };
    }
    const client_id = field("client");
    if (field("clientSecret") && !client_id) return setError("Enter the OAuth client ID for this client secret.");
    const oauth = client_id || field("authorize") || field("token") ? {
      authorization_url: field("authorize"), token_url: field("token"), client_id, scopes: [],
    } : undefined;
    setSaving(true);
    setError("");
    try {
      await api.upsertMcp({
        name, transport, command: field("command"), args: field("args") ? field("args").split(/\s+/) : [],
        url: field("url") || undefined, headers, oauth, oauth_client_secret: field("clientSecret") || undefined,
        roles: field("roles").split(",").map(role => role.trim()).filter(Boolean),
        secret_env, require_approval: data.has("approval"), lazy: data.has("lazy"), pooled: data.has("pool"),
      });
      form.reset();
      toast("Connector added", name);
      await onSaved();
    } catch {
      setError("Couldn’t save the connector. Check the server details and try again.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <form id="custom-mcp" aria-labelledby="custom-title" onSubmit={submit}>
      <h3 id="custom-title">Custom MCP server</h3>
      <fieldset disabled={saving}>
        <label>Server name<input name="name" placeholder="Server name (e.g. postgres)" required /></label>
        <div>Transport
          <SelectMenu<McpTransport> ariaLabel="MCP transport" testId="mcp-transport-select" value={transport}
            options={[{ value: "stdio", label: "stdio command" }, { value: "http", label: "Streamable HTTP" }, { value: "sse", label: "HTTP + SSE (legacy)" }]}
            onChange={next => { setTransport(next); setError(""); }} />
        </div>
        {remote ? (
          <div className="custom-fields" key={transport}>
            <label>Server URL<input name="url" type="url" required data-testid="mcp-http-url"
              placeholder={transport === "sse" ? "Legacy SSE URL (https://.../sse)" : "Streamable HTTP URL (https://...)"} /></label>
            <label>Vaulted HTTP header<input name="header" type="password" autoComplete="new-password" placeholder="Name: value (optional)" /></label>
            <details>
              <summary>OAuth settings</summary>
              <div className="custom-fields">
                <label>Client ID<input name="client" /></label>
                <label>Client secret<input name="clientSecret" type="password" autoComplete="new-password" /></label>
                <label>Authorization URL<input name="authorize" type="url" /></label>
                <label>Token URL<input name="token" type="url" /></label>
              </div>
            </details>
          </div>
        ) : (
          <>
            <label>Command<input name="command" placeholder="Command (e.g. npx)" required /></label>
            <label>Arguments<input name="args" placeholder="Separate arguments with spaces" /></label>
          </>
        )}
        <div className="custom-fields">
          <label>Secret variable<input name="key" placeholder="Secret env key (optional)" /></label>
          <label>Vaulted value<input name="secret" type="password" autoComplete="new-password" placeholder="Secret env value (vaulted)" /></label>
        </div>
        <label>Roles<input name="roles" defaultValue="worker" placeholder="Roles (worker,mid)" /></label>
        <div className="custom-options">
          <label><input name="approval" type="checkbox" defaultChecked />Require approval before tool calls</label>
          <label><input name="lazy" type="checkbox" />Load tools on demand</label>
          {!remote && <label><input name="pool" type="checkbox" />Reuse the server process</label>}
        </div>
        {!servers && <p className="muted small" role="status">Waiting for the connector list before a new server can be added.</p>}
        <Problem error={error} />
        <button type="submit" className="primary" disabled={!servers}>{saving ? "Saving…" : "Add MCP server"}</button>
      </fieldset>
    </form>
  );
}
