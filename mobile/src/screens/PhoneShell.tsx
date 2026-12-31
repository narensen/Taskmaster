import React, { useEffect, useMemo, useRef, useState } from "react";
import { AppState, BackHandler, Linking } from "react-native";
import * as Haptics from "expo-haptics";
import { WebView } from "react-native-webview";
import type { BotSummary, ComputerScreenSnapshot, ComputerSessionSummary, MachineProfile } from "../types";
import { getLocalVoiceNative } from "../../modules/taskmaster-local-voice";
import { phoneSession, phoneSessions } from "../phoneSessions";
import type { TaskmasterClient, StreamSubscription } from "../transport/client";
import type { SessionOpenRequest } from "../handoff";
import type { ThemePalette } from "../theme";
import { checkUpdate, installUpdate, pageWorks, updateState, usePage } from "../updates";
import { askBattery, askFullScreen, changeNotices, keepFaces, noticeState, setUp, tryCall } from "../notices";
import { CONTACT, PLAY, REPORT_URL, sendReport } from "../play";

const origin = "https://taskmaster.invalid/";
const isApp = (url: string) => url === origin || url === origin.slice(0, -1);
const methods = new Set([
  "cloudWorkspace",
  "listRuns",
  "listApprovals",
  "listRoutines",
  "runRoutine",
  "cancelRun",
  "decideApproval",
  "resumeComputerSession",
  "askComputerSession",
  "cancelComputerSession",
  "botProviders",
  "steerComputerSession",
  "startComputerSession",
  "captureComputerScreen",
  "getDexterStatus",
  "clickDuringHandoff",
  "requestDesktopControl",
  "typeDuringHandoff",
  "getT3CodeStatus",
  "prepareVoice",
  "converseBot",
  "getComputerSession",
  "talkComputerSession",
  "searchChats",
  "forgetLesson",
  "createRoutine",
  "toggleRoutine",
  "sendFile",
  "setAfk",
  "code",
]);
/** Settings of the phone itself, which the page shows. */
const phoneItself: Record<string, (arg: unknown) => Promise<unknown>> = {
  noticeState, changeNotices, setUp, askBattery, askFullScreen, tryCall, keepFaces, updateState, checkUpdate, installUpdate, report: (what) => sendReport(what, (url) => Linking.openURL(url)),
};
const touches: Record<string, () => Promise<void>> = {
  tick: () => Haptics.selectionAsync(),
  sent: () => Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light),
  good: () => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success),
  bad: () => Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error),
};
const colour = /^#[0-9a-f]{6}$/i;

export const PhoneShell = React.memo(function PhoneShell({
  client,
  machines,
  theme,
  action,
  open,
  onOpenConsumed,
  onTint,
  onBots,
  share,
  onShareConsumed,
  shown = true,
}: {
  client: TaskmasterClient;
  machines: MachineProfile[];
  theme: ThemePalette;
  action: (name: string, id?: string, title?: string) => void;
  /** Native Computer screen request to open a bot at an exact session. */
  open?: SessionOpenRequest | null;
  onOpenConsumed?: () => void;
  /** Every fresh list of bots and their turns, newest first. */
  onBots?: (bots: BotSummary[], sessions: ComputerSessionSummary[]) => void;
  /** Shared from another app, for the page to ask which bot it is for. */
  share?: { text: string; files: { id: string; name: string }[]; problem?: string } | null;
  onShareConsumed?: () => void;
  /** The page's colours at the top and at the bottom, for the bars around it. */
  onTint?: (top: string, bottom: string) => void;
  /** False while another screen is in front. The page then asks the computer for nothing. */
  shown?: boolean;
}) {
  const ref = useRef<WebView>(null);
  const page = usePage();
  /** The chat the page follows. Its stream is closed while nobody can see the page. */
  const sub = useRef<{ id: number; bot: string; working?: string; stream?: StreamSubscription } | null>(null);
  const desktop = useRef<{ id: number; stream: StreamSubscription } | null>(null);
  const pendingFrame = useRef<{ id: number; frame: ComputerScreenSnapshot } | null>(null);
  const frameTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The first open request travels in the embedded host payload so the web
  // workspace can boot directly into that exact conversation.
  const bootOpen = useRef<SessionOpenRequest | null>(open ?? null).current;
  const bootAcknowledged = useRef(false);
  const pageReady = useRef(false);
  /** How much is open on top of the page's first screen. Back closes that before it leaves the app. */
  const depth = useRef(0);
  const visible = useRef(shown);
  visible.current = shown;
  const follow = useRef((on: boolean) => {
    const chat = sub.current;
    if (!chat || on === !!chat.stream) return;
    chat.stream?.close();
    chat.stream = on ? current.current.subscribeBotMessages(chat.bot, { onMessage: (row) => reply(chat.id, row) }, chat.working) : undefined;
  }).current;
  useEffect(() => {
    follow(shown && AppState.currentState === "active");
    if (!pageReady.current) return;
    ref.current?.injectJavaScript(`window.dispatchEvent(new Event('${shown ? "pageshow" : "pagehide"}'));true;`);
  }, [shown, follow]);
  useEffect(() => {
    const back = BackHandler.addEventListener("hardwareBackPress", () => {
      if (!depth.current || !visible.current) return false;
      ref.current?.injectJavaScript("window.tmBack?.();true;");
      return true;
    });
    return () => back.remove();
  }, []);
  const pendingOpen = useRef<SessionOpenRequest | null>(null);
  const injectedNonce = useRef<number | null>(bootOpen?.nonce ?? null);
  function injectOpen(request: SessionOpenRequest) {
    // The page may still be starting. It then takes what was left for it.
    const what = JSON.stringify(request).replaceAll("<", "\\u003c");
    ref.current?.injectJavaScript(`window.tmOpenSession?window.tmOpenSession(${what}):window.tmLeft={...window.tmLeft,open:${what}};true;`);
  }
  useEffect(() => {
    if (!bootOpen || bootAcknowledged.current) return;
    bootAcknowledged.current = true;
    onOpenConsumed?.();
  }, [bootOpen, onOpenConsumed]);
  useEffect(() => {
    if (!open || open === bootOpen || open.nonce === injectedNonce.current) return;
    if (pageReady.current) {
      injectedNonce.current = open.nonce;
      injectOpen(open);
      onOpenConsumed?.();
    } else {
      pendingOpen.current = open;
    }
  }, [open, bootOpen, onOpenConsumed]);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    if (!share || !ready) return;
    const what = JSON.stringify(share).replaceAll("<", "\\u003c");
    ref.current?.injectJavaScript(`window.tmShare?window.tmShare(${what}):window.tmLeft={...window.tmLeft,share:${what}};true;`);
    onShareConsumed?.();
  }, [share, ready, onShareConsumed]);
  function clearPendingFrame() {
    pendingFrame.current = null;
    if (frameTimer.current) {
      clearTimeout(frameTimer.current);
      frameTimer.current = null;
    }
  }
  useEffect(() => () => {
    desktop.current?.stream.close();
    desktop.current = null;
    sub.current?.stream?.close();
    sub.current = null;
    clearPendingFrame();
  }, [client.profile.id]);
  useEffect(() => {
    const listener = AppState.addEventListener("change", state => {
      if (state === "active") {
        follow(visible.current);
        if (visible.current) ref.current?.injectJavaScript("window.dispatchEvent(new Event('pageshow'));true;");
        return;
      }
      follow(false);
      desktop.current?.stream.close();
      desktop.current = null;
      clearPendingFrame();
      ref.current?.injectJavaScript("window.dispatchEvent(new Event('pagehide'));true;");
    });
    return () => listener.remove();
  }, []);
  const current = useRef(client);
  current.current = client;
  // Keep credentials in the native client. A token refresh must not remount chat.
  const hosts = JSON.stringify({
    nativeVoice: true,
    code: true,
    forgets: true,
    updates: Boolean(getLocalVoiceNative()?.fetchedApp),
    faces: Boolean(getLocalVoiceNative()?.keepFace),
    reports: Boolean(CONTACT || REPORT_URL),
    play: PLAY,
    active: client.profile.id,
    hosts: machines.map((m) => ({
      id: m.id,
      name: m.name,
      direct: !!m.token,
      cloud: !!m.supabaseMachineId,
    })),
    ...(bootOpen ? { open: bootOpen } : {}),
  }).replaceAll("<", "\\u003c");
  const source = useMemo(
    () => ({
      html: page.html.replace("__TM_HOST__", () => hosts),
      baseUrl: origin,
    }),
    [hosts, page],
  );
  function reply(id: number, value?: unknown, error?: string) {
    ref.current?.injectJavaScript(
      "window.tmReceive?.(" + JSON.stringify({ id, value, error }) + ");true;",
    );
  }
  // Coalesce frames to the latest one every 150 ms (~6-7 FPS) so a slow WebView never queues
  // seconds of stale screenshots in memory.
  function replyFrame(id: number, frame: ComputerScreenSnapshot | null) {
    if (!frame) {
      clearPendingFrame();
      reply(id, null);
      return;
    }
    pendingFrame.current = { id, frame };
    if (frameTimer.current) return;
    frameTimer.current = setTimeout(() => {
      frameTimer.current = null;
      const next = pendingFrame.current;
      pendingFrame.current = null;
      if (next) reply(next.id, next.frame);
    }, 150);
  }
  async function receive(raw: string) {
    const { action: name, args, id } = JSON.parse(raw);
    if (!Array.isArray(args) || typeof name !== "string") return;
    const api = current.current;
    if (name === "haptic") {
      void touches[String(args[0])]?.().catch(() => {});
    } else if (name === "depth") {
      depth.current = Number(args[0]) || 0;
    } else if (name === "tint") {
      if (colour.test(args[0]) && colour.test(args[1])) onTint?.(args[0], args[1]);
    } else if (name === "link") {
      // Only what the person tapped in a reply, and only the web.
      if (typeof args[0] === "string" && /^https?:\/\//i.test(args[0])) void Linking.openURL(args[0]).catch(() => {});
    } else if (name === "watchDesktop" && Number.isSafeInteger(args[0])) {
      if (AppState.currentState !== "active") return;
      desktop.current?.stream.close();
      const watch = args[0];
      desktop.current = {id: watch, stream: api.subscribeDesktop(
        frame => replyFrame(watch, frame), () => replyFrame(watch, null), typeof args[1] === "string" ? args[1] : undefined,
      )};
    } else if (name === "stopDesktop") {
      if (desktop.current?.id === args[0]) {
        desktop.current?.stream.close();
        clearPendingFrame();
      }
    } else if (name === "subscribe") {
      sub.current?.stream?.close();
      sub.current = { id: args[1], bot: args[0], working: typeof args[2] === "string" ? args[2] : undefined };
      follow(visible.current && AppState.currentState === "active");
    } else if (name === "unsubscribe") {
      const current = sub.current;
      if (current && current.id === args[0]) {
        current.stream?.close();
        sub.current = null;
      }
    } else if (Object.hasOwn(phoneItself, name) && Number.isSafeInteger(id)) {
      try {
        reply(id, await phoneItself[name]!(args[0]));
      } catch (e) {
        reply(id, undefined, e instanceof Error ? e.message : "Request failed.");
      }
    } else if (methods.has(name) && Number.isSafeInteger(id)) {
      try {
        if (name === "cloudWorkspace") {
          pageWorks();
          const now = await api.workspace();
          onBots?.(now.bots, now.sessions);
          if (now.route === "cloud") reply(id, now);
          else reply(id, { ...now, sessions: phoneSessions(now.sessions) });
        } else {
          // How far a file is, at most ten times a second.
          let last = 0;
          if (name === "sendFile") args.splice(2, args.length, (part: number) => {
            if (part < 1 && Date.now() - last < 100) return;
            last = Date.now();
            ref.current?.injectJavaScript(`window.tmPart?.(${id},${Number(part) || 0});true;`);
          });
          const fn = api[name as keyof TaskmasterClient];
          if (typeof fn !== "function") throw Error("Unsupported action");
          const value = await Reflect.apply(fn, api, args);
          reply(id, name === "getComputerSession" ? phoneSession(value as ComputerSessionSummary) : value);
        }
      } catch (e) {
        reply(
          id,
          undefined,
          e instanceof Error ? e.message : "Request failed.",
        );
      }
    } else if (
      [
        "pair",
        "switch",
        "forget",
        "devices",
        "menu",
        "assistant",
        "voice",
        "persona",
        "alerts",
        "advanced",
      ].includes(name)
    ) {
      action(name, args[0], typeof args[1] === "string" ? args[1] : undefined);
    }
  }
  return (
    <WebView
      ref={ref}
      source={source}
      style={{ flex: 1, backgroundColor: theme.bg }}
      originWhitelist={["*"]}
      javaScriptCanOpenWindowsAutomatically={false}
      allowFileAccess={false}
      onShouldStartLoadWithRequest={(req) =>
        isApp(req.url) || req.url === "about:blank"
      }
      onMessage={(e) => {
        if (isApp(e.nativeEvent.url))
          void receive(e.nativeEvent.data).catch(() => {});
      }}
      overScrollMode="never"
      textZoom={100}
      onRenderProcessGone={() => ref.current?.reload()}
      onLoadStart={() => { depth.current = 0; pageReady.current = false; setReady(false); }}
      onLoadEnd={() => {
        pageReady.current = true;
        setReady(true);
        const pending = pendingOpen.current;
        if (!pending) return;
        pendingOpen.current = null;
        if (pending.nonce !== injectedNonce.current) {
          injectedNonce.current = pending.nonce;
          injectOpen(pending);
        }
        onOpenConsumed?.();
      }}
      mediaPlaybackRequiresUserAction={false}
      setSupportMultipleWindows={false}
    />
  );
});
