import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FlatList, ScrollView, StyleSheet, View } from "react-native";
import { Action, Notice, Pressable, Text, TextInput, ui } from "../components/UI";
import { VoiceButton } from "../components/VoiceButton";
import { Approval } from "../components/Approval";
import type { ThemePalette } from "../theme";
import type { AgentEntry, ApprovalItem } from "../types";
import type { TaskmasterClient, StreamSubscription } from "../transport/client";
import { DiffCardView } from "../components/DiffCardView";
import { PreviewScreen } from "./PreviewScreen";
import { messageOf, useResource } from "../useResource";
import { runAction, runStatus, switchRole } from "../runState";

interface RunProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  runId: string;
}

interface RunDetailScreenProps extends RunProps {
  repoFiles: string[];
  approvals: ApprovalItem[];
  approvalError: string | null;
  onBack: () => void;
  onRefreshParent: () => Promise<void>;
}

function Changes({ theme, client, runId, onAsk }: RunProps & { onAsk: (path: string, header: string) => void }) {
  const diff = useResource(useCallback(async () => (await client.getDiff(runId)).diff, [client, runId]), "");
  return (
    <View style={[ui.flex, { padding: 14 }]}>
      {diff.loading ? <Notice theme={theme} loading title="Loading changes…" />
        : diff.error ? <Notice theme={theme} title="Couldn’t load changes" detail={diff.error} error
            action="Retry" onPress={diff.refresh} />
        : !diff.data ? <Notice theme={theme} title="No changes yet" detail="Edits will appear here as work continues."
            action="Refresh" onPress={diff.refresh} />
        : <DiffCardView rawDiff={diff.data} theme={theme} onAskAboutFile={onAsk} />}
    </View>
  );
}

const Entry = memo(function Entry({ theme, client, runId, entry }: RunProps & { entry: AgentEntry }) {
  const [full, setFull] = useState<AgentEntry | null>(null);
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const e = full ?? entry;
  const content = e.text || e.command || e.output || e.reason;
  async function expand() {
    if (entry.body_index == null) return;
    setPending(true);
    setError("");
    try { setFull(await client.agentEntry(runId, entry.body_index)); }
    catch (err) { setError(messageOf(err)); }
    finally { setPending(false); }
  }
  return (
    <View style={[ui.section, { borderColor: theme.line }]}>
      <Text style={[ui.meta, { color: theme.muted }]}>
        {[e.agent?.role || e.agent?.id, e.kind, e.tool].filter(Boolean).join(" · ")}
      </Text>
      {(e.kind === "html_render" || e.kind === "document" || e.tool === "render_ui_preview") &&
        <Text style={[ui.title, { color: theme.ink }]}>Preview or document</Text>}
      {content ? <Text selectable style={[ui.body, { color: theme.ink }]}>{content}</Text> : null}
      {e.diff ? <Text selectable style={[ui.mono, { color: theme.ink }]}>{e.diff}</Text> : null}
      {error ? <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text> : null}
      {e.body_omitted && e.body_index != null && <Action theme={theme} label={pending ? "Loading…" : "Read full entry"}
        disabled={pending} onPress={expand} />}
    </View>
  );
});

const NoteComposer = memo(function NoteComposer({
  theme,
  client,
  repoFiles,
  busy,
  actionError,
  onError,
  onSend,
  pendingAppend,
}: {
  theme: ThemePalette;
  client: TaskmasterClient;
  repoFiles: string[];
  busy: boolean;
  actionError: string | null;
  onError: (msg: string | null) => void;
  onSend: (text: string) => Promise<boolean>;
  pendingAppend: { id: number; text: string } | null;
}) {
  const [note, setNote] = useState("");
  const lastAppendId = useRef(0);

  useEffect(() => {
    if (!pendingAppend || pendingAppend.id === lastAppendId.current) return;
    lastAppendId.current = pendingAppend.id;
    setNote((prev) => [prev, pendingAppend.text].filter(Boolean).join("\n") + " ");
  }, [pendingAppend]);

  return (
    <View style={[styles.composer, { borderColor: theme.line }]}>
      {actionError && <ScrollView style={{ maxHeight: 80 }}>
        <Text accessibilityRole="alert" style={[ui.meta, { color: theme.ink }]}>{actionError}</Text>
      </ScrollView>}
      <TextInput accessibilityLabel="Run note" placeholder="Steer this run or send a follow-up"
        placeholderTextColor={theme.muted} value={note} editable={!busy} onChangeText={setNote} multiline
        style={{ color: theme.ink, maxHeight: 105 }} />
      <View style={[ui.actions, { justifyContent: "space-between" }]}>
        <VoiceButton theme={theme} client={client} files={repoFiles} disabled={busy} onError={onError}
          onTranscript={(text) => setNote((prev) => prev ? `${prev} ${text}` : text)} />
        <Action theme={theme} label={busy ? "Working…" : "Send"} primary disabled={busy || !note.trim()}
          onPress={() => {
            const trimmed = note.trim();
            if (!trimmed) return;
            void onSend(trimmed).then((ok) => { if (ok) setNote(""); });
          }} />
      </View>
    </View>
  );
});

function ProviderChoices({ theme, client, role, busy, onSelect }: {
  theme: ThemePalette;
  client: TaskmasterClient;
  role: string;
  busy: boolean;
  onSelect: (provider: string) => void;
}) {
  const [provider, setProvider] = useState("");
  const direct = client.transportMeta.tier === "direct";
  const choices = useResource(useCallback(async () => direct ? client.installedProviders() : [], [client, direct]), []);
  return (
    <View>
      <Text style={[ui.meta, { color: theme.muted }]}>Switch {role} to the provider’s default model for this run.</Text>
      {!direct ? <>
        <TextInput accessibilityLabel="Provider ID" placeholder="Provider ID on the host" placeholderTextColor={theme.muted}
          style={[ui.field, { borderColor: theme.line, color: theme.ink }]} autoCapitalize="none" autoCorrect={false}
          value={provider} onChangeText={setProvider} />
        <Action theme={theme} label="Apply provider" disabled={busy || !provider.trim()} onPress={() => onSelect(provider.trim())} />
      </> : choices.loading ? <Notice theme={theme} loading title="Checking providers…" />
        : choices.error || !choices.data.length ? <Notice theme={theme} title="No available providers"
            detail={choices.error || "Set up a provider on the host."} action="Retry" onPress={choices.refresh} />
        : <View style={ui.actions}>{choices.data.map((p) => (
            <Action key={p.id} theme={theme} label={p.name} disabled={busy} onPress={() => onSelect(p.id)} />
          ))}</View>}
    </View>
  );
}

export function RunDetailScreen(props: RunDetailScreenProps) {
  const { theme, client, runId, repoFiles, approvals, approvalError, onBack, onRefreshParent } = props;
  const [tab, setTab] = useState<"Activity" | "Changes" | "Preview">("Activity");
  const { data: run, error, refresh } = useResource(useCallback(() => client.getRun(runId), [client, runId]), null);
  const [entries, setEntries] = useState<AgentEntry[]>([]);
  const [streamError, setStreamError] = useState("");
  const [generation, setGeneration] = useState(0);
  const [pendingAppend, setPendingAppend] = useState<{ id: number; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [result, setResult] = useState("");
  const [switching, setSwitching] = useState(false);
  const runApprovals = useMemo(() => approvals.filter((a) => a.run === runId), [approvals, runId]);
  const agentQueueRef = useRef<AgentEntry[]>([]);

  useEffect(() => {
    let closed = false;
    let sub: StreamSubscription | undefined;
    let pending: ReturnType<typeof setTimeout> | undefined;
    let flushTimer: ReturnType<typeof setTimeout> | undefined;
    agentQueueRef.current = [];
    setStreamError("");
    // One open feed × pushes/sec. Bound the window and coalesce event bursts
    // (including the initial replay) into a single detail read per 400 ms.
    function update() {
      if (closed || pending) return;
      pending = setTimeout(() => {
        pending = undefined;
        if (!closed) void refresh();
      }, 400);
    }
    function flushAgents() {
      if (flushTimer) {
        clearTimeout(flushTimer);
        flushTimer = undefined;
      }
      if (closed || agentQueueRef.current.length === 0) return;
      const batch = agentQueueRef.current;
      agentQueueRef.current = [];
      setEntries((prev) => {
        const merged = prev.concat(batch);
        return merged.length > 400 ? merged.slice(-400) : merged;
      });
    }
    async function follow() {
      let cursor = 0;
      try {
        const snap = await client.getAgents(runId);
        if (closed) return;
        cursor = snap.next;
        setEntries(snap.entries.slice(-400).map((e, i, list) => ({ ...e, index: cursor - list.length + i })));
      } catch (err) {
        if (closed) return;
        setStreamError(messageOf(err));
        if (client.transportMeta.tier === "direct") return;
      }
      sub = client.subscribeRunStream(runId, {
        onAgent: (entry) => {
          if (closed) return;
          agentQueueRef.current.push({ ...entry, index: cursor++ });
          if (!flushTimer) {
            flushTimer = setTimeout(flushAgents, 100);
          }
        },
        onEvent: update,
        onIdle: () => {
          if (closed) return;
          flushAgents();
          update();
          void onRefreshParent();
        },
        onError: () => {
          if (!closed) setStreamError("Live updates stopped. Reconnect to see the latest activity.");
        },
      }, { agentsAfter: cursor });
    }
    void follow();
    return () => {
      closed = true;
      if (pending) clearTimeout(pending);
      if (flushTimer) clearTimeout(flushTimer);
      agentQueueRef.current = [];
      sub?.close();
    };
  }, [client, runId, generation, refresh, onRefreshParent]);

  function reconnect() {
    setGeneration((n) => n + 1);
    void refresh();
  }

  const act = useCallback(async (send: () => Promise<void>, success: string): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    setActionError(null);
    setResult("");
    try {
      await send();
      setResult(success);
      setSwitching(false);
      // The daemon closes the feed on idle, so a resumed turn needs a new subscription.
      setGeneration((n) => n + 1);
      await Promise.all([refresh(), onRefreshParent()]);
      return true;
    } catch (err) {
      setActionError(messageOf(err));
      return false;
    } finally {
      setBusy(false);
    }
  }, [busy, refresh, onRefreshParent]);

  const sendNote = useCallback(
    (text: string) => act(() => client.sendNote(runId, text, "master"), "Note sent."),
    [act, client, runId]
  );

  const renderEntry = useCallback(
    ({ item }: { item: AgentEntry }) => <Entry theme={theme} client={client} runId={runId} entry={item} />,
    [theme, client, runId]
  );

  const action = run && runAction(run);
  const spend = run?.spent?.cost_usd;
  const role = run ? switchRole(run) : "";
  const canSwitch = action === "retry" || action === "budget";

  return (
    <View style={ui.flex} onAccessibilityEscape={onBack}>
      <View style={[ui.row, styles.top]}>
        <Action theme={theme} label="Back" glyph="←" onPress={onBack} />
        <Text accessibilityRole="header" style={[ui.mono, ui.flex, { color: theme.ink }]} numberOfLines={1}>{runId}</Text>
        <Action theme={theme} label="Refresh run" glyph="↻" onPress={reconnect} />
      </View>
      <View style={[ui.row, { borderBottomWidth: StyleSheet.hairlineWidth, borderColor: theme.line }]}>
        {(["Activity", "Changes", "Preview"] as const).map((label) => (
          <Pressable key={label} accessibilityRole="tab" accessibilityState={{ selected: tab === label }}
            style={[ui.flex, styles.tab, { borderColor: tab === label ? theme.ink : "transparent" }]}
            onPress={() => setTab(label)}>
            <Text style={[ui.meta, { color: tab === label ? theme.ink : theme.muted }]}>{label}</Text>
          </Pressable>
        ))}
      </View>
      {tab === "Activity" ? <>
        <FlatList data={entries} keyExtractor={(e) => String(e.index)} contentContainerStyle={ui.list}
          keyboardShouldPersistTaps="handled"
          ListHeaderComponent={<View>
            {error && <Notice theme={theme} title="Couldn’t refresh this run" detail={error} error action="Retry" onPress={reconnect} />}
            {run ? <>
              <View style={ui.notice}>
                <Text style={[ui.title, { color: theme.ink }]}>{run.prompt || run.prompt_head || run.id}</Text>
                <Text style={[ui.body, { color: theme.ink }]}>{runStatus(run)}</Text>
                {typeof spend === "number" && <Text style={[ui.mono, { color: theme.muted }]}>Spent ${spend.toFixed(2)}</Text>}
                {action === "budget" && <Text style={[ui.meta, { color: theme.muted }]}>
                  Resuming allows this run to keep spending beyond the estimate.
                </Text>}
                {action === "approve" && run.plan?.pages?.map((page) => (
                  <View key={page.id} style={{ gap: 4 }}>
                    <Text style={[ui.title, { color: theme.ink }]}>{page.id}</Text>
                    {page.brief ? <Text style={[ui.body, { color: theme.ink }]}>{page.brief}</Text> : null}
                    {page.done ? <Text style={[ui.meta, { color: theme.muted }]}>{page.done}</Text> : null}
                    <Text style={[ui.mono, { color: theme.muted }]}>
                      {[page.route, page.owned_glob].filter(Boolean).join(" · ")}
                    </Text>
                  </View>
                ))}
                {action === "approve" && !run.plan?.pages?.length && <Notice theme={theme}
                  title="The plan isn’t available yet" detail="Refresh to review it before approving."
                  action="Refresh" onPress={reconnect} />}
                <View style={ui.actions}>
                  {action === "approve" && !!run.plan?.pages?.length && <Action theme={theme} primary label="Approve plan" disabled={busy || !!error}
                    onPress={() => act(() => client.approveRun(runId), "Plan approved.")} />}
                  {action === "budget" && <Action theme={theme} primary label="Resume over budget" disabled={busy}
                    onPress={() => act(() => client.resumeRun(runId, { override_budget: true }), "Resume requested.")} />}
                  {(action === "resume" || action === "retry") && <Action theme={theme} primary
                    label={action === "resume" ? "Resume" : "Retry"} disabled={busy}
                    onPress={() => act(() => client.resumeRun(runId), "Resume requested.")} />}
                  {canSwitch && <Action theme={theme} label={switching ? "Close provider list" : "Switch provider"}
                    disabled={busy} onPress={() => setSwitching(!switching)} />}
                  {(action === "stop" || canSwitch) && <Action theme={theme} label="Stop" disabled={busy}
                    onPress={() => act(() => client.cancelRun(runId, "graceful"), "Stop requested.")} />}
                </View>
                {canSwitch && switching && <ProviderChoices theme={theme} client={client} role={role} busy={busy}
                  onSelect={(provider) => act(() => client.switchProvider(runId, role, provider), `Switched ${role} to ${provider}.`)} />}
                {result ? <Text accessibilityLiveRegion="polite" style={[ui.meta, { color: theme.ink }]}>{result}</Text> : null}
              </View>
              {approvalError && <Notice theme={theme} title="Couldn’t refresh approvals" detail={approvalError}
                error action="Retry" onPress={onRefreshParent} />}
              {runApprovals.map((item) => <Approval key={item.id} theme={theme} client={client} item={item}
                onRefresh={onRefreshParent} onResult={setResult} />)}
              {run.pages?.map((p) => <View key={p.id} style={[ui.row, { paddingVertical: 5 }]}>
                <Text style={[ui.mono, ui.flex, { color: theme.ink }]}>{p.id}</Text>
                <Text style={[ui.meta, { color: theme.muted }]}>{p.state}</Text>
              </View>)}
              {!run.active && run.report && (
                <View style={ui.notice}>
                  <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Checks</Text>
                  {run.report.checks?.length ? run.report.checks.map((check, i) => (
                    <View key={`${check.name}-${i}`} style={ui.row}>
                      <Text style={[ui.body, ui.flex, { color: theme.ink }]}>{check.name}</Text>
                      <Text style={[ui.meta, { color: theme.ink }]}>{check.status === "timeout" ? "timed out" : check.status}</Text>
                    </View>
                  )) : <Text style={[ui.meta, { color: theme.muted }]}>No check results recorded.</Text>}
                </View>
              )}
              {streamError ? <Notice theme={theme} title="Activity unavailable" detail={streamError}
                action="Reconnect" onPress={reconnect} /> : null}
            </> : !error && <Notice theme={theme} loading title="Loading run…" />}
          </View>}
          ListEmptyComponent={run && !streamError ? <Notice theme={theme}
            title={run.active ? "Waiting for activity…" : "No activity recorded"} action="Refresh" onPress={reconnect} /> : null}
          renderItem={renderEntry} />
        <NoteComposer
          theme={theme}
          client={client}
          repoFiles={repoFiles}
          busy={busy}
          actionError={actionError}
          onError={setActionError}
          onSend={sendNote}
          pendingAppend={pendingAppend}
        />
      </> : tab === "Changes" ? <Changes theme={theme} client={client} runId={runId} onAsk={(path, hunk) => {
        setPendingAppend({ id: Date.now(), text: `Regarding \`${path}\` (${hunk})` });
        setTab("Activity");
      }} /> : <PreviewScreen theme={theme} client={client} runId={runId} onSendDesignNote={async (text) => {
        await client.sendNote(runId, text, "master");
        setTab("Activity");
        reconnect();
        void onRefreshParent();
      }} />}
    </View>
  );
}

const styles = StyleSheet.create({
  top: { paddingHorizontal: 6, minHeight: 48 },
  tab: { alignItems: "center", borderBottomWidth: 2, paddingVertical: 6 },
  composer: { paddingHorizontal: 14, paddingVertical: 6, borderTopWidth: StyleSheet.hairlineWidth },
});
