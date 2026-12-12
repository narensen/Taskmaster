import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import {
  AlertCircle,
  AppWindow,
  ArrowLeft,
  ArrowUp,
  Bot as BotIcon,
  Brain,
  Camera,
  Check,
  CheckCircle2,
  ChevronRight,
  Clock,
  Copy,
  Edit3,
  ExternalLink,
  FileText,
  Hand,
  Info,
  Keyboard,
  Laptop,
  Layout,
  Maximize2,
  Mic,
  MicOff,
  Minimize2,
  Monitor,
  MousePointer2,
  PanelRight,
  Paperclip,
  PictureInPicture2,
  Play,
  Power,
  RefreshCw,
  RotateCcw,
  Settings as SettingsIcon,
  ShieldAlert,
  Square,
  Trash2,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type BotCard,
  type BotPage,
  type BotTask,
  type ColorThemePreset,
  type ComputerSession,
  type ComputerSessionSummary,
  type ComputerSettings,
  type DocArtifact,
  type ProviderStatus,
  type Skill,
  type UiPreviewCard,
  type WatchRun,
} from "../api";
import { SelectMenu } from "./SelectMenu";
import { BotAvatar, DEFAULT_MODEL_COLORS } from "./BotAvatar";
import type { BotModel3D, BotMood } from "./BotScene3D";
import { BotEditorModal } from "./BotEditorModal";
import { BotMarkdown } from "./BotMarkdown";
import { BotJobCard } from "./BotJobCard";
import { BotCardView } from "./BotCard";
import { PageView } from "./PageView";
import { isLiveJob, jobStatusLine, parseSteerCommand } from "../botJob";
import { ComputerLogsPanel } from "./ComputerLogsPanel";
import { ComputerRoutinesPanel } from "./ComputerRoutinesPanel";
import { ComputerSettingsPanel } from "./ComputerSettingsPanel";
import { DocPreviewCard } from "./DocPreviewCard";
import { MuseCanvasPanel } from "./MuseCanvasPanel";
import { UserMemoryPanel } from "./UserMemoryPanel";
import { isDesktop, toggleOrbWindow } from "../desktop";
import { VoiceController, type VoicePhase } from "../voice";
import { classifySpokenTurn, formatVoiceStateLine } from "../voiceRouting";
import { applyComputerStreamEvent, subscribeComputerStream } from "../computerStream";
import { ProviderLogo } from "../providers/logos";
import { toast } from "../overlay";
import { refreshProvider, useProviders, useSettings } from "../query";
import { offeredModel, startingChoice, suggestLineup } from "../rolechoice";
import { Link, navigate } from "../router";
import { botSubagentRoute } from "../run/Flow";
import { Switch } from "../ui";

const QUICK_APPS = [
  { id: "cursor", label: "Cursor" },
  { id: "code", label: "VS Code" },
  { id: "google-chrome", label: "Chrome" },
  { id: "firefox", label: "Firefox" },
];

const QUICK_TASKS = [
  {
    title: "Create a slide deck",
    prompt: "Create a 6-slide presentation on how lo-fi beats help deep study with charts & tips",
  },
  {
    title: "Draft an executive doc",
    prompt: "Write an executive Word doc (.docx) summarizing our Q3 roadmap with a table",
  },
  {
    title: "Automate browser search",
    prompt: "Open Chrome and search YouTube for relaxing lo-fi beats",
  },
  {
    title: "Inspect open windows",
    prompt: "Take a screenshot and list what windows are visible on my desktop",
  },
];

const SLASH_COMMANDS = [
  { id: "voice", label: "/voice", desc: "Toggle full-duplex Voice Mode (Mic + Auto-Speak)" },
  { id: "orb", label: "/orb", desc: "Pop open floating 3D Dots Orb voice companion" },
  { id: "canvas", label: "/canvas", desc: "Open Muse Live Interactive Canvas drawer" },
  { id: "memory", label: "/memory", desc: "Open Personal Memory drawer" },
  { id: "routines", label: "/routines", desc: "Open Schedules, Webhooks & File Watch triggers" },
  { id: "compare", label: "/compare", desc: "Ask bot to benchmark models side-by-side" },
  { id: "clear", label: "/clear", desc: "Start a fresh conversation" },
];

interface ConversationThread {
  rootId: string;
  latestId: string;
  botId: string;
  botName: string;
  botAvatar: string;
  title: string;
  status: string;
  harness: string;
  model: string | null;
  updatedAt: number;
  turnIds: string[];
  totalSteps: number;
}

function groupThreads(sessions: ComputerSessionSummary[]): ConversationThread[] {
  const buckets = new Map<string, ComputerSessionSummary[]>();
  for (const s of sessions) {
    const botId = s.bot_id || "taskmaster-pa";
    const list = buckets.get(botId);
    if (list) list.push(s);
    else buckets.set(botId, [s]);
  }

  const threads: ConversationThread[] = [];
  for (const [botId, items] of buckets) {
    items.sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id));
    const first = items[0];
    const last = items[items.length - 1];
    if (!first || !last) continue;
    threads.push({
      rootId: botId,
      latestId: last.id,
      botId,
      botName: last.bot_name || first.bot_name || "Taskmaster",
      botAvatar: last.bot_avatar || first.bot_avatar || "/icon.png",
      title: last.task || first.task,
      status: last.status,
      harness: last.harness,
      model: last.model,
      updatedAt: last.created_at,
      turnIds: items.map((x) => x.id),
      totalSteps: items.reduce((acc, x) => acc + (x.step_count || 0), 0),
    });
  }
  threads.sort((a, b) => b.updatedAt - a.updatedAt);
  return threads;
}

function formatRelativeTime(unixSec: number): string {
  if (!unixSec) return "";
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - unixSec);
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

function extractFriendlyHost(text: string): string | null {
  const m = text.match(/https?:\/\/([^/\s"']+)/i);
  if (!m?.[1]) return null;
  const host = m[1].replace(/^www\./i, "").toLowerCase();
  if (host.includes("linkedin.com")) return "LinkedIn";
  if (host.includes("mail.google.com")) return "Gmail";
  if (host.includes("github.com")) return "GitHub";
  if (host.includes("youtube.com")) return "YouTube";
  if (host.includes("docs.google.com")) return "Google Docs";
  if (host.includes("spotify.com")) return "Spotify";
  return host;
}

function humanizeActivityHint(toolRaw: string, summaryRaw: string): string {
  const tool = toolRaw.toLowerCase();
  const summary = summaryRaw.trim();
  const host = extractFriendlyHost(summary);

  if (tool.includes("search_web") || tool.includes("web_search")) {
    const q = summary.replace(/^.*?(?:search_web|web_search)[:\s"']*/i, "").replace(/["']+$/g, "").trim();
    if (q && q.toLowerCase() !== "search_web" && q.toLowerCase() !== "web_search" && q.length <= 72) {
      return `Searching for "${q}"`;
    }
    return "Searching the web";
  }
  if (tool.includes("web_fetch")) {
    return host ? `Reading ${host}` : "Reading web page";
  }
  if (tool.includes("browser") || summary.toLowerCase().includes("open_url")) {
    if (host) return `Checking ${host}`;
    return "Browsing the web";
  }
  if (tool.includes("computer_screen")) {
    return "Looking at the screen";
  }
  if (tool.includes("computer_act")) {
    if (host) return `Opening ${host}`;
    const appMatch = summary.match(/(?:switch_app|open_app|focus_window)\s+"?([^"\n[]+)"?/i);
    if (appMatch?.[1]) return `Switching to ${appMatch[1].trim()}`;
    return "Working on screen";
  }
  if (tool.includes("doc_create_pptx") || tool.includes("doc_edit_pptx")) {
    return "Preparing presentation";
  }
  if (tool.includes("doc_create_docx") || tool.includes("doc_edit_docx")) {
    return "Drafting document";
  }
  if (tool.includes("doc_create_xlsx")) {
    return "Building spreadsheet";
  }
  if (tool.includes("doc_build_script") || tool.includes("doc_inspect") || tool.includes("computer_pdf")) {
    return "Preparing document";
  }
  if (tool.includes("handoff_to_bot") || tool.includes("list_bots")) {
    return "Consulting another bot";
  }
  if (tool.includes("user_memory")) {
    return "Checking saved memory";
  }
  if (tool.includes("computer_schedule")) {
    return "Updating schedule";
  }
  if (tool.includes("use_terminal")) {
    return "Running a background check";
  }
  if (tool.includes("computer_files")) {
    return "Checking local files";
  }
  if (tool.includes("request_human_intervention")) {
    return "Waiting for your input";
  }
  if (tool.includes("render_ui_preview")) {
    return "Updating live canvas";
  }
  if (tool.includes("meet_")) {
    return "Checking live meeting";
  }
  if (tool.includes("spawn_agent") || tool.includes("compare_models")) {
    return "Working through options";
  }
  if (host) return `Checking ${host}`;
  return "Working on it";
}

function buildReasoningHints(turn: ComputerSession): string[] {
  const hints: string[] = [];
  for (const st of turn.steps ?? []) {
    const h = humanizeActivityHint(st.tool || "", st.summary || "");
    if (h && hints[hints.length - 1] !== h) {
      hints.push(h);
    }
  }
  return hints;
}

export function AssistantWorkspace({
  initialBotId,
  initialPageId,
  onBackToBots,
}: {
  initialBotId: string;
  initialPageId?: string;
  onBackToBots?: () => void;
}) {
  const settings = useSettings();
  const providers = useProviders();
  const [caps, setCaps] = useState<Awaited<ReturnType<typeof api.computerStatus>> | null>(null);
  const desktopOn = caps?.bot_desktop ?? Boolean(caps && caps.enabled);
  const [toggling, setToggling] = useState(false);
  const [switchingMode, setSwitchingMode] = useState(false);
  const [openingVirtualLogin, setOpeningVirtualLogin] = useState(false);
  const [connectingWayland, setConnectingWayland] = useState(false);
  const [screen, setScreen] = useState<{ mime: string; data: string; info: string } | null>(null);
  const [capturing, setCapturing] = useState(false);
  const [liveFeed, setLiveFeed] = useState(true);
  const [virtualTypeText, setVirtualTypeText] = useState("");
  const [urlInput, setUrlInput] = useState("");
  const [ytQuery, setYtQuery] = useState("");
  const [windows, setWindows] = useState<string[]>([]);
  const [draft, setDraft] = useState("");
  const [launching, setLaunching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selectedProvider, setSelectedProvider] = useState("");
  const [selectedModel, setSelectedModel] = useState("");
  const userPicked = useRef(false);
  const [providerStatuses, setProviderStatuses] = useState<ProviderStatus[]>([]);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [turns, setTurns] = useState<ComputerSession[]>([]);
  const [expandedSteps, setExpandedSteps] = useState<Record<string, boolean>>({});
  const [copiedTurnId, setCopiedTurnId] = useState<string | null>(null);
  const [handoffNote, setHandoffNote] = useState("");
  const [resuming, setResuming] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [drawerTab, setDrawerTab] = useState<
    "screen" | "canvas" | "pages" | "tasks" | "memory" | "routines" | "settings" | "logs"
  >("canvas");
  const [botCards, setBotCards] = useState<BotCard[]>([]);
  const [botPages, setBotPages] = useState<BotPage[]>([]);
  const [botTasks, setBotTasks] = useState<BotTask[]>([]);
  const [watchRuns, setWatchRuns] = useState<WatchRun[]>([]);
  const [openPage, setOpenPage] = useState<BotPage | null>(null);
  const [notedLines, setNotedLines] = useState<string[]>([]);
  const [cardBusy, setCardBusy] = useState(false);
  const lastReadbackAtRef = useRef<number | null>(null);
  const lastDraftEditedRef = useRef(false);
  const [activeRoutineCount, setActiveRoutineCount] = useState(0);
  const [compSettings, setCompSettings] = useState<ComputerSettings | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [attachedDocs, setAttachedDocs] = useState<DocArtifact[]>([]);
  const [uploadingFile, setUploadingFile] = useState(false);
  const [bots, setBots] = useState<Bot[]>([]);
  const [botAvatars, setBotAvatars] = useState<AvatarPreset[]>([]);
  const [botColorPresets, setBotColorPresets] = useState<ColorThemePreset[]>([]);
  const [botCaps, setBotCaps] = useState<BotCapabilityMeta[]>([]);
  const [skillsList, setSkillsList] = useState<Skill[]>([]);
  const [selectedBotId, setSelectedBotId] = useState(initialBotId);
  const [botEditorOpen, setBotEditorOpen] = useState(false);
  const [editingBot, setEditingBot] = useState<Bot | null>(null);
  const [voiceModeOn, setVoiceModeOn] = useState(false);
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [voiceCloudFallback, setVoiceCloudFallback] = useState(false);
  const [audioLevel, setAudioLevel] = useState(0);
  const [interimSpeech, setInterimSpeech] = useState("");
  const [acIdx, setAcIdx] = useState(0);
  const historyCursorRef = useRef<number | null>(null);
  const voiceRef = useRef<VoiceController | null>(null);
  const lastSpokenSessionRef = useRef<string | null>(null);
  const spokenEventsRef = useRef<Set<string>>(new Set());
  const pendingCancelConfirmRef = useRef(false);
  const lastMilestoneSpokenAtRef = useRef(0);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const turnsCacheRef = useRef<Map<string, ComputerSession[]>>(new Map());
  const initialLoaded = useRef(false);
  const linkedTurn = useRef<HTMLDivElement>(null);
  const [sessionId] = useState(() => new URLSearchParams(window.location.search).get("session"));
  const [missingSession, setMissingSession] = useState(false);
  const messagesEndRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (initialBotId !== selectedBotId) {
      setSelectedBotId(initialBotId);
      const nextBot = bots.find((b) => b.id === initialBotId);
      if (nextBot) {
        if (!nextBot.capabilities.includes("computer") && drawerOpen && drawerTab === "screen") {
          setDrawerOpen(false);
        }
        if (nextBot.harness && installedProviders.some((p) => p.id === nextBot.harness)) {
          userPicked.current = true;
          setSelectedProvider(nextBot.harness);
          const p = installedProviders.find((x) => x.id === nextBot.harness);
          setSelectedModel(offeredModel(p, nextBot.model));
        }
      }
      const cached = turnsCacheRef.current.get(initialBotId);
      if (cached) {
        setTurns(cached);
      }
      void openBotChat(initialBotId, sessions);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialBotId]);

  useEffect(() => {
    const onChanged = () => loadBots();
    window.addEventListener("taskmaster-bots-changed", onChanged);
    return () => window.removeEventListener("taskmaster-bots-changed", onChanged);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const installedProviders = useMemo(
    () => (providers.data ?? []).filter((p) => p.installed),
    [providers.data],
  );

  const statusById = useMemo(() => {
    const map = new Map<string, ProviderStatus>();
    for (const s of providerStatuses) map.set(s.id, s);
    return map;
  }, [providerStatuses]);

  const threads = useMemo(() => groupThreads(sessions), [sessions]);
  const currentBotId = selectedBotId || "taskmaster-pa";
  const currentBotIdRef = useRef(currentBotId);
  currentBotIdRef.current = currentBotId;
  const botWorkSeqRef = useRef(0);
  const activeOpenDraft = useMemo(
    () => botCards.find((c) => c.kind === "draft" && c.status === "open") ?? null,
    [botCards],
  );

  const loadBotWork = (targetBotId = currentBotId) => {
    const seq = ++botWorkSeqRef.current;
    void api.botCards(targetBotId).then(
      (r) => {
        if (botWorkSeqRef.current !== seq || currentBotIdRef.current !== targetBotId) return;
        setBotCards(
          r.cards.filter(
            (c) =>
              c.status === "open" ||
              c.kind === "result" ||
              c.kind === "team",
          ),
        );
      },
      () => {},
    );
    void api.botPages(targetBotId).then(
      (r) => {
        if (botWorkSeqRef.current === seq && currentBotIdRef.current === targetBotId) {
          setBotPages(r.pages);
        }
      },
      () => {},
    );
    void api.botTasks(targetBotId).then(
      (r) => {
        if (botWorkSeqRef.current === seq && currentBotIdRef.current === targetBotId) {
          setBotTasks(r.tasks);
        }
      },
      () => {},
    );
    void api.botWatchRuns(targetBotId).then(
      (r) => {
        if (botWorkSeqRef.current === seq && currentBotIdRef.current === targetBotId) {
          setWatchRuns(r.runs);
        }
      },
      () => {},
    );
  };

  useEffect(() => {
    setOpenPage(null);
    setNotedLines([]);
    loadBotWork(currentBotId);
    if (initialPageId) {
      void api.botPage(currentBotId, initialPageId).then(
        (res) => {
          if (currentBotIdRef.current === currentBotId) setOpenPage(res.page);
        },
        () => {},
      );
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentBotId, initialPageId]);
  const visibleTurns = useMemo(
    () => turns.filter((t) => (t.bot_id || "taskmaster-pa") === currentBotId),
    [turns, currentBotId],
  );
  const activeSession = visibleTurns.length > 0 ? visibleTurns[visibleTurns.length - 1] : null;
  const inSandbox =
    activeSession?.status === "running" ||
    activeSession?.status === "needs_human" ||
    activeSession?.status === "paused";
  const isVirtual = caps?.mode === "virtual" && Boolean(caps.virtual_desktop?.running);

  useEffect(() => {
    if (userPicked.current || installedProviders.length === 0) return;
    if (compSettings?.default_harness) {
      const dedicated = installedProviders.find((p) => p.id === compSettings.default_harness);
      if (dedicated) {
        setSelectedProvider(dedicated.id);
        setSelectedModel(offeredModel(dedicated, compSettings.default_model));
        return;
      }
    }
    const currentStatus = selectedProvider ? statusById.get(selectedProvider) : undefined;
    if (selectedProvider && currentStatus?.signed_in !== false) return;
    const signedIn = installedProviders.find((p) => statusById.get(p.id)?.signed_in === true);
    if (selectedProvider && !signedIn) return;
    const saved = startingChoice(settings.data);
    const suggested = suggestLineup(installedProviders);
    const initial =
      saved.worker ?? saved.master ?? suggested?.worker.pick ?? suggested?.master.pick ?? null;
    const picked =
      signedIn ||
      (initial?.harness && installedProviders.find((p) => p.id === initial.harness)) ||
      installedProviders[0];
    if (picked) {
      setSelectedProvider(picked.id);
      const savedModel = initial?.harness === picked.id ? initial.model : "";
      setSelectedModel(offeredModel(picked, savedModel));
    }
  }, [installedProviders, settings.data, selectedProvider, statusById, compSettings]);

  const activeProvider = useMemo(
    () => installedProviders.find((p) => p.id === selectedProvider) ?? null,
    [installedProviders, selectedProvider],
  );

  useEffect(() => {
    if (!activeProvider || activeProvider.models.length === 0 || !selectedModel) return;
    if (activeProvider.models.some((model) => model.id === selectedModel)) return;
    setSelectedModel(offeredModel(activeProvider, ""));
  }, [activeProvider, selectedModel]);

  const botById = useMemo(() => {
    const map = new Map<string, Bot>();
    for (const b of bots) map.set(b.id, b);
    return map;
  }, [bots]);

  const activeBot = useMemo(
    () => bots.find((b) => b.id === selectedBotId) ?? bots.find((b) => b.id === "taskmaster-pa") ?? null,
    [bots, selectedBotId],
  );
  const refreshedModels = useRef(new Set<string>());
  useEffect(() => {
    const pairs: [string, string][] = [];
    if (compSettings?.default_harness && compSettings.default_model) {
      pairs.push([compSettings.default_harness, compSettings.default_model]);
    }
    if (compSettings?.specialist_harness && compSettings.specialist_model) {
      pairs.push([compSettings.specialist_harness, compSettings.specialist_model]);
    }
    if (activeBot?.harness && activeBot.model) pairs.push([activeBot.harness, activeBot.model]);
    for (const [harness, model] of pairs) {
      const key = `${harness}:${model}`;
      if (refreshedModels.current.has(key)) continue;
      refreshedModels.current.add(key);
      void refreshProvider(harness).catch(() => undefined);
    }
  }, [
    compSettings?.default_harness,
    compSettings?.default_model,
    compSettings?.specialist_harness,
    compSettings?.specialist_model,
    activeBot?.harness,
    activeBot?.model,
  ]);

  // Respect each bot's actual capabilities; never force Computer Access on non-computer bots.
  const activeBotHasComputer =
    !activeBot || activeBot.capabilities.includes("computer");
  const activeBotHasBrowserOrMeet =
    !activeBot ||
    activeBot.capabilities.includes("browser") ||
    activeBot.capabilities.includes("meet");
  const showDesktopChrome = (desktopOn && activeBotHasComputer);

  const loadBots = () => {
    void api.bots().then((res) => {
      setBots(res.bots);
      setBotAvatars(res.avatars);
      setBotColorPresets(res.color_presets ?? []);
      setBotCaps(res.capabilities);
    }, () => {});
  };

  const openBotChat = async (botId: string, list: ComputerSessionSummary[]) => {
    const t = groupThreads(list).find((x) => x.botId === botId);
    if (t) {
      await openThread(t);
    } else {
      setTurns([]);
      setScreen(null);
      setError(null);
    }
  };

  const onProviderChange = (nextId: string) => {
    userPicked.current = true;
    setSelectedProvider(nextId);
    const p = installedProviders.find((item) => item.id === nextId);
    const defModel = p?.models.find((m) => m.default)?.id || p?.models[0]?.id || "";
    setSelectedModel(defModel);
  };

  const loadStatus = () => {
    void api.computerStatus().then(setCaps, (err) =>
      setError(err instanceof Error ? err.message : String(err)),
    );
  };

  const openThread = async (thread: ConversationThread, target?: string) => {
    if (thread.botId && thread.botId !== selectedBotId) {
      setSelectedBotId(thread.botId);
    }
    setError(null);
    // One open × at most 20 detail reads, including a linked older turn.
    const ids = thread.turnIds.slice(-20);
    if (target && !ids.includes(target)) ids[0] = target;
    const loaded = await Promise.all(
      ids.map((id) => api.getComputerSession(id).catch(() => null)),
    );
    const valid = loaded.filter((x): x is ComputerSession => x !== null);
    if (target) setMissingSession(!valid.some(turn => turn.id === target));
    setTurns(valid);
    const lastScreen = [...valid].reverse().find((t) => t.latest_screen)?.latest_screen ?? null;
    setScreen(lastScreen);
  };

  const loadSessions = () => {
    void api.computerSessions().then(
      (res) => {
        setSessions(res.sessions);
        if (!initialLoaded.current) {
          initialLoaded.current = true;
          const sp = new URLSearchParams(window.location.search);
          if (!sp.get("session")) {
            void openBotChat(selectedBotId || "taskmaster-pa", res.sessions);
          }
        }
      },
      () => {},
    );
  };

  const openSessionById = async (sessionId: string) => {
    const res = await api.computerSessions().catch(() => null);
    const list = res?.sessions ?? sessions;
    if (res) setSessions(list);
    const found = groupThreads(list).find(t => t.turnIds.includes(sessionId));
    const single = found ? null : await api.getComputerSession(sessionId).catch(() => null);
    const params = new URLSearchParams(window.location.search);
    if (params.get("session") !== sessionId) return;
    if (!found && !single) {
      setMissingSession(true);
      return;
    }
    const botId = found?.botId || single?.bot_id || "taskmaster-pa";
    if (params.get("bot") !== botId) {
      setSelectedBotId(botId);
      params.set("bot", botId);
      navigate(`/bots?${params}${window.location.hash}`, true);
    }
    if (found) await openThread(found, sessionId);
    if (single) {
      setMissingSession(false);
      setTurns([single]);
    }
  };

  useEffect(() => {
    loadStatus();
    if (!sessionId) loadSessions();
    loadBots();
    void api.setup().then((res) => setProviderStatuses(res.providers), () => {});
    void api.computerSettings().then(setCompSettings, () => {});
    void api.skills().then(setSkillsList, () => {});
    void api.computerRoutines().then(
      (res) => setActiveRoutineCount(res.routines.filter((r) => r.enabled).length),
      () => {},
    );
    const sp = new URLSearchParams(window.location.search);
    const targetSid = sp.get("session");
    if (targetSid) {
      void openSessionById(targetSid);
    }
    const initPrompt = sp.get("prompt");
    if (initPrompt) {
      setDraft(initPrompt);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const sessionCanvasPreviews = useMemo<UiPreviewCard[]>(() => {
    const out: UiPreviewCard[] = [];
    for (const t of visibleTurns) {
      for (const p of t.ui_previews ?? []) {
        out.push(p);
      }
    }
    return out;
  }, [visibleTurns]);

  const botHeroMood: BotMood = useMemo(() => {
    if (voicePhase === "speaking") return "speaking";
    if (voicePhase === "listening") return "listening";
    if (activeSession?.status === "needs_human") return "listening";
    if (voicePhase === "processing" || inSandbox) return "thinking";
    if (activeSession?.status === "failed") return "error";
    if (activeSession?.status === "done") return "done";
    return "idle";
  }, [voicePhase, inSandbox, activeSession?.status]);

  const speakShort = (text: string) => {
    void voiceRef.current?.speak(text, {
      voice: activeBot?.voice,
      botId: activeBot?.id,
    });
  };

  const handleVoiceTranscript = async (
    text: string,
    meta?: { viaPushToTalk: boolean; cloudFallback: boolean },
  ) => {
    const clean = text.trim();
    if (!clean) return;
    if (meta?.cloudFallback) setVoiceCloudFallback(true);

    if (!voiceModeOn && activeSession?.status !== "running" && activeSession?.status !== "needs_human") {
      setDraft((prev) => (prev.trim() ? `${prev.trim()} ${clean}` : clean));
      textareaRef.current?.focus();
      return;
    }

    const route = classifySpokenTurn({
      text: clean,
      is_speaking: voicePhase === "speaking",
      job_status: activeSession?.status ?? "",
      secret_handoff: activeSession?.status === "needs_human" && activeSession?.handoff?.category === "secret",
      pending_cancel_confirm: pendingCancelConfirmRef.current,
      voice_send_enabled: Boolean(compSettings?.voice_send_enabled),
      has_open_draft: Boolean(activeOpenDraft),
      multi_recipient_or_money: Boolean(activeOpenDraft?.payload?.multi_recipient_or_money),
      draft_changed_since_readback: lastDraftEditedRef.current,
      ms_since_readback:
        lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : null,
      via_push_to_talk: meta?.viaPushToTalk ?? true,
      wake_word: compSettings?.voice_wake_word,
    });

    pendingCancelConfirmRef.current = route.action === "confirm_cancel";

    if (route.action === "wake_ignored") {
      return;
    }
    if (route.action === "wake_ack") {
      if (voiceModeOn) speakShort(route.spoken_prompt || "Yes?");
      return;
    }
    if (route.action === "barge_in_only") {
      voiceRef.current?.stopSpeaking();
      return;
    }
    if (route.action === "block_secret") {
      const msg = route.spoken_prompt || "I've put it on your screen.";
      toast("Secret stays on screen", msg);
      speakShort(msg);
      return;
    }
    if (route.action === "send_draft_now" && activeOpenDraft) {
      try {
        await api.sendBotDraftCard(currentBotId, activeOpenDraft.id, {
          via: "voice",
          transcript: text,
          via_push_to_talk: meta?.viaPushToTalk ?? true,
          ms_since_readback:
            lastReadbackAtRef.current != null ? Date.now() - lastReadbackAtRef.current : undefined,
          draft_changed_since_readback: lastDraftEditedRef.current,
        });
        toast("Sent", "Draft dispatched");
        speakShort(route.spoken_prompt || "Sent.");
        loadBotWork(currentBotId);
      } catch (err) {
        const m = err instanceof Error ? err.message : String(err);
        toast("Not sent", m);
        speakShort(m);
      }
      return;
    }
    if (route.action === "draft_action" && activeOpenDraft) {
      const low = text.toLowerCase();
      if (low.includes("read")) {
        const preview = String(activeOpenDraft.payload?.preview ?? activeOpenDraft.prompt);
        lastReadbackAtRef.current = Date.now();
        lastDraftEditedRef.current = false;
        speakShort(preview);
      } else if (low.includes("discard")) {
        await api.answerBotCard(currentBotId, activeOpenDraft.id, {
          action: "discard",
          via: "voice",
        });
        speakShort("Draft discarded.");
        loadBotWork(currentBotId);
      } else {
        await api.answerBotCard(currentBotId, activeOpenDraft.id, {
          action: "edit",
          text: route.payload,
          via: "voice",
        });
        lastDraftEditedRef.current = true;
        speakShort("Updated the draft.");
        loadBotWork(currentBotId);
      }
      return;
    }
    if (route.action === "tap_required_to_send") {
      const msg = route.spoken_prompt || "Sending needs a tap on the card.";
      toast("Tap to send", msg);
      speakShort(msg);
      return;
    }
    if (route.action === "confirm_cancel") {
      speakShort(route.spoken_prompt || "Stop the job, yes?");
      return;
    }
    if (route.action === "cancel_confirmed") {
      await stopSession();
      speakShort(route.spoken_prompt || "Stopped the job.");
      return;
    }
    if (route.action === "steer") {
      await steerJob(route.payload);
      if (voiceModeOn) speakShort("Steer sent.");
      return;
    }
    if (route.action === "ask") {
      const answer = await askJob(route.payload);
      if (answer && (voiceModeOn || meta?.viaPushToTalk)) {
        speakShort(answer);
      } else if (route.spoken_prompt) {
        speakShort(route.spoken_prompt);
      }
      return;
    }
    if (voiceModeOn) {
      speakShort("On it.");
    }
    void sendPrompt(route.payload);
  };

  const handleVoiceTranscriptRef = useRef(handleVoiceTranscript);
  handleVoiceTranscriptRef.current = handleVoiceTranscript;

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: setVoicePhase,
      onLevel: setAudioLevel,
      onInterim: setInterimSpeech,
      onFallbackChange: setVoiceCloudFallback,
      onTranscript: (text, meta) => {
        setInterimSpeech("");
        void handleVoiceTranscriptRef.current(text, meta);
      },
      onError: (msg) => toast("Voice input", msg),
    });
    vc.setVadEndpointMs(compSettings?.voice_endpoint_ms ?? 320);
    voiceRef.current = vc;
    return () => vc.dispose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [compSettings?.voice_endpoint_ms]);

  useEffect(() => {
    if (!activeSession || !isLiveJob(activeSession)) {
      return;
    }
    const id = activeSession.id;
    const speakOnceForEvent = (key: string, message: string) => {
      if (!(voiceModeOn || activeBot?.auto_speak)) return;
      if (spokenEventsRef.current.has(key)) return;
      spokenEventsRef.current.add(key);
      void voiceRef.current?.speak(message, {
        voice: activeBot?.voice,
        botId: activeBot?.id,
      });
    };
    const handleTerminal = (full: ComputerSession) => {
      if (
        full.final_reply &&
        (voiceModeOn || activeBot?.auto_speak) &&
        lastSpokenSessionRef.current !== full.id
      ) {
        lastSpokenSessionRef.current = full.id;
        spokenEventsRef.current.add(`${full.id}:${full.status}`);
        void voiceRef.current?.speak(full.final_reply, {
          voice: activeBot?.voice,
          botId: activeBot?.id,
        });
      } else if (full.status === "failed") {
        speakOnceForEvent(`${full.id}:failed`, full.error ? `The job failed: ${full.error}` : "The job failed.");
      }
    };

    let closeStream: (() => void) | null = null;
    if (activeSession.status === "running") {
      closeStream = subscribeComputerStream(id, {
        onSnapshot: (snap) => {
          setTurns((prev) => prev.map((t) => (t.id === snap.id ? snap : t)));
          if (snap.status === "needs_human") {
            const msg =
              snap.handoff?.category === "secret"
                ? "I've put it on your screen."
                : `Waiting on you: ${snap.handoff?.reason || "needs your input"}`;
            speakOnceForEvent(`${snap.id}:needs_human:${snap.handoff?.id ?? ""}`, msg);
          }
          if (!isLiveJob(snap)) {
            loadSessions();
            handleTerminal(snap);
            closeStream?.();
          }
        },
        onEvent: (eventName, data) => {
          const evKind = String(data.kind ?? data.type ?? eventName);
          const hasPreview = evKind === "ui_preview" && Boolean(data.preview ?? data.ui_preview);
          const needsRefresh =
            evKind === "handoff" || evKind === "needs_human" || evKind === "done";
          const terminal = evKind === "done";
          const effCard = evKind === "card" ? (data.card as BotCard | undefined) : undefined;
          const effPage = evKind === "page" ? (data.page as BotPage | undefined) : undefined;
          const effNoted =
            evKind === "noted"
              ? (
                  typeof data.text === "string" && data.text.trim()
                    ? data.text.trim()
                    : typeof (data.noted as { content?: unknown } | undefined)?.content === "string"
                      ? String((data.noted as { content?: string }).content).trim()
                      : ""
                ).replace(/^Noted:\s*/i, "")
              : "";
          setTurns((prev) =>
            prev.map((t) =>
              t.id === id ? applyComputerStreamEvent(t, eventName, data).next : t,
            ),
          );
          if (effCard) {
            setBotCards((prev) => [...prev.filter((x) => x.id !== effCard.id), effCard]);
            if (effCard.kind === "draft" && (voiceModeOn || activeBot?.auto_speak)) {
              lastReadbackAtRef.current = Date.now();
              lastDraftEditedRef.current = false;
              speakOnceForEvent(`card:${effCard.id}`, `Draft ready: ${effCard.prompt}`);
            }
          }
          if (effPage) {
            setBotPages((prev) => [effPage, ...prev.filter((x) => x.id !== effPage.id)]);
          }
          if (effNoted) {
            setNotedLines((prev) => (prev.includes(effNoted) ? prev : [...prev, effNoted]));
          }
          if (terminal || evKind === "card" || evKind === "page") {
            loadBotWork(currentBotId);
          }
          if (
            evKind === "milestone" &&
            voiceModeOn &&
            compSettings?.voice_milestone_narration &&
            typeof data.summary === "string" &&
            data.summary.trim()
          ) {
            const now = Date.now();
            if (now - lastMilestoneSpokenAtRef.current >= 8000 && voicePhase === "idle") {
              lastMilestoneSpokenAtRef.current = now;
              void voiceRef.current?.speak(data.summary.trim(), {
                voice: activeBot?.voice,
                botId: activeBot?.id,
              });
            }
          }
          if (hasPreview) {
            setDrawerOpen(true);
            setDrawerTab("canvas");
          }
          if (needsRefresh) {
            void api.getComputerSession(id).then((full) => {
              setTurns((prev) => prev.map((t) => (t.id === full.id ? full : t)));
              loadSessions();
              if (full.status === "needs_human") {
                const msg =
                  full.handoff?.category === "secret"
                    ? "I've put it on your screen."
                    : `Waiting on you: ${full.handoff?.reason || "needs your input"}`;
                speakOnceForEvent(`${full.id}:needs_human:${full.handoff?.id ?? ""}`, msg);
              } else if (full.status !== "running" && full.status !== "needs_human") {
                handleTerminal(full);
              }
            });
            if (terminal) closeStream?.();
          }
        },
      });
    }

    const timer = window.setInterval(() => {
      void api.getComputerSession(id).then((next) => {
        setTurns((prev) => prev.map((t) => (t.id === next.id ? next : t)));
        if (next.latest_screen && !(isVirtual && liveFeed)) {
          setScreen(next.latest_screen);
        }
        if (next.status !== "running" && next.status !== "needs_human") {
          loadSessions();
        }
      }, () => {});
    }, 3000);
    return () => {
      closeStream?.();
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSession?.id, activeSession?.status, isVirtual, liveFeed, voiceModeOn, activeBot?.auto_speak, activeBot?.voice, activeBot?.id]);

  const lastMonitorHash = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen]);

  useEffect(() => {
    const viewingScreen = fullscreen || (drawerOpen && drawerTab === "screen");
    if (!isVirtual || !viewingScreen || !liveFeed || !desktopOn) return;
    let busy = false;
    const intervalMs = inSandbox ? 900 : 2000;
    const tick = () => {
      if (busy || document.hidden) return;
      busy = true;
      void api
        .computerScreen({ compact: true, since_hash: lastMonitorHash.current })
        .then((res) => {
          if (res.hash) lastMonitorHash.current = res.hash;
          if (!res.unchanged && res.data) {
            setScreen({ mime: res.mime, data: res.data, info: res.info });
          } else if (res.info) {
            setScreen((prev) => (prev ? { ...prev, info: res.info } : prev));
          }
        }, () => {})
        .finally(() => {
          busy = false;
        });
    };
    tick();
    const timer = window.setInterval(tick, intervalMs);
    return () => window.clearInterval(timer);
  }, [isVirtual, drawerOpen, drawerTab, fullscreen, liveFeed, desktopOn, inSandbox]);

  useEffect(() => {
    if (visibleTurns.length > 0) {
      turnsCacheRef.current.set(currentBotId, visibleTurns);
    }
  }, [currentBotId, visibleTurns]);

  const latestStepCount = activeSession?.steps?.length ?? 0;
  const latestActivityCount = activeSession?.agents?.[0]?.activity?.length ?? 0;
  useEffect(() => {
    if (linkedTurn.current && sessionId !== activeSession?.id) {
      linkedTurn.current.scrollIntoView({ block: "start" });
      return;
    }
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [visibleTurns.length, latestStepCount, latestActivityCount, activeSession?.status, activeSession?.id, sessionId]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 160)}px`;
  }, [draft]);

  const clearActiveBotChat = async () => {
    await api.clearComputerSessions(currentBotId);
    setTurns((prev) => prev.filter((t) => (t.bot_id || "taskmaster-pa") !== currentBotId));
    setScreen(null);
    setError(null);
    loadSessions();
    toast(`Cleared ${activeBot?.name || "bot"} chat`);
  };

  const toggle = async (next: boolean) => {
    setToggling(true);
    setError(null);
    try {
      const updated = await api.setComputerUse(next);
      setCaps(updated);
      toast(updated.enabled ? "Computer access enabled" : "Computer access paused");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setToggling(false);
    }
  };

  const switchMode = async (next: "host" | "virtual") => {
    setSwitchingMode(true);
    setError(null);
    try {
      if (next === "virtual" && !desktopOn) {
        await api.setComputerUse(true);
      }
      const updated = await api.setComputerMode(next);
      setCaps(updated);
      if (next === "virtual") {
        toggleDrawer(true, "screen");
        toast(
          "Virtual Computer booted",
          `${updated.virtual_desktop.display ?? "Xvfb"} · separate from your laptop screen`,
        );
        void api
          .computerScreen({ compact: true })
          .then((res) => {
            if (res.hash) lastMonitorHash.current = res.hash;
            if (res.data) setScreen({ mime: res.mime, data: res.data, info: res.info });
          }, () => {});
      } else {
        toast("Switched to My Screen", "Controlling your host desktop");
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSwitchingMode(false);
    }
  };

  const stopVirtual = async () => {
    setSwitchingMode(true);
    setError(null);
    try {
      const updated = await api.stopVirtualDesktop();
      setCaps(updated);
      setScreen(null);
      toast("Virtual Computer powered off");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSwitchingMode(false);
    }
  };

  const openVirtualChromeLogin = async () => {
    setOpeningVirtualLogin(true);
    setError(null);
    try {
      const res = await api.loginVirtualChrome("https://accounts.google.com");
      toast("Virtual Chrome opened on your screen", res.message);
      loadStatus();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setOpeningVirtualLogin(false);
    }
  };

  const sendVirtualText = async (e: FormEvent) => {
    e.preventDefault();
    const txt = virtualTypeText;
    if (!txt) return;
    await act({ action: "type", text: txt, wait_after: 0.25, capture_after: true });
    setVirtualTypeText("");
  };

  const copyInstallCmd = (cmd: string) => {
    void navigator.clipboard?.writeText(cmd);
    toast("Copied install command", cmd);
  };

  const connectWayland = async () => {
    setConnectingWayland(true);
    setError(null);
    try {
      const res = await api.computerWaylandConnect();
      if (res.connected) {
        toast("Wayland cursor access granted", `${res.width}×${res.height}`);
        loadStatus();
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setConnectingWayland(false);
    }
  };

  const toggleDrawer = (
    force?: boolean,
    tab?: "screen" | "canvas" | "memory" | "routines" | "settings" | "logs",
  ) => {
    if (tab && drawerOpen && drawerTab !== tab && force === undefined) {
      setDrawerTab(tab);
      return;
    }
    if (tab) setDrawerTab(tab);
    setDrawerOpen((prev) => (force !== undefined ? force : !prev));
  };

  const capture = async (openDrawer = true) => {
    setCapturing(true);
    setError(null);
    try {
      const shot = await api.computerScreen({ compact: true });
      if (shot.hash) lastMonitorHash.current = shot.hash;
      if (shot.data) setScreen({ mime: shot.mime, data: shot.data, info: shot.info });
      if (openDrawer) toggleDrawer(true, "screen");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setCapturing(false);
    }
  };

  const act = async (body: Record<string, unknown>, doneToast?: string) => {
    setError(null);
    try {
      const res = await api.computerAct(body);
      if (res.screen?.hash) lastMonitorHash.current = res.screen.hash;
      if (res.screen?.data) {
        setScreen({ mime: res.screen.mime, data: res.screen.data, info: res.screen.info });
      }
      if (doneToast) toast(doneToast, res.result);
      return res.result;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    }
  };

  const openUrl = async (e: FormEvent) => {
    e.preventDefault();
    const raw = urlInput.trim();
    if (!raw) return;
    const url = /^https?:\/\//i.test(raw) ? raw : `https://${raw}`;
    await act({ action: "open_url", url, wait_after: 1.5, capture_after: true }, "Opened in browser");
    setUrlInput("");
  };

  const searchYouTube = async (e: FormEvent) => {
    e.preventDefault();
    const q = ytQuery.trim();
    if (!q) return;
    const url = `https://www.youtube.com/results?search_query=${encodeURIComponent(q)}`;
    await act(
      { action: "open_url", url, wait_after: 1.8, capture_after: true },
      `YouTube search: ${q}`,
    );
    setYtQuery("");
  };

  const refreshWindows = async () => {
    const out = await act({ action: "windows" });
    if (out !== null) {
      setWindows(out.split("\n").map((l) => l.trim()).filter(Boolean));
    }
  };

  const onScreenClick = async (e: MouseEvent<HTMLImageElement>) => {
    const img = e.currentTarget;
    const rect = img.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const nx = Math.max(0, Math.min(999, Math.round(((e.clientX - rect.left) / rect.width) * 1000)));
    const ny = Math.max(0, Math.min(999, Math.round(((e.clientY - rect.top) / rect.height) * 1000)));
    await act(
      { action: "click", coord_space: "normalized", x: nx, y: ny, wait_after: 0.35, capture_after: !(isVirtual && liveFeed) },
      `Clicked (${nx}, ${ny})`,
    );
  };

  const uploadFiles = async (fileList: FileList | File[]) => {
    const files = Array.from(fileList);
    if (files.length === 0) return;
    setUploadingFile(true);
    setError(null);
    try {
      for (const file of files) {
        if (file.size > 25 * 1024 * 1024) {
          toast("File too large", `${file.name} exceeds 25 MB limit`);
          continue;
        }
        const b64 = await new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => {
            const raw = String(reader.result ?? "");
            const comma = raw.indexOf(",");
            resolve(comma >= 0 ? raw.slice(comma + 1) : raw);
          };
          reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
          reader.readAsDataURL(file);
        });
        const uploaded = await api.uploadComputerFile({ name: file.name, data_base64: b64 });
        setAttachedDocs((prev) => [...prev.filter((d) => d.id !== uploaded.id), uploaded]);
        toast(
          `Attached ${uploaded.filename}`,
          uploaded.page_count > 0
            ? `${uploaded.page_count} ${uploaded.kind === "pptx" ? "slides" : "pages"} indexed`
            : "Ready to inspect & edit",
        );
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setUploadingFile(false);
      if (fileInputRef.current) fileInputRef.current.value = "";
    }
  };

  const sendPrompt = async (promptText: string, parentOverride?: string | null) => {
    const prompt = promptText.trim();
    const isRunning = activeSession?.status === "running";
    if (!prompt || launching || isRunning) return;
    setLaunching(true);
    setError(null);
    try {
      if (activeSession?.status === "needs_human" && parentOverride === undefined) {
        const updated = await api.resumeComputerSession(activeSession.id, prompt);
        setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
        setDraft("");
        loadSessions();
        return;
      }
      const harness = selectedProvider || activeProvider?.id || undefined;
      const model = selectedModel || undefined;
      const existingThread = threads.find((t) => t.botId === currentBotId);
      const parentId =
        parentOverride !== undefined
          ? (parentOverride ?? undefined)
          : (activeSession?.id ?? existingThread?.latestId);
      const attachmentIds = attachedDocs.map((d) => d.id);
      if (
        !parentId &&
        desktopOn &&
        activeBotHasComputer &&
        activeBot?.desktop_mode &&
        (activeBot.desktop_mode === "virtual" || activeBot.desktop_mode === "host") &&
        caps?.mode !== activeBot.desktop_mode
      ) {
        const updated = await api.setComputerMode(activeBot.desktop_mode);
        setCaps(updated);
      }
      const started = await api.startComputerSession({
        task: prompt,
        bot_id: currentBotId,
        harness,
        model,
        parent_session_id: parentId,
        attachments: attachmentIds.length > 0 ? attachmentIds : undefined,
      });
      setTurns((prev) => [...prev.filter((t) => (t.bot_id || "taskmaster-pa") === currentBotId), started]);
      if (started.is_inline === false && started.ack_line && voiceModeOn) {
        void voiceRef.current?.speak(started.ack_line, {
          voice: activeBot?.voice,
          botId: activeBot?.id,
        });
      }
      setDraft("");
      setAttachedDocs([]);
      loadSessions();
      loadBotWork(currentBotId);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  const onComposerSubmit = (e: FormEvent) => {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!trimmed) return;
    if (executeSlashIfExact(trimmed)) return;
    if (activeSession?.status === "running") {
      const steer = parseSteerCommand(trimmed);
      if (steer) {
        setDraft("");
        void steerJob(steer);
      } else {
        void askJob(trimmed);
      }
      return;
    }
    historyCursorRef.current = null;
    void sendPrompt(draft);
  };

  const executeSlashIfExact = (text: string): boolean => {
    const cmd = text.trim().toLowerCase();
    if (cmd === "/voice") {
      setDraft("");
      toggleVoiceMode();
      return true;
    }
    if (cmd === "/orb") {
      setDraft("");
      if (isDesktop()) void toggleOrbWindow();
      else navigate(`/orb?bot=${encodeURIComponent(currentBotId)}`);
      return true;
    }
    if (cmd === "/canvas") {
      setDraft("");
      toggleDrawer(true, "canvas");
      return true;
    }
    if (cmd === "/memory") {
      setDraft("");
      toggleDrawer(true, "memory");
      return true;
    }
    if (cmd === "/routines") {
      setDraft("");
      toggleDrawer(true, "routines");
      return true;
    }
    if (cmd === "/clear") {
      setDraft("");
      if (activeBot) {
        const thread = threads.find((t) => t.botId === activeBot.id);
        if (thread) void deleteThread(thread);
        else setTurns([]);
      }
      return true;
    }
    if (cmd === "/compare") {
      setDraft("Compare two approaches using compare_models and summarize the differences: ");
      return true;
    }
    return false;
  };

  const toggleVoiceMic = () => {
    const vc = voiceRef.current;
    if (!vc) return;
    if (voicePhase === "speaking") {
      vc.stopSpeaking();
      void vc.startListening({ autoVad: voiceModeOn });
    } else if (voicePhase === "listening") {
      void vc.stopListening();
    } else {
      void vc.startListening({ autoVad: voiceModeOn });
    }
  };

  const toggleVoiceMode = () => {
    setVoiceModeOn((prev) => {
      const next = !prev;
      toast(
        next ? "Voice mode active" : "Voice mode muted",
        next ? "Bot replies will speak aloud & mic hands-free enabled" : "Auto-speak paused",
      );
      if (!next) {
        voiceRef.current?.stopSpeaking();
        void voiceRef.current?.abortListening();
      }
      return next;
    });
  };

  type AutocompleteItem = { id: string; label: string; desc: string; insert: string; kind: "slash" | "mention" | "skill" };

  const autocompleteItems = useMemo<AutocompleteItem[]>(() => {
    const raw = draft;
    if (raw.startsWith("/") && !raw.includes("\n") && !raw.slice(1).includes(" ")) {
      const q = raw.slice(1).toLowerCase();
      return SLASH_COMMANDS.filter((c) => c.id.includes(q) || c.desc.toLowerCase().includes(q)).map(
        (c) => ({ id: c.id, label: c.label, desc: c.desc, insert: c.label, kind: "slash" }),
      );
    }
    const atMatch = raw.match(/(?:^|\s)@([^\s@]*)$/);
    if (atMatch) {
      const q = (atMatch[1] ?? "").toLowerCase();
      const botItems: AutocompleteItem[] = bots
        .filter((b) => b.name.toLowerCase().includes(q) || b.id.toLowerCase().includes(q))
        .slice(0, 6)
        .map((b) => ({
          id: `bot-${b.id}`,
          label: `@${b.name}`,
          desc: b.tagline || b.id,
          insert: `@${b.id}`,
          kind: "mention",
        }));
      const docItems: AutocompleteItem[] = attachedDocs
        .filter((d) => d.filename.toLowerCase().includes(q))
        .slice(0, 4)
        .map((d) => ({
          id: `doc-${d.id}`,
          label: `@${d.filename}`,
          desc: "Attached document",
          insert: `@${d.filename}`,
          kind: "mention",
        }));
      return [...botItems, ...docItems];
    }
    const skillMatch = raw.match(/(?:^|\s)\$([^\s$]*)$/);
    if (skillMatch) {
      const q = (skillMatch[1] ?? "").toLowerCase();
      return skillsList
        .filter((s) => s.enabled !== false && s.name.toLowerCase().includes(q))
        .slice(0, 8)
        .map((s) => ({
          id: `skill-${s.name}`,
          label: `$${s.name}`,
          desc: s.description || "Installed skill",
          insert: `$${s.name}`,
          kind: "skill",
        }));
    }
    return [];
  }, [draft, bots, attachedDocs, skillsList]);

  useEffect(() => {
    setAcIdx(0);
  }, [autocompleteItems.length]);

  const applyAutocomplete = (item: AutocompleteItem) => {
    if (item.kind === "slash") {
      if (!executeSlashIfExact(item.insert)) {
        setDraft(item.insert);
      }
      return;
    }
    if (item.kind === "mention") {
      setDraft((prev) => prev.replace(/(^|\s)@([^\s@]*)$/, `$1${item.insert} `));
    } else {
      setDraft((prev) => prev.replace(/(^|\s)\$([^\s$]*)$/, `$1${item.insert} `));
    }
    textareaRef.current?.focus();
  };

  const sentHistory = useMemo(
    () => visibleTurns.map((t) => t.task).filter(Boolean),
    [visibleTurns],
  );

  const onComposerKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (autocompleteItems.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setAcIdx((i) => (i + 1) % autocompleteItems.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setAcIdx((i) => (i - 1 + autocompleteItems.length) % autocompleteItems.length);
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        const picked = autocompleteItems[acIdx] ?? autocompleteItems[0];
        if (picked) applyAutocomplete(picked);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setDraft((prev) => prev.trimEnd());
        return;
      }
    }

    if (e.key === "ArrowUp" && !draft.includes("\n") && sentHistory.length > 0) {
      const el = textareaRef.current;
      if (!el || el.selectionStart === 0) {
        e.preventDefault();
        const nextIdx =
          historyCursorRef.current === null
            ? sentHistory.length - 1
            : Math.max(0, historyCursorRef.current - 1);
        historyCursorRef.current = nextIdx;
        setDraft(sentHistory[nextIdx] ?? "");
        return;
      }
    }
    if (e.key === "ArrowDown" && historyCursorRef.current !== null && !draft.includes("\n")) {
      e.preventDefault();
      if (historyCursorRef.current + 1 >= sentHistory.length) {
        historyCursorRef.current = null;
        setDraft("");
      } else {
        historyCursorRef.current += 1;
        setDraft(sentHistory[historyCursorRef.current] ?? "");
      }
      return;
    }

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      const trimmed = draft.trim();
      if (!trimmed) return;
      if (executeSlashIfExact(trimmed)) return;
      if (activeSession?.status === "running") {
        const steer = parseSteerCommand(trimmed);
        if (steer) {
          setDraft("");
          void steerJob(steer);
        } else {
          void askJob(trimmed);
        }
        return;
      }
      if (!launching) {
        historyCursorRef.current = null;
        void sendPrompt(draft);
      }
    }
  };

  const retryTurn = (turn: ComputerSession) => {
    void sendPrompt(turn.task, turn.parent_session_id);
  };

  const deleteThread = async (thread: ConversationThread) => {
    try {
      await api.clearComputerSessions(thread.botId);
      if (thread.botId === currentBotId) {
        setTurns([]);
        setScreen(null);
      }
      loadSessions();
      toast(`Cleared ${thread.botName} chat`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const resumeHandoff = async (e?: FormEvent, replyOverride?: string) => {
    e?.preventDefault();
    if (!activeSession) return;
    const noteText = replyOverride !== undefined ? replyOverride : handoffNote.trim();
    setResuming(true);
    setError(null);
    try {
      const next = await api.resumeComputerSession(
        activeSession.id,
        noteText || undefined,
      );
      setTurns((prev) => prev.map((t) => (t.id === next.id ? next : t)));
      if (replyOverride === undefined) setHandoffNote("");
      toast(`Reply sent to ${activeBot?.name || "bot"}`);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setResuming(false);
    }
  };

  /** Ask the running job a question. The worker keeps going; the chat side answers. */
  const askJob = async (question: string): Promise<string | null> => {
    if (!activeSession) return null;
    setDraft("");
    try {
      const res = await api.askComputerSession(activeSession.id, question);
      setTurns((prev) =>
        prev.map((t) => {
          if (t.id !== activeSession.id) return t;
          const job = t.job ?? { milestones: [], asides: [], steers: [] };
          const seen = job.asides.some((a) => a.ts === res.aside.ts && a.question === res.aside.question);
          const base = res.session ? { ...res.session, latest_screen: t.latest_screen } : t;
          const baseJob = base.job ?? job;
          return seen || res.session ? base : { ...base, job: { ...baseJob, asides: [...baseJob.asides, res.aside] } };
        }),
      );
      return res.aside?.answer ?? null;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    }
  };

  /** Steer the running job: the instruction reaches the worker with its next step. */
  const steerJob = async (text: string) => {
    if (!activeSession) return;
    try {
      const res = await api.steerComputerSession(activeSession.id, text);
      toast(res.outcome === "resumed" ? "Sent, and it picked back up" : "Steer sent", text);
      const updated = await api.getComputerSession(activeSession.id);
      setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const stopSession = async () => {
    if (!activeSession) return;
    await api.cancelComputerSession(activeSession.id);
    const updated = await api.getComputerSession(activeSession.id);
    setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
    loadSessions();
  };

  const composerElement = (
    <form
      className="comp-composer"
      onSubmit={onComposerSubmit}
      onDragOver={(e) => {
        e.preventDefault();
      }}
      onDrop={(e) => {
        e.preventDefault();
        if (e.dataTransfer?.files?.length) {
          void uploadFiles(e.dataTransfer.files);
        }
      }}
    >
      <input
        ref={fileInputRef}
        type="file"
        accept=".pptx,.docx,.pdf,.xlsx,.csv,.md,.txt"
        multiple
        style={{ display: "none" }}
        onChange={(e) => {
          if (e.target.files?.length) void uploadFiles(e.target.files);
        }}
      />
      {attachedDocs.length > 0 && (
        <div className="comp-attach-row">
          {attachedDocs.map((doc) => (
            <span key={doc.id} className="comp-attach-chip mono">
              <FileText size={11} aria-hidden />
              <span className="clip">{doc.filename}</span>
              {doc.page_count > 0 && (
                <span className="muted">
                  · {doc.page_count} {doc.kind === "pptx" ? "slides" : "pages"}
                </span>
              )}
              <button
                type="button"
                className="comp-attach-rm"
                onClick={() => setAttachedDocs((prev) => prev.filter((d) => d.id !== doc.id))}
                aria-label={`Remove ${doc.filename}`}
              >
                <X size={11} />
              </button>
            </span>
          ))}
        </div>
      )}
      {interimSpeech && (
        <div className="comp-voice-interim small muted">
          <Mic size={11} aria-hidden /> <span>{interimSpeech}</span>
        </div>
      )}
      {autocompleteItems.length > 0 && (
        <div
          className="comp-ac-menu"
          role="listbox"
          aria-label="Suggestions"
          data-testid="comp-ac-menu"
        >
          {autocompleteItems.map((item, idx) => (
            <button
              key={item.id}
              type="button"
              role="option"
              aria-selected={idx === acIdx}
              className={`comp-ac-item ${idx === acIdx ? "is-picked" : ""}`}
              onClick={() => applyAutocomplete(item)}
            >
              <span className="mono strong">{item.label}</span>
              <span className="small muted clip">{item.desc}</span>
            </button>
          ))}
        </div>
      )}
      <textarea
        ref={textareaRef}
        className="comp-composer-input"
        rows={1}
        value={draft}
        onChange={(e) => {
          historyCursorRef.current = null;
          setDraft(e.target.value);
        }}
        onKeyDown={onComposerKeyDown}
        placeholder={
          attachedDocs.length > 0
            ? "Describe how to edit or reformat the attached file(s)…"
            : activeSession?.status === "running"
              ? "Ask how it's going. It keeps working. /steer to redirect"
              : `Message ${activeBot?.name || "Taskmaster"}… (/ commands, @bot, $skill)`
        }
        aria-label="Bot message"
        disabled={launching}
      />
      <div className="comp-composer-bar">
        <div className="comp-composer-tools">
          {installedProviders.length > 0 && (
            <>
              <SelectMenu
                ariaLabel="Computer agent provider"
                variant="pill"
                value={selectedProvider}
                icon={selectedProvider ? <ProviderLogo id={selectedProvider} size={13} /> : undefined}
                options={installedProviders.map((p) => {
                  const st = statusById.get(p.id);
                  const note =
                    st?.signed_in === true
                      ? st.account
                        ? `Signed in · ${st.account}`
                        : "Signed in"
                      : st?.signed_in === false
                        ? "Not signed in"
                        : undefined;
                  return { value: p.id, label: p.name, note };
                })}
                onChange={(val) => onProviderChange(val)}
              />
              {activeProvider && activeProvider.models.length > 0 && (
                <SelectMenu
                  ariaLabel="Computer agent model"
                  variant="pill"
                  value={selectedModel}
                  options={activeProvider.models.map((m) => ({
                    value: m.id,
                    label: m.name || m.id,
                    note: m.default ? "Default" : undefined,
                  }))}
                  onChange={(val) => setSelectedModel(val)}
                />
              )}
            </>
          )}
          <button
            type="button"
            className="comp-icon-btn"
            disabled={uploadingFile || launching}
            onClick={() => fileInputRef.current?.click()}
            title="Upload .pptx, .docx, .pdf, or template to inspect & edit"
            aria-label="Attach file"
          >
            <Paperclip size={14} />
          </button>
          <button
            type="button"
            className={`comp-icon-btn ${voicePhase === "listening" ? "is-live" : ""}`}
            onClick={toggleVoiceMic}
            title={
              voicePhase === "listening"
                ? "Stop listening & transcribe"
                : voicePhase === "speaking"
                  ? "Interrupt & speak"
                  : "Dictate with microphone"
            }
            aria-label="Voice microphone"
            data-testid="comp-voice-mic-btn"
          >
            {voicePhase === "listening" ? <MicOff size={14} /> : <Mic size={14} />}
          </button>
          <button
            type="button"
            className={`comp-icon-btn ${voiceModeOn ? "is-live" : ""}`}
            onClick={toggleVoiceMode}
            title={voiceModeOn ? "Voice Mode ON (Auto-speak + VAD)" : "Enable Voice Mode"}
            aria-label="Toggle Voice Mode"
            data-testid="comp-voice-mode-btn"
          >
            {voiceModeOn ? <Volume2 size={14} /> : <VolumeX size={14} />}
          </button>
          <button
            type="button"
            className="comp-icon-btn"
            onClick={() => {
              if (isDesktop()) void toggleOrbWindow();
              else navigate(`/orb?bot=${encodeURIComponent(currentBotId)}`);
            }}
            title="Open Floating Dots Orb Voice Companion (/orb)"
            aria-label="Open Floating Orb Companion"
          >
            <PictureInPicture2 size={14} />
          </button>
          {showDesktopChrome && (
            <button
              type="button"
              className="comp-icon-btn"
              disabled={!desktopOn || capturing}
              onClick={() => void capture(true)}
              title="Capture live desktop screen"
              aria-label="Capture live desktop screen"
            >
              <Camera size={14} />
            </button>
          )}
        </div>

        <div className="comp-composer-send">
          {activeSession?.status === "running" && draft.trim() ? (
            <button
              type="submit"
              className="comp-send-btn"
              title="Ask without interrupting (Enter). /steer to redirect it."
              aria-label="Ask the running job"
              data-testid="comp-ask-btn"
            >
              <ArrowUp size={15} />
            </button>
          ) : activeSession?.status === "running" ? (
            <button
              type="button"
              className="comp-send-btn is-stop"
              onClick={() => void stopSession()}
              title="Stop current computer task"
              aria-label="Stop current computer task"
            >
              <Square size={12} fill="currentColor" />
            </button>
          ) : (
            <button
              type="submit"
              className="comp-send-btn"
              disabled={launching || !draft.trim()}
              title="Send (Enter)"
              aria-label="Send message"
            >
              {launching ? <span className="spin" aria-hidden /> : <ArrowUp size={15} />}
            </button>
          )}
        </div>
      </div>
    </form>
  );

  const activeBotModel = (activeBot?.model_3d || "chad") as BotModel3D;
  const activeBotColors = activeBot?.colors ?? DEFAULT_MODEL_COLORS[activeBotModel] ?? DEFAULT_MODEL_COLORS.chad;
  const activeBotGlow = activeBotColors.primary || DEFAULT_MODEL_COLORS.chad.primary;

  return (
    <div
      className={`comp-bot-page mode-bots ${inSandbox ? "comp-bot-live" : ""} mood-${botHeroMood}`}
      data-testid="bots-chat-page"
      style={{ "--bot-glow": activeBotGlow } as React.CSSProperties}
    >
      <div className="comp-chat-main">
        <header className="comp-chat-head mode-bots">
          <div className="comp-head-left row gap">
            {onBackToBots && (
              <button
                type="button"
                className="comp-icon-btn"
                title="All Bots"
                aria-label="Back to Bot Store"
                onClick={onBackToBots}
              >
                <ArrowLeft size={15} />
              </button>
            )}
            <div className="bot-chat-identity">
              <BotAvatar
                avatar={activeBot?.avatar || "/icon.png"}
                model3d={activeBot?.model_3d}
                colors={{ ...activeBotColors, bg: "transparent" }}
                name={activeBot?.name || "Taskmaster"}
                size={26}
                isMainPa={(activeBot?.id || "taskmaster-pa") === "taskmaster-pa"}
              />
              <span className="strong bot-chat-name clip" data-testid="active-bot-name">
                {activeBot?.name || "Taskmaster"}
              </span>
              {bots.length > 1 && (
                <span
                  className="bot-conn-chip"
                  title="Connected bots — @mention any saved bot in chat to collaborate via handoff_to_bot"
                >
                  {bots.length} linked
                </span>
              )}
            </div>
            {inSandbox && activeSession && (
              <span className="comp-live-status small" role="status" aria-live="polite" data-testid="bot-live-status">
                {jobStatusLine(activeSession, Math.floor(Date.now() / 1000))}
              </span>
            )}
          </div>

          <div className="comp-head-right row gap">
            <div className="comp-enable-switch" title="Opt-in desktop & screen control for this workspace" data-testid="bot-computer-toggle">
              <Switch
                on={Boolean(desktopOn)}
                disabled={toggling || !caps}
                label={desktopOn ? "Disable computer control" : "Enable computer control"}
                onChange={(next) => void toggle(next)}
              />
              <span className="comp-enable-state small">
                {desktopOn ? "Computer On" : "Computer Off"}
              </span>
            </div>

            {showDesktopChrome && (
              <div className="comp-mode-seg" role="group" aria-label="Desktop mode">
                <button
                  type="button"
                  className={`comp-mode-btn ${isVirtual ? "is-on" : ""}`}
                  disabled={switchingMode}
                  onClick={() => void switchMode("virtual")}
                  title="Run inside an isolated virtual 1920×1080 desktop so your real laptop mouse & windows stay untouched"
                >
                  <Monitor size={12} aria-hidden />
                  <span>
                    {switchingMode && !isVirtual
                      ? "Booting…"
                      : isVirtual
                        ? `Virtual ${caps?.virtual_desktop?.display ?? ""}`
                        : "Virtual"}
                  </span>
                </button>
                <button
                  type="button"
                  className={`comp-mode-btn ${!isVirtual ? "is-on" : ""}`}
                  disabled={switchingMode}
                  onClick={() => void switchMode("host")}
                  title="Control your real desktop directly"
                >
                  <Laptop size={12} aria-hidden />
                  <span>My Screen</span>
                </button>
              </div>
            )}

            {showDesktopChrome && isVirtual && activeBotHasBrowserOrMeet && (
              <button
                type="button"
                className="comp-head-pill"
                disabled={openingVirtualLogin}
                onClick={() => void openVirtualChromeLogin()}
                title="Open Virtual Chrome on your screen to sign in once for private Google Meets"
                data-testid="virtual-chrome-signin-btn"
              >
                <ExternalLink size={12} aria-hidden />
                <span>{openingVirtualLogin ? "Opening…" : "Virtual Chrome Sign-In"}</span>
              </button>
            )}

            {showDesktopChrome && caps?.wayland && (
              <button
                type="button"
                className={`comp-head-pill ${caps.wayland_remote_connected ? "is-ready" : ""}`}
                disabled={!caps.enabled || connectingWayland}
                onClick={() => void connectWayland()}
                title="Native GNOME Wayland RemoteDesktop cursor & keyboard control"
              >
                <MousePointer2 size={12} aria-hidden />
                <span>
                  {connectingWayland
                    ? "Approving…"
                    : caps.wayland_remote_connected
                      ? "Wayland cursor"
                      : "Grant cursor"}
                </span>
              </button>
            )}

            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "screen" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "screen")}
              title="Toggle Live Screen & Quick Controls"
              data-testid="computer-screen-btn"
            >
              <PanelRight size={13} aria-hidden />
              <span>Screen</span>
            </button>
            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "canvas" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "canvas")}
              title="Muse Live Interactive Canvas & Previews"
              data-testid="computer-canvas-btn"
            >
              <Layout size={12} aria-hidden />
              <span>
                Canvas{sessionCanvasPreviews.length > 0 ? ` (${sessionCanvasPreviews.length})` : ""}
              </span>
            </button>
            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "memory" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "memory")}
              title="Personal Memory & Cross-Chat Context"
              data-testid="computer-memory-btn"
            >
              <Brain size={12} aria-hidden />
              <span>Memory</span>
            </button>
            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "routines" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "routines")}
              title="Schedule future tasks & recurring routines"
              data-testid="computer-routines-btn"
            >
              <Clock size={12} aria-hidden />
              <span>Routines{activeRoutineCount > 0 ? ` (${activeRoutineCount})` : ""}</span>
            </button>
            <span className="comp-head-sep" aria-hidden />
            {activeBot && (
              <button
                type="button"
                className="comp-icon-btn"
                onClick={() => {
                  setEditingBot(activeBot);
                  setBotEditorOpen(true);
                }}
                title="Customize bot"
                aria-label="Customize bot"
              >
                <Edit3 size={14} aria-hidden />
              </button>
            )}
            <button
              type="button"
              className={`comp-icon-btn ${drawerOpen && drawerTab === "settings" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "settings")}
              title="Settings"
              aria-label="Computer settings"
              data-testid="computer-settings-btn"
            >
              <SettingsIcon size={14} aria-hidden />
            </button>
            <button
              type="button"
              className={`comp-icon-btn ${drawerOpen && drawerTab === "logs" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "logs")}
              title="Diagnostic Logs"
              aria-label="Diagnostic logs"
              data-testid="computer-logs-btn"
            >
              <FileText size={14} aria-hidden />
            </button>
            {visibleTurns.length > 0 && (
              <button
                type="button"
                className="comp-icon-btn"
                disabled={inSandbox}
                onClick={() => void clearActiveBotChat()}
                title={`Clear ${activeBot?.name || "bot"} chat`}
                aria-label="Clear active bot chat"
                data-testid="computer-clear-chat-btn"
              >
                <Trash2 size={14} />
              </button>
            )}
          </div>
        </header>

        {missingSession && sessionId && (
          <div role="alert" className="comp-inline-error small">
            <span>Couldn’t open this conversation.</span>
            <button type="button" onClick={() => void openSessionById(sessionId)}>Try again</button>
          </div>
        )}
        {error && (
          <div className="comp-inline-error small">
            <AlertCircle size={13} aria-hidden />
            <span className="grow">{error}</span>
            {caps?.virtual_desktop && !caps.virtual_desktop.xvfb_installed && (
              <div className="row gap">
                <code className="mono">sudo apt install -y xvfb openbox</code>
                <button
                  type="button"
                  className="ghost small"
                  onClick={() => copyInstallCmd("sudo apt install -y xvfb openbox")}
                >
                  <Copy size={11} /> Copy
                </button>
                <button type="button" className="small" onClick={loadStatus}>
                  <RefreshCw size={11} /> Check
                </button>
              </div>
            )}
          </div>
        )}

        {visibleTurns.length === 0 ? (
          <div className="comp-hero-wrap">
            <div className="comp-hero">
              <div className="comp-hero-identity">
                <div className="bot-stage-aura is-hero">
                  <BotAvatar
                    avatar={activeBot?.avatar || "/icon.png"}
                    model3d={activeBot?.model_3d}
                    colors={{ ...activeBotColors, bg: "transparent" }}
                    name={activeBot?.name || "Taskmaster"}
                    size={116}
                    mood={botHeroMood}
                    audioLevel={audioLevel}
                    isMainPa={(activeBot?.id || "taskmaster-pa") === "taskmaster-pa"}
                  />
                </div>
                <h1 className="comp-hero-title">
                  {activeBot?.name || "Taskmaster"}
                </h1>
              </div>

              <div className="comp-hero-composer">{composerElement}</div>

              <div className="comp-suggestions-grid" aria-label="Suggested tasks">
                {activeBot?.starters?.length
                  ? activeBot.starters.map((s) => (
                      <button
                        key={s}
                        type="button"
                        className="comp-suggestion-card"
                        onClick={() => {
                          setDraft(s);
                          textareaRef.current?.focus();
                        }}
                      >
                        <span className="comp-suggestion-text">{s}</span>
                      </button>
                    ))
                  : QUICK_TASKS.map((t) => (
                      <button
                        key={t.title}
                        type="button"
                        className="comp-suggestion-card"
                        onClick={() => {
                          setDraft(t.prompt);
                          textareaRef.current?.focus();
                        }}
                      >
                        <span className="comp-suggestion-title">{t.title}</span>
                        <span className="comp-suggestion-text">{t.prompt}</span>
                      </button>
                    ))}
              </div>
            </div>
          </div>
        ) : (
          <>
            <div className="comp-messages" role="log" aria-live="polite">
              <div className="comp-messages-inner">
                {visibleTurns.map((turn) => {
                  const mainAgent = turn.agents.find((a) => a.id === "main") ?? turn.agents[0];
                  const specialists = turn.agents.filter((a) => a.id !== "main");
                  const stepsOpen = Boolean(expandedSteps[turn.id]);
                  const reasoningHints = buildReasoningHints(turn);
                  const latestHint = reasoningHints[reasoningHints.length - 1]
                    ?? (mainAgent?.activity?.length
                      ? humanizeActivityHint("", mainAgent.activity[mainAgent.activity.length - 1] ?? "")
                      : undefined);
                  const hasReasoningTrail = Boolean(turn.stream_thought?.trim()) || reasoningHints.length > 0;
                  const isWorking = turn.status === "running";
                  const isLive = isLiveJob(turn);
                  const asides = turn.job?.asides ?? [];
                  const isFailed = turn.status === "failed";
                  const isLimit = Boolean(turn.limit);

                  return (
                    <div key={turn.id} ref={turn.id === sessionId ? linkedTurn : null} className="comp-turn">
                      <div className="comp-msg-user-row">
                        <div className="comp-msg-user">
                          {turn.attachments && turn.attachments.length > 0 && (
                            <div className="comp-user-attaches">
                              {turn.attachments.map((att) => (
                                <span key={att.id} className="comp-user-attach-pill mono">
                                  <FileText size={11} aria-hidden />
                                  <span>{att.filename}</span>
                                </span>
                              ))}
                            </div>
                          )}
                          <div className="comp-msg-user-text">{turn.task}</div>
                        </div>
                      </div>

                      <div className="comp-msg-bot-row">
                        <div className="comp-msg-bot">
                          <div className="comp-bot-meta">
                            <BotAvatar
                              avatar={turn.bot_avatar || activeBot?.avatar || "/icon.png"}
                              model3d={botById.get(turn.bot_id || "taskmaster-pa")?.model_3d}
                              colors={{
                                ...(botById.get(turn.bot_id || "taskmaster-pa")?.colors ?? activeBotColors),
                                bg: "transparent",
                              }}
                              name={turn.bot_name || "Taskmaster"}
                              size={22}
                              isMainPa={(turn.bot_id || "taskmaster-pa") === "taskmaster-pa"}
                              flat
                            />
                            <span className="comp-bot-author">{turn.bot_name || "Taskmaster"}</span>
                            {isFailed && (
                              <span className={`comp-status-tag comp-status-${turn.status}`}>failed</span>
                            )}
                          </div>

                          {isLive && !turn.is_inline && (turn.id === activeSession?.id || turn.status === "paused") && (
                            <BotJobCard
                              turn={turn}
                              onSteer={steerJob}
                              onStop={stopSession}
                              voiceStateLine={formatVoiceStateLine(voicePhase, voiceCloudFallback)}
                              onResume={async () => {
                                const next = await api.resumeComputerSession(turn.id);
                                setTurns((prev) => prev.map((t) => (t.id === next.id ? next : t)));
                              }}
                              onSwitchProvider={() => navigate("/providers")}
                            />
                          )}

                          {asides.length > 0 && (
                            <div className="job-asides" data-testid="bot-job-asides">
                              {asides.map((a) => (
                                <div key={`${a.ts}-${a.question}`} className="job-aside">
                                  <div className="job-aside-q">{a.question}</div>
                                  <div className="job-aside-a">{a.answer}</div>
                                </div>
                              ))}
                            </div>
                          )}


                          {hasReasoningTrail && !isLive && (
                            <details
                              className={`comp-reasoning-drop ${turn.stream_thought?.trim() ? "comp-thought-stream" : ""}`}
                              data-testid="comp-reasoning-trail"
                              open={stepsOpen}
                              onToggle={(e) => {
                                const isOpen = (e.currentTarget as HTMLDetailsElement).open;
                                setExpandedSteps((prev) =>
                                  Boolean(prev[turn.id]) === isOpen ? prev : { ...prev, [turn.id]: isOpen },
                                );
                              }}
                            >
                              <summary className="comp-reasoning-summary">
                                <ChevronRight size={13} className="comp-reasoning-chev" aria-hidden />
                                <span className="comp-reasoning-label">
                                  {isWorking ? (turn.stream_thought?.trim() ? "Thinking stream…" : "Thinking") : "Reasoning"}
                                </span>
                                {latestHint && (
                                  <span className="comp-reasoning-preview clip">{latestHint}</span>
                                )}
                              </summary>
                              <div className="comp-reasoning-box">
                                {turn.stream_thought?.trim() && (
                                  <div className="comp-thought-body">{turn.stream_thought.trim()}</div>
                                )}
                                {reasoningHints.length > 0 && (
                                  <ul className="comp-trail-list">
                                    {reasoningHints.map((hint, idx) => (
                                      <li key={`${idx}-${hint}`}>{hint}</li>
                                    ))}
                                  </ul>
                                )}
                              </div>
                            </details>
                          )}

                          {isWorking && turn.stream_text && !turn.final_reply && (
                            <div className="comp-bot-reply comp-bot-streaming" data-testid="comp-live-stream">
                              <BotMarkdown text={turn.stream_text} />
                              <span className="comp-stream-caret" aria-hidden />
                            </div>
                          )}

                          {specialists.length > 0 && (
                            <div className="comp-specialists-links" data-testid="comp-specialists">
                              {specialists.map((sp) => (
                                <div key={sp.id} className="subagent-row-line">
                                  <Link
                                    to={botSubagentRoute(turn.id, sp.id)}
                                    className={`subagent-inline-link state-${sp.status === "failed" ? "failed" : sp.status === "working" || sp.status === "running" ? "working" : "done"}`}
                                    data-testid="bot-subagent-link"
                                    title={`Open ${sp.name} (${sp.role}) in its own page`}
                                  >
                                    <BotIcon size={13} strokeWidth={1.85} className="subagent-link-ico" aria-hidden />
                                    <span className="subagent-inline-title">{sp.name}</span>
                                    {(sp.status === "working" || sp.status === "running") && (
                                      <span className="subagent-live-dot" aria-label="running" />
                                    )}
                                  </Link>
                                  <span className="muted small">· {sp.role}</span>
                                  {sp.report && (
                                    <span className="muted small clip">{sp.report.split("\n")[0]}</span>
                                  )}
                                </div>
                              ))}
                            </div>
                          )}

                          {turn.latest_screen && !isLive && (
                            <button
                              type="button"
                              className="comp-inline-shot"
                              onClick={() => {
                                if (turn.latest_screen) setScreen(turn.latest_screen);
                                toggleDrawer(true, "screen");
                              }}
                              title="Open in Live Screen drawer"
                            >
                              <img
                                src={`data:${turn.latest_screen.mime};base64,${turn.latest_screen.data}`}
                                alt="Captured desktop frame"
                              />
                              <span className="comp-inline-shot-cap mono small">
                                {turn.latest_screen.info} · Click to inspect
                              </span>
                            </button>
                          )}

                          {turn.handoff && (
                            <form
                              className="comp-handoff-card"
                              onSubmit={(e) => void resumeHandoff(e)}
                            >
                              <div className="row between">
                                <div className="row gap small">
                                  <Hand size={14} aria-hidden />
                                  <span className="strong">Human action needed</span>
                                  <span className="mono small muted">
                                    · {turn.handoff.category}
                                  </span>
                                </div>
                                <span className="small muted">{turn.handoff.agent_name}</span>
                              </div>
                              <div className="strong small">{turn.handoff.reason}</div>
                              <p className="small muted">{turn.handoff.instructions}</p>
                              {(() => {
                                const opts =
                                  turn.handoff.options && turn.handoff.options.length > 0
                                    ? turn.handoff.options
                                    : turn.handoff.category === "confirmation" || turn.handoff.category === "confirm_target"
                                      ? ["Yes", "No"]
                                      : [];
                                if (opts.length === 0) return null;
                                return (
                                  <div className="comp-handoff-options">
                                    {opts.map((opt) => (
                                      <button
                                        key={opt}
                                        type="button"
                                        className={`small comp-handoff-opt ${opt.toLowerCase() === "yes" ? "primary" : ""}`}
                                        disabled={resuming}
                                        onClick={() => void resumeHandoff(undefined, opt)}
                                      >
                                        {opt}
                                      </button>
                                    ))}
                                  </div>
                                );
                              })()}
                              <div className="comp-handoff-row">
                                <input
                                  className="grow"
                                  type={turn.handoff.category === "secret" ? "password" : "text"}
                                  autoComplete="off"
                                  value={handoffNote}
                                  onChange={(e) => setHandoffNote(e.target.value)}
                                  placeholder={
                                    turn.handoff.category === "secret"
                                      ? "Enter secret value (stored encrypted in OS Keychain)…"
                                      : "Answer Computer's question or add a note…"
                                  }
                                />
                                <button type="submit" className="primary small" disabled={resuming}>
                                  <Play size={11} /> {resuming ? "Sending…" : turn.handoff.category === "secret" ? "Save Secret" : "Done"}
                                </button>
                              </div>
                            </form>
                          )}

                          {turn.artifacts && turn.artifacts.length > 0 && (
                            <div className="comp-doc-stack">
                              {turn.artifacts.map((art) => (
                                <DocPreviewCard
                                  key={art.id}
                                  artifact={art}
                                  onRevisePage={(pageNumber, artifact) => {
                                    const unit = artifact.kind === "pptx" ? "Slide" : "Page";
                                    setDraft(`Revise ${unit} ${pageNumber} in ${artifact.filename}: `);
                                    textareaRef.current?.focus();
                                  }}
                                />
                              ))}
                            </div>
                          )}

                          {turn.ack_line && !turn.final_reply && (
                            <div className="comp-bot-reply small muted" data-testid="bot-ack-line">
                              {turn.ack_line}
                            </div>
                          )}

                          {turn.final_reply && (
                            <div className="comp-bot-reply">
                              <BotMarkdown text={turn.final_reply} />
                            </div>
                          )}

                          {turn.task.startsWith("[SCHEDULED ") &&
                            turn.status !== "running" &&
                            turn.id === activeSession?.id && (
                              <div className="comp-routine-followup row gap small">
                                <span className="muted small">Routine finished — finished your part?</span>
                                <button
                                  type="button"
                                  className="ghost small"
                                  disabled={launching}
                                  onClick={() =>
                                    void sendPrompt(
                                      "I have done it — please review, verify, or continue with any follow-up.",
                                    )
                                  }
                                >
                                  I’ve done it
                                </button>
                              </div>
                            )}

                          {!isWorking && (turn.final_reply || turn.verification || turn.model || turn.harness) && (
                            <div className="comp-reply-meta-foot">
                              {turn.final_reply && (
                                <button
                                  type="button"
                                  className={`comp-info-btn ${copiedTurnId === turn.id ? "is-copied" : ""}`}
                                  data-testid="reply-copy-btn"
                                  aria-label="Copy response"
                                  title={copiedTurnId === turn.id ? "Copied" : "Copy response"}
                                  onClick={() => {
                                    void navigator.clipboard?.writeText(turn.final_reply).then(() => {
                                      setCopiedTurnId(turn.id);
                                      window.setTimeout(() => {
                                        setCopiedTurnId((cur) => (cur === turn.id ? null : cur));
                                      }, 1600);
                                    });
                                  }}
                                >
                                  {copiedTurnId === turn.id ? <Check size={13} aria-hidden /> : <Copy size={13} aria-hidden />}
                                </button>
                              )}
                              {!isFailed && (
                                <button
                                  type="button"
                                  className="comp-info-btn"
                                  data-testid="reply-retry-btn"
                                  aria-label="Regenerate response"
                                  title="Regenerate response"
                                  disabled={launching || inSandbox}
                                  onClick={() => retryTurn(turn)}
                                >
                                  <RotateCcw size={13} aria-hidden />
                                </button>
                              )}
                              <div className="comp-info-wrap">
                                <button
                                  type="button"
                                  className="comp-info-btn"
                                  data-testid="reply-info-btn"
                                  aria-label="Response details"
                                >
                                  <Info size={13} aria-hidden />
                                </button>
                                <div className="comp-info-pop" role="tooltip" data-testid="reply-info-pop">
                                  <div className="comp-info-row">
                                    <span className="comp-info-key">Received</span>
                                    <span className="comp-info-val mono">
                                      {new Date(turn.created_at * 1000).toLocaleTimeString([], {
                                        hour: "2-digit",
                                        minute: "2-digit",
                                        second: "2-digit",
                                      })}{" "}
                                      · {formatRelativeTime(turn.created_at)}
                                    </span>
                                  </div>
                                  <div className="comp-info-row">
                                    <span className="comp-info-key">Model</span>
                                    <span className="comp-info-val mono">
                                      <ProviderLogo id={turn.harness} size={11} />
                                      <span>{turn.model || turn.harness}</span>
                                    </span>
                                  </div>
                                  {turn.verification && (
                                    <div className="comp-info-row">
                                      <span className="comp-info-key">Status</span>
                                      <span className="comp-info-val">
                                        {turn.verification.verified ? (
                                          <CheckCircle2 size={12} aria-hidden />
                                        ) : (
                                          <ShieldAlert size={12} aria-hidden />
                                        )}
                                        <span>{turn.verification.note}</span>
                                      </span>
                                    </div>
                                  )}
                                </div>
                              </div>
                            </div>
                          )}

                          {isFailed && (turn.limit || turn.error) && (
                            <div className="comp-limit-card">
                              <div className="comp-limit-text">
                                <AlertCircle size={14} aria-hidden />
                                <div>
                                  <div>{turn.limit?.sentence ?? turn.error}</div>
                                  {turn.limit?.reset && (
                                    <div className="small muted">Resets {turn.limit.reset}</div>
                                  )}
                                </div>
                              </div>
                              <div className="comp-limit-actions">
                                <button
                                  type="button"
                                  className="ghost small"
                                  onClick={() => navigate("/providers")}
                                >
                                  {isLimit && turn.limit?.kind === "auth"
                                    ? "Sign in / Switch"
                                    : "Switch"}
                                </button>
                                <button
                                  type="button"
                                  className="small"
                                  disabled={launching || inSandbox}
                                  onClick={() => retryTurn(turn)}
                                >
                                  <RotateCcw size={12} /> Retry
                                </button>
                              </div>
                            </div>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}
                {notedLines.length > 0 && (
                  <div className="bot-noted-stack" data-testid="bot-noted-list">
                    {notedLines.map((line, i) => (
                      <div key={i} className="bot-noted-row small muted row between gap">
                        <span>Noted: {line}</span>
                        <button
                          type="button"
                          className="ghost small"
                          onClick={() => toggleDrawer(true, "memory")}
                        >
                          Edit
                        </button>
                      </div>
                    ))}
                  </div>
                )}
                {openPage && <PageView page={openPage} onClose={() => setOpenPage(null)} />}
                {botCards.length > 0 && (
                  <div className="bot-card-stack" data-testid="bot-card-stack">
                    {botCards.map((c) => (
                      <BotCardView
                        key={c.id}
                        card={c}
                        busy={cardBusy}
                        onAnswer={async (card, body) => {
                          setCardBusy(true);
                          try {
                            const res = await api.answerBotCard(currentBotId, card.id, body);
                            const notedText =
                              typeof res.noted === "string"
                                ? res.noted
                                : res.noted?.text ?? "";
                            if (notedText) {
                              const cleanNote = notedText.replace(/^Noted:\s*/i, "").trim();
                              if (cleanNote) {
                                setNotedLines((prev) =>
                                  prev.includes(cleanNote) ? prev : [...prev, cleanNote],
                                );
                              }
                            }
                            loadBotWork(currentBotId);
                            loadBots();
                          } catch (err) {
                            toast("Card update failed", err instanceof Error ? err.message : String(err));
                          } finally {
                            setCardBusy(false);
                          }
                        }}
                        onSendDraft={async (card) => {
                          setCardBusy(true);
                          try {
                            await api.sendBotDraftCard(currentBotId, card.id, { via: "tap" });
                            toast("Sent");
                            loadBotWork(currentBotId);
                          } catch (err) {
                            toast("Send failed", err instanceof Error ? err.message : String(err));
                          } finally {
                            setCardBusy(false);
                          }
                        }}
                        onOpenPage={(pageId) => {
                          const existing = botPages.find((p) => p.id === pageId);
                          if (existing) {
                            setOpenPage(existing);
                          } else {
                            void api.botPage(currentBotId, pageId).then(
                              (res) => setOpenPage(res.page),
                              (err) => toast("Could not open Page", err instanceof Error ? err.message : String(err)),
                            );
                          }
                        }}
                        onOpenConnectors={() => navigate("/settings?tab=tools#mcp-servers")}
                      />
                    ))}
                  </div>
                )}
                <div ref={messagesEndRef} />
              </div>
            </div>

            <div className="comp-composer-dock">
              <div className="comp-composer-dock-inner">{composerElement}</div>
            </div>
          </>
        )}
      </div>

      {drawerOpen && (
        <aside
          className={`comp-drawer ${isVirtual && drawerTab === "screen" ? "is-virtual" : ""}`}
          aria-label="Live screen, desktop controls, and diagnostic logs"
        >
          <div className="comp-drawer-head">
            <div className="row gap small">
              <div className="comp-drawer-tabs" role="tablist" aria-label="Drawer view">
                {activeBotHasComputer && (
                  <button
                    type="button"
                    role="tab"
                    aria-selected={drawerTab === "screen"}
                    className={`comp-drawer-tab ${drawerTab === "screen" ? "is-on" : ""}`}
                    onClick={() => setDrawerTab("screen")}
                  >
                    {isVirtual ? `Virtual (${caps?.virtual_desktop?.display ?? "Xvfb"})` : "Screen"}
                  </button>
                )}
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "canvas"}
                  className={`comp-drawer-tab ${drawerTab === "canvas" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("canvas")}
                >
                  Canvas{sessionCanvasPreviews.length > 0 ? ` (${sessionCanvasPreviews.length})` : ""}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "pages"}
                  className={`comp-drawer-tab ${drawerTab === "pages" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("pages")}
                >
                  Pages{botPages.length > 0 ? ` (${botPages.length})` : ""}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "tasks"}
                  className={`comp-drawer-tab ${drawerTab === "tasks" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("tasks")}
                >
                  Tasks{botTasks.length > 0 ? ` (${botTasks.length})` : ""}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "memory"}
                  className={`comp-drawer-tab ${drawerTab === "memory" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("memory")}
                >
                  Memory
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "routines"}
                  className={`comp-drawer-tab ${drawerTab === "routines" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("routines")}
                >
                  Routines
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "settings"}
                  className={`comp-drawer-tab ${drawerTab === "settings" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("settings")}
                >
                  Settings
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={drawerTab === "logs"}
                  className={`comp-drawer-tab ${drawerTab === "logs" ? "is-on" : ""}`}
                  onClick={() => setDrawerTab("logs")}
                >
                  Logs
                </button>
              </div>
              {drawerTab === "screen" && isVirtual && (
                <label className="comp-live-check small muted" title="Auto-refresh virtual screen">
                  <input
                    type="checkbox"
                    checked={liveFeed}
                    onChange={(e) => setLiveFeed(e.target.checked)}
                  />
                  <span>Live</span>
                </label>
              )}
            </div>
            <div className="row gap">
              {drawerTab === "screen" && isVirtual && (
                <button
                  type="button"
                  className="ghost small"
                  disabled={switchingMode}
                  onClick={() => void stopVirtual()}
                  title="Power off virtual desktop and return to My Screen"
                >
                  <Power size={12} /> Off
                </button>
              )}
              {drawerTab === "screen" && (
                <>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!desktopOn || capturing}
                    onClick={() => void capture(true)}
                  >
                    <Camera size={12} /> {capturing ? "Capturing…" : "Capture"}
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!screen && !isVirtual && !desktopOn}
                    onClick={() => {
                      if (!screen && desktopOn) void capture(false);
                      setFullscreen(true);
                    }}
                    title="View Virtual Desktop in full screen"
                    data-testid="computer-fullscreen-btn"
                  >
                    <Maximize2 size={12} /> Full screen
                  </button>
                </>
              )}
              <button
                type="button"
                className="comp-icon-btn"
                onClick={() => setDrawerOpen(false)}
                aria-label="Close drawer"
              >
                <X size={14} />
              </button>
            </div>
          </div>

          <div className="comp-drawer-body">
            {drawerTab === "canvas" ? (
              <MuseCanvasPanel previews={sessionCanvasPreviews} />
            ) : drawerTab === "pages" ? (
              <div className="ops-stack" data-testid="bot-pages-list">
                {botPages.length === 0 ? (
                  <div className="small muted">No saved pages yet for {activeBot?.name || "this bot"}.</div>
                ) : (
                  botPages.map((pg) => (
                    <button
                      key={pg.id}
                      type="button"
                      className="bot-card-row"
                      onClick={() => setOpenPage(pg)}
                    >
                      <div className="stack" style={{ textAlign: "left" }}>
                        <span className="strong small">{pg.title}</span>
                        {pg.summary && <span className="muted small clip">{pg.summary}</span>}
                      </div>
                    </button>
                  ))
                )}
              </div>
            ) : drawerTab === "tasks" ? (
              <div className="ops-stack" data-testid="bot-tasks-list">
                {botTasks.length === 0 ? (
                  <div className="small muted">No background tasks tracked yet.</div>
                ) : (
                  botTasks.map((tk) => (
                    <div key={tk.id} className="bot-inline-card">
                      <div className="row between gap">
                        <span className="strong small clip">{tk.title}</span>
                        <span className="mono small muted">{tk.status}</span>
                      </div>
                      {tk.body && <div className="small muted">{tk.body}</div>}
                      {tk.result_ref && (
                        <div className="bot-card-actions">
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() =>
                              void api.botPage(currentBotId, tk.result_ref!).then((r) => setOpenPage(r.page))
                            }
                          >
                            Open Page
                          </button>
                        </div>
                      )}
                    </div>
                  ))
                )}
                {watchRuns.length > 0 && (
                  <div className="ops-stack" style={{ marginTop: 12 }}>
                    <div className="small strong">Watch history</div>
                    {watchRuns.slice(0, 10).map((wr) => (
                      <div key={wr.id} className="row between gap small muted">
                        <span className="clip">{(wr.sources ?? []).join(", ") || wr.routine_id}</span>
                        <span className="mono">
                          {wr.outcome} ({wr.new_items} new / {wr.kept_alert} alert)
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            ) : drawerTab === "memory" ? (
              <UserMemoryPanel />
            ) : drawerTab === "logs" ? (
              <ComputerLogsPanel
                refreshKey={
                  sessions.length * 1000 +
                  sessions.filter((s) => s.status !== "running").length
                }
              />
            ) : drawerTab === "routines" ? (
              <ComputerRoutinesPanel
                refreshKey={sessions.length * 1000 + turns.length}
                harness={selectedProvider}
                model={selectedModel}
                activeSessionId={activeSession?.id ?? null}
                onOpenSession={(sid) => navigate(`/bots?bot=${encodeURIComponent(currentBotId)}&session=${encodeURIComponent(sid)}`)}
                onCountChange={setActiveRoutineCount}
              />
            ) : drawerTab === "settings" ? (
              <ComputerSettingsPanel
                compact
                onSaved={(saved) => {
                  setCompSettings(saved);
                  if (saved.default_harness) {
                    userPicked.current = false;
                    setSelectedProvider(saved.default_harness);
                    const provider = installedProviders.find((item) => item.id === saved.default_harness);
                    setSelectedModel(offeredModel(provider, saved.default_model));
                  }
                }}
              />
            ) : (
              <>
                {screen ? (
                  <div className="comp-drawer-screen">
                    <div className="comp-screen-frame">
                      <img
                        src={`data:${screen.mime};base64,${screen.data}`}
                        alt={isVirtual ? "Virtual computer desktop" : "Local desktop screen"}
                        title="Click to interact · double-click for full screen"
                        decoding="sync"
                        draggable={false}
                        onClick={(e) => void onScreenClick(e)}
                        onDoubleClick={() => setFullscreen(true)}
                      />
                      <button
                        type="button"
                        className="comp-screen-expand"
                        onClick={() => setFullscreen(true)}
                        aria-label="Open full screen preview"
                        title="Full screen"
                      >
                        <Maximize2 size={13} aria-hidden />
                      </button>
                    </div>
                    <div className="small muted mono">
                      {isVirtual
                        ? `Isolated ${caps?.virtual_desktop?.display ?? ":99"} · click to interact · double-click for full screen`
                        : `${screen.info} · click image to click screen`}
                    </div>
                  </div>
                ) : (
                  <div className="comp-drawer-placeholder small muted">
                    {isVirtual
                      ? "Virtual computer is booted. Open Chrome below or send a message to start."
                      : desktopOn
                        ? "Click Capture to preview your live desktop and click directly on it."
                        : "Turn Computer On above to capture the screen or send controls."}
                  </div>
                )}

                {isVirtual && (
                  <div className="comp-drawer-section">
                    <div className="small muted">Direct keyboard (for logins / CAPTCHAs)</div>
                    <form className="computer-inline-form" onSubmit={(e) => void sendVirtualText(e)}>
                      <input
                        className="grow"
                        value={virtualTypeText}
                        onChange={(e) => setVirtualTypeText(e.target.value)}
                        placeholder="Click a field above, then type here…"
                        disabled={!desktopOn}
                      />
                      <button
                        type="submit"
                        className="small"
                        disabled={!desktopOn || !virtualTypeText}
                      >
                        Type
                      </button>
                      <button
                        type="button"
                        className="ghost small"
                        disabled={!desktopOn}
                        onClick={() =>
                          void act({ action: "press", key: "Return", wait_after: 0.4, capture_after: true })
                        }
                        title="Press Enter inside virtual screen"
                      >
                        ↵
                      </button>
                    </form>
                  </div>
                )}

                <div className="comp-drawer-section">
                  <div className="small muted">Switch app (Super launcher)</div>
                  <div className="comp-pill-grid">
                    {QUICK_APPS.map((app) => (
                      <button
                        key={app.id}
                        type="button"
                        className="ghost small"
                        disabled={!desktopOn}
                        onClick={() =>
                          void act(
                            {
                              action: "switch_app",
                              app: app.label.toLowerCase(),
                              maximize: true,
                              wait_after: 0.6,
                              capture_after: true,
                            },
                            `Switched to ${app.label}`,
                          )
                        }
                      >
                        {app.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="comp-drawer-section">
                  <div className="small muted">
                    <Keyboard size={11} aria-hidden style={{ marginRight: 4, verticalAlign: "-1px" }} />
                    OS shortcuts
                  </div>
                  <div className="comp-pill-grid">
                    {[
                      { label: "Win / Super", key: "Super" },
                      { label: "Alt+Tab", key: "Alt+Tab" },
                      { label: "Maximize", key: "Super+Up" },
                      { label: "Show Desktop", key: "Super+d" },
                    ].map((k) => (
                      <button
                        key={k.key}
                        type="button"
                        className="ghost small"
                        disabled={!desktopOn}
                        onClick={() =>
                          void act(
                            { action: "press", key: k.key, wait_after: 0.4, capture_after: true },
                            `Pressed ${k.label}`,
                          )
                        }
                      >
                        {k.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="comp-drawer-section">
                  <div className="small muted">Quick browser</div>
                  <form className="computer-inline-form" onSubmit={(e) => void searchYouTube(e)}>
                    <input
                      className="grow"
                      value={ytQuery}
                      onChange={(e) => setYtQuery(e.target.value)}
                      placeholder="Search YouTube…"
                      disabled={!desktopOn}
                    />
                    <button type="submit" className="small" disabled={!desktopOn || !ytQuery.trim()}>
                      <ExternalLink size={12} />
                    </button>
                  </form>
                  <form className="computer-inline-form" onSubmit={(e) => void openUrl(e)}>
                    <input
                      className="grow mono"
                      value={urlInput}
                      onChange={(e) => setUrlInput(e.target.value)}
                      placeholder="https://…"
                      disabled={!desktopOn}
                    />
                    <button type="submit" className="small" disabled={!desktopOn || !urlInput.trim()}>
                      Open
                    </button>
                  </form>
                </div>

                <div className="comp-drawer-section">
                  <div className="row between">
                    <span className="small muted">
                      <AppWindow size={12} aria-hidden style={{ marginRight: 4, verticalAlign: "-2px" }} />
                      Open windows
                    </span>
                    <button
                      type="button"
                      className="ghost small"
                      disabled={!desktopOn}
                      onClick={() => void refreshWindows()}
                    >
                      <RefreshCw size={11} /> Refresh
                    </button>
                  </div>
                  {windows.length > 0 && (
                    <ul className="computer-win-list small">
                      {windows.slice(0, 12).map((line, i) => {
                        const title = line.split(/\s+/).slice(3).join(" ") || line;
                        return (
                          <li key={i}>
                            <button
                              type="button"
                              className="link small clip"
                              onClick={() =>
                                void act({ action: "focus_window", title }, `Focused ${title}`)
                              }
                            >
                              {title}
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </div>

                {caps && (
                  <div className="comp-drawer-section comp-backends-mini mono">
                    <div>screen: {caps.screenshot_backend ?? "missing"}</div>
                    <div>
                      cursor: {caps.pointer_backend ?? "missing"}
                      {caps.pointer_backend === "wayland-portal"
                        ? caps.wayland_remote_connected
                          ? " (connected)"
                          : " (grant needed)"
                        : ""}
                    </div>
                    <div>keyboard: {caps.keyboard_backend ?? "missing"}</div>
                    <div>windows: {caps.window_backend ?? "missing"}</div>
                    <div>clipboard: {caps.clipboard_backend ?? "missing"}</div>
                    {caps.install_hint && <div>install: {caps.install_hint}</div>}
                  </div>
                )}
              </>
            )}
          </div>
        </aside>
      )}

      {fullscreen && (
        <div
          className="comp-fullscreen-backdrop"
          role="dialog"
          aria-label="Full screen virtual desktop"
          data-testid="computer-fullscreen-dialog"
        >
          <div className="comp-fullscreen-bar">
            <div className="row gap small">
              <Monitor size={14} aria-hidden />
              <span className="strong">
                {isVirtual ? `Virtual Desktop (${caps?.virtual_desktop?.display ?? ":99"})` : "Desktop Screen"}
              </span>
              {screen?.info && <span className="mono muted clip">{screen.info}</span>}
            </div>
            <div className="row gap small">
              {isVirtual && (
                <label className="comp-live-check small muted" title="Auto-refresh virtual screen">
                  <input
                    type="checkbox"
                    checked={liveFeed}
                    onChange={(e) => setLiveFeed(e.target.checked)}
                  />
                  <span>Live</span>
                </label>
              )}
              <button
                type="button"
                className="ghost small"
                disabled={!desktopOn || capturing}
                onClick={() => void capture(false)}
              >
                <Camera size={12} /> {capturing ? "Capturing…" : "Capture"}
              </button>
              <button
                type="button"
                className="small"
                onClick={() => setFullscreen(false)}
              >
                <Minimize2 size={12} /> Exit full screen
              </button>
            </div>
          </div>

          <div className="comp-fullscreen-stage">
            {screen ? (
              <img
                src={`data:${screen.mime};base64,${screen.data}`}
                alt={isVirtual ? "Full screen virtual desktop" : "Full screen local desktop"}
                title="Click anywhere on the screen to click there directly"
                decoding="sync"
                draggable={false}
                onClick={(e) => void onScreenClick(e)}
              />
            ) : (
              <div className="small muted">Waiting for screen capture…</div>
            )}
          </div>

          {(isVirtual || activeSession?.handoff) && (
            <div className="comp-fullscreen-foot">
              {activeSession?.handoff && (
                <form className="comp-fullscreen-handoff" onSubmit={(e) => void resumeHandoff(e)}>
                  <div className="row gap small">
                    <Hand size={13} aria-hidden />
                    <span className="strong">{activeSession.handoff.reason}</span>
                    <span className="muted">— {activeSession.handoff.instructions}</span>
                  </div>
                  <div className="row gap wrap">
                    {activeSession.handoff.options?.map((opt) => (
                      <button
                        key={opt}
                        type="button"
                        className="small comp-handoff-opt"
                        disabled={resuming}
                        onClick={() => void resumeHandoff(undefined, opt)}
                      >
                        {opt}
                      </button>
                    ))}
                    <input
                      className="grow"
                      value={handoffNote}
                      onChange={(e) => setHandoffNote(e.target.value)}
                      placeholder="Reply or add note…"
                    />
                    <button type="submit" className="primary small" disabled={resuming}>
                      <Play size={11} /> {resuming ? "Sending…" : "Done"}
                    </button>
                  </div>
                </form>
              )}
              {isVirtual && (
                <form className="comp-fullscreen-kbd" onSubmit={(e) => void sendVirtualText(e)}>
                  <input
                    className="grow"
                    value={virtualTypeText}
                    onChange={(e) => setVirtualTypeText(e.target.value)}
                    placeholder="Click a field above, then type here and press Enter…"
                    disabled={!desktopOn}
                  />
                  <button type="submit" className="small" disabled={!desktopOn || !virtualTypeText}>
                    Type
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!desktopOn}
                    onClick={() => void act({ action: "press", key: "Return", wait_after: 0.4, capture_after: !liveFeed })}
                  >
                    ↵ Return
                  </button>
                </form>
              )}
            </div>
          )}
        </div>
      )}

      <BotEditorModal
        open={botEditorOpen}
        bot={editingBot}
        avatars={botAvatars}
        colorPresets={botColorPresets}
        capabilities={botCaps}
        onClose={() => setBotEditorOpen(false)}
        onSaved={(saved) => {
          loadBots();
          if (saved.id !== selectedBotId) navigate(`/bots?bot=${encodeURIComponent(saved.id)}`, true);
        }}
        onDeleted={(id) => {
          loadBots();
          if (selectedBotId === id) navigate("/bots", true);
        }}
      />
    </div>
  );
}
