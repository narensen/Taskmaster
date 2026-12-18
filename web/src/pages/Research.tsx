import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import {
  ArrowUpRight,
  BookOpen,
  CalendarClock,
  Copy,
  Download,
  Globe,
  RefreshCw,
  Save,
  Search,
  Sparkles,
} from "lucide-react";
import { api, type ComputerRoutine } from "../api";
import { confirmDialog, toast } from "../overlay";
import { Link } from "../router";
import { Empty, Loading, Problem } from "../ui";
import { workspaceCall } from "../workspaceCall";
import "./Research.css";

interface Paper {
  arxiv_id: string;
  title: string;
  authors: string[];
  summary: string;
  abs_url: string;
  published: string | null;
}

interface LibraryResponse {
  papers: Paper[];
  markdown?: string;
}

type LibraryAction = "list" | "search" | "save" | "export";

interface LibraryRequest {
  action: LibraryAction;
  query?: string;
  online?: boolean;
  ids?: string[];
}

type ScheduleChoice = "weekdays" | "morning" | "weekly" | "nightly" | "hourly" | "custom";

const SCHEDULE_OPTIONS: { value: ScheduleChoice; label: string }[] = [
  { value: "weekdays", label: "Weekdays · 09:00" },
  { value: "morning", label: "Every day · 09:00" },
  { value: "weekly", label: "Weekly · Monday 03:00" },
  { value: "nightly", label: "Every night · 02:00" },
  { value: "hourly", label: "Every hour" },
  { value: "custom", label: "Custom cron…" },
];

const SCHEDULE_NAMES = new Map<string, string>([
  ["morning", "Every day · 09:00"],
  ["weekdays", "Weekdays · 09:00"],
  ["weekly", "Weekly · Monday 03:00"],
  ["nightly", "Every night · 02:00"],
  ["hourly", "Every hour"],
  ["0 9 * * *", "Every day · 09:00"],
  ["0 9 * * 1-5", "Weekdays · 09:00"],
  ["0 3 * * 1", "Weekly · Monday 03:00"],
  ["0 2 * * *", "Every night · 02:00"],
  ["0 * * * *", "Every hour"],
]);

function formatSchedule(schedule: string): string {
  const clean = schedule.trim();
  return SCHEDULE_NAMES.get(clean) || clean || "Custom schedule";
}

function formatPublished(raw: string | null): string {
  if (!raw) return "Date unavailable";
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return date.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}

function formatWhen(iso?: string | null): string {
  if (!iso) return "";
  const timestamp = Date.parse(iso);
  if (Number.isNaN(timestamp)) return iso;
  return new Date(timestamp).toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function isResearchRoutine(routine: ComputerRoutine): boolean {
  return /arxiv|research|literature/i.test(`${routine.name} ${routine.prompt}`);
}

function buildRoutinePrompt(topic: string): string {
  const clean = topic.trim().replace(/\s+/g, " ");
  return [
    `Run an arXiv literature check on "${clean}".`,
    "",
    "Steps:",
    "1. Search arXiv for recent papers about this topic. Save only useful metadata to the local paper library; never download PDFs.",
    "2. Write a concise digest with titles, authors, arXiv IDs, links, dates, and one-line relevance notes.",
    "3. Keep results local for review. Do not send email, messages, invitations, or any external communication automatically — leave outreach as drafts only.",
  ].join("\n");
}

function PaperCard({
  paper,
  scope,
  selected,
  saved,
  onToggle,
}: {
  paper: Paper;
  scope: "library" | "discover";
  selected: boolean;
  saved?: boolean;
  onToggle: () => void;
}) {
  return (
    <li className="research-paper" data-testid={`${scope}-paper-${paper.arxiv_id}`}>
      <input
        type="checkbox"
        className="research-paper-check"
        checked={selected}
        onChange={onToggle}
        aria-label={`Select ${paper.title} from ${scope === "library" ? "saved library" : "arXiv results"}`}
      />
      <div className="research-paper-body">
        <div className="research-paper-title-row">
          <a
            className="research-paper-title"
            href={paper.abs_url}
            target="_blank"
            rel="noopener noreferrer"
          >
            <span>{paper.title}</span>
            <ArrowUpRight size={13} aria-hidden />
          </a>
          {saved && <span className="research-badge">In library</span>}
        </div>
        <div className="research-paper-meta">
          <span className="mono">arXiv:{paper.arxiv_id}</span>
          <span>{formatPublished(paper.published)}</span>
        </div>
        {paper.authors.length > 0 && (
          <p className="research-paper-authors">{paper.authors.join(", ")}</p>
        )}
        {paper.summary && <p className="research-paper-summary">{paper.summary}</p>}
      </div>
    </li>
  );
}

export function Research() {
  const [library, setLibrary] = useState<Paper[]>([]);
  const [libraryLimit, setLibraryLimit] = useState(100);
  const [libraryLoading, setLibraryLoading] = useState(false);
  const [libraryLoaded, setLibraryLoaded] = useState(false);
  const [libraryError, setLibraryError] = useState<string | null>(null);
  const [libraryQuery, setLibraryQuery] = useState("");
  const [libraryActiveQuery, setLibraryActiveQuery] = useState("");
  const [selectedLibrary, setSelectedLibrary] = useState<Set<string>>(() => new Set());

  const loadLibrary = useCallback(async (query = "") => {
    setLibraryLoading(true);
    setLibraryError(null);
    const trimmed = query.trim();
    try {
      const body: LibraryRequest = trimmed
        ? { action: "search", query: trimmed, online: false }
        : { action: "list" };
      const res = await workspaceCall<LibraryResponse>("/api/research/library", body);
      const papers = Array.isArray(res.papers) ? res.papers : [];
      setLibrary(papers);
      setLibraryLimit(100);
      setLibraryActiveQuery(trimmed);
      setLibraryLoaded(true);
      const ids = new Set(papers.map((paper) => paper.arxiv_id));
      setSelectedLibrary((previous) => new Set([...previous].filter((id) => ids.has(id))));
    } catch {
      setLibraryError("Couldn’t load saved papers. Check the daemon and try again.");
      setLibraryLoaded(true);
    } finally {
      setLibraryLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadLibrary();
  }, [loadLibrary]);

  const allLibrarySelected =
    library.length > 0 && library.every((paper) => selectedLibrary.has(paper.arxiv_id));

  const toggleLibraryPaper = (id: string) => {
    setSelectedLibrary((previous) => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const toggleAllLibrary = () => {
    setSelectedLibrary(allLibrarySelected ? new Set() : new Set(library.map((paper) => paper.arxiv_id)));
  };

  const submitLibrarySearch = (event: FormEvent) => {
    event.preventDefault();
    void loadLibrary(libraryQuery);
  };

  const clearLibrarySearch = () => {
    setLibraryQuery("");
    void loadLibrary("");
  };

  const [onlineQuery, setOnlineQuery] = useState("");
  const [onlineOptIn, setOnlineOptIn] = useState(false);
  const [onlineResults, setOnlineResults] = useState<Paper[] | null>(null);
  const [onlineSearchedQuery, setOnlineSearchedQuery] = useState("");
  const [onlineSearching, setOnlineSearching] = useState(false);
  const [onlineError, setOnlineError] = useState<string | null>(null);
  const [selectedCandidates, setSelectedCandidates] = useState<Set<string>>(() => new Set());
  const [savingPapers, setSavingPapers] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saveIdText, setSaveIdText] = useState("");

  const libraryIds = useMemo(() => new Set(library.map((paper) => paper.arxiv_id)), [library]);
  const pendingSaveIds = saveIdText
    .split(/[\s,;]+/)
    .map((id) => id.trim())
    .filter(Boolean);

  const searchOnline = async (event?: FormEvent) => {
    event?.preventDefault();
    const query = onlineQuery.trim();
    if (!onlineOptIn) {
      setOnlineError("Turn on online arXiv requests before searching arXiv.");
      return;
    }
    if (!query) return;
    setOnlineSearching(true);
    setOnlineError(null);
    setSaveError(null);
    setOnlineResults(null);
    setOnlineSearchedQuery("");
    setSelectedCandidates(new Set());
    try {
      const res = await workspaceCall<LibraryResponse>("/api/research/library", {
        action: "search",
        query,
        online: true,
      });
      const papers = Array.isArray(res.papers) ? res.papers : [];
      setOnlineResults(papers);
      setOnlineSearchedQuery(query);
    } catch {
      setOnlineError("Couldn’t search arXiv online. Nothing was saved; try again.");
    } finally {
      setOnlineSearching(false);
    }
  };

  const toggleCandidatePaper = (id: string) => {
    setSelectedCandidates((previous) => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const allCandidatesSelected =
    onlineResults !== null &&
    onlineResults.length > 0 &&
    onlineResults.every((paper) => selectedCandidates.has(paper.arxiv_id));

  const toggleAllCandidates = () => {
    if (!onlineResults) return;
    setSelectedCandidates(
      allCandidatesSelected ? new Set() : new Set(onlineResults.map((paper) => paper.arxiv_id)),
    );
  };

  const savePapers = async (ids: string[], source: "selected" | "ids") => {
    const unique = [...new Set(ids.map((id) => id.trim()).filter(Boolean))];
    if (unique.length === 0) return;
    const confirmed = await confirmDialog({
      title: `Save ${unique.length} paper${unique.length === 1 ? "" : "s"} to your library?`,
      body: "This makes one explicit arXiv metadata request and stores titles, authors, abstracts, dates, and links locally. No PDFs are downloaded and nothing is sent anywhere else.",
      confirmLabel: "Save papers",
    });
    if (!confirmed) return;
    setSavingPapers(true);
    setSaveError(null);
    try {
      await workspaceCall<LibraryResponse>("/api/research/library", {
        action: "save",
        ids: unique,
        online: true,
      });
      setSelectedCandidates(new Set());
      if (source === "ids") setSaveIdText("");
      toast(
        `Saved ${unique.length} paper${unique.length === 1 ? "" : "s"}`,
        "Metadata only · no PDFs downloaded",
      );
      await loadLibrary(libraryActiveQuery);
    } catch {
      setSaveError("Couldn’t save those papers. Check the arXiv IDs and connection, then try again.");
    } finally {
      setSavingPapers(false);
    }
  };

  const submitSaveIds = (event: FormEvent) => {
    event.preventDefault();
    if (!onlineOptIn || pendingSaveIds.length === 0) return;
    void savePapers(pendingSaveIds, "ids");
  };

  const [exportMarkdown, setExportMarkdown] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportError, setExportError] = useState<string | null>(null);

  const runExport = async () => {
    setExporting(true);
    setExportError(null);
    const body: LibraryRequest = { action: "export" };
    if (selectedLibrary.size > 0) {
      body.ids = library
        .filter((paper) => selectedLibrary.has(paper.arxiv_id))
        .map((paper) => paper.arxiv_id);
    } else if (libraryActiveQuery) {
      body.query = libraryActiveQuery;
    }
    try {
      const res = await workspaceCall<LibraryResponse>("/api/research/library", body);
      setExportMarkdown(res.markdown ?? "");
      toast("Citations exported", "Preview ready below — nothing was sent.");
    } catch {
      setExportError("Couldn’t export citations. Try again.");
    } finally {
      setExporting(false);
    }
  };

  const copyMarkdown = async () => {
    if (exportMarkdown === null) return;
    try {
      if (!navigator.clipboard?.writeText) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(exportMarkdown);
      toast("Markdown copied");
    } catch {
      toast("Couldn’t copy", "Select the Markdown and copy it manually.");
    }
  };

  const downloadMarkdown = () => {
    if (exportMarkdown === null) return;
    const blob = new Blob([exportMarkdown], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "arxiv-citations.md";
    document.body.appendChild(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
  };

  const [routines, setRoutines] = useState<ComputerRoutine[]>([]);
  const [routinesLoading, setRoutinesLoading] = useState(false);
  const [routinesLoaded, setRoutinesLoaded] = useState(false);
  const [routinesError, setRoutinesError] = useState<string | null>(null);

  const loadRoutines = useCallback(async () => {
    setRoutinesLoading(true);
    setRoutinesError(null);
    try {
      const res = await api.computerRoutines();
      setRoutines(Array.isArray(res.routines) ? res.routines : []);
    } catch {
      setRoutinesError("Couldn’t load scheduled research routines.");
    } finally {
      setRoutinesLoading(false);
      setRoutinesLoaded(true);
    }
  }, []);

  useEffect(() => {
    void loadRoutines();
  }, [loadRoutines]);

  const researchRoutines = useMemo(
    () => routines.filter(isResearchRoutine).slice(0, 8),
    [routines],
  );

  const [routineName, setRoutineName] = useState("arXiv research digest");
  const [routineTopic, setRoutineTopic] = useState("");
  const [routineSchedule, setRoutineSchedule] = useState<ScheduleChoice>("weekdays");
  const [routineCron, setRoutineCron] = useState("0 9 * * 1-5");
  const [routineNotify, setRoutineNotify] = useState(true);
  const [routineSaving, setRoutineSaving] = useState(false);
  const [routineError, setRoutineError] = useState<string | null>(null);

  const submitRoutine = async (event: FormEvent) => {
    event.preventDefault();
    const topic = routineTopic.trim();
    if (!topic) {
      setRoutineError("Add a research topic first.");
      return;
    }
    const customCron = routineCron.trim();
    if (routineSchedule === "custom" && customCron.split(/\s+/).length !== 5) {
      setRoutineError("Enter a 5-field cron expression, such as 0 9 * * 1-5.");
      return;
    }
    const schedule = routineSchedule === "custom" ? customCron : routineSchedule;
    const name = routineName.trim() || `arXiv research: ${topic.slice(0, 52)}`;
    const prompt = buildRoutinePrompt(topic);
    setRoutineError(null);

    const confirmed = await confirmDialog({
      title: "Schedule this arXiv research routine?",
      body: `“${name}” will run ${formatSchedule(schedule)}. It searches arXiv for “${topic}”, saves useful metadata locally, and prepares a digest in Routines for your review. The bot is instructed to never send email or messages automatically.`,
      confirmLabel: "Create routine",
    });
    if (!confirmed) return;

    setRoutineSaving(true);
    try {
      const created = await api.upsertComputerRoutine({
        name,
        kind: "cron",
        schedule,
        prompt,
        bot_id: "taskmaster-pa",
        mode: "virtual",
        enabled: true,
        notify: routineNotify,
      });
      setRoutines((previous) => [created, ...previous.filter((routine) => routine.id !== created.id)]);
      toast("Research routine scheduled", "Review and manage it in Routines.");
      setRoutineTopic("");
    } catch {
      setRoutineError("Couldn’t schedule the routine. Check the schedule and try again.");
    } finally {
      setRoutineSaving(false);
    }
  };

  return (
    <div className="page research-page" data-testid="research-page">
      <header className="page-head research-head">
        <div className="grow">
          <h1>Research</h1>
          <p className="page-lede">
            Keep a private local arXiv paper library, search it offline, and discover new work only when you choose.
          </p>
        </div>
      </header>

      <section className="research-section" aria-labelledby="research-library-heading" data-testid="research-library">
        <div className="research-section-head">
          <div>
            <h2 id="research-library-heading">
              <BookOpen size={17} aria-hidden /> Saved library
              <span className="research-count">{library.length}</span>
            </h2>
            <p className="research-note">
              Offline search over titles, authors, abstracts, and arXiv IDs. Metadata only — no PDFs are downloaded.
            </p>
          </div>
          <div className="research-actions">
            <button
              type="button"
              className="ghost small"
              disabled={libraryLoading}
              onClick={() => void loadLibrary(libraryActiveQuery)}
            >
              <RefreshCw size={12} aria-hidden /> {libraryLoading ? "Refreshing…" : "Refresh library"}
            </button>
          </div>
        </div>

        <form className="research-search-row" onSubmit={submitLibrarySearch}>
          <div className="search-field grow">
            <Search size={15} aria-hidden />
            <input
              type="search"
              value={libraryQuery}
              onChange={(event) => setLibraryQuery(event.target.value)}
              placeholder="Search saved papers"
              aria-label="Search saved papers"
            />
          </div>
          <button type="submit" disabled={libraryLoading}>
            {libraryLoading ? "Searching…" : "Search library"}
          </button>
          {libraryActiveQuery && (
            <button type="button" className="ghost" onClick={clearLibrarySearch} disabled={libraryLoading}>
              Clear
            </button>
          )}
        </form>
        {libraryActiveQuery && (
          <p className="research-hint" role="status">
            Showing offline matches for “{libraryActiveQuery}”.
          </p>
        )}

        <Problem error={libraryError} onRetry={() => void loadLibrary(libraryActiveQuery)} />
        {libraryLoading && !libraryLoaded && <Loading rows={3} tall label="Loading saved papers" />}

        {!libraryLoading && !libraryError && libraryLoaded && library.length === 0 && (
          <Empty
            title={libraryActiveQuery ? "No saved papers match" : "Your library is empty"}
            icon={<BookOpen size={18} strokeWidth={1.5} />}
          >
            {libraryActiveQuery
              ? "Try a different offline search, or find papers on arXiv below."
              : "Search arXiv online or save known arXiv IDs to add papers here."}
          </Empty>
        )}

        {library.length > 0 && (
          <>
            <div className="research-list-toolbar">
              <label className="research-check">
                <input
                  type="checkbox"
                  checked={allLibrarySelected}
                  onChange={toggleAllLibrary}
                  aria-label="Select all saved papers"
                />
                <span>Select all</span>
              </label>
              <span className="small muted grow">
                {selectedLibrary.size > 0
                  ? `${selectedLibrary.size} selected`
                  : `${library.length} saved paper${library.length === 1 ? "" : "s"}`}
              </span>
              <button
                type="button"
                className="small"
                disabled={exporting || libraryLoading}
                onClick={() => void runExport()}
              >
                <Download size={12} aria-hidden /> {exporting ? "Exporting…" : "Export citations"}
              </button>
            </div>
            <p className="research-hint">
              Exports selected papers, or all matching saved papers when none are selected. Nothing is sent automatically.
            </p>
            <ul className="research-paper-list">
              {library.slice(0, libraryLimit).map((paper) => (
                <PaperCard
                  key={paper.arxiv_id}
                  paper={paper}
                  scope="library"
                  selected={selectedLibrary.has(paper.arxiv_id)}
                  onToggle={() => toggleLibraryPaper(paper.arxiv_id)}
                />
              ))}
            </ul>
            {library.length > libraryLimit && (
              <div className="row gap" style={{ justifyContent: "center", marginTop: 8 }}>
                <button type="button" className="small" onClick={() => setLibraryLimit((n) => n + 100)}>
                  Show more papers ({library.length - libraryLimit} remaining)
                </button>
              </div>
            )}
          </>
        )}

        <Problem error={exportError} onRetry={() => void runExport()} />
        {exportMarkdown !== null && (
          <div className="research-export" data-testid="research-export">
            <div className="research-export-head">
              <h3>Citation export</h3>
              <div className="research-actions">
                <button type="button" className="small" onClick={() => void copyMarkdown()}>
                  <Copy size={12} aria-hidden /> Copy Markdown
                </button>
                <button type="button" className="small" onClick={downloadMarkdown}>
                  <Download size={12} aria-hidden /> Download .md
                </button>
              </div>
            </div>
            {exportMarkdown.trim() ? (
              <pre data-testid="research-export-markdown">{exportMarkdown}</pre>
            ) : (
              <p className="research-hint">No saved papers matched this export.</p>
            )}
          </div>
        )}
      </section>

      <section className="research-section" aria-labelledby="research-discover-heading" data-testid="research-discover">
        <div className="research-section-head">
          <div>
            <h2 id="research-discover-heading">
              <Globe size={17} aria-hidden /> Discover on arXiv
              <Sparkles size={14} aria-hidden />
            </h2>
            <p className="research-note">
              Online access is off by default. When you allow it, a search makes one metadata request to arXiv and
              nothing is saved until you confirm.
            </p>
          </div>
        </div>

        <form className="research-online-form" onSubmit={(event) => void searchOnline(event)}>
          <div className="research-search-row">
            <div className="search-field grow">
              <Search size={15} aria-hidden />
              <input
                type="search"
                value={onlineQuery}
                onChange={(event) => setOnlineQuery(event.target.value)}
                placeholder="e.g. retrieval augmented generation"
                aria-label="arXiv query"
              />
            </div>
            <button
              type="submit"
              disabled={!onlineOptIn || !onlineQuery.trim() || onlineSearching}
            >
              {onlineSearching ? "Searching arXiv…" : "Search arXiv online"}
            </button>
          </div>
          <label className="research-optin">
            <input
              type="checkbox"
              checked={onlineOptIn}
              onChange={(event) => setOnlineOptIn(event.target.checked)}
            />
            <span>Allow online arXiv requests</span>
          </label>
          <p className="research-optin-note">
            Required for online searches and metadata saves. One request per action; no PDFs are downloaded.
          </p>
        </form>

        <Problem error={onlineError} onRetry={() => void searchOnline()} />
        {saveError && <Problem error={saveError} />}
        {onlineSearching && <Loading rows={2} tall label="Searching arXiv" />}

        {onlineResults !== null && !onlineSearching && (
          <div className="research-results" data-testid="research-online-results">
            <div className="research-list-toolbar">
              {onlineResults.length > 0 && (
                <label className="research-check">
                  <input
                    type="checkbox"
                    checked={allCandidatesSelected}
                    onChange={toggleAllCandidates}
                    aria-label="Select all arXiv results"
                  />
                  <span>Select all</span>
                </label>
              )}
              <span className="small muted grow">
                {onlineResults.length === 0
                  ? `No arXiv matches for “${onlineSearchedQuery}”.`
                  : `${onlineResults.length} arXiv result${onlineResults.length === 1 ? "" : "s"} for “${onlineSearchedQuery}” · not saved yet`}
              </span>
              {onlineResults.length > 0 && (
                <button
                  type="button"
                  className="small"
                  disabled={!onlineOptIn || selectedCandidates.size === 0 || savingPapers}
                  onClick={() => void savePapers([...selectedCandidates], "selected")}
                >
                  <Save size={12} aria-hidden />{" "}
                  {savingPapers
                    ? "Saving…"
                    : `Save selected${selectedCandidates.size > 0 ? ` (${selectedCandidates.size})` : ""}`}
                </button>
              )}
            </div>

            {onlineResults.length === 0 ? (
              <Empty title="No arXiv matches" icon={<Search size={18} strokeWidth={1.5} />}>
                Try a broader query or check the spelling.
              </Empty>
            ) : (
              <ul className="research-paper-list">
                {onlineResults.map((paper) => (
                  <PaperCard
                    key={paper.arxiv_id}
                    paper={paper}
                    scope="discover"
                    selected={selectedCandidates.has(paper.arxiv_id)}
                    saved={libraryIds.has(paper.arxiv_id)}
                    onToggle={() => toggleCandidatePaper(paper.arxiv_id)}
                  />
                ))}
              </ul>
            )}
          </div>
        )}

        <form className="research-id-form" onSubmit={submitSaveIds}>
          <div className="research-id-row">
            <input
              type="text"
              value={saveIdText}
              onChange={(event) => setSaveIdText(event.target.value)}
              placeholder="1706.03762, hep-th/9901001"
              aria-label="Save by arXiv ID"
            />
            <button type="submit" disabled={!onlineOptIn || pendingSaveIds.length === 0 || savingPapers}>
              <Save size={12} aria-hidden /> {savingPapers ? "Saving…" : "Save IDs"}
            </button>
          </div>
          <p className="research-hint">
            Save known arXiv IDs or abstract URLs directly. You’ll confirm before any metadata request is sent.
          </p>
        </form>
      </section>

      <section
        className="research-section research-routine-section"
        aria-labelledby="research-routine-heading"
        data-testid="research-routine"
      >
        <div className="research-section-head">
          <div>
            <h2 id="research-routine-heading">
              <CalendarClock size={17} aria-hidden /> Scheduled arXiv research
            </h2>
            <p className="research-note">
              Create a recurring routine that checks arXiv on a schedule, saves useful papers, and prepares a local
              digest for review in Routines. The bot is instructed to keep outreach in drafts.
            </p>
          </div>
          <div className="research-actions">
            <Link to="/routines" className="small">
              Manage in Routines <ArrowUpRight size={12} aria-hidden />
            </Link>
          </div>
        </div>

        <form className="research-routine-form" onSubmit={submitRoutine}>
          <div className="research-routine-grid">
            <label className="research-field">
              <span>Routine name</span>
              <input
                type="text"
                value={routineName}
                onChange={(event) => setRoutineName(event.target.value)}
                placeholder="arXiv research digest"
                aria-label="Routine name"
              />
            </label>
            <label className="research-field">
              <span>Research topic</span>
              <input
                type="text"
                value={routineTopic}
                onChange={(event) => setRoutineTopic(event.target.value)}
                placeholder="e.g. efficient transformers"
                aria-label="Research topic"
              />
            </label>
            <label className="research-field">
              <span>Schedule</span>
              <select
                value={routineSchedule}
                onChange={(event) => setRoutineSchedule(event.target.value as ScheduleChoice)}
                aria-label="Schedule"
              >
                {SCHEDULE_OPTIONS.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </label>
            {routineSchedule === "custom" && (
              <label className="research-field">
                <span>Cron expression</span>
                <input
                  type="text"
                  value={routineCron}
                  onChange={(event) => setRoutineCron(event.target.value)}
                  placeholder="0 9 * * 1-5"
                  aria-label="Cron expression"
                />
              </label>
            )}
          </div>
          <label className="research-check">
            <input
              type="checkbox"
              checked={routineNotify}
              onChange={(event) => setRoutineNotify(event.target.checked)}
            />
            <span>Notify me in Inbox when a digest is ready</span>
          </label>
          <div className="research-form-actions">
            <button
              type="submit"
              className="primary"
              disabled={routineSaving || !routineTopic.trim()}
            >
              <CalendarClock size={13} aria-hidden />{" "}
              {routineSaving ? "Scheduling…" : "Schedule research routine"}
            </button>
            <p className="research-hint">
              You’ll confirm the routine and schedule before anything is created.
            </p>
          </div>
        </form>

        <Problem error={routineError} />

        <div className="research-routine-list-head">
          <h3>Research routines</h3>
          {routinesLoading && <span className="small muted" role="status">Loading routines…</span>}
        </div>
        <Problem error={routinesError} onRetry={() => void loadRoutines()} />
        {routinesLoaded && !routinesLoading && !routinesError && researchRoutines.length === 0 && (
          <p className="research-hint">No scheduled research routines yet.</p>
        )}
        {researchRoutines.length > 0 && (
          <ul className="research-routine-list">
            {researchRoutines.map((routine) => (
              <li
                key={routine.id}
                className="research-routine-row"
                data-testid={`research-routine-${routine.id}`}
              >
                <div className="research-routine-main">
                  <strong>{routine.name}</strong>
                  <span className="small muted">
                    {formatSchedule(routine.schedule)} · {routine.enabled ? "Active" : "Paused"}
                    {routine.next_run_at ? ` · next ${formatWhen(routine.next_run_at)}` : ""}
                  </span>
                </div>
                <Link to="/routines" className="small">
                  Open
                </Link>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
