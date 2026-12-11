import React, { useMemo, useRef, useState } from "react";
import {
  ActivityIndicator,
  FlatList,
  Pressable,
  RefreshControl,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import * as Haptics from "expo-haptics";
import type { ThemePalette } from "../theme";
import type { ApprovalItem, RunSummary } from "../types";
import type { LidCloseFailover } from "../store/machines";
import type { TaskmasterClient } from "../transport/client";
import {
  type ActiveVoiceRecording,
  buildRepoSymbolIndex,
  startPushToTalk,
} from "../voice/steering";

interface RunsScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  runs: RunSummary[];
  approvals: ApprovalItem[];
  repoFiles: string[];
  failoverBanner: LidCloseFailover | null;
  onAcceptFailover: (targetMachineId: string) => void;
  onDismissFailover: () => void;
  onOpenRun: (runId: string) => void;
  onRefresh: () => Promise<void>;
}

function statusColor(run: RunSummary, theme: ThemePalette): string {
  if (run.needs_you || run.state === "blocked") return theme.statusBlocked;
  if (run.state === "done") return theme.statusDone;
  if (run.state === "failed") return theme.statusFailed;
  return theme.statusWorking;
}

export function RunsScreen({
  theme,
  client,
  runs,
  approvals,
  repoFiles,
  failoverBanner,
  onAcceptFailover,
  onDismissFailover,
  onOpenRun,
  onRefresh,
}: RunsScreenProps) {
  const [prompt, setPrompt] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [recording, setRecording] = useState(false);
  const [voiceHint, setVoiceHint] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const activeRec = useRef<ActiveVoiceRecording | null>(null);

  const symbolIndex = useMemo(() => buildRepoSymbolIndex(repoFiles), [repoFiles]);

  async function handleStartRun() {
    const clean = prompt.trim();
    if (!clean || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const created = await client.createRun({ prompt: clean, mode: "auto" });
      setPrompt("");
      setVoiceHint(null);
      await onRefresh();
      onOpenRun(created.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  }

  async function handleApproval(id: string, decision: "allow" | "deny") {
    try {
      await Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    } catch {
      // Haptics optional.
    }
    try {
      await client.decideApproval(id, decision);
      await onRefresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleVoiceStart() {
    setError(null);
    try {
      activeRec.current = await startPushToTalk();
      setRecording(true);
      try {
        await Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
      } catch {
        // Optional.
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function handleVoiceStop() {
    const rec = activeRec.current;
    activeRec.current = null;
    setRecording(false);
    if (!rec) return;
    setSubmitting(true);
    try {
      const grounded = await rec.stopAndTranscribe(client, symbolIndex);
      if (grounded.text) {
        setPrompt((prev) => (prev ? `${prev}\n${grounded.text}` : grounded.text));
      }
      if (grounded.matchedPaths.length > 0) {
        setVoiceHint(`Grounded: ${grounded.matchedPaths.join(", ")}`);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  }

  async function triggerRefresh() {
    setRefreshing(true);
    try {
      await onRefresh();
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <View style={[styles.root, { backgroundColor: theme.bg }]}>
      <FlatList
        data={runs}
        keyExtractor={(item) => item.id}
        contentContainerStyle={styles.listContent}
        refreshControl={
          <RefreshControl refreshing={refreshing} onRefresh={triggerRefresh} tintColor={theme.ink} />
        }
        ListHeaderComponent={
          <View style={styles.headerBlock}>
            {failoverBanner ? (
              <View
                style={[
                  styles.banner,
                  { backgroundColor: theme.surface, borderColor: theme.statusBlocked },
                ]}
              >
                <Text style={[styles.bannerTitle, { color: theme.ink }]}>
                  {failoverBanner.message}
                </Text>
                <View style={styles.bannerActions}>
                  <Pressable
                    onPress={() => onAcceptFailover(failoverBanner.targetVm.id)}
                    style={[styles.primaryChip, { backgroundColor: theme.accentBg }]}
                  >
                    <Text style={[styles.primaryChipText, { color: theme.accentInk }]}>
                      Switch to {failoverBanner.targetVm.name}
                    </Text>
                  </Pressable>
                  <Pressable
                    onPress={onDismissFailover}
                    style={[styles.ghostChip, { borderColor: theme.line }]}
                  >
                    <Text style={{ color: theme.muted, fontSize: 12 }}>Dismiss</Text>
                  </Pressable>
                </View>
              </View>
            ) : null}

            {approvals.map((apr) => (
              <View
                key={apr.id}
                style={[
                  styles.banner,
                  { backgroundColor: theme.surface, borderColor: theme.statusBlocked },
                ]}
              >
                <Text style={[styles.approvalMeta, { color: theme.statusBlocked }]}>
                  APPROVAL NEEDED · {apr.run} · {apr.tool}
                </Text>
                <Text style={[styles.bannerTitle, { color: theme.ink }]} numberOfLines={3}>
                  {apr.command || apr.paths?.join(", ") || apr.reason || "Confirm tool action"}
                </Text>
                <View style={styles.bannerActions}>
                  <Pressable
                    onPress={() => handleApproval(apr.id, "allow")}
                    style={[styles.primaryChip, { backgroundColor: theme.accentBg }]}
                  >
                    <Text style={[styles.primaryChipText, { color: theme.accentInk }]}>
                      Approve
                    </Text>
                  </Pressable>
                  <Pressable
                    onPress={() => handleApproval(apr.id, "deny")}
                    style={[styles.ghostChip, { borderColor: theme.statusFailed }]}
                  >
                    <Text style={{ color: theme.statusFailed, fontSize: 12, fontWeight: "600" }}>
                      Deny
                    </Text>
                  </Pressable>
                </View>
              </View>
            ))}

            <View
              style={[
                styles.composer,
                { backgroundColor: theme.surface, borderColor: theme.line },
              ]}
            >
              <TextInput
                value={prompt}
                onChangeText={setPrompt}
                placeholder="Ask Taskmaster to plan or build something..."
                placeholderTextColor={theme.muted}
                multiline
                style={[styles.composerInput, { color: theme.ink }]}
              />
              {voiceHint ? (
                <Text style={[styles.voiceHint, { color: theme.muted }]}>{voiceHint}</Text>
              ) : null}
              <View style={styles.composerRow}>
                <Pressable
                  onPressIn={handleVoiceStart}
                  onPressOut={handleVoiceStop}
                  style={[
                    styles.voiceBtn,
                    {
                      borderColor: recording ? theme.statusFailed : theme.line,
                      backgroundColor: recording ? theme.diffDelBg : theme.surfaceElevated,
                    },
                  ]}
                >
                  <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                    {recording ? "Release to Transcribe" : "Hold to Speak"}
                  </Text>
                </Pressable>
                <Pressable
                  disabled={submitting || !prompt.trim()}
                  onPress={handleStartRun}
                  style={[
                    styles.sendBtn,
                    {
                      backgroundColor: theme.accentBg,
                      opacity: submitting || !prompt.trim() ? 0.4 : 1,
                    },
                  ]}
                >
                  {submitting ? (
                    <ActivityIndicator size="small" color={theme.accentInk} />
                  ) : (
                    <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                      Start Run
                    </Text>
                  )}
                </Pressable>
              </View>
            </View>

            {error ? (
              <Text style={{ color: theme.statusFailed, fontSize: 12 }}>{error}</Text>
            ) : null}
          </View>
        }
        renderItem={({ item }) => {
          const color = statusColor(item, theme);
          const pages = item.pages ?? [];
          const passed = pages.filter((p) => p.state === "passed").length;
          return (
            <Pressable
              onPress={() => onOpenRun(item.id)}
              style={[
                styles.runCard,
                { backgroundColor: theme.surface, borderColor: item.needs_you ? theme.statusBlocked : theme.line },
              ]}
            >
              <View style={styles.runTop}>
                <View style={styles.runIdRow}>
                  <View style={[styles.dot, { backgroundColor: color }]} />
                  <Text style={[styles.runId, { color: theme.ink }]}>{item.id}</Text>
                  {item.branch ? (
                    <Text style={[styles.branchTag, { color: theme.muted }]} numberOfLines={1}>
                      {item.branch}
                    </Text>
                  ) : null}
                </View>
                <Text style={[styles.runSpend, { color: theme.muted }]}>
                  {typeof item.spent?.cost_usd === "number"
                    ? `$${item.spent.cost_usd.toFixed(2)}`
                    : ""}
                </Text>
              </View>
              <Text style={[styles.runPrompt, { color: theme.ink }]} numberOfLines={2}>
                {item.prompt_head || item.state_reason || item.phase}
              </Text>
              <View style={styles.runBottom}>
                <Text style={[styles.runState, { color }]} numberOfLines={1}>
                  {item.flags?.snoozed_until ? "Snoozed · " : ""}
                  {item.state_reason || item.phase}
                </Text>
                <Pressable
                  onPress={async () => {
                    try {
                      await client.snoozeRun(item.id, item.flags?.snoozed_until ? null : 1);
                      await onRefresh();
                    } catch {
                      // Non-fatal in offline mode.
                    }
                  }}
                >
                  <Text style={[styles.runMeta, { color: theme.ink }]}>
                    {item.flags?.snoozed_until ? "Wake" : "1h"}
                  </Text>
                </Pressable>
                {pages.length > 0 ? (
                  <Text style={[styles.runMeta, { color: theme.muted }]}>
                    {passed}/{pages.length} pages
                  </Text>
                ) : null}
              </View>
            </Pressable>
          );
        }}
        ListEmptyComponent={
          <View style={[styles.emptyCard, { borderColor: theme.line, backgroundColor: theme.surface }]}>
            <Text style={[styles.emptyTitle, { color: theme.ink }]}>No runs yet</Text>
            <Text style={[styles.emptySub, { color: theme.muted }]}>
              Type or hold the voice button above to start your first run in this project.
            </Text>
          </View>
        }
      />
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  listContent: { padding: 14, gap: 10, paddingBottom: 32 },
  headerBlock: { gap: 10, marginBottom: 6 },
  banner: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 8 },
  approvalMeta: { fontSize: 10, fontWeight: "700", letterSpacing: 0.4 },
  bannerTitle: { fontSize: 13, fontWeight: "600", lineHeight: 18 },
  bannerActions: { flexDirection: "row", gap: 8 },
  primaryChip: { borderRadius: 8, paddingHorizontal: 12, paddingVertical: 7 },
  primaryChipText: { fontSize: 12, fontWeight: "700" },
  ghostChip: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 12, paddingVertical: 7 },
  composer: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 8 },
  composerInput: { minHeight: 54, fontSize: 14, textAlignVertical: "top" },
  voiceHint: { fontSize: 11, fontFamily: "monospace" },
  composerRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 8 },
  voiceBtn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 12, paddingVertical: 8 },
  sendBtn: { borderRadius: 8, paddingHorizontal: 16, paddingVertical: 8, minWidth: 90, alignItems: "center" },
  runCard: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 6 },
  runTop: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 8 },
  runIdRow: { flexDirection: "row", alignItems: "center", gap: 6, flex: 1 },
  dot: { width: 8, height: 8, borderRadius: 4 },
  runId: { fontSize: 13, fontWeight: "700", fontFamily: "monospace" },
  branchTag: { fontSize: 11, fontFamily: "monospace", flexShrink: 1 },
  runSpend: { fontSize: 11, fontFamily: "monospace" },
  runPrompt: { fontSize: 14, lineHeight: 19 },
  runBottom: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 8 },
  runState: { fontSize: 12, fontWeight: "600", flex: 1 },
  runMeta: { fontSize: 11, fontFamily: "monospace" },
  emptyCard: { borderWidth: 1, borderRadius: 12, padding: 20, gap: 6 },
  emptyTitle: { fontSize: 15, fontWeight: "600" },
  emptySub: { fontSize: 13, lineHeight: 18 },
});
