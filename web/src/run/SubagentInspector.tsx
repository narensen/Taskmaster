import { useMemo, useState } from "react";
import { ArrowUpRight, CornerDownLeft, Lock, Paperclip, Send, X } from "lucide-react";
import { api, type FeedbackContextItem, type RunDetail } from "../api";
import { SemanticLink } from "../components/SemanticLink";
import { toast } from "../overlay";
import {
  AgentActivity,
  Since,
  byline,
  formatDuration,
  sanitizeStreamProse,
  statusWord,
  subagentRoute,
} from "./Flow";
import type { Surface } from "./model";

export function canSteerSurfaceDirectly(surface: Surface): boolean {
  if (surface.role === "subagent" || surface.id.startsWith("delegate/")) return false;
  if (surface.writable === false) return false;
  return /^(master|workers|reviewer|verifier|(?:page|unit):[A-Za-z0-9._-]+)$/.test(surface.id);
}

export function extractSurfaceOutput(surface: Surface): string {
  for (let c = surface.calls.length - 1; c >= 0; c--) {
    const call = surface.calls[c];
    if (!call) continue;
    for (let i = call.items.length - 1; i >= 0; i--) {
      const item = call.items[i];
      if (item?.t === "text") {
        const clean = sanitizeStreamProse(item.text);
        if (clean) return clean.slice(0, 1800);
      }
    }
  }
  return surface.summary.headline || surface.statusLine || "";
}

function lineageChain(surface: Surface, allById: Map<string, Surface>): Surface[] {
  const chain: Surface[] = [];
  const seen = new Set<string>();
  let cur: Surface | undefined = surface;
  while (cur && !seen.has(cur.id)) {
    seen.add(cur.id);
    chain.unshift(cur);
    cur = cur.parent ? allById.get(cur.parent) : undefined;
  }
  return chain;
}

export function SubagentInspector({
  runId,
  detail,
  surface,
  allSurfaces,
  onSelectAgent,
  onClose,
  onUseResultInParent,
  onSteered,
}: {
  runId: string;
  detail: RunDetail;
  surface: Surface;
  allSurfaces: Surface[];
  onSelectAgent: (agentId: string) => void;
  onClose: () => void;
  onUseResultInParent: (item: FeedbackContextItem, focusParent?: boolean) => void;
  onSteered?: () => void;
}) {
  const [steerText, setSteerText] = useState("");
  const [steering, setSteering] = useState(false);

  const byId = useMemo(() => {
    const m = new Map<string, Surface>();
    for (const s of allSurfaces) m.set(s.id, s);
    return m;
  }, [allSurfaces]);

  const lineage = useMemo(() => lineageChain(surface, byId), [surface, byId]);
  const children = useMemo(
    () => allSurfaces.filter((s) => s.parent === surface.id),
    [allSurfaces, surface.id],
  );

  const state = statusWord(surface, detail.phase);
  const openCall = surface.calls.length ? surface.calls[surface.calls.length - 1] : undefined;
  const running = openCall && !openCall.end && surface.state === "working" ? openCall : undefined;
  const duration = !running ? formatDuration(surface.summary.latestStart, surface.summary.latestEnd) : null;
  const taskBrief = surface.calls.find((c) => c.brief?.trim())?.brief?.trim();
  const modelLine = byline(surface, detail);
  const directSteer = canSteerSurfaceDirectly(surface);
  const outputExcerpt = useMemo(() => extractSurfaceOutput(surface), [surface]);
  const fullLink = subagentRoute(runId, surface.id);

  const attachResult = (focusParent = false) => {
    onUseResultInParent(
      {
        kind: "subagent",
        agent_id: surface.id,
        label: surface.title,
        excerpt: outputExcerpt || undefined,
        link: fullLink,
      },
      focusParent,
    );
    toast("Attached to parent draft", surface.title, 2200);
  };

  const sendDirectSteer = async () => {
    const text = steerText.trim();
    if (!text || !directSteer || steering) return;
    setSteering(true);
    try {
      await api.addNote(runId, surface.id, text);
      setSteerText("");
      toast("Sent to worker", surface.title, 2200);
      onSteered?.();
    } catch (err) {
      toast("Could not steer worker", err instanceof Error ? err.message : "Try again.");
    } finally {
      setSteering(false);
    }
  };

  return (
    <section
      className="sub-inspector"
      aria-label={`Subagent inspector: ${surface.title}`}
      data-testid="subagent-inspector"
      data-agent-id={surface.id}
    >
      <header className="sub-inspector-head">
        <div className="sub-inspector-title-wrap">
          <div className="sub-inspector-lineage" aria-label="Agent lineage" data-testid="subagent-lineage">
            <SemanticLink
              kind="agent"
              label="Parent run"
              onClick={onClose}
              title="Back to parent chat"
            />
            {lineage.map((node) => (
              <span key={node.id} className="sub-inspector-crumb">
                <span className="muted" aria-hidden="true">/</span>
                {node.id === surface.id ? (
                  <strong className="clip">{node.title}</strong>
                ) : (
                  <SemanticLink
                    kind="agent"
                    label={node.title}
                    failed={node.state === "failed"}
                    to={subagentRoute(runId, node.id)}
                    onClick={() => onSelectAgent(node.id)}
                  />
                )}
              </span>
            ))}
          </div>
          <div className="sub-inspector-meta small muted">
            <span data-testid="subagent-status">{state}</span>
            {running ? (
              <>
                <span aria-hidden="true">·</span>
                <span data-testid="subagent-elapsed">
                  <Since at={running.at} />
                </span>
              </>
            ) : duration ? (
              <>
                <span aria-hidden="true">·</span>
                <span data-testid="subagent-elapsed">{duration}</span>
              </>
            ) : null}
            {modelLine && (
              <>
                <span aria-hidden="true">·</span>
                <span className="mono">{modelLine}</span>
              </>
            )}
            {surface.isolation && (
              <>
                <span aria-hidden="true">·</span>
                <span className="mono">{surface.isolation}</span>
              </>
            )}
            {!directSteer && (
              <>
                <span aria-hidden="true">·</span>
                <span className="sub-inspector-ro" data-testid="subagent-readonly-label">
                  <Lock size={11} aria-hidden /> Read-only (provider-native)
                </span>
              </>
            )}
          </div>
        </div>
        <div className="sub-inspector-head-actions">
          <SemanticLink
            kind="agent"
            label="Open full view"
            to={fullLink}
            testId="subagent-open-full"
            title="Open this agent on its own page"
          >
            <ArrowUpRight size={12} aria-hidden />
          </SemanticLink>
          <button
            type="button"
            className="icon"
            aria-label="Close agent inspector"
            data-testid="subagent-inspector-close"
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>
      </header>

      <div className="sub-inspector-actions-bar">
        <button
          type="button"
          className="ghost small"
          data-testid="subagent-use-result"
          onClick={() => attachResult(false)}
        >
          <Paperclip size={12} aria-hidden /> Use result in parent
        </button>
        {!directSteer && (
          <button
            type="button"
            className="ghost small"
            data-testid="subagent-route-via-parent"
            onClick={() => attachResult(true)}
          >
            <CornerDownLeft size={12} aria-hidden /> Route feedback via parent
          </button>
        )}
      </div>

      {taskBrief && (
        <div className="sub-inspector-section" data-testid="subagent-task">
          <div className="sub-inspector-kicker">Task</div>
          <p className="small">{taskBrief}</p>
        </div>
      )}

      {surface.summary.headline && (
        <div className="sub-inspector-section" data-testid="subagent-last-activity">
          <div className="sub-inspector-kicker">Last activity</div>
          <p className="small">{surface.summary.headline}</p>
        </div>
      )}

      {children.length > 0 && (
        <div className="sub-inspector-section" data-testid="subagent-children">
          <div className="sub-inspector-kicker">Child agents ({children.length})</div>
          <div className="sub-inspector-children-list">
            {children.map((child) => (
              <SemanticLink
                key={child.id}
                kind="agent"
                label={child.title}
                meta={statusWord(child, detail.phase)}
                failed={child.state === "failed"}
                to={subagentRoute(runId, child.id)}
                onClick={() => onSelectAgent(child.id)}
              />
            ))}
          </div>
        </div>
      )}

      {directSteer ? (
        <form
          className="sub-inspector-steer"
          data-testid="subagent-direct-steer"
          onSubmit={(e) => {
            e.preventDefault();
            void sendDirectSteer();
          }}
        >
          <input
            type="text"
            value={steerText}
            onChange={(e) => setSteerText(e.target.value)}
            placeholder={`Steer ${surface.title} directly…`}
            aria-label={`Steer ${surface.title}`}
            disabled={steering}
          />
          <button type="submit" className="primary small" disabled={!steerText.trim() || steering}>
            <Send size={12} aria-hidden /> Send
          </button>
        </form>
      ) : (
        <p className="sub-inspector-ro-note muted small" data-testid="subagent-readonly-note">
          This agent is provider-native and read-only. Use “Use result in parent” or “Route feedback via parent” to steer through the parent chat.
        </p>
      )}

      <div className="sub-inspector-body">
        <AgentActivity runId={runId} surface={surface} force={true} />
      </div>
    </section>
  );
}
