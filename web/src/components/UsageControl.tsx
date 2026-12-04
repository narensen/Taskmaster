import { memo, useCallback, useEffect, useRef, useState } from "react";
import { Gauge, RefreshCw } from "lucide-react";
import { api, type ProviderUsageSnapshot } from "../api";
import { Switch } from "../ui";
import { Tip } from "./Tip";

function formatReset(raw?: string): string | null {
  if (!raw) return null;
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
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

function UsageWindow({ label, win }: { label: string; win?: { pct: number; resets_at?: string } }) {
  if (!win) return null;
  const pct = Math.max(0, Math.min(100, win.pct));
  const reset = formatReset(win.resets_at);
  return (
    <div className="usage-window">
      <div className="usage-window-top">
        <span>{label}</span>
        <span className="mono">{Math.round(pct)}% used</span>
      </div>
      <div className="usage-bar" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(pct)}>
        <span style={{ width: `${pct}%` }} />
      </div>
      {reset && <p className="usage-reset">Resets {reset}</p>}
    </div>
  );
}

export const UsageMeter = memo(function UsageMeter({ signedIn }: { signedIn: boolean }) {
  const [data, setData] = useState<ProviderUsageSnapshot | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const load = useCallback((refresh = false) => {
    if (!signedIn) return;
    if (refresh) setRefreshing(true);
    const req = refresh ? api.refreshProviderUsage() : api.providerUsage();
    req
      .then((res) => setData(res))
      .catch(() => {})
      .finally(() => {
        if (refresh) setRefreshing(false);
      });
  }, [signedIn]);

  useEffect(() => {
    if (!signedIn) return;
    let alive = true;
    const poll = () => {
      if (document.visibilityState !== "visible") return;
      api
        .providerUsage()
        .then((res) => {
          if (alive) setData(res);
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

  const items = data?.usage ?? [];
  const activity = data?.activity;

  return (
    <div className="usage-meter" aria-label="Provider usage limits">
      <div className="usage-head">
        <span className="usage-pop-title">Usage & limits</span>
        <button
          type="button"
          className="ghost small usage-refresh"
          disabled={refreshing}
          onClick={() => load(true)}
          title="Probe local provider CLIs and OAuth quotas now"
        >
          <RefreshCw size={12} className={refreshing ? "spin" : ""} aria-hidden />
          <span>{refreshing ? "Checking…" : "Refresh"}</span>
        </button>
      </div>

      {!items.length ? (
        <p className="usage-empty">
          No 5h/7d rate-limit windows reported yet. Click Refresh to check installed Claude/Codex OAuth quotas or run any provider task.
        </p>
      ) : (
        items.map((u) => (
          <div key={u.provider} className={`usage-provider ${u.warning ? "warn" : ""}`}>
            <div className="row between gap small">
              <span className="usage-name">{u.provider}</span>
              <span className="small muted mono">
                {[u.plan, u.source].filter(Boolean).join(" · ")}
              </span>
            </div>
            <UsageWindow label="5-hour limit" win={u.window_5h} />
            <UsageWindow label="7-day limit" win={u.window_7d} />
            {u.note && <p className="usage-reset">{u.note}</p>}
          </div>
        ))
      )}

      {activity && (activity.tokens > 0 || activity.coding_runs > 0 || activity.computer_sessions > 0) && (
        <div className="usage-summary">
          <div className="usage-summary-head row between small">
            <span>Workspace tokens</span>
            <span className="mono">
              {formatTokens(activity.tokens)} · {formatUsd(activity.cost_usd)}
            </span>
          </div>
          <div className="usage-summary-meta small muted mono">
            in {formatTokens(activity.input)} · out {formatTokens(activity.output)}
            {activity.cache_read > 0 ? ` · cache ${formatTokens(activity.cache_read)}` : ""}
          </div>
          <div className="usage-summary-meta small muted">
            {activity.coding_runs} coding runs · {activity.computer_sessions} computer sessions
          </div>
          {activity.providers.length > 0 && (
            <div className="usage-summary-providers">
              {activity.providers.map((p) => (
                <div key={p.provider} className="usage-summary-row small mono">
                  <span className="usage-name">{p.provider || "other"}</span>
                  <span className="muted">
                    {formatTokens(p.tokens)} ({formatUsd(p.cost_usd)})
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="usage-foot row between gap small">
        <span className="muted">Auto-poll OAuth quotas</span>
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

export function UsageButton({ placement = "bottom", showLabel = false }: { placement?: "top" | "bottom"; showLabel?: boolean }) {
  const [open, setOpen] = useState(false);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left?: number; right?: number; top?: number; bottom?: number } | null>(null);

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
