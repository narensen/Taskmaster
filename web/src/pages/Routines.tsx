import { useCallback, useEffect, useState } from "react";
import { Clock, Play, RefreshCw, Settings as SettingsIcon, Trash2 } from "lucide-react";
import { api, type SavedMacro } from "../api";
import { ComputerRoutinesPanel } from "../components/ComputerRoutinesPanel";
import { ComputerSettingsPanel } from "../components/ComputerSettingsPanel";
import { toast } from "../overlay";
import { navigate } from "../router";
import { SchedulesSection } from "../settings/OpsPanels";

type RoutinesTab = "computer" | "code" | "macros" | "settings";

export function Routines() {
  const [tab, setTab] = useState<RoutinesTab>(() => {
    const raw = new URLSearchParams(window.location.search).get("tab");
    if (raw === "code" || raw === "macros" || raw === "settings") return raw;
    return "computer";
  });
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
            onClick={() => navigate("/computer")}
          >
            Back to Computer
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
