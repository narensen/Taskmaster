import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowUpRight, CalendarClock, Check, Copy, Edit3, Play, Plus, RefreshCw, Trash2, X } from "lucide-react";
import { api, type ComputerRoutine } from "../api";
import { confirmDialog, toast } from "../overlay";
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
  { label: "Morning 9am", expr: "morning", cron: "0 9 * * *" },
  { label: "Weekdays 9am", expr: "weekdays", cron: "0 9 * * 1-5" },
  { label: "Hourly", expr: "hourly", cron: "0 * * * *" },
  { label: "Every 15m", expr: "every_15m", cron: "*/15 * * * *" },
  { label: "Nightly 2am", expr: "nightly", cron: "0 2 * * *" },
  { label: "Weekly", expr: "weekly", cron: "0 3 * * 1" },
];

const scheduleNames = new Map(CRON_PRESETS.map(p => [p.cron, p.label]));

function isActive(routine: ComputerRoutine) {
  return routine.enabled && !routine.watch?.backoff?.paused_reason;
}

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
  // List refreshes × routines. Share the directory and index it only when bots change.
  const directory = useQuery({
    queryKey: ["bots", "directory"], queryFn: api.bots, retry: false,
    enabled: routines.length > 0, staleTime: 30_000,
  });
  const owners = useMemo(() => new Map(directory.data?.bots.map(b => [b.id, b.name])), [directory.data]);
  const [nowLocal, setNowLocal] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [filter, setFilter] = useState<"all" | "active" | "agent" | "done">("all");
  const historyList = useQuery({
    queryKey: ["routine-history"],
    queryFn: api.computerRoutineHistory,
    enabled: filter === "done",
    retry: false,
  });
  const [search, setSearch] = useState("");

  // Composer / editor state
  const [open, setOpen] = useState(false);
  const newButton = useRef<HTMLButtonElement>(null);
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
  const [mode, setMode] = useState<"virtual" | "host" | "keep">("virtual");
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
      onCountChange?.(res.routines.filter(isActive).length);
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
      if (document.visibilityState === "visible") void load();
    }, 15_000);
    return () => window.clearInterval(timer);
  }, [load]);

  const resetForm = () => {
    setOpen(false);
    setEditing(undefined);
    setKind("once");
    requestAnimationFrame(() => newButton.current?.focus());
    setSaveError("");
    setWatch(watchDraft(botId));
    setMode("virtual");
    setName("");
    setPrompt("");
    setMacroName("");
    setWhen("15m");
    setSchedule("morning");
    setWatchPath("");
    setNotify(true);
    setLinkThread(false);
  };

  const startEdit = (r: ComputerRoutine) => {
    setOpen(true);
    setEditing(r);
    setSaveError("");
    setWatch(watchDraft(r.bot_id ?? "taskmaster-pa", r.watch));
    requestAnimationFrame(() => titleInput.current?.focus());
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
      setSchedule(CRON_PRESETS.find(p => p.cron === r.schedule)?.expr ?? (r.schedule || "morning"));
    }
    setMode(r.mode === "host" || r.mode === "keep" ? r.mode : "virtual");
    setMacroName(r.macro_name ?? "");
    setNotify(r.notify);
    setPrompt(r.prompt);
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!prompt.trim() && !macroName.trim()) return;
    setSaveError("");
    if (kind === "feed") {
      const payload = watchPayload(watch);
      const urlList = payload.sources.map((s) => s.url?.trim() ?? "").filter(Boolean);
      if (!payload.sources.length || payload.sources.length > 12) {
        return setSaveError("Enter one to twelve public HTTP or HTTPS feed addresses, or choose a connector source.");
      }
      if (urlList.some((url) => {
        try {
          const parsed = new URL(url);
          return !["https:", "http:"].includes(parsed.protocol) || !!parsed.username || !!parsed.password;
        } catch { return true; }
      })) return setSaveError("Enter one to twelve public HTTP or HTTPS feed addresses, one per line.");
      if (new Set(urlList).size !== urlList.length) return setSaveError("Remove duplicate feed addresses.");
      const hhmm = /^([01]\d|2[0-3]):[0-5]\d$/;
      if (payload.digest_times?.some((t) => !hhmm.test(t))) {
        return setSaveError("Use 24-hour HH:MM times for digest schedule, such as 09:00, 18:00.");
      }
      if (payload.quiet_hours) {
        const parts = payload.quiet_hours.split("-");
        if (parts.length !== 2 || !hhmm.test(parts[0]!.trim()) || !hhmm.test(parts[1]!.trim())) {
          return setSaveError("Use HH:MM-HH:MM for quiet hours, such as 22:00-07:00.");
        }
      }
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
        macro_name: kind === "feed" ? editing?.macro_name ?? undefined : macroName.trim() || undefined,
        mode,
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
        created.kind === "webhook"
          ? "Choose Webhook URL on the routine to copy its address."
          : created.next_run_at
            ? `Next: ${formatCountdownOrTime(created.next_run_at)}`
            : created.schedule,
      );
      setFilter("all");
      setSearch("");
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
      toast(res.session_id ? "Routine started" : "Routine checked", r.name);
      await load();
      if (res.session_id && onOpenSession) {
        onOpenSession(res.session_id);
      }
    } catch {
      toast("Could not start routine", "Check your connection and try again.");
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
    } catch {
      toast("Could not relay update", "Check your connection and try again.");
    } finally {
      setRelayBusyId(null);
    }
  };

  const clearCompleted = async () => {
    try {
      const res = await api.clearCompletedRoutines();
      toast("Cleared completed tasks", `${res.removed} removed`);
      await load();
    } catch {
      toast("Could not clear", "Check your connection and try again.");
    }
  };

  const q = search.trim().toLowerCase();
  const filtered = routines.filter((r) => {
    if (filter === "active" && !isActive(r)) return false;
    if (filter === "agent" && r.created_by !== "agent") return false;
    if (filter === "done" && r.enabled && r.run_count === 0) return false;
    if (q) {
      const hay = `${r.name} ${r.prompt} ${r.schedule} ${r.macro_name ?? ""}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  const activeCount = routines.filter(isActive).length;
  const selfCount = routines.filter((r) => r.created_by === "agent").length;
  const completedOnceCount = routines.filter((r) => r.kind === "once" && !r.enabled).length;

  return (
    <div className="comp-routines-panel" data-testid="computer-routines-panel">
      <Problem error={routines.length > 0 && directory.error && "Couldn’t load bot names."} onRetry={() => void directory.refetch()} />
      <Problem error={loadError} onRetry={() => void load()} />
      {!open && <div className="comp-logs-bar">
        <button ref={newButton} className="primary small" type="button" onClick={() => {
          setWatch(watchDraft(botId));
          setOpen(true);
          requestAnimationFrame(() => titleInput.current?.focus());
        }}><Plus size={14} aria-hidden />New routine</button>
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
      </div>}

      {open ? <form className="comp-routine-form" onSubmit={(e) => void submit(e)}>
        <div className="row between gap small">
          <label className="routine-type">Trigger
            <select aria-label="Trigger type" value={kind} disabled={editing?.kind === "feed"} onChange={event => {
              const next = event.target.value as typeof kind;
              if (next === "feed" && schedule === "morning") setSchedule("every_15m");
              setKind(next);
              setSaveError("");
            }}>
              <option value="once">One-time task</option>
              <option value="cron">Recurring schedule</option>
              <option value="feed">Feed watch</option>
              <option value="watch">File change</option>
              <option value="webhook">Webhook</option>
            </select>
          </label>
          <div className="row gap small">
            <button type="button" className="ghost small" disabled={saving} onClick={resetForm}>
              <X size={13} aria-hidden /> Cancel
            </button>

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
        <label className="comp-routine-field">Instructions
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
        </label>

        <details className="routine-options">
          <summary>Execution settings</summary>
          <div className="comp-routine-inputs">
          <label className="comp-routine-field">Desktop
            <select
              className="comp-routine-mode mono small"
              value={mode}
              onChange={(e) => setMode(e.target.value as "virtual" | "host" | "keep")}
              aria-label="Execution desktop mode"
            >
              <option value="keep">Keep current desktop</option>
              <option value="virtual">Virtual desktop</option>
              <option value="host">My Screen</option>
            </select>
          </label>
          <div className="muted small">{nowLocal ? "Local time · " + nowLocal : "Schedules use this computer’s clock."}</div>
          </div>
        {fullPage && (
          <div className="comp-routine-inputs">
            {kind !== "feed" && <input
              className="mono"
              aria-label="Saved macro name"
              placeholder="Optional saved macro name"
              value={macroName}
              onChange={(e) => setMacroName(e.target.value)}
            />}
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

        </details>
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
            disabled={saving || (!prompt.trim() && (kind === "feed" || !macroName.trim()))}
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
      </form> : <>

      {routines.length > 0 && <div className="row between gap small wrap">
        <div className="routine-filters" role="group" aria-label="Show routines">
          {(["all", "active", "agent", "done"] as const).map(key =>
            key === "agent" && !selfCount && filter !== key ? null :
            <button key={key} type="button" className="ghost small" aria-pressed={filter === key} onClick={() => setFilter(key)}>
              {{all: `All (${routines.length})`, active: `Scheduled (${activeCount})`, agent: `From bots (${selfCount})`, done: "History"}[key]}
            </button>
          )}
        </div>
        {(routines.length > 2 || search) && (
          <input
            className="comp-routine-search small"
            aria-label="Filter routines" placeholder="Filter routines…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        )}
      </div>}

      {loadError && !routines.length ? null : filtered.length === 0 ? (
        <div className="comp-drawer-placeholder small muted">
          {loading ? "Loading routines…" : routines.length ? "No routines match these filters." : <div className="routine-empty"><CalendarClock size={32} aria-hidden /><strong>No routines yet</strong><span>Choose New routine to schedule a task or watch a feed.</span></div>}
        </div>
      ) : (
        <div className="comp-logs-list">
          {filtered.map((r) => (
            <div key={r.id} className="comp-routine-card">
              <div className="row between gap small">
                <div className="row gap small" style={{ minWidth: 0 }}>
                  <strong className="clip routine-name">{r.name}</strong>
                  <span className="comp-log-tag mono">{r.kind === "once" ? "Once" : r.kind === "feed" ? "Feed watch" : r.kind === "watch" ? "File change" : r.schedule}</span>
                  {r.created_by === "agent" && <span className="comp-log-tag">self-scheduled</span>}
                  {r.macro_name && <span className="comp-log-tag mono">macro:{r.macro_name}</span>}

                </div>
                <Switch
                  on={isActive(r)}
                  label={`Toggle ${r.name}`}
                  onChange={(enabled) =>
                    void api
                      .toggleComputerRoutine(r.id, enabled)
                      .then(() => load(), () => toast("Couldn’t change routine status", "Check your connection and try again."))
                  }
                />
              </div>

              {r.kind === "feed" && <div className="muted small">
                {owners.get(r.bot_id ?? "taskmaster-pa") ?? (directory.data ? "Bot unavailable" : "Loading bot…")}
                {" · "}{scheduleNames.get(r.schedule) ?? r.schedule}
                {" · "}{r.watch?.sources.length ?? 0} {r.watch?.sources.some((s) => s.kind === "mcp") ? (r.watch.sources.length === 1 ? "source" : "sources") : r.watch?.sources.length === 1 ? "feed" : "feeds"}
                {" · "}{r.watch?.output === "draft" ? "Draft replies" : r.watch?.output === "page" ? "Digest page" : "Chat summary"}
                {r.watch?.digest_times?.length ? ` · Digest ${r.watch.digest_times.join(", ")}` : ""}
                {r.watch?.quiet_hours ? ` · Quiet ${r.watch.quiet_hours}` : ""}
              </div>}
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
                  {r.watch?.backoff?.paused_reason ? "Paused after failed scans" : !r.enabled
                    ? r.kind === "once" && r.run_count ? "Finished" : "Paused"
                    : r.watch?.backoff?.next_retry_at ? "Retry after " + new Date(r.watch.backoff.next_retry_at * 1000).toLocaleString()
                    : r.kind === "watch" ? "Waiting for a file change" : r.kind === "webhook" ? "Waiting for a webhook"
                    : r.next_run_at ? "Next " + formatCountdownOrTime(r.next_run_at) : "Scheduled"}
                  {r.last_status && <> · Last {r.last_status}</>}
                </span>
                <div className="row gap small">
                  {r.kind === "webhook" && r.webhook_token && (
                    <button
                      type="button"
                      className="ghost small"
                      onClick={async () => {
                        const url = `${window.location.origin}/api/computer/triggers/${r.webhook_token}`;
                        try {
                          await navigator.clipboard.writeText(url);
                          toast("Webhook URL copied");
                        } catch {
                          toast("Couldn’t copy the webhook URL. Allow clipboard access and try again.");
                        }
                      }}
                      title="Copy webhook URL"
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
                    onClick={async () => {
                      if (!await confirmDialog({ title: "Delete " + r.name + "?", body: "This stops future runs and removes the routine.", confirmLabel: "Delete", danger: true })) return;
                      await api.removeComputerRoutine(r.id).then(load, () => toast("Couldn’t delete this routine"));
                    }}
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
      {filter === "done" && (
        <section className="stack" style={{ gap: 8, marginTop: 12 }} aria-label="Execution history">
          <div className="row between gap small">
            <strong className="small">Recent executions across routines and workflows</strong>
            <button type="button" className="ghost small" disabled={historyList.isFetching} onClick={() => void historyList.refetch()}>
              <RefreshCw size={11} aria-hidden /> {historyList.isFetching ? "Loading…" : "Refresh history"}
            </button>
          </div>
          <Problem error={historyList.error && "Couldn’t load execution history."} onRetry={() => void historyList.refetch()} />
          {historyList.isPending && <p role="status" className="small muted">Loading execution history…</p>}
          {historyList.data && historyList.data.history.length === 0 && (
            <p className="small muted">No routine or workflow executions recorded yet.</p>
          )}
          {historyList.data && historyList.data.history.length > 0 && (
            <ol className="watch-results">
              {historyList.data.history.slice(0, 30).map((entry) => (
                <li key={entry.id} className="small">
                  <time className="mono muted">{entry.ran_at ? new Date(entry.ran_at * 1000).toLocaleString() : "—"}</time>
                  {" · "}<strong>{entry.name}</strong>
                  {" · "}<span className="muted">{entry.kind}</span>
                  {" · "}<span>{entry.outcome}</span>
                  {entry.summary && <span className="muted"> · {entry.summary}</span>}
                  {entry.session_id && (
                    <>
                      {" · "}
                      <button
                        type="button"
                        className="link small"
                        onClick={() => {
                          if (onOpenSession) onOpenSession(entry.session_id!);
                          else navigate(`/bots?session=${encodeURIComponent(entry.session_id!)}`);
                        }}
                      >
                        Open chat
                      </button>
                    </>
                  )}
                </li>
              ))}
            </ol>
          )}
        </section>
      )}
      </>}
    </div>
  );
}
