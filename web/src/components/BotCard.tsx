import { useState } from "react";
import { Check, ChevronDown, ChevronRight, Edit3, FileText, Plug, Repeat, Send, X } from "lucide-react";
import type { BotCard } from "../api";

export interface BotCardViewProps {
  card: BotCard;
  busy?: boolean;
  onAnswer: (
    card: BotCard,
    body: { choice?: string[]; text?: string; skipped?: boolean; via?: string; action?: string },
  ) => Promise<boolean | void> | void;
  onSendDraft: (card: BotCard) => Promise<boolean | void> | void;
  onOpenPage?: (pageId: string) => void;
  onOpenConnectors?: () => void;
}

export function BotCardView({
  card,
  busy = false,
  onAnswer,
  onSendDraft,
  onOpenPage,
  onOpenConnectors,
}: BotCardViewProps) {
  const [selected, setSelected] = useState<string[]>([]);
  const [customText, setCustomText] = useState("");
  const [editing, setEditing] = useState(false);
  const [teamExpanded, setTeamExpanded] = useState(false);

  const isOpen = card.status === "open";
  const payload = card.payload ?? {};

  if (card.kind === "team") {
    const summary = String(payload.summary ?? payload.agent ?? card.prompt ?? "Team update");
    const messages = Array.isArray(payload.messages)
      ? (payload.messages as Array<{ from?: string; to?: string; text?: string }>)
      : [];
    const fallbackDetail = String(payload.detail ?? payload.report ?? card.prompt ?? "");
    return (
      <div className="bot-inline-card is-team" data-testid={`bot-card-${card.id}`}>
        <button
          type="button"
          className="bot-card-team-head"
          onClick={() => setTeamExpanded((v) => !v)}
          aria-expanded={teamExpanded}
        >
          {teamExpanded ? <ChevronDown size={13} aria-hidden /> : <ChevronRight size={13} aria-hidden />}
          <span className="strong small">Team</span>
          <span className="muted small clip">{summary}</span>
        </button>
        {teamExpanded && (
          <div className="bot-card-team-body small muted">
            {messages.length > 0
              ? messages.map((m, idx) => (
                  <div key={idx} style={{ marginBottom: 4 }}>
                    <span className="strong">
                      {m.from || "Bot"} → {m.to || "Bot"}:
                    </span>{" "}
                    <span>{m.text || ""}</span>
                  </div>
                ))
              : fallbackDetail}
          </div>
        )}
      </div>
    );
  }

  if (card.kind === "result") {
    const pageId = String(payload.page_id ?? "");
    const title = String(payload.title ?? "Result page");
    const summary = String(payload.summary ?? card.prompt ?? "");
    return (
      <div className="bot-inline-card" data-testid={`bot-card-${card.id}`}>
        <div className="bot-card-head">
          <FileText size={14} aria-hidden />
          <span className="strong small">{title}</span>
        </div>
        {summary && <p className="small muted">{summary}</p>}
        {pageId && onOpenPage && (
          <div className="bot-card-actions">
            <button
              type="button"
              className="primary small"
              onClick={() => onOpenPage(pageId)}
            >
              Open Page
            </button>
          </div>
        )}
      </div>
    );
  }

  if (card.kind === "draft") {
    const server = String(payload.server ?? "connector");
    const tool = String(payload.tool ?? "send");
    const args = Object.entries((payload.arguments ?? {}) as Record<string, unknown>);
    const field = ["text", "body", "message", "content", "status", "title", "subject"]
      .find(key => args.some(([name, value]) => name === key && typeof value === "string" && value.trim()));
    const preview = String(args.find(([name]) => name === field)?.[1] ?? payload.preview ?? card.prompt);
    const details = args.filter(([name]) => name !== field);
    const multiOrMoney = Boolean(payload.multi_recipient_or_money);
    return (
      <div className="bot-inline-card is-draft" data-testid={`bot-card-${card.id}`}>
        <div className="bot-card-head row between">
          <div className="row gap small">
            <Send size={13} aria-hidden />
            <span className="strong small">
              Draft via {server} ({tool})
            </span>
          </div>
          <span className="mono small muted">{card.status}</span>
        </div>
        {details.map(([name, value]) => (
          <div key={name} className="small" style={{ overflowWrap: "anywhere", whiteSpace: "pre-wrap" }}>
            <strong>{name}</strong> · {typeof value === "string" ? value : JSON.stringify(value)}
          </div>
        ))}
        {!editing ? (
          <pre className="bot-card-draft-preview small">{preview}</pre>
        ) : (
          <textarea
            className="bot-card-edit-box small"
            rows={3}
            value={customText}
            onChange={(e) => setCustomText(e.target.value)}
            aria-label="Draft message"
            placeholder="Edit draft message..."
          />
        )}
        {multiOrMoney && isOpen && (
          <div className="bot-card-warn small">
            Confirm by tap: multiple recipients or payment action.
          </div>
        )}
        {isOpen && (
          <div className="bot-card-actions">
            {!editing ? (
              <>
                <button
                  type="button"
                  className="primary small"
                  disabled={busy}
                  onClick={() => void onSendDraft(card)}
                >
                  <Send size={11} /> Send
                </button>
                <button
                  type="button"
                  className="ghost small"
                  disabled={busy || !field}
                  onClick={() => {
                    setCustomText(preview);
                    setEditing(true);
                  }}
                >
                  <Edit3 size={11} /> Edit
                </button>
                <button
                  type="button"
                  className="ghost small"
                  disabled={busy}
                  onClick={() => void onAnswer(card, { action: "discard", via: "tap" })}
                >
                  <X size={11} /> Discard
                </button>
              </>
            ) : (
              <>
                <button
                  type="button"
                  className="primary small"
                  disabled={busy || !customText.trim()}
                  onClick={async () => {
                    const saved = await onAnswer(card, { action: "edit", text: customText.trim(), via: "typed" });
                    if (saved !== false) setEditing(false);
                  }}
                >
                  Save edit
                </button>
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => setEditing(false)}
                >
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
      <div className="bot-inline-card" data-testid={`bot-card-${card.id}`}>
        <div className="bot-card-head row between">
          <div className="row gap small">
            <Repeat size={13} aria-hidden />
            <span className="strong small">Watch / schedule offer</span>
          </div>
          <span className="mono small muted">{schedule}</span>
        </div>
        <p className="small">{card.prompt}</p>
        {editing && (
          <div className="row gap">
            <input
              className="grow small mono"
              value={customText}
              onChange={(e) => setCustomText(e.target.value)}
              placeholder="e.g. weekdays 09:00 or hourly"
            />
            <button
              type="button"
              className="primary small"
              disabled={busy || !customText.trim()}
              onClick={async () => {
                const saved = await onAnswer(card, { choice: ["Set it up"], text: customText.trim(), via: "tap" });
                if (saved !== false) setEditing(false);
              }}
            >
              Save
            </button>
          </div>
        )}
        {isOpen && !editing && (
          <div className="bot-card-actions">
            <button
              type="button"
              className="primary small"
              disabled={busy}
              onClick={() => void onAnswer(card, { choice: ["Set it up"], via: "tap" })}
            >
              Set it up
            </button>
            <button
              type="button"
              className="ghost small"
              disabled={busy}
              onClick={() => {
                setCustomText(schedule);
                setEditing(true);
              }}
            >
              Change schedule
            </button>
            <button
              type="button"
              className="ghost small"
              disabled={busy}
              onClick={() => void onAnswer(card, { action: "not_now", choice: ["Not now"], via: "tap" })}
            >
              Not now
            </button>
          </div>
        )}
      </div>
    );
  }

  if (card.kind === "connect") {
    return (
      <div className="bot-inline-card" data-testid={`bot-card-${card.id}`}>
        <div className="bot-card-head">
          <Plug size={13} aria-hidden />
          <span className="strong small">Connect tool</span>
        </div>
        <p className="small">{card.prompt}</p>
        {isOpen && (
          <div className="bot-card-actions">
            <button
              type="button"
              className="primary small"
              disabled={busy}
              onClick={() => {
                if (onOpenConnectors) onOpenConnectors();
                void onAnswer(card, { choice: ["Connect"], via: "tap" });
              }}
            >
              Connect
            </button>
            <button
              type="button"
              className="ghost small"
              disabled={busy}
              onClick={() => void onAnswer(card, { action: "not_now", choice: ["Not now"], via: "tap" })}
            >
              Not now
            </button>
          </div>
        )}
      </div>
    );
  }

  const toggleMulti = (opt: string) => {
    setSelected((prev) => (prev.includes(opt) ? prev.filter((x) => x !== opt) : [...prev, opt]));
  };

  return (
    <div className="bot-inline-card" data-testid={`bot-card-${card.id}`}>
      <div className="strong small">{card.prompt}</div>
      {!isOpen ? (
        <div className="small muted">
          Answered: {card.answer ? JSON.stringify(card.answer) : card.status}
        </div>
      ) : (
        <>
          {card.options.length > 0 && (
            <div className="bot-card-rows">
              {card.options.map((opt) => {
                const picked = selected.includes(opt);
                return (
                  <button
                    key={opt}
                    type="button"
                    className={`bot-card-row ${picked ? "is-picked" : ""}`}
                    disabled={busy}
                    onClick={() => {
                      if (card.multi) toggleMulti(opt);
                      else void onAnswer(card, { choice: [opt], via: "tap" });
                    }}
                  >
                    <span>{opt}</span>
                    {card.multi && picked && <Check size={12} aria-hidden />}
                  </button>
                );
              })}
            </div>
          )}
          {card.allow_custom && (
            <form
              className="row gap"
              onSubmit={(e) => {
                e.preventDefault();
                if (!customText.trim() && selected.length === 0) return;
                void onAnswer(card, {
                  choice: selected,
                  text: customText.trim() || undefined,
                  via: "typed",
                });
              }}
            >
              <input
                className="grow small"
                value={customText}
                onChange={(e) => setCustomText(e.target.value)}
                placeholder="Write a custom answer…"
                disabled={busy}
              />
              <button
                type="submit"
                className="small primary"
                disabled={busy || (!customText.trim() && selected.length === 0)}
              >
                Continue
              </button>
            </form>
          )}
          {card.multi && selected.length > 0 && !card.allow_custom && (
            <div className="bot-card-actions">
              <button
                type="button"
                className="primary small"
                disabled={busy}
                onClick={() => void onAnswer(card, { choice: selected, via: "tap" })}
              >
                Continue
              </button>
            </div>
          )}
          {card.allow_skip && (
            <div className="bot-card-actions">
              <button
                type="button"
                className="ghost small"
                disabled={busy}
                onClick={() => void onAnswer(card, { skipped: true, action: "skip", via: "tap" })}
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
