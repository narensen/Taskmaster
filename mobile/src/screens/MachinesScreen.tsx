import React, { useEffect, useState } from "react";
import { Pressable, Text, Notice } from "../components/UI";
import { RefreshControl, ScrollView, StyleSheet, View } from "react-native";
import type { ThemePalette } from "../theme";
import type {
  AcpAgentInfo,
  MachineProfile,
  NativeProviderInfo,
  ProjectSummary,
} from "../types";
import type { TaskmasterClient } from "../transport/client";
import { isRoad } from "../transport/road";
import { Laptop, hueOf } from "../components/Scene";

interface MachinesScreenProps {
  theme: ThemePalette;
  machines: MachineProfile[];
  activeMachineId: string | null;
  client: TaskmasterClient | null;
  projects: ProjectSummary[];
  onSelectMachine: (id: string) => void;
  onSelectProject: (path: string) => void;
  /** One computer, or "all". The question comes from there. */
  onRemoveMachine: (id: string) => void;
  onAddMachine: () => void;
  onRefreshAll: () => Promise<void>;
}

function tierBadge(machine: MachineProfile): string {
  if (!machine.online) return "Offline";
  if (machine.tier === "direct") {
    return machine.latencyMs == null ? "Direct" : `Direct · ${machine.latencyMs} ms`;
  }
  if (machine.tier === "realtime") return "Realtime";
  if (machine.tier === "relay") return "Cloud queue";
  return "Offline";
}

function hostOf(url?: string | null): string {
  return url?.replace(/^https?:\/\//i, "").replace(/\/$/, "") ?? "";
}

export function MachinesScreen({
  theme,
  machines,
  activeMachineId,
  client,
  projects,
  onSelectMachine,
  onSelectProject,
  onRemoveMachine,
  onAddMachine,
  onRefreshAll,
}: MachinesScreenProps) {
  const [refreshing, setRefreshing] = useState(false);
  const [refreshFailed, setRefreshFailed] = useState(false);
  const [acpAgents, setAcpAgents] = useState<AcpAgentInfo[]>([]);
  const [nativeProviders, setNativeProviders] = useState<NativeProviderInfo[]>([]);

  useEffect(() => {
    if (!client) return;
    let alive = true;
    void Promise.allSettled([client.listAcpAgents(), client.listNativeProviders(false)]).then(
      ([acpRes, npRes]) => {
        if (!alive) return;
        setAcpAgents(acpRes.status === "fulfilled" ? acpRes.value : []);
        setNativeProviders(npRes.status === "fulfilled" ? npRes.value : []);
      }
    );
    return () => {
      alive = false;
    };
  }, [client, activeMachineId]);

  const ready = [
    ...acpAgents.filter((a) => a.installed).map((a) => ({ key: "a" + a.id, name: a.name, detail: "", kind: "Agent" })),
    ...nativeProviders.filter((p) => p.local || p.has_key).map((p) => ({ key: "p" + p.id, name: p.name, detail: p.default_model || "", kind: p.local ? "On the computer" : "Online" })),
  ];

  async function handleRefresh() {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshFailed(false);
    try {
      await onRefreshAll();
    } catch {
      setRefreshFailed(true);
    } finally {
      setRefreshing(false);
    }
  }

  return (
    <ScrollView
      style={{ flex: 1, backgroundColor: theme.bg }}
      contentContainerStyle={styles.container}
      refreshControl={
        <RefreshControl refreshing={refreshing} onRefresh={handleRefresh} tintColor={theme.ink} />
      }
    >
      <View style={styles.sectionHeader}>
        <Text accessibilityRole="header" style={[styles.heading, { color: theme.ink }]}>Paired computers</Text>
        <Pressable accessibilityLabel="Pair a computer" onPress={onAddMachine} style={[styles.pill, { backgroundColor: theme.accentBg }]}>
          <Text style={[styles.pillText, { color: theme.accentInk }]}>Pair</Text>
        </Pressable>
      </View>

      {refreshFailed && <Notice theme={theme} error title="Couldn’t refresh computers"
        detail="Showing the last known connection status." action="Retry" onPress={handleRefresh} />}

      {machines.map((m) => {
        const active = m.id === activeMachineId;
        const hue = hueOf(m.id);
        return (
          <View key={m.id} style={[styles.card, { backgroundColor: theme.surface, borderColor: active ? hue : theme.surface }]}>
            <Pressable accessibilityState={{ selected: active }} onPress={() => onSelectMachine(m.id)} style={styles.machine}>
              <View style={[styles.picture, { backgroundColor: hue + "2E" }]}><Laptop size={58} colour={hue} awake={m.online} /></View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <Text style={[styles.cardTitle, { color: theme.ink }]}>{m.name}</Text>
                <View style={styles.state}>
                  <View style={[styles.dot, { backgroundColor: m.online ? "#2FAE78" : theme.muted }]} />
                  <Text style={{ flexShrink: 1, color: theme.muted, fontSize: 15 }}>{tierBadge(m)}</Text>
                </View>
                <Text style={{ color: theme.muted, fontSize: 14 }} numberOfLines={2}>
                  {isRoad(m.activeEndpoint) ? (m.way === "relay" ? "Through a relay that can’t read it" : m.way ? "Straight to this phone" : "Works on any network") : hostOf(m.activeEndpoint || m.tailscaleUrl || m.directUrl) || (m.supabaseUrl ? "Through your cloud" : m.road ? "Works on any network" : "No address")}
                </Text>
              </View>
            </Pressable>
            <View style={styles.cardFooter}>
              {active ? (
                <Text style={[styles.activeTag, { color: theme.ink }]}>In use now</Text>
              ) : (
                <Pressable accessibilityLabel={`Switch to ${m.name}`} onPress={() => onSelectMachine(m.id)} style={[styles.pill, { backgroundColor: theme.accentSoft }]}>
                  <Text style={[styles.pillText, { color: theme.ink }]}>Switch</Text>
                </Pressable>
              )}
              <Pressable accessibilityLabel={`Remove ${m.name}`} onPress={() => onRemoveMachine(m.id)} style={{ paddingHorizontal: 8 }}>
                <Text style={[styles.pillText, { color: theme.danger }]}>Remove</Text>
              </Pressable>
            </View>
          </View>
        );
      })}
      {machines.length > 1 && (
        <Pressable onPress={() => onRemoveMachine("all")} style={{ alignItems: "center" }}>
          <Text style={[styles.pillText, { color: theme.danger }]}>Remove all {machines.length} computers</Text>
        </Pressable>
      )}

      <View style={styles.sectionHeader}>
        <Text style={[styles.sectionTitle, { color: theme.ink }]}>
          Projects ({projects.length})
        </Text>
      </View>
      <View style={[styles.listBox, { backgroundColor: theme.surface }]}>
        {projects.length === 0 ? (
          <Text style={[styles.emptyLine, { color: theme.muted }]}>
            No projects found. Open a project on your computer, then pull to refresh.
          </Text>
        ) : (
          projects.map((p) => {
            const selected = client?.profile.activeProject
              ? client.profile.activeProject === p.path
              : p.current;
            return (
              <Pressable
                key={p.path}
                accessibilityState={{ selected }}
                onPress={() => onSelectProject(p.path)}
                style={[styles.projectRow, { borderBottomColor: theme.line }]}
              >
                <View style={{ flex: 1 }}>
                  <Text style={[styles.projectName, { color: theme.ink }]}>
                    {p.name}
                  </Text>
                  <Text style={[styles.small, { color: theme.muted }]} numberOfLines={1}>
                    {p.path}
                  </Text>
                </View>
                {selected && <Text style={{ color: theme.accent, fontSize: 14, fontWeight: "600" }}>Open</Text>}
                {p.active_runs && p.active_runs > 0 ? (
                  <Text style={[styles.activeBadge, { color: theme.ink, backgroundColor: theme.accentSoft }]}>
                    {p.active_runs} active
                  </Text>
                ) : null}
              </Pressable>
            );
          })
        )}
      </View>

      {ready.length > 0 ? (
        <>
          <Text accessibilityRole="header" style={[styles.sectionTitle, { color: theme.ink, marginTop: 10 }]}>Ready on this computer</Text>
          <View style={[styles.listBox, { backgroundColor: theme.surface }]}>
            {ready.map((r) => (
              <View key={r.key} style={[styles.projectRow, { borderBottomColor: theme.line }]}>
                <View style={{ flex: 1 }}>
                  <Text style={[styles.projectName, { color: theme.ink }]}>{r.name}</Text>
                  {r.detail ? <Text style={{ color: theme.muted, fontSize: 14 }} numberOfLines={1}>{r.detail}</Text> : null}
                </View>
                <Text style={{ fontSize: 14, color: theme.muted }}>{r.kind}</Text>
              </View>
            ))}
          </View>
        </>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 16, gap: 14, paddingBottom: 40 },
  sectionHeader: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 12, marginTop: 6 },
  heading: { flexShrink: 1, fontSize: 24, fontWeight: "700", letterSpacing: -0.4 },
  sectionTitle: { flexShrink: 1, fontSize: 18, fontWeight: "700" },
  pill: { minHeight: 44, borderRadius: 22, paddingHorizontal: 20, alignItems: "center" },
  pillText: { fontSize: 15, fontWeight: "600" },
  card: { borderWidth: 2, borderRadius: 26, padding: 14, gap: 10 },
  machine: { flexDirection: "row", alignItems: "center", gap: 14 },
  picture: { width: 78, height: 70, borderRadius: 20, alignItems: "center", justifyContent: "center" },
  state: { flexDirection: "row", alignItems: "center", gap: 7 },
  dot: { width: 9, height: 9, borderRadius: 5 },
  cardTitle: { flexShrink: 1, fontSize: 18, fontWeight: "700" },
  small: { fontSize: 14 },
  cardFooter: { flexDirection: "row", justifyContent: "space-between", alignItems: "center" },
  activeTag: { fontSize: 15, fontWeight: "600" },
  listBox: { borderRadius: 24, overflow: "hidden" },
  emptyLine: { padding: 16, fontSize: 15, lineHeight: 21 },
  projectRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", paddingHorizontal: 16, paddingVertical: 12, borderBottomWidth: StyleSheet.hairlineWidth, gap: 10 },
  projectName: { fontSize: 16, fontWeight: "600" },
  activeBadge: { fontSize: 13, fontWeight: "600", borderRadius: 12, overflow: "hidden", paddingHorizontal: 10, paddingVertical: 4 },
});
