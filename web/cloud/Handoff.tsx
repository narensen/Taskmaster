import { useEffect, useRef, useState } from "react";
import { ArrowUp } from "lucide-react";
import type { ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import {
  SECRET_HANDOFF_NOTICE, handoffOptionAction, handoffReplyAction, handoffReturnAction, handoffView, shouldResetHandoffInput, type HandoffAction,
} from "../../mobile/src/handoff";
import type { Act } from "./model";

/** What a bot asks, with its answer right there: in the chat and in the Inbox. */
export function Handoff({ s, act, client, disabled }: { s: ComputerSessionSummary; act: Act; client: TaskmasterClient; disabled: boolean }) {
  const view = handoffView(s);
  const scope = view?.scope ?? "";
  const previousScope = useRef(scope);
  const [reply, setReply] = useState("");
  const [sending, setSending] = useState(false);
  useEffect(() => {
    if (shouldResetHandoffInput(previousScope.current, scope)) {
      setReply("");
      setSending(false);
    }
    previousScope.current = scope;
  }, [scope]);
  if (!view) return null;
  const inactive = disabled || sending;
  async function run(action: HandoffAction | null, success: string, clearReply = false) {
    if (!action || inactive) return;
    setSending(true);
    try {
      const ok = await act(
        () => client.resumeComputerSession(action.sessionId, action.note, action.handoffId),
        success,
      );
      if (ok && clearReply) setReply("");
    } finally {
      setSending(false);
    }
  }
  return (
    <div className="cloud-handoff" role="group" aria-label={"Needs your help: " + (view.reason || "waiting")}>
      <strong>{view.reason}</strong>
      {view.instructions && <p>{view.instructions}</p>}
      {view.secret ? (
        <p className="cloud-muted cloud-secret-notice" role="note">{SECRET_HANDOFF_NOTICE}</p>
      ) : view.canReturn ? (
        <div className="cloud-actions">
          <button
            type="button"
            className="cloud-chip"
            disabled={inactive}
            onClick={() => void run(handoffReturnAction(s), "Control returned")}
          >
            Return control to bot
          </button>
        </div>
      ) : view.options.length > 0 ? (
        <div className="cloud-actions" role="group" aria-label="Choices">
          {view.options.map((option) => (
            <button
              type="button"
              key={option}
              className="cloud-chip"
              disabled={inactive}
              onClick={() => void run(handoffOptionAction(s, option), "Reply sent")}
            >
              {option}
            </button>
          ))}
        </div>
      ) : view.canReply ? (
        <form
          className="cloud-inline-reply"
          onSubmit={(e) => {
            e.preventDefault();
            const action = handoffReplyAction(s, reply);
            if (action) void run(action, "Reply sent", true);
          }}
        >
          <input
            aria-label="Reply"
            placeholder="Reply"
            value={reply}
            disabled={inactive}
            autoComplete="off"
            maxLength={4000}
            onChange={(e) => setReply(e.target.value)}
          />
          <button type="submit" className="cloud-send" disabled={inactive || !reply.trim()} aria-label="Send reply">
            <ArrowUp size={18} />
          </button>
        </form>
      ) : null}
    </div>
  );
}
