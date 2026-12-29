import { useMemo, useRef, type CSSProperties } from "react";
import { ArrowLeft, ArrowUpRight } from "lucide-react";
import { useShuffle } from "../motion/move";
import { useAppearance } from "../store/appearance";
import { useStore } from "../store/clientStore";
import { botPalette, formatRelativeUnix } from "../store/humanize";
import { go } from "../store/router";
import { DEFAULT_BOT_ID, selectBotMap, selectBotName, selectNeeds } from "../store/selectors";
import { CardAsk, HandoffAsk, LimitAsk } from "../ui/AskView";
import { BotMark } from "../ui/BotMark";
import "./needs.css";

export function NeedsPage({ onMobileBack }: { onMobileBack: () => void }) {
  const { resolvedTheme } = useAppearance();
  const ready = useStore((s) => s.ready);
  const bots = useStore((s) => s.bots);
  const needs = useStore(selectNeeds);
  const botMap = useMemo(() => selectBotMap(bots), [bots]);

  const list = useRef<HTMLUListElement>(null);
  useShuffle(list, needs.map((n) => n.key).join(), { from: [0, 22], out: { transform: "translateX(70px) scale(0.94)", opacity: 0 } });

  const openRoom = (botId: string, sessionId?: string | null) => {
    const base = botId === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(botId)}`;
    go(sessionId ? `${base}?turn=${encodeURIComponent(sessionId)}` : base);
  };

  return (
    <section className="tm-page" aria-label="Needs you" data-testid="needs-page">
      <header className="tm-page-head">
        <div className="tm-page-head-inner">
          <button
            type="button"
            className="tm-icon-btn tm-mobile-back"
            aria-label="Back to bots"
            onClick={onMobileBack}
          >
            <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
          </button>
          <div className="tm-page-titles">
            <h1>Needs you</h1>
            <p className="tm-page-sub">
              {needs.length === 0
                ? "Everything is handled."
                : needs.length === 1
                  ? "1 item waiting for your answer."
                  : `${needs.length} items waiting for your answer.`}
            </p>
          </div>
        </div>
      </header>

      <div className="tm-page-scroll">
        <div className="tm-page-column">
          {needs.length === 0 ? (
            <div className="tm-page-empty" data-testid="needs-empty">
              <p>Nothing waiting for you.</p>
              <p className="tm-page-empty-sub">
                When a bot needs a yes, a sign-in, or an answer, it shows up here and in its room.
              </p>
            </div>
          ) : (
            <ul ref={list} className="tm-needs-list" data-testid="needs-list">
              {needs.map((item) => {
                const bot = botMap.get(item.botId) ?? null;
                const name = selectBotName(botMap, item.botId, ready);
                const exists = Boolean(bot);
                const pal = exists ? botPalette(bot) : null;
                const rowStyle = pal
                  ? ({
                      "--bot-accent": pal.accent,
                      "--bot-btn-bg": pal.buttonBg,
                      "--bot-btn-ink": pal.onButton,
                      "--bot-accent-ink": resolvedTheme === "dark" ? pal.accentDark : pal.accentLight,
                    } as CSSProperties)
                  : ({
                      "--bot-accent": "var(--muted)",
                      "--bot-accent-ink": "var(--muted)",
                    } as CSSProperties);
                return (
                  <li key={item.key} className="tm-need-row" style={rowStyle} data-testid="need-item">
                    <div className="tm-need-meta">
                      <div className="tm-need-who">
                        <BotMark bot={bot} deleted={!exists} state={exists ? "waiting" : "stopped"} size={22} />
                        <span className="tm-need-bot">{name}</span>
                        {item.createdAt > 0 && (
                          <span className="tm-need-time">{formatRelativeUnix(item.createdAt)}</span>
                        )}
                      </div>
                      {exists && (
                        <button
                          type="button"
                          className="tm-btn-text"
                          onClick={() => openRoom(item.botId, item.sessionId)}
                        >
                          <span>Open room</span>
                          <ArrowUpRight size={13} aria-hidden />
                        </button>
                      )}
                    </div>

                    {item.kind === "handoff" && (
                      <HandoffAsk sessionId={item.sessionId} handoff={item.handoff} />
                    )}
                    {item.kind === "limit" && (
                      <LimitAsk botId={item.botId} session={item.fullSession ?? item.session} />
                    )}
                    {item.kind === "card" && (
                      <CardAsk botId={item.botId} card={item.card} />
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </section>
  );
}
