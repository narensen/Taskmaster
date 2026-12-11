import { useCallback, useEffect, useState } from "react";
import { Camera, Download, HardDrive, RefreshCw, Skull, Trash2 } from "lucide-react";
import { api, type ExternalSessionSummary, type OsSnapshotResult, type OsWindowInfo, type ProcessEntryView, type StorageReportView } from "../api";
import { toast } from "../overlay";
import { navigate } from "../router";

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

export function DiagnosticsStorageSection() {
  const [windows, setWindows] = useState<OsWindowInfo[]>([]);
  const [winId, setWinId] = useState<string>("");
  const [snap, setSnap] = useState<OsSnapshotResult | null>(null);
  const [snapping, setSnapping] = useState(false);

  const [procQuery, setProcQuery] = useState("");
  const [procs, setProcs] = useState<ProcessEntryView[]>([]);
  const [storage, setStorage] = useState<StorageReportView | null>(null);
  const [cleaning, setCleaning] = useState(false);
  const [extSessions, setExtSessions] = useState<ExternalSessionSummary[]>([]);
  const [importingId, setImportingId] = useState<string | null>(null);

  const loadAll = useCallback(async () => {
    const [w, p, s, ex] = await Promise.allSettled([
      api.osWindows(),
      api.processes(procQuery, 40),
      api.storageReport(),
      api.externalSessions(25),
    ]);
    if (w.status === "fulfilled") setWindows(w.value);
    if (p.status === "fulfilled") setProcs(p.value);
    if (s.status === "fulfilled") setStorage(s.value);
    if (ex.status === "fulfilled") setExtSessions(ex.value);
  }, [procQuery]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  const takeSnapshot = async () => {
    setSnapping(true);
    try {
      const res = await api.osSnapshot({
        mode: winId ? "window" : "screen",
        window_id: winId || undefined,
        attach_data_url: true,
      });
      setSnap(res);
      if (!res.ok) toast("Snapshot note", res.note ?? "Could not capture OS screen");
    } catch (e) {
      toast("Snapshot failed", String(e));
    } finally {
      setSnapping(false);
    }
  };

  const cleanup = async (actions: string[]) => {
    setCleaning(true);
    try {
      const rep = await api.storageCleanup(actions);
      toast(
        "Cleanup complete",
        `Worktrees: ${rep.pruned_worktrees}, DBs: ${rep.vacuumed_dbs}, Logs: ${rep.trimmed_logs} (${formatBytes(rep.reclaimed_bytes)})`,
      );
      void loadAll();
    } catch (e) {
      toast("Cleanup failed", String(e));
    } finally {
      setCleaning(false);
    }
  };

  return (
    <section id="diagnostics" className="settings-section" aria-labelledby="h-diagnostics">
      <div className="settings-head">
        <div className="row between gap wrap">
          <div>
            <h2 className="section-title" id="h-diagnostics">Desktop SnapShot, Processes &amp; Storage</h2>
            <p className="muted small">Capture OS window screenshots, inspect live processes &amp; I/O, and reclaim orphaned worktrees or database space.</p>
          </div>
          <button type="button" className="ghost small" onClick={() => void loadAll()}>
            <RefreshCw size={12} aria-hidden /> Refresh
          </button>
        </div>
      </div>

      <div className="settings-body stack" style={{ gap: 14 }}>
        <div className="card stack" style={{ gap: 8 }}>
          <div className="row between gap wrap">
            <strong className="small">Desktop OS SnapShot</strong>
            <div className="row gap wrap">
              <select aria-label="Target window" value={winId} onChange={(e) => setWinId(e.target.value)}>
                <option value="">Whole screen</option>
                {windows.map((w) => (
                  <option key={w.id} value={w.id}>
                    {w.title.slice(0, 48)} (pid {w.pid})
                  </option>
                ))}
              </select>
              <button type="button" className="btn small" disabled={snapping} onClick={() => void takeSnapshot()} data-testid="os-snapshot-btn">
                <Camera size={12} aria-hidden /> {snapping ? "Capturing…" : "Capture SnapShot"}
              </button>
            </div>
          </div>
          {snap?.note && !snap.ok && <div className="muted small">{snap.note}</div>}
          {snap?.ok && snap.data_url && (
            <div className="stack" style={{ gap: 6 }}>
              <div className="small muted mono">{snap.path} ({formatBytes(snap.bytes)})</div>
              <img src={snap.data_url} alt="OS SnapShot" style={{ maxWidth: "100%", maxHeight: 280, objectFit: "contain", borderRadius: 4, border: "1px solid var(--line)" }} />
            </div>
          )}
        </div>

        <div className="card stack" style={{ gap: 8 }}>
          <div className="row between gap wrap">
            <div className="row gap">
              <HardDrive size={14} aria-hidden />
              <strong className="small">Workspace Storage</strong>
              {storage && <span className="small muted mono">{formatBytes(storage.total_bytes)}</span>}
            </div>
            <div className="row gap wrap">
              <button type="button" className="small" disabled={cleaning} onClick={() => void cleanup(["prune_worktrees"])}>
                <Trash2 size={12} aria-hidden /> Prune worktrees ({storage?.orphaned_worktrees.length ?? 0})
              </button>
              <button type="button" className="small" disabled={cleaning} onClick={() => void cleanup(["vacuum_db"])}>
                Vacuum SQLite
              </button>
              <button type="button" className="small" disabled={cleaning} onClick={() => void cleanup(["trim_logs"])}>
                Trim logs
              </button>
            </div>
          </div>
          {storage && (
            <div className="row gap wrap small mono muted">
              <span>Worktrees: {formatBytes(storage.worktrees_bytes)}</span>
              <span>· Runs: {formatBytes(storage.runs_bytes)}</span>
              <span>· SQLite: {formatBytes(storage.db_bytes)}</span>
              <span>· Logs: {formatBytes(storage.logs_bytes)}</span>
              <span>· Snapshots: {formatBytes(storage.snapshots_bytes)}</span>
            </div>
          )}
        </div>

        <div className="card stack" style={{ gap: 8 }}>
          <div className="row between gap wrap">
            <strong className="small">Live Processes ({procs.length})</strong>
            <input
              value={procQuery}
              onChange={(e) => setProcQuery(e.target.value)}
              placeholder="Filter by PID or command…"
              aria-label="Filter processes"
              style={{ width: 220 }}
            />
          </div>
          <div className="diag-proc-list">
            {procs.slice(0, 15).map((pr) => (
              <div key={pr.pid} className="diag-proc-row">
                <span className="mono small" style={{ width: 64 }}>{pr.pid}</span>
                <span className="small strong clip" style={{ flex: 1 }}>{pr.name}</span>
                <span className="small muted mono">{Math.round(pr.rss_kb / 1024)} MiB</span>
                <span className="small muted mono">{pr.threads}T</span>
                <button
                  type="button"
                  className="ghost small"
                  title="Send SIGTERM"
                  onClick={() =>
                    void api
                      .signalProcess(pr.pid, "TERM")
                      .then(() => {
                        toast("Sent SIGTERM", `${pr.name} (${pr.pid})`);
                        void loadAll();
                      })
                      .catch((e) => toast("Signal failed", String(e)))
                  }
                >
                  <Skull size={12} aria-hidden />
                </button>
              </div>
            ))}
          </div>
        </div>

        <div className="card stack" style={{ gap: 8 }} data-testid="external-cli-import">
          <div className="row between gap wrap">
            <div>
              <strong className="small">Import External CLI Sessions ({extSessions.length})</strong>
              <div className="muted small">Import Claude Code (`~/.claude/projects`) or Codex CLI (`~/.codex/sessions`) transcripts as searchable runs.</div>
            </div>
          </div>
          {extSessions.length === 0 ? (
            <p className="muted small">No external CLI session transcripts detected in home directory.</p>
          ) : (
            <div className="diag-proc-list">
              {extSessions.slice(0, 12).map((es) => (
                <div key={`${es.source}:${es.id}`} className="diag-proc-row">
                  <span className="badge quiet">{es.source}</span>
                  <span className="small strong clip" style={{ flex: 1 }} title={es.preview}>
                    {es.title}
                  </span>
                  <span className="small muted mono">{es.message_count} msgs</span>
                  <button
                    type="button"
                    className="small"
                    disabled={importingId === es.id}
                    onClick={() => {
                      setImportingId(es.id);
                      void api
                        .importExternalSession({ source: es.source, id: es.id })
                        .then((r) => {
                          toast("Session imported", r.run_id);
                          navigate(`/runs/${encodeURIComponent(r.run_id)}`);
                        })
                        .catch((err) => toast("Import failed", err instanceof Error ? err.message : String(err)))
                        .finally(() => setImportingId(null));
                    }}
                  >
                    <Download size={12} aria-hidden /> {importingId === es.id ? "Importing…" : "Import"}
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
