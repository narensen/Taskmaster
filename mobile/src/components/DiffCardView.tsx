import React, { memo, useCallback, useMemo, useState } from "react";
import { FlatList, Pressable, ScrollView, StyleSheet, Text, View } from "react-native";
import type { ThemePalette } from "../theme";
import type { DiffFileCard, FlowLayer } from "../types";
import { parseUnifiedDiff } from "./diffParser";

interface DiffCardViewProps {
  rawDiff: string;
  theme: ThemePalette;
  onAskAboutFile?: (path: string, hunkHeader: string) => void;
}

const LAYERS: Array<FlowLayer | "All"> = ["All", "Contracts", "Core", "UI", "Tests", "Config"];

type DiffRow =
  | { type: "hunk"; key: string; header: string }
  | { type: "line"; key: string; kind: "add" | "del" | "ctx"; lineNo: number | string; text: string };

const DiffRowItem = memo(function DiffRowItem({
  item,
  filePath,
  theme,
  onAskAboutFile,
}: {
  item: DiffRow;
  filePath: string;
  theme: ThemePalette;
  onAskAboutFile?: (path: string, hunkHeader: string) => void;
}) {
  if (item.type === "hunk") {
    return (
      <View style={[styles.hunkBar, { backgroundColor: theme.surfaceElevated, borderColor: theme.line }]}>
        <Text style={[styles.hunkHeader, { color: theme.muted }]} numberOfLines={1}>
          {item.header}
        </Text>
        {onAskAboutFile ? (
          <Pressable
            onPress={() => onAskAboutFile(filePath, item.header)}
            style={[styles.askBtn, { borderColor: theme.line }]}
          >
            <Text style={[styles.askBtnText, { color: theme.ink }]}>Steer</Text>
          </Pressable>
        ) : null}
      </View>
    );
  }
  const bg =
    item.kind === "add"
      ? theme.diffAddBg
      : item.kind === "del"
        ? theme.diffDelBg
        : "transparent";
  const fg =
    item.kind === "add"
      ? theme.diffAddInk
      : item.kind === "del"
        ? theme.diffDelInk
        : theme.ink;
  const prefix = item.kind === "add" ? "+" : item.kind === "del" ? "-" : " ";
  return (
    <ScrollView horizontal showsHorizontalScrollIndicator={false}>
      <View style={[styles.codeRow, { backgroundColor: bg }]}>
        <Text style={[styles.lineNo, { color: theme.muted }]}>{item.lineNo}</Text>
        <Text style={[styles.codeText, { color: fg }]}>
          {prefix}
          {item.text}
        </Text>
      </View>
    </ScrollView>
  );
});

export function DiffCardView({ rawDiff, theme, onAskAboutFile }: DiffCardViewProps) {
  const cards = useMemo(() => parseUnifiedDiff(rawDiff), [rawDiff]);
  const [layer, setLayer] = useState<FlowLayer | "All">("All");
  const [cardIndex, setCardIndex] = useState(0);

  const { layerCounts, totalAdd, totalDel } = useMemo(() => {
    const counts: Record<string, number> = { All: cards.length };
    let add = 0;
    let del = 0;
    for (const c of cards) {
      counts[c.layer] = (counts[c.layer] ?? 0) + 1;
      add += c.additions;
      del += c.deletions;
    }
    return { layerCounts: counts, totalAdd: add, totalDel: del };
  }, [cards]);

  const visible = useMemo(
    () => (layer === "All" ? cards : cards.filter((c) => c.layer === layer)),
    [cards, layer]
  );

  const current: DiffFileCard | undefined = visible[Math.min(cardIndex, Math.max(0, visible.length - 1))];

  const rows = useMemo<DiffRow[]>(() => {
    if (!current) return [];
    const out: DiffRow[] = [];
    for (let hIdx = 0; hIdx < current.hunks.length; hIdx += 1) {
      const hunk = current.hunks[hIdx]!;
      out.push({ type: "hunk", key: `${current.path}:h:${hIdx}`, header: hunk.header });
      for (let lIdx = 0; lIdx < hunk.lines.length; lIdx += 1) {
        const ln = hunk.lines[lIdx]!;
        out.push({
          type: "line",
          key: `${current.path}:h:${hIdx}:l:${lIdx}`,
          kind: ln.kind,
          lineNo: ln.newLine ?? ln.oldLine ?? "",
          text: ln.text,
        });
      }
    }
    return out;
  }, [current]);

  const currentPath = current?.path ?? "";
  const renderRow = useCallback(
    ({ item }: { item: DiffRow }) => (
      <DiffRowItem item={item} filePath={currentPath} theme={theme} onAskAboutFile={onAskAboutFile} />
    ),
    [currentPath, theme, onAskAboutFile]
  );

  if (cards.length === 0) {
    return (
      <View style={[styles.emptyBox, { borderColor: theme.line, backgroundColor: theme.surface }]}>
        <Text style={[styles.emptyTitle, { color: theme.ink }]}>No diff yet</Text>
        <Text style={[styles.emptySub, { color: theme.muted }]}>
          Changes appear here as soon as a worker modifies files in its worktree.
        </Text>
      </View>
    );
  }

  return (
    <View style={styles.root}>
      <View style={styles.summaryRow}>
        <Text style={[styles.summaryText, { color: theme.muted }]}>
          {cards.length} {cards.length === 1 ? "file" : "files"}
        </Text>
        <View style={styles.statGroup}>
          <Text style={[styles.statAdd, { color: theme.ink }]}>+{totalAdd}</Text>
          <Text style={[styles.statDel, { color: theme.ink }]}>-{totalDel}</Text>
        </View>
      </View>

      <ScrollView horizontal showsHorizontalScrollIndicator={false} style={styles.layerBar}>
        {LAYERS.map((item) => {
          const count = layerCounts[item] ?? 0;
          if (item !== "All" && count === 0) return null;
          const active = layer === item;
          return (
            <Pressable
              key={item}
              onPress={() => {
                setLayer(item);
                setCardIndex(0);
              }}
              style={[
                styles.layerChip,
                {
                  borderColor: active ? theme.ink : theme.line,
                  backgroundColor: active ? theme.accentBg : theme.surface,
                },
              ]}
            >
              <Text style={[styles.layerChipText, { color: active ? theme.accentInk : theme.ink }]}>
                {item} ({count})
              </Text>
            </Pressable>
          );
        })}
      </ScrollView>

      {current && (
        <View style={[styles.card, { borderColor: theme.line, backgroundColor: theme.surface }]}>
          <View style={[styles.cardHeader, { borderBottomColor: theme.line }]}>
            <View style={styles.cardHeaderText}>
              <View style={styles.badgeRow}>
                <Text style={[styles.layerTag, { color: theme.muted, borderColor: theme.line }]}>
                  {current.layer}
                </Text>
                {current.riskTag ? (
                  <Text style={[styles.riskTag, { color: theme.ink, borderColor: theme.ink }]}>
                    {current.riskTag}
                  </Text>
                ) : null}
              </View>
              <Text style={[styles.filePath, { color: theme.ink }]} numberOfLines={2}>
                {current.path}
              </Text>
            </View>
            <View style={styles.statGroup}>
              <Text style={[styles.statAdd, { color: theme.ink }]}>+{current.additions}</Text>
              <Text style={[styles.statDel, { color: theme.ink }]}>-{current.deletions}</Text>
            </View>
          </View>

          <FlatList
            style={styles.hunkScroll}
            data={rows}
            keyExtractor={(item) => item.key}
            renderItem={renderRow}
            initialNumToRender={30}
            maxToRenderPerBatch={30}
            windowSize={7}
            removeClippedSubviews
          />

          <View style={[styles.pagerRow, { borderTopColor: theme.line }]}>
            <Pressable
              disabled={cardIndex <= 0}
              onPress={() => setCardIndex((i) => Math.max(0, i - 1))}
              style={[styles.pagerBtn, { borderColor: theme.line, opacity: cardIndex <= 0 ? 0.35 : 1 }]}
            >
              <Text style={[styles.pagerText, { color: theme.ink }]}>Prev File</Text>
            </Pressable>
            <Text style={[styles.pagerCount, { color: theme.muted }]}>
              {Math.min(cardIndex + 1, visible.length)} / {visible.length}
            </Text>
            <Pressable
              disabled={cardIndex >= visible.length - 1}
              onPress={() => setCardIndex((i) => Math.min(visible.length - 1, i + 1))}
              style={[
                styles.pagerBtn,
                { borderColor: theme.line, opacity: cardIndex >= visible.length - 1 ? 0.35 : 1 },
              ]}
            >
              <Text style={[styles.pagerText, { color: theme.ink }]}>Next File</Text>
            </Pressable>
          </View>
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  root: { flex: 1, gap: 10 },
  emptyBox: { borderWidth: 1, borderRadius: 12, padding: 20, gap: 6 },
  emptyTitle: { fontSize: 15, fontWeight: "600" },
  emptySub: { fontSize: 13, lineHeight: 18 },
  summaryRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center" },
  summaryText: { fontSize: 12, fontWeight: "500" },
  statGroup: { flexDirection: "row", gap: 8, alignItems: "center" },
  statAdd: { fontSize: 12, fontWeight: "600", fontFamily: "monospace" },
  statDel: { fontSize: 12, fontWeight: "600", fontFamily: "monospace" },
  layerBar: { maxHeight: 36 },
  layerChip: {
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 12,
    paddingVertical: 6,
    marginRight: 8,
  },
  layerChipText: { fontSize: 12, fontWeight: "600" },
  card: { flex: 1, borderWidth: 1, borderRadius: 12, overflow: "hidden" },
  cardHeader: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "flex-start",
    padding: 12,
    borderBottomWidth: 1,
    gap: 10,
  },
  cardHeaderText: { flex: 1, gap: 4 },
  badgeRow: { flexDirection: "row", gap: 6, alignItems: "center" },
  layerTag: {
    fontSize: 10,
    fontWeight: "600",
    borderWidth: 1,
    borderRadius: 4,
    paddingHorizontal: 6,
    paddingVertical: 2,
    textTransform: "uppercase",
  },
  riskTag: {
    fontSize: 10,
    fontWeight: "700",
    borderWidth: 1,
    borderRadius: 4,
    paddingHorizontal: 6,
    paddingVertical: 2,
  },
  filePath: { fontSize: 13, fontWeight: "600", fontFamily: "monospace" },
  hunkScroll: { flex: 1 },
  hunkBlock: { marginBottom: 8 },
  hunkBar: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderBottomWidth: 1,
    gap: 8,
  },
  hunkHeader: { flex: 1, fontSize: 11, fontFamily: "monospace" },
  askBtn: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 8, paddingVertical: 3 },
  askBtnText: { fontSize: 11, fontWeight: "600" },
  codeColumn: { minWidth: "100%", paddingVertical: 4 },
  codeRow: { flexDirection: "row", paddingHorizontal: 8, paddingVertical: 1.5 },
  lineNo: { width: 34, fontSize: 11, fontFamily: "monospace", textAlign: "right", marginRight: 8 },
  codeText: { fontSize: 12, fontFamily: "monospace" },
  pagerRow: {
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    padding: 10,
    borderTopWidth: 1,
  },
  pagerBtn: { borderWidth: 1, borderRadius: 8, paddingHorizontal: 14, paddingVertical: 8 },
  pagerText: { fontSize: 12, fontWeight: "600" },
  pagerCount: { fontSize: 12, fontFamily: "monospace" },
});
