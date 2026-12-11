import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import type { ThemePalette } from "../theme";
import type { AgentEntry, ApprovalItem, RunDetail } from "../types";
import type { TaskmasterClient } from "../transport/client";
import { DiffCardView } from "../components/DiffCardView";
import { PreviewScreen } from "./PreviewScreen";
import {
  type ActiveVoiceRecording,
  buildRepoSymbolIndex,
  startPushToTalk,
} from "../voice/steering";

type DetailTab = "stream" | "diff" | "preview";

interface RunDetailScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  runId: string;
  repoFiles: string[];
  approvals: ApprovalItem[];
  onBack: () => void;
  onRefreshParent: () => Promise<void>;
}

export function RunDetailScreen({
  theme,
  client,
  runId,
  repoFiles,
  approvals,
  onBack,
  onRefreshParent,
}: RunDetailScreenProps) {
  const [tab, setTab] = useState<DetailTab>("stream");
  const [run, setRun] = useState<RunDetail | null>(null);
  const [entries, setEntries] = useState<AgentEntry[]>([]);
  const [diffText, setDiffText] = useState<string>("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [recording, setRecording] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const activeRec = useRef<ActiveVoiceRecording | null>(null);

  const symbolIndex = useMemo(() => buildRepoSymbolIndex(repoFiles), [repoFiles]);
  const runApprovals = useMemo(
    () => approvals.filter((a) => a.run === runId),
    [approvals, runId]
  );

  async function loadSnapshot() {
    try {
      const [detail, agentSnap] = await Promise.all([
        client.getRun(runId),
        client.getAgents(runId, 0),
      ]);
      setRun(detail);
      setEntries(agentSnap.entries);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function loadDiff() {
    try {
      const res = await client.getDiff(runId);
      setDiffText(res.diff ?? "");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  useEffect(() => {
    void loadSnapshot();
    const sub = client.subscribeRunStream(runId, {
      onAgent: (entry) => {
        setEntries((prev) => [...prev.slice(-399), entry]);
      },
      onEvent: () => {
        void client.getRun(runId).then(setRun).catch(() => undefined);
      },
      onIdle: () => {
        void loadSnapshot();
        void onRefreshParent();
      },
      onError: () => {
        // Keep existing snapshot visible; user can pull or re-open.
      },
    });
    return () => sub.close();
  }, [runId, client]);

  useEffect(() => {
    if (tab === "diff") {
      void loadDiff();
    }
  }, [tab, runId]);

  async function handleSendNote(explicit?: string) {
    const text = (explicit ?? note).trim();
    if (!text || busy) return;
    setBusy(true);
    setError(null);
    try {
      await client.sendNote(runId, text, "master");
      if (!explicit) setNote("");
      await loadSnapshot();
      await onRefreshParent();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleLifecycle(action: "approve" | "resume" | "cancel") {
    setBusy(true);
    setError(null);
    try {
      if (action === "approve") await client.approveRun(runId);
      else if (action === "resume") await client.resumeRun(runId);
      else await client.cancelRun(runId, "graceful");
      await loadSnapshot();
      await onRefreshParent();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleVoiceStart() {
    try {
      activeRec.current = await startPushToTalk();
      setRecording(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleVoiceStop() {
    const rec = activeRec.current;
    activeRec.current = null;
    setRecording(false);
    if (!rec) return;
    setBusy(true);
    try {
      const grounded = await rec.stopAndTranscribe(client, symbolIndex);
      if (grounded.text) {
        setNote((prev) => (prev ? `${prev} ${grounded.text}` : grounded.text));
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <KeyboardAvoidingView
      style={[styles.root, { backgroundColor: theme.bg }]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
    >
      <View style={[styles.topBar, { backgroundColor: theme.surface, borderBottomColor: theme.line }]}>
        <Pressable onPress={onBack} style={[styles.btn, { borderColor: theme.line }]}>
          <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>← Runs</Text>
        </Pressable>
        <View style={{ flex: 1 }}>
          <Text style={[styles.runIdTitle, { color: theme.ink }]} numberOfLines={1}>
            {runId}
          </Text>
          <Text style={[styles.runSub, { color: theme.muted }]} numberOfLines={1}>
            {run?.state_reason || run?.phase || "Loading..."}
            {typeof run?.spent?.cost_usd === "number" ? ` · $${run.spent.cost_usd.toFixed(2)}` : ""}
          </Text>
        </View>
        {run?.phase === "awaiting_approval" && !run.active ? (
          <Pressable
            disabled={busy}
            onPress={() => handleLifecycle("approve")}
            style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
          >
            <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>Approve</Text>
          </Pressable>
        ) : run?.active ? (
          <Pressable
            disabled={busy}
            onPress={() => handleLifecycle("cancel")}
            style={[styles.btn, { borderColor: theme.statusFailed }]}
          >
            <Text style={{ color: theme.statusFailed, fontSize: 12, fontWeight: "600" }}>Stop</Text>
          </Pressable>
        ) : run?.limit ? (
          <Pressable
            disabled={busy}
            onPress={() => handleLifecycle("resume")}
            style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
          >
            <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>Retry</Text>
          </Pressable>
        ) : null}
      </View>

      <View style={[styles.tabBar, { backgroundColor: theme.surface, borderBottomColor: theme.line }]}>
        {(["stream", "diff", "preview"] as DetailTab[]).map((t) => {
          const active = tab === t;
          return (
            <Pressable
              key={t}
              onPress={() => setTab(t)}
              style={[
                styles.tabItem,
                { borderBottomColor: active ? theme.ink : "transparent" },
              ]}
            >
              <Text style={{ color: active ? theme.ink : theme.muted, fontSize: 13, fontWeight: "600" }}>
                {t === "stream" ? "Transcript" : t === "diff" ? "Diff Cards" : "Live Preview"}
              </Text>
            </Pressable>
          );
        })}
      </View>

      {error ? (
        <Text style={{ color: theme.statusFailed, fontSize: 12, paddingHorizontal: 12, paddingTop: 8 }}>
          {error}
        </Text>
      ) : null}

      {tab === "stream" ? (
        <View style={{ flex: 1 }}>
          <ScrollView style={{ flex: 1 }} contentContainerStyle={styles.streamContent}>
            {runApprovals.map((apr) => (
              <View
                key={apr.id}
                style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.statusBlocked }]}
              >
                <Text style={{ color: theme.statusBlocked, fontSize: 11, fontWeight: "700" }}>
                  APPROVAL · {apr.tool}
                </Text>
                <Text style={{ color: theme.ink, fontSize: 13 }}>
                  {apr.command || apr.paths?.join(", ") || apr.reason || "Confirm action"}
                </Text>
                <View style={styles.rowGap}>
                  <Pressable
                    onPress={async () => {
                      await client.decideApproval(apr.id, "allow");
                      await onRefreshParent();
                    }}
                    style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
                  >
                    <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>Allow</Text>
                  </Pressable>
                  <Pressable
                    onPress={async () => {
                      await client.decideApproval(apr.id, "deny");
                      await onRefreshParent();
                    }}
                    style={[styles.btn, { borderColor: theme.statusFailed }]}
                  >
                    <Text style={{ color: theme.statusFailed, fontSize: 12, fontWeight: "600" }}>Deny</Text>
                  </Pressable>
                </View>
              </View>
            ))}

            {run?.pages && run.pages.length > 0 ? (
              <View style={styles.pageGrid}>
                {run.pages.map((p) => (
                  <View
                    key={p.id}
                    style={[styles.pagePill, { backgroundColor: theme.surface, borderColor: theme.line }]}
                  >
                    <Text style={[styles.mono, { color: theme.ink }]}>{p.id}</Text>
                    <Text
                      style={{
                        fontSize: 11,
                        fontWeight: "600",
                        color:
                          p.state === "passed"
                            ? theme.statusDone
                            : p.state === "failed"
                              ? theme.statusFailed
                              : theme.muted,
                      }}
                    >
                      {p.state}
                    </Text>
                  </View>
                ))}
              </View>
            ) : null}

            {entries.length === 0 ? (
              <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
                <Text style={{ color: theme.muted, fontSize: 13 }}>
                  {run?.active ? "Waiting for agent events..." : "No transcript entries recorded yet."}
                </Text>
              </View>
            ) : (
              entries.slice(-120).map((e, idx) => (
                <View
                  key={idx}
                  style={[styles.entryCard, { backgroundColor: theme.surface, borderColor: theme.line }]}
                >
                  <Text style={[styles.entryMeta, { color: theme.muted }]}>
                    {(e.agent?.role || e.agent?.id || "agent").toUpperCase()} · {e.kind}
                    {e.tool ? ` · ${e.tool}` : ""}
                  </Text>
                  {(e.kind === "html_render" || e.kind === "document" || e.tool === "render_ui_preview") ? (
                    <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600", marginTop: 2 }}>
                      [Interactive Preview / Document Artifact]
                    </Text>
                  ) : null}
                  <Text style={[styles.entryText, { color: theme.ink }]} numberOfLines={10}>
                    {e.text || e.command || e.output || e.reason || ""}
                  </Text>
                </View>
              ))
            )}
          </ScrollView>

          <View style={[styles.steerBar, { backgroundColor: theme.surface, borderTopColor: theme.line }]}>
            <Pressable
              onPressIn={handleVoiceStart}
              onPressOut={handleVoiceStop}
              style={[
                styles.btn,
                {
                  borderColor: recording ? theme.statusFailed : theme.line,
                  backgroundColor: recording ? theme.diffDelBg : theme.surfaceElevated,
                },
              ]}
            >
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                {recording ? "Rec..." : "Mic"}
              </Text>
            </Pressable>
            <TextInput
              value={note}
              onChangeText={setNote}
              placeholder="Steer run or send follow-up..."
              placeholderTextColor={theme.muted}
              style={[
                styles.steerInput,
                { color: theme.ink, borderColor: theme.line, backgroundColor: theme.surfaceElevated },
              ]}
              returnKeyType="send"
              onSubmitEditing={() => handleSendNote()}
            />
            <Pressable
              disabled={busy || !note.trim()}
              onPress={() => handleSendNote()}
              style={[
                styles.primaryBtn,
                { backgroundColor: theme.accentBg, opacity: busy || !note.trim() ? 0.45 : 1 },
              ]}
            >
              {busy ? (
                <ActivityIndicator size="small" color={theme.accentInk} />
              ) : (
                <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>Send</Text>
              )}
            </Pressable>
          </View>
        </View>
      ) : tab === "diff" ? (
        <View style={{ flex: 1, padding: 12 }}>
          <DiffCardView
            rawDiff={diffText}
            theme={theme}
            onAskAboutFile={(path, header) => {
              setNote(`Regarding \`${path}\` (${header}): `);
              setTab("stream");
            }}
          />
        </View>
      ) : (
        <PreviewScreen
          theme={theme}
          client={client}
          runId={runId}
          onSendDesignNote={async (text) => {
            await handleSendNote(text);
            setTab("stream");
          }}
        />
      )}
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  topBar: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 10,
    borderBottomWidth: 1,
  },
  runIdTitle: { fontSize: 14, fontWeight: "700", fontFamily: "monospace" },
  runSub: { fontSize: 11, marginTop: 2 },
  tabBar: { flexDirection: "row", borderBottomWidth: 1 },
  tabItem: { flex: 1, alignItems: "center", paddingVertical: 10, borderBottomWidth: 2 },
  btn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 7 },
  primaryBtn: { borderRadius: 8, paddingHorizontal: 12, paddingVertical: 8 },
  streamContent: { padding: 12, gap: 8, paddingBottom: 24 },
  card: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 8 },
  rowGap: { flexDirection: "row", gap: 8 },
  pageGrid: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  pagePill: {
    borderWidth: 1,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 6,
    flexDirection: "row",
    gap: 8,
    alignItems: "center",
  },
  mono: { fontSize: 12, fontFamily: "monospace", fontWeight: "600" },
  entryCard: { borderWidth: 1, borderRadius: 10, padding: 10, gap: 4 },
  entryMeta: { fontSize: 10, fontWeight: "700", fontFamily: "monospace" },
  entryText: { fontSize: 13, lineHeight: 18 },
  steerBar: {
    flexDirection: "row",
    alignItems: "center",
    padding: 10,
    gap: 8,
    borderTopWidth: 1,
  },
  steerInput: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 8,
    paddingHorizontal: 10,
    paddingVertical: 8,
    fontSize: 13,
  },
});
