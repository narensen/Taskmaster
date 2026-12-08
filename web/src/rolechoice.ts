// Who plays each role in the next run. Nothing is built in: the choice comes from what the
// person saved for the project, then from what they last used, and a role with neither is
// left empty until they pick. The first time every role is picked, the answer is saved, so
// the question is asked once.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { DaemonSettings, Models, Provider, RoleName, Roles } from "./api";
import { api } from "./api";
import { prefs, setPrefs, usePrefs, type RoleDefault } from "./prefs";
import { queryClient, keys } from "./query";

export type Seat = "master" | "mid" | "worker" | "checker";

/** The four seats a person picks for. The checker seat is the reviewer and the verifier. */
export const SEATS: { id: Seat; label: string; hint: string; roles: RoleName[] }[] = [
  { id: "master", label: "Master", hint: "Plans the run and owns the shared files", roles: ["master"] },
  { id: "mid", label: "Mid", hint: "Picks up a page a worker could not finish", roles: ["mid"] },
  { id: "worker", label: "Worker", hint: "Builds each page, one agent per page", roles: ["worker"] },
  { id: "checker", label: "Reviewer", hint: "Reviews the result, then confirms each problem it found", roles: ["reviewer", "verifier"] },
];

export const ALL_ROLES: RoleName[] = ["master", "mid", "worker", "reviewer", "verifier"];

export type Choice = Partial<Record<RoleName, RoleDefault>>;

export interface RoleSuggestion {
  pick: RoleDefault;
  label: string;
  reason: string;
}

function pickModelFor(provider: Provider, patterns: RegExp[]): { id: string | null; name: string } {
  for (const pat of patterns) {
    const hit = provider.models.find((m) => pat.test(m.id) || pat.test(m.name));
    if (hit) return { id: hit.id, name: hit.name };
  }
  const def = provider.models.find((m) => m.default) ?? provider.models[0];
  return def ? { id: def.id, name: def.name } : { id: null, name: provider.name };
}

function bestCandidate(
  ready: Provider[],
  providerOrder: string[],
  modelPatterns: RegExp[],
  excludeProvider?: string,
): { provider: Provider; model: { id: string | null; name: string } } | null {
  const pool = excludeProvider ? ready.filter((p) => p.id !== excludeProvider) : ready;
  const active = pool.length ? pool : ready;
  if (!active.length) return null;
  // First try matching any preferred model pattern in provider priority order.
  const ordered = [...active].sort((a, b) => {
    const ai = providerOrder.indexOf(a.id);
    const bi = providerOrder.indexOf(b.id);
    return (ai === -1 ? 99 : ai) - (bi === -1 ? 99 : bi);
  });
  for (const pat of modelPatterns) {
    for (const p of ordered) {
      const hit = p.models.find((m) => pat.test(m.id) || pat.test(m.name));
      if (hit) return { provider: p, model: { id: hit.id, name: hit.name } };
    }
  }
  const fallback = ordered[0]!;
  return { provider: fallback, model: pickModelFor(fallback, modelPatterns) };
}

/**
 * Recommend a balanced provider/model lineup for every seat (Master/Orchestrator, Mid,
 * Worker, and Reviewer/Verifier) using only the live installed providers and models.
 */
export function suggestLineup(providers: Provider[]): Record<Seat, RoleSuggestion> | null {
  const ready = providers.filter((p) => p.installed && (p.models.length > 0 || !p.error));
  if (!ready.length) return null;

  const master = bestCandidate(
    ready,
    ["claude", "codex", "agy", "openrouter", "grok", "opencode"],
    [/opus/i, /gpt-5|gpt-6|o3/i, /gemini.*(pro|high)/i, /sonnet/i, /grok-4/i, /deepseek-r1/i],
  )!;
  const mid = bestCandidate(
    ready,
    ["claude", "codex", "openrouter", "agy", "grok", "opencode"],
    [/sonnet/i, /gpt-5|gpt-4\.1/i, /gemini.*pro/i, /grok-4/i, /opus/i],
  )!;
  const worker = bestCandidate(
    ready,
    ["codex", "claude", "agy", "grok", "openrouter", "opencode"],
    [/sonnet/i, /codex|gpt-5|gpt-4\.1/i, /flash/i, /fast|mini|haiku/i, /grok-4/i, /qwen|deepseek/i],
  )!;
  const checker = bestCandidate(
    ready,
    ["codex", "claude", "agy", "openrouter", "grok", "opencode"],
    [/opus|o3|gpt-5|gpt-6/i, /sonnet/i, /gemini.*(pro|high)/i, /grok-4/i],
    ready.length > 1 ? master.provider.id : undefined,
  )!;

  const fmt = (c: { provider: Provider; model: { id: string | null; name: string } }, reason: string): RoleSuggestion => ({
    pick: { harness: c.provider.id, model: c.model.id },
    label: c.model.id ? `${c.provider.name} · ${c.model.name}` : c.provider.name,
    reason,
  });

  return {
    master: fmt(master, "Strongest reasoning for planning & contracts"),
    mid: fmt(mid, "Balanced escalation for harder units"),
    worker: fmt(worker, "Fast coding throughput for parallel builds"),
    checker: fmt(
      checker,
      ready.length > 1 && checker.provider.id !== master.provider.id
        ? "Cross-provider second opinion for review & verify"
        : "Thorough analytical model for review & verify",
    ),
  };
}

export function savedChoice(settings: DaemonSettings | null | undefined): Choice {
  const out: Choice = {};
  for (const role of ALL_ROLES) {
    const harness = settings?.roles?.[role];
    if (harness) out[role] = { harness, model: settings?.models?.[role] ?? null };
  }
  return out;
}

export function startingChoice(settings: DaemonSettings | null | undefined): Choice {
  const project = settings?.project ?? "";
  const last = prefs().lastRoles[project] ?? {};
  return { ...last, ...savedChoice(settings) };
}

export function seatChoice(choice: Choice, seat: Seat): RoleDefault | null {
  const roles = SEATS.find((s) => s.id === seat)!.roles;
  return choice[roles[0]!] ?? null;
}

export function missingSeats(choice: Choice): Seat[] {
  return SEATS.filter((s) => s.roles.some((r) => !choice[r]?.harness)).map((s) => s.id);
}

export function toRequest(choice: Choice): { roles: Roles; models: Models } {
  const roles = {} as Roles;
  const models: Models = {};
  for (const role of ALL_ROLES) {
    const pick = choice[role];
    if (!pick) continue;
    roles[role] = pick.harness;
    if (pick.model) models[role] = pick.model;
  }
  return { roles, models };
}

/**
 * A saved model id when this provider still lists it, otherwise that provider's default.
 * An empty list is left alone: a failed listing is not proof the model was removed.
 */
export function offeredModel(provider: Provider | null | undefined, saved: string | null | undefined): string {
  const id = (saved ?? "").trim();
  if (!provider) return id;
  const models = provider.models ?? [];
  if (!id) return models.find((model) => model.default)?.id || models[0]?.id || "";
  if (!models.length || models.some((model) => model.id === id)) return id;
  return models.find((model) => model.default)?.id || models[0]?.id || "";
}

/** Why a choice cannot be used, from what the providers list returned, or null. */
export function problemWith(providers: Provider[], pick: RoleDefault | null): string | null {
  if (!pick) return "Choose a provider";
  if (!providers.length) return null;
  const p = providers.find((x) => x.id === pick.harness);
  if (!p) return `${pick.harness} is not a provider the daemon lists`;
  if (!p.installed) return `${p.name} is not installed`;
  if (pick.model && p.models.length && !p.models.some((m) => m.id === pick.model)) return `${p.name} no longer offers ${pick.model}`;
  return null;
}

/**
 * Save a choice for the project. Used for "remember for this project", and once on a fresh
 * install, when nothing was saved and the person has just picked every role.
 */
export async function rememberChoice(choice: Choice): Promise<DaemonSettings> {
  const { roles, models } = toRequest(choice);
  const settings = queryClient.getQueryData<DaemonSettings>(keys.settings);
  const merged: Models = { ...(settings?.models ?? {}) };
  for (const role of ALL_ROLES) if (roles[role]) merged[role] = models[role] ?? null;
  const saved = await api.setRoleDefaults({ roles, models: merged });
  queryClient.setQueryData(keys.settings, saved);
  return saved;
}

/** After a run starts: keep it as the last used choice, and save it when nothing was saved yet. */
export async function afterStart(choice: Choice, settings: DaemonSettings | null | undefined, remember: boolean) {
  const project = settings?.project ?? "";
  setPrefs((p) => ({ lastRoles: { ...p.lastRoles, [project]: choice } }));
  const nothingSaved = ALL_ROLES.every((r) => !settings?.roles?.[r]);
  if (remember || nothingSaved) await rememberChoice(choice).catch(() => undefined);
}

/** The editable choice for one composer, seeded from the saved and last used ones. */
export function useChoice(settings: DaemonSettings | null | undefined) {
  usePrefs();
  const [touched, setTouched] = useState(false);
  const [choice, setChoice] = useState<Choice>(() => startingChoice(settings));
  const prevProject = useRef<string | undefined>(settings?.project);
  const seedKey = `${settings?.project ?? ""}|${JSON.stringify(settings?.roles ?? {})}|${JSON.stringify(settings?.models ?? {})}`;
  useEffect(() => {
    const projectChanged = Boolean(prevProject.current && settings?.project && prevProject.current !== settings.project);
    if (settings?.project) prevProject.current = settings.project;
    if (projectChanged) {
      setTouched(false);
      setChoice(startingChoice(settings));
      return;
    }
    if (!touched) setChoice(startingChoice(settings));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seedKey, touched]);
  const setSeat = useCallback((seat: Seat, pick: RoleDefault) => {
    setTouched(true);
    const roles = SEATS.find((s) => s.id === seat)!.roles;
    setChoice((c) => {
      const next = { ...c };
      for (const r of roles) next[r] = pick;
      return next;
    });
  }, []);
  const applyChoice = useCallback((next: Choice) => {
    setTouched(true);
    setChoice(next);
  }, []);
  const missing = useMemo(() => missingSeats(choice), [choice]);
  const fresh = ALL_ROLES.every((r) => !settings?.roles?.[r]) && !Object.keys(prefs().lastRoles[settings?.project ?? ""] ?? {}).length;
  return { choice, setSeat, applyChoice, missing, fresh, touched };
}
