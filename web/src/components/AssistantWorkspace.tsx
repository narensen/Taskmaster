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
  CornerLeftUp,
  ChevronDown,
  Camera,
  Check,
  CheckCircle2,
  ChevronRight,
  Copy,
  Edit3,
  ExternalLink,
  FileText,
  Hand,
  Info,
  Keyboard,
  Laptop,
  Maximize2,
  Mic,
  MicOff,
  Minimize2,
  Activity,
  Monitor,
  MousePointer2,
  PanelRight,
  Paperclip,
  PictureInPicture2,
  Play,
  Power,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Square,
  Trash2,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import {
  api,
  ApiError,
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
import { welcomeCards } from "./botWelcome";
import { BotEditorModal } from "./BotEditorModal";
import { BotMarkdown } from "./BotMarkdown";
import { BotJobCard } from "./BotJobCard";
import { BotCardView, isConversationCard } from "./BotCard";
import { PageView } from "./PageView";
import { isLiveJob, isNaturalSteer, jobStatusLine, parseSteerCommand } from "../botJob";
import { ComputerLogsPanel } from "./ComputerLogsPanel";
import { ComputerRoutinesPanel } from "./ComputerRoutinesPanel";
import { ComputerSettingsPanel } from "./ComputerSettingsPanel";
import { DocPreviewCard } from "./DocPreviewCard";
import { MuseCanvasPanel } from "./MuseCanvasPanel";
import { UserMemoryPanel } from "./UserMemoryPanel";
import { isDesktop, toggleOrbWindow } from "../desktop";
import { VoiceController, type VoicePhase } from "../voice";
import { classifySpokenTurn, formatVoiceStateLine, matchWakeWord } from "../voiceRouting";
import { applyComputerStreamEvent, subscribeComputerStream } from "../computerStream";
import { ProviderLogo } from "../providers/logos";
import { toast } from "../overlay";
import { invalidateComputerSessions, refreshProvider, useProviders, useSettings } from "../query";
import { offeredModel, startingChoice, suggestLineup } from "../rolechoice";
import { navigate } from "../router";
import { useNarrow } from "../shell/useNarrow";
import { botSubagentRoute } from "../run/Flow";
import { SemanticLink } from "./SemanticLink";
import { Switch } from "../ui";

const QUICK_APPS = [
  { id: "cursor", label: "Cursor" },
  { id: "code", label: "VS Code" },
  { id: "google-chrome", label: "Chrome" },
  { id: "firefox", label: "Firefox" },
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

const reasoningHintsCache = new WeakMap<ComputerSession, string[]>();

function buildReasoningHints(turn: ComputerSession): string[] {
  const cached = reasoningHintsCache.get(turn);
  if (cached) return cached;
  const hints: string[] = [];
  const pushUnique = (text: string) => {
    const clean = text.trim();
    if (clean && hints[hints.length - 1] !== clean) {
      hints.push(clean);
    }
  };
  for (const m of turn.job?.milestones ?? []) {
    if (m.text?.trim()) pushUnique(m.text.trim());
  }
  for (const st of turn.steps ?? []) {
    const h = humanizeActivityHint(st.tool || "", st.summary || "");
    if (h) pushUnique(h);
  }
  if (hints.length === 0) {
    const main = turn.agents?.find((a) => a.id === "main") ?? turn.agents?.[0];
    for (const raw of main?.activity ?? []) {
      const line = raw.trim();
      if (!line || line.startsWith("Result:") || line.startsWith("Starting Computer Team")) continue;
      const h = humanizeActivityHint(line, line);
      if (h) pushUnique(h);
    }
  }
  reasoningHintsCache.set(turn, hints);
  return hints;
}

function handoffChoices(handoff: NonNullable<ComputerSession["handoff"]>): string[] {
  if (handoff.category === "secret") return [];
  if (handoff.options && handoff.options.length > 0) return handoff.options;
  return handoff.category === "confirmation" || handoff.category === "confirm_target" ? ["Yes", "No"] : [];
}

function handoffSubmitLabel(turn: ComputerSession, submitting: boolean): string {
  if (submitting) return "Sending…";
  if (turn.handoff?.category === "secret") return "Save Secret";
  if (turn.handoff?.category === "blocked") return "Return control to bot";
  return turn.verification?.verified === false ? "Check again" : "Done";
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
  const [sendingPrompt, setSendingPrompt] = useState<string | null>(null);
  const [pendingAside, setPendingAside] = useState<{ sessionId: string; question: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selectedProvider, setSelectedProvider] = useState("");
  const [selectedModel, setSelectedModel] = useState("");
  const userPicked = useRef(false);
  const [providerStatuses, setProviderStatuses] = useState<ProviderStatus[]>([]);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [turns, setTurns] = useState<ComputerSession[]>([]);
  const [expandedSteps, setExpandedSteps] = useState<Record<string, boolean>>({});
  const [copiedTurnId, setCopiedTurnId] = useState<string | null>(null);
  const [handoffNotes, setHandoffNotes] = useState<Record<string, string>>({});
  const [handoffError, setHandoffError] = useState<{ key: string; message: string } | null>(null);
  const [resuming, setResuming] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const narrow = useNarrow();
  const restoreToolsFocus = useRef(false);
  const openedByPreview = useRef(false);
  const toolsButton = useRef<HTMLButtonElement>(null);
  const toolPicker = useRef<HTMLSelectElement>(null);
  const closeTools = () => {
    restoreToolsFocus.current = true;
    setDrawerOpen(false);
  };
  useEffect(() => {
    if (drawerOpen) {
      if (!openedByPreview.current) toolPicker.current?.focus();
      openedByPreview.current = false;
    } else if (restoreToolsFocus.current) {
      restoreToolsFocus.current = false;
      toolsButton.current?.focus();
    }
  }, [drawerOpen]);
  const [drawerTab, setDrawerTab] = useState<
    "screen" | "canvas" | "pages" | "tasks" | "memory" | "routines" | "settings" | "logs" | "subagent"
  >("canvas");
  const [inspectedAgent, setInspectedAgent] = useState<{ sessionId: string; agentId: string } | null>(null);
  const [botCards, setBotCards] = useState<BotCard[]>([]);
  const [botPages, setBotPages] = useState<BotPage[]>([]);
  const [botTasks, setBotTasks] = useState<BotTask[]>([]);
  const [watchRuns, setWatchRuns] = useState<WatchRun[]>([]);
  const [openPage, setOpenPage] = useState<BotPage | null>(null);
  const reader = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (openPage) reader.current?.scrollIntoView({ block: "start" });
  }, [openPage]);
  const [notedLines, setNotedLines] = useState<string[]>([]);
  const [cardBusy, setCardBusy] = useState(false);
  const lastReadbackAtRef = useRef<number | null>(null);
  const lastDraftEditedRef = useRef(false);
  const [activeRoutineCount, setActiveRoutineCount] = useState(0);
  const [compSettings, setCompSettings] = useState<ComputerSettings | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [savedFrame, setSavedFrame] = useState<typeof screen>(null);
  const previewFrame = savedFrame ?? screen;
  const inspectFrame = (frame: NonNullable<typeof screen>) => {
    setSavedFrame(frame);
    setFullscreen(true);
  };
  const [screenZoom, setScreenZoom] = useState(false);
  const [tapControl, setTapControl] = useState(false);
  const [screenError, setScreenError] = useState("");
  const exitPreview = useRef<HTMLButtonElement>(null);
  const fullscreenRef = useRef<HTMLDivElement>(null);
  const [attachedDocs, setAttachedDocs] = useState<DocArtifact[]>([]);
  const [uploadingFile, setUploadingFile] = useState(false);
  const [bots, setBots] = useState<Bot[]>([]);
  const [botsState, setBotsState] = useState<"loading" | "ready" | "error">("loading");
  const [botsReloading, setBotsReloading] = useState(false);
  const [botAvatars, setBotAvatars] = useState<AvatarPreset[]>([]);
  const [botColorPresets, setBotColorPresets] = useState<ColorThemePreset[]>([]);
  const [botCaps, setBotCaps] = useState<BotCapabilityMeta[]>([]);
  const [skillsList, setSkillsList] = useState<Skill[]>([]);
  const [selectedBotId, setSelectedBotId] = useState(initialBotId);
  const [editorSection, setEditorSection] = useState<"general" | "welcome" | null>(null);
  const [editingBot, setEditingBot] = useState<Bot | null>(null);
  const [voiceModeOn, setVoiceModeOn] = useState(false);
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [voiceAudioLevel, setVoiceAudioLevel] = useState(0);
  const [voiceCloudFallback, setVoiceCloudFallback] = useState(false);
  const [interimSpeech, setInterimSpeech] = useState("");
  const voiceModeOnRef = useRef(false);
  const voicePhaseRef = useRef<VoicePhase>("idle");
  const prevVoicePhaseRef = useRef<VoicePhase>("idle");
  const activeSessionRunningRef = useRef(false);
  const lastAudioLevelAtRef = useRef(0);
  const lastTurnWasVoiceRef = useRef(false);
  voiceModeOnRef.current = voiceModeOn;
  voicePhaseRef.current = voicePhase;
  const [acIdx, setAcIdx] = useState(0);
  const [acDismissed, setAcDismissed] = useState(false);
  const historyCursorRef = useRef<number | null>(null);
  const voiceRef = useRef<VoiceController | null>(null);
  const lastSpokenSessionRef = useRef<string | null>(null);
  const spokenEventsRef = useRef<Set<string>>(new Set());
  const pendingCancelConfirmRef = useRef(false);
  const lastMilestoneSpokenAtRef = useRef(0);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const turnsCacheRef = useRef<Map<string, ComputerSession[]>>(new Map());
  const initialLoaded = useRef(false);
  const openedLink = useRef(false);
  const linkedTurn = useRef<HTMLDivElement>(null);
  const [sessionId] = useState(() => new URLSearchParams(window.location.search).get("session"));
  const [missingSession, setMissingSession] = useState(false);
  const messagesEndRef = useRef<HTMLDivElement | null>(null);
  const nearBottomRef = useRef(true);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const textareaExpandedRef = useRef(false);

  useEffect(() => {
    if (initialBotId !== selectedBotId) {
      nearBottomRef.current = true;
      setSelectedBotId(initialBotId);
      setMissingSession(false);
      setHandoffError(null);
      setError(null);
      const nextBot = bots.find((b) => b.id === initialBotId);
      if (nextBot) {
        if (!nextBot.capabilities.includes("computer") && drawerOpen && drawerTab === "screen") {
          setDrawerOpen(false);
          setDrawerTab("canvas");
        }
        if (drawerTab === "subagent") {
          setInspectedAgent(null);
          setDrawerTab(nextBot.capabilities.includes("computer") ? "screen" : "canvas");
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
  const drawerOpenRef = useRef(drawerOpen);
  drawerOpenRef.current = drawerOpen;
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
          r.cards.filter(isConversationCard),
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
    userPicked.current = false;
    setOpenPage(null);
    setNotedLines([]);
    loadBotWork(currentBotId);
    if (initialPageId) {
      void api.botPage(currentBotId, initialPageId).then(
        (res) => {
          if (currentBotIdRef.current === currentBotId) setOpenPage(res.page);
        },
        () => {
          if (currentBotIdRef.current === currentBotId) setError("Couldn’t open the linked page.");
        },
      );
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [currentBotId, initialPageId]);
  const visibleTurns = useMemo(
    () => turns.filter((t) => (t.bot_id || "taskmaster-pa") === currentBotId),
    [turns, currentBotId],
  );
  const latestTurn = visibleTurns.at(-1);
  // Only one live subscription, even when reviewing a previous request.
  const linkedLive = sessionId && visibleTurns.find(t => t.id === sessionId && isLiveJob(t));
  const activeSession = linkedLive || latestTurn || null;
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

  const activeBot = useMemo(
    () => bots.find((b) => b.id === selectedBotId) ?? bots.find((b) => b.id === "taskmaster-pa") ?? null,
    [bots, selectedBotId],
  );
  const turnModel3d = (activeBot?.model_3d || (currentBotId === "taskmaster-pa" ? "chad" : "lumi")) as BotModel3D;
  const turnColors = useMemo(
    () => ({
      ...(activeBot?.colors ?? DEFAULT_MODEL_COLORS[turnModel3d] ?? DEFAULT_MODEL_COLORS.chad),
      bg: "transparent",
    }),
    [activeBot?.colors, turnModel3d],
  );
  const reasoningHintsByTurn = useMemo(() => {
    const map = new Map<string, string[]>();
    for (const turn of visibleTurns) {
      const isLive = isLiveJob(turn);
      const showProgress = isLive && !turn.is_inline && (turn.id === activeSession?.id || turn.status === "paused");
      if (!showProgress) {
        map.set(turn.id, buildReasoningHints(turn));
      }
    }
    return map;
  }, [visibleTurns, activeSession?.id]);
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

  const loadBots = (retry = false) => {
    if (retry) setBotsReloading(true);
    void api.bots().then((res) => {
      setBots(res.bots);
      setBotAvatars(res.avatars);
      setBotColorPresets(res.color_presets ?? []);
      setBotCaps(res.capabilities);
      setBotsState("ready");
      setBotsReloading(false);
    }, () => {
      setBotsState((cur) => (cur === "ready" ? "ready" : "error"));
      setBotsReloading(false);
    });
  };

  const openBotChat = async (botId: string, list: ComputerSessionSummary[]) => {
    const t = groupThreads(list).find((x) => x.botId === botId);
    if (t) {
      await openThread(t);
    } else {
      setTurns([]);
      setScreen(null);
      setMissingSession(false);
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
    setMissingSession(false);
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

  const openLatestChat = () => {
    setMissingSession(false);
    const params = new URLSearchParams(window.location.search);
    params.delete("session");
    params.set("bot", params.get("bot") || currentBotId);
    navigate(`/bots?${params}`, true);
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
      const wake = compSettings?.voice_wake_word?.trim() ?? "";
      const stripped = wake ? matchWakeWord(clean, wake) : null;
      const toInsert = stripped !== null ? stripped : clean;
      if (toInsert) {
        setDraft((prev) => (prev.trim() ? `${prev.trim()} ${toInsert}` : toInsert));
        textareaRef.current?.focus();
      }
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
          reviewed_payload: activeOpenDraft.payload,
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
      lastTurnWasVoiceRef.current = true;
      speakShort("On it.");
    }
    void sendPrompt(route.payload);
  };

  const handleVoiceTranscriptRef = useRef(handleVoiceTranscript);
  handleVoiceTranscriptRef.current = handleVoiceTranscript;
  activeSessionRunningRef.current = activeSession?.status === "running";

  useEffect(() => {
    const vc = new VoiceController({
      onPhase: (next) => {
        const prev = prevVoicePhaseRef.current;
        prevVoicePhaseRef.current = next;
        setVoicePhase(next);
        if (next === "idle" && prev === "speaking" && voiceModeOnRef.current) {
          window.setTimeout(() => {
            if (voiceModeOnRef.current && voicePhaseRef.current === "idle") {
              void voiceRef.current?.startListening({ autoVad: true });
            }
          }, 360);
        }
      },
      onLevel: (lvl) => {
        const now = performance.now();
        if (lvl === 0 || now - lastAudioLevelAtRef.current >= 65) {
          lastAudioLevelAtRef.current = now;
          setVoiceAudioLevel(lvl);
        }
      },
      onInterim: setInterimSpeech,
      onFallbackChange: setVoiceCloudFallback,
      onTranscript: (text, meta) => {
        setInterimSpeech("");
        void handleVoiceTranscriptRef.current(text, meta);
      },
      onError: (msg) => toast("Voice input", msg),
    });
    vc.setVadEndpointMs(compSettings?.voice_endpoint_ms && compSettings.voice_endpoint_ms >= 500 ? compSettings.voice_endpoint_ms : 1300);
    voiceRef.current = vc;
    return () => vc.dispose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [compSettings?.voice_endpoint_ms]);

  useEffect(() => {
    let lastEscAt = 0;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape" || fullscreen) return;
      const now = Date.now();
      const target = e.target instanceof HTMLElement ? e.target : null;
      const editable = Boolean(target && (
        target.isContentEditable || target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT"
      ));
      const isDoubleEsc = now - lastEscAt <= 450;
      lastEscAt = isDoubleEsc ? 0 : now;
      if (isDoubleEsc && !editable && activeSession && isLiveJob(activeSession)) {
        e.preventDefault();
        setVoiceModeOn(false);
        setInterimSpeech("");
        setVoiceAudioLevel(0);
        voiceRef.current?.stopSpeaking();
        void voiceRef.current?.abortListening();
        void api.cancelComputerSession(activeSession.id).then(() => {
          setTurns((prev) => prev.map((t) => (t.id === activeSession.id ? { ...t, status: "cancelled" } : t)));
          toast("Stopped (Esc × 2)", "Bot task cancelled immediately");
          loadSessions();
        }, () => {});
        return;
      }
      if (voiceModeOn || voicePhase !== "idle") {
        e.preventDefault();
        setVoiceModeOn(false);
        setInterimSpeech("");
        setVoiceAudioLevel(0);
        voiceRef.current?.stopSpeaking();
        void voiceRef.current?.abortListening();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [voiceModeOn, voicePhase, fullscreen, activeSession?.id, activeSession?.status]);

  useEffect(() => {
    if (!activeSession || !isLiveJob(activeSession)) {
      return;
    }
    const id = activeSession.id;
    const shouldSpeak = voiceModeOn || Boolean(activeBot?.auto_speak) || lastTurnWasVoiceRef.current;
    const speakOnceForEvent = (key: string, message: string) => {
      if (!shouldSpeak) return;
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
        shouldSpeak &&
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
    let streamRaf: number | null = null;
    const pendingEvents: Array<{ eventName: string; data: Record<string, unknown> }> = [];
    const flushStreamBatch = () => {
      streamRaf = null;
      if (pendingEvents.length === 0) return;
      const batch = pendingEvents.splice(0, pendingEvents.length);
      setTurns((prev) =>
        prev.map((t) => {
          if (t.id !== id) return t;
          let cur = t;
          for (const item of batch) {
            cur = applyComputerStreamEvent(cur, item.eventName, item.data).next;
          }
          return cur;
        }),
      );
    };
    if (activeSession.status === "running") {
      closeStream = subscribeComputerStream(id, {
        onSnapshot: (snap) => {
          pendingEvents.length = 0;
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
          pendingEvents.push({ eventName, data });
          if (streamRaf === null) {
            streamRaf = window.requestAnimationFrame(flushStreamBatch);
          }
          if (effCard && isConversationCard(effCard)) {
            setBotCards((prev) => [...prev.filter((x) => x.id !== effCard.id), effCard]);
            if (effCard.kind === "draft" && shouldSpeak) {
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
            if (!drawerOpenRef.current) openedByPreview.current = true;
            setDrawerOpen(true);
            setDrawerTab("canvas");
          }
          if (needsRefresh) {
            void api.getComputerSession(id).then((full) => {
              pendingEvents.length = 0;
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
      if (document.hidden) return;
      void api.getComputerSession(id).then((next) => {
        setTurns((prev) => {
          const cur = prev.find((t) => t.id === next.id);
          if (
            cur &&
            cur.status === next.status &&
            cur.steps.length === next.steps.length &&
            (cur.stream_text?.length ?? 0) === (next.stream_text?.length ?? 0) &&
            (cur.stream_thought?.length ?? 0) === (next.stream_thought?.length ?? 0) &&
            cur.verification?.note === next.verification?.note &&
            cur.handoff?.id === next.handoff?.id &&
            cur.final_reply === next.final_reply
          ) {
            return prev;
          }
          return prev.map((t) => (t.id === next.id ? next : t));
        });
        if (next.latest_screen && !(isVirtual && liveFeed)) {
          setScreen(next.latest_screen);
        }
        if (next.status !== "running" && next.status !== "needs_human") {
          loadSessions();
        }
      }, () => {});
    }, closeStream ? 15000 : 3000);
    return () => {
      closeStream?.();
      if (streamRaf !== null) window.cancelAnimationFrame(streamRaf);
      window.clearInterval(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeSession?.id, activeSession?.status, isVirtual, liveFeed, voiceModeOn, activeBot?.auto_speak, activeBot?.voice, activeBot?.id]);

  const lastMonitorHash = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!fullscreen) return;
    const previous = document.activeElement;
    exitPreview.current?.focus();
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setFullscreen(false);
      if (e.key === "Tab") {
        const root = fullscreenRef.current;
        if (!root) return;
        const focusables = Array.from(root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
        )).filter((el) => el.getClientRects().length > 0 && !el.hasAttribute("hidden"));
        if (focusables.length === 0) return;
        const first = focusables[0]!;
        const last = focusables[focusables.length - 1]!;
        const active = document.activeElement;
        if (e.shiftKey && (active === first || !root.contains(active))) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && (active === last || !root.contains(active))) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      setSavedFrame(null);
      setScreenZoom(false);
      setTapControl(false);
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, [fullscreen]);

  useEffect(() => {
    const viewingScreen = !savedFrame && (fullscreen || (drawerOpen && drawerTab === "screen"));
    if (!isVirtual || !viewingScreen || !liveFeed || !showDesktopChrome) return;
    let disposed = false;
    lastMonitorHash.current = undefined;
    let busy = false;
    const intervalMs = inSandbox ? 900 : 2000;
    const tick = () => {
      if (busy || document.hidden) return;
      busy = true;
      void api
        .computerScreen({ compact: true, since_hash: lastMonitorHash.current })
        .then((res) => {
          if (disposed) return;
          setScreenError("");
          if (res.hash) lastMonitorHash.current = res.hash;
          if (!res.unchanged && res.data) {
            setScreen({ mime: res.mime, data: res.data, info: res.info });
          } else if (res.info) {
            setScreen((prev) => (prev ? { ...prev, info: res.info } : prev));
          }
        }, () => {
          if (!disposed) setScreenError("Live view interrupted. Retrying…");
        })
        .finally(() => {
          busy = false;
        });
    };
    tick();
    const timer = window.setInterval(tick, intervalMs);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [isVirtual, drawerOpen, drawerTab, fullscreen, liveFeed, showDesktopChrome, inSandbox, currentBotId, savedFrame]);

  useEffect(() => {
    if (visibleTurns.length > 0) {
      turnsCacheRef.current.set(currentBotId, visibleTurns);
    }
  }, [currentBotId, visibleTurns]);

  const latestStepCount = activeSession?.steps?.length ?? 0;
  const latestActivityCount = activeSession?.agents?.[0]?.activity?.length ?? 0;
  useEffect(() => {
    if (openPage) return;
    if (linkedTurn.current && sessionId !== latestTurn?.id) {
      if (!openedLink.current) linkedTurn.current.scrollIntoView({ block: "start" });
      openedLink.current = true;
      return;
    }
    if (!nearBottomRef.current) return;
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [visibleTurns.length, latestStepCount, latestActivityCount, activeSession?.status, activeSession?.id, latestTurn?.id, sessionId, openPage]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    if (!draft) {
      if (textareaExpandedRef.current) {
        el.style.height = "";
        textareaExpandedRef.current = false;
      }
      return;
    }
    if (!textareaExpandedRef.current && !draft.includes("\n")) {
      if (draft.length < 28 || el.scrollHeight <= el.clientHeight) {
        return;
      }
      const next = Math.min(el.scrollHeight, 160);
      el.style.height = `${next}px`;
      textareaExpandedRef.current = true;
      return;
    }
    el.style.height = "auto";
    const next = Math.min(el.scrollHeight, 160);
    el.style.height = `${next}px`;
    textareaExpandedRef.current = next > 44 || draft.includes("\n");
  }, [draft]);

  const clearActiveBotChat = async () => {
    await api.clearComputerSessions(currentBotId);
    setTurns((prev) => prev.filter((t) => (t.bot_id || "taskmaster-pa") !== currentBotId));
    setScreen(null);
    setOpenPage(null);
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
        openTool("screen");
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
    // The portal dialog is a system window; explain the non-obvious display and switch before it opens.
    toast(
      "Approve the Remote Desktop dialog",
      'Click your display card to select it, turn on "Allow Remote Interaction", then click Share.',
    );
    try {
      const res = await api.computerWaylandConnect();
      if (!res.connected) throw new Error("Wayland cursor was not enabled.");
      toast("Wayland cursor access granted", `${res.width}×${res.height}`);
      loadStatus();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message);
      toast("Wayland cursor not enabled", message);
    } finally {
      setConnectingWayland(false);
    }
  };

  const openTool = (tab: typeof drawerTab) => {
    setDrawerTab(tab);
    setDrawerOpen(true);
  };

  const capture = async (openDrawer = true) => {
    setCapturing(true);
    setScreenError("");
    setError(null);
    try {
      const shot = await api.computerScreen({ compact: true });
      if (shot.hash) lastMonitorHash.current = shot.hash;
      if (shot.data) setScreen({ mime: shot.mime, data: shot.data, info: shot.info });
      if (openDrawer) openTool("screen");
    } catch (err) {
      setScreenError("Couldn’t capture the screen. Check computer access and try again.");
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
    if (!showDesktopChrome) return;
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
    if (!prompt || launching || isRunning || resuming) return;
    if (activeSession?.status === "needs_human" && parentOverride === undefined) {
      const request = activeSession.handoff;
      if (!request?.id) {
        setError("This request changed. Refresh the conversation to continue.");
      } else if (request.category === "secret" || request.category === "blocked" || handoffChoices(request).length) {
        focusHandoff(activeSession.id);
      } else if (await resumeHandoff(activeSession, undefined, prompt)) {
        setDraft(current => current.trim() === prompt ? "" : current);
        loadSessions();
      }
      return;
    }
    nearBottomRef.current = true;
    setLaunching(true);
    setSendingPrompt(prompt);
    setDraft("");
    setError(null);
    try {
      const useBotDefaults = !userPicked.current && Boolean(activeBot?.harness?.trim());
      const harness = useBotDefaults
        ? activeBot?.harness?.trim() || undefined
        : selectedProvider || activeProvider?.id || undefined;
      const model = useBotDefaults
        ? activeBot?.model?.trim() || undefined
        : selectedModel || undefined;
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
      setDraft((cur) => cur || prompt);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSendingPrompt(null);
      setLaunching(false);
    }
  };

  const onComposerSubmit = (e: FormEvent) => {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!trimmed) return;
    if (executeSlashIfExact(trimmed)) return;
    if (activeSession?.status === "running") {
      const explicitSteer = parseSteerCommand(trimmed);
      if (explicitSteer) {
        setDraft("");
        void steerJob(explicitSteer);
      } else if (isNaturalSteer(trimmed)) {
        setDraft("");
        void steerJob(trimmed);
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
      openTool("canvas");
      return true;
    }
    if (cmd === "/memory") {
      setDraft("");
      openTool("memory");
      return true;
    }
    if (cmd === "/routines") {
      setDraft("");
      openTool("routines");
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

  const quitVoiceMode = () => {
    setVoiceModeOn(false);
    setInterimSpeech("");
    setVoiceAudioLevel(0);
    voiceRef.current?.stopSpeaking();
    void voiceRef.current?.abortListening();
  };

  const toggleVoiceMode = () => {
    if (voiceModeOn) {
      quitVoiceMode();
      return;
    }
    setVoiceModeOn(true);
    void voiceRef.current?.startListening({ autoVad: true });
  };

  type AutocompleteItem = { id: string; label: string; desc: string; insert: string; kind: "slash" | "mention" | "skill" };

  const autocompleteItems = useMemo<AutocompleteItem[]>(() => {
    if (acDismissed) return [];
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
  }, [draft, bots, attachedDocs, skillsList, acDismissed]);

  useEffect(() => {
    setAcIdx(0);
  }, [autocompleteItems.length]);

  const applyAutocomplete = (item: AutocompleteItem) => {
    setAcDismissed(false);
    if (item.kind === "slash") {
      if (!executeSlashIfExact(item.insert)) {
        setDraft(item.insert);
      }
      textareaRef.current?.focus();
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
        e.stopPropagation();
        setAcDismissed(true);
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

  const resumeHandoff = async (turn: ComputerSession, e?: FormEvent, replyOverride?: string) => {
    e?.preventDefault();
    const request = turn.handoff;
    if (!request?.id || resuming || launching) return;
    const key = `${turn.id}:${request.id}`;
    const noteText = replyOverride ?? handoffNotes[key]?.trim();
    if (request.category === "secret" && !noteText) return;
    setResuming(true);
    setHandoffError(null);
    setError(null);
    try {
      const next = await api.resumeComputerSession(
        turn.id,
        noteText || undefined,
        { handoff_id: request.id },
      );
      setTurns((prev) => prev.map((t) => (t.id === next.id ? next : t)));
      invalidateComputerSessions();
      setHandoffNotes(prev => {
        const notes = { ...prev };
        delete notes[key];
        return notes;
      });
      setHandoffError((cur) => (cur?.key === key ? null : cur));
      toast(request.category === "blocked" && !request.options?.length
        ? "Control returned to bot" : `Reply sent to ${activeBot?.name || "bot"}`);
      return true;
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        const current = await api.getComputerSession(turn.id).catch(() => null);
        if (current) {
          setTurns(prev => prev.map(t => t.id === turn.id && t.handoff?.id === request.id ? current : t));
          toast("Request changed", "Check the latest message before replying.");
        }
      }
      setHandoffError({ key, message: err instanceof Error ? err.message : String(err) });
    } finally {
      setResuming(false);
    }
  };

  /** Ask the running job a question. The worker keeps going; the chat side answers. */
  const askJob = async (question: string, checkpoint = false): Promise<string | null> => {
    if (!activeSession) return null;
    const sid = activeSession.id;
    if (!checkpoint) setDraft("");
    setPendingAside({ sessionId: sid, question });
    try {
      const res = await api.askComputerSession(sid, question, !checkpoint);
      setTurns((prev) =>
        prev.map((t) => {
          if (t.id !== sid) return t;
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
    } finally {
      setPendingAside((cur) => (cur?.sessionId === sid && cur?.question === question ? null : cur));
    }
  };

  /** Steer the running job: the instruction reaches the worker with its next step. */
  const steerJob = async (text: string, target = activeSession): Promise<boolean> => {
    if (!target) return false;
    try {
      const res = await api.steerComputerSession(target.id, text);
      toast(res.outcome === "resumed" ? "Sent, and it picked back up" : "Steer sent", text);
      const updated = await api.getComputerSession(target.id);
      setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
      return true;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return false;
    }
  };

  const stopSession = async (target = activeSession) => {
    if (!target) return;
    try {
      await api.cancelComputerSession(target.id);
      const updated = await api.getComputerSession(target.id);
      setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
      invalidateComputerSessions();
      loadSessions();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const focusHandoff = (turnId: string) => {
    const form = document.getElementById(`handoff-${turnId}`);
    form?.scrollIntoView({ block: "center" });
    form?.querySelector<HTMLElement>("input, button:not(:disabled)")?.focus({ preventScroll: true });
  };

  const handoffControls = (turn: ComputerSession) => {
    const request = turn.handoff;
    if (!request) return null;
    const choices = handoffChoices(request);
    const secret = request.category === "secret";
    const busy = launching || resuming || !request.id;
    if (choices.length) {
      return (
        <div className="comp-handoff-options">
          {choices.map(option => (
            <button key={option} type="button" className="small comp-handoff-opt"
              disabled={busy} onClick={() => void resumeHandoff(turn, undefined, option)}>
              {option}
            </button>
          ))}
        </div>
      );
    }
    const key = `${turn.id}:${request.id}`;
    const value = handoffNotes[key] ?? "";
    return (
      <div className="comp-handoff-row">
        {request.category !== "blocked" && (
          <input key={request.id} className="grow" type={secret ? "password" : "text"}
            autoComplete="off" aria-label={secret ? "Secret value" : "Reply or note"}
            placeholder={secret ? "Enter secret to save in the OS keychain" : "Reply or add a note…"}
            value={value} disabled={busy}
            onChange={event => {
              const next = event.target.value;
              setHandoffNotes(prev => ({ ...prev, [key]: next }));
            }} />
        )}
        <button type="submit" className="primary small" disabled={busy || (secret && !value.trim())}>
          <Play size={11} aria-hidden /> {handoffSubmitLabel(turn, resuming)}
        </button>
      </div>
    );
  };

  const cards = useMemo(() => activeBot ? welcomeCards(activeBot) : [], [activeBot]);
  const greeting = activeBot?.greeting?.trim();
  const tabCount = caps?.chrome_extension_tabs ?? 0;
  const chatSubtitle = caps?.chrome_extension_connected
    ? `Chrome connected · ${tabCount} ${tabCount === 1 ? "tab" : "tabs"}`
    : greeting ? null : activeBot?.tagline;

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
      {(voiceModeOn || voicePhase !== "idle") && (
        <div
          className={`comp-voice-dock is-${voicePhase}`}
          role="region"
          aria-label="Voice mode"
          data-testid="comp-voice-dock"
        >
          <button
            type="button"
            className={`comp-voice-dock-mic ${voicePhase === "listening" ? "is-live" : ""}`}
            onClick={toggleVoiceMic}
            title={
              voicePhase === "listening"
                ? "Stop & send"
                : voicePhase === "speaking"
                  ? "Interrupt & speak"
                  : "Speak now"
            }
            aria-label={voicePhase === "listening" ? "Stop listening" : voicePhase === "speaking" ? "Interrupt speech" : "Start speaking"}
          >
            {voicePhase === "speaking" ? (
              <Volume2 size={14} aria-hidden />
            ) : voicePhase === "listening" ? (
              <MicOff size={14} aria-hidden />
            ) : (
              <Mic size={14} aria-hidden />
            )}
          </button>
          <div className={`comp-voice-eq ${voicePhase === "listening" || voicePhase === "speaking" ? "is-live" : ""}`} aria-hidden>
            {[0.38, 0.72, 0.52, 0.96, 0.66, 1.0, 0.78, 0.9, 0.56, 0.82, 0.46, 0.62].map((w, i) => {
              const active = voicePhase === "listening" || voicePhase === "speaking";
              const scale = active
                ? Math.max(0.18, Math.min(1, 0.16 + voiceAudioLevel * 1.18 * w))
                : 0.18 + w * 0.08;
              return <span key={i} className="comp-voice-eq-bar" style={{ transform: `scaleY(${scale.toFixed(3)})` }} />;
            })}
          </div>
          <div className="comp-voice-dock-copy">
            <span className="comp-voice-dock-state">
              {voicePhase === "listening"
                ? voiceModeOn ? "Listening hands-free" : "Listening"
                : voicePhase === "processing"
                  ? "Transcribing…"
                  : voicePhase === "speaking"
                    ? "Speaking…"
                    : "Voice mode ready"}
            </span>
            {interimSpeech && <span className="comp-voice-dock-interim clip">{interimSpeech}</span>}
          </div>
          <button
            type="button"
            className="comp-voice-dock-quit"
            onClick={quitVoiceMode}
            title="Quit voice mode (Esc)"
            aria-label="Quit voice mode"
            data-testid="comp-voice-quit-btn"
          >
            <X size={14} aria-hidden />
            <span>Quit</span>
          </button>
        </div>
      )}
      {autocompleteItems.length > 0 && (
        <div
          className="comp-ac-menu"
          id="comp-ac-menu"
          role="listbox"
          aria-label="Suggestions"
          data-testid="comp-ac-menu"
        >
          {autocompleteItems.map((item, idx) => (
            <button
              key={item.id}
              id={`comp-ac-option-${idx}`}
              type="button"
              role="option"
              tabIndex={-1}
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
          setAcDismissed(false);
          setDraft(e.target.value);
        }}
        onKeyDown={onComposerKeyDown}
        aria-expanded={autocompleteItems.length > 0}
        aria-controls={autocompleteItems.length > 0 ? "comp-ac-menu" : undefined}
        aria-activedescendant={autocompleteItems.length > 0 ? `comp-ac-option-${acIdx}` : undefined}
        placeholder={
          attachedDocs.length > 0
            ? "Describe how to edit or reformat the attached file(s)…"
            : activeSession?.status === "running"
              ? "Ask for an update…"
              : "Message or type / for commands"
        }
        aria-label="Bot message"
        disabled={launching}
      />
      <div className="comp-composer-bar">
        {installedProviders.length > 0 && (
          <div className="chat-models">
            <SelectMenu
              ariaLabel="Provider"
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
              <>
                <span className="muted small" aria-hidden>/</span>
                <SelectMenu
                  ariaLabel="Model"
                  variant="pill"
                  value={selectedModel}
                  options={activeProvider.models.map((m) => ({
                    value: m.id,
                    label: m.name || m.id,
                    note: m.default ? "Default" : undefined,
                  }))}
                  onChange={(val) => setSelectedModel(val)}
                />
              </>
            )}
          </div>
        )}
        <div className="comp-composer-tools">
          <button
            type="button"
            className="comp-icon-btn"
            disabled={uploadingFile || launching}
            onClick={() => fileInputRef.current?.click()}
            title="Attach a document, spreadsheet, or presentation"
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
            aria-pressed={voiceModeOn}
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
          {activeSession?.status === "running" ? (
            <>
              {draft.trim() && (
                <>
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => {
                      const clean = draft.trim();
                      if (!clean) return;
                      setDraft("");
                      void steerJob(clean);
                    }}
                    title="Redirect the running task with this instruction"
                    aria-label="Steer the running job"
                    data-testid="comp-steer-btn"
                  >
                    Steer
                  </button>
                  <button
                    type="submit"
                    className="comp-send-btn"
                    title="Talk to the bot without stopping it (Enter)"
                    aria-label="Ask the running job"
                    data-testid="comp-ask-btn"
                  >
                    <ArrowUp size={15} />
                  </button>
                </>
              )}
              <button
                type="button"
                className="comp-send-btn is-stop"
                onClick={() => void stopSession()}
                title="Stop current computer task"
                aria-label="Stop current computer task"
              >
                <Square size={12} fill="currentColor" />
              </button>
            </>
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

  const desktopModeControl = showDesktopChrome ? (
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
  ) : null;

  const desktopSignInControl =
    showDesktopChrome && isVirtual && activeBotHasBrowserOrMeet ? (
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
    ) : null;

  const desktopWaylandControl = showDesktopChrome && caps?.wayland ? (
    <button
      type="button"
      className={`comp-head-pill ${caps.wayland_remote_connected ? "is-ready" : ""}`}
      disabled={!caps.enabled || connectingWayland}
      onClick={() => void connectWayland()}
      title={
        caps.wayland_remote_connected
          ? "Native GNOME Wayland RemoteDesktop cursor & keyboard control"
          : 'Grant Wayland cursor control. In the Remote Desktop dialog, click your display card, turn on "Allow Remote Interaction", and click Share.'
      }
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
  ) : null;

  const botsLoadFailed = botsState === "error" && bots.length === 0;
  const requestedBotMissing = botsState === "ready" && !bots.some((b) => b.id === selectedBotId);
  const activeHandoffKey = activeSession?.handoff ? `${activeSession.id}:${activeSession.handoff.id}` : null;

  if (botsLoadFailed || requestedBotMissing) {
    const taskmaster = bots.find((b) => b.id === "taskmaster-pa");
    return (
      <div className="comp-bot-page mode-bots" data-testid="bots-chat-page">
        <header className="comp-chat-head mode-bots">
          <div className="comp-head-left row gap">
            {onBackToBots && (
              <button
                type="button"
                className="comp-icon-btn"
                title="All Bots"
                aria-label="Back to bots"
                onClick={onBackToBots}
              >
                <ArrowLeft size={15} />
              </button>
            )}
            <span className="strong bot-chat-name clip">Bots</span>
          </div>
        </header>
        <div className="comp-hero-wrap">
          <div className="comp-hero bot-recovery" role="alert" data-testid="bot-recovery">
            <AlertCircle size={28} aria-hidden />
            <h1 className="comp-hero-title">
              {botsLoadFailed ? "Couldn’t load this bot" : "That bot isn’t here"}
            </h1>
            <p className="comp-hero-tagline">
              {botsLoadFailed
                ? "Taskmaster couldn’t read your bot list. Try again, then reopen the conversation."
                : "It may have been renamed or deleted. Open the directory to choose another bot."}
            </p>
            <div className="bot-recovery-actions">
              {botsLoadFailed && (
                <button type="button" className="primary" disabled={botsReloading} onClick={() => loadBots(true)}>
                  {botsReloading ? "Trying…" : "Try again"}
                </button>
              )}
              {onBackToBots && (
                <button type="button" className="ghost" onClick={onBackToBots}>Back to all bots</button>
              )}
              {requestedBotMissing && taskmaster && (
                <button
                  type="button"
                  className="ghost"
                  onClick={() => navigate("/bots?bot=taskmaster-pa", true)}
                >
                  Open Taskmaster
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div
      className={`comp-bot-page mode-bots ${inSandbox ? "comp-bot-live" : ""}`}
      data-testid="bots-chat-page"
    >
      <div className="comp-chat-main" inert={fullscreen || (narrow && drawerOpen)}>
        <header className="comp-chat-head mode-bots">
          <div className="comp-head-left row gap">
            {onBackToBots && (
              <button
                type="button"
                className="comp-icon-btn"
                title="All Bots"
                aria-label="Back to bots"
                onClick={onBackToBots}
              >
                <ArrowLeft size={15} />
              </button>
            )}
            <div className="bot-chat-identity">
              <BotAvatar
                avatar={activeBot?.avatar}
                model3d={(activeBot?.model_3d || (currentBotId === "taskmaster-pa" ? "chad" : "lumi")) as BotModel3D}
                colors={{
                  ...(activeBot?.colors ??
                    DEFAULT_MODEL_COLORS[(activeBot?.model_3d || (currentBotId === "taskmaster-pa" ? "chad" : "lumi")) as BotModel3D] ??
                    DEFAULT_MODEL_COLORS.chad),
                  bg: "transparent",
                }}
                name={activeBot?.name || "Taskmaster"}
                size={30}
                isMainPa={currentBotId === "taskmaster-pa"}
                interactive
                mood={
                  (voicePhase === "speaking" ||
                  (activeSession?.status === "running" && Boolean(activeSession.stream_text?.trim())) ||
                  Boolean(pendingAside)
                    ? "speaking"
                    : voicePhase === "listening"
                      ? "listening"
                      : activeSession?.status === "running"
                        ? "thinking"
                        : activeSession?.status === "needs_human"
                          ? "listening"
                          : activeSession?.status === "failed"
                            ? "error"
                            : activeSession?.status === "done"
                              ? "done"
                              : "idle") as BotMood
                }
                audioLevel={
                  voicePhase === "speaking" || voicePhase === "listening"
                    ? voiceAudioLevel
                    : activeSession?.status === "running" && Boolean(activeSession.stream_text?.trim())
                      ? 0.52
                      : 0
                }
              />
              <span className="strong bot-chat-name clip" data-testid="active-bot-name" title={activeBot?.name || "Taskmaster"}>
                {activeBot?.name || "Taskmaster"}
              </span>
            </div>
            {!narrow && inSandbox && activeSession?.is_inline && (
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

            {!narrow && desktopModeControl}
            {!narrow && desktopSignInControl}
            {!narrow && desktopWaylandControl}

            {showDesktopChrome && (
              <button
                className="comp-head-pill comp-head-screen"
                type="button"
                aria-label="View computer screen"
                onClick={() => {
                  setFullscreen(true);
                  if (!isVirtual || !liveFeed) void capture(false);
                }}
              >
                <Monitor size={16} aria-hidden />
                <span className="comp-head-pill-label">Screen</span>
              </button>
            )}
            <button
              type="button"
              ref={toolsButton}
              className={`comp-head-pill comp-head-tools ${drawerOpen ? "is-open" : ""}`}
              aria-label="Tools"
              aria-expanded={drawerOpen}
              aria-controls={drawerOpen ? "bot-tools" : undefined}
              onClick={() => setDrawerOpen(open => !open)}
            >
              <PanelRight size={16} aria-hidden />
              <span className="comp-head-pill-label">Tools</span>
            </button>
          </div>
        </header>

        {missingSession && sessionId && (
          <div role="alert" className="comp-inline-error small">
            <span className="grow">Couldn’t open this conversation.</span>
            <button type="button" onClick={() => void openSessionById(sessionId)}>Try again</button>
            <button type="button" onClick={openLatestChat}>Open latest chat</button>
          </div>
        )}
        {error && (
          <div className="comp-inline-error small" role="alert">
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
            <button
              type="button"
              className="comp-icon-btn"
              aria-label="Dismiss error"
              title="Dismiss"
              onClick={() => setError(null)}
            >
              <X size={13} aria-hidden />
            </button>
          </div>
        )}

        {visibleTurns.length === 0 && !sendingPrompt && !openPage ? (
          <div className="comp-hero-wrap">
            <div className="comp-hero">
              <div className="comp-hero-identity">
                <div
                  data-bot-hover-box
                  className={`bot-hero-stage is-${
                    voicePhase === "speaking"
                      ? "speaking"
                      : voicePhase === "listening"
                        ? "listening"
                        : "idle"
                  }`}
                >
                  <span
                    className="bot-hero-ring bot-hero-ring-outer"
                    aria-hidden
                    style={{ transform: `scale(${1 + voiceAudioLevel * 0.18})` }}
                  />
                  <span
                    className="bot-hero-ring bot-hero-ring-inner"
                    aria-hidden
                    style={{ transform: `scale(${1 + voiceAudioLevel * 0.1})` }}
                  />
                  <BotAvatar
                    avatar={activeBot?.avatar}
                    model3d={(activeBot?.model_3d || (currentBotId === "taskmaster-pa" ? "chad" : "lumi")) as BotModel3D}
                    colors={{
                      ...(activeBot?.colors ??
                        DEFAULT_MODEL_COLORS[(activeBot?.model_3d || (currentBotId === "taskmaster-pa" ? "chad" : "lumi")) as BotModel3D] ??
                        DEFAULT_MODEL_COLORS.chad),
                      bg: "transparent",
                    }}
                    name={activeBot?.name || "Taskmaster"}
                    size={80}
                    isMainPa={currentBotId === "taskmaster-pa"}
                    interactive
                    mood={
                      (voicePhase === "speaking"
                        ? "speaking"
                        : voicePhase === "listening"
                          ? "listening"
                          : "idle") as BotMood
                    }
                    audioLevel={voiceAudioLevel}
                  />
                </div>
                <h1 className="comp-hero-title">
                  {greeting || `Ask ${activeBot?.name || "Taskmaster"}`}
                </h1>
                {chatSubtitle && <p className="comp-hero-tagline">{chatSubtitle}</p>}
              </div>

              <div className="comp-hero-composer">{composerElement}</div>

              {activeBot && <div className="chat-welcome">
                <button className="edit-welcome" type="button" onClick={() => {
                  setEditingBot(activeBot);
                  setEditorSection("welcome");
                }}>
                  <Edit3 size={13} aria-hidden /> Edit prompts
                </button>
                <details className="chat-suggestions" open>
                  <summary>Suggested tasks <ChevronDown size={15} aria-hidden /></summary>
                  <div className="bot-starters" role="group" aria-label="Suggested tasks">
                    {cards.map(({ title, prompt: task, icon: Icon }, i) => (
                      <button
                        key={i}
                        type="button"
                        className="bot-starter-card"
                        onClick={() => {
                          setDraft(current => current ? current + "\n" + task : task);
                          textareaRef.current?.focus();
                        }}
                      >
                        <Icon size={18} className="starter-icon" aria-hidden />
                        <span className="bot-starter-text">
                          {title && <strong>{title}</strong>}
                          {task}
                        </span>
                        <CornerLeftUp size={15} className="bot-starter-arrow" aria-hidden />
                      </button>
                    ))}
                  </div>
                </details>
              </div>}
            </div>
          </div>
        ) : (
          <>
            <div
              className="comp-messages"
              role="log"
              aria-live="polite"
              onScroll={(e) => {
                const el = e.currentTarget;
                nearBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 120;
              }}
            >
              <div className="comp-messages-inner">
                {visibleTurns.map((turn, turnIndex) => {
                  const isLatestTurn = turnIndex === visibleTurns.length - 1;
                  const mainAgent = turn.agents.find((a) => a.id === "main") ?? turn.agents[0];
                  const specialists = turn.agents.filter((a) => a.id !== "main");
                  const stepsPref = expandedSteps[turn.id];
                  const isLive = isLiveJob(turn);
                  const showProgress = isLive && !turn.is_inline && (turn.id === activeSession?.id || turn.status === "paused");
                  // Stream updates × visible turns. The live timeline already has
                  // milestones, so skip scanning its steps for a hidden second list.
                  const reasoningHints = showProgress ? [] : (reasoningHintsByTurn.get(turn.id) ?? []);
                  const latestHint = showProgress ? undefined : reasoningHints[reasoningHints.length - 1]
                    ?? (mainAgent?.activity?.length
                      ? humanizeActivityHint("", mainAgent.activity[mainAgent.activity.length - 1] ?? "")
                      : undefined);
                  const hasThought = Boolean(turn.stream_thought?.trim());
                  const hasReasoningTrail = hasThought || reasoningHints.length > 0;
                  const isWorking = turn.status === "running";
                  const isTalking =
                    (isWorking && Boolean(turn.stream_text?.trim())) ||
                    pendingAside?.sessionId === turn.id ||
                    (turn.id === activeSession?.id && voicePhase === "speaking");
                  const stepsOpen = stepsPref !== undefined ? stepsPref : (isWorking && hasReasoningTrail);
                  const turnMood: BotMood = isTalking
                    ? "speaking"
                    : isWorking
                      ? "thinking"
                      : turn.status === "needs_human"
                        ? "listening"
                        : turn.status === "failed"
                          ? "error"
                          : "idle";
                  const asides = turn.job?.asides ?? [];
                  const isFailed = turn.status === "failed";
                  const isLimit = Boolean(turn.limit);
                  const handoffKey = turn.handoff ? `${turn.id}:${turn.handoff.id}` : null;
                  const t3Failure = isFailed && !isLimit && turn.error?.includes("T3 Code");
                  const goalFailed = isFailed && !isLimit && turn.verification?.verified === false &&
                    turn.error?.startsWith("Goal unverified.");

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
                              avatar={turn.bot_avatar || activeBot?.avatar}
                              model3d={turnModel3d}
                              colors={turnColors}
                              name={turn.bot_name || activeBot?.name || "Taskmaster"}
                              size={isWorking || isTalking ? 30 : 24}
                              isMainPa={(turn.bot_id || currentBotId) === "taskmaster-pa"}
                              interactive={isLatestTurn || isWorking || isTalking}
                              flat={!isLatestTurn && !isWorking && !isTalking}
                              mood={turnMood}
                              audioLevel={
                                turn.id === activeSession?.id && (voicePhase === "speaking" || voicePhase === "listening")
                                  ? Math.max(0.28, voiceAudioLevel)
                                  : isTalking
                                    ? 0.58
                                    : 0
                              }
                            />
                            <span className="comp-bot-author" title={turn.bot_name || activeBot?.name || "Taskmaster"}>
                              {turn.bot_name || "Taskmaster"}
                            </span>
                            {isWorking && turn.verification?.verified === false ? (
                              <span className="muted small">Verifying…</span>
                            ) : isTalking ? (
                              <span className="muted small" data-testid="comp-bot-talking">Talking…</span>
                            ) : isWorking && !showProgress ? (
                              <span className="muted small" data-testid="comp-bot-thinking-badge">Thinking…</span>
                            ) : null}
                            {isFailed && !turn.verification && (
                              <span className={`comp-status-tag comp-status-${turn.status}`}>failed</span>
                            )}
                          </div>

                          {isWorking && !showProgress && turn.id === activeSession?.id && (
                            <button
                              type="button"
                              className="job-progress-btn"
                              data-testid="comp-inline-progress-btn"
                              disabled={!!pendingAside}
                              onClick={() => void askJob("How is it going?", true)}
                            >
                              <Activity size={15} aria-hidden /> {pendingAside ? "Checking…" : "Check progress"}
                            </button>
                          )}
                          {showProgress && (
                            <BotJobCard
                              turn={turn}
                              onProgress={isWorking ? () => void askJob("How is it going?", true) : undefined}
                              onAnswer={turn.handoff ? () => focusHandoff(turn.id) : undefined}
                              checking={!!pendingAside}
                              onInspect={narrow ? inspectFrame : undefined}
                              onSteer={text => steerJob(text, turn)}
                              onStop={() => stopSession(turn)}
                              voiceStateLine={formatVoiceStateLine(voicePhase, voiceCloudFallback)}
                              onResume={async () => {
                                try {
                                  const next = await api.resumeComputerSession(turn.id);
                                  setTurns((prev) => prev.map((t) => (t.id === next.id ? next : t)));
                                } catch (err) {
                                  setError(err instanceof Error ? err.message : String(err));
                                }
                              }}
                              onSwitchProvider={() => navigate("/providers")}
                            />
                          )}

                          {(asides.length > 0 || (turn.job?.steers?.length ?? 0) > 0 || pendingAside?.sessionId === turn.id) && (
                            <div className="job-asides" data-testid="bot-job-asides">
                              {asides.map((a, index) => (
                                <div key={`${a.ts}-${index}`} className="job-aside">
                                  <span className="job-label">{a.question === "How is it going?" ? "Progress update" : "Quick answer"}</span>
                                  {a.question !== "How is it going?" && <div className="job-aside-q">{a.question}</div>}
                                  <div className="job-aside-a">{a.answer}</div>
                                </div>
                              ))}
                              {(turn.job?.steers ?? []).map((st, idx) => (
                                <div key={`steer-${st.ts}-${idx}`} className="job-aside">
                                  <span className="job-label">Guidance</span>
                                  <div className="job-aside-q">{st.text}</div>
                                  <div className="job-aside-a muted small">
                                    {st.state === "queued" ? "Queued for next step" : st.state}
                                  </div>
                                </div>
                              ))}
                              {pendingAside?.sessionId === turn.id && (
                                <div className="job-aside" data-testid="bot-job-aside-pending">
                                  <div className="job-aside-q">{pendingAside.question}</div>
                                  <div className="job-aside-a muted small">Replying…</div>
                                </div>
                              )}
                            </div>
                          )}


                          {!showProgress && (hasReasoningTrail || isWorking) && (
                            <details
                              className={`comp-reasoning-drop ${hasThought ? "comp-thought-stream" : ""} ${isWorking ? "is-live" : ""}`}
                              data-testid="comp-reasoning-trail"
                              open={stepsOpen}
                              onToggle={(e) => {
                                const isOpen = (e.currentTarget as HTMLDetailsElement).open;
                                setExpandedSteps((prev) =>
                                  prev[turn.id] === isOpen ? prev : { ...prev, [turn.id]: isOpen },
                                );
                              }}
                            >
                              <summary className="comp-reasoning-summary">
                                <ChevronRight size={13} className="comp-reasoning-chev" aria-hidden />
                                <span className="comp-reasoning-label">
                                  {isWorking
                                    ? hasThought
                                      ? "Thinking"
                                      : "Thinking…"
                                    : reasoningHints.length > 0
                                      ? `Reasoning · ${reasoningHints.length} ${reasoningHints.length === 1 ? "step" : "steps"}`
                                      : "Reasoning"}
                                </span>
                                {latestHint && (
                                  <span className="comp-reasoning-preview clip">{latestHint}</span>
                                )}
                              </summary>
                              <div className="comp-reasoning-box">
                                {hasThought && (
                                  <div className="comp-thought-body">
                                    {turn.stream_thought?.trim()}
                                    {isWorking && <span className="comp-stream-caret" aria-hidden />}
                                  </div>
                                )}
                                {reasoningHints.length > 0 && (
                                  <ul className="comp-trail-list">
                                    {reasoningHints.map((hint, idx) => (
                                      <li key={`${idx}-${hint}`}>{hint}</li>
                                    ))}
                                  </ul>
                                )}
                                {!hasThought && reasoningHints.length === 0 && isWorking && (
                                  <div className="comp-thinking-status muted small">
                                    Waiting for model response…
                                  </div>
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
                                  <SemanticLink
                                    kind="agent"
                                    label={sp.name}
                                    meta={sp.status === "working" || sp.status === "running" ? "running" : sp.status === "failed" ? "failed" : undefined}
                                    failed={sp.status === "failed"}
                                    to={botSubagentRoute(turn.id, sp.id)}
                                    className={`subagent-inline-link state-${sp.status === "failed" ? "failed" : sp.status === "working" || sp.status === "running" ? "working" : "done"}`}
                                    testId="bot-subagent-link"
                                    title={`Inspect ${sp.name} (${sp.role}) in side panel`}
                                    onClick={() => {
                                      setInspectedAgent({ sessionId: turn.id, agentId: sp.id });
                                      openTool("subagent");
                                    }}
                                  />
                                  <span className="muted small">· {sp.role}</span>
                                  {sp.report && (
                                    <span className="muted small clip">{sp.report.split("\n")[0]}</span>
                                  )}
                                </div>
                              ))}
                            </div>
                          )}

                          {turn.latest_screen && (!isLive || turn.is_inline) && (
                            <button
                              type="button"
                              className="comp-inline-shot"
                              onClick={() => {
                                if (turn.latest_screen) inspectFrame(turn.latest_screen);
                              }}
                              title="Inspect computer screen"
                            >
                              <img
                                src={`data:${turn.latest_screen.mime};base64,${turn.latest_screen.data}`}
                                alt="Captured desktop frame"
                              />
                              <span className="comp-inline-shot-cap mono small">
                                {turn.latest_screen.info} · View capture
                              </span>
                            </button>
                          )}

                          {turn.handoff && (
                            <form
                              id={`handoff-${turn.id}`}
                              className="comp-handoff-card"
                              onSubmit={(e) => void resumeHandoff(turn, e)}
                            >
                              <div className="row between">
                                <div className="row gap small">
                                  <Hand size={14} aria-hidden />
                                  <span className="strong">Waiting for you</span>
                                  <span className="mono small muted">
                                    · {turn.handoff.category}
                                  </span>
                                </div>
                                <span className="small muted">{turn.handoff.agent_name}</span>
                              </div>
                              <div className="strong small">{turn.handoff.reason}</div>
                              <p className="small muted">{turn.handoff.instructions}</p>
                              {handoffControls(turn)}
                              {handoffError?.key === handoffKey && (
                                <p className="comp-handoff-error" role="alert">{handoffError.message}</p>
                              )}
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

                          {turn.verification && !isLimit && !turn.handoff &&
                            (!turn.verification.verified || turn.verification.action_count > 0 ||
                              turn.verification.note !== "Completed without desktop mutations.") && (
                            <div className="goal-result" role="status" data-testid="goal-result">
                              {isWorking ? <Activity size={17} /> : turn.verification.verified
                                ? <CheckCircle2 size={17} /> : <ShieldAlert size={17} />}
                              <div>
                                <strong>{isWorking ? "Checking the outcome" : turn.verification.verified
                                  ? "Bot’s completion check" : "Goal not verified"}</strong>
                                <p>{turn.verification.note}</p>
                                {!isLive && turn.steps.length > 0 && <RunEvidence steps={turn.steps} />}
                                {goalFailed && !inSandbox && (
                                  <button type="button" className="btn small" onClick={() => {
                                    setDraft(current => current || `${turn.task}\nCheck the current state first and skip completed actions. `);
                                    textareaRef.current?.focus();
                                  }}>
                                    Continue with details
                                  </button>
                                )}
                              </div>
                            </div>
                          )}
                          {turn.final_reply && (
                            <div className="comp-bot-reply">
                              <BotMarkdown text={turn.final_reply} />
                            </div>
                          )}

                          {turn.task.startsWith("[SCHEDULED ") &&
                            turn.status === "done" && turn.verification?.verified !== false &&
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
                                    if (!navigator.clipboard?.writeText) {
                                      toast("Couldn’t copy response", "Clipboard is unavailable.");
                                      return;
                                    }
                                    void navigator.clipboard.writeText(turn.final_reply).then(() => {
                                      setCopiedTurnId(turn.id);
                                      window.setTimeout(() => {
                                        setCopiedTurnId((cur) => (cur === turn.id ? null : cur));
                                      }, 1600);
                                    }).catch(() => toast("Couldn’t copy response", "Clipboard is unavailable."));
                                  }}
                                >
                                  {copiedTurnId === turn.id ? <Check size={13} aria-hidden /> : <Copy size={13} aria-hidden />}
                                </button>
                              )}
                              {turn.status === "done" && (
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
                                  aria-describedby={`reply-info-${turn.id}`}
                                >
                                  <Info size={13} aria-hidden />
                                </button>
                                <div
                                  className="comp-info-pop"
                                  id={`reply-info-${turn.id}`}
                                  role="tooltip"
                                  data-testid="reply-info-pop"
                                >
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

                          {isFailed && !goalFailed && (turn.limit || turn.error) && (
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
                                  onClick={() => navigate(t3Failure ? "/connect#t3-code" : "/providers")}
                                >
                                  {t3Failure ? "T3 Code settings" : isLimit && turn.limit?.kind === "auth"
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
                {sendingPrompt && (
                  <div className="comp-turn is-sending" data-testid="bot-sending-turn">
                    <div className="comp-msg-user-row">
                      <div className="comp-msg-user">
                        <div className="comp-msg-user-text">{sendingPrompt}</div>
                      </div>
                    </div>
                  </div>
                )}
                {notedLines.length > 0 && (
                  <div className="bot-noted-stack" data-testid="bot-noted-list">
                    {notedLines.map((line, i) => (
                      <div key={i} className="bot-noted-row small muted row between gap">
                        <span>Noted: {line}</span>
                        <button
                          type="button"
                          className="ghost small"
                          onClick={() => openTool("memory")}
                        >
                          Edit
                        </button>
                      </div>
                    ))}
                  </div>
                )}
                {openPage && <div ref={reader}><PageView page={openPage} onClose={() => setOpenPage(null)} /></div>}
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
                          } catch {
                            toast("Couldn’t save this response. Try again.");
                            return false;
                          } finally {
                            setCardBusy(false);
                          }
                        }}
                        onSendDraft={async (card) => {
                          setCardBusy(true);
                          try {
                            await api.sendBotDraftCard(currentBotId, card.id, { via: "tap", reviewed_payload: card.payload });
                            toast("Sent");
                            loadBotWork(currentBotId);
                          } catch {
                            toast("Couldn’t confirm delivery. Check the conversation before trying again.");
                          } finally {
                            setCardBusy(false);
                          }
                        }}
                        onOpenConnectors={() => navigate("/connectors")}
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
          aria-label="Bot tools"
          inert={fullscreen}
          id="bot-tools"
          onKeyDown={event => {
            if (event.key === "Escape" && !event.defaultPrevented && !fullscreen) {
              event.stopPropagation();
              closeTools();
            }
          }}
        >
          <div className="comp-drawer-head">
            <div className="row gap small">
              <select
                ref={toolPicker}
                aria-label="Bot tool"
                value={drawerTab}
                onChange={event => setDrawerTab(event.target.value as typeof drawerTab)}
              >
                {activeBotHasComputer && <option value="screen">Screen</option>}
                <option value="canvas">Canvas{sessionCanvasPreviews.length ? ` (${sessionCanvasPreviews.length})` : ""}</option>
                <option value="pages">Pages{botPages.length ? ` (${botPages.length})` : ""}</option>
                <option value="tasks">Tasks{botTasks.length ? ` (${botTasks.length})` : ""}</option>
                <option value="memory">Memory</option>
                <option value="routines">Routines{activeRoutineCount ? ` (${activeRoutineCount})` : ""}</option>
                <option value="settings">Computer settings</option>
                <option value="logs">Diagnostic logs</option>
                {inspectedAgent && <option value="subagent">Subagent</option>}
              </select>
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
                onClick={closeTools}
                aria-label="Close drawer"
              >
                <X size={14} />
              </button>
            </div>
          </div>

          <div className="comp-drawer-body">
            {narrow && drawerTab === "screen" && showDesktopChrome && (desktopModeControl || desktopSignInControl || desktopWaylandControl) && (
              <div className="comp-drawer-section comp-drawer-desktop" data-testid="drawer-desktop-controls">
                <div className="small muted">Desktop mode</div>
                <div className="comp-drawer-desktop-row">
                  {desktopModeControl}
                  {desktopSignInControl}
                  {desktopWaylandControl}
                </div>
              </div>
            )}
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
                      onClick={() => { setOpenPage(pg); closeTools(); }}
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
                            onClick={() => {
                              void api.botPage(currentBotId, tk.result_ref!).then(
                                (r) => setOpenPage(r.page),
                                () => setError("Couldn’t open that saved page. Try again."),
                              );
                            }}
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
            ) : drawerTab === "subagent" && inspectedAgent ? (
              (() => {
                const sess = turns.find((t) => t.id === inspectedAgent.sessionId);
                const sp = (sess?.agents ?? []).find((item) => item.id === inspectedAgent.agentId);
                if (!sp) {
                  return <div className="comp-drawer-placeholder small muted">Subagent record is not loaded in this session.</div>;
                }
                const fullHref = botSubagentRoute(inspectedAgent.sessionId, sp.id);
                const excerpt = (sp.report ?? "").trim();
                return (
                  <div className="sub-inspector" data-testid="bot-subagent-inspector">
                    <div className="sub-inspector-head">
                      <div className="sub-inspector-title-wrap">
                        <strong>{sp.name}</strong>
                        <div className="sub-inspector-meta small muted">
                          <span>{sp.role}</span>
                          <span aria-hidden="true">·</span>
                          <span>{sp.status}</span>
                          <span aria-hidden="true">·</span>
                          <span data-testid="subagent-readonly-label">Read-only (provider-native)</span>
                        </div>
                      </div>
                      <SemanticLink kind="agent" label="Open full view" to={fullHref} testId="subagent-open-full" />
                    </div>
                    <div className="sub-inspector-actions-bar">
                      <button
                        type="button"
                        className="ghost small"
                        data-testid="subagent-use-result"
                        onClick={() => {
                          const refLine = excerpt
                            ? `[Subagent ${sp.name} (${sp.role})]\n${excerpt.slice(0, 800)}`
                            : `[Subagent ${sp.name} (${sp.role}) — ${fullHref}]`;
                          setDraft((prev) => (prev.trim() ? `${prev.trim()}\n\n${refLine}` : refLine));
                          toast("Attached to parent draft", sp.name, 2000);
                        }}
                      >
                        Use result in parent
                      </button>
                    </div>
                    <p className="muted small">
                      Provider-native bot specialists are read-only. Attach their output or send follow-ups in the parent chat.
                    </p>
                    <div className="sub-inspector-body">
                      {excerpt ? <BotMarkdown text={excerpt} /> : <p className="muted small">No output reported yet.</p>}
                    </div>
                  </div>
                );
              })()
            ) : drawerTab === "logs" ? (
              <ComputerLogsPanel
                refreshKey={
                  sessions.length * 1000 +
                  sessions.filter((s) => s.status !== "running").length
                }
              />
            ) : drawerTab === "routines" ? (
              <ComputerRoutinesPanel
                botId={currentBotId}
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
                        title={narrow ? "Tap to enlarge" : "Click to interact · double-click for full screen"}
                        decoding="sync"
                        draggable={false}
                        onClick={(e) => narrow ? setFullscreen(true) : void onScreenClick(e)}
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
                      {narrow ? "Tap to enlarge" : isVirtual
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
                  <details className="comp-drawer-section routine-options">
                    <summary>Desktop tools</summary>
                    <div className="stack small" style={{ gap: 6, marginTop: 8 }}>
                      <div className="row between gap">
                        <span className="muted">Dexter-1 motor</span>
                        <span className="row gap" style={{ alignItems: "center" }}>
                          <span className="mono">
                            {caps.dexter?.running
                              ? "running · Dexter-1-0.8B"
                              : caps.dexter?.installed
                                ? "ready · auto-starts"
                                : "not installed"}
                          </span>
                          {caps.dexter?.installed && (
                            <button
                              type="button"
                              className="ghost tiny"
                              onClick={async () => {
                                try {
                                  if (caps.dexter?.running) {
                                    await api.stopDexter();
                                  } else {
                                    await api.startDexter();
                                  }
                                  setCaps(await api.computerStatus());
                                } catch (e) {
                                  setError(e instanceof Error ? e.message : String(e));
                                }
                              }}
                            >
                              {caps.dexter.running ? "Stop" : "Start"}
                            </button>
                          )}
                        </span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Chrome extension</span>
                        <span className="mono">
                          {caps.chrome_extension_connected
                            ? caps.chrome_extension_paused
                              ? `paused · ${caps.chrome_extension_tabs ?? 0} tabs`
                              : `connected · ${caps.chrome_extension_tabs ?? 0} tabs`
                            : "not connected"}
                        </span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Screen capture</span>
                        <span className="mono">{caps.screenshot_backend ?? "not installed"}</span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Pointer</span>
                        <span className="mono">
                          {caps.pointer_backend ?? "not installed"}
                          {caps.pointer_backend === "wayland-portal"
                            ? caps.wayland_remote_connected
                              ? " · connected"
                              : " · grant needed"
                            : ""}
                        </span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Keyboard</span>
                        <span className="mono">{caps.keyboard_backend ?? "not installed"}</span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Windows</span>
                        <span className="mono">{caps.window_backend ?? "not installed"}</span>
                      </div>
                      <div className="row between gap">
                        <span className="muted">Clipboard</span>
                        <span className="mono">{caps.clipboard_backend ?? "not installed"}</span>
                      </div>
                      {caps.install_hint && (
                        <div className="row between gap wrap" style={{ paddingTop: 4 }}>
                          <span className="muted">Install missing desktop tools</span>
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() => copyInstallCmd(caps.install_hint!)}
                          >
                            Copy install command
                          </button>
                        </div>
                      )}
                    </div>
                  </details>
                )}
              </>
            )}
            {(activeBot || visibleTurns.length > 0) && (
              <div className="comp-drawer-section comp-drawer-chat-actions">
                <div className="small muted">Chat</div>
                <div className="comp-drawer-desktop-row">
                  {activeBot && (
                    <button
                      type="button"
                      className="ghost small"
                      onClick={() => {
                        setEditingBot(activeBot);
                        setEditorSection("general");
                        closeTools();
                      }}
                    >
                      <Edit3 size={13} aria-hidden /> Customize bot
                    </button>
                  )}
                  {visibleTurns.length > 0 && (
                    <button
                      type="button"
                      className="ghost small"
                      disabled={inSandbox}
                      onClick={() => void clearActiveBotChat()}
                      data-testid="computer-clear-chat-btn"
                    >
                      <Trash2 size={13} aria-hidden /> Clear chat
                    </button>
                  )}
                </div>
              </div>
            )}
          </div>
        </aside>
      )}

      {fullscreen && (
        <div
          ref={fullscreenRef}
          className="comp-fullscreen-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={savedFrame ? "Captured computer screen" : isVirtual ? "Full screen virtual desktop" : "Full screen local desktop"}
          data-testid="computer-fullscreen-dialog"
        >
          <div className="comp-fullscreen-bar">
            <div className="row gap small">
              <Monitor size={14} aria-hidden />
              <span className="strong">
                {savedFrame ? "Captured screen" : isVirtual ? `Virtual Desktop (${caps?.virtual_desktop?.display ?? ":99"})` : "Desktop Screen"}
              </span>
              {previewFrame?.info && <span className="mono muted clip">{previewFrame.info}</span>}
            </div>
            <div className="row gap small">
              {!savedFrame && isVirtual && (
                <label className="comp-live-check small muted" title="Auto-refresh virtual screen">
                  <input
                    type="checkbox"
                    checked={liveFeed}
                    onChange={(e) => setLiveFeed(e.target.checked)}
                  />
                  <span>Live</span>
                </label>
              )}
              {!savedFrame && <button
                type="button"
                className="ghost small"
                disabled={!showDesktopChrome || capturing}
                onClick={() => void capture(false)}
              >
                <Camera size={12} /> {capturing ? "Capturing…" : "Capture"}
              </button>}
              <button
                type="button"
                className="small"
                ref={exitPreview}
                aria-label="Exit full screen"
                onClick={() => setFullscreen(false)}
              >
                <Minimize2 size={14} /> {narrow ? "Close" : "Exit full screen"}
              </button>
            </div>
          </div>

          {!savedFrame && screenError && <p className="screen-error" role="alert">{screenError}</p>}
          {narrow && previewFrame && (
            <div className="screen-view-options">
              <button type="button" aria-pressed={screenZoom} onClick={() => setScreenZoom(v => !v)}>
                {screenZoom ? "Fit screen" : "Zoom in"}
              </button>
              {!savedFrame && showDesktopChrome && <label className="comp-live-check">
                <input type="checkbox" checked={tapControl} onChange={e => setTapControl(e.target.checked)} />
                Tap to control
              </label>}
            </div>
          )}
          <div className={`comp-fullscreen-stage${narrow && screenZoom ? " is-zoomed" : ""}`}>
            {previewFrame ? (
              <img
                src={`data:${previewFrame.mime};base64,${previewFrame.data}`}
                alt={savedFrame ? "Saved desktop capture" : isVirtual ? "Full screen virtual desktop" : "Full screen local desktop"}
                title={savedFrame || (narrow && !tapControl) ? "View only" : "Click to interact"}
                decoding="sync"
                draggable={false}
                onClick={!savedFrame && showDesktopChrome && (!narrow || tapControl) ? (e) => void onScreenClick(e) : undefined}
              />
            ) : (
              !screenError && <div className="small muted">Waiting for screen capture…</div>
            )}
          </div>

          {!savedFrame && (isVirtual || activeSession?.handoff) && (
            <div className="comp-fullscreen-foot">
              {activeSession?.handoff && (
                <form className="comp-fullscreen-handoff" onSubmit={(e) => void resumeHandoff(activeSession, e)}>
                  <div className="row gap small">
                    <Hand size={13} aria-hidden />
                    <span className="strong">{activeSession.handoff.reason}</span>
                    <span className="muted">— {activeSession.handoff.instructions}</span>
                  </div>
                  {handoffControls(activeSession)}
                  {handoffError?.key === activeHandoffKey && (
                    <p className="comp-handoff-error" role="alert">{handoffError.message}</p>
                  )}
                </form>
              )}
              {isVirtual && showDesktopChrome && (!narrow || tapControl) && (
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
        open={editorSection !== null}
        focusWelcome={editorSection === "welcome"}
        bot={editingBot}
        avatars={botAvatars}
        colorPresets={botColorPresets}
        capabilities={botCaps}
        onClose={() => setEditorSection(null)}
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


// Mount tool rows only for an expanded, settled run (at most 80 retained steps).
function RunEvidence({ steps }: { steps: ComputerSession["steps"] }) {
  const [open, setOpen] = useState(false);
  return (
    <details className="run-evidence" onToggle={e => setOpen(e.currentTarget.open)}>
      <summary>Review tool activity ({steps.length})</summary>
      {open && <ol>
        {steps.map(step => {
          const time = new Date(step.ts * 1000);
          return (
            <li key={step.seq}>
              <time dateTime={time.toISOString()}>{time.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time>
              <span>{step.tool.replace(/^(?:mcp__)?taskmaster__?/, "").replaceAll("_", " ")}</span>
              <strong>{!step.ok ? "Failed" : step.result_received ? "Result received" : "No recorded result"}</strong>
            </li>
          );
        })}
      </ol>}
    </details>
  );
}
