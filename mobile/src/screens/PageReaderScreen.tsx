import React, { useState } from "react";
import * as Linking from "expo-linking";
import { Pressable, ScrollView, StyleSheet, Text, View } from "react-native";
import type { ThemePalette } from "../theme";
import type { BotPage } from "../types";

function isSafeExternalUrl(raw: string): boolean {
  return /^https?:\/\/\S+$/i.test(raw.trim());
}

export function PageReaderScreen({
  page,
  theme,
  onClose,
}: {
  page: BotPage;
  theme: ThemePalette;
  onClose: () => void;
}) {
  const [citationsOpen, setCitationsOpen] = useState(false);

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

        {page.markdown
          ? page.markdown.split(/\n{2,}/).map((para, idx) => (
              <Text key={idx} style={[styles.para, { color: theme.ink }]}>
                {para}
              </Text>
            ))
          : null}

        {page.citations?.length ? (
          <View style={{ marginTop: 8 }}>
            <Pressable onPress={() => setCitationsOpen((v) => !v)}>
              <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "600" }}>
                {citationsOpen ? "v" : ">"} Sources ({page.citations.length})
              </Text>
            </Pressable>
            {citationsOpen
              ? page.citations.map((cit, i) => {
                  const linkable = isSafeExternalUrl(cit);
                  return (
                    <Pressable
                      key={i}
                      disabled={!linkable}
                      onPress={() => {
                        if (linkable) void Linking.openURL(cit.trim());
                      }}
                      style={{ marginTop: 6 }}
                    >
                      <Text style={{ color: linkable ? theme.ink : theme.muted, fontSize: 12 }}>
                        {cit}
                      </Text>
                    </Pressable>
                  );
                })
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
});
