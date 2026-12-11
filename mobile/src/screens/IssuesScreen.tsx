import React, { useCallback, useEffect, useState } from "react";
import { ActivityIndicator, FlatList, Pressable, RefreshControl, StyleSheet, Text, View } from "react-native";
import type { ThemePalette } from "../theme";
import type { IssueSummary } from "../types";
import type { TaskmasterClient } from "../transport/client";

interface IssuesScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  onStartFixRun: (issue: IssueSummary) => Promise<void>;
}

export function IssuesScreen({ theme, client, onStartFixRun }: IssuesScreenProps) {
  const [issues, setIssues] = useState<IssueSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [startingKey, setStartingKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setError(null);
    try {
      const list = await client.listIssues();
      setIssues(list);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [client]);

  useEffect(() => {
    void load();
  }, [load]);

  const handleRefresh = async () => {
    setRefreshing(true);
    await load();
    setRefreshing(false);
  };

  if (loading) {
    return (
      <View style={styles.center}>
        <ActivityIndicator size="small" color={theme.ink} />
      </View>
    );
  }

  return (
    <FlatList
      data={issues}
      keyExtractor={(item) => `${item.host}:${item.key}`}
      contentContainerStyle={styles.list}
      refreshControl={<RefreshControl refreshing={refreshing} onRefresh={() => void handleRefresh()} />}
      ListHeaderComponent={
        error ? (
          <Text style={{ color: theme.statusFailed, fontSize: 12, marginBottom: 8 }}>{error}</Text>
        ) : null
      }
      ListEmptyComponent={
        <Text style={{ color: theme.muted, fontSize: 13, paddingVertical: 20 }}>
          No open issues found across GitHub, GitLab, Linear, or Jira.
        </Text>
      }
      renderItem={({ item }) => (
        <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
          <View style={styles.rowBetween}>
            <Text style={{ color: theme.muted, fontSize: 11, fontWeight: "700" }}>
              {item.host.toUpperCase()} · {item.key}
            </Text>
            <Text style={{ color: theme.muted, fontSize: 11 }}>{item.state}</Text>
          </View>
          <Text style={{ color: theme.ink, fontSize: 14, fontWeight: "600", marginTop: 4 }} numberOfLines={2}>
            {item.title}
          </Text>
          <View style={[styles.rowBetween, { marginTop: 8 }]}>
            <Text style={{ color: theme.muted, fontSize: 11 }} numberOfLines={1}>
              {item.labels.slice(0, 3).join(", ")}
            </Text>
            <Pressable
              disabled={startingKey === item.key}
              onPress={() => {
                setStartingKey(item.key);
                void onStartFixRun(item).finally(() => setStartingKey(null));
              }}
              style={[styles.btn, { backgroundColor: theme.accentBg }]}
            >
              <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                {startingKey === item.key ? "Starting…" : "Fix in Run"}
              </Text>
            </Pressable>
          </View>
        </View>
      )}
    />
  );
}

const styles = StyleSheet.create({
  center: { flex: 1, alignItems: "center", justifyContent: "center" },
  list: { padding: 12, gap: 10 },
  card: { borderWidth: 1, borderRadius: 10, padding: 12 },
  rowBetween: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 },
  btn: { paddingHorizontal: 10, paddingVertical: 6, borderRadius: 6 },
});
