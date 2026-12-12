import { lazy, useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Bot as BotIcon, Pencil, Search, Sparkle } from "lucide-react";
import { api, type Bot, type ComputerSessionSummary } from "../api";
import { isLiveJob } from "../botJob";
import { BotEditorModal } from "../components/BotEditorModal";
import { ago } from "../format";
import { fetchComputerSessions } from "../query";
import { Link, navigate, useSearch } from "../router";
import { Loading } from "../ui";
import "./Bots.css";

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

function BotRow({ bot, session, status, onEdit }: {
  bot: Bot;
  session?: ComputerSessionSummary;
  status: string;
  onEdit: () => void;
}) {
  const Glyph = bot.builtin ? Sparkle : BotIcon;
  const params = new URLSearchParams({ bot: bot.id });
  const live = session && isLiveJob(session);
  if (live) params.set("session", session.id);
  const detail = (live && (session.latest_milestone || session.task)) ||
    bot.tagline || bot.description || session?.task;
  return (
    <li className="bot-directory-row" data-bot-id={bot.id}>
      <Link
        className="bot-directory-chat"
        to={`/bots?${params}`}
        aria-label={`Chat with ${bot.name}`}
        aria-describedby={`bot-activity-${bot.id}`}
        data-testid={`chat-bot-${bot.id}`}
      >
        <Glyph size={19} strokeWidth={1.6} aria-hidden />
        <span className="bot-directory-copy">
          <strong>{bot.name}</strong>
          {detail && <span className="clip">{detail}</span>}
        </span>
        <span className="bot-directory-activity" id={`bot-activity-${bot.id}`} data-live={!!live}>
          {status}
        </span>
      </Link>
      <button type="button" className="icon" aria-label={`Edit ${bot.name}`} title="Edit bot" onClick={onEdit}>
        <Pencil size={15} aria-hidden />
      </button>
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

  return (
    <div className="page bot-directory" data-testid="bots-page">
      <header>
        <h1>Bots</h1>
        <label className="bot-directory-search">
          <Search size={15} aria-hidden />
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Search bots"
            aria-label="Search bots"
          />
        </label>
      </header>

      <form className="bot-directory-create" onSubmit={createFromConversation} data-testid="bot-converse-form">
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
          placeholder="Describe a new bot and what it should do…"
          disabled={creating}
        />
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
      </form>
      {creationError && <p role="alert">{creationError}</p>}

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
          {matches.map((bot) => {
            const session = activity.error ? undefined : sessions.get(bot.id);
            const status = activity.error ? "" : activity.isPending ? "Checking activity…" : activityLabel(bot, session);
            return (
              <BotRow key={bot.id} bot={bot} session={session} status={status} onEdit={() => setEditor(bot)} />
            );
          })}
        </ul>
      )}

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
