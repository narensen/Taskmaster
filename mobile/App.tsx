import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AppState,
  Pressable,
  SafeAreaView,
  StyleSheet,
  Text,
  View,
  useColorScheme,
} from "react-native";
import { StatusBar } from "expo-status-bar";
import * as Linking from "expo-linking";
import { themeForScheme } from "./src/theme";
import type { ApprovalItem, MachineProfile, ProjectSummary, RunSummary } from "./src/types";
import {
  type LidCloseFailover,
  detectLidCloseFailover,
  loadMachines,
  probeMachineTier,
  saveMachines,
} from "./src/store/machines";
import { TaskmasterClient } from "./src/transport/client";
import {
  attachNotificationActionListener,
  notifyApprovalNeeded,
  registerActionableNotifications,
  syncRunProgressActivity,
} from "./src/native/notifications";
import { PairScreen } from "./src/screens/PairScreen";
import { MachinesScreen } from "./src/screens/MachinesScreen";
import { RunsScreen } from "./src/screens/RunsScreen";
import { RunDetailScreen } from "./src/screens/RunDetailScreen";
import { FilesScreen } from "./src/screens/FilesScreen";
import { IssuesScreen } from "./src/screens/IssuesScreen";
import { BotsScreen } from "./src/screens/BotsScreen";

type RootTab = "bots" | "runs" | "issues" | "files" | "machines";

export default function App() {
  const scheme = useColorScheme();
  const theme = useMemo(() => themeForScheme(scheme), [scheme]);

  const [machines, setMachines] = useState<MachineProfile[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [pairingOpen, setPairingOpen] = useState(false);
  const [incomingLink, setIncomingLink] = useState<string | null>(null);

  const [tab, setTab] = useState<RootTab>("runs");
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
  const [projects, setProjects] = useState<ProjectSummary[]>([]);
  const [runs, setRuns] = useState<RunSummary[]>([]);
  const [approvals, setApprovals] = useState<ApprovalItem[]>([]);
  const [repoFiles, setRepoFiles] = useState<string[]>([]);
  const [failoverBanner, setFailoverBanner] = useState<LidCloseFailover | null>(null);

  const seenApprovalIds = useRef<Set<string>>(new Set());
  const prevOnlineById = useRef<Map<string, boolean>>(new Map());

  const activeMachine = useMemo(
    () => machines.find((m) => m.id === activeId) ?? machines[0] ?? null,
    [machines, activeId]
  );

  const client = useMemo(
    () => (activeMachine ? new TaskmasterClient(activeMachine) : null),
    [activeMachine]
  );

  // Load persisted machines and handle `taskmaster://pair#...` deep links.
  useEffect(() => {
    void loadMachines().then(({ machines: saved, activeId: savedActive }) => {
      setMachines(saved);
      setActiveId(savedActive && saved.some((m) => m.id === savedActive) ? savedActive : saved[0]?.id ?? null);
      setLoaded(true);
    });

    void Linking.getInitialURL().then((url) => {
      if (url && url.includes("pair")) {
        setIncomingLink(url);
        setPairingOpen(true);
      }
    });
    const sub = Linking.addEventListener("url", ({ url }) => {
      if (url && url.includes("pair")) {
        setIncomingLink(url);
        setPairingOpen(true);
      }
    });
    return () => sub.remove();
  }, []);

  // Register lock-screen actionable notifications (Approve/Deny, Retry/Stop).
  useEffect(() => {
    void registerActionableNotifications();
  }, []);

  useEffect(() => {
    if (!client) return;
    return attachNotificationActionListener({
      onApprove: async (id) => {
        await client.decideApproval(id, "allow");
      },
      onDeny: async (id) => {
        await client.decideApproval(id, "deny");
      },
      onResumeRun: async (runId) => {
        await client.resumeRun(runId);
      },
      onCancelRun: async (runId) => {
        await client.cancelRun(runId, "graceful");
      },
      onOpenRun: (runId) => {
        setSelectedRunId(runId);
        setTab("runs");
      },
    });
  }, [client]);

  const probeAllMachines = useCallback(async () => {
    if (machines.length === 0) return;
    const probed = await Promise.all(
      machines.map(async (m) => {
        const res = await probeMachineTier(m);
        return {
          ...m,
          tier: res.tier,
          activeEndpoint: res.activeEndpoint,
          latencyMs: res.latencyMs,
          online: res.online,
          lastSeenAt: res.online ? new Date().toISOString() : m.lastSeenAt,
        };
      })
    );
    const nextActive = probed.find((m) => m.id === activeId) ?? probed[0];
    if (nextActive) {
      const wasOnline = prevOnlineById.current.get(nextActive.id) ?? false;
      const failover = detectLidCloseFailover(nextActive, wasOnline, probed);
      if (failover) {
        setFailoverBanner(failover);
      }
    }
    for (const m of probed) {
      prevOnlineById.current.set(m.id, m.online);
    }
    setMachines(probed);
    void saveMachines(probed, activeId);
  }, [machines, activeId]);

  const refreshActiveData = useCallback(async () => {
    if (!client) return;
    try {
      const [runsRes, approvalsRes, projectsRes, filesRes] = await Promise.allSettled([
        client.listRuns(),
        client.listApprovals(),
        client.listProjects(),
        client.listFiles(),
      ]);

      if (runsRes.status === "fulfilled") {
        setRuns(runsRes.value);
        for (const r of runsRes.value.slice(0, 3)) {
          if (r.active || r.needs_you) {
            void syncRunProgressActivity(r);
          }
        }
      }
      if (approvalsRes.status === "fulfilled") {
        setApprovals(approvalsRes.value);
        for (const apr of approvalsRes.value) {
          if (!seenApprovalIds.current.has(apr.id)) {
            seenApprovalIds.current.add(apr.id);
            void notifyApprovalNeeded(apr);
          }
        }
      }
      if (projectsRes.status === "fulfilled") {
        setProjects(projectsRes.value.projects);
      }
      if (filesRes.status === "fulfilled") {
        setRepoFiles(filesRes.value);
      }
    } catch {
      // Handled per-screen.
    }
  }, [client]);

  useEffect(() => {
    if (!client) return;
    void refreshActiveData();
    const poll = setInterval(() => {
      void refreshActiveData();
    }, 8000);
    const appSub = AppState.addEventListener("change", (next) => {
      if (next === "active") {
        void probeAllMachines();
        void refreshActiveData();
      }
    });
    return () => {
      clearInterval(poll);
      appSub.remove();
    };
  }, [client, refreshActiveData, probeAllMachines]);

  function handlePaired(machine: MachineProfile) {
    const next = [...machines.filter((m) => m.id !== machine.id), machine];
    setMachines(next);
    setActiveId(machine.id);
    prevOnlineById.current.set(machine.id, machine.online);
    void saveMachines(next, machine.id);
    setPairingOpen(false);
    setIncomingLink(null);
    setSelectedRunId(null);
    setTab("runs");
  }

  function handleSelectMachine(id: string) {
    setActiveId(id);
    setSelectedRunId(null);
    setFailoverBanner(null);
    void saveMachines(machines, id);
  }

  function handleRemoveMachine(id: string) {
    const next = machines.filter((m) => m.id !== id);
    const nextActive = activeId === id ? next[0]?.id ?? null : activeId;
    setMachines(next);
    setActiveId(nextActive);
    void saveMachines(next, nextActive);
  }

  function handleSelectProject(projectPath: string) {
    if (!activeMachine) return;
    const next = machines.map((m) =>
      m.id === activeMachine.id ? { ...m, activeProject: projectPath } : m
    );
    setMachines(next);
    void saveMachines(next, activeMachine.id);
    setSelectedRunId(null);
    setTab("runs");
  }

  if (!loaded) {
    return <SafeAreaView style={[styles.safe, { backgroundColor: theme.bg }]} />;
  }

  if (pairingOpen || !activeMachine || !client) {
    return (
      <SafeAreaView style={[styles.safe, { backgroundColor: theme.bg }]}>
        <StatusBar style={theme.mode === "dark" ? "light" : "dark"} />
        <PairScreen
          theme={theme}
          initialLink={incomingLink}
          onPaired={handlePaired}
          onCancel={activeMachine ? () => setPairingOpen(false) : undefined}
        />
      </SafeAreaView>
    );
  }

  const activeProjectName =
    projects.find((p) => p.path === activeMachine.activeProject)?.name ||
    projects.find((p) => p.current)?.name ||
    "Workspace";

  return (
    <SafeAreaView style={[styles.safe, { backgroundColor: theme.bg }]}>
      <StatusBar style={theme.mode === "dark" ? "light" : "dark"} />

      {!selectedRunId ? (
        <View style={[styles.header, { backgroundColor: theme.surface, borderBottomColor: theme.line }]}>
          <View style={{ flex: 1 }}>
            <Text style={[styles.brand, { color: theme.ink }]}>Taskmaster</Text>
            <Text style={[styles.subline, { color: theme.muted }]} numberOfLines={1}>
              {activeMachine.name} · {activeProjectName} ·{" "}
              {activeMachine.tier === "direct"
                ? `Direct ${activeMachine.latencyMs ?? "<25"}ms`
                : activeMachine.tier === "realtime"
                  ? "Realtime"
                  : activeMachine.tier === "relay"
                    ? "Cloud Queue"
                    : "Offline"}
            </Text>
          </View>
          <Pressable
            onPress={() => setTab("machines")}
            style={[styles.switchPill, { borderColor: theme.line, backgroundColor: theme.surfaceElevated }]}
          >
            <View
              style={[
                styles.dot,
                {
                  backgroundColor: activeMachine.online
                    ? activeMachine.tier === "direct"
                      ? theme.statusDone
                      : theme.statusBlocked
                    : theme.statusFailed,
                },
              ]}
            />
            <Text style={{ color: theme.ink, fontSize: 11, fontWeight: "600" }}>
              {activeMachine.role === "oracle-vm" ? "VM" : "Host"}
            </Text>
          </Pressable>
        </View>
      ) : null}

      <View style={{ flex: 1 }}>
        {selectedRunId ? (
          <RunDetailScreen
            theme={theme}
            client={client}
            runId={selectedRunId}
            repoFiles={repoFiles}
            approvals={approvals}
            onBack={() => setSelectedRunId(null)}
            onRefreshParent={refreshActiveData}
          />
        ) : tab === "bots" ? (
          <BotsScreen theme={theme} client={client} repoFiles={repoFiles} />
        ) : tab === "runs" ? (
          <RunsScreen
            theme={theme}
            client={client}
            runs={runs}
            approvals={approvals}
            repoFiles={repoFiles}
            failoverBanner={failoverBanner}
            onAcceptFailover={(vmId) => handleSelectMachine(vmId)}
            onDismissFailover={() => setFailoverBanner(null)}
            onOpenRun={(id) => setSelectedRunId(id)}
            onRefresh={refreshActiveData}
          />
        ) : tab === "issues" ? (
          <IssuesScreen
            theme={theme}
            client={client}
            onStartFixRun={async (iss) => {
              const created = await client.createRun({
                prompt: `Fix issue ${iss.key}: ${iss.title}\n${iss.url}`,
                mode: "auto",
              });
              await refreshActiveData();
              setTab("runs");
              setSelectedRunId(created.id);
            }}
          />
        ) : tab === "files" ? (
          <FilesScreen
            theme={theme}
            client={client}
            files={repoFiles}
            onRefreshFiles={refreshActiveData}
          />
        ) : (
          <MachinesScreen
            theme={theme}
            machines={machines}
            activeMachineId={activeMachine.id}
            client={client}
            projects={projects}
            onSelectMachine={handleSelectMachine}
            onSelectProject={handleSelectProject}
            onRemoveMachine={handleRemoveMachine}
            onAddMachine={() => setPairingOpen(true)}
            onRefreshAll={async () => {
              await probeAllMachines();
              await refreshActiveData();
            }}
          />
        )}
      </View>

      {!selectedRunId ? (
        <View style={[styles.bottomNav, { backgroundColor: theme.surface, borderTopColor: theme.line }]}>
          {(
            [
              { id: "bots", label: "Bots" },
              { id: "runs", label: approvals.length > 0 ? `Runs (${approvals.length})` : "Runs" },
              { id: "issues", label: "Issues" },
              { id: "files", label: "Files" },
              { id: "machines", label: "Machines" },
            ] as Array<{ id: RootTab; label: string }>
          ).map((item) => {
            const active = tab === item.id;
            return (
              <Pressable key={item.id} onPress={() => setTab(item.id)} style={styles.navItem}>
                <Text
                  style={{
                    color: active ? theme.ink : theme.muted,
                    fontSize: 13,
                    fontWeight: active ? "700" : "500",
                  }}
                >
                  {item.label}
                </Text>
              </Pressable>
            );
          })}
        </View>
      ) : null}
    </SafeAreaView>
  );
}

const styles = StyleSheet.create({
  safe: { flex: 1 },
  header: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderBottomWidth: 1,
    gap: 10,
  },
  brand: { fontSize: 17, fontWeight: "700", letterSpacing: -0.2 },
  subline: { fontSize: 11, fontFamily: "monospace", marginTop: 2 },
  switchPill: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 6,
  },
  dot: { width: 7, height: 7, borderRadius: 4 },
  bottomNav: { flexDirection: "row", borderTopWidth: 1, paddingVertical: 10 },
  navItem: { flex: 1, alignItems: "center", paddingVertical: 4 },
});
