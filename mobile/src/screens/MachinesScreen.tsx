import React, { useEffect, useState } from "react";
import { Pressable, RefreshControl, ScrollView, StyleSheet, Text, View } from "react-native";
import type { ThemePalette } from "../theme";
import type {
  AcpAgentInfo,
  MachineProfile,
  NativeProviderInfo,
  ProjectSummary,
} from "../types";
import type { TaskmasterClient } from "../transport/client";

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
  if (machine.tier === "direct") {
    const ms = machine.latencyMs ? `${machine.latencyMs}ms` : "<25ms";
    return `Direct · ${ms}`;
  }
  if (machine.tier === "realtime") return "Realtime Relay";
  if (machine.tier === "relay") return "Cloud Queue";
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
  const [acpAgents, setAcpAgents] = useState<AcpAgentInfo[]>([]);
  const [nativeProviders, setNativeProviders] = useState<NativeProviderInfo[]>([]);

  useEffect(() => {
    if (!client) return;
    let alive = true;
    void Promise.allSettled([client.listAcpAgents(), client.listNativeProviders(false)]).then(
      ([acpRes, npRes]) => {
        if (!alive) return;
        if (acpRes.status === "fulfilled") setAcpAgents(acpRes.value);
        if (npRes.status === "fulfilled") setNativeProviders(npRes.value);
      }
    );
    return () => {
      alive = false;
    };
  }, [client, activeMachineId]);

  async function handleRefresh() {
    setRefreshing(true);
    try {
      await onRefreshAll();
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
        <Text style={[styles.sectionTitle, { color: theme.ink }]}>Machines (Laptop ↔ Oracle VM)</Text>
        <Pressable onPress={onAddMachine} style={[styles.smallBtn, { borderColor: theme.line }]}>
          <Text style={[styles.smallBtnText, { color: theme.ink }]}>+ Pair</Text>
        </Pressable>
      </View>

      {machines.map((m) => {
        const active = m.id === activeMachineId;
        const dotColor = m.online
          ? m.tier === "direct"
            ? theme.statusDone
            : theme.statusBlocked
          : theme.statusFailed;
        return (
          <Pressable
            key={m.id}
            onPress={() => onSelectMachine(m.id)}
            style={[
              styles.card,
              {
                backgroundColor: theme.surface,
                borderColor: active ? theme.ink : theme.line,
              },
            ]}
          >
            <View style={styles.rowBetween}>
              <View style={styles.titleCluster}>
                <View style={[styles.dot, { backgroundColor: dotColor }]} />
                <Text style={[styles.cardTitle, { color: theme.ink }]}>{m.name}</Text>
                <Text style={[styles.rolePill, { color: theme.muted, borderColor: theme.line }]}>
                  {m.role === "oracle-vm" ? "Oracle ARM64" : m.role}
                </Text>
              </View>
              <Text style={[styles.monoMuted, { color: theme.muted }]}>{tierBadge(m)}</Text>
            </View>
            <Text style={[styles.endpoint, { color: theme.muted }]} numberOfLines={1}>
              {m.activeEndpoint || m.tailscaleUrl || m.directUrl || m.supabaseUrl || "No endpoint"}
            </Text>
            <View style={styles.cardFooter}>
              <Text style={[styles.activeTag, { color: active ? theme.ink : theme.muted }]}>
                {active ? "Active machine" : "Tap to switch"}
              </Text>
              {machines.length > 1 ? (
                <Pressable onPress={() => onRemoveMachine(m.id)}>
                  <Text style={{ color: theme.statusFailed, fontSize: 12 }}>Remove</Text>
                </Pressable>
              ) : null}
            </View>
          </Pressable>
        );
      })}

      <View style={styles.sectionHeader}>
        <Text style={[styles.sectionTitle, { color: theme.ink }]}>
          Concurrent Projects ({projects.length})
        </Text>
      </View>
      <View style={[styles.listBox, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        {projects.length === 0 ? (
          <Text style={[styles.emptyLine, { color: theme.muted }]}>
            No workspace repositories reported yet.
          </Text>
        ) : (
          projects.map((p) => {
            const selected = client?.profile.activeProject
              ? client.profile.activeProject === p.path
              : p.current;
            return (
              <Pressable
                key={p.path}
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
                  <Text style={[styles.activeBadge, { color: theme.statusDone, borderColor: theme.statusDone }]}>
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
                    color: agent.installed ? theme.statusDone : theme.muted,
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
            Native Agent & Local LLMs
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
                    color: p.local || p.has_key ? theme.statusDone : theme.muted,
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
  sectionTitle: { fontSize: 14, fontWeight: "700" },
  smallBtn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 5 },
  smallBtnText: { fontSize: 12, fontWeight: "600" },
  card: { borderWidth: 1, borderRadius: 12, padding: 12, gap: 6 },
  rowBetween: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 8 },
  titleCluster: { flexDirection: "row", alignItems: "center", gap: 8, flex: 1 },
  dot: { width: 8, height: 8, borderRadius: 4 },
  cardTitle: { fontSize: 15, fontWeight: "700" },
  rolePill: {
    fontSize: 10,
    fontWeight: "600",
    borderWidth: 1,
    borderRadius: 4,
    paddingHorizontal: 6,
    paddingVertical: 2,
    textTransform: "uppercase",
  },
  monoMuted: { fontSize: 11, fontFamily: "monospace" },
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
