export type PhoneCommand =
  | { kind: "alarm"; hour: number; minute: number }
  | { kind: "timer"; seconds: number }
  | { kind: "reminder"; at: number; label: string }
  | { kind: "agenda" | "reminders" | "nextAlarm" | "stop" | "clarify" };

const numberWords = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty".split(" ");
function timeWords(raw: string) {
  return raw.replace(/^[a-z]+/i, word => {
    const value = numberWords.indexOf(word.toLowerCase());
    if (word.toLowerCase() === "thirty") return "30";
    return value < 0 ? word : String(value);
  });
}
function duration(raw: string) {
  raw = timeWords(raw);
  const match = /^(\d+)\s*(seconds?|minutes?|hours?|days?)$/i.exec(raw);
  if (!match) return 0;
  const factor = { s: 1, m: 60, h: 3600, d: 86400 }[match[2]![0]!.toLowerCase()]!;
  const seconds = Number(match[1]) * factor;
  return seconds > 0 && seconds <= 365 * 86400 ? seconds : 0;
}

function clock(raw: string) {
  raw = timeWords(raw);
  const m = /^(\d{1,2})(?::(\d{2}))?\s*(?:([ap])\.?m\.?)?$/i.exec(raw);
  if (!m) return;
  let hour = Number(m[1]);
  const minute = Number(m[2] || 0);
  if (minute > 59 || hour > 23 || (m[3] && (hour < 1 || hour > 12))) return;
  if (m[3]) hour = hour % 12 + (m[3].toLowerCase() === "p" ? 12 : 0);
  else if (hour >= 1 && hour <= 12 && !m[2]) return;
  return { hour, minute };
}

export function phoneCommand(input: string, now = new Date()): PhoneCommand | undefined {
  const text = input.trim().replace(/[.!?]+$/, "").replace(/^(?:(?:can|could|would) you |please )+/i, "");
  if (/^(stop|quiet|pause|stop talking)$/i.test(text)) return { kind: "stop" };
  if (/^(what('s| is) (on )?my (agenda|calendar|schedule)( today)?|my day|brief me)$/i.test(text)) return { kind: "agenda" };
  if (/^(show |list |read )?(my )?reminders$/i.test(text)) return { kind: "reminders" };
  if (/^(when is |what time is )?(my )?next alarm$/i.test(text)) return { kind: "nextAlarm" };
  const alarm = /^(?:set |create )?(?:an? )?alarm (?:for |at )?(.+)$/i.exec(text);
  if (alarm) {
    const time = clock(alarm[1]!);
    return time ? { kind: "alarm", ...time } : { kind: "clarify" };
  }
  const timer = /^(?:set |start )?(?:a )?(?:timer (?:for )?(.+)|(.+?) timer)$/i.exec(text);
  if (timer) {
    const seconds = duration((timer[1] || timer[2])!.replace(/-/, " "));
    return seconds && seconds < 86400 ? { kind: "timer", seconds } : { kind: "clarify" };
  }
  if (!/^remind me\b/i.test(text)) return;
  const tomorrow = /\btomorrow at /i.test(text);
  const reminder = text.replace(/\btomorrow at /i, "at ");
  const prefix = /^remind me (in|at) (.+?) to (.+)$/i.exec(reminder);
  const suffix = /^remind me to (.+) (in|at) (.+)$/i.exec(reminder);
  const label = prefix?.[3] || suffix?.[1];
  const time = prefix?.[2] || suffix?.[3];
  if (label && time) {
    if ((prefix?.[1] || suffix?.[2])?.toLowerCase() === "in") {
      const seconds = duration(time);
      if (seconds) return { kind: "reminder", label, at: now.getTime() + seconds * 1000 };
    } else {
      const parsed = clock(time);
      if (parsed) {
        const at = new Date(now);
        at.setHours(parsed.hour, parsed.minute, 0, 0);
        if (tomorrow || at <= now) at.setDate(at.getDate() + 1);
        return { kind: "reminder", label, at: at.getTime() };
      }
    }
  }
  return { kind: "clarify" };
}
