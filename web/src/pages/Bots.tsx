import { lazy, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Activity, ArrowUpRight, CirclePause, MessageCircleQuestion, Mic, Plus, Pencil, Search } from "lucide-react";
import { api, type Bot, type ComputerSessionSummary } from "../api";
import { isLiveJob } from "../botJob";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "../components/BotAvatar";
import type { BotModel3D, BotMood } from "../components/BotScene3D";
import { BotEditorModal } from "../components/BotEditorModal";
import { ago } from "../format";
import { useBotActivity, outcome } from "../botActivity";
import { BotHistory } from "../components/BotHistory";
import { Link, navigate, useSearch } from "../router";
import { Loading } from "../ui";
import "./Bots.css";

const BOT_BLUEPRINTS = [
  {
    label: "Research analyst",
    model: "nova",
    summary: "Compare sources and organize findings.",
    prompt: "Create a Research Analyst bot that browses portals, maps patents and founders, and compiles structured tables.",
  },
  {
    label: "Inbox triager",
    model: "pip",
    summary: "Flag urgent messages and draft replies.",
    prompt: "Create an Inbox Triager bot that watches important messages, summarizes urgent threads, and drafts replies for my approval.",
  },
  {
    label: "Meeting brief",
    model: "hex",
    summary: "Prepare talking points and follow-up tasks.",
    prompt: "Create a Meeting Brief bot that prepares talking points before calls and turns notes into clear follow-up tasks.",
  },
  {
    label: "Web operator",
    model: "lumi",
    summary: "Collect data and fill out forms in Chrome.",
    prompt: "Create a Web Operator bot that uses my Chrome tabs to fill forms, gather data across pages, and verify results.",
  },
] as const;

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
  if (session && outcome(session) === "Unverified") return "Goal not verified";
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

function BotPortrait({ bot, session, status, onEdit }: {
  bot: Bot;
  session?: ComputerSessionSummary;
  status: string;
  onEdit: () => void;
}) {
  const params = new URLSearchParams({ bot: bot.id });
  const live = Boolean(session && isLiveJob(session));
  if (live && session) params.set("session", session.id);
  const StatusIcon = session?.status === "needs_human" ? MessageCircleQuestion
    : session?.status === "paused" ? CirclePause
    : session?.status === "running" ? Activity : null;
  const sessionDetail = session?.status === "needs_human" || session?.status === "paused"
    ? (session.status_line || session.latest_milestone)
    : (session?.latest_milestone || session?.status_line);
  const detail = (live && (sessionDetail || session?.task)) ||
    bot.tagline || bot.description || session?.task;
  const isPa = bot.id === "taskmaster-pa";
  const model3d = (bot.model_3d || (isPa ? "chad" : "lumi")) as BotModel3D;
  const modelColors = DEFAULT_MODEL_COLORS[model3d] ?? DEFAULT_MODEL_COLORS.lumi;
  const colors = { ...modelColors, ...bot.colors };
  return (
    <li className="bot-directory-row" data-bot-id={bot.id} data-bot-hover-box>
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
            size={isPa ? 156 : 116}
            isMainPa={isPa}
            interactive
            mood={moodForSession(session)}
          />
        </div>
        <div className="bot-directory-copy">
          <div className="bot-card-title-row">
            <strong title={bot.name}>{bot.name}</strong>
          </div>
          <span className="bot-directory-activity" id={`bot-activity-${bot.id}`} data-live={live}>
            {StatusIcon && <StatusIcon size={16} aria-hidden />}
            {status}
          </span>
          {detail && <p className="bot-card-detail" title={detail}>{detail}</p>}
          <span className="bot-open-chat">Open chat <ArrowUpRight size={15} aria-hidden /></span>
        </div>
      </Link>
      <div className="bot-directory-actions">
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
  const [expanded, setExpanded] = useState(focusPrompt);
  const promptRef = useRef<HTMLTextAreaElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [prompt, setPrompt] = useState("");
  const [creating, setCreating] = useState(false);
  const [creationError, setCreationError] = useState("");
  const { data, error, isPending, isFetching, refetch } = useQuery({
    queryKey: ["bots", "directory"],
    queryFn: api.bots,
    retry: false,
    gcTime: 0,
  });
  const activity = useBotActivity();
  const history = new URLSearchParams(useSearch()).get("view") === "history";
  const waiting = useMemo(() => activity.data?.sessions.filter(s => s.status === "needs_human").length ?? 0, [activity.data]);
  const sessions = useMemo(() => byBot(activity.data?.sessions ?? []), [activity.data]);
  const matches = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return data?.bots ?? [];
    return data?.bots.filter((bot) =>
      [bot.name, bot.id, bot.tagline, bot.description].filter(Boolean).join(" ").toLowerCase().includes(needle)
    ) ?? [];
  }, [data, query]);

  useEffect(() => {
    if (focusPrompt) {
      setExpanded(true);
      navigate("/bots", true);
    }
    if (expanded) promptRef.current?.focus();
  }, [focusPrompt, expanded]);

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

  const totalBots = data?.bots.length ?? 0;

  function chooseIdea(description: string) {
    setPrompt(description);
    setCreationError("");
    setExpanded(true);
    promptRef.current?.focus();
  }

  return (
    <div className="page bot-directory" data-testid="bots-page">
      <header className="bot-directory-hero">
        <h1>Bots</h1>
        <div className="bot-directory-controls">
          <Link className="bot-voice-launch" to="/orb" aria-label="Voice" title="Open voice mode">
            <Mic size={14} aria-hidden />
            <span>Voice</span>
          </Link>
          <button className="primary" type="button" aria-expanded={expanded} disabled={creating}
            onClick={() => setExpanded(!expanded)}>
            {!expanded && <Plus size={16} aria-hidden />}{expanded ? "Close setup" : "New bot"}
          </button>
        </div>
      </header>

      <div className="bot-directory-stage">
      {expanded && (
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
            placeholder="Describe a new bot…"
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
                  onClick={() => chooseIdea(bp.prompt)}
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
      )}

      <nav className="bot-views" aria-label="Bot views">
        <Link to="/bots" aria-current={!history ? "page" : undefined}>Directory</Link>
        <Link to="/bots?view=history" aria-current={history ? "page" : undefined}>Run history</Link>
        {!activity.error && waiting > 0 && <Link to="/inbox">{waiting} need{waiting === 1 ? "s" : ""} you</Link>}
      </nav>
      {history ? activity.isPending ? <Loading label="Loading history" /> : activity.error ?
        <div role="alert" className="bot-directory-notice">Couldn’t load run history.
          <button className="ghost" onClick={() => void activity.refetch()}>Retry activity</button>
        </div> : <BotHistory sessions={activity.data.sessions} /> :
      <section className="bot-directory-roster" aria-label="Your bots">
        {(totalBots > 1 || query) && <div className="bot-directory-roster-head">
          <label className="bot-directory-search">
            <Search size={16} aria-hidden />
            <input ref={searchRef} type="search" value={query} onChange={event => setQuery(event.target.value)}
              onKeyDown={event => {
                if (event.key === "Escape" && query) {
                  event.preventDefault();
                  setQuery("");
                }
              }}
              placeholder="Search bots" aria-label="Search bots" />
          </label>
          {data && <span className="bot-roster-count" role="status">
            {query.trim() ? `${matches.length} shown` : `${totalBots} ${totalBots === 1 ? "bot" : "bots"}`}
          </span>}
        </div>}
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
              <button type="button" className="ghost" onClick={() => { setQuery(""); searchRef.current?.focus(); }}>Clear search</button>
            </>
          ) : (
            <>
              <span>No bots yet.</span>
              <button type="button" className="ghost" onClick={() => expanded ? promptRef.current?.focus() : setExpanded(true)}>Describe a bot</button>
            </>
          )}
        </div>
      )}
      {matches.length > 0 && (
        <ul className="bot-directory-list" aria-label="Bots">
          {matches.map((bot) => {
            const session = activity.error ? undefined : sessions.get(bot.id);
            const status = activity.error ? "Activity unavailable" : activity.isPending ? "Checking activity…" : activityLabel(bot, session);
            return (
              <BotPortrait
                key={bot.id}
                bot={bot}
                session={session}
                status={status}
                onEdit={() => setEditor(bot)}
              />
            );
          })}
        </ul>
      )}
      </section>}
      {!history && !expanded && !query && data && !error && totalBots <= 1 && !prompt && (
        <section className="bot-ideas" aria-label="Bot ideas">
          <h2>Start from an idea</h2>
          <div>
            {BOT_BLUEPRINTS.map(bp => (
              <button type="button" key={bp.label} onClick={() => chooseIdea(bp.prompt)}>
                <BotAvatar name={bp.label} model3d={bp.model} size={72} />
                <Plus className="idea-add" size={16} aria-hidden />
                <strong>{bp.label}</strong>
                <span>{bp.summary}</span>
              </button>
            ))}
          </div>
        </section>
      )}
      </div>

      <BotEditorModal
        open={editor !== undefined}
        bot={editor ?? null}
        bots={data?.bots}
        avatars={data?.avatars}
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
