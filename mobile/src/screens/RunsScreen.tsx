import React, { useState } from "react";
import { FlatList, RefreshControl, StyleSheet, View } from "react-native";
import { Action, Notice, Pressable, Text, TextInput, ui } from "../components/UI";
import { VoiceButton } from "../components/VoiceButton";
import { BotRequests } from "../components/BotRequests";
import { Approval } from "../components/Approval";
import type { ThemePalette } from "../theme";
import type { ApprovalItem, RunSummary } from "../types";
import type { LidCloseFailover } from "../store/machines";
import type { TaskmasterClient } from "../transport/client";
import { isArchived, isSnoozed, runStatus, type Decision } from "../runState";
import { messageOf, type Resource } from "../useResource";

interface RunsScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  screen: "Home" | "Runs" | "Inbox";
  runs: Resource<RunSummary[]>;
  approvals: Resource<ApprovalItem[]>;
  decisions: Decision[];
  repoFiles: string[];
  failoverBanner: LidCloseFailover | null;
  onAcceptFailover: (targetMachineId: string) => void;
  onDismissFailover: () => void;
  onOpenRun: (runId: string) => void;
  onNavigate: (screen: "Home" | "Runs" | "Inbox" | "Devices") => void;
  onRefresh: () => Promise<void>;
  prompt: string;
  setPrompt: React.Dispatch<React.SetStateAction<string>>;
}

function Composer({ theme, client, repoFiles, onOpenRun, onRefresh, prompt, setPrompt }: RunsScreenProps) {
  const [submitting, setSubmitting] = useState(false);
  const [voiceHint, setVoiceHint] = useState("");
  const [error, setError] = useState<string | null>(null);

  async function start() {
    if (!prompt.trim() || submitting) return;
    setSubmitting(true);
    setError(null);
    try {
      const created = await client.createRun({ prompt: prompt.trim(), mode: "auto" });
      setPrompt("");
      onOpenRun(created.id);
      void onRefresh();
    } catch (err) {
      setError(messageOf(err));
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <View style={styles.start}>
      <Text accessibilityRole="header" style={[ui.heading, { color: theme.ink }]}>What should we build?</Text>
      <View style={[styles.composer, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <TextInput accessibilityLabel="New run instructions" multiline editable={!submitting}
          placeholder="Describe a change or ask a question" placeholderTextColor={theme.muted}
          style={[styles.input, { color: theme.ink }]} value={prompt} onChangeText={setPrompt} />
        {voiceHint ? <Text style={[ui.mono, { color: theme.muted }]}>{voiceHint}</Text> : null}
        <View style={[ui.actions, { justifyContent: "space-between" }]}>
          <VoiceButton theme={theme} client={client} files={repoFiles} disabled={submitting}
            onError={setError} onTranscript={(text, paths) => {
              setPrompt((prev) => prev ? `${prev}\n${text}` : text);
              setVoiceHint(paths.join(", "));
            }} />
          <Action theme={theme} label={submitting ? "Starting…" : "Start run"} primary
            onPress={start} disabled={submitting || !prompt.trim()} />
        </View>
      </View>
      {error && <Notice theme={theme} title="Couldn’t start this request" detail={error} error />}
    </View>
  );
}

function RunRow({ run, props }: { run: RunSummary; props: RunsScreenProps }) {
  const { theme, client, onOpenRun, onRefresh, screen } = props;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pages = run.pages ?? [];
  const snoozed = isSnoozed(run);
  const archived = isArchived(run);
  const spend = run.spent?.cost_usd;

  async function snooze() {
    setBusy(true);
    setError(null);
    try {
      await client.snoozeRun(run.id, snoozed ? null : 1);
      await onRefresh();
    } catch (err) {
      setError(messageOf(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <View style={[ui.section, { borderColor: theme.line }]}>
      <Pressable onPress={() => onOpenRun(run.id)} style={{ gap: 6 }} accessibilityHint="Opens run details">
        <Text style={[ui.title, { color: theme.ink }]}>{run.prompt_head || run.id}</Text>
        <Text style={[ui.meta, { color: run.needs_you ? theme.ink : theme.muted }]}>
          {archived ? "Archived · " : ""}{snoozed ? "Snoozed · " : ""}{runStatus(run)}
        </Text>
        <Text style={[ui.mono, { color: theme.muted }]}>
          {[run.id, run.branch, typeof spend === "number" ? `$${spend.toFixed(2)}` : null,
            pages.length ? `${pages.filter((p) => p.state === "passed").length}/${pages.length} pages` : null]
            .filter(Boolean).join(" · ")}
        </Text>
      </Pressable>
      <View style={ui.actions}>
        {screen === "Inbox"
          ? <Action theme={theme} label="Review run" onPress={() => onOpenRun(run.id)} />
          : <Action theme={theme} label={snoozed ? "Wake" : "Snooze 1 hour"} disabled={busy} onPress={snooze} />}
      </View>
      {error && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
    </View>
  );
}

export function RunsScreen(props: RunsScreenProps) {
  const { theme, client, screen, decisions, runs, approvals, failoverBanner, onAcceptFailover,
    onDismissFailover, onOpenRun, onNavigate, onRefresh } = props;
  const [refreshing, setRefreshing] = useState(false);
  const [showArchived, setShowArchived] = useState(false);
  const [result, setResult] = useState("");
  const inbox = screen === "Inbox";
  const home = screen === "Home";
  const archivedCount = runs.data.filter(isArchived).length;
  const visibleRuns = showArchived ? runs.data : runs.data.filter((r) => !isArchived(r));
  const error = runs.error || (screen !== "Runs" && approvals.error);
  const loading = runs.loading || (inbox && approvals.loading);

  return (
    <FlatList<Decision | RunSummary>
      data={inbox ? decisions : home ? visibleRuns.slice(0, 5) : visibleRuns}
      keyboardShouldPersistTaps="handled"
      keyExtractor={(item) => "approval" in item ? `approval:${item.approval.id}` : "run" in item ? item.run.id : item.id}
      contentContainerStyle={ui.list}
      refreshControl={<RefreshControl refreshing={refreshing} tintColor={theme.ink} onRefresh={async () => {
        setRefreshing(true);
        try { await onRefresh(); } finally { setRefreshing(false); }
      }} />}
      ListHeaderComponent={
        <View>
          {failoverBanner && <View style={ui.notice}>
            <Text style={[ui.body, { color: theme.ink }]}>{failoverBanner.message}</Text>
            <View style={ui.actions}>
              <Action theme={theme} label={`Switch to ${failoverBanner.targetVm.name}`}
                onPress={() => onAcceptFailover(failoverBanner.targetVm.id)} />
              <Action theme={theme} label="Dismiss" onPress={onDismissFailover} />
            </View>
          </View>}
          {error && <Notice theme={theme} title="Couldn’t refresh this project" detail={error}
            error action="Retry" onPress={onRefresh} />}
          {inbox && <BotRequests client={client} theme={theme} refreshing={refreshing} />}
          {home && <Composer {...props} />}
          {!inbox && decisions.length > 0 && <Pressable style={[ui.row, { justifyContent: "space-between" }]}
            onPress={() => onNavigate("Inbox")}>
            <Text style={[ui.title, { color: theme.ink }]}>Inbox · {decisions.length} run decisions</Text>
            <Text style={{ color: theme.ink, fontSize: 22 }}>→</Text>
          </Pressable>}
          {result ? <Text accessibilityLiveRegion="polite" style={[ui.body, { color: theme.ink }]}>{result}</Text> : null}
          <View style={[ui.row, { justifyContent: "space-between", minHeight: 56 }]}>
            <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>
              {home ? "Recent runs" : inbox ? "Run decisions" : "Project runs"}
            </Text>
            <View style={ui.actions}>
              {!inbox && archivedCount > 0 && (
                <Action
                  theme={theme}
                  label={showArchived ? "Hide archived" : `Archived (${archivedCount})`}
                  onPress={() => setShowArchived((v) => !v)}
                />
              )}
              {home ? <Action theme={theme} label="All runs" onPress={() => onNavigate("Runs")} />
                : <Action theme={theme} label="Start a run" onPress={() => onNavigate("Home")} />}
            </View>
          </View>
        </View>
      }
      renderItem={({ item }) => "approval" in item
        ? <Approval item={item.approval} theme={theme} client={client} onOpen={onOpenRun}
            onRefresh={onRefresh} onResult={setResult} />
        : <RunRow run={"run" in item ? item.run : item} props={props} />}
      ListEmptyComponent={loading ? <Notice theme={theme} title={inbox ? "Checking for decisions…" : "Loading runs…"} loading />
        : error ? null : <Notice theme={theme} title={inbox ? "No run decisions waiting" : "No runs yet"}
          detail={inbox ? "Plan approvals, tool requests and paused runs appear here." : "Start a run from Home or choose another project."}
          action={inbox ? "View runs" : "Choose project"} onPress={() => onNavigate(inbox ? "Runs" : "Devices")} />}
    />
  );
}

const styles = StyleSheet.create({
  start: { alignSelf: "center", width: "100%", maxWidth: 620, gap: 18, paddingVertical: 30 },
  composer: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 10 },
  input: { minHeight: 102, maxHeight: 180, paddingHorizontal: 2, fontSize: 18, textAlignVertical: "top" },
});
