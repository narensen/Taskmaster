// Project transfer: send this project's committed Git history to a configured
// SSH host. The transfer is explicit and one project at a time.

import { useState } from "react";
import { Send } from "lucide-react";
import { workspaceCall } from "../workspaceCall";
import { Problem, useLoad } from "../ui";
import "./ProjectTransfer.css";

export interface HandoffTarget {
  name: string;
  host: string;
  destination: string;
}

interface TargetsResponse {
  targets: HandoffTarget[];
}

interface TransferResponse {
  commit: string;
  destination: string;
}

interface TransferResult {
  commit: string;
  destination: string;
  target: string;
}

const HANDOFF_CONFIG = `[
  {
    "project": "/home/you/Taskmaster",
    "name": "studio",
    "host": "studio-ssh",
    "script": "/home/you/Taskmaster/scripts/handoff/handoff.py",
    "destination": "/home/you/projects/my-project"
  }
]`;

function TargetSetup() {
  return (
    <div className="project-transfer-setup" data-testid="project-transfer-setup">
      <p className="small">
        No transfer targets are configured yet. Add a JSON array to{" "}
        <code className="mono">~/.taskmaster/handoff-targets.json</code> with an entry for each host:
      </p>
      <pre className="project-transfer-config mono">{HANDOFF_CONFIG}</pre>
      <ul className="project-transfer-facts">
        <li>
          <code className="mono">project</code> is this project’s local path; targets apply to the matching project.
        </li>
        <li>
          <code className="mono">name</code> is the label shown here.
        </li>
        <li>
          <code className="mono">host</code> is a plain SSH alias from your SSH config (no{" "}
          <code className="mono">user@</code> or extra options). It must already be trusted in{" "}
          <code className="mono">known_hosts</code> and sign in non-interactively.
        </li>
        <li>
          <code className="mono">script</code> and <code className="mono">destination</code> are absolute remote paths:
          the existing <code className="mono">handoff.py</code> on that host, and the new project directory to create.
        </li>
      </ul>
    </div>
  );
}

export function ProjectTransfer() {
  const loaded = useLoad<TargetsResponse>(
    () => workspaceCall<TargetsResponse>("/api/workspace/handoff", { action: "targets" }),
    [],
  );
  const targets = loaded.data?.targets ?? [];
  const [picked, setPicked] = useState("");
  const [confirmedTarget, setConfirmedTarget] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [result, setResult] = useState<TransferResult | null>(null);

  const selected = targets.find((target) => target.name === picked) ?? targets[0] ?? null;
  const confirmed = selected !== null && confirmedTarget === selected.name;

  const chooseTarget = (name: string) => {
    setPicked(name);
    setConfirmedTarget(null);
    setResult(null);
    setError(null);
  };

  const transfer = async () => {
    if (!selected || !confirmed || busy) return;
    const targetName = selected.name;
    setBusy(true);
    setError(null);
    setResult(null);
    try {
      const answer = await workspaceCall<TransferResponse>("/api/workspace/handoff", {
        action: "transfer",
        name: targetName,
      });
      setResult({ commit: answer.commit, destination: answer.destination, target: targetName });
      setConfirmedTarget(null);
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section
      className="settings-section connect-card project-transfer"
      id="transfer"
      aria-labelledby="h-transfer"
      data-testid="project-transfer"
    >
      <div className="settings-head">
        <h2 className="section-title connect-title" id="h-transfer">
          <Send size={15} aria-hidden /> Project transfer
        </h2>
        <p className="muted small">
          Send this project’s committed Git history to a configured remote host. Dirty projects are refused, and ongoing
          tasks stay put.
        </p>
      </div>
      <div className="settings-body">
        {loaded.loading && !loaded.data && <p role="status">Loading transfer targets…</p>}
        <Problem
          error={loaded.error && (loaded.error instanceof Error ? loaded.error.message : String(loaded.error))}
          onRetry={() => void loaded.reload()}
        />
        {!loaded.loading && loaded.data && targets.length === 0 && <TargetSetup />}
        {targets.length > 0 && selected && (
          <div className="project-transfer-form">
            <label className="project-transfer-field">
              <span>Destination target</span>
              <select
                value={selected.name}
                disabled={busy}
                aria-label="Transfer target"
                data-testid="project-transfer-target"
                onChange={(event) => chooseTarget(event.target.value)}
              >
                {targets.map((target) => (
                  <option key={target.name} value={target.name}>
                    {target.name}
                  </option>
                ))}
              </select>
            </label>

            <div className="project-transfer-selected" data-testid="project-transfer-selected" aria-live="polite">
              <div className="project-transfer-selected-head">
                <span className="muted small">Selected target</span>
                <strong>{selected.name}</strong>
              </div>
              <dl className="project-transfer-facts">
                <div>
                  <dt>SSH host</dt>
                  <dd className="mono">{selected.host}</dd>
                </div>
                <div>
                  <dt>Remote destination</dt>
                  <dd className="mono">{selected.destination}</dd>
                </div>
              </dl>
            </div>

            <label className="project-transfer-confirm">
              <input
                type="checkbox"
                checked={confirmed}
                disabled={busy}
                data-testid="project-transfer-confirm"
                onChange={(event) => setConfirmedTarget(event.target.checked ? selected.name : null)}
              />
              <span>
                I understand that all committed history in this project is sent to the remote host{" "}
                <strong className="mono">{selected.host}</strong> at{" "}
                <strong className="mono">{selected.destination}</strong>.
              </span>
            </label>

            <ul className="project-transfer-notes">
              <li>Only committed history is sent. Uncommitted and untracked files are never included.</li>
              <li>A dirty project is refused; commit or stash changes before transferring.</li>
              <li>Ongoing tasks stay put on this machine and are not moved, paused, or stopped.</li>
              <li>The destination must be new or empty; existing non-empty directories are refused.</li>
            </ul>

            <div className="project-transfer-actions">
              <button
                type="button"
                className="primary small"
                disabled={busy || !confirmed}
                onClick={() => void transfer()}
                data-testid="project-transfer-submit"
              >
                {busy ? "Transferring…" : "Transfer project"}
              </button>
            </div>

            <Problem error={error && (error instanceof Error ? error.message : String(error))} />

            {result && (
              <div className="project-transfer-result" role="status" data-testid="project-transfer-result">
                <strong>Transfer complete</strong>
                <p className="small">
                  Commit <code className="mono">{result.commit}</code> was transferred to{" "}
                  <code className="mono">{result.destination}</code> for {result.target}.
                </p>
              </div>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
