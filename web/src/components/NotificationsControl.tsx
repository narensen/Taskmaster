import { useCallback, useEffect, useRef, useState } from "react";
import { Bell, CheckCheck, Settings, Trash2 } from "lucide-react";
import { api, type InboxNotification } from "../api";
import { navigate } from "../router";
import { Tip } from "./Tip";

function relativeAgo(iso: string): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return "";
  const sec = Math.max(0, Math.round((Date.now() - ts) / 1000));
  if (sec < 60) return `${sec}s ago`;
  if (sec < 3600) return `${Math.floor(sec / 60)}m ago`;
  if (sec < 86_400) return `${Math.floor(sec / 3600)}h ago`;
  return new Date(ts).toLocaleDateString();
}

export function NotificationsButton() {
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<InboxNotification[]>([]);
  const [unread, setUnread] = useState(0);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ right: number; top: number } | null>(null);

  const load = useCallback(() => {
    if (document.visibilityState !== "visible") return;
    api
      .notificationsFeed()
      .then((res) => {
        setItems(res.items ?? []);
        setUnread(res.unread ?? 0);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    const initial = window.setTimeout(load, 0);
    const interval = window.setInterval(load, 15_000);
    return () => {
      window.clearTimeout(initial);
      window.clearInterval(interval);
    };
  }, [load]);

  useEffect(() => {
    if (!open) return;
    load();
    const position = () => {
      const rect = btn.current?.getBoundingClientRect();
      if (!rect) return;
      setPlace({
        right: Math.max(8, window.innerWidth - rect.right),
        top: Math.max(8, rect.bottom + 8),
      });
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
  }, [open, load]);

  const onItemClick = (item: InboxNotification) => {
    if (!item.id.startsWith("live-handoff-")) {
      void api.markNotificationsRead(item.id).then((res) => {
        setItems(res.items ?? []);
        setUnread(res.unread ?? 0);
      }, () => {});
    }
    setOpen(false);
    if (item.route) navigate(item.route);
  };

  return (
    <div className="notify-anchor">
      {open && place && (
        <div
          ref={pop}
          className="usage-pop notify-pop"
          role="dialog"
          aria-label="Notifications"
          style={place}
        >
          <div className="usage-head">
            <span className="usage-pop-title">Notifications</span>
            <div className="row gap small">
              {unread > 0 && (
                <button
                  type="button"
                  className="ghost small usage-refresh"
                  onClick={() =>
                    void api.markNotificationsRead().then((res) => {
                      setItems(res.items ?? []);
                      setUnread(res.unread ?? 0);
                    }, () => {})
                  }
                  title="Mark all read"
                >
                  <CheckCheck size={12} aria-hidden />
                  <span>Read all</span>
                </button>
              )}
              {items.length > 0 && (
                <button
                  type="button"
                  className="ghost small usage-refresh"
                  onClick={() =>
                    void api.clearNotificationsFeed().then((res) => {
                      setItems(res.items ?? []);
                      setUnread(res.unread ?? 0);
                    }, () => {})
                  }
                  title="Clear notifications"
                  aria-label="Clear notifications"
                >
                  <Trash2 size={12} aria-hidden />
                </button>
              )}
              <button
                type="button"
                className="ghost small usage-refresh"
                onClick={() => {
                  setOpen(false);
                  navigate("/settings?tab=alerts");
                }}
                title="Notification settings"
                aria-label="Notification settings"
              >
                <Settings size={12} aria-hidden />
              </button>
            </div>
          </div>

          {items.length === 0 ? (
            <p className="usage-empty">
              No notifications yet. Finished routines, approvals needed, rate limits, and completed runs appear here.
            </p>
          ) : (
            <div className="notify-list">
              {items.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`notify-item ${item.read ? "" : "unread"}`}
                  onClick={() => onItemClick(item)}
                >
                  <div className="row between gap small">
                    <strong className="clip">{item.title}</strong>
                    <span className="small muted mono">{relativeAgo(item.created_at)}</span>
                  </div>
                  {item.detail && <div className="small muted notify-detail">{item.detail}</div>}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      <Tip label="Notifications" side="bottom">
        <button
          ref={btn}
          type="button"
          className={`tb-btn tb-usage-btn ${open ? "on" : ""}`}
          aria-label="Notifications"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          <Bell size={14} strokeWidth={1.65} aria-hidden />
          <span>Notifications</span>
          {unread > 0 && <span className="notify-badge mono">{unread > 99 ? "99+" : unread}</span>}
        </button>
      </Tip>
    </div>
  );
}
