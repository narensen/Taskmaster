import React, { useEffect, useState } from "react";
import { Pressable, Text, Notice } from "../components/UI";
import { Alert, RefreshControl, ScrollView, StyleSheet, View } from "react-native";
import type { ThemePalette } from "../theme";
import type {
  AcpAgentInfo,
  MachineProfile,
  NativeProviderInfo,
  ProjectSummary,
} from "../types";
import type { TaskmasterClient } from "../transport/client";
import { isRoad } from "../transport/road";

interface MachinesScreenProps {
  theme: ThemePalette;
  machines: MachineProfile[];
  activeMachineId: string | null;
  client: TaskmasterClient | null;
  projects: ProjectSummary[];
  onSelectMachine: (id: string) => void;
  onSelectProject: (path: string) => void;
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
        <Text style={[styles.sectionTitle, { color: theme.ink }]}>Paired computers</Text>
        <Pressable accessibilityLabel="Pair a computer" onPress={onAddMachine} style={[styles.smallBtn, { borderColor: theme.line }]}>
          <Text style={[styles.smallBtnText, { color: theme.ink }]}>+ Pair</Text>
        </Pressable>
      </View>

      {refreshFailed && <Notice theme={theme} error title="Couldn’t refresh computers"
        detail="Showing the last known connection status." action="Retry" onPress={handleRefresh} />}

      {machines.map((m) => {
        const active = m.id === activeMachineId;
        return (
          <View key={m.id} style={[styles.card, {
            backgroundColor: theme.surface, borderColor: active ? theme.ink : theme.line,
          }]}>
            <Pressable accessibilityState={{ selected: active }} onPress={() => onSelectMachine(m.id)}>
              <View style={styles.rowBetween}>
                <View style={styles.titleCluster}>
                  <Text style={[styles.cardTitle, { color: theme.ink }]}>{m.name}</Text>
                  <Text style={[styles.rolePill, { color: theme.muted, borderColor: theme.line }]}>
                    {m.role === "oracle-vm" ? "Oracle VM" : m.role === "vmware" ? "VMware guest" : m.role}
                  </Text>
                </View>
                <Text style={[styles.monoMuted, { color: theme.muted }]}>{tierBadge(m)}</Text>
              </View>
              <Text style={[styles.endpoint, { color: theme.muted }]} numberOfLines={1}>
                {(isRoad(m.activeEndpoint) ? (m.way === "relay" ? "Through a relay that can't read it" : m.way ? "Straight to this phone" : "Works on any network") : m.activeEndpoint) || m.tailscaleUrl || m.directUrl || m.supabaseUrl || "No endpoint"}
              </Text>
            </Pressable>
            <View style={styles.cardFooter}>
              {active ? (
                <Text style={[styles.activeTag, { color: theme.ink }]}>Active computer</Text>
              ) : (
                <Pressable accessibilityLabel={`Switch to ${m.name}`} onPress={() => onSelectMachine(m.id)}>
                  <Text style={[styles.activeTag, { color: theme.ink }]}>Switch</Text>
                </Pressable>
              )}
              {machines.length > 1 ? (
                <Pressable accessibilityLabel={`Remove ${m.name}`} onPress={() => Alert.alert(
                  `Remove ${m.name}?`,
                  "You’ll need to pair again to use this computer on this phone.",
                  [
                    { text: "Cancel", style: "cancel" },
                    { text: "Remove", style: "destructive", onPress: () => onRemoveMachine(m.id) },
                  ],
                )}>
                  <Text style={{ color: theme.ink, fontSize: 12 }}>Remove</Text>
                </Pressable>
              ) : null}
            </View>
          </View>
        );
      })}

      <View style={styles.sectionHeader}>
        <Text style={[styles.sectionTitle, { color: theme.ink }]}>
          Projects ({projects.length})
        </Text>
      </View>
      <View style={[styles.listBox, { backgroundColor: theme.surface, borderColor: theme.line }]}>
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
                    {selected ? "● " : ""}
                    {p.name}
                  </Text>
                  <Text style={[styles.monoMuted, { color: theme.muted }]} numberOfLines={1}>
                    {p.path}
                  </Text>
                </View>
                {p.active_runs && p.active_runs > 0 ? (
                  <Text style={[styles.activeBadge, { color: theme.ink, borderColor: theme.ink }]}>
                    {p.active_runs} active
                  </Text>
                ) : null}
              </Pressable>
            );
          })
        )}
      </View>

      {acpAgents.length > 0 ? (
        <>
          <Text style={[styles.sectionTitle, { color: theme.ink, marginTop: 6 }]}>
            ACP Agents ({acpAgents.filter((a) => a.installed).length}/{acpAgents.length} installed)
          </Text>
          <View style={[styles.listBox, { backgroundColor: theme.surface, borderColor: theme.line }]}>
            {acpAgents.map((agent) => (
              <View key={agent.id} style={[styles.projectRow, { borderBottomColor: theme.line }]}>
                <View style={{ flex: 1 }}>
                  <Text style={[styles.projectName, { color: theme.ink }]}>{agent.name}</Text>
                  <Text style={[styles.monoMuted, { color: theme.muted }]}>{agent.binary}</Text>
                </View>
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: "600",
                    color: agent.installed ? theme.ink : theme.muted,
                  }}
                >
                  {agent.installed ? "Ready" : "Not installed"}
                </Text>
              </View>
            ))}
          </View>
        </>
      ) : null}

      {nativeProviders.length > 0 ? (
        <>
          <Text style={[styles.sectionTitle, { color: theme.ink, marginTop: 6 }]}>
            Providers and local models
          </Text>
          <View style={[styles.listBox, { backgroundColor: theme.surface, borderColor: theme.line }]}>
            {nativeProviders.slice(0, 8).map((p) => (
              <View key={p.id} style={[styles.projectRow, { borderBottomColor: theme.line }]}>
                <View style={{ flex: 1 }}>
                  <Text style={[styles.projectName, { color: theme.ink }]}>{p.name}</Text>
                  <Text style={[styles.monoMuted, { color: theme.muted }]} numberOfLines={1}>
                    {p.default_model || p.base_url}
                  </Text>
                </View>
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: "600",
                    color: p.local || p.has_key ? theme.ink : theme.muted,
                  }}
                >
                  {p.local ? "Local" : p.has_key ? "Key set" : "No key"}
                </Text>
              </View>
            ))}
          </View>
        </>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  container: { padding: 14, gap: 12, paddingBottom: 32 },
  sectionHeader: { flexDirection: "row", justifyContent: "space-between", alignItems: "center" },
  sectionTitle: { flexShrink: 1, fontSize: 16, fontWeight: "700" },
  smallBtn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 5 },
  smallBtnText: { fontSize: 12, fontWeight: "600" },
  card: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 6 },
  rowBetween: { gap: 4, marginBottom: 4 },
  titleCluster: { flexDirection: "row", alignItems: "center", gap: 8, flexWrap: "wrap" },
  cardTitle: { flexShrink: 1, fontSize: 16, fontWeight: "700" },
  rolePill: {
    fontSize: 10,
    fontWeight: "600",
    borderWidth: 1,
    borderRadius: 4,
    paddingHorizontal: 6,
    paddingVertical: 2,
    textTransform: "uppercase",
  },
  monoMuted: { fontSize: 13, fontFamily: "monospace" },
  endpoint: { fontSize: 12, fontFamily: "monospace" },
  cardFooter: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", marginTop: 4 },
  activeTag: { fontSize: 12, fontWeight: "600" },
  listBox: { borderWidth: 1, borderRadius: 12, overflow: "hidden" },
  emptyLine: { padding: 14, fontSize: 13 },
  projectRow: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    padding: 12,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 10,
  },
  projectName: { fontSize: 13, fontWeight: "600" },
  activeBadge: {
    fontSize: 11,
    fontWeight: "600",
    borderWidth: 1,
    borderRadius: 6,
    paddingHorizontal: 7,
    paddingVertical: 2,
  },
});
