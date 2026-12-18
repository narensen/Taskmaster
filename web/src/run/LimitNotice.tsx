// A provider stopped the turn. The sentence is the error. The raw reply stays folded.

import { useId, useState } from "react";
import { api, type BudgetGuard, type RoleName, type RunLimit } from "../api";
import { ProviderPicker } from "../components/ProviderPicker";
import { toast } from "../overlay";
import type { RoleDefault } from "../prefs";
import { useProviders, useSettings } from "../query";
import { rememberChoice, savedChoice } from "../rolechoice";
import { Link } from "../router";

const ROLES: Record<string, RoleName> = {
  master: "master",
  worker: "worker",
  mid: "mid",
  reviewer: "reviewer",
  verifier: "verifier",
};

export function LimitNotice({ id, limit, message, onDone }: { id: string; limit: RunLimit; message: string; onDone: () => void }) {
  const [raw, setRaw] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [busy, setBusy] = useState(false);
  const [switchedLabel, setSwitchedLabel] = useState<string | null>(null);
  const rawId = useId();
  const switchId = useId();
  const providers = useProviders();
  const settings = useSettings();
  const role = ROLES[limit.role.toLowerCase()] ?? "master";
  const saved = savedChoice(settings.data);

  const retry = () => {
    setBusy(true);
    api.resume(id).then(
      () => {
        setBusy(false);
        onDone();
      },
      (err) => {
        setBusy(false);
        toast("Could not retry", err instanceof Error ? err.message : String(err));
      },
    );
  };

  const save = async (pick: RoleDefault) => {
    const label = `${pick.harness}${pick.model ? ` · ${pick.model}` : ""}`;
    try {
      await api.switchRoles(id, { roles: { [role]: pick.harness }, models: { [role]: pick.model ?? "" } });
      await rememberChoice({ ...saved, [role]: pick }).catch(() => undefined);
      setSwitchedLabel(label);
      setSwitching(false);
      toast(`Switched ${limit.role} for this run`, `Click Retry to resume with ${label}.`, 3500);
    } catch (err) {
      toast("The choice was not applied", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="limit-note" data-testid="limit">
      <p>{message}</p>
      {switchedLabel && (
        <p className="small muted">
          Next retry for <strong>{limit.role}</strong> will use <span className="mono">{switchedLabel}</span>.
        </p>
      )}
      <div className="limit-actions">
        {/not installed|not set up|sign in|logged in|unauthorized|authentication/i.test(message) && (
          <Link to="/providers" className="button small">
            Set up / Sign in
          </Link>
        )}
        <button
          type="button"
          className="small"
          aria-expanded={switching}
          aria-controls={switchId}
          onClick={() => setSwitching((open) => !open)}
        >
          Switch provider for this role
        </button>
        <button type="button" className="small" onClick={retry} disabled={busy}>
          {busy ? "Retrying…" : "Retry"}
        </button>
        {limit.raw && (
          <button
            type="button"
            className="small"
            aria-expanded={raw}
            aria-controls={rawId}
            onClick={() => setRaw((open) => !open)}
          >
            {raw ? "Hide the reply" : "Show the reply"}
          </button>
        )}
        <div id={switchId} className="limit-switch" hidden={!switching}>
          {switching && (
            <ProviderPicker
              label={`${limit.role} provider`}
              providers={providers.data ?? []}
              loading={providers.isLoading && !providers.data}
              value={saved[role] ?? null}
              onChange={(p) => void save(p)}
            />
          )}
        </div>
      </div>
      <div id={rawId} hidden={!raw}>
        {raw && <pre className="step-io">{limit.raw}</pre>}
      </div>
    </div>
  );
}

/** Pause card when spend reaches 2x the plan estimate: Continue, Switch provider, or Stop. */
export function BudgetGuardNotice({
  id,
  guard,
  onDone,
}: {
  id: string;
  guard: BudgetGuard;
  onDone: () => void;
}) {
  const [switching, setSwitching] = useState(false);
  const [busy, setBusy] = useState(false);
  const [switchedLabel, setSwitchedLabel] = useState<string | null>(null);
  const switchId = useId();
  const providers = useProviders();
  const settings = useSettings();
  const saved = savedChoice(settings.data);

  const cont = () => {
    setBusy(true);
    api.resume(id, { override_budget: true }).then(
      () => {
        setBusy(false);
        onDone();
      },
      (err) => {
        setBusy(false);
        toast("Could not continue", err instanceof Error ? err.message : String(err));
      },
    );
  };

  const stop = () => {
    setBusy(true);
    api.cancel(id).then(
      () => {
        setBusy(false);
        onDone();
      },
      (err) => {
        setBusy(false);
        toast("Could not stop", err instanceof Error ? err.message : String(err));
      },
    );
  };

  const switchWorker = async (pick: RoleDefault) => {
    const label = `${pick.harness}${pick.model ? ` · ${pick.model}` : ""}`;
    try {
      await api.switchRoles(id, { roles: { worker: pick.harness }, models: { worker: pick.model ?? "" } });
      await rememberChoice({ ...saved, worker: pick }).catch(() => undefined);
      setSwitchedLabel(label);
      setSwitching(false);
      toast("Switched worker provider for this run", `Click Continue to resume with ${label}.`, 3500);
    } catch (err) {
      toast("The choice was not applied", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="limit-note" data-testid="budget-guard">
      <p>{guard.sentence}</p>
      {switchedLabel && (
        <p className="small muted">
          Next continue for <strong>worker</strong> will use <span className="mono">{switchedLabel}</span>.
        </p>
      )}
      <div className="limit-actions">
        <button type="button" className="small" onClick={cont} disabled={busy}>
          Continue
        </button>
        <button
          type="button"
          className="small"
          aria-expanded={switching}
          aria-controls={switchId}
          onClick={() => setSwitching((open) => !open)}
          disabled={busy}
        >
          Switch provider
        </button>
        <button type="button" className="small" onClick={stop} disabled={busy}>
          Stop
        </button>
        <div id={switchId} className="limit-switch" hidden={!switching}>
          {switching && (
            <ProviderPicker
              label="worker provider"
              providers={providers.data ?? []}
              loading={providers.isLoading && !providers.data}
              value={saved.worker ?? null}
              onChange={(p) => void switchWorker(p)}
            />
          )}
        </div>
      </div>
    </div>
  );
}
