import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Problem } from "../ui";
import { ArrowDown, ArrowUp, Pencil, Play, Plus, RefreshCw, Trash2 } from "lucide-react";
import { api, type WorkflowDefView, type WorkflowStepView } from "../api";
import { ComputerRoutinesPanel } from "../components/ComputerRoutinesPanel";
import { SemanticLink } from "../components/SemanticLink";
import { confirmDialog, toast } from "../overlay";
import { Link, navigate, useSearch } from "../router";
import { SchedulesSection } from "../settings/OpsPanels";

type WorkflowTrigger = "manual" | "webhook" | "run_done" | "pr_opened" | "schedule";

function emptyStep(index: number, kind: "run" | "shell" | "notify" | "approval" = "shell"): WorkflowStepView {
  return {
    id: `step-${index + 1}`,
    name: `Step ${index + 1}`,
    kind,
    command_or_prompt: "",
    condition: index === 0 ? "always" : "on_success",
    auto_approve: false,
  };
}

function executionStatusLabel(status: string | undefined, ok: boolean): string {
  switch (status) {
    case "waiting_child":
      return "waiting on child run";
    case "waiting_approval":
      return "waiting for plan approval";
    case "waiting_human_approval":
      return "waiting for human approval";
    case "needs_recovery":
      return "needs recovery (uncertain shell)";
    case "running":
      return "running";
    case "cancelled":
      return "cancelled";
    case "blocked":
      return "blocked";
    case "failed":
      return "failed";
    case "ok":
      return "ok";
    default:
      return ok ? "ok" : "failed";
  }
}

const SECTIONS = {
  computer: "Tasks and watches",
  code: "Project schedules",
  workflows: "Workflows",
  macros: "Saved macros",
};

export function Routines() {
  const requested = new URLSearchParams(useSearch()).get("tab");
  const tab = requested && Object.hasOwn(SECTIONS, requested) ? requested : "computer";
  const workflowList = useQuery({
    queryKey: ["workflows"],
    queryFn: api.workflows,
    enabled: tab === "workflows",
    retry: false,
    refetchInterval: (q) => {
      const active = (q.state.data?.logs ?? []).some((l) =>
        l.status === "running" || l.status === "waiting_child" || l.status === "waiting_approval",
      );
      return active ? 1500 : false;
    },
  });
  const { workflows = [], logs: wfLogs = [] } = workflowList.data ?? {};
  const [saving, setSaving] = useState(false);
  const [running, setRunning] = useState<string>();
  const [recovering, setRecovering] = useState<string | null>(null);
  const [editingWfId, setEditingWfId] = useState<string | null>(null);
  const [wfName, setWfName] = useState("");
  const [wfTrigger, setWfTrigger] = useState<WorkflowTrigger>("manual");
  const [wfSteps, setWfSteps] = useState<WorkflowStepView[]>(() => [emptyStep(0, "shell")]);
  const [wfSecret, setWfSecret] = useState("");
  const [wfMaxConcurrency, setWfMaxConcurrency] = useState<string>("");
  const [wfScheduleSecs, setWfScheduleSecs] = useState<string>("300");

  const resetWorkflowForm = () => {
    setEditingWfId(null);
    setWfName("");
    setWfTrigger("manual");
    setWfSteps([emptyStep(0, "shell")]);
    setWfSecret("");
    setWfMaxConcurrency("");
    setWfScheduleSecs("300");
  };

  const editWorkflow = (wf: WorkflowDefView) => {
    setEditingWfId(wf.id);
    setWfName(wf.name);
    const trig = (["manual", "webhook", "run_done", "pr_opened", "schedule"].includes(wf.trigger)
      ? wf.trigger
      : "manual") as WorkflowTrigger;
    setWfTrigger(trig);
    setWfSteps(wf.steps.length > 0 ? wf.steps.map((s) => ({ ...s })) : [emptyStep(0, "shell")]);
    setWfSecret("");
    setWfMaxConcurrency(wf.max_concurrency ? String(wf.max_concurrency) : "");
    setWfScheduleSecs(wf.schedule_interval_secs ? String(wf.schedule_interval_secs) : "300");
  };

  const updateStep = (idx: number, patch: Partial<WorkflowStepView>) => {
    setWfSteps((prev) => prev.map((s, i) => (i === idx ? { ...s, ...patch } : s)));
  };

  const moveStep = (idx: number, delta: -1 | 1) => {
    setWfSteps((prev) => {
      const target = idx + delta;
      if (target < 0 || target >= prev.length) return prev;
      const copy = [...prev];
      const [item] = copy.splice(idx, 1);
      copy.splice(target, 0, item!);
      return copy;
    });
  };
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
              const cleanSteps = wfSteps
                .map((s, idx) => ({
                  ...s,
                  id: s.id.trim() || `step-${idx + 1}`,
                  name: s.name.trim() || `Step ${idx + 1}`,
                  command_or_prompt: s.command_or_prompt.trim(),
                  condition: s.condition || (idx === 0 ? "always" : "on_success"),
                }))
                .filter((s) => s.command_or_prompt.length > 0);
              if (saving || !wfName.trim() || cleanSteps.length === 0) return;
              setSaving(true);
              void api
                .upsertWorkflow({
                  id: editingWfId ?? undefined,
                  name: wfName.trim(),
                  trigger: wfTrigger,
                  enabled: true,
                  max_concurrency: wfMaxConcurrency.trim() ? Number(wfMaxConcurrency) || undefined : undefined,
                  schedule_interval_secs: wfTrigger === "schedule" ? Number(wfScheduleSecs) || 300 : undefined,
                  webhook_secret: wfTrigger === "webhook" ? wfSecret.trim() || undefined : undefined,
                  steps: cleanSteps,
                })
                .then((r) => {
                  void workflowList.refetch();
                  resetWorkflowForm();
                  toast("Saved workflow", r.workflow.name);
                })
                .catch(() => toast("Couldn’t save the workflow. Your changes are still here."))
                .finally(() => setSaving(false));
            }}
          >
            <div className="comp-routine-inputs">
              <label>Name
                <input aria-label="Workflow name" placeholder="Workflow name" value={wfName} onChange={e => setWfName(e.target.value)} />
              </label>
              <label>Trigger
                <select aria-label="Workflow trigger" value={wfTrigger} onChange={e => setWfTrigger(e.target.value as WorkflowTrigger)}>
                  <option value="manual">Manual</option>
                  <option value="webhook">Signed webhook</option>
                  <option value="run_done">When a run finishes (run_done)</option>
                  <option value="pr_opened">When a PR opens (pr_opened)</option>
                  <option value="schedule">On a schedule (interval)</option>
                </select>
              </label>
              <label>Max concurrency
                <input
                  type="number"
                  min={1}
                  aria-label="Max concurrent executions"
                  placeholder="Unlimited"
                  value={wfMaxConcurrency}
                  onChange={e => setWfMaxConcurrency(e.target.value)}
                />
              </label>
            </div>
            {wfTrigger === "schedule" && (
              <label>Interval (seconds)
                <input
                  type="number"
                  min={1}
                  aria-label="Schedule interval seconds"
                  value={wfScheduleSecs}
                  onChange={e => setWfScheduleSecs(e.target.value)}
                />
              </label>
            )}
            {wfTrigger === "webhook" && (
              <label>Webhook secret
                <input type="password" placeholder="Saved in the keychain" value={wfSecret} onChange={e => setWfSecret(e.target.value)} />
              </label>
            )}

            <div className="stack" style={{ gap: 8 }} data-testid="workflow-steps-editor">
              <div className="row between gap">
                <strong className="small">Ordered steps ({wfSteps.length})</strong>
                <button
                  type="button"
                  className="ghost small"
                  data-testid="workflow-add-step"
                  onClick={() => setWfSteps((prev) => [...prev, emptyStep(prev.length, "shell")])}
                >
                  <Plus size={12} aria-hidden /> Add step
                </button>
              </div>
              {wfSteps.map((step, idx) => (
                <div key={`${step.id}-${idx}`} className="comp-routine-card stack" style={{ gap: 6 }} data-testid={`workflow-step-row-${idx}`}>
                  <div className="row between gap wrap">
                    <span className="mono small muted">Step {idx + 1}</span>
                    <div className="row gap">
                      <button
                        type="button"
                        className="ghost small"
                        aria-label={`Move step ${idx + 1} up`}
                        disabled={idx === 0}
                        onClick={() => moveStep(idx, -1)}
                      >
                        <ArrowUp size={11} />
                      </button>
                      <button
                        type="button"
                        className="ghost small"
                        aria-label={`Move step ${idx + 1} down`}
                        disabled={idx === wfSteps.length - 1}
                        onClick={() => moveStep(idx, 1)}
                      >
                        <ArrowDown size={11} />
                      </button>
                      {wfSteps.length > 1 && (
                        <button
                          type="button"
                          className="ghost small"
                          aria-label={`Remove step ${idx + 1}`}
                          onClick={() => setWfSteps((prev) => prev.filter((_, i) => i !== idx))}
                        >
                          <Trash2 size={11} />
                        </button>
                      )}
                    </div>
                  </div>
                  <div className="comp-routine-inputs">
                    <label>Step name
                      <input
                        aria-label={`Step ${idx + 1} name`}
                        placeholder={`Step ${idx + 1}`}
                        value={step.name}
                        onChange={(e) => updateStep(idx, { name: e.target.value })}
                      />
                    </label>
                    <label>Action
                      <select
                        aria-label={`Step ${idx + 1} action`}
                        value={step.kind}
                        onChange={(e) => updateStep(idx, { kind: e.target.value as "run" | "shell" | "notify" | "approval" })}
                      >
                        <option value="shell">Shell command</option>
                        <option value="run">Start a run</option>
                        <option value="approval">Human approval gate</option>
                        <option value="notify">Send a notification</option>
                      </select>
                    </label>
                    <label>Condition
                      <select
                        aria-label={`Step ${idx + 1} condition`}
                        value={step.condition ?? (idx === 0 ? "always" : "on_success")}
                        onChange={(e) => updateStep(idx, { condition: e.target.value })}
                      >
                        <option value="on_success">On success</option>
                        <option value="on_failure">On failure</option>
                        <option value="always">Always</option>
                      </select>
                    </label>
                  </div>
                  {step.kind === "run" && (
                    <label className="row gap small">
                      <input
                        type="checkbox"
                        checked={Boolean(step.auto_approve)}
                        onChange={(e) => updateStep(idx, { auto_approve: e.target.checked })}
                      />
                      Auto-approve child plan (leave unchecked to pause in waiting_approval)
                    </label>
                  )}
                  <label>{step.kind === "run" ? "Prompt" : step.kind === "shell" ? "Command" : step.kind === "approval" ? "Approval prompt" : "Message"}
                    <textarea
                      rows={2}
                      aria-label={`Step ${idx + 1} ${step.kind === "run" ? "prompt" : step.kind === "shell" ? "command" : step.kind === "approval" ? "approval prompt" : "message"}`}
                      placeholder={step.kind === "run" ? "Prompt for launched run…" : step.kind === "approval" ? "What should the reviewer verify before continuing?" : "Command or notification message…"}
                      value={step.command_or_prompt}
                      onChange={(e) => updateStep(idx, { command_or_prompt: e.target.value })}
                    />
                  </label>
                </div>
              ))}
            </div>

            <div className="row gap">
              <button
                type="submit"
                className="primary"
                disabled={saving || !wfName.trim() || !wfSteps.some((s) => s.command_or_prompt.trim())}
              >
                {saving ? "Saving…" : editingWfId ? "Update workflow" : "Save workflow"}
              </button>
              {editingWfId && (
                <button type="button" className="ghost" onClick={resetWorkflowForm}>
                  Cancel edit
                </button>
              )}
            </div>
          </form>

          {workflowList.isPending && <p role="status">Loading workflows…</p>}
          <Problem error={workflowList.error && "Couldn’t load workflows."} onRetry={() => void workflowList.refetch()} />
          {workflowList.isSuccess && !workflows.length && <p className="muted">No saved workflows yet.</p>}
          {workflows.map((wf) => (
            <div key={wf.id} className="comp-routine-card stack" style={{ gap: 6 }} data-testid={`workflow-card-${wf.id}`}>
              <div className="row between gap wrap">
                <div className="row gap wrap">
                  <strong>{wf.name}</strong>
                  <span className="muted small">{wf.trigger}</span>
                  <span className="small muted mono">
                    v{wf.version ?? 1} · {wf.run_count} runs{wf.last_status ? ` · ${wf.last_status}` : ""}
                    {wf.max_concurrency ? ` · max ${wf.max_concurrency}` : ""}
                  </span>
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
                        const label = executionStatusLabel(execution.status, execution.ok);
                        toast(`Workflow ${label}`);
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
                    aria-label={`Edit ${wf.name}`}
                    onClick={() => editWorkflow(wf)}
                  >
                    <Pencil size={11} />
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
              {wf.steps.map((s, idx) => (
                <div key={`${s.id}-${idx}`} className="small muted mono">
                  {idx + 1}. [{s.kind}{s.condition ? ` · ${s.condition}` : ""}] {s.name || s.id}: {s.command_or_prompt}
                </div>
              ))}
            </div>
          ))}

          {wfLogs.length > 0 && (
            <div className="card stack" style={{ gap: 8 }} data-testid="workflow-executions">
              <strong className="small">Recent Executions ({wfLogs.length})</strong>
              {wfLogs.slice(0, 12).map((l) => {
                const statusText = executionStatusLabel(l.status, l.ok);
                const needsRecovery = l.status === "needs_recovery" || l.status === "blocked";
                const needsApproval = l.status === "waiting_human_approval";
                return (
                  <div key={l.id} className="comp-routine-card stack" style={{ gap: 4 }} data-testid={`workflow-exec-${l.id}`}>
                    <div className="row between gap wrap small">
                      <span className="mono">
                        <strong>{l.workflow_name || l.workflow_id}</strong> · v{l.definition_version ?? 1} · {l.trigger} · {statusText}
                      </span>
                      <span className="muted mono">{l.started_at}</span>
                    </div>
                    {(l.steps ?? []).map((st, sIdx) => (
                      <div key={`${st.step_id}-${sIdx}`} className="small stack" style={{ gap: 2, paddingLeft: 8 }}>
                        <div className="row gap wrap mono">
                          <span>{sIdx + 1}. {st.name || st.step_id} ({st.kind}{st.condition ? ` · ${st.condition}` : ""})</span>
                          <span className="muted">→ {st.status}{st.child_outcome ? ` (${st.child_outcome})` : ""}</span>
                          {st.exit_code !== undefined && st.exit_code !== null && (
                            <span className="muted">exit {st.exit_code}</span>
                          )}
                          {st.child_run_id && (
                            <SemanticLink
                              kind="agent"
                              label={st.child_run_id}
                              failed={st.status === "failed" || st.status === "cancelled"}
                              to={`/runs/${encodeURIComponent(st.child_run_id)}`}
                              testId={`workflow-child-link-${st.child_run_id}`}
                            />
                          )}
                        </div>
                        {st.error && (
                          <div className="small problem" role="alert">{st.error}</div>
                        )}
                      </div>
                    ))}
                    {needsApproval && (
                      <div className="row gap wrap" data-testid={`workflow-approval-${l.id}`}>
                        <button
                          type="button"
                          className="primary small"
                          disabled={recovering === l.id}
                          onClick={async () => {
                            setRecovering(l.id);
                            try {
                              await api.approveWorkflowExecution(l.id, "approve");
                              toast("Workflow approved");
                              await workflowList.refetch();
                            } catch {
                              toast("Couldn’t submit workflow approval.");
                            } finally {
                              setRecovering(null);
                            }
                          }}
                        >
                          Approve
                        </button>
                        <button
                          type="button"
                          className="ghost small"
                          disabled={recovering === l.id}
                          onClick={async () => {
                            setRecovering(l.id);
                            try {
                              await api.approveWorkflowExecution(l.id, "reject");
                              toast("Workflow rejected");
                              await workflowList.refetch();
                            } catch {
                              toast("Couldn’t submit workflow rejection.");
                            } finally {
                              setRecovering(null);
                            }
                          }}
                        >
                          Reject
                        </button>
                      </div>
                    )}
                    {needsRecovery && (
                      <div className="row gap wrap" data-testid={`workflow-recovery-${l.id}`}>
                        {(["retry", "skip", "cancel"] as const).map((action) => (
                          <button
                            key={action}
                            type="button"
                            className={action === "retry" ? "primary small" : "ghost small"}
                            disabled={recovering === l.id}
                            onClick={async () => {
                              setRecovering(l.id);
                              try {
                                await api.recoverWorkflowExecution(l.id, action);
                                toast(`Workflow recovery: ${action}`);
                                await workflowList.refetch();
                              } catch {
                                toast("Couldn’t apply recovery action.");
                              } finally {
                                setRecovering(null);
                              }
                            }}
                          >
                            {action === "retry" ? "Retry step" : action === "skip" ? "Skip step" : "Cancel workflow"}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                );
              })}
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
