import { Suspense, lazy, useEffect, useRef, useState } from "react";
import { Gauge } from "lucide-react";
import { Tip } from "./Tip";

const UsageMeterLazy = lazy(() => import("./UsagePopover").then((m) => ({ default: m.UsageMeter })));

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
          <Suspense fallback={<div className="usage-meter"><div className="usage-head"><span className="usage-pop-title">Usage &amp; Quotas</span></div><div className="usage-empty-state"><p className="usage-empty-sub">Loading quotas…</p></div></div>}>
            <UsageMeterLazy signedIn />
          </Suspense>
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
