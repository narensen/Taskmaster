// Interactive Agent Questions & Secret Prompts (`ask_user` / `request_secret`):
// Renders structured choice pills, freeform reply inputs, and masked vault secret fields,
// and exposes `useRunInteractions` kept in sync via SSE stream events.

import { useCallback, useEffect, useRef, useState } from "react";
import { Check, HelpCircle, KeyRound, Send, X } from "lucide-react";
import { api, type AgentEntry, type PendingInteraction } from "../api";
import { toast } from "../overlay";

export function useRunInteractions(run: string, entries: AgentEntry[], active: boolean, onAnswered: () => void, version = 0) {
  const [list, setList] = useState<PendingInteraction[]>([]);
  const seq = useRef(0);
  // Entries are appended in place each frame; scan only what was added since the last render.
  const scan = useRef({ version: -1, len: 0, first: undefined as AgentEntry | undefined, last: undefined as AgentEntry | undefined, signal: 0 });
  const seen = scan.current;
  let rescan = seen.version !== version || seen.len !== entries.length;
  if (!rescan && seen.len > 0 && (seen.first !== entries[0] || seen.last !== entries[seen.len - 1])) rescan = true;
  if (rescan) {
    const appended =
      seen.len > 0 &&
      seen.first === entries[0] &&
      seen.last !== undefined &&
      entries.length > seen.len &&
      entries[seen.len - 1] === seen.last;
    let signal = appended ? seen.signal : 0;
    for (let i = appended ? seen.len : 0; i < entries.length; i++) {
      const e = entries[i];
      if (e && (e.kind === "interaction_requested" || e.kind === "interaction_resolved")) signal++;
    }
    seen.version = version;
    seen.len = entries.length;
    seen.first = entries[0];
    seen.last = entries[entries.length - 1];
    seen.signal = signal;
  }
  const signal = seen.signal;

  const load = useCallback(() => {
    const mine = ++seq.current;
    api
      .interactions(run)
      .then((items) => {
        if (mine === seq.current) setList(items);
      })
      .catch(() => {});
  }, [run]);

  useEffect(() => {
    load();
  }, [load, signal, active]);

  // Only poll gently when an interaction is actively waiting for resolution/timeout.
  useEffect(() => {
    if (!list.length) return;
    const tick = () => {
      if (document.visibilityState === "visible") load();
    };
    const timer = window.setInterval(tick, 3000);
    return () => window.clearInterval(timer);
  }, [list.length, load]);

  const answer = useCallback(
    async (id: string, value: string) => {
      const res = await api.respondInteraction(id, value);
      setList((cur) => cur.filter((item) => item.id !== id));
      toast(res.kind === "secret" ? "Secret saved to vault" : "Reply sent to agent", undefined, 2200);
      load();
      onAnswered();
    },
    [load, onAnswered],
  );

  return { list, answer };
}

export function InteractionCard({
  item,
  compact = false,
  onAnswer,
}: {
  item: PendingInteraction;
  compact?: boolean;
  onAnswer: (id: string, value: string) => Promise<void>;
}) {
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const isSecret = item.kind === "secret";

  const submit = async (chosen: string) => {
    setBusy(true);
    try {
      await onAnswer(item.id, chosen);
      setValue("");
    } catch (err) {
      toast("Could not send response", err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className={`interaction-card ${isSecret ? "is-secret" : "is-question"} ${compact ? "is-compact" : ""}`}
      data-testid={`interaction-card-${item.kind}`}
      role="region"
      aria-label={isSecret ? "Agent requests a secret" : "Agent asks a question"}
    >
      <div className="interaction-head">
        <span className="interaction-ico" aria-hidden>
          {isSecret ? <KeyRound size={14} /> : <HelpCircle size={14} />}
        </span>
        <strong>{isSecret ? `Secret needed${item.secret_name ? `: ${item.secret_name}` : ""}` : "Agent question"}</strong>
        <span className="muted small">{isSecret ? "vault" : "input"}</span>
      </div>
      <p className="interaction-prompt">{item.prompt}</p>
      {!isSecret && item.options.length > 0 && (
        <div className="interaction-options" role="group" aria-label="Suggested choices">
          {item.options.map((opt) => (
            <button
              key={opt}
              type="button"
              className="small"
              disabled={busy}
              onClick={() => void submit(opt)}
            >
              <Check size={12} aria-hidden /> {opt}
            </button>
          ))}
        </div>
      )}
      <form
        className="interaction-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!value.trim() && !isSecret) return;
          void submit(value);
        }}
      >
        <input
          type={isSecret ? "password" : "text"}
          autoComplete="off"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          placeholder={isSecret ? "Enter secret value (stored in keychain/file, never logged)…" : "Write an answer…"}
          disabled={busy}
          data-testid={`interaction-input-${item.id}`}
        />
        {isSecret && (
          <button
            type="button"
            className="ghost small"
            disabled={busy}
            onClick={() => void submit("")}
            title="Cancel secret prompt"
          >
            <X size={12} aria-hidden /> Cancel
          </button>
        )}
        <button type="submit" className="primary small" disabled={busy || !value.trim()} data-testid={`interaction-submit-${item.id}`}>
          <Send size={12} aria-hidden /> {busy ? "Sending…" : isSecret ? "Save secret" : "Reply"}
        </button>
      </form>
    </div>
  );
}
