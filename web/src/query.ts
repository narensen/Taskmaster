// One cache for what the daemon says, so going back to a page shows it at once and
// refreshes behind it. Hovering a run or a file asks for it early.

import { QueryClient, useQuery } from "@tanstack/react-query";
import { api, type Provider } from "./api";

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 5_000,
      gcTime: 10 * 60_000,
      refetchOnWindowFocus: true,
      retry: 1,
    },
  },
});

export const keys = {
  health: ["health"] as const,
  settings: ["settings"] as const,
  providers: ["providers"] as const,
  computerStatus: ["computer-status"] as const,
  webAccess: ["web-access"] as const,
  hosts: ["hosts"] as const,
  git: ["git"] as const,
  logs: ["logs"] as const,
  scorecard: ["scorecard"] as const,
  projectConfig: ["project-config"] as const,
  notifications: ["notifications"] as const,
  schedules: ["schedules"] as const,
  mcpServers: ["mcp-servers"] as const,
  mcpDiscover: ["mcp-discover"] as const,
  runners: ["runners"] as const,
  environments: ["environments"] as const,
  monthlySpend: ["monthly-spend"] as const,
  egressLog: ["egress-log"] as const,
  stratifiedScorecard: ["stratified-scorecard"] as const,
  evalSuite: ["eval-suite"] as const,
  run: (id: string) => ["run", id] as const,
  file: (path: string) => ["file", path] as const,
  files: ["files"] as const,
  projects: ["projects"] as const,
  diff: (id: string) => ["diff", id, "run"] as const,
};

/** Cached `useLoad`-compatible hook backed by React Query so revisiting tabs or Settings paints immediately. */
export function useCachedLoad<T>(key: readonly unknown[], fn: () => Promise<T>, staleTime = 30_000) {
  const q = useQuery({ queryKey: key, queryFn: fn, staleTime });
  return {
    data: q.data ?? null,
    error: q.error instanceof Error ? q.error : q.error ? new Error(String(q.error)) : null,
    loading: q.isPending,
    reload: () => q.refetch().then(() => undefined),
    setData: (next: T) => queryClient.setQueryData(key, next),
  };
}

/** A harness list just read from the CLI. It wins over an older cached list for that id. */
const freshReports = new Map<string, Provider>();

function overlayProviders(list: Provider[]): Provider[] {
  if (freshReports.size === 0) return list;
  return list.map((provider) => freshReports.get(provider.id) ?? provider);
}

async function loadProviders(): Promise<Provider[]> {
  return overlayProviders(await api.providers());
}

/** Ask one harness for its models now and fold that report into the shared list. */
export async function refreshProvider(harness: string): Promise<void> {
  const fresh = await api.providers(harness, true);
  for (const provider of fresh) freshReports.set(provider.id, provider);
  queryClient.setQueryData<Provider[]>(keys.providers, (prev) => {
    if (!prev) return prev;
    const list = [...prev];
    for (const provider of fresh) {
      const at = list.findIndex((item) => item.id === provider.id);
      if (at >= 0) list[at] = provider;
      else list.push(provider);
    }
    return list;
  });
}

/** Prefetch core Settings endpoints silently before the user clicks Settings. */
export function prefetchSettings() {
  void queryClient.prefetchQuery({ queryKey: keys.providers, queryFn: loadProviders, staleTime: 5 * 60_000 });
  void queryClient.prefetchQuery({ queryKey: keys.computerStatus, queryFn: api.computerStatus, staleTime: 30_000 });
  void queryClient.prefetchQuery({ queryKey: keys.webAccess, queryFn: api.webAccess, staleTime: 30_000 });
}

/** What the daemon is and can do. It does not change while it runs. */
export function useHealth() {
  return useQuery({ queryKey: keys.health, queryFn: api.health, staleTime: Infinity });
}

export function useSettings() {
  return useQuery({ queryKey: keys.settings, queryFn: api.settings, staleTime: 30_000 });
}

/** Asking every harness for its models is slow, so the answer is kept for a few minutes. */
export function useProviders(enabled = true) {
  return useQuery({ enabled, queryKey: keys.providers, queryFn: loadProviders, staleTime: 5 * 60_000 });
}

export function useProjectFiles() {
  return useQuery({ queryKey: keys.files, queryFn: api.files, staleTime: 20_000 });
}

export function useFile(path: string | null) {
  return useQuery({ queryKey: keys.file(path ?? ""), queryFn: () => api.file(path!), enabled: !!path, staleTime: 10_000 });
}

export function useRunDiff(id: string | null, enabled = true) {
  return useQuery({ queryKey: keys.diff(id ?? ""), queryFn: () => api.diff(id!, "run"), enabled: !!id && enabled, staleTime: 15_000 });
}

export function prefetchRun(id: string) {
  void queryClient.prefetchQuery({ queryKey: keys.run(id), queryFn: () => api.run(id), staleTime: 5_000 });
}

export function prefetchFile(path: string) {
  void queryClient.prefetchQuery({ queryKey: keys.file(path), queryFn: () => api.file(path), staleTime: 10_000 });
}

export function refreshSettings() {
  void queryClient.invalidateQueries({ queryKey: keys.settings });
}

type SessionsResponse = Awaited<ReturnType<typeof api.computerSessions>>;
let sessionsInFlight: Promise<SessionsResponse> | null = null;
let sessionsCached: { at: number; data: SessionsResponse } | null = null;

/** A changed handoff invalidates earlier snapshots, including any pending read. */
export function invalidateComputerSessions() {
  sessionsCached = null;
  sessionsInFlight = null;
}

/** Coalesce simultaneous `/api/computer/sessions` fetches across sidebar and handoff polling. */
export function fetchComputerSessions(force = false): Promise<SessionsResponse> {
  const now = Date.now();
  if (!force && sessionsCached && now - sessionsCached.at < 1500) {
    return Promise.resolve(sessionsCached.data);
  }
  if (!force && sessionsInFlight) {
    return sessionsInFlight;
  }
  const req = api
    .computerSessions()
    .then((res) => {
      if (sessionsInFlight === req) sessionsCached = { at: Date.now(), data: res };
      return res;
    })
    .finally(() => {
      if (sessionsInFlight === req) sessionsInFlight = null;
    });
  sessionsInFlight = req;
  return req;
}
