import React, { useState } from "react";
import { Linking, Pressable, ScrollView, StyleSheet, Text, View } from "react-native";
import type { ThemePalette } from "../theme";
import type { BotPage } from "../types";

export function PageReaderScreen({
  page,
  theme,
  onClose,
}: {
  page: BotPage;
  theme: ThemePalette;
  onClose: () => void;
}) {
  const [sourcesOpen, setSourcesOpen] = useState(false);

  return (
    <View style={[styles.root, { backgroundColor: theme.bg, borderColor: theme.line }]}>
      <View style={[styles.head, { borderBottomColor: theme.line }]}>
        <View style={{ flex: 1 }}>
          <Text style={[styles.title, { color: theme.ink }]}>{page.title}</Text>
          <Text style={[styles.privacy, { color: theme.muted }]}>Private · Local</Text>
        </View>
        <Pressable onPress={onClose} style={[styles.closeBtn, { borderColor: theme.line }]}>
          <Text style={{ color: theme.ink, fontSize: 12 }}>Close</Text>
        </Pressable>
      </View>

      <ScrollView contentContainerStyle={styles.body}>
        {page.summary ? (
          <Text style={[styles.summary, { color: theme.muted }]}>{page.summary}</Text>
        ) : null}

        {page.body_markdown
          ? page.body_markdown.split(/\n{2,}/).map((para, idx) => (
              <Text key={idx} style={[styles.para, { color: theme.ink }]}>
                {para}
              </Text>
            ))
          : null}

        {page.tables?.map((tbl, idx) => (
          <View
            key={idx}
            style={[styles.tableCard, { borderColor: theme.line, backgroundColor: theme.surface }]}
          >
            {tbl.title ? (
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "700" }}>{tbl.title}</Text>
            ) : null}
            {tbl.headers.length > 0 ? (
              <Text style={{ color: theme.muted, fontSize: 11, fontFamily: "monospace" }}>
                {tbl.headers.join(" | ")}
              </Text>
            ) : null}
            {tbl.rows.map((row, ri) => (
              <Text key={ri} style={{ color: theme.ink, fontSize: 12 }}>
                {row.join(" | ")}
              </Text>
            ))}
          </View>
        ))}

        {page.sources?.length ? (
          <View style={{ marginTop: 8 }}>
            <Pressable onPress={() => setSourcesOpen((v) => !v)}>
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                {sourcesOpen ? "v" : ">"} Sources ({page.sources.length})
              </Text>
            </Pressable>
            {sourcesOpen
              ? page.sources.map((src, i) => (
                  <Pressable
                    key={i}
                    onPress={() => {
                      if (src.url) void Linking.openURL(src.url);
                    }}
                    style={{ marginTop: 6 }}
                  >
                    <Text style={{ color: theme.ink, fontSize: 12 }}>
                      {src.title || src.url}
                    </Text>
                    {src.snippet ? (
                      <Text style={{ color: theme.muted, fontSize: 11 }}>{src.snippet}</Text>
                    ) : null}
                  </Pressable>
                ))
              : null}
          </View>
        ) : null}
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1, borderTopWidth: 1 },
  head: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderBottomWidth: 1,
    gap: 8,
  },
  title: { fontSize: 15, fontWeight: "700" },
  privacy: { fontSize: 11, fontFamily: "monospace" },
  closeBtn: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 6 },
  body: { padding: 12, gap: 10 },
  summary: { fontSize: 13, lineHeight: 18 },
  para: { fontSize: 14, lineHeight: 20 },
  tableCard: { borderWidth: 1, borderRadius: 8, padding: 8, gap: 4 },
});
