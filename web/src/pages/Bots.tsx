import { lazy, useEffect, useMemo, useRef, useState, type FormEvent, type PointerEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowUpRight, Mic, Pencil, Search } from "lucide-react";
import { api, type Bot, type ComputerSessionSummary } from "../api";
import { isLiveJob } from "../botJob";
import { BotAvatar, DEFAULT_MODEL_COLORS, monochromeHex, toMonochromeColors } from "../components/BotAvatar";
import type { BotModel3D, BotMood } from "../components/BotScene3D";
import { BotEditorModal } from "../components/BotEditorModal";
import { ago } from "../format";
import { fetchComputerSessions } from "../query";
import { Link, navigate, useSearch } from "../router";
import { Loading } from "../ui";
import "./Bots.css";

const BOT_BLUEPRINTS = [
  {
    label: "Research analyst",
    prompt: "Create a Research Analyst bot that browses portals, maps patents and founders, and compiles structured tables.",
  },
  {
    label: "Inbox triager",
    prompt: "Create an Inbox Triager bot that watches important messages, summarizes urgent threads, and drafts replies for my approval.",
  },
  {
    label: "Meeting brief",
    prompt: "Create a Meeting Brief bot that prepares talking points before calls and turns notes into clear follow-up tasks.",
  },
  {
    label: "Web operator",
    prompt: "Create a Web Operator bot that uses my Chrome tabs to fill forms, gather data across pages, and verify results.",
  },
] as const;

const STRIPE_RAMP = ["#d4d4d4", "#b4b4b4", "#949494", "#747474", "#545454", "#3a3a3a", "#2a2a2a"];

function relLuma(hex: string): number {
  const h = hex.replace("#", "");
  if (h.length < 6 || Number.isNaN(parseInt(h.slice(0, 2), 16))) return 0.5;
  const lin = (start: number) => {
    const n = parseInt(h.slice(start, start + 2), 16) / 255;
    return n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(0) + 0.7152 * lin(2) + 0.0722 * lin(4);
}

function shadeFor(id: string): string {
  let hash = 0;
  for (let i = 0; i < id.length; i += 1) hash = (hash * 33 + id.charCodeAt(i)) >>> 0;
  return STRIPE_RAMP[hash % STRIPE_RAMP.length] ?? "#949494";
}

/** A grey stripe that stays visible on both themes. Missing or tinted primaries never throw and never carry a hue. */
function identityStripe(colors: { primary?: string; secondary?: string } | null | undefined, id: string): { dark: string; light: string } {
  const primary = monochromeHex(colors?.primary) ?? shadeFor(id);
  const luma = relLuma(primary);
  const secondary = monochromeHex(colors?.secondary);
  return {
    dark: luma < 0.08 ? "#a0a0a0" : primary,
    light: luma > 0.82 ? (secondary && relLuma(secondary) <= 0.82 ? secondary : "#3a3a3a") : primary,
  };
}

const AssistantWorkspace = lazy(() =>
  import("../components/AssistantWorkspace").then((module) => ({ default: module.AssistantWorkspace })),
);

export function Bots() {
  const params = new URLSearchParams(useSearch());
  const bot = params.get("bot");
  if (bot) {
    return (
      <div className="bots-chat-shell" data-testid="bots-page">
        <AssistantWorkspace
          key={params.get("session")}
          initialBotId={bot}
          initialPageId={params.get("page") || undefined}
          onBackToBots={() => navigate("/bots")}
        />
      </div>
    );
  }
  return <BotsDirectory focusPrompt={params.get("new") === "1"} />;
}

function priority(session: ComputerSessionSummary) {
  switch (session.status) {
    case "needs_human": return 3;
    case "running": return 2;
    case "paused": return 1;
    default: return 0;
  }
}

// Six visible refreshes/minute × one shared session list. Index once per
// changed response for constant-time lookups across up to 200 directory rows.
function byBot(sessions: ComputerSessionSummary[]) {
  const index = new Map<string, ComputerSessionSummary>();
  for (const session of sessions) {
    const id = session.bot_id || "taskmaster-pa";
    const previous = index.get(id);
    if (!previous || priority(session) > priority(previous) ||
        (priority(session) === priority(previous) && session.created_at > previous.created_at)) {
      index.set(id, session);
    }
  }
  return index;
}

function activityLabel(bot: Bot, session?: ComputerSessionSummary) {
  if (!session) return bot.onboarding?.state === "active" ? "Waiting for you" : "No runs yet";
  switch (session.status) {
    case "needs_human": return "Waiting for you";
    case "running": return "Working";
    case "paused": return "Paused";
    case "failed": return "Last run failed";
    case "cancelled": return "Last run stopped";
    default: return `Last run ${ago(new Date(session.created_at * 1000).toISOString())}`;
  }
}

function moodForSession(session?: ComputerSessionSummary): BotMood {
  if (!session) return "idle";
  switch (session.status) {
    case "running": return "thinking";
    case "needs_human": return "listening";
    case "failed": return "error";
    case "done": return "done";
    default: return "idle";
  }
}

function BotRow({ bot, session, status, featured, onEdit }: {
  bot: Bot;
  session?: ComputerSessionSummary;
  status: string;
  featured?: boolean;
  onEdit: () => void;
}) {
  const params = new URLSearchParams({ bot: bot.id });
  const live = Boolean(session && isLiveJob(session));
  if (live && session) params.set("session", session.id);
  const detail = (live && (session?.latest_milestone || session?.task)) ||
    bot.tagline || bot.description || session?.task;
  const isPa = bot.id === "taskmaster-pa";
  const model3d = (bot.model_3d || (isPa ? "chad" : "lumi")) as BotModel3D;
  const modelColors = DEFAULT_MODEL_COLORS[model3d] ?? DEFAULT_MODEL_COLORS.lumi;
  const colors = toMonochromeColors({ ...modelColors, ...bot.colors });
  const stripe = identityStripe(colors, bot.id);

  const onPointerMove = (e: PointerEvent<HTMLLIElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    e.currentTarget.style.setProperty("--mx", `${Math.round(e.clientX - rect.left)}px`);
    e.currentTarget.style.setProperty("--my", `${Math.round(e.clientY - rect.top)}px`);
  };

  return (
    <li
      className={`bot-directory-row ${featured ? "is-featured" : ""} ${live ? "is-live" : ""}`}
      data-bot-id={bot.id}
      style={{ ["--bot-stripe-dark" as string]: stripe.dark, ["--bot-stripe-light" as string]: stripe.light }}
      onPointerMove={onPointerMove}
    >
      <Link
        className="bot-directory-chat"
        to={`/bots?${params}`}
        aria-label={`Chat with ${bot.name}`}
        aria-describedby={`bot-activity-${bot.id}`}
        data-testid={`chat-bot-${bot.id}`}
      >
        <div className={`bot-card-avatar-stage ${live ? "is-live" : ""}`}>
          <BotAvatar
            avatar={bot.avatar}
            model3d={model3d}
            colors={{ ...colors, bg: "transparent" }}
            name={bot.name}
            size={featured ? 58 : 48}
            isMainPa={isPa}
            interactive
            monochrome
            mood={moodForSession(session)}
          />
        </div>
        <div className="bot-directory-copy">
          <div className="bot-card-title-row">
            <strong>{bot.name}</strong>
            <ArrowUpRight size={14} className="bot-card-arrow" aria-hidden />
          </div>
          <span className="bot-directory-activity" id={`bot-activity-${bot.id}`} data-live={live}>
            {live && <span className="bot-live-dot" aria-hidden />}
            {status}
          </span>
          {detail && <p className="bot-card-detail">{detail}</p>}
        </div>
      </Link>
      <div className="bot-card-actions">
        <Link
          className="bot-card-action-btn"
          to={`/orb?bot=${encodeURIComponent(bot.id)}`}
          aria-label={`Talk to ${bot.name}`}
          title={`Talk to ${bot.name}`}
        >
          <Mic size={14} aria-hidden />
        </Link>
        <button
          type="button"
          className="icon bot-card-action-btn"
          aria-label={`Edit ${bot.name}`}
          title="Edit bot"
          onClick={onEdit}
        >
          <Pencil size={14} aria-hidden />
        </button>
      </div>
    </li>
  );
}

function BotsDirectory({ focusPrompt }: { focusPrompt: boolean }) {
  const [query, setQuery] = useState("");
  const [editor, setEditor] = useState<Bot | null>();
  const promptRef = useRef<HTMLTextAreaElement>(null);
  const [prompt, setPrompt] = useState("");
  const [creating, setCreating] = useState(false);
  const [creationError, setCreationError] = useState("");
  const { data, error, isPending, isFetching, refetch } = useQuery({
    queryKey: ["bots", "directory"],
    queryFn: api.bots,
    retry: false,
    gcTime: 0,
  });
  const activity = useQuery({
    queryKey: ["bots", "activity"],
    queryFn: () => fetchComputerSessions(),
    refetchInterval: 10_000,
    retry: false,
    gcTime: 0,
  });
  const sessions = useMemo(() => byBot(activity.data?.sessions ?? []), [activity.data]);
  const matches = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return data?.bots.filter((bot) => bot.name.toLowerCase().includes(needle)) ?? [];
  }, [data, query]);

  useEffect(() => {
    if (focusPrompt) {
      promptRef.current?.focus();
      navigate("/bots", true);
    }
  }, [focusPrompt]);

  useEffect(() => {
    const reload = () => void refetch();
    window.addEventListener("taskmaster-bots-changed", reload);
    window.addEventListener("taskmaster-reconnected", reload);
    return () => {
      window.removeEventListener("taskmaster-bots-changed", reload);
      window.removeEventListener("taskmaster-reconnected", reload);
    };
  }, [refetch]);

  async function createFromConversation(event: FormEvent) {
    event.preventDefault();
    if (!prompt.trim() || creating) return;
    setCreating(true);
    setCreationError("");
    try {
      const { bot } = await api.converseBot({ prompt: prompt.trim() });
      window.dispatchEvent(new Event("taskmaster-bots-changed"));
      navigate(`/bots?bot=${encodeURIComponent(bot.id)}`);
    } catch (err) {
      setCreationError(err instanceof Error && /already exists/i.test(err.message)
        ? "A bot already has this name. Try a different name in your description."
        : "Couldn’t finish setup. Check the bot list before trying again.");
      // A bot may have been saved even if its first assignment failed.
      void refetch();
    } finally {
      setCreating(false);
    }
  }

  const liveCount = useMemo(
    () => (activity.data?.sessions ?? []).filter((s) => isLiveJob(s)).length,
    [activity.data],
  );
  const totalBots = data?.bots.length ?? 0;

  return (
    <div className="page bot-directory" data-testid="bots-page">
      <header className="bot-directory-hero">
        <div className="bot-directory-brand">
          <div className={`bot-dir-emblem-stage ${liveCount > 0 ? "is-live" : ""}`}>
            <BotAvatar
              model3d="chad"
              colors={DEFAULT_MODEL_COLORS.chad}
              name="Taskmaster"
              size={52}
              isMainPa
              interactive
              monochrome
              mood={liveCount > 0 ? "thinking" : "idle"}
            />
          </div>
          <div className="bot-dir-heading">
            <p className="bot-dir-kicker">Roster</p>
            <h1>Bots</h1>
            <p className="bot-dir-subtitle">
              {liveCount > 0
                ? `${liveCount} ${liveCount === 1 ? "bot is" : "bots are"} working`
                : totalBots > 0
                  ? "Ready when you are"
                  : "Assistants for your computer, browser, and voice"}
            </p>
          </div>
        </div>
        <div className="bot-directory-controls">
          <Link className="bot-voice-launch" to="/orb" aria-label="Voice" title="Open voice mode">
            <Mic size={14} aria-hidden />
            <span>Voice</span>
          </Link>
          <label className="bot-directory-search">
            <Search size={14} aria-hidden />
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search bots"
              aria-label="Search bots"
            />
          </label>
        </div>
      </header>

      <div className="bot-directory-stage">
      <form className="bot-directory-create" onSubmit={createFromConversation} data-testid="bot-converse-form">
        <div className="bot-create-lead">
          <h2>New bot</h2>
          <p>Describe what it watches, which tools it uses, and how it should help.</p>
        </div>
        <textarea
          rows={2}
          ref={promptRef}
          value={prompt}
          onChange={(event) => { setPrompt(event.target.value); setCreationError(""); }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }}
          aria-label="Describe a new bot"
          placeholder="A research analyst that maps founders and compiles a table…"
          disabled={creating}
        />
        <div className="bot-create-footer">
          <div className="bot-blueprints" role="group" aria-label="Bot ideas">
            {BOT_BLUEPRINTS.map((bp) => (
              <button
                key={bp.label}
                type="button"
                className="bot-blueprint-btn"
                disabled={creating}
                onClick={() => {
                  setPrompt(bp.prompt);
                  setCreationError("");
                  promptRef.current?.focus();
                }}
              >
                {bp.label}
              </button>
            ))}
          </div>
          <div className="bot-create-actions">
            <button
              type="button"
              className="ghost"
              onClick={() => setEditor(null)}
              disabled={creating}
              data-testid="create-bot-btn"
            >
              Set up manually
            </button>
            <button type="submit" className="primary" disabled={creating || !prompt.trim()}>
              {creating ? "Creating…" : "Create bot"}
            </button>
          </div>
        </div>
        {creationError && <p className="bot-create-error" role="alert">{creationError}</p>}
      </form>

      <section className="bot-directory-roster" aria-label="Your bots">
        <div className="bot-directory-roster-head">
          <h2>Your bots</h2>
          <span className="bot-roster-count">{query.trim() ? `${matches.length} shown` : `${totalBots} ${totalBots === 1 ? "bot" : "bots"}`}</span>
        </div>
      {isPending && <Loading label="Loading bots" />}
      {error && (
        <div role="alert" className="bot-directory-notice">
          <span>Couldn’t load bots. Try again to refresh the list.</span>
          <button type="button" className="ghost" disabled={isFetching} onClick={() => void refetch()}>
            Retry
          </button>
        </div>
      )}
      {data && activity.error && (
        <div role="alert" className="bot-directory-notice">
          <span>Bot activity is unavailable.</span>
          <button type="button" className="ghost" onClick={() => void activity.refetch()}>Retry activity</button>
        </div>
      )}
      {data && matches.length === 0 && (
        <div className="bot-directory-notice" role="status">
          {query.trim() ? (
            <>
              <span>No bots match your search.</span>
              <button type="button" className="ghost" onClick={() => setQuery("")}>Clear search</button>
            </>
          ) : (
            <>
              <span>No bots yet.</span>
              <button type="button" className="ghost" onClick={() => promptRef.current?.focus()}>Describe a bot</button>
            </>
          )}
        </div>
      )}
      {matches.length > 0 && (
        <ul className="bot-directory-list" aria-label="Bots">
          {matches.map((bot, idx) => {
            const session = activity.error ? undefined : sessions.get(bot.id);
            const status = activity.error ? "" : activity.isPending ? "Checking activity…" : activityLabel(bot, session);
            const featured = idx === 0 && bot.id === "taskmaster-pa" && !query.trim() && matches.length >= 3;
            return (
              <BotRow
                key={bot.id}
                bot={bot}
                session={session}
                status={status}
                featured={featured}
                onEdit={() => setEditor(bot)}
              />
            );
          })}
        </ul>
      )}
      </section>
      </div>

      <BotEditorModal
        open={editor !== undefined}
        bot={editor ?? null}
        bots={data?.bots}
        capabilities={data?.capabilities}
        initialInstructions={prompt}
        onClose={() => setEditor(undefined)}
        onSaved={() => {
          if (editor === null) setPrompt("");
          setQuery("");
          setCreationError("");
        }}
      />
    </div>
  );
}
