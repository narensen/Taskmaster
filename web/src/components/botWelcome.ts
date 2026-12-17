import {
  AudioLines, BookOpen, CalendarDays, ClipboardList, FileText, History, ListChecks,
  Mail, MessageSquare, Monitor, NotebookPen, Plug, Search, SquareTerminal, type LucideIcon,
} from "lucide-react";
import type { Bot } from "../api";

interface Card {
  title: string;
  prompt: string;
  icon: LucideIcon;
}

// These are the original setup questions, not prompts chosen by the owner.
const onboarding = ["Research & monitor", "Draft replies", "Daily briefing", "Something else"];
const originalPa = [
  "Create a 6-slide executive deck on Q4 priorities and export as PPTX",
  "Open a free Jitsi meeting room, join as notetaker, and listen for action items",
  "Remember my communication style and daily morning briefing schedule",
  "Check active windows & automate my Chrome workflow cleanly",
];

function matches(items: string[], defaults: string[]) {
  return items.length === defaults.length && items.every((text, i) => text === defaults[i]);
}

export function welcomeCards(bot: Bot): Card[] {
  const saved = bot.starters ?? [];
  if (saved.length && !matches(saved, onboarding) && !(bot.builtin && matches(saved, originalPa))) {
    return saved.map(prompt => ({ title: "", prompt, icon: MessageSquare }));
  }
  const role = [bot.name, bot.description, bot.tagline].join(" ");
  const can = (id: string) => bot.capabilities?.includes(id);
  if (can("code") && /\bt3(?:code)?\b/i.test(role)) {
    return [
      { title: "Recent threads", prompt: "Show my five most recent T3 Code threads and their status.", icon: History },
      { title: "Progress update", prompt: "Read my latest T3 Code thread and summarize what changed.", icon: ListChecks },
      { title: "Needs attention", prompt: "Which T3 Code threads are waiting for my input?", icon: MessageSquare },
      { title: "Connection", prompt: "Verify my T3 Code MCP connection and available tools.", icon: Plug },
    ];
  }
  const choices: Card[] = [];
  if (/research|analyst/i.test(role)) choices.push(
    { title: "Compare sources", prompt: "Compare the claims and evidence in the sources I share.", icon: BookOpen },
    { title: "Research brief", prompt: "Help me frame a research question and identify gaps.", icon: Search },
  );
  if (/inbox|email|triag/i.test(role)) choices.push(
    { title: "Triage", prompt: "Sort these messages by urgency and flag deadlines.", icon: Mail },
    { title: "Draft replies", prompt: "Draft concise replies for my review.", icon: NotebookPen },
  );
  if (/meeting|briefing/i.test(role)) choices.push(
    { title: "Prepare", prompt: "Turn my notes into an agenda for my next meeting.", icon: CalendarDays },
    { title: "Follow up", prompt: "Pull decisions, owners and next steps from this transcript.", icon: AudioLines },
  );
  if (can("browser") && /browser|web operator/i.test(role)) choices.push(
    { title: "Review tabs", prompt: "Summarize the pages in my connected browser tabs.", icon: Monitor },
    { title: "Compare pages", prompt: "Compare these web pages and list the key differences.", icon: BookOpen },
  );
  if (can("code")) choices.push({ title: "T3 Code", prompt: "Show my recent T3 Code threads and flag blockers.", icon: SquareTerminal });
  if (can("docs")) choices.push({ title: "Documents", prompt: "Turn my notes into a one-page brief.", icon: FileText });
  if (can("web")) choices.push({ title: "Research", prompt: "Find reliable sources and summarize the evidence.", icon: Search });
  if (can("memory")) choices.push({ title: "Preferences", prompt: "What do you remember about how I like to work?", icon: NotebookPen });
  choices.push(
    { title: "Get started", prompt: `What can you help me with, ${bot.name}?`, icon: MessageSquare },
    { title: "Plan", prompt: "Break my goal into the next three steps.", icon: ClipboardList },
  );
  return choices.slice(0, 4);
}
