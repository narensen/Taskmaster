import { useCallback, useEffect, useState } from "react";
import { Clock, Play, RefreshCw, Settings as SettingsIcon, Trash2 } from "lucide-react";
import { api, type SavedMacro, type WorkflowDefView, type WorkflowExecutionView } from "../api";
import { ComputerRoutinesPanel } from "../components/ComputerRoutinesPanel";
import { ComputerSettingsPanel } from "../components/ComputerSettingsPanel";
import { toast } from "../overlay";
import { navigate } from "../router";
import { SchedulesSection } from "../settings/OpsPanels";

type RoutinesTab = "computer" | "code" | "workflows" | "macros" | "settings";

export function Routines() {
  const [tab, setTab] = useState<RoutinesTab>(() => {
    const raw = new URLSearchParams(window.location.search).get("tab");
    if (raw === "code" || raw === "workflows" || raw === "macros" || raw === "settings") return raw;
    return "computer";
  });
  const [workflows, setWorkflows] = useState<WorkflowDefView[]>([]);
  const [wfLogs, setWfLogs] = useState<WorkflowExecutionView[]>([]);
  const [wfName, setWfName] = useState("");
  const [wfTrigger, setWfTrigger] = useState<"manual" | "webhook">("manual");
  const [wfStepKind, setWfStepKind] = useState<"run" | "shell" | "notify">("shell");
  const [wfStepCmd, setWfStepCmd] = useState("");
  const [wfSecret, setWfSecret] = useState("");
  const [macros, setMacros] = useState<SavedMacro[]>([]);
  const [loadingMacros, setLoadingMacros] = useState(false);
  const [runningMacro, setRunningMacro] = useState<string | null>(null);

  const loadMacros = useCallback(async () => {
    setLoadingMacros(true);
    try {
      setMacros(await api.computerMacros());
    } catch (err) {
      toast("Could not load macros", err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingMacros(false);
    }
  }, []);

  useEffect(() => {
    if (tab === "macros") {
      void loadMacros();
    } else if (tab === "workflows") {
      void api.workflows().then((res) => {
        setWorkflows(res.workflows);
        setWfLogs(res.logs);
      }).catch(() => null);
    }
  }, [tab, loadMacros]);

  const runMacro = async (name: string) => {
    setRunningMacro(name);
    try {
      await api.runComputerMacro(name);
      toast("Macro completed", name);
    } catch (err) {
      toast("Macro failed", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningMacro(null);
    }
  };

  return (
    <div className="page routines-page" data-testid="routines-page">
      <div className="page-head row between gap wrap">
        <div>
          <h1 className="page-title row gap small">
            <Clock size={18} aria-hidden />
            <span>Routines &amp; Scheduling</span>
          </h1>
          <p className="muted small">
            Manage recurring Computer routines, self-scheduled future tasks, project coding schedules, saved macros, and Computer Settings.
          </p>
        </div>
        <div className="row gap small">
          <button
            type="button"
            className="ghost small"
            onClick={() => navigate("/bots")}
          >
            Back to Bots
          </button>
        </div>
      </div>

      <div className="comp-drawer-tabs" role="tablist" aria-label="Routines management sections">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "computer"}
          className={`comp-drawer-tab ${tab === "computer" ? "is-on" : ""}`}
          onClick={() => setTab("computer")}
        >
          Computer routines
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "code"}
          className={`comp-drawer-tab ${tab === "code" ? "is-on" : ""}`}
          onClick={() => setTab("code")}
        >
          Project schedules
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "workflows"}
          className={`comp-drawer-tab ${tab === "workflows" ? "is-on" : ""}`}
          onClick={() => setTab("workflows")}
        >
          Workflows &amp; Webhooks
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "macros"}
          className={`comp-drawer-tab ${tab === "macros" ? "is-on" : ""}`}
          onClick={() => setTab("macros")}
        >
          Saved macros
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "settings"}
          className={`comp-drawer-tab ${tab === "settings" ? "is-on" : ""}`}
          onClick={() => setTab("settings")}
        >
          <SettingsIcon size={11} style={{ marginRight: 4, verticalAlign: "-1px" }} />
          Computer settings
        </button>
      </div>

      {tab === "computer" && (
        <ComputerRoutinesPanel
          fullPage
          onOpenSession={(sid) => navigate(`/computer?session=${encodeURIComponent(sid)}`)}
        />
      )}

      {tab === "code" && (
        <div className="routines-code-wrap">
          <SchedulesSection />
        </div>
      )}

      {tab === "workflows" && (
        <div className="comp-routines-panel stack" style={{ gap: 12 }} data-testid="routines-workflows-panel">
          <form
            className="card stack"
            style={{ gap: 8 }}
            onSubmit={(e) => {
              e.preventDefault();
              if (!wfName.trim() || !wfStepCmd.trim()) return;
              void api
                .upsertWorkflow({
                  name: wfName.trim(),
                  trigger: wfTrigger,
                  enabled: true,
                  webhook_secret: wfTrigger === "webhook" ? wfSecret.trim() || undefined : undefined,
                  steps: [
                    {
                      id: "step-1",
                      name: wfName.trim(),
                      kind: wfStepKind,
                      command_or_prompt: wfStepCmd.trim(),
                      auto_approve: false,
                    },
                  ],
                })
                .then((r) => {
                  setWorkflows(r.workflows);
                  setWfName("");
                  setWfStepCmd("");
                  setWfSecret("");
                  toast("Saved workflow", r.workflow.name);
                })
                .catch((err) => toast("Workflow error", String(err)));
            }}
          >
            <strong className="small">Create Custom Workflow</strong>
            <div className="row gap wrap">
              <input placeholder="Workflow name" value={wfName} onChange={(e) => setWfName(e.target.value)} style={{ flex: 1, minWidth: 160 }} />
              <select aria-label="Trigger" value={wfTrigger} onChange={(e) => setWfTrigger(e.target.value as "manual" | "webhook")}>
                <option value="manual">Manual trigger</option>
                <option value="webhook">HMAC Webhook POST</option>
              </select>
              <select aria-label="Step kind" value={wfStepKind} onChange={(e) => setWfStepKind(e.target.value as "run" | "shell" | "notify")}>
                <option value="shell">Shell command</option>
                <option value="run">Launch agent run</option>
                <option value="notify">Push notification</option>
              </select>
            </div>
            {wfTrigger === "webhook" && (
              <input
                type="password"
                placeholder="Webhook HMAC secret (stored in keychain)"
                value={wfSecret}
                onChange={(e) => setWfSecret(e.target.value)}
              />
            )}
            <div className="row gap">
              <input
                placeholder={wfStepKind === "run" ? "Prompt for launched run…" : "Command or notification message…"}
                value={wfStepCmd}
                onChange={(e) => setWfStepCmd(e.target.value)}
                style={{ flex: 1 }}
              />
              <button type="submit" className="btn small" disabled={!wfName.trim() || !wfStepCmd.trim()}>
                Save workflow
              </button>
            </div>
          </form>

          {workflows.map((wf) => (
            <div key={wf.id} className="comp-routine-card stack" style={{ gap: 6 }}>
              <div className="row between gap wrap">
                <div className="row gap">
                  <strong>{wf.name}</strong>
                  <span className="badge quiet">{wf.trigger}</span>
                  <span className="small muted mono">{wf.run_count} runs{wf.last_status ? ` · ${wf.last_status}` : ""}</span>
                </div>
                <div className="row gap">
                  <button
                    type="button"
                    className="small"
                    onClick={() =>
                      void api
                        .triggerWorkflow(wf.id)
                        .then((r) => {
                          setWfLogs((prev) => [r.execution, ...prev]);
                          toast(r.execution.ok ? "Workflow finished" : "Workflow failed");
                        })
                        .catch((err) => toast("Trigger failed", String(err)))
                    }
                  >
                    <Play size={11} /> Trigger
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() =>
                      void api
                        .deleteWorkflow(wf.id)
                        .then(() => setWorkflows((prev) => prev.filter((x) => x.id !== wf.id)))
                    }
                  >
                    <Trash2 size={11} />
                  </button>
                </div>
              </div>
              {wf.trigger === "webhook" && (
                <div className="small muted mono">POST /api/workflows/{wf.id}/webhook (X-Hub-Signature-256)</div>
              )}
              {wf.steps.map((s) => (
                <div key={s.id} className="small muted mono">[{s.kind}] {s.command_or_prompt}</div>
              ))}
            </div>
          ))}

          {wfLogs.length > 0 && (
            <div className="card stack" style={{ gap: 4 }}>
              <strong className="small">Recent Executions ({wfLogs.length})</strong>
              {wfLogs.slice(0, 8).map((l) => (
                <div key={l.id} className="small muted mono">
                  {l.started_at} · {l.workflow_id} · {l.trigger} · {l.ok ? "ok" : "failed"}
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {tab === "macros" && (
        <div className="comp-routines-panel" data-testid="routines-macros-panel">
          <div className="comp-logs-bar">
            <span className="small muted">Saved `computer_macro` automations usable standalone or attached to routines.</span>
            <button type="button" className="ghost small" disabled={loadingMacros} onClick={() => void loadMacros()}>
              <RefreshCw size={12} /> {loadingMacros ? "Loading…" : "Refresh"}
            </button>
          </div>
          {macros.length === 0 ? (
            <div className="comp-drawer-placeholder small muted">
              No saved macros yet. Ask Computer in chat to record a reusable workflow (`computer_macro`).
            </div>
          ) : (
            <div className="comp-logs-list">
              {macros.map((m) => (
                <div key={m.name} className="comp-routine-card">
                  <div className="row between gap small">
                    <div className="row gap small">
                      <strong>{m.name}</strong>
                      <span className="comp-log-tag mono">{m.kind}</span>
                      <span className="comp-log-tag mono muted">{m.steps} steps</span>
                    </div>
                    <div className="row gap small">
                      <button
                        type="button"
                        className="ghost small"
                        disabled={runningMacro === m.name}
                        onClick={() => void runMacro(m.name)}
                      >
                        <Play size={11} /> {runningMacro === m.name ? "Running…" : "Run"}
                      </button>
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => void api.removeComputerMacro(m.name).then(() => loadMacros())}
                        aria-label={`Delete macro ${m.name}`}
                      >
                        <Trash2 size={11} />
                      </button>
                    </div>
                  </div>
                  {m.description && <div className="small muted">{m.description}</div>}
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {tab === "settings" && <ComputerSettingsPanel />}
    </div>
  );
}
