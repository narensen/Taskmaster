import React, { useCallback, useEffect, useState } from "react";
import { View } from "react-native";
import type { ThemePalette } from "../theme";
import type { TaskmasterClient } from "../transport/client";
import type { BotCard, BotInbox } from "../types";
import { useResource } from "../useResource";
import { Action, Notice, Pressable, Text, ui } from "./UI";
import { BotCardMobile } from "./BotCardMobile";

export function BotRequests({ client, theme, refreshing }: {
  client: TaskmasterClient; theme: ThemePalette; refreshing: boolean;
}) {
  const [offset, setOffset] = useState(0);
  const [scanLimit, setScanLimit] = useState(5);
  const [limit, setLimit] = useState(8);
  const [selected, setSelected] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState(false);
  const [result, setResult] = useState("");
  // One visible Inbox × one snapshot, independent of bot count and run polling.
  const { data, refresh, error, loading } = useResource<BotInbox | null>(
    useCallback(() => client.botInbox(offset), [client, offset]), null);
  useEffect(() => { if (refreshing) void refresh(); }, [refreshing, refresh]);
  const changePage = (next: number) => {
    setSelected(null);
    setLimit(8);
    setOffset(next);
  };
  const act = async (card: BotCard, request: () => Promise<{ card: BotCard }>) => {
    if (busy) return false;
    setBusy(true);
    setFailure(false);
    try {
      const response = await request();
      if (response.card.status !== "open") {
        setSelected(null);
        setResult(card.kind === "draft" && response.card.status === "answered" ? "Draft sent." : "Response saved.");
      }
      await refresh();
    } catch {
      setFailure(true);
      return false;
    } finally {
      setBusy(false);
    }
  };
  const names = new Map(data?.bots.map(bot => [bot.id, bot.name]));
  return <View style={{ gap: 10 }}>
    <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Bot requests</Text>
    {loading && <Notice theme={theme} title="Checking bots…" loading />}
    {error && <Notice theme={theme} title="Couldn’t refresh bot requests" action="Retry" onPress={refresh} error />}
    {result && <Text accessibilityLiveRegion="polite" style={{ color: theme.ink }}>{result}</Text>}
    {data && <>
      {!data.open_count && !error && <Text style={[ui.body, { color: theme.muted }]}>No bot requests waiting.</Text>}
      {data.cards.slice(0, limit).map(card => (
        <View key={card.id} style={{ borderTopWidth: 1, borderColor: theme.line }}>
          <Pressable disabled={busy} accessibilityState={{ expanded: selected === card.id }}
            onPress={() => { setFailure(false); setResult(""); setSelected(selected === card.id ? null : card.id); }}>
            <Text style={[ui.meta, { color: theme.muted }]}>{names.get(card.bot_id) || card.bot_id} · {card.kind}</Text>
            <Text numberOfLines={3} style={[ui.body, { color: theme.ink }]}>{card.prompt}</Text>
          </Pressable>
          {selected === card.id && <>
            <BotCardMobile card={card} busy={busy || !!error} theme={theme}
              onAnswer={(c, body) => act(c, () => client.answerBotCard(c.bot_id, c.id, body))}
              onSendDraft={c => act(c, () => client.sendBotDraftCard(c.bot_id, c.id, { via: "tap", reviewed_payload: c.payload }))} />
            {failure && <Notice error theme={theme} title="Couldn’t finish this request" action="Refresh" onPress={refresh} />}
          </>}
        </View>
      ))}
      {limit < data.cards.length ? <Action theme={theme} label="Show more" onPress={() => setLimit(limit + 8)} />
        : data.relay && data.open_count > data.cards.length
          ? <Text style={{ color: theme.muted }}>Connect directly to see older requests.</Text>
          : !data.relay && offset + data.cards.length < data.open_count &&
            <Action theme={theme} label="Older requests" onPress={() => changePage(offset + data.cards.length)} />}
      {offset > 0 && <Action theme={theme} label="Newer requests" onPress={() => changePage(Math.max(0, offset - 80))} />}
      {data.watch_runs.length > 0 && <Text accessibilityRole="header" style={[ui.title, { color: theme.ink }]}>Recent watch scans</Text>}
      {data.watch_runs.slice(0, scanLimit).map(scan => <View key={scan.id}>
        <Text style={[ui.meta, { color: theme.muted }]}>{names.get(scan.bot_id) || scan.bot_id} · {scan.routine_id} · {new Date(scan.ended_at * 1000).toLocaleString()}</Text>
        <Text style={[ui.body, { color: theme.ink }]}>{scan.outcome === "silent" ? "No alert" : scan.outcome} · {scan.scanned} checked · {scan.new_items} new</Text>
      </View>)}
      {data.watch_runs.length > scanLimit &&
        <Action theme={theme} label="Show older scans" onPress={() => setScanLimit(scanLimit + 5)} />}
    </>}
  </View>;
}
