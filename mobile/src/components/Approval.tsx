import React, { useState } from "react";
import { View } from "react-native";
import * as Haptics from "expo-haptics";
import { Action, Text, ui } from "./UI";
import type { ThemePalette } from "../theme";
import type { TaskmasterClient } from "../transport/client";
import type { ApprovalItem } from "../types";
import { messageOf } from "../useResource";

export function Approval({ theme, client, item, onOpen, onRefresh, onResult }: {
  theme: ThemePalette;
  client: TaskmasterClient;
  item: ApprovalItem;
  onOpen?: (id: string) => void;
  onRefresh: () => Promise<void>;
  onResult: (result: string) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function decide(decision: "allow" | "deny") {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await client.decideApproval(item.id, decision);
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium).catch(() => {});
      onResult(`${decision === "allow" ? "Approved" : "Denied"} ${item.tool} for ${item.run}.`);
      await onRefresh();
    } catch (err) {
      setError(messageOf(err));
      setBusy(false);
    }
  }

  return (
    <View style={[ui.section, { borderColor: theme.line }]}>
      <Text style={[ui.meta, { color: theme.muted }]}>{item.run} · Approval requested</Text>
      <Text style={[ui.title, { color: theme.ink }]}>{item.tool}</Text>
      {item.reason ? <Text style={[ui.body, { color: theme.ink }]}>{item.reason}</Text> : null}
      {item.command ? <Text selectable style={[ui.mono, { color: theme.ink }]}>{item.command}</Text> : null}
      {item.paths?.length ? <Text selectable style={[ui.mono, { color: theme.ink }]}>{item.paths.join("\n")}</Text> : null}
      {error && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
      <View style={ui.actions}>
        <Action theme={theme} primary label="Approve" disabled={busy} onPress={() => decide("allow")} />
        <Action theme={theme} label="Deny" disabled={busy} onPress={() => decide("deny")} />
        {onOpen && <Action theme={theme} label="Open run" onPress={() => onOpen(item.run)} />}
      </View>
    </View>
  );
}
