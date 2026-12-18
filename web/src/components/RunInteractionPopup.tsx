// Global Run Interaction & Sudo/Secret Popup:
// Surfaces pending `request_secret` (including SUDO_PASSWORD / API tokens) and off-stream
// `ask_user` prompts cleanly above any view so coding agents never stall unseen.

import { useCallback, useEffect, useState } from "react";
import { Check, HelpCircle, KeyRound, Send, ShieldAlert, X } from "lucide-react";
import { api, type PendingInteraction, type RunSummary } from "../api";
import { toast } from "../overlay";
import { navigate } from "../router";

export function useWaitingRunInteractions(
  signedIn: boolean,
  runs: RunSummary[] | undefined,
) {
  const [list, setList] = useState<PendingInteraction[]>([]);
  const shouldWatch = Boolean(
    signedIn &&
      runs?.some(
        (r) =>
          r.active ||
          r.needs_you ||
          (r.pending_interactions ?? 0) > 0 ||
          (r.pending_elicitations ?? 0) > 0,
      ),
  );

  const refresh = useCallback(() => {
    if (!shouldWatch) {
      setList([]);
      return;
    }
    api
      .interactions()
      .then((items) => setList(items))
      .catch(() => {});
  }, [shouldWatch]);

  useEffect(() => {
    refresh();
    if (!shouldWatch) return;
    const tick = () => {
      if (document.visibilityState === "visible") refresh();
    };
    const onVis = () => {
      if (document.visibilityState === "visible") refresh();
    };
    const timer = window.setInterval(tick, 2500);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [refresh, shouldWatch]);

  return { interactions: list, refreshInteractions: refresh };
}

export function isSudoOrPassword(item: PendingInteraction): boolean {
  const name = (item.secret_name ?? "").toUpperCase();
  const prompt = item.prompt.toLowerCase();
  return name.includes("SUDO") || name.includes("PASSWORD") || prompt.includes("sudo");
}

export function RunInteractionPopup({
  item,
  currentRunId,
  onResolved,
  onDismiss,
}: {
  item: PendingInteraction;
  currentRunId?: string;
  onResolved: (id: string) => void;
  onDismiss: (id: string) => void;
}) {
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const isSecret = item.kind === "secret";
  const isSudo = isSecret && isSudoOrPassword(item);
  const onOtherRoute = currentRunId !== item.run;

  const submit = async (chosen: string) => {
    if (busy) return;
    setBusy(true);
    try {
      await api.respondInteraction(item.id, chosen);
      setValue("");
      onResolved(item.id);
      toast(
        isSecret ? (chosen ? "Secret submitted" : "Request cancelled") : "Reply sent to agent",
        undefined,
        2200,
      );
    } catch (err) {
      toast("Could not respond to agent", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <aside
      className="comp-global-popup run-interact-popup"
      role="dialog"
      aria-label={isSudo ? "Sudo password required" : isSecret ? "Secret required" : "Agent needs your input"}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.nativeEvent.isComposing && !busy) {
          event.stopPropagation();
          onDismiss(item.id);
        }
      }}
      data-testid="run-interaction-popup"
    >
      <div className="comp-global-popup-head">
        <div className="row gap small">
          {isSudo ? (
            <ShieldAlert size={14} aria-hidden />
          ) : isSecret ? (
            <KeyRound size={14} aria-hidden />
          ) : (
            <HelpCircle size={14} aria-hidden />
          )}
          <span className="strong small">
            {isSudo
              ? "Sudo authentication needed"
              : isSecret
                ? `Secret needed${item.secret_name ? `: ${item.secret_name}` : ""}`
                : "Agent question"}
          </span>
          {isSudo && item.secret_name && (
            <span className="muted small mono">{item.secret_name}</span>
          )}
          <span className="muted small mono">{isSudo ? "sudo" : isSecret ? "vault" : "input"}</span>
        </div>
        <button
          type="button"
          className="icon"
          aria-label="Minimize prompt"
          onClick={() => onDismiss(item.id)}
        >
          <X size={13} />
        </button>
      </div>

      <div className="comp-global-popup-body">
        <div className="strong small">{item.prompt}</div>
        {isSecret && (
          <div className="muted small">
            Stored securely in keychain / 0600 temp file and passed without logging or echoing to transcript.
          </div>
        )}
      </div>

      {!isSecret && item.options.length > 0 && (
        <div className="comp-handoff-options">
          {item.options.map((opt) => (
            <button
              key={opt}
              type="button"
              className="small comp-handoff-opt"
              disabled={busy}
              onClick={() => void submit(opt)}
            >
              <Check size={11} aria-hidden /> {opt}
            </button>
          ))}
        </div>
      )}

      <form
        className="comp-global-popup-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!value.trim()) return;
          void submit(value);
        }}
      >
        <input
          type={isSecret ? "password" : "text"}
          autoComplete="off"
          aria-label={isSudo ? "Sudo password" : isSecret ? "Secret value" : "Reply to agent"}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          placeholder={
            isSudo
              ? "Enter sudo password…"
              : isSecret
                ? "Enter secret value…"
                : "Reply to agent…"
          }
          disabled={busy}
          data-testid="run-popup-input"
        />
        <div className="row between gap wrap">
          <div className="row gap">
            {onOtherRoute && (
              <button
                type="button"
                className="ghost small"
                onClick={() => navigate(`/runs/${encodeURIComponent(item.run)}`)}
              >
                View run
              </button>
            )}
            {isSecret && (
              <button
                type="button"
                className="ghost small"
                disabled={busy}
                onClick={() => void submit("")}
                data-testid="run-popup-cancel"
              >
                Cancel
              </button>
            )}
          </div>
          <button
            type="submit"
            className="primary small"
            disabled={busy || !value.trim()}
            data-testid="run-popup-submit"
          >
            <Send size={11} aria-hidden /> {busy ? "Sending…" : isSudo ? "Unlock & Continue" : isSecret ? "Save Secret" : "Reply"}
          </button>
        </div>
      </form>
    </aside>
  );
}
