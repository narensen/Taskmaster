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

interface ComputerScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  onOpenBots?: () => void;
}

export function ComputerScreen({ theme, client, onOpenBots }: ComputerScreenProps) {
  const [status, setStatus] = useState<ComputerStatusSummary | null>(null);
  const [dexter, setDexter] = useState<DexterStatusSummary | null>(null);
  const [t3Code, setT3Code] = useState<T3CodeStatusSummary | null>(null);
  const [sessions, setSessions] = useState<ComputerSessionSummary[]>([]);
  const [source, setSource] = useState<"desktop" | "chrome">("desktop");
  const [screenShot, setScreenShot] = useState<ComputerScreenSnapshot | null>(null);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [loading, setLoading] = useState(true);
  const [capturing, setCapturing] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [prompt, setPrompt] = useState("");
  const [dexterCmd, setDexterCmd] = useState("");
  const [dexterTrace, setDexterTrace] = useState<string | null>(null);
  const [replyNotes, setReplyNotes] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);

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
        client.listComputerSessions().catch(() => []),
        client.getDexterStatus().catch(() => null),
      ]);
      setStatus(st);
      setSessions(sess);
      setDexter(st.dexter ?? dex);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not reach computer status.");
    } finally {
      setLoading(false);
    }
  }, [client]);

  // One visible viewer × one capture per four seconds, skipping slow requests.
  const preview = useRef<{ busy: boolean; hash?: string }>({ busy: false });
  useEffect(() => {
    preview.current = { busy: false };
    setScreenShot(null);
    setCapturing(false);
    return () => { preview.current = { busy: false }; };
  }, [client]);

  const captureFrame = useCallback(
    async (targetSource: "desktop" | "chrome" = source) => {
      const current = preview.current;
      if (current.busy || AppState.currentState !== "active") return;
      current.busy = true;
      if (targetSource !== source) {
        current.hash = undefined;
        setScreenShot(null);
      }
      setCapturing(true);
      try {
        const frame = await client.captureComputerScreen(targetSource, current.hash);
        if (preview.current !== current) return;
        if (!frame.unchanged) {
          current.hash = targetSource === "desktop" && frame.data ? frame.hash || undefined : undefined;
          setScreenShot(frame);
        }
        setError(null);
      } catch (err) {
        if (preview.current === current) setError(err instanceof Error ? err.message : "Could not capture screen.");
      } finally {
        current.busy = false;
        if (preview.current === current) setCapturing(false);
      }
    },
    [client, source]
  );

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  useEffect(() => {
    if (!autoRefresh) return;
    let active = true;
    // Capture at 4 s; status/sessions/dexter move much less often.
    const capture = setInterval(() => {
      if (active && AppState.currentState === "active") void captureFrame(source);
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

  const waitingSessions = useMemo(
    () => sessions.filter((s) => s.status === "needs_human" && s.handoff),
    [sessions]
  );

  const runningSessions = useMemo(
    () => sessions.filter((s) => s.status === "running"),
    [sessions]
  );

  const runControl = async (key: string, fn: () => Promise<void>) => {
    setBusyAction(key);
    setError(null);
    try {
      await fn();
      await loadStatus();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Action failed.");
    } finally {
      setBusyAction(null);
    }
  };

  const sendTask = async () => {
    const text = prompt.trim();
    if (!text || busyAction) return;
    setBusyAction("send");
    setError(null);
    try {
      await client.converseBot(text);
      setPrompt("");
      await loadStatus();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not start computer task.");
    } finally {
      setBusyAction(null);
    }
  };

  const screenUri = useMemo(
    () => screenShot?.data ? `data:${screenShot.mime || "image/jpeg"};base64,${screenShot.data}` : null,
    [screenShot],
  );
  const extConnected = Boolean(status?.chrome_extension_connected || status?.chrome_extension?.connected);
  const extPaused = Boolean(status?.chrome_extension_paused || status?.chrome_extension?.paused);
  const extTabs = status?.chrome_extension_tabs ?? status?.chrome_extension?.tab_count ?? 0;

  return (
    <ScrollView
      style={[ui.flex, { backgroundColor: theme.bg }]}
      contentContainerStyle={styles.body}
      refreshControl={
        <RefreshControl
          refreshing={loading}
          onRefresh={() => { refreshProbe(n => n + 1); void Promise.all([loadStatus(), captureFrame(source)]); }}
          tintColor={theme.ink}
        />
      }
    >
      <View style={[styles.section, { borderColor: theme.line }]}>
        <Text style={[ui.title, { color: theme.ink }]}>Computer access</Text>
        <Text style={[ui.meta, { color: theme.muted }]}>
          {status
            ? `Desktop: ${status.enabled ? "On" : "Off"} · Mode: ${status.mode === "virtual" ? "Virtual desktop" : "My screen"}`
            : "Checking computer status…"}
        </Text>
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
            label={status?.enabled ? "Turn off" : "Turn on"}
            disabled={busyAction !== null || !status}
            onPress={() => void runControl("toggle", () => client.setComputerEnabled(!status?.enabled))}
          />
          <Action
            theme={theme}
            label={status?.mode === "virtual" ? "Use my screen" : "Use virtual"}
            disabled={busyAction !== null || !status}
            onPress={() =>
              void runControl("mode", () =>
                client.setComputerMode(status?.mode === "virtual" ? "host" : "virtual")
              )
            }
          />
          {extConnected && (
            <Action
              theme={theme}
              label={extPaused ? "Resume Chrome" : "Pause Chrome"}
              disabled={busyAction !== null}
              onPress={() => void runControl("ext", () => client.setExtensionPaused(!extPaused))}
            />
          )}
          {dexter?.installed && (
            <Action
              theme={theme}
              label={dexter.running ? "Stop Dexter" : "Start Dexter"}
              disabled={busyAction !== null}
              onPress={() =>
                void runControl("dexter", async () => {
                  if (dexter.running) {
                    await client.stopDexter();
                  } else {
                    await client.startDexter();
                  }
                })
              }
            />
          )}
        </View>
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
                onPress={() =>
                  void runControl("dexter-run", async () => {
                    const inst = dexterCmd.trim();
                    const res = await client.runDexterAction(inst);
                    setDexterTrace(res.result || "Dexter action completed.");
                    setDexterCmd("");
                  })
                }
              />
            </View>
            {dexterTrace && (
              <Text style={[ui.meta, { color: theme.muted }]}>{dexterTrace}</Text>
            )}
          </View>
        )}
      </View>

      {waitingSessions.length > 0 && (
        <View style={[styles.section, { borderColor: theme.line }]}>
          <Text style={[ui.title, { color: theme.ink }]}>Waiting for your approval</Text>
          {waitingSessions.map((sess) => {
            const h = sess.handoff!;
            const note = replyNotes[sess.id] ?? "";
            return (
              <View key={sess.id} style={[styles.handoffBlock, { borderColor: theme.line }]}>
                <Text style={[styles.handoffReason, { color: theme.ink }]}>{h.reason}</Text>
                <Text style={[ui.meta, { color: theme.muted }]}>{h.instructions}</Text>
                <TextInput
                  value={note}
                  onChangeText={(t) => setReplyNotes((prev) => ({ ...prev, [sess.id]: t }))}
                  placeholder="Optional note or guidance…"
                  placeholderTextColor={theme.muted}
                  style={[styles.input, { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surface }]}
                />
                <View style={styles.actionsRow}>
                  <Action
                    theme={theme}
                    label="Approve"
                    disabled={busyAction !== null}
                    onPress={() =>
                      void runControl(`approve-${sess.id}`, async () => {
                        await client.resumeComputerSession(sess.id, note.trim() || "Approve");
                      })
                    }
                  />
                  <Action
                    theme={theme}
                    label="Deny"
                    disabled={busyAction !== null}
                    onPress={() =>
                      void runControl(`deny-${sess.id}`, async () => {
                        await client.resumeComputerSession(sess.id, note.trim() || "Deny");
                      })
                    }
                  />
                  <Action
                    theme={theme}
                    label="Stop task"
                    disabled={busyAction !== null}
                    onPress={() =>
                      void runControl(`stop-${sess.id}`, async () => {
                        await client.cancelComputerSession(sess.id);
                      })
                    }
                  />
                </View>
              </View>
            );
          })}
        </View>
      )}

      <View style={[styles.section, { borderColor: theme.line }]}>
        <View style={[ui.row, { justifyContent: "space-between", alignItems: "center" }]}>
          <Text style={[ui.title, { color: theme.ink }]}>Live view</Text>
          <View style={styles.actionsRow}>
            <Pressable
              disabled={capturing}
              onPress={() => {
                setSource("desktop");
                void captureFrame("desktop");
              }}
              style={[styles.tabToggle, source === "desktop" && { borderBottomColor: theme.ink }]}
            >
              <Text style={[ui.meta, { color: source === "desktop" ? theme.ink : theme.muted }]}>Desktop</Text>
            </Pressable>
            <Pressable
              disabled={capturing}
              onPress={() => {
                setSource("chrome");
                void captureFrame("chrome");
              }}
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
            onPress={() => setAutoRefresh((v) => !v)}
          />
        </View>

        {screenShot?.title || screenShot?.url ? (
          <Text numberOfLines={1} style={[ui.meta, { color: theme.muted }]}>
            {[screenShot.title, screenShot.url].filter(Boolean).join(" · ")}
          </Text>
        ) : null}

        {screenUri ? (
          <Image
            source={{ uri: screenUri }}
            style={[styles.previewImg, { borderColor: theme.line }]}
            resizeMode="contain"
          />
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
      </View>

      <View style={[styles.section, { borderColor: theme.line }]}>
        <View style={[ui.row, { justifyContent: "space-between", alignItems: "center" }]}>
          <Text style={[ui.title, { color: theme.ink }]}>Send a task to your computer</Text>
          {onOpenBots && <Action theme={theme} label="Open Bots" onPress={onOpenBots} />}
        </View>
        {runningSessions[0] && (
          <Text style={[ui.meta, { color: theme.muted }]}>
            Active: {runningSessions[0].job?.status_line || runningSessions[0].task}
          </Text>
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
            label={busyAction === "send" ? "Sending…" : "Run on computer"}
            disabled={!prompt.trim() || busyAction !== null}
            onPress={() => void sendTask()}
          />
        </View>
      </View>

      {error ? <Text style={[ui.meta, { color: theme.diffDelInk }]}>{error}</Text> : null}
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
  previewImg: { width: "100%", height: 220, borderWidth: StyleSheet.hairlineWidth, borderRadius: 6 },
  emptyPreview: {
    width: "100%",
    height: 150,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
    alignItems: "center",
    justifyContent: "center",
    padding: 16,
  },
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
