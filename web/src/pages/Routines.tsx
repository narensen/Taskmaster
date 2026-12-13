import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Problem } from "../ui";
import { Play, RefreshCw, Trash2 } from "lucide-react";
import { api } from "../api";
import { ComputerRoutinesPanel } from "../components/ComputerRoutinesPanel";
import { confirmDialog, toast } from "../overlay";
import { Link, navigate, useSearch } from "../router";
import { SchedulesSection } from "../settings/OpsPanels";

const SECTIONS = {
  computer: "Tasks and watches",
  code: "Project schedules",
  workflows: "Workflows",
  macros: "Saved macros",
};

export function Routines() {
  const requested = new URLSearchParams(useSearch()).get("tab");
  const tab = requested && Object.hasOwn(SECTIONS, requested) ? requested : "computer";
  const workflowList = useQuery({ queryKey: ["workflows"], queryFn: api.workflows, enabled: tab === "workflows", retry: false });
  const { workflows = [], logs: wfLogs = [] } = workflowList.data ?? {};
  const [saving, setSaving] = useState(false);
  const [running, setRunning] = useState<string>();
  const [wfName, setWfName] = useState("");
  const [wfTrigger, setWfTrigger] = useState<"manual" | "webhook">("manual");
  const [wfStepKind, setWfStepKind] = useState<"run" | "shell" | "notify">("shell");
  const [wfStepCmd, setWfStepCmd] = useState("");
  const [wfSecret, setWfSecret] = useState("");
  const macroList = useQuery({ queryKey: ["computer-macros"], queryFn: api.computerMacros, enabled: tab === "macros", retry: false });
  const macros = macroList.data ?? [];
  const [runningMacro, setRunningMacro] = useState<string | null>(null);

  const runMacro = async (name: string) => {
    setRunningMacro(name);
    try {
      await api.runComputerMacro(name);
      toast("Macro completed", name);
    } catch {
      toast("Couldn’t run the macro. Check computer access and try again.");
    } finally {
      setRunningMacro(null);
    }
  };

  return (
    <div className="page routines-page" data-testid="routines-page">
      <header className="page-head">
        <div>
          <h1>Routines</h1>
          <p className="page-lede">Schedule work or have a bot watch feeds and draft replies for review.</p>
        </div>
      </header>

      <nav aria-label="Routine sections" className="routine-sections">
        {Object.entries(SECTIONS).map(([key, title]) => (
          <Link key={key} to={key === "computer" ? "/routines" : "/routines?tab=" + key}
            aria-current={tab === key ? "page" : undefined}>{title}</Link>
        ))}
        <select aria-label="Routine section" value={tab}
          onChange={e => navigate(e.target.value === "computer" ? "/routines" : "/routines?tab=" + e.target.value)}>
          {Object.entries(SECTIONS).map(([key, title]) => <option key={key} value={key}>{title}</option>)}
        </select>
      </nav>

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
            className="workflow-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (saving || !wfName.trim() || !wfStepCmd.trim()) return;
              setSaving(true);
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
                  void workflowList.refetch();
                  setWfName("");
                  setWfStepCmd("");
                  setWfSecret("");
                  toast("Saved workflow", r.workflow.name);
                })
                .catch(() => toast("Couldn’t save the workflow. Your changes are still here."))
                .finally(() => setSaving(false));
            }}
          >
            <label>Name
              <input aria-label="Workflow name" placeholder="Workflow name" value={wfName} onChange={e => setWfName(e.target.value)} />
            </label>
            <div className="comp-routine-inputs">
              <label>Trigger
                <select value={wfTrigger} onChange={e => setWfTrigger(e.target.value as "manual" | "webhook")}>
                  <option value="manual">Manual</option>
                  <option value="webhook">Signed webhook</option>
                </select>
              </label>
              <label>Action
                <select value={wfStepKind} onChange={e => setWfStepKind(e.target.value as "run" | "shell" | "notify")}>
                  <option value="shell">Shell command</option>
                  <option value="run">Start a run</option>
                  <option value="notify">Send a notification</option>
                </select>
              </label>
            </div>
            {wfTrigger === "webhook" && (
              <label>Webhook secret
                <input type="password" placeholder="Saved in the keychain" value={wfSecret} onChange={e => setWfSecret(e.target.value)} />
              </label>
            )}
            <label>{wfStepKind === "run" ? "Prompt" : wfStepKind === "shell" ? "Command" : "Message"}
              <textarea rows={2} placeholder={wfStepKind === "run" ? "Prompt for launched run…" : "Command or notification message…"}
                value={wfStepCmd} onChange={e => setWfStepCmd(e.target.value)} />
            </label>
            <button type="submit" className="primary" disabled={saving || !wfName.trim() || !wfStepCmd.trim()}>
              {saving ? "Saving…" : "Save workflow"}
            </button>
          </form>

          {workflowList.isPending && <p role="status">Loading workflows…</p>}
          <Problem error={workflowList.error && "Couldn’t load workflows."} onRetry={() => void workflowList.refetch()} />
          {workflowList.isSuccess && !workflows.length && <p className="muted">No saved workflows yet.</p>}
          {workflows.map((wf) => (
            <div key={wf.id} className="comp-routine-card stack" style={{ gap: 6 }}>
              <div className="row between gap wrap">
                <div className="row gap">
                  <strong>{wf.name}</strong>
                  <span className="muted small">{wf.trigger}</span>
                  <span className="small muted mono">{wf.run_count} runs{wf.last_status ? ` · ${wf.last_status}` : ""}</span>
                </div>
                <div className="row gap">
                  <button
                    type="button"
                    className="small"
                    disabled={!!running}
                    onClick={async () => {
                      setRunning(wf.id);
                      try {
                        const { execution } = await api.triggerWorkflow(wf.id);
                        toast(execution.ok ? "Workflow finished" : "Workflow failed");
                        await workflowList.refetch();
                      } catch {
                        toast("Couldn’t confirm the run. Check recent executions before retrying.");
                      } finally {
                        setRunning(undefined);
                      }
                    }}
                  >
                    <Play size={11} /> Trigger
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={running === wf.id}
                    aria-label={`Delete ${wf.name}`}
                    onClick={async () => {
                      if (!await confirmDialog({ title: "Delete " + wf.name + "?", body: "This removes the workflow and stops its triggers.", confirmLabel: "Delete", danger: true })) return;
                      await api.deleteWorkflow(wf.id).then(() => workflowList.refetch(), () => toast("Couldn’t delete the workflow"));
                    }}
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
            <span className="small muted">Run a recorded sequence or use it in a routine.</span>
            <button type="button" className="ghost small" disabled={macroList.isFetching} onClick={() => void macroList.refetch()}>
              <RefreshCw size={12} /> {macroList.isFetching ? "Loading…" : "Refresh"}
            </button>
          </div>
          <Problem error={macroList.error && "Couldn’t load saved macros."} onRetry={() => void macroList.refetch()} />
          {!macroList.data ? null : macros.length === 0 ? (
            <div className="comp-drawer-placeholder small muted">
              No macros yet. Ask a bot with computer access to record a sequence.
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
                        onClick={async () => {
                          if (!await confirmDialog({ title: "Delete " + m.name + "?", body: "Routines using this macro will need another recording.", confirmLabel: "Delete", danger: true })) return;
                          await api.removeComputerMacro(m.name).then(() => macroList.refetch(), () => toast("Couldn’t delete the macro"));
                        }}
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

    </div>
  );
}
