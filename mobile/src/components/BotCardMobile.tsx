import React, { useState } from "react";
import { Pressable, StyleSheet, Text, TextInput, View } from "react-native";
import type { ThemePalette } from "../theme";
import type { BotCard } from "../types";

export function BotCardMobile({
  card,
  theme,
  busy = false,
  onAnswer,
  onSendDraft,
  onOpenPage,
}: {
  card: BotCard;
  theme: ThemePalette;
  busy?: boolean;
  onAnswer: (
    card: BotCard,
    body: { choice?: string[]; text?: string; skipped?: boolean; via?: string; action?: string }
  ) => Promise<boolean | void> | void;
  onSendDraft: (card: BotCard) => Promise<boolean | void> | void;
  onOpenPage?: (pageId: string) => void;
}) {
  const [selected, setSelected] = useState<string[]>([]);
  const [customText, setCustomText] = useState("");
  const [editing, setEditing] = useState(false);
  const [teamExpanded, setTeamExpanded] = useState(false);

  const isOpen = card.status === "open";
  const payload = card.payload ?? {};

  if (card.kind === "team") {
    const summary = String(payload.summary ?? payload.agent ?? card.prompt ?? "Team update");
    const messages = Array.isArray(payload.messages)
      ? (payload.messages as Array<{ from?: string; to?: string; text?: string }>)
      : [];
    const fallbackDetail = String(payload.detail ?? payload.report ?? card.prompt ?? "");
    return (
      <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Pressable onPress={() => setTeamExpanded((v) => !v)} style={styles.teamHead}>
          <Text style={{ color: theme.ink, fontSize: 12, fontWeight: "700" }}>
            {teamExpanded ? "v" : ">"} Team
          </Text>
          <Text style={{ color: theme.muted, fontSize: 12, flex: 1 }} numberOfLines={1}>
            {summary}
          </Text>
        </Pressable>
        {teamExpanded ? (
          messages.length > 0 ? (
            <View style={{ gap: 4, marginTop: 4 }}>
              {messages.map((m, i) => (
                <Text key={i} style={{ color: theme.muted, fontSize: 12 }}>
                  <Text style={{ color: theme.ink, fontWeight: "600" }}>
                    {m.from || "Bot"} {"->"} {m.to || "Bot"}:{" "}
                  </Text>
                  {m.text || ""}
                </Text>
              ))}
            </View>
          ) : (
            <Text style={{ color: theme.muted, fontSize: 12, marginTop: 4 }}>{fallbackDetail}</Text>
          )
        ) : null}
      </View>
    );
  }

  if (card.kind === "result") {
    const pageId = String(payload.page_id ?? "");
    const title = String(payload.title ?? "Result page");
    return (
      <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "700" }}>{title}</Text>
        <Text style={{ color: theme.muted, fontSize: 12 }}>{card.prompt}</Text>
        {pageId && onOpenPage ? (
          <View style={styles.actions}>
            <Pressable
              onPress={() => onOpenPage(pageId)}
              style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
            >
              <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                Open Page
              </Text>
            </Pressable>
          </View>
        ) : null}
      </View>
    );
  }

  if (card.kind === "draft") {
    const server = String(payload.server ?? "connector");
    const tool = String(payload.tool ?? "send");
    const args = Object.entries((payload.arguments ?? {}) as Record<string, unknown>);
    const field = ["text", "body", "message", "content", "status", "title", "subject"]
      .find(key => args.some(([name, value]) => name === key && typeof value === "string" && value.trim()));
    const preview = String(args.find(([name]) => name === field)?.[1] ?? payload.preview ?? card.prompt);
    const details = args.filter(([name]) => name !== field);
    const multiOrMoney = Boolean(payload.multi_recipient_or_money);
    return (
      <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <View style={styles.headRow}>
          <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "700" }}>
            Draft via {server} ({tool})
          </Text>
          <Text style={{ color: theme.muted, fontSize: 11, fontFamily: "monospace" }}>
            {card.status}
          </Text>
        </View>
        {details.map(([name, value]) => (
          <Text key={name} selectable style={{ color: theme.ink }}>{name} · {typeof value === "string" ? value : JSON.stringify(value)}</Text>
        ))}
        {!editing ? (
          <Text style={[styles.preview, { color: theme.ink, borderColor: theme.line }]}>
            {preview}
          </Text>
        ) : (
          <TextInput
            value={customText}
            onChangeText={setCustomText}
            multiline
            accessibilityLabel="Draft message"
            placeholder="Edit draft..."
            placeholderTextColor={theme.muted}
            style={[styles.input, { color: theme.ink, borderColor: theme.line }]}
          />
        )}
        {multiOrMoney && isOpen ? (
          <Text style={{ color: theme.ink, fontSize: 11 }}>
            Tap Send required (multiple recipients or payment).
          </Text>
        ) : null}
        {isOpen ? (
          <View style={styles.actions}>
            {!editing ? (
              <>
                <Pressable
                  disabled={busy}
                  onPress={() => void onSendDraft(card)}
                  style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
                >
                  <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                    Send
                  </Text>
                </Pressable>
                <Pressable
                  disabled={busy || !field}
                  onPress={() => {
                    setCustomText(preview);
                    setEditing(true);
                  }}
                  style={[styles.ghostBtn, { borderColor: theme.line }]}
                >
                  <Text style={{ color: theme.ink, fontSize: 12 }}>Edit</Text>
                </Pressable>
                <Pressable
                  disabled={busy}
                  onPress={() => void onAnswer(card, { action: "discard", via: "tap" })}
                  style={[styles.ghostBtn, { borderColor: theme.line }]}
                >
                  <Text style={{ color: theme.ink, fontSize: 12 }}>Discard</Text>
                </Pressable>
              </>
            ) : (
              <>
                <Pressable
                  disabled={busy || !customText.trim()}
                  onPress={async () => {
                    const saved = await onAnswer(card, { action: "edit", text: customText.trim(), via: "typed" });
                    if (saved !== false) setEditing(false);
                  }}
                  style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
                >
                  <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                    Save edit
                  </Text>
                </Pressable>
                <Pressable
                  onPress={() => setEditing(false)}
                  style={[styles.ghostBtn, { borderColor: theme.line }]}
                >
                  <Text style={{ color: theme.ink, fontSize: 12 }}>Cancel</Text>
                </Pressable>
              </>
            )}
          </View>
        ) : null}
      </View>
    );
  }

  if (card.kind === "offer") {
    const schedule = String(payload.schedule ?? "morning");
    return (
      <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
        <View style={styles.headRow}>
          <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "700" }}>
            Watch / schedule offer
          </Text>
          <Text style={{ color: theme.muted, fontSize: 11, fontFamily: "monospace" }}>
            {schedule}
          </Text>
        </View>
        <Text style={{ color: theme.ink, fontSize: 13 }}>{card.prompt}</Text>
        {isOpen ? (
          <View style={styles.actions}>
            <Pressable
              disabled={busy}
              onPress={() => void onAnswer(card, { choice: ["Set it up"], via: "tap" })}
              style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
            >
              <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                Set it up
              </Text>
            </Pressable>
            <Pressable
              disabled={busy}
              onPress={() =>
                void onAnswer(card, { action: "not_now", choice: ["Not now"], via: "tap" })
              }
              style={[styles.ghostBtn, { borderColor: theme.line }]}
            >
              <Text style={{ color: theme.ink, fontSize: 12 }}>Not now</Text>
            </Pressable>
          </View>
        ) : null}
      </View>
    );
  }

  // Question or Connect
  return (
    <View style={[styles.card, { backgroundColor: theme.surface, borderColor: theme.line }]}>
      <Text style={{ color: theme.ink, fontSize: 13, fontWeight: "700" }}>{card.prompt}</Text>
      {isOpen ? (
        <>
          {card.options.map((opt) => {
            const picked = selected.includes(opt);
            return (
              <Pressable
                key={opt}
                disabled={busy}
                onPress={() => {
                  if (card.multi) {
                    setSelected((p) => (p.includes(opt) ? p.filter((x) => x !== opt) : [...p, opt]));
                  } else {
                    void onAnswer(card, { choice: [opt], via: "tap" });
                  }
                }}
                style={[
                  styles.optionRow,
                  {
                    borderColor: picked ? theme.ink : theme.line,
                    backgroundColor: picked ? theme.surfaceElevated : theme.surface,
                  },
                ]}
              >
                <Text style={{ color: theme.ink, fontSize: 13 }}>
                  {card.multi && picked ? "✓ " : ""}
                  {opt}
                </Text>
              </Pressable>
            );
          })}
          {card.allow_custom ? (
            <View style={styles.customRow}>
              <TextInput
                value={customText}
                onChangeText={setCustomText}
                placeholder="Write a custom answer..."
                placeholderTextColor={theme.muted}
                style={[styles.input, { color: theme.ink, borderColor: theme.line, flex: 1 }]}
              />
              <Pressable
                disabled={busy || (!customText.trim() && selected.length === 0)}
                onPress={() =>
                  void onAnswer(card, {
                    choice: selected,
                    text: customText.trim() || undefined,
                    via: "typed",
                  })
                }
                style={[styles.primaryBtn, { backgroundColor: theme.accentBg }]}
              >
                <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                  Continue
                </Text>
              </Pressable>
            </View>
          ) : null}
          {card.multi && selected.length > 0 && !card.allow_custom ? (
            <Pressable
              disabled={busy}
              onPress={() => void onAnswer(card, { choice: selected, via: "tap" })}
              style={[styles.primaryBtn, { backgroundColor: theme.accentBg, alignSelf: "flex-start" }]}
            >
              <Text style={{ color: theme.accentInk, fontSize: 12, fontWeight: "700" }}>
                Continue
              </Text>
            </Pressable>
          ) : null}
          {card.allow_skip ? (
            <Pressable
              disabled={busy}
              onPress={() => void onAnswer(card, { skipped: true, action: "skip", via: "tap" })}
              style={[styles.ghostBtn, { borderColor: theme.line, alignSelf: "flex-start" }]}
            >
              <Text style={{ color: theme.muted, fontSize: 12 }}>Skip</Text>
            </Pressable>
          ) : null}
        </>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1, borderRadius: 8, padding: 10, gap: 6 },
  teamHead: { flexDirection: "row", alignItems: "center", gap: 6 },
  headRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", gap: 6 },
  preview: { fontSize: 13, lineHeight: 18, borderLeftWidth: 2, paddingLeft: 8 },
  optionRow: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 8 },
  customRow: { flexDirection: "row", gap: 6, alignItems: "center" },
  input: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 8, paddingVertical: 6, fontSize: 13 },
  actions: { flexDirection: "row", gap: 8, flexWrap: "wrap", marginTop: 2 },
  primaryBtn: { borderRadius: 6, paddingHorizontal: 12, paddingVertical: 7 },
  ghostBtn: { borderWidth: 1, borderRadius: 6, paddingHorizontal: 10, paddingVertical: 7 },
});
