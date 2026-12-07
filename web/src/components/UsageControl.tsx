import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Gauge, RefreshCw } from "lucide-react";
import {
  api,
  type ProviderUsageEntry,
  type ProviderUsageSnapshot,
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

function UsageWindow({
  label,
  win,
}: {
  label: string;
  win?: { pct: number; resets_at?: string };
}) {
  if (!win) return null;
  const pct = Math.max(0, Math.min(100, win.pct));
  const reset = formatReset(win.resets_at);
  return (
    <div className="usage-window">
      <div className="usage-window-top">
        <span>{label}</span>
        <span className="mono">
          {Math.round(pct)}%
          {reset ? <span className="usage-window-reset"> · {reset}</span> : null}
        </span>
      </div>
      <div
        className="usage-bar"
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(pct)}
      >
        <span style={{ width: `${pct}%` }} />
      </div>
    </div>
  );
}

interface MergedProvider {
  id: string;
  quota?: ProviderUsageEntry;
  activity?: UsageProviderActivity;
}

export const UsageMeter = memo(function UsageMeter({ signedIn }: { signedIn: boolean }) {
  const [data, setData] = useState<ProviderUsageSnapshot | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [timeframe, setTimeframe] = useState<Timeframe>("7d");
  const autoAdjustedRef = useRef(false);

  const load = useCallback(
    (refresh = false) => {
      if (!signedIn) return;
      if (refresh) setRefreshing(true);
      const req = refresh ? api.refreshProviderUsage() : api.providerUsage();
      req
        .then((res) => {
          setData(res);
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
        })
        .catch(() => {})
        .finally(() => {
          if (refresh) setRefreshing(false);
        });
    },
    [signedIn],
  );

  useEffect(() => {
    if (!signedIn) return;
    let alive = true;
    const poll = () => {
      if (document.visibilityState !== "visible") return;
      api
        .providerUsage()
        .then((res) => {
          if (!alive) return;
          setData(res);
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
        })
        .catch(() => {});
    };
    const initial = window.setTimeout(poll, 0);
    const interval = window.setInterval(poll, 30_000);
    return () => {
      alive = false;
      window.clearTimeout(initial);
      window.clearInterval(interval);
    };
  }, [signedIn]);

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

      <div className="usage-kpi-row">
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
            const topModel = compactModel(activity?.top_model);
            const lastUsed = formatRelativeAgo(activity?.last_used_at);
            const hasBars = Boolean(quota?.window_5h || quota?.window_7d);
            const isOpenRouter = id === "openrouter" || quota?.source === "openrouter-api";
            const planTag = quota?.plan || (isOpenRouter ? "API" : null);
            const showFallbackNote =
              Boolean(quota?.note) &&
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

export function UsageButton({
  placement = "bottom",
  showLabel = false,
}: {
  placement?: "top" | "bottom";
  showLabel?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{
    left?: number;
    right?: number;
    top?: number;
    bottom?: number;
  } | null>(null);

  useEffect(() => {
    if (!open) return;
    const position = () => {
      const rect = btn.current?.getBoundingClientRect();
      if (!rect) return;
      if (placement === "top") {
        setPlace({
          right: Math.max(8, window.innerWidth - rect.right),
          top: Math.max(8, rect.bottom + 8),
        });
      } else {
        setPlace({
          left: Math.max(8, rect.left),
          bottom: Math.max(8, window.innerHeight - rect.top + 8),
        });
      }
    };
    position();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    const onPointer = (e: MouseEvent) => {
      const target = e.target;
      if (!(target instanceof Node)) return;
      if (btn.current?.contains(target) || pop.current?.contains(target)) return;
      setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("mousedown", onPointer);
    window.addEventListener("resize", position);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("mousedown", onPointer);
      window.removeEventListener("resize", position);
    };
  }, [open, placement]);

  return (
    <div className="usage-anchor">
      {open && place && (
        <div
          ref={pop}
          className="usage-pop"
          role="dialog"
          aria-label="Provider usage limits"
          style={place}
        >
          <UsageMeter signedIn />
        </div>
      )}
      <Tip label="Provider usage" side={placement === "top" ? "bottom" : "top"}>
        <button
          ref={btn}
          type="button"
          className={`${showLabel ? "tb-btn tb-usage-btn" : "side-foot-ico-btn"} ${open ? "on" : ""}`}
          aria-label="Provider usage"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          <Gauge size={14} strokeWidth={1.65} aria-hidden />
          {showLabel && <span>Usage</span>}
        </button>
      </Tip>
    </div>
  );
}
