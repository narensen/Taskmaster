import React, { useEffect, useMemo, useRef } from "react";
import { AppState } from "react-native";
import { WebView } from "react-native-webview";
import type { ComputerScreenSnapshot, MachineProfile } from "../types";
import type { TaskmasterClient, StreamSubscription } from "../transport/client";
import type { SessionOpenRequest } from "../handoff";
import type { ThemePalette } from "../theme";

const bundle: { html: string } = require("../../phone-shell.json");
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
]);

export function PhoneShell({
  client,
  machines,
  theme,
  action,
  open,
  onOpenConsumed,
}: {
  client: TaskmasterClient;
  machines: MachineProfile[];
  theme: ThemePalette;
  action: (name: string, id?: string) => void;
  /** Native Computer screen request to open a bot at an exact session. */
  open?: SessionOpenRequest | null;
  onOpenConsumed?: () => void;
}) {
  const ref = useRef<WebView>(null);
  const sub = useRef<{ id: number; stream: StreamSubscription } | null>(null);
  const desktop = useRef<{ id: number; stream: StreamSubscription } | null>(null);
  const pendingFrame = useRef<{ id: number; frame: ComputerScreenSnapshot } | null>(null);
  const frameTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The first open request travels in the embedded host payload so the web
  // workspace can boot directly into that exact conversation.
  const bootOpen = useRef<SessionOpenRequest | null>(open ?? null).current;
  const bootAcknowledged = useRef(false);
  const pageReady = useRef(false);
  const pendingOpen = useRef<SessionOpenRequest | null>(null);
  const injectedNonce = useRef<number | null>(bootOpen?.nonce ?? null);
  function injectOpen(request: SessionOpenRequest) {
    ref.current?.injectJavaScript(
      "window.tmOpenSession?.(" +
        JSON.stringify(request).replaceAll("<", "\\u003c") +
        ");true;",
    );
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
    sub.current?.stream.close();
    sub.current = null;
    clearPendingFrame();
  }, [client.profile.id]);
  useEffect(() => {
    const listener = AppState.addEventListener("change", state => {
      if (state === "active") return;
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
      html: bundle.html.replace("__TM_HOST__", () => hosts),
      baseUrl: origin,
    }),
    [hosts],
  );
  function reply(id: number, value?: unknown, error?: string) {
    ref.current?.injectJavaScript(
      "window.tmReceive?.(" + JSON.stringify({ id, value, error }) + ");true;",
    );
  }
  // Coalesce frames to the latest one every 50 ms so a slow WebView never queues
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
    }, 50);
  }
  async function receive(raw: string) {
    const { action: name, args, id } = JSON.parse(raw);
    if (!Array.isArray(args) || typeof name !== "string") return;
    const api = current.current;
    if (name === "watchDesktop" && Number.isSafeInteger(args[0])) {
      if (AppState.currentState !== "active") return;
      desktop.current?.stream.close();
      const watch = args[0];
      desktop.current = {id: watch, stream: api.subscribeDesktop(
        frame => replyFrame(watch, frame), () => replyFrame(watch, null),
      )};
    } else if (name === "stopDesktop") {
      if (desktop.current?.id === args[0]) {
        desktop.current?.stream.close();
        clearPendingFrame();
      }
    } else if (name === "subscribe") {
      sub.current?.stream.close();
      sub.current = {
        id: args[1],
        stream: api.subscribeBotMessages(args[0], {
          onMessage: (row) => reply(args[1], row),
        }),
      };
    } else if (name === "unsubscribe") {
      const current = sub.current;
      if (current && current.id === args[0]) {
        current.stream.close();
        sub.current = null;
      }
    } else if (methods.has(name) && Number.isSafeInteger(id)) {
      try {
        if (name === "cloudWorkspace" && !api.profile.supabaseMachineId) {
          const [bots, sessions] = await Promise.all([
            api.listBots(),
            api.listComputerSessions(),
          ]);
          reply(id, {
            name: api.profile.name,
            online: true,
            current: true,
            sessions,
            bots,
            seen: Date.now(),
            synced: Date.now(),
          });
        } else {
          const fn = api[name as keyof TaskmasterClient];
          if (typeof fn !== "function") throw Error("Unsupported action");
          reply(id, await Reflect.apply(fn, api, args));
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
        "devices",
        "menu",
        "assistant",
        "voice",
        "persona",
        "alerts",
        "advanced",
      ].includes(name)
    ) {
      action(name, args[0]);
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
      onLoadEnd={() => {
        pageReady.current = true;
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
}
