import React, { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Pressable,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  View,
} from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";
import type { ThemePalette } from "../theme";
import type { DesignAnnotation, PreviewStatus } from "../types";
import type { TaskmasterClient } from "../transport/client";
import {
  TOUCH_DESIGN_BRIDGE_JS,
  formatDesignSteeringNote,
  parseDesignMessage,
  toggleDesignModeScript,
} from "../components/PreviewDesignBridge";

interface PreviewScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  runId: string;
  onSendDesignNote: (noteText: string) => Promise<void>;
}

export function PreviewScreen({
  theme,
  client,
  runId,
  onSendDesignNote,
}: PreviewScreenProps) {
  const [status, setStatus] = useState<PreviewStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [designMode, setDesignMode] = useState(false);
  const [selectedEl, setSelectedEl] = useState<DesignAnnotation | null>(null);
  const [noteInput, setNoteInput] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const webRef = useRef<WebView>(null);
  const pollAttempts = useRef(0);
  const MAX_START_POLLS = 15;

  async function refreshStatus() {
    setError(null);
    try {
      const st = await client.getPreviewStatus(runId);
      setStatus(st);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    pollAttempts.current = 0;
    void refreshStatus();
  }, [runId, client]);

  // Bounded preview startup polling: at most 15 checks (~18s), cancelled on unmount or host/run switch.
  useEffect(() => {
    if (status?.state !== "starting") {
      pollAttempts.current = 0;
      return;
    }
    let cancelled = false;
    const timer = setTimeout(async () => {
      if (cancelled) return;
      if (pollAttempts.current >= MAX_START_POLLS) {
        setError("Preview is taking longer than expected. Tap Start Preview or Retry to check again.");
        setStatus((cur) => (cur?.state === "starting" ? { ...cur, state: "stopped" } : cur));
        return;
      }
      pollAttempts.current += 1;
      try {
        const next = await client.getPreviewStatus(runId);
        if (!cancelled) setStatus(next);
      } catch (err) {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      }
    }, 1200);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [status, runId, client]);

  useEffect(() => {
    webRef.current?.injectJavaScript(toggleDesignModeScript(designMode));
    if (!designMode) {
      setSelectedEl(null);
    }
  }, [designMode]);

  async function handleStart() {
    setLoading(true);
    setError(null);
    try {
      const st = await client.startPreview(runId);
      setStatus(st);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  async function handleStop() {
    setLoading(true);
    try {
      await client.stopPreview(runId);
      await refreshStatus();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setLoading(false);
    }
  }

  function handleWebMessage(ev: WebViewMessageEvent) {
    const parsed = parseDesignMessage(ev.nativeEvent.data);
    if (parsed) {
      setSelectedEl(parsed);
    }
  }

  async function submitDesignFeedback() {
    if (!selectedEl || !noteInput.trim() || sending) return;
    setSending(true);
    try {
      const formatted = formatDesignSteeringNote(selectedEl, noteInput);
      await onSendDesignNote(formatted);
      setNoteInput("");
      setSelectedEl(null);
      setDesignMode(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSending(false);
    }
  }

  const proxyUrl = client.previewProxyUrl(runId);
  const isRunning = status?.state === "running" && Boolean(proxyUrl);

  return (
    <View style={[styles.root, { backgroundColor: theme.bg }]}>
      <View style={[styles.toolbar, { backgroundColor: theme.surface, borderBottomColor: theme.line }]}>
        <View style={styles.toolbarLeft}>
          {isRunning ? (
            <>
              <Pressable onPress={() => webRef.current?.reload()} style={[styles.btn, { borderColor: theme.line }]}>
                <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Reload</Text>
              </Pressable>
              <Pressable onPress={handleStop} style={[styles.btn, { borderColor: theme.ink }]}>
                <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Stop</Text>
              </Pressable>
            </>
          ) : (
            <Pressable onPress={handleStart} style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}>
              <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                Start Preview
              </Text>
            </Pressable>
          )}
        </View>
        {isRunning ? (
          <View style={styles.designToggle}>
            <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Design Mode</Text>
            <Switch
              value={designMode}
              onValueChange={setDesignMode}
              trackColor={{ false: theme.line, true: theme.ink }}
            />
          </View>
        ) : null}
      </View>

      {error ? (
        <View style={[styles.msgBox, { borderColor: theme.ink }]}>
          <Text style={{ color: theme.ink, fontSize: 12 }}>{error}</Text>
        </View>
      ) : null}

      {loading ? (
        <View style={styles.center}>
          <ActivityIndicator color={theme.ink} />
        </View>
      ) : isRunning && proxyUrl ? (
        <View style={{ flex: 1 }}>
          <WebView
            ref={webRef}
            source={{ uri: proxyUrl }}
            style={{ flex: 1, backgroundColor: theme.bg }}
            injectedJavaScript={TOUCH_DESIGN_BRIDGE_JS}
            onLoadEnd={() => webRef.current?.injectJavaScript(toggleDesignModeScript(designMode))}
            onMessage={handleWebMessage}
            javaScriptEnabled
            domStorageEnabled
            allowsInlineMediaPlayback
          />
          {selectedEl ? (
            <View
              style={[
                styles.designSheet,
                { backgroundColor: theme.surface, borderTopColor: theme.line },
              ]}
            >
              <Text style={[styles.selectorText, { color: theme.muted }]} numberOfLines={1}>
                Target: {selectedEl.selector} ({selectedEl.rect.width}×{selectedEl.rect.height})
              </Text>
              <View style={styles.designInputRow}>
                <TextInput
                  value={noteInput}
                  onChangeText={setNoteInput}
                  placeholder="Describe the UI change for this element..."
                  placeholderTextColor={theme.muted}
                  style={[
                    styles.designInput,
                    { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surfaceElevated },
                  ]}
                />
                <Pressable
                  disabled={sending || !noteInput.trim()}
                  onPress={submitDesignFeedback}
                  style={[
                    styles.primaryBtn,
                    { backgroundColor: theme.accentBg, opacity: sending || !noteInput.trim() ? 0.45 : 1 },
                  ]}
                >
                  <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                    Send
                  </Text>
                </Pressable>
              </View>
            </View>
          ) : designMode ? (
            <View
              style={[
                styles.designHintBar,
                { backgroundColor: theme.surface, borderTopColor: theme.line },
              ]}
            >
              <Text style={{ color: theme.muted, fontSize: 12 }}>
                Tap any element in the live preview to pin a visual tweak for the agent.
              </Text>
            </View>
          ) : null}
        </View>
      ) : (
        <View style={styles.center}>
          <Text style={[styles.emptyTitle, { color: theme.ink }]}>
            {!proxyUrl
              ? "Live Preview requires Direct LAN or Tailscale"
              : status?.state === "failed"
                ? "Preview failed to start"
                : "Live Preview is stopped"}
          </Text>
          <Text style={[styles.emptySub, { color: theme.muted }]}>
            {status?.output
              ? status.output.slice(-260)
              : "Start the run's dev server to inspect the running UI and tap elements in Touch Design Mode."}
          </Text>
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  toolbar: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 8,
    borderBottomWidth: 1,
    gap: 8,
  },
  toolbarLeft: { flexDirection: "row", gap: 8, alignItems: "center" },
  designToggle: { flexDirection: "row", alignItems: "center", gap: 8 },
  btn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 6 },
  primaryBtn: { borderRadius: 8, paddingHorizontal: 12, paddingVertical: 8 },
  msgBox: { margin: 12, borderWidth: 1, borderRadius: 8, padding: 10 },
  center: { flex: 1, alignItems: "center", justifyContent: "center", padding: 24, gap: 8 },
  emptyTitle: { fontSize: 15, fontWeight: "700", textAlign: "center" },
  emptySub: { fontSize: 13, textAlign: "center", lineHeight: 18 },
  designSheet: { borderTopWidth: 1, padding: 12, gap: 8 },
  selectorText: { fontSize: 11, fontFamily: "monospace" },
  designInputRow: { flexDirection: "row", gap: 8, alignItems: "center" },
  designInput: { flex: 1, borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 8, fontSize: 13 },
  designHintBar: { borderTopWidth: 1, paddingHorizontal: 12, paddingVertical: 10 },
});
