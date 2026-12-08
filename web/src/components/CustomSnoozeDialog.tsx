import { useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { Clock, X } from "lucide-react";

export function CustomSnoozeDialog({
  open,
  runId,
  currentUntil,
  onClose,
  onSnooze,
  onUnsnooze,
}: {
  open: boolean;
  runId: string;
  currentUntil?: string | null;
  onClose: () => void;
  onSnooze: (opts: { snooze_seconds?: number; snoozed_until?: string }) => Promise<void> | void;
  onUnsnooze: () => Promise<void> | void;
}) {
  const defaultLocal = () => {
    const d = new Date(Date.now() + 3 * 3600 * 1000);
    const pad = (n: number) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  };
  const [customAt, setCustomAt] = useState(defaultLocal);
  const [busy, setBusy] = useState(false);

  const presets: { label: string; seconds: number }[] = [
    { label: "In 1 hour", seconds: 3600 },
    { label: "In 3 hours", seconds: 3 * 3600 },
    { label: "Tomorrow 9 AM", seconds: Math.max(3600, Math.round((tomorrowAt(9) - Date.now()) / 1000)) },
    { label: "Next week (7d)", seconds: 7 * 86_400 },
  ];

  const applyPreset = async (seconds: number) => {
    setBusy(true);
    try {
      await onSnooze({ snooze_seconds: seconds });
      onClose();
    } finally {
      setBusy(false);
    }
  };

  const applyCustom = async () => {
    const parsed = new Date(customAt);
    if (Number.isNaN(parsed.getTime()) || parsed.getTime() <= Date.now()) return;
    setBusy(true);
    try {
      await onSnooze({ snoozed_until: parsed.toISOString() });
      onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog.Root open={open} onOpenChange={(next) => !next && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="modal-backdrop" />
        <Dialog.Content className="modal-card snooze-dialog" aria-describedby={undefined}>
          <div className="modal-head">
            <Dialog.Title className="row" style={{ gap: 8, margin: 0, fontSize: "14px", fontWeight: 600 }}>
              <Clock size={14} aria-hidden />
              <span>Snooze {runId}</span>
            </Dialog.Title>
            <Dialog.Close asChild>
              <button type="button" className="icon" aria-label="Close">
                <X size={14} />
              </button>
            </Dialog.Close>
          </div>
          {currentUntil && (
            <div className="small muted" style={{ marginBottom: 10 }}>
              Currently snoozed until <span className="mono">{new Date(currentUntil).toLocaleString()}</span>
            </div>
          )}
          <div className="snooze-presets">
            {presets.map((p) => (
              <button
                key={p.label}
                type="button"
                className="chip"
                disabled={busy}
                onClick={() => void applyPreset(p.seconds)}
              >
                {p.label}
              </button>
            ))}
          </div>
          <div className="row" style={{ gap: 8, marginTop: 12 }}>
            <input
              type="datetime-local"
              value={customAt}
              onChange={(e) => setCustomAt(e.target.value)}
              aria-label="Custom wake date and time"
              style={{ flex: 1 }}
            />
            <button type="button" className="btn" disabled={busy} onClick={() => void applyCustom()}>
              Snooze
            </button>
          </div>
          {currentUntil && (
            <div className="row" style={{ justifyContent: "flex-end", marginTop: 12 }}>
              <button
                type="button"
                className="btn ghost"
                disabled={busy}
                onClick={() => {
                  void onUnsnooze();
                  onClose();
                }}
              >
                Wake now
              </button>
            </div>
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function tomorrowAt(hour: number): number {
  const d = new Date();
  d.setDate(d.getDate() + 1);
  d.setHours(hour, 0, 0, 0);
  return d.getTime();
}
