import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import {
  api,
  type ModelPricingRuleView,
  type ProviderUsageEntry,
  type ProviderUsageSnapshot,
  type ProviderUsageWindow,
  type UsageProviderActivity,
  type UsageWindowActivity,
} from "../api";
import { ProviderLogo, providerName } from "../providers/logos";
import { Switch } from "../ui";
import { Tip } from "./Tip";

type Timeframe = "5h" | "24h" | "7d" | "all";

const TIMEFRAMES: { id: Timeframe; label: string }[] = [
  { id: "5h", label: "5h" },
  { id: "24h", label: "24h" },
  { id: "7d", label: "7d" },
  { id: "all", label: "All" },
];

function formatReset(raw?: string): string | null {
  if (!raw) return null;
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  const diffMs = date.getTime() - Date.now();
  if (diffMs <= 0) return "resetting soon";
  const mins = Math.round(diffMs / 60_000);
  if (mins < 60) return `in ${Math.max(1, mins)}m`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hrs < 48) {
    return remMins > 0 ? `in ${hrs}h ${remMins}m` : `in ${hrs}h`;
  }
  const days = Math.floor(hrs / 24);
  const remHrs = hrs % 24;
  return remHrs > 0 ? `in ${days}d ${remHrs}h` : `in ${days}d`;
}

function formatRelativeAgo(iso?: string | null): string | null {
  if (!iso) return null;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return null;
  const secs = Math.max(0, Math.floor((Date.now() - date.getTime()) / 1000));
  if (secs < 60) return "just now";
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function formatUsd(usd: number): string {
  if (usd <= 0) return "$0.00";
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(2)}`;
}

function compactModel(raw?: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const parts = trimmed.split("/");
  return parts[parts.length - 1] || trimmed;
}

function formatRemainingBalance(q?: ProviderUsageEntry): string | null {
  if (!q) return null;
  if (q.remaining_label && q.remaining_label.trim()) {
    return q.remaining_label.trim();
  }
  if (typeof q.remaining_usd === "number") {
    if (typeof q.limit_usd === "number" && q.limit_usd > 0) {
      return `${formatUsd(q.remaining_usd)} left of ${formatUsd(q.limit_usd)}`;
    }
    return `${formatUsd(q.remaining_usd)} left`;
  }
  return null;
}

function hasAnyQuotaData(res: ProviderUsageSnapshot): boolean {
  return (res.usage ?? []).some((u) =>
    Boolean(
      u.window_5h ||
        u.window_7d ||
        typeof u.remaining_usd === "number" ||
        u.remaining_label,
    ),
  );
}

function computeRemainingSummary(usage: ProviderUsageEntry[]): {
  value: string;
  sub: string;
  warn: boolean;
} {
  let lowest: {
    remainingPct: number;
    provider: string;
    windowLabel: string;
    reset: string | null;
  } | null = null;
  let usdEntry: ProviderUsageEntry | null = null;
  let labelEntry: ProviderUsageEntry | null = null;

  for (const u of usage) {
    for (const [win, windowLabel] of [
      [u.window_5h, "5h"],
      [u.window_7d, u.provider === "openrouter" ? "cap" : "7d"],
    ] as const) {
      if (!win) continue;
      const pct = Math.max(0, Math.min(100, win.pct));
      const remainingPct = Math.max(0, Math.min(100, win.remaining_pct ?? 100 - pct));
      if (!lowest || remainingPct < lowest.remainingPct) {
        lowest = {
          remainingPct,
          provider: u.provider,
          windowLabel,
          reset: formatReset(win.resets_at),
        };
      }
    }
    if (!usdEntry && typeof u.remaining_usd === "number") {
      usdEntry = u;
    }
    if (!labelEntry && u.remaining_label) {
      labelEntry = u;
    }
  }

  if (lowest) {
    const pName = providerName(lowest.provider, lowest.provider);
    return {
      value: `${Math.round(lowest.remainingPct)}% left`,
      sub: lowest.reset ? `${pName} ${lowest.windowLabel} · ${lowest.reset}` : `${pName} · ${lowest.windowLabel}`,
      warn: lowest.remainingPct <= 20,
    };
  }
  if (usdEntry && typeof usdEntry.remaining_usd === "number") {
    const pName = providerName(usdEntry.provider, usdEntry.provider);
    const ratio =
      typeof usdEntry.limit_usd === "number" && usdEntry.limit_usd > 0
        ? usdEntry.remaining_usd / usdEntry.limit_usd
        : 1;
    return {
      value: `${formatUsd(usdEntry.remaining_usd)} left`,
      sub:
        typeof usdEntry.limit_usd === "number" && usdEntry.limit_usd > 0
          ? `${pName} of ${formatUsd(usdEntry.limit_usd)}`
          : pName,
      warn: ratio <= 0.2,
    };
  }
  if (labelEntry?.remaining_label) {
    const pName = providerName(labelEntry.provider, labelEntry.provider);
    const unlimited = labelEntry.remaining_label.toLowerCase().includes("unlimited");
    return {
      value: unlimited ? "Unlimited" : labelEntry.remaining_label,
      sub: pName,
      warn: false,
    };
  }
  return { value: "—", sub: "not polled", warn: false };
}

function UsageWindow({
  label,
  win,
}: {
  label: string;
  win?: ProviderUsageWindow;
}) {
  if (!win) return null;
  const pct = Math.max(0, Math.min(100, win.pct));
  const remainingPct = Math.max(0, Math.min(100, win.remaining_pct ?? 100 - pct));
  const reset = formatReset(win.resets_at);
  const resetText = reset ? (reset === "resetting soon" ? reset : `resets ${reset}`) : null;
  const low = remainingPct <= 20 || pct >= 80;
  return (
    <div className={`usage-window${low ? " is-low" : ""}`}>
      <div className="usage-window-top">
        <span>{label}</span>
        <span className="mono usage-window-stats">
          <strong className="usage-window-remaining" data-testid="usage-window-remaining">
            {Math.round(remainingPct)}% left
          </strong>
          <span className="usage-window-used">
            {" "}
            ({Math.round(pct)}% used{resetText ? ` · ${resetText}` : ""})
          </span>
        </span>
      </div>
      <div
        className="usage-bar"
        role="meter"
        aria-label={`${label} remaining`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(remainingPct)}
      >
        <span style={{ width: `${remainingPct}%` }} />
      </div>
    </div>
  );
}

interface MergedProvider {
  id: string;
  quota?: ProviderUsageEntry;
  activity?: UsageProviderActivity;
}

let lastAutoProbeAt = 0;

export const UsageMeter = memo(function UsageMeter({ signedIn }: { signedIn: boolean }) {
  const [data, setData] = useState<ProviderUsageSnapshot | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [timeframe, setTimeframe] = useState<Timeframe>("7d");
  const [pricingRules, setPricingRules] = useState<ModelPricingRuleView[]>([]);
  const autoAdjustedRef = useRef(false);
  const autoProbedRef = useRef(false);

  useEffect(() => {
    if (!signedIn) return;
    void api.pricingRules().then(setPricingRules).catch(() => {});
  }, [signedIn]);

  const adjustTimeframeIfNeeded = useCallback((res: ProviderUsageSnapshot) => {
    if (!autoAdjustedRef.current && res.activity?.windows) {
      autoAdjustedRef.current = true;
      const w7 = res.activity.windows["7d"];
      const wAll = res.activity.windows.all;
      if (
        w7 &&
        wAll &&
        (w7.turns ?? 0) === 0 &&
        w7.tokens === 0 &&
        ((wAll.turns ?? 0) > 0 || wAll.tokens > 0)
      ) {
        setTimeframe("all");
      }
    }
  }, []);

  const load = useCallback(
    (refresh = false) => {
      if (!signedIn) return;
      if (refresh) setRefreshing(true);
      const req = refresh ? api.refreshProviderUsage() : api.providerUsage();
      req
        .then((res) => {
          setData(res);
          adjustTimeframeIfNeeded(res);
        })
        .catch(() => {})
        .finally(() => {
          if (refresh) setRefreshing(false);
        });
    },
    [signedIn, adjustTimeframeIfNeeded],
  );

  useEffect(() => {
    if (!signedIn) return;
    let alive = true;
    const poll = (isInitial: boolean) => {
      if (document.visibilityState !== "visible") return;
      api
        .providerUsage()
        .then((res) => {
          if (!alive) return;
          setData(res);
          adjustTimeframeIfNeeded(res);
          if (
            isInitial &&
            !autoProbedRef.current &&
            !hasAnyQuotaData(res) &&
            Date.now() - lastAutoProbeAt > 60_000
          ) {
            autoProbedRef.current = true;
            lastAutoProbeAt = Date.now();
            load(true);
          }
        })
        .catch(() => {});
    };
    const initial = window.setTimeout(() => poll(true), 0);
    const interval = window.setInterval(() => poll(false), 30_000);
    return () => {
      alive = false;
      window.clearTimeout(initial);
      window.clearInterval(interval);
    };
  }, [signedIn, adjustTimeframeIfNeeded, load]);

  const activeWindow: UsageWindowActivity | undefined = useMemo(() => {
    if (!data?.activity) return undefined;
    return data.activity.windows?.[timeframe] ?? data.activity;
  }, [data, timeframe]);

  const providers = useMemo<MergedProvider[]>(() => {
    const map = new Map<string, MergedProvider>();
    for (const q of data?.usage ?? []) {
      const id = (q.provider || "").trim().toLowerCase();
      if (!id) continue;
      map.set(id, { id, quota: q });
    }
    for (const p of activeWindow?.providers ?? []) {
      const id = (p.provider || "other").trim().toLowerCase();
      const prev = map.get(id);
      if (prev) {
        prev.activity = p;
      } else {
        map.set(id, { id, activity: p });
      }
    }
    return Array.from(map.values()).sort((a, b) => {
      const aWarn = a.quota?.warning ? 1 : 0;
      const bWarn = b.quota?.warning ? 1 : 0;
      if (aWarn !== bWarn) return bWarn - aWarn;
      const aQuota = a.quota?.window_5h || a.quota?.window_7d ? 1 : 0;
      const bQuota = b.quota?.window_5h || b.quota?.window_7d ? 1 : 0;
      if (aQuota !== bQuota) return bQuota - aQuota;
      const aTok = a.activity?.tokens ?? 0;
      const bTok = b.activity?.tokens ?? 0;
      if (aTok !== bTok) return bTok - aTok;
      const aTurns = a.activity?.turns ?? 0;
      const bTurns = b.activity?.turns ?? 0;
      if (aTurns !== bTurns) return bTurns - aTurns;
      return a.id.localeCompare(b.id);
    });
  }, [data, activeWindow]);

  const totalTokens = activeWindow?.tokens ?? 0;
  const totalCost = activeWindow?.cost_usd ?? 0;
  const totalTurns =
    activeWindow?.turns ??
    (activeWindow ? activeWindow.coding_runs + activeWindow.computer_sessions : 0);
  const runsCount = activeWindow?.coding_runs ?? 0;
  const chatsCount = activeWindow?.computer_sessions ?? 0;
  const remainingSummary = useMemo(
    () => computeRemainingSummary(data?.usage ?? []),
    [data],
  );

  return (
    <div className="usage-meter" aria-label="Provider usage limits">
      <div className="usage-head">
        <div className="usage-head-title">
          <span className="usage-pop-title">Usage &amp; Quotas</span>
        </div>
        <div className="usage-head-actions">
          <div className="usage-seg" role="tablist" aria-label="Usage timeframe">
            {TIMEFRAMES.map((tf) => (
              <button
                key={tf.id}
                type="button"
                role="tab"
                aria-selected={timeframe === tf.id}
                className={`usage-seg-btn ${timeframe === tf.id ? "is-on" : ""}`}
                onClick={() => setTimeframe(tf.id)}
              >
                {tf.label}
              </button>
            ))}
          </div>
          <Tip label="Refresh quotas" side="bottom">
            <button
              type="button"
              className="usage-refresh-btn"
              disabled={refreshing}
              onClick={() => load(true)}
              aria-label="Refresh provider quotas"
            >
              <RefreshCw size={13} className={refreshing ? "spin" : ""} aria-hidden />
            </button>
          </Tip>
        </div>
      </div>

      <div className="usage-kpi-row usage-kpi-row-4">
        <div className={`usage-kpi${remainingSummary.warn ? " is-low" : ""}`}>
          <span className="usage-kpi-label">Remaining</span>
          <span className="usage-kpi-val mono" data-testid="usage-kpi-remaining">
            {remainingSummary.value}
          </span>
          <span className="usage-kpi-sub mono">{remainingSummary.sub}</span>
        </div>
        <div className="usage-kpi">
          <span className="usage-kpi-label">Tokens</span>
          <span className="usage-kpi-val mono">
            {totalTokens > 0 ? formatTokens(totalTokens) : "—"}
          </span>
          <span className="usage-kpi-sub mono">
            {totalTokens > 0
              ? `${formatTokens(activeWindow?.input ?? 0)} in · ${formatTokens(activeWindow?.output ?? 0)} out`
              : "local runs"}
          </span>
        </div>
        <div className="usage-kpi">
          <span className="usage-kpi-label">Spend</span>
          <span className="usage-kpi-val mono">{formatUsd(totalCost)}</span>
          <span className="usage-kpi-sub">
            {timeframe === "all" ? "recorded" : `last ${timeframe}`}
          </span>
        </div>
        <div className="usage-kpi">
          <span className="usage-kpi-label">Turns</span>
          <span className="usage-kpi-val mono">{totalTurns}</span>
          <span className="usage-kpi-sub">
            {runsCount}r · {chatsCount}c
          </span>
        </div>
      </div>

      <div className="usage-body">
        {providers.length === 0 ? (
          <div className="usage-empty-state">
            <p className="usage-empty-title">No provider usage yet</p>
            <p className="usage-empty-sub">
              Run any bot chat or coding task, or click Refresh to probe signed-in Claude, Codex, and OpenRouter quotas.
            </p>
          </div>
        ) : (
          providers.map(({ id, quota, activity }) => {
            const label = providerName(id, id);
            const topModelRaw = compactModel(activity?.top_model);
            const aliasRule = topModelRaw
              ? pricingRules.find((r) => {
                  const pat = r.model_pattern.replace(/\*/g, "");
                  return pat && (activity?.top_model?.includes(pat) || topModelRaw.includes(pat));
                })
              : undefined;
            const topModel = aliasRule?.alias || topModelRaw;
            const lastUsed = formatRelativeAgo(activity?.last_used_at);
            const hasBars = Boolean(quota?.window_5h || quota?.window_7d);
            const balanceText = formatRemainingBalance(quota);
            const isOpenRouter = id === "openrouter" || quota?.source === "openrouter-api";
            const isQuotaProbeable = id === "claude" || id === "codex" || isOpenRouter;
            const planTag = quota?.plan || (isOpenRouter ? "API" : null);
            const showFallbackNote =
              Boolean(quota?.note) &&
              quota?.note !== balanceText &&
              !(
                activity &&
                activity.turns > 0 &&
                quota?.note?.toLowerCase().includes("signed in")
              );

            return (
              <div key={id} className={`usage-card ${quota?.warning ? "warn" : ""}`}>
                <div className="usage-card-top">
                  <div className="usage-card-id">
                    <ProviderLogo id={id} size={15} />
                    <span className="usage-card-name">{label}</span>
                    {planTag && <span className="usage-card-pill">{planTag}</span>}
                  </div>
                  {topModel ? (
                    <span className="usage-card-model mono clip" title={activity?.top_model ?? undefined}>
                      {topModel}
                    </span>
                  ) : lastUsed ? (
                    <span className="usage-card-ago">{lastUsed}</span>
                  ) : null}
                </div>

                {hasBars && (
                  <div className="usage-card-bars">
                    <UsageWindow label="5-hour window" win={quota?.window_5h} />
                    <UsageWindow
                      label={isOpenRouter ? "Credit limit" : "7-day window"}
                      win={quota?.window_7d}
                    />
                  </div>
                )}

                {balanceText ? (
                  <div className="usage-remaining-row mono" data-testid="usage-remaining-balance">
                    <span className="usage-remaining-val">{balanceText}</span>
                  </div>
                ) : !hasBars ? (
                  <div className="usage-remaining-row">
                    <span className="usage-remaining-muted">
                      {isQuotaProbeable
                        ? refreshing
                          ? "Checking remaining quota…"
                          : "Remaining quota not polled yet"
                        : "Provider CLI does not report limit %"}
                    </span>
                    {isQuotaProbeable && (
                      <button
                        type="button"
                        className="usage-check-btn"
                        disabled={refreshing}
                        onClick={() => load(true)}
                      >
                        Check limit
                      </button>
                    )}
                  </div>
                ) : null}

                {activity && (activity.turns > 0 || activity.tokens > 0 || activity.cost_usd > 0) && (
                  <div className="usage-card-metrics mono">
                    <span>
                      {activity.turns} {activity.turns === 1 ? "turn" : "turns"}
                    </span>
                    {activity.tokens > 0 && <span>· {formatTokens(activity.tokens)} tok</span>}
                    {activity.cost_usd > 0 && <span>· {formatUsd(activity.cost_usd)}</span>}
                    {lastUsed && topModel && <span className="usage-card-ago">· {lastUsed}</span>}
                  </div>
                )}

                {showFallbackNote && quota?.note && (
                  <p className="usage-card-note">{quota.note}</p>
                )}
              </div>
            );
          })
        )}
      </div>

      <div className="usage-foot">
        <span className="usage-foot-label">Auto-poll OAuth quotas</span>
        <Switch
          on={Boolean(data?.oauth_polling)}
          label="Auto-poll OAuth usage quotas"
          onChange={(on) => {
            void api.setUsagePolling(on).then(() => load(on), () => {});
          }}
        />
      </div>
    </div>
  );
});
