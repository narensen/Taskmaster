// The four seats of a run, each with its provider and model, changed in place before the
// run starts. A quiet switch keeps the choice for the project.

import { useEffect, useMemo, useRef, useState } from "react";
import { Sparkles } from "lucide-react";
import { api, type Provider, type ProviderStatus } from "../api";
import { RoleMark } from "../marks";
import { refreshProvider } from "../query";
import { SEATS, problemWith, seatChoice, suggestLineup, type Choice, type Seat } from "../rolechoice";
import type { RoleDefault } from "../prefs";
import { ProviderPicker } from "./ProviderPicker";

function harnessLine(provider: ProviderStatus): string {
  if (!provider.installed) return `${provider.name} is not installed.`;
  if (provider.signed_in === true) {
    return provider.account ? `${provider.name} is installed and signed in as ${provider.account}.` : `${provider.name} is installed and signed in.`;
  }
  if (provider.signed_in === false) return `${provider.name} is installed and not signed in.`;
  return `${provider.name} is installed.`;
}

export function RoleDeck({
  choice,
  providers,
  loading,
  onSeat,
  remember,
  onRemember,
  fresh,
  missing,
}: {
  choice: Choice;
  providers: Provider[];
  loading: boolean;
  onSeat: (seat: Seat, pick: RoleDefault) => void;
  remember?: boolean;
  onRemember?: (on: boolean) => void;
  fresh?: boolean;
  missing: Seat[];
}) {
  const [harness, setHarness] = useState<ProviderStatus[] | null>(null);
  const suggested = useMemo(() => suggestLineup(providers), [providers]);
  const allMatchSuggested = useMemo(() => {
    if (!suggested) return false;
    return SEATS.every((s) => {
      const cur = seatChoice(choice, s.id);
      const rec = suggested[s.id].pick;
      return cur?.harness === rec.harness && (cur?.model ?? null) === (rec.model ?? null);
    });
  }, [choice, suggested]);
  const applyAllSuggested = () => {
    if (!suggested) return;
    for (const s of SEATS) onSeat(s.id, suggested[s.id].pick);
  };
  useEffect(() => {
    if (!fresh) return;
    let gone = false;
    api.setup().then(
      (report) => {
        if (!gone) setHarness(report.providers);
      },
      () => {
        if (!gone) setHarness([]);
      },
    );
    return () => {
      gone = true;
    };
  }, [fresh]);
  const refreshed = useRef(new Set<string>());
  useEffect(() => {
    const seen = new Set<string>();
    for (const seat of SEATS) {
      const pick = seatChoice(choice, seat.id);
      if (!pick?.harness || !pick.model || seen.has(pick.harness)) continue;
      seen.add(pick.harness);
      const key = `${pick.harness}:${pick.model}`;
      if (refreshed.current.has(key)) continue;
      refreshed.current.add(key);
      void refreshProvider(pick.harness).catch(() => undefined);
    }
  }, [choice]);
  useEffect(() => {
    for (const seat of SEATS) {
      const pick = seatChoice(choice, seat.id);
      if (!pick?.model) continue;
      const provider = providers.find((item) => item.id === pick.harness);
      if (!provider || provider.models.length === 0) continue;
      if (provider.models.some((model) => model.id === pick.model)) continue;
      onSeat(seat.id, { harness: pick.harness, model: null });
    }
  }, [choice, providers, onSeat]);
  return (
    <section className="role-deck" aria-label="Who plays each role">
      {fresh && missing.length > 0 && (
        <p className="deck-ask">
          Pick a provider for each role. Taskmaster keeps your answer for this project, so you only do this once.
        </p>
      )}
      {fresh && harness && harness.length > 0 && (
        <ul className="deck-harness" data-testid="harness-state">
          {harness.map((provider) => (
            <li key={provider.id}>{harnessLine(provider)}</li>
          ))}
        </ul>
      )}
      {suggested && (
        <div className="deck-suggest-bar">
          <span className="deck-suggest-copy small muted">
            <Sparkles size={12} aria-hidden /> Suggested lineup for Orchestrator, Mid, Worker &amp; Reviewer
          </span>
          <button
            type="button"
            className="ghost small"
            data-testid="apply-suggested-roles"
            disabled={allMatchSuggested}
            onClick={applyAllSuggested}
          >
            {allMatchSuggested ? "Suggested active" : "Apply all suggested"}
          </button>
        </div>
      )}
      <div className="deck-grid">
        {SEATS.map((seat) => {
          const pick = seatChoice(choice, seat.id);
          const rec = suggested?.[seat.id];
          const matchesRec = Boolean(rec && pick?.harness === rec.pick.harness && (pick?.model ?? null) === (rec.pick.model ?? null));
          const split = seat.id === "checker" && choice.reviewer && choice.verifier && (choice.reviewer.harness !== choice.verifier.harness || choice.reviewer.model !== choice.verifier.model);
          const problem = providers.length ? problemWith(providers, pick) : null;
          const role = seat.id === "checker" ? "verifier" : seat.id;
          return (
            <div key={seat.id} className={`seat ${!pick ? "unset" : ""} ${problem && pick ? "bad" : ""}`}>
              <div className="seat-head">
                <RoleMark role={role} size={13} />
                <span className="seat-name">{seat.label}</span>
              </div>
              <ProviderPicker label={`${seat.label} provider`} providers={providers} loading={loading} value={pick} onChange={(p) => onSeat(seat.id, p)} />
              {rec && !matchesRec && (
                <button
                  type="button"
                  className="seat-suggest"
                  title={rec.reason}
                  onClick={() => onSeat(seat.id, rec.pick)}
                >
                  Suggested: {rec.label}
                </button>
              )}
              <div className="seat-hint">{split ? "Reviewer and verifier differ. Picking sets both." : problem && pick ? problem : seat.hint}</div>
            </div>
          );
        })}
      </div>
      {onRemember && (
        <label className="quiet-check">
          <input type="checkbox" checked={!!remember} onChange={(e) => onRemember(e.target.checked)} />
          <span>Remember for this project</span>
        </label>
      )}
    </section>
  );
}
