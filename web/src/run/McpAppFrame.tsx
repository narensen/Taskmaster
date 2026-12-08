// Sandboxed MCP Apps (`io.modelcontextprotocol/ui`, `ui://`) iframe renderer and
// interactive Form/URL Elicitation resolver for Taskmaster Studio.

import { useEffect, useMemo, useRef, useState } from "react";
import { AppWindow, Check, ExternalLink, ShieldAlert, X } from "lucide-react";
import { api, type PendingElicitation } from "../api";
import { toast } from "../overlay";

function wrapWithCsp(html: string): string {
  const cspMeta =
    `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;">`;
  if (/<head[\s>]/i.test(html)) {
    return html.replace(/<head([\s>][^>]*)?>/i, (m) => `${m}\n${cspMeta}`);
  }
  return `<!doctype html><html><head><meta charset="utf-8">${cspMeta}</head><body>${html}</body></html>`;
}

export function McpAppFrame({
  server,
  resourceUri,
  title,
  toolResult,
  onClose,
  onModelContext,
}: {
  server: string;
  resourceUri: string;
  title?: string;
  toolResult?: unknown;
  onClose?: () => void;
  onModelContext?: (text: string) => void;
}) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [html, setHtml] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setHtml(null);
    setErr(null);
    api
      .readMcpResource(server, resourceUri)
      .then((res) => {
        if (!alive) return;
        const text = res.contents?.find((c) => typeof c.text === "string")?.text;
        if (!text) {
          setErr(`Resource ${resourceUri} returned no HTML content.`);
        } else {
          setHtml(text);
        }
      })
      .catch((e) => {
        if (alive) setErr(e instanceof Error ? e.message : String(e));
      });
    return () => {
      alive = false;
    };
  }, [server, resourceUri]);

  const srcDoc = useMemo(() => (html ? wrapWithCsp(html) : ""), [html]);

  useEffect(() => {
    if (!html) return;
    const onMessage = async (ev: MessageEvent) => {
      const win = iframeRef.current?.contentWindow;
      if (!win || ev.source !== win) return;
      const msg = ev.data as { jsonrpc?: string; id?: unknown; method?: string; params?: Record<string, unknown> } | null;
      if (!msg || msg.jsonrpc !== "2.0" || !msg.method) return;

      if (msg.method === "ui/initialize") {
        win.postMessage(
          {
            jsonrpc: "2.0",
            id: msg.id,
            result: { hostInfo: { name: "taskmaster-studio", version: "2.1.0" }, capabilities: {} },
          },
          "*",
        );
        if (toolResult !== undefined) {
          win.postMessage(
            {
              jsonrpc: "2.0",
              method: "ui/notifications/tool-result",
              params: typeof toolResult === "object" && toolResult !== null ? toolResult : { content: toolResult },
            },
            "*",
          );
        }
      } else if (msg.method === "tools/call" && msg.params) {
        const toolName = String(msg.params.name ?? "");
        const args = (msg.params.arguments as Record<string, unknown> | undefined) ?? {};
        try {
          const out = await api.callMcpTool(server, toolName, args);
          win.postMessage({ jsonrpc: "2.0", id: msg.id, result: out.result }, "*");
        } catch (e) {
          win.postMessage(
            {
              jsonrpc: "2.0",
              id: msg.id,
              error: { code: -32000, message: e instanceof Error ? e.message : String(e) },
            },
            "*",
          );
        }
      } else if (msg.method === "ui/update-model-context" && msg.params) {
        const note = typeof msg.params.text === "string" ? msg.params.text : JSON.stringify(msg.params);
        onModelContext?.(note);
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [html, server, toolResult, onModelContext]);

  return (
    <section className="mcp-app-card" data-testid="mcp-app-frame">
      <div className="row between gap mcp-app-head">
        <div className="row gap">
          <AppWindow size={14} aria-hidden />
          <strong className="mono">{title || server}</strong>
          <span className="studio-pill mono">{resourceUri}</span>
        </div>
        {onClose && (
          <button type="button" className="icon" aria-label="Close MCP App widget" onClick={onClose}>
            <X size={14} />
          </button>
        )}
      </div>
      {err ? (
        <div className="muted small">{err}</div>
      ) : !html ? (
        <div className="muted small">Loading MCP App ({resourceUri})…</div>
      ) : (
        <iframe
          ref={iframeRef}
          className="mcp-app-iframe"
          title={`MCP App: ${title || server}`}
          sandbox="allow-scripts"
          srcDoc={srcDoc}
        />
      )}
    </section>
  );
}

export function ElicitationPanel({
  elicitations,
  onResolved,
}: {
  elicitations: PendingElicitation[];
  onResolved: () => void;
}) {
  const [formState, setFormState] = useState<Record<string, Record<string, string>>>({});
  const [busyId, setBusyId] = useState<string | null>(null);

  if (elicitations.length === 0) return null;

  const submit = async (item: PendingElicitation, action: "accept" | "decline") => {
    setBusyId(item.id);
    try {
      const content = item.mode === "form" && action === "accept" ? formState[item.id] ?? {} : undefined;
      await api.respondMcpElicitation(item.id, action, content);
      toast(action === "accept" ? `Sent input to ${item.server}` : `Declined ${item.server} request`);
      onResolved();
    } catch (e) {
      toast("Could not respond", e instanceof Error ? e.message : String(e));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <section className="elicit-stack" aria-label="MCP input requests" data-testid="mcp-elicitation-panel">
      {elicitations.map((item) => {
        const props = ((item.requestedSchema?.properties as Record<string, { type?: string; description?: string; title?: string }> | undefined) ?? {});
        const keys = Object.keys(props);
        const targetOrigin = (() => {
          if (!item.url) return "";
          try {
            return new URL(item.url).origin;
          } catch {
            return item.url;
          }
        })();

        return (
          <div key={item.id} className="elicit-card" data-testid={`elicit-${item.id}`}>
            <div className="row between wrap gap">
              <div className="row gap">
                <ShieldAlert size={14} aria-hidden />
                <strong className="mono">{item.server}</strong>
                <span className="studio-pill">{item.mode === "url" ? "URL consent" : "Form input"}</span>
              </div>
            </div>
            <p className="small">{item.message}</p>
            {item.mode === "url" && item.url ? (
              <div className="row gap wrap">
                <span className="mono muted small">Target origin: {targetOrigin}</span>
                <a
                  href={item.url}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="btn ghost small"
                >
                  <ExternalLink size={12} aria-hidden /> Open consent URL
                </a>
              </div>
            ) : (
              keys.length > 0 && (
                <div className="ops-form-grid">
                  {keys.map((k) => (
                    <label key={k} className="workbench-field">
                      <span className="mono small">{props[k]?.title || k}</span>
                      <input
                        className="mono"
                        value={formState[item.id]?.[k] ?? ""}
                        placeholder={props[k]?.description || k}
                        onChange={(e) =>
                          setFormState((prev) => ({
                            ...prev,
                            [item.id]: { ...(prev[item.id] ?? {}), [k]: e.target.value },
                          }))
                        }
                      />
                    </label>
                  ))}
                </div>
              )
            )}
            <div className="row gap">
              <button
                type="button"
                className="primary small"
                disabled={busyId === item.id}
                onClick={() => void submit(item, "accept")}
              >
                <Check size={12} aria-hidden /> {item.mode === "url" ? "Approve & Continue" : "Submit"}
              </button>
              <button
                type="button"
                className="ghost small"
                disabled={busyId === item.id}
                onClick={() => void submit(item, "decline")}
              >
                Decline
              </button>
            </div>
          </div>
        );
      })}
    </section>
  );
}
