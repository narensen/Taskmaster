import { lazy, Suspense, useState, type FormEvent } from "react";
import { Check } from "lucide-react";
import type { BotCard, ComputerSession, ComputerSessionSummary } from "../../api";
import { store, useStore } from "../store/clientStore";
import { formatLimitReset } from "../store/humanize";
import { go } from "../store/router";

const AdminAskById = lazy(() => import("./AdminCard").then((m) => ({ default: m.AdminAskById })));

function handoffChoices(handoff: NonNullable<ComputerSession["handoff"]>): string[] {
  if (handoff.category === "secret") return [];
  if (handoff.options && handoff.options.length > 0) return handoff.options;
  if (handoff.category === "confirmation" || handoff.category === "confirm_target") return ["Yes", "No"];
  return [];
}

export function HandoffAsk({
  sessionId,
  handoff,
  onResolved,
}: {
  sessionId: string;
  handoff: NonNullable<ComputerSession["handoff"]>;
  onResolved?: () => void;
}) {
  const busy = useStore((s) => Boolean(s.busyAction[`handoff:${sessionId}`]));
  const [reply, setReply] = useState("");
  const choices = handoffChoices(handoff);
  const isSecret = handoff.category === "secret";
  const card = /^ADMIN_CARD_(.+)$/.exec(handoff.options?.[0] ?? "")?.[1];
  const isBlocked = handoff.category === "blocked";

  const submit = async (note?: string) => {
    if (busy || !handoff.id) return;
    const text = note ?? reply.trim();
    if (isSecret && !text) return;
    const ok = await store.answerHandoff(sessionId, handoff.id, text || undefined);
    if (ok) {
      setReply("");
      onResolved?.();
    }
  };

  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    void submit();
  };

  if (card) return <Suspense fallback={null}><AdminAskById id={card} busy={busy} onEnded={() => void submit("Go on")} /></Suspense>;
  return (
    <form className="tm-ask" onSubmit={onSubmit} data-testid={`handoff-ask-${sessionId}`}>
      <div className="tm-ask-title">{handoff.reason || "Waiting for your input"}</div>
      {handoff.instructions && <p className="tm-ask-body">{handoff.instructions}</p>}
      {choices.length > 0 ? (
        <div className="tm-ask-actions">
          {choices.map((opt, idx) => (
            <button
              key={opt}
              type="button"
              className={idx === 0 ? "tm-btn-accent" : "tm-btn-subtle"}
              disabled={busy}
              onClick={() => void submit(opt)}
            >
              {opt}
            </button>
          ))}
        </div>
      ) : (
        <div className="tm-ask-input-row">
          {!isBlocked && (
            <input
              className="tm-input"
              type={isSecret ? "password" : "text"}
              autoComplete="off"
              aria-label={isSecret ? "Secret value" : "Reply"}
              placeholder={isSecret ? "Enter secret (saved to keychain)" : "Write your reply…"}
              value={reply}
              disabled={busy}
              onChange={(e) => setReply(e.target.value)}
            />
          )}
          <button type="submit" className="tm-btn-accent" disabled={busy || (isSecret && !reply.trim())}>
            {busy ? "Sending…" : isSecret ? "Save secret" : isBlocked ? "Hand back" : "Continue"}
          </button>
        </div>
      )}
    </form>
  );
}

export function LimitAsk({
  botId,
  session,
}: {
  botId: string;
  session: ComputerSession | ComputerSessionSummary;
}) {
  const busy = useStore((s) => Boolean(s.busyAction[`retry:${session.id}`]));
  const reset = formatLimitReset(session.limit);
  const isAuth = session.limit?.kind === "auth";
  const isPaused = session.status === "paused";
  // The daemon gives a time only when it will really try again.
  const next = !isPaused
    ? null
    : session.limit?.retry_at_unix
      ? "The bot will retry by itself."
      : "Something may already have gone out, so check first and then press Retry.";
  const bodyText = [reset && `Resets ${reset}.`, next].filter(Boolean).join(" ");

  return (
    <div className="tm-ask" data-testid={`limit-ask-${session.id}`}>
      <div className="tm-ask-title">{session.limit?.sentence || "Paused because the service reached a limit."}</div>
      {bodyText && <p className="tm-ask-body">{bodyText}</p>}
      <div className="tm-ask-actions">
        <button
          type="button"
          className="tm-btn-subtle"
          onClick={() => go(`/settings/engines?bot=${encodeURIComponent(botId)}`)}
        >
          {isAuth ? "Sign in or switch" : "Switch"}
        </button>
        <button
          type="button"
          className="tm-btn-accent"
          disabled={busy}
          onClick={() => void store.retrySession(botId, session)}
        >
          {busy ? "Retrying…" : "Retry"}
        </button>
      </div>
    </div>
  );
}

export function CardAsk({
  botId,
  card,
}: {
  botId: string;
  card: BotCard;
}) {
  const busy = useStore((s) => Boolean(s.busyAction[`card:${botId}:${card.id}`]));
  const [selected, setSelected] = useState<string[]>([]);
  const [text, setText] = useState("");
  const [editing, setEditing] = useState(false);

  const isOpen = card.status === "open";
  const payload = card.payload ?? {};

  if (card.kind === "draft") {
    const server = String(payload.server ?? "connected service");
    const args = Object.entries((payload.arguments ?? {}) as Record<string, unknown>);
    const field = ["text", "body", "message", "content", "status", "title", "subject"].find((key) =>
      args.some(([name, value]) => name === key && typeof value === "string" && value.trim()),
    );
    const preview = String(args.find(([name]) => name === field)?.[1] ?? payload.preview ?? card.prompt);
    const details = args.filter(([name]) => name !== field);

    return (
      <div className="tm-ask" data-testid={`card-ask-${card.id}`}>
        <div className="tm-ask-title">Review draft for {server}</div>
        {details.map(([name, value]) => (
          <div key={name} className="tm-ask-meta">
            <span>{name}:</span> {typeof value === "string" ? value : JSON.stringify(value)}
          </div>
        ))}
        {!editing ? (
          <pre className="tm-ask-preview">{preview}</pre>
        ) : (
          <textarea
            className="tm-textarea"
            rows={3}
            value={text}
            aria-label="Edit draft"
            onChange={(e) => setText(e.target.value)}
          />
        )}
        {isOpen && (
          <div className="tm-ask-actions">
            {!editing ? (
              <>
                <button
                  type="button"
                  className="tm-btn-accent"
                  disabled={busy}
                  onClick={() => void store.sendDraftCard(botId, card)}
                >
                  {busy ? "Sending…" : "Send"}
                </button>
                {field && (
                  <button
                    type="button"
                    className="tm-btn-subtle"
                    disabled={busy}
                    onClick={() => {
                      setText(preview);
                      setEditing(true);
                    }}
                  >
                    Edit
                  </button>
                )}
                <button
                  type="button"
                  className="tm-btn-text"
                  disabled={busy}
                  onClick={() => void store.answerCard(botId, card.id, { action: "discard", via: "tap" })}
                >
                  Discard
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  className="tm-btn-accent"
                  disabled={busy || !text.trim()}
                  onClick={async () => {
                    const ok = await store.answerCard(botId, card.id, {
                      action: "edit",
                      text: text.trim(),
                      via: "typed",
                    });
                    if (ok) setEditing(false);
                  }}
                >
                  Save edit
                </button>
                <button type="button" className="tm-btn-text" onClick={() => setEditing(false)}>
                  Cancel
                </button>
              </>
            )}
          </div>
        )}
      </div>
    );
  }

  if (card.kind === "offer") {
    const schedule = String(payload.schedule ?? "morning");
    return (
      <div className="tm-ask" data-testid={`card-ask-${card.id}`}>
        <div className="tm-ask-title">{card.prompt || "Set up this promise?"}</div>
        <p className="tm-ask-body">Schedule: {schedule}</p>
        {editing ? (
          <div className="tm-ask-input-row">
            <input
              className="tm-input"
              value={text}
              aria-label="Schedule"
              placeholder="e.g. weekdays 09:00 or hourly"
              onChange={(e) => setText(e.target.value)}
            />
            <button
              type="button"
              className="tm-btn-accent"
              disabled={busy || !text.trim()}
              onClick={async () => {
                const ok = await store.answerCard(botId, card.id, {
                  choice: ["Set it up"],
                  text: text.trim(),
                  via: "tap",
                });
                if (ok) setEditing(false);
              }}
            >
              Save
            </button>
            <button type="button" className="tm-btn-text" onClick={() => setEditing(false)}>
              Cancel
            </button>
          </div>
        ) : isOpen ? (
          <div className="tm-ask-actions">
            <button
              type="button"
              className="tm-btn-accent"
              disabled={busy}
              onClick={() => void store.answerCard(botId, card.id, { choice: ["Set it up"], via: "tap" })}
            >
              Set it up
            </button>
            <button
              type="button"
              className="tm-btn-subtle"
              disabled={busy}
              onClick={() => {
                setText(schedule);
                setEditing(true);
              }}
            >
              Change time
            </button>
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy}
              onClick={() => void store.answerCard(botId, card.id, { action: "not_now", choice: ["Not now"], via: "tap" })}
            >
              Not now
            </button>
          </div>
        ) : null}
      </div>
    );
  }

  if (card.kind === "connect") {
    return (
      <div className="tm-ask" data-testid={`card-ask-${card.id}`}>
        <div className="tm-ask-title">{card.prompt || "Connect an account"}</div>
        {isOpen && (
          <div className="tm-ask-actions">
            <button
              type="button"
              className="tm-btn-accent"
              disabled={busy}
              onClick={async () => {
                await store.answerCard(botId, card.id, { choice: ["Connect"], via: "tap" });
                go("/settings/connections");
              }}
            >
              Open connections
            </button>
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy}
              onClick={() => void store.answerCard(botId, card.id, { action: "not_now", choice: ["Not now"], via: "tap" })}
            >
              Not now
            </button>
          </div>
        )}
      </div>
    );
  }

  const toggleOption = (opt: string) => {
    setSelected((prev) => (prev.includes(opt) ? prev.filter((x) => x !== opt) : [...prev, opt]));
  };

  return (
    <div className="tm-ask" data-testid={`card-ask-${card.id}`}>
      <div className="tm-ask-title">{card.prompt}</div>
      {isOpen && (
        <>
          {card.options.length > 0 && (
            <div className="tm-ask-options">
              {card.options.map((opt) => {
                const picked = selected.includes(opt);
                return (
                  <button
                    key={opt}
                    type="button"
                    className={`tm-ask-option ${picked ? "is-picked" : ""}`}
                    disabled={busy}
                    onClick={() => {
                      if (card.multi) toggleOption(opt);
                      else void store.answerCard(botId, card.id, { choice: [opt], via: "tap" });
                    }}
                  >
                    <span>{opt}</span>
                    {card.multi && picked && <Check size={14} aria-hidden />}
                  </button>
                );
              })}
            </div>
          )}
          {card.allow_custom && (
            <form
              className="tm-ask-input-row"
              onSubmit={(e) => {
                e.preventDefault();
                if (!text.trim() && selected.length === 0) return;
                void store.answerCard(botId, card.id, {
                  choice: selected,
                  text: text.trim() || undefined,
                  via: "typed",
                });
              }}
            >
              <input
                className="tm-input"
                value={text}
                aria-label="Write your answer"
                placeholder="Write an answer…"
                disabled={busy}
                onChange={(e) => setText(e.target.value)}
              />
              <button type="submit" className="tm-btn-accent" disabled={busy || (!text.trim() && selected.length === 0)}>
                Continue
              </button>
            </form>
          )}
          {card.multi && selected.length > 0 && !card.allow_custom && (
            <div className="tm-ask-actions">
              <button
                type="button"
                className="tm-btn-accent"
                disabled={busy}
                onClick={() => void store.answerCard(botId, card.id, { choice: selected, via: "tap" })}
              >
                Continue
              </button>
            </div>
          )}
          {card.allow_skip && (
            <div className="tm-ask-actions">
              <button
                type="button"
                className="tm-btn-text"
                disabled={busy}
                onClick={() => void store.answerCard(botId, card.id, { skipped: true, action: "skip", via: "tap" })}
              >
                Skip
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
}
