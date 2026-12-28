import React, { useEffect, useRef, useState } from "react";
import { Animated, AccessibilityInfo, AppState, PermissionsAndroid, Pressable, ScrollView, View } from "react-native";
import { Text, TextInput, useBack } from "../components/UI";
import { SafeAreaView } from "react-native-safe-area-context";
import * as Notifications from "expo-notifications";
import * as Haptics from "expo-haptics";
import { getLocalVoiceNative } from "../../modules/taskmaster-local-voice";
import { VoiceTasks, taskReport } from "../voice/tasks";
import { phoneCommand } from "../voice/assistant";
import { speakThroughDesk } from "../voice/deskTalk";
import type { ThemePalette } from "../theme";
import { PLAY } from "../play";
import type { TaskmasterClient } from "../transport/client";
import type { BotSummary, ComputerSessionSummary } from "../types";

const date = (at: number) => new Date(at).toLocaleString(undefined, { weekday: "short", hour: "numeric", minute: "2-digit" });
type Reminder = { id: string; label: string; at: number };
async function reminders(): Promise<Reminder[]> {
  return (await Notifications.getAllScheduledNotificationsAsync()).flatMap(({ identifier, content }) => {
    const at = content.data?.reminderAt;
    return typeof at === "number" ? [{ id: identifier, label: content.body || "Reminder", at }] : [];
  }).sort((a, b) => a.at - b.at);
}

/** Over everything else. A plain view, not a Modal: a Modal brings its own dark bars, or is not told about the keyboard. */
function Cover({ close, children }: { close: () => void; children: React.ReactNode }) {
  useBack(true, close);
  const [up] = useState(() => new Animated.Value(0));
  useEffect(() => {
    let there = true;
    void AccessibilityInfo.isReduceMotionEnabled().catch(() => false).then((calm) => {
      if (!there) return;
      if (calm) up.setValue(1);
      else Animated.spring(up, { toValue: 1, useNativeDriver: true, damping: 26, stiffness: 260, mass: 0.9, overshootClamping: true }).start();
    });
    return () => { there = false; };
  }, [up]);
  return <Animated.View style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0, zIndex: 20, elevation: 20,
    opacity: up.interpolate({ inputRange: [0, 0.4], outputRange: [0, 1], extrapolate: "clamp" }),
    transform: [{ translateY: up.interpolate({ inputRange: [0, 1], outputRange: [64, 0] }) }] }}>{children}</Animated.View>;
}

export function Assistant({ theme, client, context, close, tasks, autoListen = false, persona = false, talkTo }: {
  autoListen?: boolean; persona?: boolean; tasks?: () => void;
  /** The bot being talked to, with the work it is doing now. */
  talkTo?: { bot: BotSummary; working?: ComputerSessionSummary };
  theme: ThemePalette; client?: TaskmasterClient; context: () => string; close: () => void;
}) {
  const [native] = useState(getLocalVoiceNative);
  const [work] = useState(() => new VoiceTasks(talkTo?.bot, talkTo?.working));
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
  const inCall = useRef(false);
  /** The computer hears and speaks. Otherwise this phone does it with what Android has. */
  const desk = useRef(false);
  const heardLast = useRef<Promise<void>>(Promise.resolve());
  const pulse = useRef(new Animated.Value(0)).current;
  useEffect(() => {
    if (!live) return;
    const animation = Animated.loop(Animated.sequence([1, 0].map(toValue =>
      Animated.timing(pulse, { toValue, duration: 850, useNativeDriver: true }))));
    let mounted = true;
    const motion = (reduce: boolean) => {
      animation.stop();
      if (!reduce && mounted) animation.start();
    };
    void AccessibilityInfo.isReduceMotionEnabled().then(motion);
    const sub = AccessibilityInfo.addEventListener("reduceMotionChanged", motion);
    return () => { mounted = false; sub.remove(); animation.stop(); pulse.setValue(0); };
  }, [live, pulse]);
  const generation = useRef(0);
  const dialogue = useRef<string[]>([]);
  const handler = useRef<(text: string) => void>(() => {});
  const report = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  function end() {
    generation.current++;
    work.discard();
    active.current = false;
    inCall.current = false;
    desk.current = false;
    setDuplex(false);
    setLive(false);
    setPartial("");
    setPhase("Ready");
    void native?.endLive().catch(report);
  }

  function speak(text: string): Promise<void> {
    if (!native) return Promise.resolve();
    if (!desk.current || !client || !native.playDesk) return native.sayLive(text);
    const ticket = generation.current;
    return speakThroughDesk(client, native as Required<typeof native>, text, () => active.current && desk.current && ticket === generation.current, talkTo?.bot.id);
  }

  /** One sentence as the microphone took it. In the order they were said. */
  async function understand(wav: string) {
    if (!client || !desk.current) return;
    setPhase("Thinking");
    try {
      const text = await client.transcribeAudio(wav, "audio/wav", "talk.wav");
      if (!active.current || !desk.current) return;
      if (text) handler.current(text);
      else setPhase(p => p === "Thinking" ? "Listening" : p);
    } catch {
      if (!active.current || !desk.current) return;
      desk.current = false;
      try {
        await native?.startLive();
        setError("Your computer can’t listen just now, so this phone does. Please say that again.");
      } catch { end(); setError("Your computer can’t listen just now. Check that it is on, then start voice again."); }
    }
  }
  const taken = useRef(understand);
  taken.current = understand;

  useEffect(() => {
    void reminders().then(setScheduled, report);
    const app = AppState.addEventListener("change", state => {

      if (state === "active") void reminders().then(setScheduled, report);
    });
    const sub = native?.addListener?.("onLiveVoice", ({ kind, text }) => {
      if (!active.current) return;
      if (kind === "ended") { end(); return; }
      if (kind === "duplex") setPhase("PersonaPlex · microphone on");
      if (kind === "error") { end(); setError(text); }
      if (kind === "partial") { generation.current++; setPartial(text); setPhase("Listening"); }
      if (kind === "hearing") setPhase("Hearing you");
      if (kind === "audio") heardLast.current = heardLast.current.then(() => taken.current(text));
      if (kind === "turn") { setPartial(""); handler.current(text); }
      if (kind === "speaking") setPhase(desk.current ? "Speaking · just talk to interrupt" : "Speaking · say “hold on” or tap Interrupt");
      if (kind === "listening") setPhase(p => p === "Thinking" ? p : "Listening");
    });
    return () => {
      generation.current++;
      active.current = false;
      work.discard();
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
      const cloud = fullDuplex && !!client?.profile.supabaseMachineId && client.transportMeta.tier !== "direct";
      const peer = fullDuplex && !cloud ? client?.duplexEndpoint() : undefined;
      if (fullDuplex && !client) throw new Error("Pair your computer first.");
      const granted = await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.RECORD_AUDIO);
      if (ticket !== generation.current) return;
      if (granted !== "granted") throw new Error("Allow microphone access to start Live.");
      active.current = true;
      setLive(true);
      if (cloud && client) {
        inCall.current = true;
        setDuplex(true);
        setPhase("Connecting via Supabase…");
        const key = await native.cloudOffer();
        if (ticket !== generation.current) return;
        const offer = await client.cloudVoiceOffer(key);
        if (ticket !== generation.current) return;
        setPhase("Starting PersonaPlex…");
        await native.startCloud(offer.endpoint, offer.topic, offer.publicKey);
        return;
      }
      if (peer) {
        inCall.current = true;
        setDuplex(true);
        setPhase("Loading PersonaPlex on your computer…");
        await native.startDuplex(peer.url, peer.authorization);
        return;
      }
      setPhase("Starting microphone");
      if (client && !client.profile.demo && native.startDesk) {
        desk.current = true;
        void client.warmVoice().catch(() => {});
        await native.startDesk();
      } else {
        await native.startLive();
      }
    } catch (e) { if (ticket === generation.current) { end(); report(e); } }
  }

  // Opening PersonaPlex from Bots is the explicit call gesture.
  useEffect(() => {
    if (persona && client) void start(true);
    else if (autoListen) void start();
  }, [persona, autoListen]);

  const voiceState = useRef({phase, partial});
  voiceState.current = {phase, partial};
  const tracked = work.session?.id;
  useEffect(() => {
    if (!client || !tracked) return;
    let alive = true;
    const tick = async () => {
      if (AppState.currentState !== "active") return;
      const update = await work.poll(client);
      if (!alive || !update) return;
      setHistory(prev => [...prev.slice(-31), update]);
      if (active.current && !inCall.current && !voiceState.current.partial && voiceState.current.phase === "Listening") {
        void speak(update).catch(report);
      }
    };
    const timer = setInterval(() => void tick(), 2000);
    return () => { alive = false; clearInterval(timer); };
  }, [client, tracked, work, native]);

  function interrupt() {
    generation.current++;
    if (!work.pending) work.discard();
    setPartial("");
    setPhase("Listening");
    void native?.interruptLive().catch(report);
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
      if (command && command.kind !== "stop") work.discard();
      const response = client && !command ? await work.turn(client, text) : undefined;
      if (ticket !== generation.current || response === "") {
        if (response && active.current) setHistory(prev => [...prev.slice(-31), response]);
        return;
      }
      let answer: string;
      if (command?.kind === "stop") { setPhase(active.current ? "Listening" : "Ready"); return; }
      if (response !== undefined) {
        answer = response;
      } else if (command?.kind === "clarify") {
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
          // The app from Google Play never reads the calendar.
          const permission = PLAY ? "granted" : await PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.READ_CALENDAR);
          if (permission !== "granted") throw new Error("Calendar access is off. No events were read.");
          const events = PLAY ? [] : await native.agenda();
          const alarm = await native.nextAlarm();
          const list = await reminders();
          answer = [
            alarm && "Next alarm " + date(alarm),
            ...events.map(e => (e.allDay ? "All day" : date(e.at)) + ", " + e.title),
            ...list.slice(0, 3).map(r => "Reminder " + date(r.at) + ", " + r.label),
          ].filter(Boolean).join(". ") || (PLAY ? "No alarms or reminders." : "No calendar events in the next 24 hours, alarms or reminders.");
        }
      } else if (command) {
        throw new Error("Install the Android build to access Clock and Calendar.");
      } else {
        if (!client) throw new Error("Pair your computer for general conversation.");
        if (/\b(password|passcode|otp|api key|access token|secret key)\b/i.test(text)) throw new Error("Keep credentials out of Live.");
        // One bounded context snapshot per question, never per recognition partial.
        const facts = [new Date().toString(), context().slice(0, 1400)];
        if (work.session) facts.push("Latest voice task: " + work.session.task + ". " + taskReport(work.session));
        facts.push("Conversation only. Never claim you performed an action. To delegate work, suggest saying start a task.");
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
      if (active.current) await speak(answer);
      else setPhase("Ready");
    } catch (e) {
      if (ticket === generation.current) { report(e); setPhase(active.current ? "Listening" : "Ready"); }
    }
  }
  handler.current = text => void submit(text);

  const button = (label: string, press: () => void, primary = false) => (
    <Pressable accessibilityRole="button" onPress={() => {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
      press();
    }} style={({ pressed }) => [{ minHeight: 46, justifyContent: "center", alignItems: "center",
      paddingHorizontal: 14, borderRadius: 14, backgroundColor: primary ? theme.ink : theme.surfaceElevated },
      pressed && { opacity: 0.68, transform: [{ scale: 0.97 }] }]}>
      <Text style={{ fontWeight: "600", letterSpacing: -0.15, color: primary ? theme.bg : theme.ink }}>{label}</Text>
    </Pressable>
  );
  return <Cover close={close}>
    <SafeAreaView edges={PLAY ? undefined : ["left", "right", "bottom"]} style={{ flex: 1, backgroundColor: theme.bg }}>
      <View style={{ flex: 1, padding: 16, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
          <Text style={{ color: theme.ink, fontSize: 24, letterSpacing: -0.5, fontWeight: "600" }}>{persona ? "PersonaPlex" : talkTo ? talkTo.bot.name : live ? "Voice mode" : "Assistant"}</Text>
          {button("Close", close)}
        </View>
        {persona || duplex ? <ScrollView contentContainerStyle={{ flexGrow: 1, justifyContent: "center", gap: 22, paddingHorizontal: 8 }}>
          <View accessible={false} style={{ alignSelf: "center", alignItems: "center", justifyContent: "center",
            width: 132, height: 132, borderRadius: 66, backgroundColor: theme.ink, flexDirection: "row", gap: 5 }}>
            {[14, 32, 54, 24, 44, 30, 12].map((height, index) =>
              <Animated.View key={index} style={{ height, transform: [{ scaleY: pulse.interpolate({ inputRange: [0,1], outputRange: index % 2 ? [1,1.6] : [1,0.48] }) }], width: 5, backgroundColor: theme.bg, borderRadius: 3 }} />)}
          </View>
          <Text accessibilityLiveRegion="polite" style={{ color: theme.ink, textAlign: "center", fontSize: 26, letterSpacing: -0.6, fontWeight: "600" }}>
            {duplex ? phase : client ? "Ready to talk" : "Connect your computer"}
          </Text>
          <Text style={{ color: theme.muted, fontSize: 16, lineHeight: 24, textAlign: "center" }}>
            {client ? "Conversation only. The microphone stays on when your screen locks. End the call here or from the notification."
              : "Pair your computer to start a voice call."}
          </Text>
          {error && <Text accessibilityRole="alert" style={{ color: theme.ink }}>{error}</Text>}
          {duplex ? button("End call", end, true) : client && button("Start voice call", () => void start(true), true)}
          {tasks && button(duplex ? "End call and open Assistant" : "Open Assistant for tasks", () => { end(); tasks(); })}
        </ScrollView> : <>
        <ScrollView ref={scroll} style={{ flex: 1 }} contentContainerStyle={{ gap: 12, paddingBottom: 14 }}
          keyboardShouldPersistTaps="handled" onContentSizeChange={() => { if (history.length) scroll.current?.scrollToEnd(); }}>
        {!history.length && <Text style={{ color: theme.muted, fontSize: 15, lineHeight: 22 }}>{talkTo?.working
          ? talkTo.bot.name + " is working. Ask how it goes, change something, or talk about anything else."
          : client
          ? PLAY ? "Questions and recent work go to your computer." : "Questions and recent work go to your computer. Your day stays private unless you share it."
          : "Alarms and reminders work on this phone. Pair your computer for chat."}</Text>}
        {live && <Pressable accessibilityRole="button" accessibilityLabel="Interrupt reply" onPress={interrupt}
          style={{flexDirection:"row", gap:6, height:88, alignItems:"center", justifyContent:"center"}}>
          {[14,24,42,28,50,32,18].map((height,i) => <Animated.View key={i} style={{height,width:6,borderRadius:4,backgroundColor:theme.ink,
            transform:[{scaleY:pulse.interpolate({inputRange:[0,1],outputRange:i%2 ? [0.6,1.5] : [1,0.5]})}]}}/>)}
        </Pressable>}
        {client && !history.length && <Text style={{color:theme.ink,fontSize:18,lineHeight:26}}>“Review my latest changes for bugs”{"\n"}“Ask Scout to research train routes”{"\n"}“How is it going?”</Text>}
        {live && !history.length && <Text style={{color:theme.muted}}>Listening continues with the screen locked. End voice here or from the notification.</Text>}
        {client && !PLAY && button(shareDay ? "Stop sharing my day" : "Share my day with the model", () => {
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
        {work.pending && <View style={{gap:8,padding:12,borderRadius:16,backgroundColor:theme.surfaceElevated}}>
          <Text style={{color:theme.ink}}>{work.pending.kind === "cancel" ? "Cancel task" : work.pending.name} · {client?.profile.name}</Text>
          <Text numberOfLines={4} style={{color:theme.ink}}>{work.pending.task}</Text>
          <View style={{flexDirection:"row",gap:10}}>{button("Discard",()=>void submit("discard"))}{button("Confirm",()=>void submit("confirm"),true)}</View>
        </View>}
        {tracked && !work.pending && button("Task status", () => void submit("task status"))}
        {live && (phase.startsWith("Speaking") || phase === "Thinking") && button("Interrupt", interrupt, true)}
        <Text accessibilityLiveRegion="polite" style={{ color: theme.muted }}>{partial || phase}</Text>
        <View style={{ flexDirection: "row", gap: 8 }}>
          <TextInput style={{ flex: 1, color: theme.ink, borderWidth: 1, borderColor: theme.line, paddingHorizontal: 12, borderRadius: 14 }}
            value={draft} onChangeText={setDraft} placeholder="Ask anything" placeholderTextColor={theme.muted} onSubmitEditing={() => void submit(draft)} />
          {draft.trim() ? button("Send", () => void submit(draft), true) : null}
          {(live || !draft.trim()) && button(live ? "End voice" : "Start voice", live ? end : () => void start(), !live)}
        </View>
        </>}
      </View>
    </SafeAreaView>
  </Cover>;
}
