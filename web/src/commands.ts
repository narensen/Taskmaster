// The commands behind the / menu and the command palette. A run page registers what can be
// done on it; everything else is navigation.

import { useSyncExternalStore } from "react";
import { navigate } from "./router";

export interface Command {
  id: string;
  label: string;
  group: "Go" | "Run" | "Panel" | "Agent" | "Devices" | "Mode";
  hint?: string;
  insertText?: string;
  run: () => void;
}

export interface RunContext {
  id: string;
  pages: string[];
  focusAgent: (agent: string) => void;
  openTab: (tab: string) => void;
  approve?: () => void;
  reject?: () => void;
}

let runContext: RunContext | null = null;
const listeners = new Set<() => void>();

export function setRunContext(ctx: RunContext | null) {
  runContext = ctx;
  listeners.forEach((l) => l());
}

export function useRunContext(): RunContext | null {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => runContext,
  );
}

let cloneOnOpen = false;

/** Runs reads this once and opens the clone form. */
export function consumeCloneRequest(): boolean {
  const pending = cloneOnOpen;
  cloneOnOpen = false;
  return pending;
}

/** Open Runs on the clone form, from the command palette or anywhere else. */
export function requestClone() {
  cloneOnOpen = true;
  window.dispatchEvent(new Event("taskmaster-clone"));
  navigate("/runs");
}

export function commands(ctx: RunContext | null = runContext): Command[] {
  const go = (id: string, label: string, to: string): Command => ({ id, label, group: "Go", run: () => navigate(to) });
  const list: Command[] = [
    go("gallery", "Runs", "/runs"),
    go("inbox", "Inbox", "/inbox"),
    go("new-run", "New run", "/runs/new"),
    go("bots", "Bots", "/bots"),
    go("routines", "Routines", "/routines"),
    go("reviews", "Reviews", "/reviews"),
    go("files", "Files", "/files"),
    go("knowledge", "Knowledge", "/knowledge"),
    go("dictionary", "Dictionary", "/dictionary"),
    go("errorography", "Mistakes", "/errorography"),
    go("skills", "Skills", "/skills"),
    go("providers", "Models", "/providers"),
    { id: "connectors", label: "Connectors", group: "Go", hint: "Services and custom MCP servers", run: () => navigate("/connectors") },
    { id: "devices", label: "Devices", group: "Go", hint: "Phones, remote hosts, and outside agents", run: () => navigate("/connect") },
    go("settings", "Settings", "/studio/settings"),
    go("orb", "Voice Orb", "/orb"),
    { id: "clone", label: "Clone a repository", group: "Go", hint: "GitHub, GitLab, or any git address", run: requestClone },
    { id: "pair-device", label: "Pair a phone or another computer", group: "Devices", hint: "One-time link and QR code", run: () => navigate("/connect#pair") },
    { id: "connect-t3", label: "Connect T3 Code MCP", group: "Devices", hint: "Sign in and verify access", run: () => navigate("/connect#t3-code") },
    { id: "connect-agent", label: "Use Taskmaster from Claude Code or Codex (MCP)", group: "Devices", hint: "Token and setup", run: () => navigate("/connect#agents") },
    { id: "add-machine", label: "Add another machine", group: "Devices", hint: "Paste a pairing link", run: () => navigate("/connect#machines") },
    {
      id: "launch-server",
      label: "Project tools",
      group: "Panel",
      hint: "Start project dev server or expose Taskmaster over LAN/Tailscale",
      run: () => window.dispatchEvent(new Event("taskmaster-open-server")),
    },
    {
      id: "swarm",
      label: "/swarm",
      group: "Mode",
      hint: "Multi-agent board & parallel sharded workers",
      insertText: "Use `swarm` (`action: \"title\"`, `action: \"add\"` with sharded `tasks` or named workers, and `action: \"post\"`) to coordinate parallel agents.\n\nGoal: ",
      run: () => navigate("/runs/new"),
    },
    {
      id: "workflow",
      label: "/workflow",
      group: "Mode",
      hint: "Python DAG orchestration with run_workflow",
      insertText: "Use `run_workflow` (`from tm_workflow import agent, parallel, pipeline, phase`) to orchestrate this workflow.\n\nWorkflow: ",
      run: () => navigate("/runs/new"),
    },
    {
      id: "plan",
      label: "/plan",
      group: "Mode",
      hint: "Step-by-step plan before editing code",
      insertText: "Create an explicit step-by-step plan with file targets and verification checks before editing code.\n\nTask: ",
      run: () => navigate("/runs/new"),
    },
    {
      id: "goal",
      label: "/goal",
      group: "Mode",
      hint: "Thorough autonomous execution until verified",
      insertText: "Work thoroughly until every requirement is implemented and all verification checks pass.\n\nGoal: ",
      run: () => navigate("/runs/new"),
    },
    {
      id: "boost",
      label: "/boost",
      group: "Mode",
      hint: "Deep multi-perspective planning & verification",
      insertText: "Use deep analysis, multi-angle review via `delegate_task`, and full test verification.\n\nTask: ",
      run: () => navigate("/runs/new"),
    },
    {
      id: "compact",
      label: "/compact",
      group: "Mode",
      hint: "Summarize & fork context checkpoint",
      insertText: "Summarize key findings so far and save a context fork via `thread_transfer` (`action: \"fork\"`).",
      run: () => navigate("/runs"),
    },
    {
      id: "learn",
      label: "/learn",
      group: "Mode",
      hint: "Record insight in Mistakes",
      insertText: "Capture what we solved and record the pattern in Mistakes / notes.",
      run: () => navigate("/errorography"),
    },
    {
      id: "schedule",
      label: "/schedule",
      group: "Mode",
      hint: "Recurring schedules & routines",
      run: () => navigate("/routines"),
    },
    {
      id: "browser",
      label: "/browser",
      group: "Mode",
      hint: "Desktop & browser automation",
      run: () => (ctx ? ctx.openTab("preview") : navigate("/bots?bot=taskmaster-pa")),
    },
    {
      id: "meet",
      label: "/meet",
      group: "Mode",
      hint: "Join a Google Meet / Jitsi / Zoom call with virtual mic & captions",
      insertText: "Join this meeting using `meet_join`, turn on captions, listen via `meet_listen`, participate cleanly with `meet_speak` / `meet_chat`, and summarize with `meet_leave`.\n\nMeeting URL: ",
      run: () => navigate("/bots?bot=taskmaster-pa"),
    },
    {
      id: "review",
      label: "/review",
      group: "Mode",
      hint: "Pull requests & code reviews",
      run: () => navigate("/reviews"),
    },
    {
      id: "memory",
      label: "/memory",
      group: "Mode",
      hint: "Personal user memories & Supabase sync",
      run: () => navigate("/settings?tab=memory"),
    },
  ];
  if (ctx) {
    list.push({ id: "agent-master", label: "Master", group: "Agent", run: () => ctx.focusAgent("master") });
    for (const page of ctx.pages) {
      list.push({ id: `agent-page-${page}`, label: `Worker: ${page}`, group: "Agent", run: () => ctx.focusAgent(`page:${page}`) });
    }
    list.push({ id: "agent-reviewer", label: "Reviewer", group: "Agent", run: () => ctx.focusAgent("reviewer") });
    list.push({ id: "agent-verifier", label: "Verifier", group: "Agent", run: () => ctx.focusAgent("verifier") });
    for (const [tab, label] of [
      ["files", "Files"],
      ["attempts", "Attempts"],
      ["preview", "Preview"],
      ["terminal", "Terminal"],
    ] as const) {
      list.push({ id: `tab-${tab}`, label, group: "Panel", run: () => ctx.openTab(tab) });
    }
    if (ctx.approve) list.push({ id: "approve", label: "Approve", group: "Run", run: ctx.approve });
    if (ctx.reject) list.push({ id: "reject", label: "Reject", group: "Run", run: ctx.reject });
  }
  return list;
}
