import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { ArrowUpRight, Check, Clock, Copy, Edit3, Eye, Play, Plus, RefreshCw, Repeat, Trash2, Webhook, X } from "lucide-react";
import { api, type ComputerRoutine } from "../api";
import { toast } from "../overlay";
import { navigate } from "../router";
import { FeedWatchFields, WatchHistory, watchDraft, watchPayload } from "./FeedWatchFields";
import "./Routines.css";
import { Problem, Switch } from "../ui";

const ONCE_PRESETS = [
  { label: "In 1m", when: "1m" },
  { label: "In 15m", when: "15m" },
  { label: "In 1h", when: "1h" },
  { label: "Tomorrow 9am", when: "tomorrow 09:00" },
];

const CRON_PRESETS = [
  { label: "Morning 9am", expr: "morning" },
  { label: "Weekdays 9am", expr: "weekdays" },
  { label: "Hourly", expr: "hourly" },
  { label: "Every 15m", expr: "every_15m" },
  { label: "Nightly 2am", expr: "nightly" },
  { label: "Weekly", expr: "weekly" },
];

function formatCountdownOrTime(iso?: string | null): string {
  if (!iso) return "";
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return iso;
  const diffSec = Math.round((ts - Date.now()) / 1000);
  if (diffSec > 0 && diffSec < 3600) {
    return diffSec < 90 ? `in ${diffSec}s` : `in ${Math.ceil(diffSec / 60)}m`;
  }
  if (diffSec >= 3600 && diffSec < 86_400) {
    const h = Math.floor(diffSec / 3600);
    const m = Math.round((diffSec % 3600) / 60);
    return m > 0 ? `in ${h}h ${m}m` : `in ${h}h`;
  }
  const d = new Date(ts);
  return d.toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function ComputerRoutinesPanel({
  botId = "taskmaster-pa",
  refreshKey = 0,
  harness,
  model,
  activeSessionId,
  fullPage = false,
  onOpenSession,
  onCountChange,
}: {
  botId?: string;
  refreshKey?: number;
  harness?: string;
  model?: string;
  activeSessionId?: string | null;
  fullPage?: boolean;
  onOpenSession?: (sessionId: string) => void;
  onCountChange?: (activeCount: number) => void;
}) {
  const [routines, setRoutines] = useState<ComputerRoutine[]>([]);
  const [nowLocal, setNowLocal] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [filter, setFilter] = useState<"all" | "active" | "agent" | "done">("all");
  const [search, setSearch] = useState("");

  // Composer / editor state
  const [editing, setEditing] = useState<ComputerRoutine>();
  const editingId = editing?.id;
  const [watch, setWatch] = useState(() => watchDraft(botId));
  const [saveError, setSaveError] = useState("");
  const [loadError, setLoadError] = useState("");
  const titleInput = useRef<HTMLInputElement>(null);
  const [kind, setKind] = useState<"once" | "cron" | "webhook" | "watch" | "feed">("once");
  const [name, setName] = useState("");
  const [when, setWhen] = useState("15m");
  const [schedule, setSchedule] = useState("morning");
  const [watchPath, setWatchPath] = useState("");
  const [mode, setMode] = useState<"virtual" | "host">("virtual");
  const [macroName, setMacroName] = useState("");
  const [notify, setNotify] = useState(true);
  const [prompt, setPrompt] = useState("");
  const [linkThread, setLinkThread] = useState(false);
  const [saving, setSaving] = useState(false);
  const [runningId, setRunningId] = useState<string | null>(null);
  const [relayOpenId, setRelayOpenId] = useState<string | null>(null);
  const [relayNote, setRelayNote] = useState("");
  const [relayBusyId, setRelayBusyId] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const res = await api.computerRoutines();
      setRoutines(res.routines);
      setLoadError("");
      setNowLocal(res.now_local ?? null);
      onCountChange?.(res.routines.filter((r) => r.enabled).length);
    } catch {
      setLoadError("Couldn’t refresh routines.");
    } finally {
      setLoading(false);
    }
  }, [onCountChange]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  useEffect(() => {
    const timer = window.setInterval(() => {
      void load();
    }, 15_000);
    return () => window.clearInterval(timer);
  }, [load]);

  const resetForm = () => {
    setEditing(undefined);
    setSaveError("");
    setWatch(watchDraft(botId));
    setMode("virtual");
    setName("");
    setPrompt("");
    setMacroName("");
    setWhen("15m");
    setSchedule(kind === "feed" ? "every_15m" : "morning");
    setWatchPath("");
    setNotify(true);
    setLinkThread(false);
  };

  const startEdit = (r: ComputerRoutine) => {
    setEditing(r);
    setSaveError("");
    setWatch(watchDraft(r.bot_id ?? "taskmaster-pa", r.watch));
    titleInput.current?.focus();
    if (r.kind === "once" || r.kind === "webhook" || r.kind === "watch" || r.kind === "feed") {
      setKind(r.kind);
    } else {
      setKind("cron");
    }
    setName(r.name);
    if (r.kind === "once") {
      setWhen(r.run_at ?? r.schedule ?? "15m");
    } else if (r.kind === "watch") {
      setWatchPath(r.watch_path ?? r.schedule ?? "");
    } else {
      setSchedule(r.schedule || "morning");
    }
    setMode(r.mode === "host" ? "host" : "virtual");
    setMacroName(r.macro_name ?? "");
    setNotify(r.notify);
    setPrompt(r.prompt);
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!prompt.trim() && !macroName.trim()) return;
    setSaveError("");
    if (kind === "feed") {
      const urls = watchPayload(watch).sources.map(s => s.url ?? "");
      if (!urls.length || urls.length > 12 || urls.some(url => {
        try {
          const parsed = new URL(url);
          return !["https:", "http:"].includes(parsed.protocol) || !!parsed.username || !!parsed.password;
        } catch { return true; }
      })) return setSaveError("Enter one to twelve public HTTP or HTTPS feed addresses, one per line.");
      if (new Set(urls).size !== urls.length) return setSaveError("Remove duplicate feed addresses.");
    }
    setSaving(true);
    try {
      const created = await api.upsertComputerRoutine({
        id: editingId ?? undefined,
        name: name.trim() || undefined,
        kind,
        when: kind === "once" ? when.trim() || "15m" : undefined,
        schedule:
          kind === "cron" || kind === "feed"
            ? schedule.trim() || "morning"
            : kind === "webhook"
              ? "webhook"
              : undefined,
        watch: kind === "feed" ? watchPayload(watch) : undefined,
        bot_id: kind === "feed" ? watch.botId : editing ? editing.bot_id ?? undefined : botId,
        enabled: editing ? routines.find(r => r.id === editing.id)?.enabled ?? editing.enabled : undefined,
        watch_path: kind === "watch" ? watchPath.trim() : undefined,
        prompt: prompt.trim(),
        macro_name: macroName.trim() || undefined,
        mode: editing?.mode === "keep" && mode === "virtual" ? "keep" : mode,
        harness: editing ? editing.harness ?? undefined : harness || undefined,
        model: editing ? editing.model ?? undefined : model || undefined,
        notify,
        parent_session_id: editing ? editing.parent_session_id ?? undefined : linkThread && activeSessionId ? activeSessionId : undefined,
      });
      toast(
        editingId
          ? "Routine updated"
          : kind === "once"
            ? "Future task scheduled"
            : kind === "webhook"
              ? "Webhook trigger ready"
              : kind === "watch"
                ? "File watch armed"
                : "Routine saved",
        created.webhook_token
          ? `POST /api/computer/triggers/${created.webhook_token}`
          : created.next_run_at
            ? `Next: ${formatCountdownOrTime(created.next_run_at)}`
            : created.schedule,
      );
      resetForm();
      await load();
    } catch {
      setSaveError("Couldn’t save. Check the schedule and required fields, then try again.");
    } finally {
      setSaving(false);
    }
  };

  const triggerNow = async (r: ComputerRoutine) => {
    setRunningId(r.id);
    try {
      const res = await api.runComputerRoutine(r.id);
      toast("Routine started", r.name);
      await load();
      if (res.session_id && onOpenSession) {
        onOpenSession(res.session_id);
      }
    } catch (err) {
      toast("Could not start routine", err instanceof Error ? err.message : String(err));
    } finally {
      setRunningId(null);
    }
  };

  const sendRelay = async (r: ComputerRoutine, acknowledgeOnly: boolean) => {
    setRelayBusyId(r.id);
    try {
      const res = await api.relayComputerRoutine(r.id, {
        message: relayNote.trim() || "I have done it.",
        acknowledge_only: acknowledgeOnly,
      });
      toast(
        acknowledgeOnly ? "Routine acknowledged" : "Relayed completion",
        acknowledgeOnly
          ? `${r.name} marked done.`
          : `Sent your update to ${r.name}.`,
      );
      setRelayOpenId(null);
      setRelayNote("");
      await load();
      if (!acknowledgeOnly && res.session_id && onOpenSession) {
        onOpenSession(res.session_id);
      }
    } catch (err) {
      toast("Could not relay update", err instanceof Error ? err.message : String(err));
    } finally {
      setRelayBusyId(null);
    }
  };

  const clearCompleted = async () => {
    try {
      const res = await api.clearCompletedRoutines();
      toast("Cleared completed tasks", `${res.removed} removed`);
      await load();
    } catch (err) {
      toast("Could not clear", err instanceof Error ? err.message : String(err));
    }
  };

  const q = search.trim().toLowerCase();
  const filtered = routines.filter((r) => {
    if (filter === "active" && !r.enabled) return false;
    if (filter === "agent" && r.created_by !== "agent") return false;
    if (filter === "done" && r.enabled && r.run_count === 0) return false;
    if (q) {
      const hay = `${r.name} ${r.prompt} ${r.schedule} ${r.macro_name ?? ""}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  const activeCount = routines.filter((r) => r.enabled).length;
  const selfCount = routines.filter((r) => r.created_by === "agent").length;
  const completedOnceCount = routines.filter((r) => r.kind === "once" && !r.enabled).length;

  return (
    <div className="comp-routines-panel" data-testid="computer-routines-panel">
      <Problem error={loadError} onRetry={() => void load()} />
      <div className="comp-logs-bar">
        <span className="small muted mono">{nowLocal ?? "Local clock"}</span>
        <div className="row gap small">
          {!fullPage && (
            <button
              type="button"
              className="ghost small"
              onClick={() => navigate("/routines")}
              title="Open full Routines & Macros manager"
            >
              Manage all <ArrowUpRight size={11} />
            </button>
          )}
          {completedOnceCount > 0 && (
            <button type="button" className="ghost small" onClick={() => void clearCompleted()}>
              Clear done ({completedOnceCount})
            </button>
          )}
          <button
            type="button"
            className="ghost small"
            disabled={loading}
            onClick={() => void load()}
            title="Refresh routines"
          >
            <RefreshCw size={12} /> {loading ? "Loading…" : "Refresh"}
          </button>
        </div>
      </div>

      <form className="comp-routine-form" onSubmit={(e) => void submit(e)}>
        <div className="row between gap small">
          <div className="comp-drawer-tabs" role="tablist" aria-label="Schedule type">
            <button
              type="button"
              role="tab"
              aria-selected={kind === "once"}
              className={`comp-drawer-tab ${kind === "once" ? "is-on" : ""}`}
              disabled={editing?.kind === "feed"}
              onClick={() => setKind("once")}
            >
              <Clock size={11} style={{ marginRight: 4, verticalAlign: "-1px" }} />
              Future task
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={kind === "cron"}
              className={`comp-drawer-tab ${kind === "cron" ? "is-on" : ""}`}
              disabled={editing?.kind === "feed"}
              onClick={() => setKind("cron")}
            >
              <Repeat size={11} style={{ marginRight: 4, verticalAlign: "-1px" }} />
              Routine
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={kind === "webhook"}
              className={`comp-drawer-tab ${kind === "webhook" ? "is-on" : ""}`}
              disabled={editing?.kind === "feed"}
              onClick={() => setKind("webhook")}
              data-testid="routine-tab-webhook"
            >
              <Webhook size={11} style={{ marginRight: 4, verticalAlign: "-1px" }} />
              Webhook
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={kind === "watch"}
              className={`comp-drawer-tab ${kind === "watch" ? "is-on" : ""}`}
              disabled={editing?.kind === "feed"}
              onClick={() => setKind("watch")}
              data-testid="routine-tab-watch"
            >
              <Eye size={11} style={{ marginRight: 4, verticalAlign: "-1px" }} />
              File change
            </button>
            <button type="button" role="tab" aria-selected={kind === "feed"}
              className={`comp-drawer-tab ${kind === "feed" ? "is-on" : ""}`}
              onClick={() => {
                if (!editing && kind !== "feed" && schedule === "morning") setSchedule("every_15m");
                setKind("feed");
                setSaveError("");
              }}>
              Feed watch
            </button>
          </div>
          <div className="row gap small">
            {editingId && (
              <button type="button" className="ghost small" onClick={resetForm}>
                <X size={11} /> Cancel edit
              </button>
            )}
            <select
              className="comp-routine-mode mono small"
              value={mode}
              onChange={(e) => setMode(e.target.value as "virtual" | "host")}
              aria-label="Execution desktop mode"
            >
              <option value="virtual">Virtual desktop</option>
              <option value="host">My Screen</option>
            </select>
          </div>
        </div>

        {kind === "once" ? (
          <div className="comp-logs-filters">
            {ONCE_PRESETS.map((p) => (
              <button
                key={p.when}
                type="button"
                className={`comp-log-chip ${when.trim() === p.when ? "is-on" : ""}`}
                onClick={() => setWhen(p.when)}
              >
                {p.label}
              </button>
            ))}
          </div>
        ) : kind === "feed" ? null : kind === "cron" ? (
          <div className="comp-logs-filters">
            {CRON_PRESETS.map((p) => (
              <button
                key={p.expr}
                type="button"
                className={`comp-log-chip ${schedule.trim() === p.expr ? "is-on" : ""}`}
                onClick={() => setSchedule(p.expr)}
              >
                {p.label}
              </button>
            ))}
          </div>
        ) : (
          <div className="small muted">
            {kind === "webhook"
              ? "Fires immediately when an external service (GitHub, n8n, Zapier, curl) POSTs to its capability URL."
              : "Fires automatically whenever the watched file or folder receives a newer modification timestamp."}
          </div>
        )}

        <div className="comp-routine-inputs">
          <label className="comp-routine-field">
            <span className="comp-routine-field-label">Title</span>
            <input
              ref={titleInput}
              placeholder="Title (optional)"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          {kind === "once" ? (
            <label className="comp-routine-field">
              <span className="comp-routine-field-label">Run after / time</span>
              <input
                className="mono"
                placeholder="20m | 18:30 | tomorrow 09:00"
                value={when}
                onChange={(e) => setWhen(e.target.value)}
              />
            </label>
          ) : kind === "watch" ? (
            <label className="comp-routine-field">
              <span className="comp-routine-field-label">Path to watch</span>
              <input
                className="mono"
                placeholder="~/Downloads or /path/to/inbox.txt"
                value={watchPath}
                onChange={(e) => setWatchPath(e.target.value)}
                data-testid="routine-watch-path"
              />
            </label>
          ) : kind === "webhook" ? (
            <label className="comp-routine-field">
              <span className="comp-routine-field-label">Webhook endpoint</span>
              <input
                className="mono"
                readOnly
                value="Token generated on save"
                aria-label="Webhook URL token"
              />
            </label>
          ) : kind === "feed" ? (
            <label className="comp-routine-field">Check feeds
              <select value={schedule} onChange={e => setSchedule(e.target.value)}>
                {!CRON_PRESETS.some(p => p.expr === schedule) && <option value={schedule}>{schedule}</option>}
                {CRON_PRESETS.map(p => <option key={p.expr} value={p.expr}>{p.label}</option>)}
              </select>
            </label>
          ) : (
            <label className="comp-routine-field">
              <span className="comp-routine-field-label">Schedule (cron)</span>
              <input
                className="mono"
                placeholder="morning | weekdays | 0 9 * * 1-5"
                value={schedule}
                onChange={(e) => setSchedule(e.target.value)}
              />
            </label>
          )}
        </div>

        {kind === "feed" && <FeedWatchFields draft={watch} setDraft={setWatch} />}
        <textarea
          aria-label="Instructions"
          rows={fullPage ? 3 : 2}
          className="comp-routine-prompt"
          placeholder={
            kind === "feed" ? "What should the bot look for and how should it respond?" : kind === "once"
              ? "What should Computer wake up and do later?"
              : "What should this routine do on every trigger?"
          }
          value={prompt}
          onChange={(e) => setPrompt(e.target.value)}
        />

        {fullPage && kind !== "feed" && (
          <div className="comp-routine-inputs">
            <input
              className="mono"
              placeholder="Optional saved macro name"
              value={macroName}
              onChange={(e) => setMacroName(e.target.value)}
            />
            <label className="comp-live-check small muted">
              <input
                type="checkbox"
                checked={notify}
                onChange={(e) => setNotify(e.target.checked)}
              />
              <span>Desktop notify on completion</span>
            </label>
          </div>
        )}

        <div className="row between gap small">
          <Problem error={saveError} />
          {!editingId && activeSessionId && kind !== "feed" ? (
            <label className="comp-live-check small muted" title="Attach next run to open chat thread">
              <input
                type="checkbox"
                checked={linkThread}
                onChange={(e) => setLinkThread(e.target.checked)}
              />
              <span>Continue this chat</span>
            </label>
          ) : (
            <span className="small muted">
              {editing ? `Editing ${editing.name}` : kind === "feed" ? "Keep Taskmaster running to scan feeds." : "Runs on this computer"}
            </span>
          )}
          <button
            type="submit"
            className="primary small"
            disabled={saving || (!prompt.trim() && (kind === "feed" || !macroName.trim())) || (kind === "feed" && watch.saved?.sources.some(s => s.kind === "mcp"))}
            data-testid="computer-routine-submit"
          >
            <Plus size={12} />{" "}
            {saving
              ? "Saving…"
              : editingId
                ? "Save changes"
                : kind === "once"
                  ? "Schedule task"
                  : kind === "feed" ? "Create watch" : "Save routine"}
          </button>
        </div>
      </form>

      <div className="row between gap small wrap">
        <div className="comp-logs-filters">
          <button
            type="button"
            className={`comp-log-chip ${filter === "all" ? "is-on" : ""}`}
            onClick={() => setFilter("all")}
          >
            All ({routines.length})
          </button>
          <button
            type="button"
            className={`comp-log-chip ${filter === "active" ? "is-on" : ""}`}
            onClick={() => setFilter("active")}
          >
            Scheduled ({activeCount})
          </button>
          {selfCount > 0 && (
            <button
              type="button"
              className={`comp-log-chip ${filter === "agent" ? "is-on" : ""}`}
              onClick={() => setFilter("agent")}
            >
              Self-scheduled ({selfCount})
            </button>
          )}
          <button
            type="button"
            className={`comp-log-chip ${filter === "done" ? "is-on" : ""}`}
            onClick={() => setFilter("done")}
          >
            History
          </button>
        </div>
        {routines.length > 2 && (
          <input
            className="comp-routine-search small"
            placeholder="Filter routines…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        )}
      </div>

      {loadError && !routines.length ? null : filtered.length === 0 ? (
        <div className="comp-drawer-placeholder small muted">
          {loading ? "Loading routines…" : routines.length ? "No routines match these filters." : "No routines yet. Use the form above to create one."}
        </div>
      ) : (
        <div className="comp-logs-list">
          {filtered.map((r) => (
            <div key={r.id} className="comp-routine-card">
              <div className="row between gap small">
                <div className="row gap small" style={{ minWidth: 0 }}>
                  <strong className="clip">{r.name}</strong>
                  <span className="comp-log-tag mono">{r.kind === "once" ? "Once" : r.kind === "feed" ? "Feed watch" : r.kind === "watch" ? "File change" : r.schedule}</span>
                  {r.created_by === "agent" && <span className="comp-log-tag">self-scheduled</span>}
                  {r.macro_name && <span className="comp-log-tag mono">macro:{r.macro_name}</span>}
                  <span className="comp-log-tag mono muted">{r.mode}</span>
                </div>
                <Switch
                  on={r.enabled}
                  label={`Toggle ${r.name}`}
                  onChange={(enabled) =>
                    void api
                      .toggleComputerRoutine(r.id, enabled)
                      .then(() => load(), (err) => toast("Cannot enable", err instanceof Error ? err.message : String(err)))
                  }
                />
              </div>

              <div className="small muted comp-routine-desc">{r.prompt || `Macro: ${r.macro_name}`}</div>

              {r.kind === "feed" && <WatchHistory routine={r} />}
              {r.last_acknowledged_at && (
                <div className="small muted mono">
                  Acknowledged {formatCountdownOrTime(r.last_acknowledged_at)}
                  {r.last_acknowledged_note ? ` · “${r.last_acknowledged_note}”` : ""}
                </div>
              )}

              <div className="row between gap small mono">
                <span className="small muted">
                  {r.enabled && r.next_run_at
                    ? `Next: ${formatCountdownOrTime(r.next_run_at)}`
                    : r.last_status
                      ? `Last: ${r.last_status}${r.run_count ? ` (${r.run_count}×)` : ""}`
                      : "Paused"}
                </span>
                <div className="row gap small">
                  {r.kind === "webhook" && r.webhook_token && (
                    <button
                      type="button"
                      className="ghost small"
                      onClick={() => {
                        const url = `${window.location.origin}/api/computer/triggers/${r.webhook_token}`;
                        void navigator.clipboard?.writeText(`curl -X POST ${url} -H 'content-type: application/json' -d '{"event":"manual"}'`);
                        toast("Copied webhook curl", url);
                      }}
                      title="Copy webhook POST curl command"
                    >
                      <Copy size={11} /> Webhook URL
                    </button>
                  )}
                  {r.last_run_id && (
                    <button
                      type="button"
                      className="link small"
                      onClick={() => {
                        if (onOpenSession) onOpenSession(r.last_run_id!);
                        else navigate(`/computer?session=${encodeURIComponent(r.last_run_id!)}`);
                      }}
                    >
                      Open chat
                    </button>
                  )}
                  {(r.last_status || r.run_count > 0 || r.last_run_id) && (
                    <button
                      type="button"
                      className="ghost small"
                      onClick={() => {
                        setRelayOpenId((cur) => (cur === r.id ? null : r.id));
                        setRelayNote("");
                      }}
                      title="Report that you finished your step and continue the routine"
                    >
                      <Check size={11} /> I’ve done it
                    </button>
                  )}
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => startEdit(r)}
                    title="Edit routine"
                    aria-label={`Edit ${r.name}`}
                  >
                    <Edit3 size={11} /> Edit
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={runningId === r.id}
                    onClick={() => void triggerNow(r)}
                    title="Trigger right now"
                  >
                    <Play size={11} /> {runningId === r.id ? "Running…" : "Run"}
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => void api.removeComputerRoutine(r.id).then(() => load())}
                    title="Delete routine"
                    aria-label={`Delete ${r.name}`}
                  >
                    <Trash2 size={11} />
                  </button>
                </div>
              </div>

              {relayOpenId === r.id && (
                <div className="comp-routine-relay">
                  <input
                    className="grow"
                    value={relayNote}
                    onChange={(e) => setRelayNote(e.target.value)}
                    placeholder="Optional note (default: I have done it.)…"
                    disabled={relayBusyId === r.id}
                  />
                  <button
                    type="button"
                    className="primary small"
                    disabled={relayBusyId === r.id}
                    onClick={() => void sendRelay(r, false)}
                  >
                    {relayBusyId === r.id ? "Sending…" : "Relay to agent"}
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={relayBusyId === r.id}
                    onClick={() => void sendRelay(r, true)}
                  >
                    Mark done
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
