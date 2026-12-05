import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import * as Popover from "@radix-ui/react-popover";
import {
  AlertCircle,
  AppWindow,
  ArrowUp,
  Bot as BotIcon,
  Camera,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Edit3,
  ExternalLink,
  FileText,
  Hand,
  Keyboard,
  Laptop,
  Maximize2,
  MessageSquare,
  Minimize2,
  Monitor,
  MousePointer2,
  PanelRight,
  Paperclip,
  Play,
  Plus,
  Power,
  RefreshCw,
  RotateCcw,
  Settings as SettingsIcon,
  ShieldAlert,
  Sparkles,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  api,
  type AvatarPreset,
  type Bot,
  type BotCapabilityMeta,
  type ColorThemePreset,
  type ComputerSession,
  type ComputerSessionSummary,
  type ComputerSettings,
  type DocArtifact,
  type ProviderStatus,
} from "../api";
import { SelectMenu } from "../components/SelectMenu";
import { BotAvatar } from "../components/BotAvatar";
import { BotEditorModal } from "../components/BotEditorModal";
import { BotMarkdown } from "../components/BotMarkdown";
import { ComputerLogsPanel } from "../components/ComputerLogsPanel";
import { ComputerRoutinesPanel } from "../components/ComputerRoutinesPanel";
import { ComputerSettingsPanel } from "../components/ComputerSettingsPanel";
import { DocPreviewCard } from "../components/DocPreviewCard";
import { ProviderLogo } from "../providers/logos";
import { toast } from "../overlay";
import { useProviders, useSettings } from "../query";
import { startingChoice, suggestLineup } from "../rolechoice";
import { navigate } from "../router";
import { Switch } from "../ui";

const QUICK_APPS = [
  { id: "cursor", label: "Cursor" },
  { id: "code", label: "VS Code" },
  { id: "google-chrome", label: "Chrome" },
  { id: "firefox", label: "Firefox" },
];

const QUICK_TASKS = [
  "Create a 6-slide presentation on how lo-fi beats help deep study with charts & tips",
  "Write an executive Word doc (.docx) summarizing our Q3 roadmap with a table",
  "Open Chrome and search YouTube for relaxing lo-fi beats",
  "Take a screenshot and list what windows are visible on my desktop",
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
  // Enforce ONE persistent continuous conversation per bot (`bot_id`), isolated cleanly.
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

export function Computer() {
  const settings = useSettings();
  const providers = useProviders();
  const [caps, setCaps] = useState<Awaited<ReturnType<typeof api.computerStatus>> | null>(null);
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
  const [handoffNote, setHandoffNote] = useState("");
  const [resuming, setResuming] = useState(false);
  const [chatsOpen, setChatsOpen] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [drawerTab, setDrawerTab] = useState<"screen" | "routines" | "settings" | "logs">("screen");
  const [activeRoutineCount, setActiveRoutineCount] = useState(0);
  const [compSettings, setCompSettings] = useState<ComputerSettings | null>(null);
  const [fullscreen, setFullscreen] = useState(false);
  const [attachedDocs, setAttachedDocs] = useState<DocArtifact[]>([]);
  const [uploadingFile, setUploadingFile] = useState(false);
  const [bots, setBots] = useState<Bot[]>([]);
  const [botAvatars, setBotAvatars] = useState<AvatarPreset[]>([]);
  const [botColorPresets, setBotColorPresets] = useState<ColorThemePreset[]>([]);
  const [botCaps, setBotCaps] = useState<BotCapabilityMeta[]>([]);
  const [selectedBotId, setSelectedBotId] = useState<string>(
    () => new URLSearchParams(window.location.search).get("bot")?.trim() || "taskmaster-pa",
  );
  const [botMenuOpen, setBotMenuOpen] = useState(false);
  const [botEditorOpen, setBotEditorOpen] = useState(false);
  const [editingBot, setEditingBot] = useState<Bot | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const initialLoaded = useRef(false);
  const messagesEndRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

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
  const visibleTurns = useMemo(
    () => turns.filter((t) => (t.bot_id || "taskmaster-pa") === currentBotId),
    [turns, currentBotId],
  );
  const activeSession = visibleTurns.length > 0 ? visibleTurns[visibleTurns.length - 1] : null;
  const inSandbox = activeSession?.status === "running" || activeSession?.status === "needs_human";
  const isVirtual = caps?.mode === "virtual" && Boolean(caps.virtual_desktop?.running);

  useEffect(() => {
    if (userPicked.current || installedProviders.length === 0) return;
    if (compSettings?.default_harness) {
      const dedicated = installedProviders.find((p) => p.id === compSettings.default_harness);
      if (dedicated) {
        setSelectedProvider(dedicated.id);
        setSelectedModel(
          compSettings.default_model ||
            dedicated.models.find((m) => m.default)?.id ||
            dedicated.models[0]?.id ||
            "",
        );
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
      const defModel =
        (initial?.harness === picked.id && initial.model) ||
        picked.models.find((m) => m.default)?.id ||
        picked.models[0]?.id ||
        "";
      setSelectedModel(defModel);
    }
  }, [installedProviders, settings.data, selectedProvider, statusById, compSettings]);

  const activeProvider = useMemo(
    () => installedProviders.find((p) => p.id === selectedProvider) ?? null,
    [installedProviders, selectedProvider],
  );

  const botById = useMemo(() => {
    const map = new Map<string, Bot>();
    for (const b of bots) map.set(b.id, b);
    return map;
  }, [bots]);

  const activeBot = useMemo(
    () => bots.find((b) => b.id === selectedBotId) ?? bots.find((b) => b.id === "taskmaster-pa") ?? null,
    [bots, selectedBotId],
  );
  const activeBotHasComputer = activeBot ? activeBot.capabilities.includes("computer") : true;
  const activeBotHasBrowserOrMeet = activeBot
    ? activeBot.capabilities.includes("computer") ||
      activeBot.capabilities.includes("browser") ||
      activeBot.capabilities.includes("meet")
    : true;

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

  const selectBot = (bot: Bot) => {
    setSelectedBotId(bot.id);
    setBotMenuOpen(false);
    if (!bot.capabilities.includes("computer") && drawerOpen && drawerTab === "screen") {
      setDrawerOpen(false);
    }
    if (bot.harness && installedProviders.some((p) => p.id === bot.harness)) {
      userPicked.current = true;
      setSelectedProvider(bot.harness);
      const p = installedProviders.find((x) => x.id === bot.harness);
      const modelId = bot.model || p?.models.find((m) => m.default)?.id || p?.models[0]?.id || "";
      setSelectedModel(modelId);
    }
    const q = new URLSearchParams(window.location.search);
    q.set("bot", bot.id);
    window.history.replaceState(null, "", `/computer?${q.toString()}`);
    void openBotChat(bot.id, sessions);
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

  const openThread = async (thread: ConversationThread) => {
    if (thread.botId && thread.botId !== selectedBotId) {
      setSelectedBotId(thread.botId);
    }
    setError(null);
    const ids = thread.turnIds.slice(-20);
    const loaded = await Promise.all(
      ids.map((id) => api.getComputerSession(id).catch(() => null)),
    );
    const valid = loaded.filter((x): x is ComputerSession => x !== null);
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
    const grouped = groupThreads(list);
    const found = grouped.find((t) => t.turnIds.includes(sessionId));
    if (found) {
      await openThread(found);
      return;
    }
    const single = await api.getComputerSession(sessionId).catch(() => null);
    if (single) {
      const botId = single.bot_id || "taskmaster-pa";
      setSelectedBotId(botId);
      setTurns([single]);
    }
  };

  useEffect(() => {
    loadStatus();
    loadSessions();
    loadBots();
    void api.setup().then((res) => setProviderStatuses(res.providers), () => {});
    void api.computerSettings().then(setCompSettings, () => {});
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
  }, []);

  // Refresh session list & routines periodically when scheduled routines are armed
  // so self-scheduled follow-ups appear live in the open thread.
  useEffect(() => {
    if (activeRoutineCount === 0 && !drawerOpen) return;
    const timer = window.setInterval(() => {
      void api.computerSessions().then((res) => {
        setSessions(res.sessions);
        const grouped = groupThreads(res.sessions);
        const cur = grouped.find((t) => t.botId === currentBotId);
        if (cur && cur.turnIds.length > visibleTurns.length) {
          void openThread(cur);
        }
      }, () => {});
    }, 10_000);
    return () => window.clearInterval(timer);
  }, [activeRoutineCount, drawerOpen, currentBotId, visibleTurns.length]);

  // Poll ONLY the active running/needs_human turn; update that turn in place.
  useEffect(() => {
    if (!activeSession || (activeSession.status !== "running" && activeSession.status !== "needs_human")) {
      return;
    }
    const id = activeSession.id;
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
    }, 1200);
    return () => window.clearInterval(timer);
  }, [activeSession?.id, activeSession?.status, isVirtual, liveFeed]);

  const lastMonitorHash = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") setFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen]);

  // Live silent virtual monitor stream (when drawer screen tab OR fullscreen is open;
  // compact downscaled JPEG with md5 frame-hash skip avoids redundant redraws & glitches).
  useEffect(() => {
    const viewingScreen = fullscreen || (drawerOpen && drawerTab === "screen");
    if (!isVirtual || !viewingScreen || !liveFeed || !caps?.enabled) return;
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
  }, [isVirtual, drawerOpen, drawerTab, fullscreen, liveFeed, caps?.enabled, inSandbox]);

  // Smooth auto-scroll when visible turns or latest steps grow.
  const latestStepCount = activeSession?.steps?.length ?? 0;
  const latestActivityCount = activeSession?.agents?.[0]?.activity?.length ?? 0;
  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [visibleTurns.length, latestStepCount, latestActivityCount, activeSession?.status]);

  // Auto-resize Grok-style composer textarea.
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
      if (next === "virtual" && !caps?.enabled) {
        await api.setComputerUse(true);
      }
      const updated = await api.setComputerMode(next);
      setCaps(updated);
      if (next === "virtual") {
        toggleDrawer(true);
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

  const toggleDrawer = (force?: boolean, tab?: "screen" | "routines" | "settings" | "logs") => {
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
      const shot = await api.computerScreen({ compact: isVirtual });
      if (shot.hash) lastMonitorHash.current = shot.hash;
      if (shot.data) setScreen({ mime: shot.mime, data: shot.data, info: shot.info });
      if (openDrawer) toggleDrawer(true);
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
      if (res.screen) setScreen(res.screen);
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
      setDraft("");
      setAttachedDocs([]);
      loadSessions();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  const onComposerSubmit = (e: FormEvent) => {
    e.preventDefault();
    void sendPrompt(draft);
  };

  const onComposerKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      if (draft.trim() && !launching && activeSession?.status !== "running") {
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

  const clearHistory = async () => {
    await api.clearComputerSessions();
    if (!inSandbox) {
      setTurns([]);
    }
    loadSessions();
    toast("Computer history cleared");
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
      toast("Reply sent to Computer");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setResuming(false);
    }
  };

  const stopSession = async () => {
    if (!activeSession) return;
    await api.cancelComputerSession(activeSession.id);
    const updated = await api.getComputerSession(activeSession.id);
    setTurns((prev) => prev.map((t) => (t.id === updated.id ? updated : t)));
    loadSessions();
  };

  const toggleStepsFor = (id: string) => {
    setExpandedSteps((prev) => ({ ...prev, [id]: !prev[id] }));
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
      <textarea
        ref={textareaRef}
        className="comp-composer-input"
        rows={1}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={onComposerKeyDown}
        placeholder={
          attachedDocs.length > 0
            ? "Describe how to edit or reformat the attached file(s)…"
            : visibleTurns.length > 0
              ? `Message ${activeBot?.name || "Taskmaster"}…`
              : activeBot && activeBot.id !== "taskmaster-pa"
                ? `Message ${activeBot.name} — ${activeBot.tagline}…`
                : "Ask Taskmaster (your PA) to handle docs, meetings, computer tasks, or code…"
        }
        aria-label="Computer message"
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
          {activeBotHasComputer && (
            <button
              type="button"
              className="comp-icon-btn"
              disabled={!caps?.enabled || capturing}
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

  return (
    <div
      className={`comp-bot-page ${inSandbox ? "comp-bot-live" : ""}`}
      data-testid="computer-page"
    >
      {/* Center Messaging Canvas (chat history opens as a header popup instead of a permanent sidebar) */}
      <div className="comp-chat-main">
        <header className="comp-chat-head">
          <div className="row gap">
            <Popover.Root open={chatsOpen} onOpenChange={setChatsOpen} modal={false}>
              <Popover.Trigger asChild>
                <button
                  type="button"
                  className={`comp-head-pill ${chatsOpen ? "is-open" : ""}`}
                  aria-label="Chats"
                  title="Conversations"
                  data-testid="computer-chats-btn"
                >
                  <MessageSquare size={13} aria-hidden />
                  <span>Chats{threads.length > 0 ? ` (${threads.length})` : ""}</span>
                  <ChevronDown size={11} aria-hidden />
                </button>
              </Popover.Trigger>
              {chatsOpen && (
                <Popover.Portal>
                  <Popover.Content asChild side="bottom" align="start" sideOffset={8} collisionPadding={12} sticky="always">
                    <div className="pop comp-chats-pop" role="dialog" aria-label="Computer conversations">
                      <div className="comp-chats-pop-head">
                        <span className="small strong">Bot Chats (1 per bot)</span>
                      </div>

                      <div className="comp-rail-list">
                        {threads.length === 0 ? (
                          <div className="comp-rail-empty small muted">
                            No bot conversations yet. Each bot keeps one continuous chat here.
                          </div>
                        ) : (
                          threads.map((t) => {
                            const isSelected = currentBotId === t.botId;
                            return (
                              <div
                                key={t.rootId}
                                className={`comp-thread-row ${isSelected ? "is-active" : ""}`}
                              >
                                <button
                                  type="button"
                                  className={`comp-thread-item ${isSelected ? "is-active" : ""}`}
                                  onClick={() => {
                                    setChatsOpen(false);
                                    const b = botById.get(t.botId);
                                    if (b) selectBot(b);
                                    else void openThread(t);
                                  }}
                                >
                                  <div className="comp-thread-head">
                                    <BotAvatar
                                      avatar={t.botAvatar}
                                      model3d={botById.get(t.botId)?.model_3d}
                                      colors={botById.get(t.botId)?.colors}
                                      name={t.botName}
                                      size={18}
                                      interactive={false}
                                      isMainPa={t.botId === "taskmaster-pa"}
                                    />
                                    <span className={`comp-dot comp-dot-${t.status}`} aria-hidden />
                                    <span className="strong">{t.botName}</span>
                                    <span className="comp-thread-title clip muted">· {t.title}</span>
                                  </div>
                                  <div className="comp-thread-meta">
                                    <span className="mono">{t.harness}</span>
                                    <span>· {t.turnIds.length} {t.turnIds.length === 1 ? "turn" : "turns"}</span>
                                    {t.totalSteps > 0 && <span>· {t.totalSteps} steps</span>}
                                    <span className="comp-thread-time">{formatRelativeTime(t.updatedAt)}</span>
                                  </div>
                                </button>
                                <button
                                  type="button"
                                  className="comp-thread-del"
                                  title={`Clear ${t.botName} chat`}
                                  aria-label={`Clear ${t.botName} chat`}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void deleteThread(t);
                                  }}
                                >
                                  <Trash2 size={12} />
                                </button>
                              </div>
                            );
                          })
                        )}
                      </div>

                      {sessions.length > 0 && (
                        <div className="comp-chats-pop-foot">
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() => {
                              void clearHistory();
                              setChatsOpen(false);
                            }}
                            title="Clear all bot conversations"
                          >
                            <Trash2 size={12} /> Clear all chats
                          </button>
                        </div>
                      )}
                    </div>
                  </Popover.Content>
                </Popover.Portal>
              )}
            </Popover.Root>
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
            <Popover.Root open={botMenuOpen} onOpenChange={setBotMenuOpen} modal={false}>
              <Popover.Trigger asChild>
                <button
                  type="button"
                  className={`comp-head-pill comp-bot-pill ${botMenuOpen ? "is-open" : ""}`}
                  data-testid="computer-bot-switcher"
                  title="Switch active bot or customize persona & powers"
                >
                  <BotAvatar
                    avatar={activeBot?.avatar || "/icon.png"}
                    model3d={activeBot?.model_3d}
                    colors={activeBot?.colors}
                    name={activeBot?.name || "Taskmaster"}
                    size={20}
                    isMainPa={(activeBot?.id || "taskmaster-pa") === "taskmaster-pa"}
                  />
                  <span>{activeBot?.name || "Taskmaster"}</span>
                  <ChevronDown size={11} aria-hidden />
                </button>
              </Popover.Trigger>
              {botMenuOpen && (
                <Popover.Portal>
                  <Popover.Content asChild side="bottom" align="start" sideOffset={8} collisionPadding={12} sticky="always">
                    <div className="pop comp-bot-pop" role="dialog" aria-label="Choose a bot" data-testid="bot-switcher-pop">
                      <div className="comp-chats-pop-head">
                        <span className="small strong">Bots &amp; Personal Assistant</span>
                        <button
                          type="button"
                          className="comp-head-pill"
                          onClick={() => {
                            setBotMenuOpen(false);
                            setEditingBot(null);
                            setBotEditorOpen(true);
                          }}
                        >
                          <Plus size={12} aria-hidden />
                          <span>New bot</span>
                        </button>
                      </div>
                      <div className="comp-bot-pop-list">
                        {bots.map((b) => {
                          const picked = b.id === (activeBot?.id || "taskmaster-pa");
                          return (
                            <div key={b.id} className={`comp-bot-pop-row ${picked ? "is-active" : ""}`}>
                              <button
                                type="button"
                                className="comp-bot-pop-item"
                                onClick={() => selectBot(b)}
                              >
                                <BotAvatar
                                  avatar={b.avatar}
                                  model3d={b.model_3d}
                                  colors={b.colors}
                                  name={b.name}
                                  size={32}
                                  isMainPa={b.id === "taskmaster-pa"}
                                />
                                <span className="comp-bot-pop-copy">
                                  <span className="small strong">{b.name}</span>
                                  <span className="small muted clip">{b.tagline}</span>
                                </span>
                              </button>
                              <button
                                type="button"
                                className="icon"
                                title={`Edit ${b.name}`}
                                aria-label={`Edit ${b.name}`}
                                onClick={() => {
                                  setBotMenuOpen(false);
                                  setEditingBot(b);
                                  setBotEditorOpen(true);
                                }}
                              >
                                <Edit3 size={12} />
                              </button>
                            </div>
                          );
                        })}
                      </div>
                      <div className="comp-chats-pop-foot row between">
                        <button
                          type="button"
                          className="ghost small"
                          onClick={() => {
                            setBotMenuOpen(false);
                            navigate("/bots");
                          }}
                        >
                          <Sparkles size={12} /> Browse Bot Store
                        </button>
                        {activeBot && (
                          <button
                            type="button"
                            className="ghost small"
                            onClick={() => {
                              setBotMenuOpen(false);
                              setEditingBot(activeBot);
                              setBotEditorOpen(true);
                            }}
                          >
                            <Edit3 size={12} /> Customize
                          </button>
                        )}
                      </div>
                    </div>
                  </Popover.Content>
                </Popover.Portal>
              )}
            </Popover.Root>
            {activeBotHasComputer && (
              <div className="comp-mode-seg" role="group" aria-label="Computer desktop mode">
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
                  title="Control your real laptop desktop directly"
                >
                  <Laptop size={12} aria-hidden />
                  <span>My Screen</span>
                </button>
              </div>
            )}
            {activeBotHasBrowserOrMeet && (
              <button
                type="button"
                className="comp-head-pill"
                disabled={openingVirtualLogin}
                onClick={() => void openVirtualChromeLogin()}
                title="Open Virtual Chrome on your screen to sign in once for private Google Meets (free Jitsi via meet.ffmuc.net is most preferred — zero login needed)"
                data-testid="virtual-chrome-signin-btn"
              >
                <ExternalLink size={12} aria-hidden />
                <span>{openingVirtualLogin ? "Opening…" : "Virtual Chrome Sign-In"}</span>
              </button>
            )}
            {inSandbox && activeSession && (
              <div className="comp-live-pill" role="status" aria-live="polite">
                <span
                  className={`comp-dot ${
                    activeSession.status === "needs_human" ? "comp-dot-needs_human" : "comp-dot-running"
                  }`}
                />
                <span>
                  {activeSession.status === "needs_human" ? "Human needed" : "Running"}
                </span>
                {activeSession.status === "needs_human" ? (
                  <button
                    type="button"
                    className="comp-pill-action"
                    disabled={resuming}
                    onClick={() => void resumeHandoff()}
                  >
                    <Play size={10} /> {resuming ? "Resuming…" : "Done"}
                  </button>
                ) : (
                  <button
                    type="button"
                    className="comp-pill-action"
                    onClick={() => void stopSession()}
                  >
                    <Square size={10} /> Stop
                  </button>
                )}
              </div>
            )}
          </div>

          <div className="row gap">
            {activeBotHasComputer && caps?.wayland && (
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
              className={`comp-head-pill ${drawerOpen && drawerTab === "routines" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "routines")}
              title="Schedule future tasks & recurring Computer routines"
              data-testid="computer-routines-btn"
            >
              <Clock size={12} aria-hidden />
              <span>Routines{activeRoutineCount > 0 ? ` (${activeRoutineCount})` : ""}</span>
            </button>
            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "settings" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "settings")}
              title="Dedicated Computer models, safety, and routine settings"
              data-testid="computer-settings-btn"
            >
              <SettingsIcon size={12} aria-hidden />
              <span>Settings</span>
            </button>
            <button
              type="button"
              className={`comp-head-pill ${drawerOpen && drawerTab === "logs" ? "is-open" : ""}`}
              onClick={() => toggleDrawer(undefined, "logs")}
              title="Open Computer Use Diagnostic Logs Collector"
            >
              <FileText size={12} aria-hidden />
              <span>Logs</span>
            </button>
            {activeBotHasComputer ? (
              <>
                <button
                  type="button"
                  className={`comp-head-pill ${drawerOpen && drawerTab === "screen" ? "is-open" : ""}`}
                  onClick={() => toggleDrawer(undefined, "screen")}
                  title="Toggle Live Screen & Quick Controls"
                >
                  <PanelRight size={13} aria-hidden />
                  <span>Screen &amp; tools</span>
                </button>
                <div className="comp-enable-switch" title="Enable or pause Computer control">
                  <Switch
                    on={Boolean(caps?.enabled)}
                    disabled={toggling || !caps}
                    label={caps?.enabled ? "Disable computer control" : "Enable computer control"}
                    onChange={(next) => void toggle(next)}
                  />
                  <span className="comp-enable-state small">{caps?.enabled ? "On" : "Off"}</span>
                </div>
              </>
            ) : (
              <span
                className="comp-head-pill"
                data-testid="computer-mcp-only-badge"
                title="This bot runs pure MCP & chat tools without desktop screen access"
              >
                <Sparkles size={12} aria-hidden />
                <span>MCP Mode</span>
              </span>
            )}
          </div>
        </header>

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
          /* Bot-Centered Empty Landing State */
          <div className="comp-hero-wrap">
            <div className="comp-hero">
              <div className="comp-hero-identity">
                <BotAvatar
                  avatar={activeBot?.avatar || "/icon.png"}
                  model3d={activeBot?.model_3d}
                  colors={activeBot?.colors}
                  name={activeBot?.name || "Taskmaster"}
                  size={108}
                  mood={inSandbox ? "thinking" : "idle"}
                  isMainPa={(activeBot?.id || "taskmaster-pa") === "taskmaster-pa"}
                />
                <div className="row gap small">
                  <h1 className="comp-hero-title">
                    {activeBot && activeBot.id !== "taskmaster-pa"
                      ? activeBot.name
                      : "Taskmaster · Your PA"}
                  </h1>
                  {(activeBot?.id || "taskmaster-pa") === "taskmaster-pa" && (
                    <span className="bot-badge-pa">
                      <Sparkles size={11} aria-hidden /> Chad PA
                    </span>
                  )}
                </div>
                <p className="comp-hero-sub small muted">
                  {activeBot ? `${activeBot.tagline} — ${activeBot.greeting}` : "Everyone's Personal Assistant. Ask anything."}
                </p>
              </div>

              {bots.length > 0 && (
                <div className="comp-bot-dots" aria-label="Quick bot switcher">
                  {bots.filter((b) => b.pinned || b.id === activeBot?.id).map((b) => {
                    const on = b.id === (activeBot?.id || "taskmaster-pa");
                    return (
                      <button
                        key={b.id}
                        type="button"
                        className={`comp-bot-dot-chip ${on ? "is-on" : ""}`}
                        onClick={() => selectBot(b)}
                        title={b.tagline}
                        data-testid={`bot-dot-${b.id}`}
                      >
                        <BotAvatar
                          avatar={b.avatar}
                          model3d={b.model_3d}
                          colors={b.colors}
                          name={b.name}
                          size={24}
                          isMainPa={b.id === "taskmaster-pa"}
                        />
                        <span>{b.name}</span>
                      </button>
                    );
                  })}
                  <button
                    type="button"
                    className="comp-bot-dot-chip"
                    onClick={() => navigate("/bots")}
                    title="Browse all specialist & custom bots"
                    data-testid="browse-bots-chip"
                  >
                    <BotIcon size={14} aria-hidden />
                    <span>All Bots</span>
                  </button>
                </div>
              )}

              <div className="comp-hero-composer">{composerElement}</div>

              <div className="comp-suggestions" aria-label="Suggested tasks">
                {(activeBot?.starters?.length ? activeBot.starters : QUICK_TASKS).map((t) => (
                  <button
                    key={t}
                    type="button"
                    className="comp-suggestion-chip"
                    onClick={() => {
                      setDraft(t);
                      textareaRef.current?.focus();
                    }}
                  >
                    {t}
                  </button>
                ))}
              </div>
            </div>
          </div>
        ) : (
          /* Active Multi-Turn Conversational Stream */
          <>
            <div className="comp-messages" role="log" aria-live="polite">
              <div className="comp-messages-inner">
                {visibleTurns.map((turn) => {
                  const mainAgent = turn.agents.find((a) => a.id === "main") ?? turn.agents[0];
                  const specialists = turn.agents.filter((a) => a.id !== "main");
                  const stepsOpen = Boolean(expandedSteps[turn.id]);
                  const lastActivity = mainAgent?.activity?.[mainAgent.activity.length - 1];
                  const isWorking = turn.status === "running";
                  const isFailed = turn.status === "failed";
                  const isLimit = Boolean(turn.limit);

                  return (
                    <div key={turn.id} className="comp-turn">
                      {/* User Bubble */}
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

                      {/* Bot Response */}
                      <div className="comp-msg-bot-row">
                        <div className="comp-msg-bot">
                          <div className="comp-bot-meta">
                            <BotAvatar
                              avatar={turn.bot_avatar || activeBot?.avatar || "/icon.png"}
                              model3d={botById.get(turn.bot_id || "taskmaster-pa")?.model_3d}
                              colors={botById.get(turn.bot_id || "taskmaster-pa")?.colors}
                              name={turn.bot_name || "Taskmaster"}
                              size={26}
                              mood={isWorking ? "thinking" : "idle"}
                              isMainPa={(turn.bot_id || "taskmaster-pa") === "taskmaster-pa"}
                            />
                            <span className="strong">{turn.bot_name || "Taskmaster"}</span>
                            <span className="comp-model-tag mono">
                              <ProviderLogo id={turn.harness} size={11} />
                              <span>{turn.model || turn.harness}</span>
                            </span>
                            <span className={`comp-status-tag comp-status-${turn.status}`}>
                              {isWorking && <span className="spin" aria-hidden />}
                              {turn.status.replace("_", " ")}
                            </span>
                            <span className="comp-time-tag">{formatRelativeTime(turn.created_at)}</span>
                          </div>

                          {/* Live working activity (strictly from real harness events) */}
                          {isWorking && lastActivity && (
                            <div className="comp-live-activity mono small">
                              <span className="spin" aria-hidden />
                              <span>{lastActivity}</span>
                            </div>
                          )}

                          {/* Collapsible real desktop action steps */}
                          {turn.steps && turn.steps.length > 0 && (
                            <div className="comp-steps-card">
                              <button
                                type="button"
                                className="comp-steps-toggle"
                                onClick={() => toggleStepsFor(turn.id)}
                                aria-expanded={stepsOpen}
                              >
                                {stepsOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                                <span>
                                  {turn.steps.length}{" "}
                                  {turn.steps.length === 1 ? "action" : "actions"}
                                </span>
                                <span className="comp-steps-preview mono clip">
                                  {turn.steps[turn.steps.length - 1]?.summary}
                                </span>
                              </button>
                              {stepsOpen && (
                                <ol className="comp-steps-list mono small">
                                  {turn.steps.map((st) => (
                                    <li key={st.seq}>
                                      <span className="muted">{st.seq}.</span>
                                      <span className="comp-step-tool">{st.tool}</span>
                                      <span>{st.summary}</span>
                                    </li>
                                  ))}
                                </ol>
                              )}
                            </div>
                          )}

                          {/* Specialist sub-agents (only if actually spawned) */}
                          {specialists.length > 0 && (
                            <div className="comp-specialists">
                              {specialists.map((sp) => (
                                <div key={sp.id} className="comp-specialist-card small">
                                  <div className="row between">
                                    <span className="strong">
                                      {sp.name} <span className="muted">· {sp.role}</span>
                                    </span>
                                    <span className={`comp-status-tag comp-status-${sp.status}`}>
                                      {sp.status}
                                    </span>
                                  </div>
                                  {sp.report && (
                                    <div className="comp-specialist-report">
                                      <BotMarkdown text={sp.report} />
                                    </div>
                                  )}
                                </div>
                              ))}
                            </div>
                          )}

                          {/* Inline screenshot thumbnail captured by the agent */}
                          {turn.latest_screen && (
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

                          {/* Human intervention handoff inline card */}
                          {turn.handoff && (
                            <form
                              className="comp-handoff-card"
                              onSubmit={(e) => void resumeHandoff(e)}
                            >
                              <div className="row between">
                                <div className="row gap small">
                                  <Hand size={14} aria-hidden />
                                  <span className="strong">Human action needed</span>
                                  <span className="comp-handoff-pill mono">
                                    {turn.handoff.category}
                                  </span>
                                </div>
                                <span className="small muted">{turn.handoff.agent_name}</span>
                              </div>
                              <div className="strong small">{turn.handoff.reason}</div>
                              <p className="small muted">{turn.handoff.instructions}</p>
                              {turn.handoff.options && turn.handoff.options.length > 0 && (
                                <div className="comp-handoff-options">
                                  {turn.handoff.options.map((opt) => (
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
                                </div>
                              )}
                              <div className="comp-handoff-row">
                                <input
                                  className="grow"
                                  value={handoffNote}
                                  onChange={(e) => setHandoffNote(e.target.value)}
                                  placeholder="Answer Computer's question or add a note…"
                                />
                                <button type="submit" className="primary small" disabled={resuming}>
                                  <Play size={11} /> {resuming ? "Sending…" : "Done"}
                                </button>
                              </div>
                            </form>
                          )}

                          {/* Generated / edited documents & slide decks inline preview */}
                          {turn.artifacts && turn.artifacts.length > 0 && (
                            <div className="comp-doc-stack">
                              {turn.artifacts.map((art) => (
                                <DocPreviewCard key={art.id} artifact={art} />
                              ))}
                            </div>
                          )}

                          {/* Final bot message */}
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

                          {/* Anti-lying visual verification status */}
                          {turn.verification && (
                            <div
                              className={`comp-verify-badge small ${
                                turn.verification.verified ? "is-ok" : "is-warn"
                              }`}
                            >
                              {turn.verification.verified ? (
                                <CheckCircle2 size={13} aria-hidden />
                              ) : (
                                <ShieldAlert size={13} aria-hidden />
                              )}
                              <span>{turn.verification.note}</span>
                            </div>
                          )}

                          {/* Typed Limit or Error card with Switch + Retry */}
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
                <div ref={messagesEndRef} />
              </div>
            </div>

            {/* Docked Bottom Grok-style Messaging Box */}
            <div className="comp-composer-dock">
              <div className="comp-composer-dock-inner">{composerElement}</div>
            </div>
          </>
        )}
      </div>

      {/* Collapsible Right Drawer: Live Screen / Virtual Monitor & Diagnostic Logs Collector */}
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
                    disabled={!caps?.enabled || capturing}
                    onClick={() => void capture(true)}
                  >
                    <Camera size={12} /> {capturing ? "Capturing…" : "Capture"}
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!screen && !isVirtual && !caps?.enabled}
                    onClick={() => {
                      if (!screen && caps?.enabled) void capture(false);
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
            {drawerTab === "logs" ? (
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
                onOpenSession={(sid) => void openSessionById(sid)}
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
                    if (saved.default_model) setSelectedModel(saved.default_model);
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
                  : caps?.enabled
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
                    disabled={!caps?.enabled}
                  />
                  <button
                    type="submit"
                    className="small"
                    disabled={!caps?.enabled || !virtualTypeText}
                  >
                    Type
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!caps?.enabled}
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
                    disabled={!caps?.enabled}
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
                    disabled={!caps?.enabled}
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
                  disabled={!caps?.enabled}
                />
                <button type="submit" className="small" disabled={!caps?.enabled || !ytQuery.trim()}>
                  <ExternalLink size={12} />
                </button>
              </form>
              <form className="computer-inline-form" onSubmit={(e) => void openUrl(e)}>
                <input
                  className="grow mono"
                  value={urlInput}
                  onChange={(e) => setUrlInput(e.target.value)}
                  placeholder="https://…"
                  disabled={!caps?.enabled}
                />
                <button type="submit" className="small" disabled={!caps?.enabled || !urlInput.trim()}>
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
                  disabled={!caps?.enabled}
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
                disabled={!caps?.enabled || capturing}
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
                    disabled={!caps?.enabled}
                  />
                  <button type="submit" className="small" disabled={!caps?.enabled || !virtualTypeText}>
                    Type
                  </button>
                  <button
                    type="button"
                    className="ghost small"
                    disabled={!caps?.enabled}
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
          setSelectedBotId(saved.id);
        }}
        onDeleted={(id) => {
          loadBots();
          if (selectedBotId === id) setSelectedBotId("taskmaster-pa");
        }}
      />
    </div>
  );
}
