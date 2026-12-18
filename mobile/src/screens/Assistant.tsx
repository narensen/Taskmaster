import React, { useEffect, useRef, useState } from "react";
import { AppState, KeyboardAvoidingView, Modal, PermissionsAndroid, Pressable, ScrollView, Text, TextInput, View } from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";
import * as Notifications from "expo-notifications";
import { getLocalVoiceNative } from "../../modules/taskmaster-local-voice";
import { phoneCommand } from "../voice/assistant";
import type { ThemePalette } from "../theme";
import type { TaskmasterClient } from "../transport/client";

const date = (at: number) => new Date(at).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });
type Reminder = { id: string; label: string; at: number };
async function reminders(): Promise<Reminder[]> {
  return (await Notifications.getAllScheduledNotificationsAsync()).flatMap(({ identifier, content }) => {
    const at = content.data?.reminderAt;
    return typeof at === "number" ? [{ id: identifier, label: content.body || "Reminder", at }] : [];
  }).sort((a, b) => a.at - b.at);
}

export function Assistant({ theme, client, context, close, persona = false }: {
  persona?: boolean;
  theme: ThemePalette; client?: TaskmasterClient; context: () => string; close: () => void;
}) {
  const native = getLocalVoiceNative();
  const [draft, setDraft] = useState("");
  const [phase, setPhase] = useState("Ready");
  const [duplex, setDuplex] = useState(false);
  const [live, setLive] = useState(false);
  const [partial, setPartial] = useState("");
  const [history, setHistory] = useState<string[]>([]);
  const [scheduled, setScheduled] = useState<Reminder[]>([]);
  const [shareDay, setShareDay] = useState(false);
  const [error, setError] = useState("");
  const scroll = useRef<ScrollView>(null);
  const active = useRef(false);
  const generation = useRef(0);
  const dialogue = useRef<string[]>([]);
  const handler = useRef<(text: string) => void>(() => {});
  const report = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  function end() {
    generation.current++;
    active.current = false;
    setDuplex(false);
    setLive(false);
    setPartial("");
    setPhase("Ready");
    void native?.endLive().catch(report);
  }

  useEffect(() => {
    void reminders().then(setScheduled, report);
    const app = AppState.addEventListener("change", state => {
      if (state !== "active" && active.current) end();
      if (state === "active") void reminders().then(setScheduled, report);
    });
    const sub = native?.addListener?.("onLiveVoice", ({ kind, text }) => {
      if (!active.current) return;
      if (kind === "duplex") setPhase("PersonaPlex · microphone on");
      if (kind === "error") { end(); setError(text); }
      if (kind === "partial") { generation.current++; setPartial(text); setPhase("Listening"); }
      if (kind === "turn") { setPartial(""); handler.current(text); }
      if (kind === "speaking") setPhase("Speaking · interrupt anytime");
      if (kind === "listening") setPhase(p => p === "Thinking" ? p : "Listening");
    });
    return () => {
      generation.current++;
      active.current = false;
      sub?.remove();
      app.remove();
      void native?.endLive().catch(() => {});
    };
  }, [native]);

  async function start(fullDuplex = false) {
    setError("");
    const ticket = ++generation.current;
    try {
      if (!native?.startLive) throw new Error("Install the updated Android app to use Live.");
      const peer = fullDuplex ? client?.duplexEndpoint() : undefined;
      if (fullDuplex && (!peer || !native.startDuplex)) throw new Error("Install the new Android build and pair directly.");
      const granted = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.RECORD_AUDIO);
      if (ticket !== generation.current) return;
      if (granted !== "granted") throw new Error("Allow microphone access to start Live.");
      active.current = true;
      setLive(true);
      if (peer) {
        setDuplex(true);
        setPhase("Loading PersonaPlex on your computer…");
        await native.startDuplex(peer.url, peer.authorization);
        return;
      }
      setPhase("Starting microphone");
      await native.startLive();
    } catch (e) { if (ticket === generation.current) { end(); report(e); } }
  }

  async function submit(input: string) {
    const text = input.trim();
    if (!text) return;
    const ticket = ++generation.current;
    setDraft("");
    setError("");
    setPartial("");
    setHistory(prev => [...prev.slice(-31), "You · " + text]);
    setPhase("Thinking");
    try {
      if (active.current) await native?.interruptLive();
      if (ticket !== generation.current) return;
      const command = phoneCommand(text);
      let answer: string;
      if (command?.kind === "stop") { setPhase(active.current ? "Listening" : "Ready"); return; }
      if (command?.kind === "clarify") {
        answer = "Try “alarm at 7 AM”, “timer for 5 minutes” or “remind me in 20 minutes to call Sam”.";
      } else if (command?.kind === "reminder") {
        const permission = await Notifications.requestPermissionsAsync();
        if (!permission.granted) throw new Error("Allow notifications to receive reminders.");
        if (ticket !== generation.current) return;
        if (command.at <= Date.now()) throw new Error("That time has passed. Choose a later reminder.");
        await Notifications.setNotificationChannelAsync("reminders", { name: "Reminders", importance: Notifications.AndroidImportance.HIGH });
        await Notifications.scheduleNotificationAsync({
          content: { title: "Taskmaster reminder", body: command.label, sound: "default", data: { reminderAt: command.at } },
          trigger: { type: Notifications.SchedulableTriggerInputTypes.DATE, date: new Date(command.at), channelId: "reminders" },
        });
        setScheduled(await reminders());
        answer = "Reminder scheduled for " + date(command.at) + ".";
      } else if (command?.kind === "reminders") {
        const list = await reminders();
        setScheduled(list);
        answer = list.slice(0, 5).map(r => date(r.at) + ", " + r.label).join(". ") || "No upcoming reminders.";
      } else if (command && native) {
        if (command.kind === "alarm" || command.kind === "timer") {
          await native.openClock(command.kind === "alarm" ? command.hour : 0, command.kind === "alarm" ? command.minute : 0,
            command.kind === "timer" ? command.seconds : 0, "Taskmaster");
          answer = "Check Clock to confirm.";
        } else if (command.kind === "nextAlarm") {
          const at = await native.nextAlarm();
          answer = at ? "Next alarm " + date(at) : "No upcoming alarm reported by Android.";
        } else {
          const permission = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.READ_CALENDAR);
          if (permission !== "granted") throw new Error("Calendar access is off. No events were read.");
          const events = await native.agenda();
          const alarm = await native.nextAlarm();
          const list = await reminders();
          answer = [
            alarm && "Next alarm " + date(alarm),
            ...events.map(e => (e.allDay ? "All day" : date(e.at)) + ", " + e.title),
            ...list.slice(0, 3).map(r => "Reminder " + date(r.at) + ", " + r.label),
          ].filter(Boolean).join(". ") || "No calendar events in the next 24 hours, alarms or reminders.";
        }
      } else if (command) {
        throw new Error("Install the Android build to access Clock and Calendar.");
      } else {
        if (!client) throw new Error("Pair your computer for general conversation.");
        if (/\b(password|passcode|otp|api key|access token|secret key)\b/i.test(text)) throw new Error("Keep credentials out of Live.");
        // One bounded context snapshot per question, never per recognition partial.
        const facts = [new Date().toString(), context().slice(0, 1400)];
        if (shareDay && native) {
          const [agenda, alarm, list] = await Promise.all([native.agenda(), native.nextAlarm(), reminders()]);
          facts.push("Phone agenda: " + agenda.map(e => date(e.at) + " " + e.title).join(", ").slice(0, 500));
          facts.push("Next alarm: " + (alarm ? date(alarm) : "none"));
          facts.push("Reminders: " + list.slice(0, 5).map(r => date(r.at) + " " + r.label).join(", ").slice(0, 300));
        }
        if (/\bt3\b|\bthreads?\b/i.test(text)) {
          const threads = await client.listT3Threads({ limit: 5 });
          facts.push("T3: " + threads.map(t => t.title.slice(0, 60) + " " + t.status).join(", "));
        }
        if (ticket !== generation.current) return;
        const snapshot = [...facts, ...dialogue.current.slice(-6)].join("\n");
        const reply = await client.conversation(text, snapshot);
        if (ticket !== generation.current) return;
        answer = reply.answer;
        dialogue.current = [...dialogue.current.slice(-6), "User: " + text.slice(0, 320), "Assistant: " + answer.slice(0, 400)];
      }
      if (ticket !== generation.current) return;
      setHistory(prev => [...prev.slice(-31), answer]);
      if (active.current) await native?.sayLive(answer);
      else setPhase("Ready");
    } catch (e) {
      if (ticket === generation.current) { report(e); setPhase(active.current ? "Listening" : "Ready"); }
    }
  }
  handler.current = text => void submit(text);

  const button = (label: string, press: () => void, primary = false) => (
    <Pressable accessibilityRole="button" onPress={press} style={{ minHeight: 46, justifyContent: "center", alignItems: "center",
      paddingHorizontal: 14, borderRadius: 14, backgroundColor: primary ? theme.ink : theme.surfaceElevated }}>
      <Text style={{ fontWeight: "600", color: primary ? theme.bg : theme.ink }}>{label}</Text>
    </Pressable>
  );
  return <Modal onRequestClose={close} animationType="slide">
    <SafeAreaView style={{ flex: 1, backgroundColor: theme.bg }}>
      <KeyboardAvoidingView style={{ flex: 1, padding: 16, gap: 12 }} behavior="height">
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
          <Text style={{ color: theme.ink, fontSize: 24, fontWeight: "600" }}>{persona ? "PersonaPlex" : "Assistant"}</Text>
          {button("Close", close)}
        </View>
        {persona && !duplex ? <View style={{ flex: 1, justifyContent: "center", gap: 20 }}>
          <Text style={{ color: theme.ink, fontSize: 30, fontWeight: "600" }}>Talk to PersonaPlex</Text>
          <Text style={{ color: theme.muted, fontSize: 16, lineHeight: 24 }}>A voice-only conversation with your computer. You can interrupt at any time. For text, tasks and reminders, use Assistant.</Text>
          {client?.transportMeta.tier === "direct"
            ? button("Start voice call", () => void start(true), true)
            : <Text style={{ color: theme.ink, lineHeight: 22 }}>{client ? "Cloud relay supports Assistant chat. For PersonaPlex, open Devices and pair using your computer’s direct HTTPS link." : "Close this screen and scan your computer’s direct HTTPS pairing QR to enable calls."}</Text>}
          {error && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
        </View> : duplex ? <View style={{ flex: 1, justifyContent: "center", gap: 20 }}>
          <Text style={{ color: theme.ink, fontSize: 26, fontWeight: "600" }}>PersonaPlex</Text>
          <Text style={{ color: theme.muted, lineHeight: 22 }}>Audio goes directly to your computer. Speak anytime, even during a reply. Use headphones to reduce echo. Switch back to Assistant for reminders and actions.</Text>
          <Text accessibilityLiveRegion="polite" style={{ color: theme.ink }}>{phase}</Text>
          {button("End call", end, true)}
        </View> : <>
        {client && !live && <View style={{ gap: 6 }}>
          {button("Call PersonaPlex", () => void start(true))}
          <Text style={{ color: theme.muted }}>Streams microphone audio to your computer for voice-only conversation.</Text>
        </View>}
        <Text style={{ color: theme.muted, lineHeight: 19 }}>{client
          ? "Questions and recent work go to your computer, via the relay when needed. Calendar, alarms and reminders stay here unless you share them."
          : "Phone commands work without pairing. Connect your computer for general conversation."} Live listens while this screen is open.</Text>
        {client && button(shareDay ? "Stop sharing my day" : "Share my day with the model", () => {
          if (shareDay) {
            generation.current++;
            dialogue.current = [];
            setShareDay(false);
            setPhase(active.current ? "Listening" : "Ready");
            void native?.interruptLive().catch(report);
          } else {
            void PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.READ_CALENDAR).then(result => {
              if (result === "granted") setShareDay(true);
              else setError("Calendar access is off.");
            }, report);
          }
        })}
        <ScrollView ref={scroll} keyboardShouldPersistTaps="handled" onContentSizeChange={() => scroll.current?.scrollToEnd()}>
          {!history.length && <View style={{ gap: 8 }}>
            {button("My day", () => void submit("My day"))}
            {button("Next alarm", () => void submit("Next alarm"))}
            <Text style={{ color: theme.muted, lineHeight: 22 }}>Try “Set an alarm for 7 AM”, “Start a 5 minute timer” or “Remind me in 20 minutes to stretch”.</Text>
          </View>}
          {history.map((line, i) => <Text key={i} selectable style={{ color: line.startsWith("You · ") ? theme.muted : theme.ink, fontSize: 17, lineHeight: 24, marginVertical: 8 }}>{line}</Text>)}
          {scheduled.map(r => <View key={r.id} style={{ flexDirection: "row", alignItems: "center", gap: 8, marginVertical: 6 }}>
            <Text style={{ flex: 1, color: theme.ink }}>{r.label} · {date(r.at)}</Text>
            {button("Remove", () => void Notifications.cancelScheduledNotificationAsync(r.id).then(reminders).then(setScheduled, report))}
          </View>)}
        </ScrollView>
        {error && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
        <Text accessibilityLiveRegion="polite" style={{ color: theme.muted }}>{partial || phase}</Text>
        <View style={{ flexDirection: "row", gap: 8 }}>
          <TextInput style={{ flex: 1, color: theme.ink, borderWidth: 1, borderColor: theme.line, paddingHorizontal: 12, borderRadius: 14 }}
            value={draft} onChangeText={setDraft} placeholder="Ask anything" placeholderTextColor={theme.muted} onSubmitEditing={() => void submit(draft)} />
          {draft.trim() ? button("Send", () => void submit(draft), true) : null}
          {button(live ? "End live" : "Go live", live ? end : () => void start(), !live)}
        </View>
        </>}
      </KeyboardAvoidingView>
    </SafeAreaView>
  </Modal>;
}
