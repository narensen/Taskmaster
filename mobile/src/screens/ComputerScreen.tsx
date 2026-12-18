import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  AppState,
  Image,
  RefreshControl,
  ScrollView,
  StyleSheet,
  TextInput,
  View,
} from "react-native";
import type { ThemePalette } from "../theme";
import type {
  ComputerScreenSnapshot,
  ComputerSessionSummary,
  ComputerStatusSummary,
  DexterStatusSummary,
  T3CodeStatusSummary,
} from "../types";
import type { TaskmasterClient } from "../transport/client";
import { Action, Pressable, Text, ui } from "../components/UI";

interface VirtualDesktopInfo {
  available?: boolean;
  xvfb_installed?: boolean;
  wm?: string | null;
  running?: boolean;
  display?: string | null;
  width?: number;
  height?: number;
  install_hint?: string | null;
}

interface ComputerStatusDetail extends ComputerStatusSummary {
  display?: string | null;
  display_scale?: number;
  virtual_desktop?: VirtualDesktopInfo | null;
  wayland?: string | null;
  wayland_remote_connected?: boolean;
  keyboard_backend?: string | null;
  clipboard_backend?: string | null;
  install_hint?: string | null;
}

type SessionSummaryDetail = ComputerSessionSummary & {
  status_line?: string;
  latest_milestone?: string | null;
};

type PreviewSource = "desktop" | "chrome";

export interface ComputerScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  onOpenBots?: () => void;
  onOpenSession?: (session: ComputerSessionSummary) => void;
}

const PREVIEW_FRESH_MS = 6000;
const TAKEOVER_MS = 60000;
const IMAGE_MIME = /^image\/(jpeg|png|webp)$/;
const CONTROL_KEYS = [
  { label: "Scroll up", control: "up" },
  { label: "Scroll down", control: "down" },
  { label: "Tab", control: "Tab" },
  { label: "Escape", control: "Escape" },
  { label: "BackSpace", control: "BackSpace" },
  { label: "Return", control: "Return" },
] as const;

function errorMessage(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback;
}

function newClickId(): string {
  const bytes = new Uint8Array(16);
  const cryptoApi = (globalThis as {
    crypto?: { getRandomValues?: (array: Uint8Array) => Uint8Array };
  }).crypto;
  if (cryptoApi?.getRandomValues) {
    cryptoApi.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) bytes[i] = Math.floor(Math.random() * 256);
  }
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function decodeBase64Prefix(data: string, maxBytes: number): Uint8Array {
  const limit = Math.min(data.length, Math.ceil(maxBytes / 3) * 4);
  const out = new Uint8Array(Math.ceil((limit * 3) / 4));
  let bits = 0;
  let value = 0;
  let index = 0;
  for (let i = 0; i < limit && index < out.length; i += 1) {
    const code = data.charCodeAt(i);
    let digit: number;
    if (code >= 65 && code <= 90) digit = code - 65;
    else if (code >= 97 && code <= 122) digit = code - 97 + 26;
    else if (code >= 48 && code <= 57) digit = code - 48 + 52;
    else if (code === 43) digit = 62;
    else if (code === 47) digit = 63;
    else if (code === 61) break;
    else continue;
    bits += 6;
    value = ((value << 6) | digit) & 0xffffff;
    if (bits >= 8) {
      bits -= 8;
      out[index] = (value >> bits) & 0xff;
      index += 1;
      value &= bits > 0 ? (1 << bits) - 1 : 0;
    }
  }
  return out.subarray(0, index);
}

// The tapped preview is resized with resizeMode="contain", so coordinates must be mapped
// back through the image's own pixel dimensions and the letterboxed content rect.
function imageDimensions(data: string): { width: number; height: number } | null {
  const bytes = decodeBase64Prefix(data, 65536);
  const b = (index: number) => bytes[index] ?? 0;
  if (bytes.length < 24) return null;

  if (b(0) === 0x89 && b(1) === 0x50 && b(2) === 0x4e && b(3) === 0x47) {
    const width = (b(16) << 24) | (b(17) << 16) | (b(18) << 8) | b(19);
    const height = (b(20) << 24) | (b(21) << 16) | (b(22) << 8) | b(23);
    return width > 0 && height > 0 ? { width, height } : null;
  }

  if (b(0) === 0xff && b(1) === 0xd8) {
    let i = 2;
    while (i + 9 < bytes.length) {
      if (b(i) !== 0xff) {
        i += 1;
        continue;
      }
      while (i < bytes.length && b(i) === 0xff) i += 1;
      const marker = b(i);
      i += 1;
      if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) continue;
      if (marker === 0xd9 || marker === 0xda) break;
      const size = (b(i) << 8) | b(i + 1);
      if (size < 2) break;
      const isSof = marker >= 0xc0 && marker <= 0xcf
        && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc;
      if (isSof) {
        if (i + 6 >= bytes.length) return null;
        const height = (b(i + 3) << 8) | b(i + 4);
        const width = (b(i + 5) << 8) | b(i + 6);
        return width > 0 && height > 0 ? { width, height } : null;
      }
      i += size;
    }
    return null;
  }

  if (
    bytes.length >= 30
    && b(0) === 0x52 && b(1) === 0x49 && b(2) === 0x46 && b(3) === 0x46
    && b(8) === 0x57 && b(9) === 0x45 && b(10) === 0x42 && b(11) === 0x50
  ) {
    const chunk = String.fromCharCode(b(12), b(13), b(14), b(15));
    if (chunk === "VP8X") {
      const width = 1 + (b(24) | (b(25) << 8) | (b(26) << 16));
      const height = 1 + (b(27) | (b(28) << 8) | (b(29) << 16));
      return width > 0 && height > 0 ? { width, height } : null;
    }
    if (chunk === "VP8 " && b(23) === 0x9d && b(24) === 0x01 && b(25) === 0x2a) {
      const width = (b(26) | (b(27) << 8)) & 0x3fff;
      const height = (b(28) | (b(29) << 8)) & 0x3fff;
      return width > 0 && height > 0 ? { width, height } : null;
    }
    if (chunk === "VP8L" && b(20) === 0x2f) {
      const bits = ((b(21) | (b(22) << 8) | (b(23) << 16) | (b(24) << 24)) >>> 0);
      const width = (bits & 0x3fff) + 1;
      const height = ((bits >>> 14) & 0x3fff) + 1;
      return width > 0 && height > 0 ? { width, height } : null;
    }
  }

  return null;
}

function sessionStatusLine(session: SessionSummaryDetail): string {
  return session.job?.status_line
    || session.status_line
    || session.latest_milestone
    || session.task;
}

export function ComputerScreen({
  theme,
  client,
  onOpenBots,
  onOpenSession,
}: ComputerScreenProps) {
  const [status, setStatus] = useState<ComputerStatusDetail | null>(null);
  const [dexter, setDexter] = useState<DexterStatusSummary | null>(null);
  const [t3Code, setT3Code] = useState<T3CodeStatusSummary | null>(null);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [source, setSource] = useState<PreviewSource>("desktop");
  const [screenShot, setScreenShot] = useState<ComputerScreenSnapshot | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [loading, setLoading] = useState(true);
  const [capturing, setCapturing] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [prompt, setPrompt] = useState("");
  const [dexterCmd, setDexterCmd] = useState("");
  const [dexterTrace, setDexterTrace] = useState<string | null>(null);
  const [replyNotes, setReplyNotes] = useState<Record<string, string>>({});
  const [statusError, setStatusError] = useState<string | null>(null);
  const [accessError, setAccessError] = useState<string | null>(null);
  const [dexterError, setDexterError] = useState<string | null>(null);
  const [handoffErrors, setHandoffErrors] = useState<Record<string, string>>({});
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [controlError, setControlError] = useState<string | null>(null);
  const [messageError, setMessageError] = useState<string | null>(null);
  const [armed, setArmed] = useState(false);
  const [typed, setTyped] = useState("");
  const [previewLayout, setPreviewLayout] = useState({ width: 0, height: 0 });
  const [frameAt, setFrameAt] = useState(0);
  const [clock, setClock] = useState(() => Date.now());
  const [takeoverPendingFor, setTakeoverPendingFor] = useState<string | null>(null);
  const [showDiagnostics, setShowDiagnostics] = useState(false);

  // One foreground Computer screen × one T3 request. Never block the device
  // preview on tool discovery or repeat discovery on each screen capture.
  const [probe, refreshProbe] = useState(0);
  useEffect(() => {
    let alive = true, busy = false;
    let timer: ReturnType<typeof setTimeout>;
    async function check() {
      clearTimeout(timer);
      if (busy || AppState.currentState !== "active") return;
      busy = true;
      const result = await client.getT3CodeStatus().catch(() => null);
      busy = false;
      if (!alive || AppState.currentState !== "active") return;
      setT3Code(result);
      timer = setTimeout(check, !result ? 90000 : result.mcp_reachable ? 45000 : 20000);
    }
    const listener = AppState.addEventListener("change", () => void check());
    void check();
    return () => { alive = false; clearTimeout(timer); listener.remove(); };
  }, [client, probe]);

  const loadStatus = useCallback(async () => {
    try {
      const [st, sess, dex] = await Promise.all([
        client.getComputerStatus(),
        client.listComputerSessions().catch(() => [] as ComputerSessionSummary[]),
        client.getDexterStatus().catch(() => null),
      ]);
      // Direct session lists omit handoff details; hydrate waiting sessions so the
      // real handoff id/options and secret status are available before acting.
      let nextSessions = sess;
      const missingHandoff = sess.filter((s) => s.status === "needs_human" && !s.handoff);
      if (missingHandoff.length > 0) {
        const details = await Promise.all(
          missingHandoff.map((s) => client.getComputerSession(s.id).catch(() => null)),
        );
        const byId = new Map<string, ComputerSessionSummary>();
        for (const detail of details) if (detail) byId.set(detail.id, detail);
        nextSessions = sess.map((s) => byId.get(s.id) ?? s);
      }
      setStatus(st as ComputerStatusDetail);
      setSessions(nextSessions);
      setDexter(st.dexter ?? dex);
      setStatusError(null);
    } catch (err) {
      setStatusError(errorMessage(err, "Could not reach computer status."));
    } finally {
      setLoading(false);
    }
  }, [client]);

  const waitingSessions = useMemo(
    () => sessions.filter(
      (s) => Boolean(s.handoff) && !["done", "failed", "cancelled"].includes(s.status),
    ),
    [sessions],
  );
  const runningSessions = useMemo(
    () => sessions.filter((s) => s.status === "running"),
    [sessions],
  );
  const activeWait = waitingSessions[0] ?? null;
  const activeHandoff = activeWait?.handoff ?? null;
  const activeHandoffKey = activeWait && activeHandoff ? `${activeWait.id}:${activeHandoff.id}` : "";
  const hasSecretWaiting = waitingSessions.some((s) => s.handoff?.category === "secret");
  const activeRunning = (runningSessions[0] ?? null) as SessionSummaryDetail | null;
  const canReturn = activeHandoff?.category === "blocked"
    && !(activeHandoff.options && activeHandoff.options.length > 0);

  const preview = useRef<{ busy: boolean; hash?: string; source: PreviewSource }>({
    busy: false,
    source: "desktop",
  });
  const frameAtRef = useRef(0);
  const secretRef = useRef(hasSecretWaiting);
  secretRef.current = hasSecretWaiting;
  const busyRef = useRef<string | null>(null);
  const lastHandoffKey = useRef("");
  const wasSecret = useRef(hasSecretWaiting);

  const captureFrame = useCallback(
    async (targetSource: PreviewSource) => {
      if (secretRef.current || AppState.currentState !== "active") return;
      const current = preview.current;
      if (current.busy || current.source !== targetSource) return;
      current.busy = true;
      setCapturing(true);
      const requested = Date.now();
      try {
        const frame = await client.captureComputerScreen(targetSource, current.hash);
        if (preview.current !== current) return;
        if (!IMAGE_MIME.test(frame.mime)) throw new Error("Unsupported desktop image format.");
        if (frame.unchanged && current.hash && (!frame.hash || frame.hash === current.hash)) {
          // The host confirmed the displayed frame is still current; keep the image.
          frameAtRef.current = requested;
          setFrameAt(requested);
          setClock(requested);
        } else if (frame.data) {
          current.hash = targetSource === "desktop" ? frame.hash || undefined : undefined;
          setScreenShot({ ...frame, source: targetSource });
          frameAtRef.current = requested;
          setFrameAt(requested);
          setClock(requested);
        } else {
          current.hash = undefined;
          frameAtRef.current = 0;
          setFrameAt(0);
          setScreenShot(null);
          throw new Error(targetSource === "chrome"
            ? "No Chrome tab image. Check the extension on the computer."
            : "No desktop image. Check screen capture permissions on the computer.");
        }
        setPreviewError(null);
      } catch (err) {
        if (preview.current === current) {
          current.hash = undefined;
          frameAtRef.current = 0;
          setFrameAt(0);
          setScreenShot(null);
          setPreviewError(errorMessage(
            err,
            targetSource === "chrome" ? "Could not capture Chrome tab." : "Could not capture desktop.",
          ));
        }
      } finally {
        current.busy = false;
        if (preview.current === current) setCapturing(false);
      }
    },
    [client],
  );

  // One visible viewer × one capture per four seconds, skipping slow requests.
  useEffect(() => {
    preview.current = { busy: false, source: preview.current.source, hash: undefined };
    frameAtRef.current = 0;
    setFrameAt(0);
    setScreenShot(null);
    setCapturing(false);
    setLoading(true);
    setStatus(null);
    setSessions([]);
    setDexter(null);
    setT3Code(null);
    setPrompt("");
    setDexterCmd("");
    setDexterTrace(null);
    setReplyNotes({});
    setStatusError(null);
    setAccessError(null);
    setDexterError(null);
    setHandoffErrors({});
    setPreviewError(null);
    setControlError(null);
    setMessageError(null);
    setArmed(false);
    setTyped("");
    setTakeoverPendingFor(null);
    return () => {
      preview.current = { busy: false, source: preview.current.source, hash: undefined };
    };
  }, [client]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  useEffect(() => {
    if (!autoRefresh) return;
    let active = true;
    // Capture at 4 s; status/sessions/dexter move much less often.
    const capture = setInterval(() => {
      if (active && AppState.currentState === "active" && !secretRef.current) {
        void captureFrame(source);
      }
    }, 4000);
    const statusTimer = setInterval(() => {
      if (active && AppState.currentState === "active") void loadStatus();
    }, 12000);
    return () => {
      active = false;
      clearInterval(capture);
      clearInterval(statusTimer);
    };
  }, [autoRefresh, loadStatus, captureFrame, source]);

  const frameFresh = frameAt > 0 && clock - frameAt <= PREVIEW_FRESH_MS;
  const controlsNeeded = Boolean(activeWait || activeRunning);

  useEffect(() => {
    if (!controlsNeeded) return;
    setClock(Date.now());
    const timer = setInterval(() => {
      if (AppState.currentState === "active") setClock(Date.now());
    }, 1000);
    return () => clearInterval(timer);
  }, [controlsNeeded]);

  useEffect(() => {
    const listener = AppState.addEventListener("change", (state) => {
      if (state !== "active") {
        setArmed(false);
        setTyped("");
      } else {
        setClock(Date.now());
      }
    });
    return () => listener.remove();
  }, []);

  useEffect(() => {
    if (lastHandoffKey.current !== activeHandoffKey) {
      lastHandoffKey.current = activeHandoffKey;
      setArmed(false);
      setTyped("");
      setControlError(null);
    }
  }, [activeHandoffKey]);

  useEffect(() => {
    if (armed && !frameFresh) setArmed(false);
  }, [armed, frameFresh]);

  useEffect(() => {
    if (!takeoverPendingFor) return;
    const id = takeoverPendingFor;
    const timer = setTimeout(() => {
      setTakeoverPendingFor((current) => current === id ? null : current);
    }, TAKEOVER_MS);
    return () => clearTimeout(timer);
  }, [takeoverPendingFor]);

  useEffect(() => {
    if (!takeoverPendingFor) return;
    if (!runningSessions.some((s) => s.id === takeoverPendingFor)) setTakeoverPendingFor(null);
  }, [runningSessions, takeoverPendingFor]);

  useEffect(() => {
    const ids = new Set(waitingSessions.map((s) => s.id));
    setReplyNotes((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((key) => ids.has(key))) return prev;
      const next = { ...prev };
      for (const key of keys) if (!ids.has(key)) delete next[key];
      return next;
    });
    setHandoffErrors((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((key) => ids.has(key))) return prev;
      const next = { ...prev };
      for (const key of keys) if (!ids.has(key)) delete next[key];
      return next;
    });
  }, [waitingSessions]);

  const refreshPreviewNow = useCallback(
    (targetSource: PreviewSource) => {
      preview.current = { busy: false, source: targetSource, hash: undefined };
      frameAtRef.current = 0;
      setFrameAt(0);
      setPreviewLayout({ width: 0, height: 0 });
      setScreenShot(null);
      setCapturing(false);
      void captureFrame(targetSource);
    },
    [captureFrame],
  );

  useEffect(() => {
    if (hasSecretWaiting) {
      preview.current = { busy: false, source: preview.current.source, hash: undefined };
      frameAtRef.current = 0;
      setFrameAt(0);
      setPreviewLayout({ width: 0, height: 0 });
      setScreenShot(null);
      setCapturing(false);
      setPreviewError(null);
      setControlError(null);
      setArmed(false);
      setTyped("");
      setTakeoverPendingFor(null);
    } else if (wasSecret.current) {
      refreshPreviewNow(source);
    }
    wasSecret.current = hasSecretWaiting;
  }, [hasSecretWaiting, refreshPreviewNow, source]);

  const runAction = async (
    key: string,
    fn: () => Promise<void>,
    setFailure: (message: string) => void,
    afterSuccess?: () => void | Promise<void>,
  ): Promise<boolean> => {
    if (busyRef.current) return false;
    busyRef.current = key;
    setBusyAction(key);
    try {
      await fn();
      await loadStatus();
      if (afterSuccess) await afterSuccess();
      return true;
    } catch (err) {
      setFailure(errorMessage(err, "Action failed."));
      return false;
    } finally {
      busyRef.current = null;
      setBusyAction(null);
    }
  };

  const selectSource = (next: PreviewSource) => {
    if (next === source) {
      void captureFrame(next);
      return;
    }
    preview.current = { busy: false, source: next, hash: undefined };
    setSource(next);
    setScreenShot(null);
    frameAtRef.current = 0;
    setFrameAt(0);
    setPreviewLayout({ width: 0, height: 0 });
    setPreviewError(null);
    setControlError(null);
    setArmed(false);
    setTyped("");
    setCapturing(false);
    void captureFrame(next);
  };

  const sendDesktopInput = async (
    session: ComputerSessionSummary,
    handoffId: string,
    control: string | undefined,
    coords: { x: number; y: number } | undefined,
    text?: string,
  ): Promise<boolean> => {
    if (busyRef.current) return false;
    if (Date.now() - frameAtRef.current > PREVIEW_FRESH_MS) {
      setArmed(false);
      setControlError("Wait for a fresh desktop image. Refresh the view and check the screen before trying again.");
      return false;
    }
    if (!screenShot || screenShot.source !== "desktop") {
      setControlError("Switch to Desktop view to use desktop controls.");
      return false;
    }
    if (control === "type") {
      if (!screenShot.direct) {
        setControlError("Typing requires a direct connection.");
        return false;
      }
      if (!text || !text.trim()) return false;
    } else if (!control && !coords) {
      return false;
    }
    const clickId = newClickId();
    setControlError(null);
    if (control !== "type") setArmed(false);
    return runAction(
      control === "type" ? "type" : "control",
      async () => {
        if (control === "type") {
          await client.typeDuringHandoff(session.id, handoffId, clickId, text ?? "");
        } else {
          await client.clickDuringHandoff(
            session.id,
            handoffId,
            clickId,
            control ? 0 : coords?.x ?? 0,
            control ? 0 : coords?.y ?? 0,
            control,
          );
        }
      },
      (message) => {
        setControlError(message);
        if (control !== "type") setArmed(false);
      },
      () => {
        if (control === "type") setTyped("");
        refreshPreviewNow("desktop");
      },
    );
  };

  const screenUri = useMemo(
    () => screenShot?.data ? `data:${screenShot.mime || "image/jpeg"};base64,${screenShot.data}` : null,
    [screenShot],
  );
  const imageSize = useMemo(
    () => screenShot?.source === "desktop" && screenShot.data
      ? imageDimensions(screenShot.data)
      : null,
    [screenShot?.source, screenShot?.data],
  );
  const desktopPreview = source === "desktop" && screenShot?.source === "desktop";
  const isDirect = screenShot?.direct === true;
  const canControlDesktop = Boolean(
    activeWait
    && activeHandoff
    && activeHandoff.category !== "secret"
    && desktopPreview
    && screenShot?.data
    && imageSize
    && previewLayout.width > 0
    && previewLayout.height > 0,
  );
  const extConnected = Boolean(status?.chrome_extension_connected || status?.chrome_extension?.connected);
  const extPaused = Boolean(status?.chrome_extension_paused || status?.chrome_extension?.paused);
  const extTabs = status?.chrome_extension_tabs ?? status?.chrome_extension?.tab_count ?? 0;
  const virtualInfo = status?.virtual_desktop ?? null;
  const virtualAvailable = virtualInfo ? virtualInfo.available !== false : true;
  const virtualHint = virtualInfo?.install_hint ?? null;

  const handlePreviewPress = (event?: {
    nativeEvent?: { locationX?: number; locationY?: number };
  }) => {
    if (!armed || busyRef.current || !activeWait || !activeHandoff || activeHandoff.category === "secret") return;
    const locationX = event?.nativeEvent?.locationX;
    const locationY = event?.nativeEvent?.locationY;
    if (typeof locationX !== "number" || typeof locationY !== "number") return;
    if (!screenShot || screenShot.source !== "desktop" || !imageSize
      || previewLayout.width <= 0 || previewLayout.height <= 0) {
      setControlError("Wait for the desktop image before sending a click.");
      return;
    }
    if (Date.now() - frameAtRef.current > PREVIEW_FRESH_MS) {
      setArmed(false);
      setControlError("Wait for a fresh desktop image. Refresh the view and check the screen before trying again.");
      return;
    }
    const scale = Math.min(
      previewLayout.width / imageSize.width,
      previewLayout.height / imageSize.height,
    );
    if (!(scale > 0)) return;
    const drawnWidth = imageSize.width * scale;
    const drawnHeight = imageSize.height * scale;
    const offsetX = (previewLayout.width - drawnWidth) / 2;
    const offsetY = (previewLayout.height - drawnHeight) / 2;
    const nx = (locationX - offsetX) / drawnWidth;
    const ny = (locationY - offsetY) / drawnHeight;
    if (!(nx >= 0 && nx <= 1 && ny >= 0 && ny <= 1)) {
      setControlError("Tap inside the desktop image.");
      return;
    }
    setArmed(false);
    void sendDesktopInput(activeWait, activeHandoff.id, undefined, {
      x: Math.round(nx * 999),
      y: Math.round(ny * 999),
    });
  };

  const sendControl = (control: string) => {
    if (!activeWait || !activeHandoff || !canReturn || activeHandoff.category === "secret") return;
    setArmed(false);
    void sendDesktopInput(activeWait, activeHandoff.id, control, { x: 0, y: 0 });
  };

  const sendTyped = () => {
    if (!activeWait || !activeHandoff || !canReturn || activeHandoff.category === "secret") return;
    if (!screenShot?.direct) {
      setControlError("Typing requires a direct connection.");
      return;
    }
    const text = typed.replace(/[\r\n]+/g, " ");
    if (!text.trim()) return;
    void sendDesktopInput(activeWait, activeHandoff.id, "type", { x: 0, y: 0 }, text);
  };

  const toggleComputer = () => {
    if (!status) return;
    setAccessError(null);
    const next = !status.enabled;
    void runAction(
      "toggle",
      () => client.setComputerEnabled(next),
      setAccessError,
      () => {
        if (next) {
          if (!secretRef.current) refreshPreviewNow(source);
        } else {
          preview.current = { busy: false, source: preview.current.source, hash: undefined };
          frameAtRef.current = 0;
          setFrameAt(0);
          setPreviewLayout({ width: 0, height: 0 });
          setScreenShot(null);
          setCapturing(false);
          setArmed(false);
          setTyped("");
        }
      },
    );
  };

  const toggleMode = () => {
    if (!status) return;
    const next: "host" | "virtual" = status.mode === "virtual" ? "host" : "virtual";
    if (next === "virtual" && !virtualAvailable) return;
    setAccessError(null);
    void runAction(
      "mode",
      () => client.setComputerMode(next),
      setAccessError,
      () => {
        if (!secretRef.current) refreshPreviewNow(source);
      },
    );
  };

  const runDexter = () => {
    if (!dexter?.installed) return;
    setDexterError(null);
    if (dexter.running) {
      void runAction("dexter", async () => { await client.stopDexter(); }, setDexterError);
      return;
    }
    void runAction("dexter", async () => { await client.startDexter(); }, setDexterError);
  };

  const sendTask = async () => {
    const text = prompt.trim();
    if (!text || busyRef.current) return;
    busyRef.current = "send";
    setBusyAction("send");
    setMessageError(null);
    try {
      await client.converseBot(text);
      setPrompt("");
      await loadStatus();
    } catch (err) {
      setMessageError(errorMessage(err, "Could not start computer task."));
    } finally {
      busyRef.current = null;
      setBusyAction(null);
    }
  };

  const runHandoffAction = (
    sess: ComputerSessionSummary,
    key: string,
    fn: () => Promise<void>,
    refreshPreview: boolean,
  ) => {
    setHandoffErrors((prev) => {
      if (!(sess.id in prev)) return prev;
      const next = { ...prev };
      delete next[sess.id];
      return next;
    });
    void runAction(
      `handoff-${sess.id}-${key}`,
      fn,
      (message) => setHandoffErrors((prev) => ({ ...prev, [sess.id]: message })),
      () => {
        setReplyNotes((prev) => {
          if (!(sess.id in prev)) return prev;
          const next = { ...prev };
          delete next[sess.id];
          return next;
        });
        if (activeWait?.id === sess.id) {
          setArmed(false);
          setTyped("");
          setControlError(null);
        }
        if (refreshPreview && !secretRef.current) {
          preview.current = { busy: false, source: preview.current.source, hash: undefined };
          frameAtRef.current = 0;
          setFrameAt(0);
          setPreviewLayout({ width: 0, height: 0 });
          setScreenShot(null);
          setCapturing(false);
          setArmed(false);
          setTyped("");
          void captureFrame(source);
        }
      },
    );
  };

  const diagnostics = useMemo(() => {
    if (!status) return [] as string[];
    const lines = [
      `Connection: ${client.transportMeta.tier}${client.profile.online ? "" : " · offline"}`,
      `Display: ${status.display || "not detected"}${status.display_scale ? ` · scale ${status.display_scale}x` : ""}`,
      `Screen capture: ${status.screenshot_backend || "not installed"}`,
      `Pointer: ${status.pointer_backend || "not installed"}`,
      `Keyboard: ${status.keyboard_backend || "not installed"}`,
      `Windows: ${status.window_backend || "not installed"}`,
      `Clipboard: ${status.clipboard_backend || "not installed"}`,
    ];
    const virtual = status.virtual_desktop;
    const virtualLine = !virtual
      ? "not reported"
      : virtual.available === false
        ? "unavailable"
        : virtual.running
          ? `available · running${virtual.display ? ` on ${virtual.display}` : ""}${virtual.width && virtual.height ? ` (${virtual.width}×${virtual.height})` : ""}`
          : "available";
    lines.push(
      `Virtual desktop: ${virtualLine}${virtual?.install_hint ? ` · ${virtual.install_hint}` : ""}`,
    );
    if (status.wayland) {
      lines.push(
        `Wayland: ${status.wayland} · Remote Desktop ${status.wayland_remote_connected ? "connected" : "not granted"}`,
      );
    }
    if (status.install_hint) lines.push(`Install desktop tools: ${status.install_hint}`);
    return lines;
  }, [client, status]);

  return (
    <ScrollView
      style={[ui.flex, { backgroundColor: theme.bg }]}
      contentContainerStyle={styles.body}
      refreshControl={
        <RefreshControl
          refreshing={loading}
          onRefresh={() => {
            refreshProbe((n) => n + 1);
            setClock(Date.now());
            void Promise.all([
              loadStatus(),
              hasSecretWaiting ? Promise.resolve() : captureFrame(source),
            ]);
          }}
          tintColor={theme.ink}
        />
      }
    >
      {waitingSessions.length > 0 && (
        <View style={[styles.section, { borderColor: theme.line }]}>
          <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Waiting for you</Text>
          {waitingSessions.map((sess) => {
            const h = sess.handoff!;
            const note = replyNotes[sess.id] ?? "";
            const hasOptions = Boolean(h.options && h.options.length > 0);
            const secret = h.category === "secret";
            const needsReturn = h.category === "blocked" && !hasOptions;
            const sessError = handoffErrors[sess.id];
            return (
              <View key={sess.id} style={[styles.handoffBlock, { borderColor: theme.line }]}>
                <Text style={[ui.meta, { color: theme.muted }]} numberOfLines={2}>
                  {[sess.bot_name || "Taskmaster", sess.task].filter(Boolean).join(" · ")}
                </Text>
                <Text style={[styles.handoffReason, { color: theme.ink }]}>{h.reason}</Text>
                {h.instructions ? (
                  <Text style={[ui.meta, { color: theme.muted }]}>{h.instructions}</Text>
                ) : null}
                {secret ? (
                  <Text style={[ui.meta, { color: theme.muted }]}>
                    Enter secrets on your computer. They never pass through the relay.
                  </Text>
                ) : hasOptions ? (
                  <View style={styles.actionsRow}>
                    {h.options!.map((option, optionIndex) => (
                      <Action
                        key={`${sess.id}-${optionIndex}-${option}`}
                        theme={theme}
                        label={option}
                        disabled={busyAction !== null}
                        onPress={() => runHandoffAction(
                          sess,
                          `option-${optionIndex}`,
                          async () => {
                            await client.resumeComputerSession(sess.id, option, h.id);
                          },
                          true,
                        )}
                      />
                    ))}
                  </View>
                ) : needsReturn ? (
                  <>
                    <Text style={[ui.meta, { color: theme.muted }]}>
                      Complete the step on the desktop, then return control so the bot can continue.
                    </Text>
                    <View style={styles.actionsRow}>
                      <Action
                        theme={theme}
                        label="Return control to bot"
                        disabled={busyAction !== null}
                        onPress={() => runHandoffAction(
                          sess,
                          "return",
                          async () => {
                            await client.resumeComputerSession(sess.id, undefined, h.id);
                          },
                          true,
                        )}
                      />
                    </View>
                  </>
                ) : (
                  <>
                    <TextInput
                      value={note}
                      onChangeText={(text) => setReplyNotes((prev) => ({ ...prev, [sess.id]: text }))}
                      placeholder="Message Taskmaster…"
                      placeholderTextColor={theme.muted}
                      style={[styles.input, { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surface }]}
                    />
                    <View style={styles.actionsRow}>
                      <Action
                        theme={theme}
                        label={busyAction === `handoff-${sess.id}-reply` ? "Sending…" : "Send reply"}
                        disabled={busyAction !== null || !note.trim()}
                        onPress={() => runHandoffAction(
                          sess,
                          "reply",
                          async () => {
                            const text = note.trim();
                            if (!text) return;
                            await client.resumeComputerSession(sess.id, text, h.id);
                          },
                          true,
                        )}
                      />
                    </View>
                  </>
                )}
                <View style={styles.actionsRow}>
                  {onOpenSession && (
                    <Action theme={theme} label="Open session" onPress={() => onOpenSession(sess)} />
                  )}
                  <Action
                    theme={theme}
                    label={busyAction === `handoff-${sess.id}-stop` ? "Stopping…" : "Stop task"}
                    disabled={busyAction !== null}
                    onPress={() => runHandoffAction(
                      sess,
                      "stop",
                      async () => {
                        await client.cancelComputerSession(sess.id, { singleAttempt: true });
                      },
                      false,
                    )}
                  />
                </View>
                {sessError ? (
                  <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>
                    {sessError}
                  </Text>
                ) : null}
              </View>
            );
          })}
        </View>
      )}

      <View style={[styles.section, { borderColor: theme.line }]}>
        <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Computer access</Text>
        {statusError ? (
          <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{statusError}</Text>
        ) : null}
        <Text style={[ui.meta, { color: theme.muted }]}>
          {status
            ? `Desktop: ${status.enabled ? "On" : "Off"} · Mode: ${status.mode === "virtual" ? "Virtual desktop" : "My screen"}`
            : "Checking computer status…"}
        </Text>
        {status?.wayland && !status.wayland_remote_connected ? (
          <Text style={[ui.meta, { color: theme.muted }]}>
            Wayland cursor permission needed · see Diagnostics for guidance.
          </Text>
        ) : null}
        {virtualInfo && virtualInfo.available === false ? (
          <Text style={[ui.meta, { color: theme.muted }]}>
            {`Virtual desktop unavailable${virtualHint ? ` · ${virtualHint}` : ""}`}
          </Text>
        ) : null}
        <Text style={[ui.meta, { color: theme.muted }]}>
          {extConnected
            ? `Chrome extension: ${extPaused ? "Paused" : "Connected"} · ${extTabs} ${extTabs === 1 ? "tab" : "tabs"}`
            : "Chrome extension: Not connected"}
        </Text>
        {dexter && (
          <Text style={[ui.meta, { color: theme.muted }]}>
            {`Dexter-1 motor: ${dexter.running ? "Running" : dexter.installed ? "Ready (auto-starts)" : "Not installed"}`}
          </Text>
        )}
        {t3Code && (
          <Text style={[ui.meta, { color: theme.muted }]}>
            {`T3 Code: ${t3Code.connection_error || (t3Code.mcp_reachable && t3Code.discovered_tools?.length ? "Connected · MCP verified" : t3Code.installed ? "Installed" : "Not detected")}`}
          </Text>
        )}

        <View style={styles.actionsRow}>
          <Action
            theme={theme}
            label={busyAction === "toggle" ? "Working…" : status?.enabled ? "Turn off" : "Turn on"}
            disabled={busyAction !== null || !status}
            onPress={toggleComputer}
          />
          <Action
            theme={theme}
            label={status?.mode === "virtual" ? "Use my screen" : "Use virtual"}
            disabled={busyAction !== null || !status || (status.mode !== "virtual" && !virtualAvailable)}
            onPress={toggleMode}
          />
          {extConnected && (
            <Action
              theme={theme}
              label={extPaused ? "Resume Chrome" : "Pause Chrome"}
              disabled={busyAction !== null}
              onPress={() => {
                setAccessError(null);
                void runAction("ext", () => client.setExtensionPaused(!extPaused), setAccessError);
              }}
            />
          )}
          {dexter?.installed && (
            <Action
              theme={theme}
              label={dexter.running ? "Stop Dexter" : "Start Dexter"}
              disabled={busyAction !== null}
              onPress={runDexter}
            />
          )}
        </View>
        {accessError ? (
          <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{accessError}</Text>
        ) : null}
        {dexter?.installed && (
          <View style={{ gap: 6, marginTop: 8 }}>
            <TextInput
              value={dexterCmd}
              onChangeText={setDexterCmd}
              placeholder="Direct Dexter-1 instruction (e.g. Click Settings)…"
              placeholderTextColor={theme.muted}
              style={[styles.input, { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surface }]}
            />
            <View style={styles.actionsRow}>
              <Action
                theme={theme}
                label={busyAction === "dexter-run" ? "Running Dexter…" : "Run with Dexter"}
                disabled={busyAction !== null || !dexterCmd.trim()}
                onPress={() => {
                  const instruction = dexterCmd.trim();
                  setDexterError(null);
                  setDexterTrace(null);
                  void runAction(
                    "dexter-run",
                    async () => {
                      const res = await client.runDexterAction(instruction);
                      setDexterTrace(res.result || "Dexter action completed.");
                      setDexterCmd("");
                    },
                    setDexterError,
                  );
                }}
              />
            </View>
            {dexterTrace ? (
              <Text style={[ui.meta, { color: theme.muted }]}>{dexterTrace}</Text>
            ) : null}
            {dexterError ? (
              <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{dexterError}</Text>
            ) : null}
          </View>
        )}

        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded: showDiagnostics }}
          onPress={() => setShowDiagnostics((value) => !value)}
          style={styles.diagToggle}
        >
          <Text style={[ui.meta, { color: theme.muted }]}>
            {showDiagnostics ? "Hide diagnostics" : "Show diagnostics"}
          </Text>
        </Pressable>
        {showDiagnostics && (
          <View style={[styles.diagnostics, { borderColor: theme.line, backgroundColor: theme.surface }]}>
            {diagnostics.map((line, index) => (
              <Text key={index} selectable style={[styles.diagLine, { color: theme.muted }]}>
                {line}
              </Text>
            ))}
            {status?.wayland && !status.wayland_remote_connected ? (
              <Text selectable style={[styles.diagLine, { color: theme.muted }]}>
                Wayland guidance: on your computer open Taskmaster → Computer and click Grant cursor.
                In the Remote Desktop dialog, click your display card, turn on "Allow Remote Interaction",
                then click Share.
              </Text>
            ) : null}
            {!status && <Text style={[styles.diagLine, { color: theme.muted }]}>Diagnostics unavailable.</Text>}
          </View>
        )}
      </View>

      {hasSecretWaiting ? (
        <View style={[styles.section, { borderColor: theme.line }]}>
          <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Live view</Text>
          <Text style={[ui.meta, { color: theme.muted }]}>
            Desktop preview and remote controls are hidden while Taskmaster waits for a secret.
            Enter secrets on your computer.
          </Text>
        </View>
      ) : (
        <View style={[styles.section, { borderColor: theme.line }]}>
          <View style={[ui.row, { justifyContent: "space-between", alignItems: "center" }]}>
            <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Live view</Text>
            <View style={styles.actionsRow}>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: source === "desktop" }}
                disabled={capturing}
                onPress={() => selectSource("desktop")}
                style={[styles.tabToggle, source === "desktop" && { borderBottomColor: theme.ink }]}
              >
                <Text style={[ui.meta, { color: source === "desktop" ? theme.ink : theme.muted }]}>Desktop</Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: source === "chrome" }}
                disabled={capturing}
                onPress={() => selectSource("chrome")}
                style={[styles.tabToggle, source === "chrome" && { borderBottomColor: theme.ink }]}
              >
                <Text style={[ui.meta, { color: source === "chrome" ? theme.ink : theme.muted }]}>Chrome tab</Text>
              </Pressable>
            </View>
          </View>

          <View style={styles.actionsRow}>
            <Action
              theme={theme}
              label={capturing ? "Refreshing…" : "Refresh view"}
              disabled={capturing}
              onPress={() => void captureFrame(source)}
            />
            <Action
              theme={theme}
              label={autoRefresh ? "Auto: on" : "Auto: off"}
              onPress={() => setAutoRefresh((value) => !value)}
            />
          </View>

          {screenShot?.title || screenShot?.url ? (
            <Text numberOfLines={1} style={[ui.meta, { color: theme.muted }]}>
              {[screenShot.title, screenShot.url].filter(Boolean).join(" · ")}
            </Text>
          ) : null}
          {screenShot?.stale ? (
            <Text style={[ui.meta, { color: theme.muted }]}>Chrome snapshot may be stale.</Text>
          ) : null}

          {screenUri ? (
            <View style={[styles.previewBox, { borderColor: theme.line }]}>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={armed ? "Tap desktop once to send one click" : "Computer desktop preview"}
                onPress={(event?: any) => handlePreviewPress(event)}
                style={styles.previewInner}
                {...({
                  onLayout: (event: any) => {
                    const width = event?.nativeEvent?.layout?.width;
                    const height = event?.nativeEvent?.layout?.height;
                    if (typeof width === "number" && typeof height === "number") {
                      setPreviewLayout((prev) => (
                        prev.width === width && prev.height === height ? prev : { width, height }
                      ));
                    }
                  },
                } as any)}
              >
                <Image
                  source={{ uri: screenUri }}
                  style={styles.previewImg}
                  resizeMode="contain"
                />
                {armed && (
                  <View
                    style={[styles.armedOverlay, { borderColor: theme.ink }]}
                    {...({ pointerEvents: "none" } as any)}
                  >
                    <View style={[styles.armedBadge, { backgroundColor: theme.bg, borderColor: theme.line }]}>
                      <Text style={[ui.meta, { color: theme.ink }]}>Tap once to send one click</Text>
                    </View>
                  </View>
                )}
              </Pressable>
            </View>
          ) : (
            <View style={[styles.emptyPreview, { borderColor: theme.line }]}>
              {capturing ? (
                <ActivityIndicator color={theme.ink} />
              ) : (
                <Text style={[ui.meta, { color: theme.muted }]}>
                  Tap Refresh view to capture your {source === "chrome" ? "active Chrome tab" : "desktop screen"}.
                </Text>
              )}
            </View>
          )}
          {previewError ? (
            <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{previewError}</Text>
          ) : null}

          {activeWait && activeHandoff && activeHandoff.category !== "secret" && (
            <View style={[styles.controlBlock, { borderColor: theme.line }]}>
              <Text style={[ui.meta, { color: theme.muted }]} numberOfLines={2}>
                {`Desktop controls · ${activeWait.bot_name || "Taskmaster"}: ${activeWait.task}`}
              </Text>
              {!desktopPreview && (
                <Text style={[ui.meta, { color: theme.muted }]}>
                  Switch to Desktop view to use desktop controls.
                </Text>
              )}
              {desktopPreview && !frameFresh && (
                <Text style={[ui.meta, { color: theme.muted }]}>
                  Refresh view for a fresh desktop image before sending controls.
                </Text>
              )}
              {desktopPreview && screenUri ? (
                <View style={styles.actionsRow}>
                  <Action
                    theme={theme}
                    label={armed ? "Tap desktop once · Cancel" : "Send one click"}
                    selected={armed}
                    disabled={busyAction !== null || !canControlDesktop || !frameFresh || !imageSize}
                    onPress={() => {
                      setControlError(null);
                      setArmed((value) => !value);
                    }}
                  />
                </View>
              ) : null}
              {armed ? (
                <Text style={[ui.meta, { color: theme.muted }]}>
                  Tap the desktop image once to send a single click. Check the new image before sending another.
                </Text>
              ) : null}
              {canReturn ? (
                <>
                  <Text style={[ui.meta, { color: theme.muted }]}>
                    Blocked step: use scroll or keys, then return control when done.
                  </Text>
                  <View style={styles.actionsRow}>
                    {CONTROL_KEYS.map(({ label, control }) => (
                      <Action
                        key={control}
                        theme={theme}
                        label={label}
                        disabled={busyAction !== null || !canControlDesktop || !frameFresh}
                        onPress={() => sendControl(control)}
                      />
                    ))}
                  </View>
                  {isDirect ? (
                    <>
                      <View style={styles.typingRow}>
                        <TextInput
                          value={typed}
                          onChangeText={(text) => setTyped(text.replace(/[\r\n]+/g, " ").slice(0, 256))}
                          placeholder="Text only · no passwords"
                          placeholderTextColor={theme.muted}
                          editable={busyAction === null && canControlDesktop && frameFresh}
                          autoCapitalize="none"
                          autoCorrect={false}
                          style={[styles.input, ui.flex, { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surface }]}
                        />
                        <Action
                          theme={theme}
                          label={busyAction === "type" ? "Typing…" : "Type"}
                          disabled={busyAction !== null || !canControlDesktop || !frameFresh || !typed.trim()}
                          onPress={sendTyped}
                        />
                      </View>
                      <Text style={[ui.meta, { color: theme.muted }]}>
                        Direct connection only. Typing does not press Enter. Never send secrets.
                      </Text>
                    </>
                  ) : (
                    <Text style={[ui.meta, { color: theme.muted }]}>
                      Typing is available only on a direct connection.
                    </Text>
                  )}
                </>
              ) : null}
            </View>
          )}

          {activeRunning && screenShot && source === "desktop" && (
            <View style={[styles.controlBlock, { borderColor: theme.line }]}>
              <Text style={[ui.meta, { color: theme.muted }]} numberOfLines={2}>
                {`Running · ${activeRunning.bot_name || "Taskmaster"}: ${sessionStatusLine(activeRunning)}`}
              </Text>
              <View style={styles.actionsRow}>
                <Action
                  theme={theme}
                  label={
                    busyAction === "takeover"
                      ? "Requesting…"
                      : takeoverPendingFor === activeRunning.id
                        ? "Cancel request"
                        : "Request control"
                  }
                  disabled={busyAction !== null}
                  onPress={() => {
                    const id = activeRunning.id;
                    const pending = takeoverPendingFor === id;
                    setControlError(null);
                    void runAction(
                      "takeover",
                      () => client.requestDesktopControl(id, !pending),
                      setControlError,
                      () => setTakeoverPendingFor(pending ? null : id),
                    );
                  }}
                />
                {onOpenSession && (
                  <Action
                    theme={theme}
                    label="Open session"
                    onPress={() => onOpenSession(activeRunning)}
                  />
                )}
              </View>
              {takeoverPendingFor === activeRunning.id && (
                <Text style={[ui.meta, { color: theme.muted }]}>
                  Waiting up to 60 seconds for the next desktop action. You can cancel this request.
                </Text>
              )}
            </View>
          )}

          {controlError ? (
            <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{controlError}</Text>
          ) : null}
        </View>
      )}

      <View style={[styles.section, { borderColor: theme.line }]}>
        <View style={[ui.row, { justifyContent: "space-between", alignItems: "center" }]}>
          <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Message Taskmaster</Text>
          {onOpenBots && <Action theme={theme} label="Open Bots" onPress={onOpenBots} />}
        </View>
        {activeRunning && (
          <View style={[ui.row, { justifyContent: "space-between", alignItems: "center" }]}>
            <Text style={[ui.meta, { color: theme.muted }]} numberOfLines={2}>
              Active: {sessionStatusLine(activeRunning)}
            </Text>
            {onOpenSession && (
              <Action theme={theme} label="Open session" onPress={() => onOpenSession(activeRunning)} />
            )}
          </View>
        )}
        <TextInput
          value={prompt}
          onChangeText={setPrompt}
          placeholder="Ask Taskmaster to open a tab, check email, or run a desktop task…"
          placeholderTextColor={theme.muted}
          multiline
          style={[styles.promptInput, { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surface }]}
        />
        <View style={styles.actionsRow}>
          <Action
            theme={theme}
            label={busyAction === "send" ? "Sending…" : "Send task"}
            disabled={!prompt.trim() || busyAction !== null}
            onPress={() => void sendTask()}
          />
        </View>
        {messageError ? (
          <Text accessibilityRole="alert" style={[ui.meta, { color: theme.diffDelInk }]}>{messageError}</Text>
        ) : null}
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  body: { padding: 16, gap: 16 },
  section: { gap: 10, paddingBottom: 14, borderBottomWidth: StyleSheet.hairlineWidth },
  actionsRow: { flexDirection: "row", flexWrap: "wrap", gap: 8, alignItems: "center" },
  handoffBlock: { gap: 8, paddingTop: 8, borderTopWidth: StyleSheet.hairlineWidth },
  handoffReason: { fontSize: 15, fontWeight: "600" },
  tabToggle: { paddingVertical: 4, paddingHorizontal: 6, borderBottomWidth: 2, borderBottomColor: "transparent" },
  previewBox: {
    width: "100%",
    height: 220,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    overflow: "hidden",
  },
  previewInner: { width: "100%", height: "100%" },
  previewImg: { width: "100%", height: "100%" },
  armedOverlay: {
    position: "absolute",
    top: 0,
    left: 0,
    right: 0,
    bottom: 0,
    borderWidth: 2,
    alignItems: "center",
    justifyContent: "flex-start",
    paddingTop: 8,
  },
  armedBadge: { borderWidth: StyleSheet.hairlineWidth, borderRadius: 6, paddingHorizontal: 8, paddingVertical: 4 },
  emptyPreview: {
    width: "100%",
    height: 150,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    alignItems: "center",
    justifyContent: "center",
    padding: 16,
  },
  controlBlock: {
    gap: 8,
    paddingTop: 10,
    borderTopWidth: StyleSheet.hairlineWidth,
    borderColor: "transparent",
  },
  typingRow: { flexDirection: "row", alignItems: "center", gap: 8 },
  diagToggle: { minHeight: 36, alignSelf: "flex-start", justifyContent: "center" },
  diagnostics: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    padding: 10,
    gap: 4,
  },
  diagLine: { fontSize: 12, lineHeight: 17, flexShrink: 1 },
  input: { borderWidth: StyleSheet.hairlineWidth, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 8, fontSize: 14 },
  promptInput: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    paddingHorizontal: 10,
    paddingVertical: 10,
    minHeight: 72,
    fontSize: 14,
    textAlignVertical: "top",
  },
});
