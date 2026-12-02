import { useCallback, useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { api, type ComputerLogsReport, type ComputerSessionLog } from "../api";
import { confirmDialog, toast } from "../overlay";

function fmtMs(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const rem = Math.round(s % 60);
  return `${m}m ${rem}s`;
}

function fmtShortTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 19);
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

function buildDiagnosticMarkdown(report: ComputerLogsReport): string {
  const st = report.stats;
  const lines: string[] = [
    `# Taskmaster Computer Use Diagnostic Report`,
    `- Log file: \`${report.path ?? "n/a"}\``,
    `- Sessions: ${st.total_sessions} total (${st.done_sessions} done, ${st.failed_sessions} failed, ${st.cancelled_sessions} cancelled, ${st.unverified_sessions} unverified)`,
    `- Averages: ${fmtMs(st.avg_duration_ms)} / task, ${st.avg_steps.toFixed(1)} steps / task`,
    `- Counters: ${st.total_errors} tool errors, ${st.total_ocr_misses} OCR misses, ${st.total_circuit_breakers} circuit breakers, ${st.total_read_file_offloads} offloaded read_file turns`,
  ];
  if (st.top_issues.length > 0) {
    lines.push(
      `- Top issues: ${st.top_issues.map((i) => `\`${i.tag}\` (${i.count})`).join(", ")}`,
    );
  }
  if (st.top_errors.length > 0) {
    lines.push("", "## Recurring errors");
    for (const e of st.top_errors) {
      lines.push(`- (${e.count}x) ${e.message}`);
    }
  }
  if (report.sessions.length > 0) {
    lines.push("", `## Recent sessions (${Math.min(report.sessions.length, 15)})`);
    for (const s of report.sessions.slice(0, 15)) {
      const tags = s.issues.length > 0 ? ` [${s.issues.join(", ")}]` : "";
      lines.push(
        `### ${s.session_id} — ${s.status} (${fmtMs(s.duration_ms)}, ${s.step_count} steps, ${s.mode}, ${s.model || s.harness})${tags}`,
      );
      lines.push(`Task: ${s.task}`);
      if (s.error) lines.push(`Error: ${s.error}`);
      if (s.verification_note && s.verified === false) lines.push(`Verify: ${s.verification_note}`);
      const interesting = s.steps.filter((step) => !step.ok || step.issue_tag || step.duration_ms >= 3000);
      const shown = interesting.length > 0 ? interesting : s.steps.slice(-6);
      for (const step of shown) {
        const tag = step.issue_tag ? ` [${step.issue_tag}]` : "";
        lines.push(
          `  - #${step.seq} ${step.tool}/${step.action} (${fmtMs(step.duration_ms)})${tag}: ${step.summary}${step.result_preview ? ` -> ${step.result_preview}` : ""}`,
        );
      }
    }
  }
  return lines.join("\n");
}

export function ComputerLogsPanel({ refreshKey = 0 }: { refreshKey?: number }) {
  const [report, setReport] = useState<ComputerLogsReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [onlyIssues, setOnlyIssues] = useState(false);
  const [issueFilter, setIssueFilter] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const data = await api.computerLogs({
        limit: 80,
        only_issues: onlyIssues,
        issue: issueFilter ?? undefined,
      });
      setReport(data);
    } catch (err) {
      toast(err instanceof Error ? err.message : "Could not load computer logs");
    } finally {
      setLoading(false);
    }
  }, [onlyIssues, issueFilter]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  const copySummary = async () => {
    if (!report) return;
    try {
      await navigator.clipboard.writeText(buildDiagnosticMarkdown(report));
      toast("Diagnostic report copied");
    } catch {
      toast("Could not copy to clipboard");
    }
  };

  const downloadJsonl = async () => {
    try {
      const text = await api.exportComputerLogs();
      const blob = new Blob([text], { type: "application/x-ndjson;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = "taskmaster-computer-logs.jsonl";
      a.click();
      URL.revokeObjectURL(url);
      toast("Exported computer-logs.jsonl");
    } catch (err) {
      toast(err instanceof Error ? err.message : "Export failed");
    }
  };

  const clearAll = async () => {
    const ok = await confirmDialog({
      title: "Clear collected computer logs?",
      body: "This removes all saved diagnostic traces in computer-logs.jsonl. Chat history stays intact.",
      confirmLabel: "Clear logs",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.clearComputerLogs();
      setExpanded({});
      await load();
      toast("Computer logs cleared");
    } catch (err) {
      toast(err instanceof Error ? err.message : "Could not clear logs");
    }
  };

  const toggleExpand = (sid: string) =>
    setExpanded((prev) => ({ ...prev, [sid]: !prev[sid] }));

  const stats = report?.stats;
  const sessions: ComputerSessionLog[] = report?.sessions ?? [];

  return (
    <div className="comp-logs-panel">
      {/* Toolbar */}
      <div className="comp-logs-bar">
        <div className="row gap">
          <button
            type="button"
            className="ghost small"
            disabled={loading}
            onClick={() => void load()}
            title="Refresh collected logs"
          >
            <RefreshCw size={11} /> {loading ? "Loading…" : "Refresh"}
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={!report || stats?.total_sessions === 0}
            onClick={() => void copySummary()}
            title="Copy Markdown diagnostic summary for debugging"
          >
            <Copy size={11} /> Copy report
          </button>
          <button
            type="button"
            className="ghost small"
            disabled={!report || stats?.total_sessions === 0}
            onClick={() => void downloadJsonl()}
            title="Download full JSONL trace log"
          >
            <Download size={11} /> .jsonl
          </button>
        </div>
        <button
          type="button"
          className="ghost small"
          disabled={!report || stats?.total_sessions === 0}
          onClick={() => void clearAll()}
          title="Clear collected logs"
        >
          <Trash2 size={11} /> Clear
        </button>
      </div>

      {/* Aggregate metrics */}
      {stats && (
        <div className="comp-logs-stats">
          <div className="comp-logs-stat">
            <span className="comp-logs-stat-label">Tasks</span>
            <span className="comp-logs-stat-val mono">{stats.total_sessions}</span>
            <span className="comp-logs-stat-sub">
              {stats.done_sessions} ok · {stats.failed_sessions} fail
            </span>
          </div>
          <div className="comp-logs-stat">
            <span className="comp-logs-stat-label">Avg time</span>
            <span className="comp-logs-stat-val mono">{fmtMs(stats.avg_duration_ms)}</span>
            <span className="comp-logs-stat-sub">{stats.avg_steps.toFixed(1)} steps/task</span>
          </div>
          <div className="comp-logs-stat">
            <span className="comp-logs-stat-label">Errors / OCR</span>
            <span className="comp-logs-stat-val mono">
              {stats.total_errors} / {stats.total_ocr_misses}
            </span>
            <span className="comp-logs-stat-sub">{stats.total_circuit_breakers} breakers</span>
          </div>
          <div className="comp-logs-stat">
            <span className="comp-logs-stat-label">Unverified</span>
            <span className="comp-logs-stat-val mono">{stats.unverified_sessions}</span>
            <span className="comp-logs-stat-sub">{stats.total_read_file_offloads} file reads</span>
          </div>
        </div>
      )}

      {/* Filter pills */}
      <div className="comp-logs-filters">
        <button
          type="button"
          className={`comp-log-chip ${!onlyIssues && !issueFilter ? "is-on" : ""}`}
          onClick={() => {
            setOnlyIssues(false);
            setIssueFilter(null);
          }}
        >
          All
        </button>
        <button
          type="button"
          className={`comp-log-chip ${onlyIssues && !issueFilter ? "is-on" : ""}`}
          onClick={() => {
            setOnlyIssues(true);
            setIssueFilter(null);
          }}
        >
          Issues only
        </button>
        {stats?.top_issues.map((item) => (
          <button
            key={item.tag}
            type="button"
            className={`comp-log-chip mono ${issueFilter === item.tag ? "is-on" : ""}`}
            onClick={() => {
              setOnlyIssues(false);
              setIssueFilter((cur) => (cur === item.tag ? null : item.tag));
            }}
          >
            {item.tag} ({item.count})
          </button>
        ))}
      </div>

      {/* Recurring errors */}
      {stats && stats.top_errors.length > 0 && (
        <div className="comp-logs-errors">
          <div className="small muted">Top recurring errors</div>
          <ul className="comp-logs-err-list mono">
            {stats.top_errors.slice(0, 5).map((e) => (
              <li key={e.message}>
                <span className="comp-logs-err-cnt">{e.count}x</span>
                <span className="clip">{e.message}</span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {/* Session traces */}
      {sessions.length === 0 ? (
        <div className="comp-drawer-placeholder small muted">
          {stats && stats.total_sessions > 0
            ? "No sessions match this filter."
            : "No collected task traces yet. Run a Computer task and every step's timing, inputs, OCR hits, and errors will appear here."}
        </div>
      ) : (
        <div className="comp-logs-list">
          {sessions.map((s) => {
            const isOpen = Boolean(expanded[s.session_id]);
            return (
              <div key={s.session_id} className="comp-log-session">
                <button
                  type="button"
                  className="comp-log-session-head"
                  onClick={() => toggleExpand(s.session_id)}
                  aria-expanded={isOpen}
                >
                  <span className="comp-log-chevron">
                    {isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                  </span>
                  <div className="comp-log-session-main">
                    <div className="comp-log-session-title clip">{s.task}</div>
                    <div className="comp-log-session-meta mono">
                      <span className={`comp-log-status is-${s.status}`}>{s.status}</span>
                      <span>{fmtMs(s.duration_ms)}</span>
                      <span>{s.step_count} steps</span>
                      <span>{s.mode}</span>
                      <span>{fmtShortTime(s.ts)}</span>
                    </div>
                    {s.issues.length > 0 && (
                      <div className="comp-log-tag-row mono">
                        {s.issues.map((tag) => (
                          <span key={tag} className="comp-log-tag">
                            {tag}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                </button>

                {isOpen && (
                  <div className="comp-log-session-body mono">
                    <div className="comp-log-kv">
                      <span>id: {s.session_id}</span>
                      <span>model: {s.model || s.harness}</span>
                      <span>
                        screens: {s.screen_count} · acts: {s.act_count} · reads: {s.read_file_count}
                      </span>
                    </div>
                    {s.error && <div className="comp-log-note">error: {s.error}</div>}
                    {s.verification_note && (
                      <div className="comp-log-note">
                        verify ({s.verified ? "ok" : "warn"}): {s.verification_note}
                      </div>
                    )}
                    {s.steps.length === 0 ? (
                      <div className="small muted">No tool calls recorded for this session.</div>
                    ) : (
                      <ol className="comp-log-steps">
                        {s.steps.map((st) => (
                          <li
                            key={`${st.seq}-${st.ts}`}
                            className={`comp-log-step ${!st.ok || st.issue_tag ? "has-issue" : ""}`}
                          >
                            <div className="comp-log-step-top">
                              <span className="muted">#{st.seq}</span>
                              <span className="strong">
                                {st.tool}/{st.action}
                              </span>
                              <span className="muted">{fmtMs(st.duration_ms)}</span>
                              {st.issue_tag && (
                                <span className="comp-log-tag">{st.issue_tag}</span>
                              )}
                            </div>
                            <div className="comp-log-step-sum">{st.summary}</div>
                            {st.result_preview && (
                              <div className="comp-log-step-res">{st.result_preview}</div>
                            )}
                          </li>
                        ))}
                      </ol>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {report?.path && (
        <div className="comp-logs-foot mono">
          <span className="clip" title={report.path}>
            {report.path}
          </span>
          <button
            type="button"
            className="ghost small"
            onClick={() => {
              void navigator.clipboard.writeText(report.path ?? "");
              toast("Log path copied");
            }}
          >
            <Copy size={10} />
          </button>
        </div>
      )}
    </div>
  );
}
