import React, { memo, useCallback, useMemo, useState } from "react";
import {
  ActivityIndicator,
  FlatList,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import type { ThemePalette } from "../theme";
import type { TaskmasterClient } from "../transport/client";

const CHUNK_LINES = 50;

const FileChunk = memo(function FileChunk({ text, color }: { text: string; color: string }) {
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false}>
      <Text selectable style={[styles.codeText, { color }]}>
        {text}
      </Text>
    </ScrollView>
  );
});

interface FilesScreenProps {
  theme: ThemePalette;
  client: TaskmasterClient;
  files: string[];
  onRefreshFiles: () => Promise<void>;
  onInsertReference?: (path: string) => void;
}

export function FilesScreen({
  theme,
  client,
  files,
  onRefreshFiles,
  onInsertReference,
}: FilesScreenProps) {
  const [query, setQuery] = useState("");
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [content, setContent] = useState<string>("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return files.slice(0, 200);
    return files.filter((f) => f.toLowerCase().includes(q)).slice(0, 200);
  }, [files, query]);

  const contentChunks = useMemo(() => {
    if (!content) return [];
    const lines = content.split("\n");
    const chunks: Array<{ key: string; text: string }> = [];
    for (let i = 0; i < lines.length; i += CHUNK_LINES) {
      chunks.push({
        key: `${selectedPath ?? ""}:${i}`,
        text: lines.slice(i, i + CHUNK_LINES).join("\n"),
      });
    }
    return chunks;
  }, [content, selectedPath]);

  const renderChunk = useCallback(
    ({ item }: { item: { key: string; text: string } }) => (
      <FileChunk text={item.text} color={theme.ink} />
    ),
    [theme.ink]
  );

  async function openFile(path: string) {
    setSelectedPath(path);
    setLoading(true);
    setError(null);
    try {
      const res = await client.readFile(path);
      setContent(res.content ?? "");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setContent("");
    } finally {
      setLoading(false);
    }
  }

  if (selectedPath) {
    return (
      <View style={[styles.root, { backgroundColor: theme.bg }]}>
        <View style={[styles.viewerBar, { borderBottomColor: theme.line, backgroundColor: theme.surface }]}>
          <Pressable onPress={() => setSelectedPath(null)} style={[styles.btn, { borderColor: theme.line }]}>
            <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>← Files</Text>
          </Pressable>
          <Text style={[styles.viewerPath, { color: theme.ink }]} numberOfLines={1}>
            {selectedPath}
          </Text>
          {onInsertReference ? (
            <Pressable
              onPress={() => onInsertReference(selectedPath)}
              style={[styles.btn, { borderColor: theme.line }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Mention</Text>
            </Pressable>
          ) : null}
        </View>
        {loading ? (
          <View style={styles.center}>
            <ActivityIndicator color={theme.ink} />
          </View>
        ) : error ? (
          <View style={styles.center}>
            <Text style={{ color: theme.ink, fontSize: 13 }}>{error}</Text>
          </View>
        ) : (
          <FlatList
            style={styles.codeScroll}
            contentContainerStyle={styles.codeInner}
            data={contentChunks}
            keyExtractor={(chunk) => chunk.key}
            renderItem={renderChunk}
            initialNumToRender={4}
            maxToRenderPerBatch={6}
            windowSize={5}
          />
        )}
      </View>
    );
  }

  return (
    <View style={[styles.root, { backgroundColor: theme.bg }]}>
      <View style={styles.searchRow}>
        <TextInput
          value={query}
          onChangeText={setQuery}
          placeholder={`Search ${files.length} repository files...`}
          placeholderTextColor={theme.muted}
          autoCapitalize="none"
          autoCorrect={false}
          style={[
            styles.searchInput,
            { backgroundColor: theme.surface, borderColor: theme.line, color: theme.ink },
          ]}
        />
        <Pressable onPress={onRefreshFiles} style={[styles.btn, { borderColor: theme.line }]}>
          <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>Reload</Text>
        </Pressable>
      </View>

      <FlatList
        data={filtered}
        keyExtractor={(item) => item}
        contentContainerStyle={styles.list}
        renderItem={({ item }) => (
          <Pressable
            onPress={() => openFile(item)}
            style={[styles.fileRow, { borderBottomColor: theme.line, backgroundColor: theme.surface }]}
          >
            <Text style={[styles.fileName, { color: theme.ink }]} numberOfLines={1}>
              {item}
            </Text>
          </Pressable>
        )}
        ListEmptyComponent={
          <View style={styles.center}>
            <Text style={{ color: theme.muted, fontSize: 13 }}>No matching files</Text>
          </View>
        }
      />
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1 },
  searchRow: { flexDirection: "row", padding: 12, gap: 8, alignItems: "center" },
  searchInput: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 10,
    paddingHorizontal: 12,
    paddingVertical: 9,
    fontSize: 13,
  },
  btn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 10, paddingVertical: 8 },
  list: { paddingHorizontal: 12, paddingBottom: 24 },
  fileRow: { paddingVertical: 11, paddingHorizontal: 12, borderBottomWidth: StyleSheet.hairlineWidth },
  fileName: { fontSize: 13, fontFamily: "monospace" },
  viewerBar: {
    flexDirection: "row",
    alignItems: "center",
    padding: 10,
    gap: 8,
    borderBottomWidth: 1,
  },
  viewerPath: { flex: 1, fontSize: 12, fontFamily: "monospace", fontWeight: "600" },
  codeScroll: { flex: 1 },
  codeInner: { padding: 12 },
  codeText: { fontSize: 12, fontFamily: "monospace", lineHeight: 18 },
  center: { flex: 1, alignItems: "center", justifyContent: "center", padding: 24 },
});
