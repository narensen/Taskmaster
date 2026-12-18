import { useCallback, useEffect, useRef, useState } from "react";
import { Camera, ExternalLink, Home, Play, RefreshCw, RotateCcw, Send, Smartphone, Square } from "lucide-react";
import { api, type SimulatorListPayload } from "../api";
import { toast } from "../overlay";

export function DevicePanel() {
  const [data, setData] = useState<SimulatorListPayload | null>(null);
  const [selectedId, setSelectedId] = useState<string>("");
  const [platform, setPlatform] = useState<"android" | "ios">("android");
  const [screen, setScreen] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(false);
  const [typeText, setTypeText] = useState("");
  const [openUrl, setOpenUrl] = useState("");
  const imgRef = useRef<HTMLImageElement | null>(null);
  const snapInFlight = useRef(false);

  const refresh = useCallback(async () => {
    try {
      const res = await api.simulators();
      setData(res);
      if (!selectedId && res.devices.length > 0) {
        const first = res.devices[0]!;
        setSelectedId(first.id);
        setPlatform(first.platform === "ios" ? "ios" : "android");
      }
    } catch {
      setData({ devices: [], available: [] });
    }
  }, [selectedId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const snap = useCallback(async () => {
    if (snapInFlight.current) return;
    snapInFlight.current = true;
    setBusy(true);
    try {
      const res = await api.simulatorScreenshot({ platform, device_id: selectedId || undefined });
      if (res.data_url) setScreen(res.data_url);
    } catch (e) {
      toast("Screenshot failed", e instanceof Error ? e.message : String(e));
    } finally {
      snapInFlight.current = false;
      setBusy(false);
    }
  }, [platform, selectedId]);

  useEffect(() => {
    if (!autoRefresh || !data?.devices.length) return;
    const t = window.setInterval(() => {
      if (document.visibilityState === "visible") void snap();
    }, 2000);
    return () => window.clearInterval(t);
  }, [autoRefresh, data?.devices.length, snap]);

  const handleImageClick = async (e: React.MouseEvent<HTMLImageElement>) => {
    const img = imgRef.current;
    if (!img || !img.naturalWidth || !img.naturalHeight) return;
    const rect = img.getBoundingClientRect();
    const x = Math.round(((e.clientX - rect.left) / rect.width) * img.naturalWidth);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * img.naturalHeight);
    try {
      await api.simulatorAct({ action: "tap", device_id: selectedId || undefined, x, y });
      window.setTimeout(() => void snap(), 350);
    } catch (err) {
      toast("Tap failed", err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="device-panel" data-testid="device-panel">
      <div className="row between gap wrap">
        <div className="row gap">
          <Smartphone size={14} aria-hidden />
          <strong className="small">Mobile Simulators &amp; Devices</strong>
          <span className="muted small mono">{data?.devices.length ?? 0} connected</span>
        </div>
        <div className="row gap wrap">
          <button type="button" className="ghost small" onClick={() => void refresh()}>
            <RefreshCw size={12} aria-hidden /> Refresh
          </button>
          <button type="button" className="ghost small" disabled={busy || !data?.devices.length} onClick={() => void snap()}>
            <Camera size={12} aria-hidden /> Capture
          </button>
          <label className="small muted row" style={{ gap: 4 }}>
            <input type="checkbox" checked={autoRefresh} onChange={(e) => setAutoRefresh(e.target.checked)} />
            Live stream
          </label>
        </div>
      </div>

      {data && data.devices.length > 0 && (
        <div className="row gap wrap" style={{ marginTop: 8 }}>
          <select
            aria-label="Active mobile device"
            value={selectedId}
            onChange={(e) => {
              const id = e.target.value;
              setSelectedId(id);
              const dev = data.devices.find((d) => d.id === id);
              if (dev) setPlatform(dev.platform === "ios" ? "ios" : "android");
            }}
          >
            {data.devices.map((d) => (
              <option key={d.id} value={d.id}>
                [{d.platform}] {d.id}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="ghost small"
            onClick={() =>
              void api
                .simulatorAct({ action: "key", device_id: selectedId || undefined, key: "KEYCODE_BACK" })
                .then(() => setTimeout(() => void snap(), 300))
                .catch((e) => toast("Key failed", String(e)))
            }
          >
            <RotateCcw size={12} aria-hidden /> Back
          </button>
          <button
            type="button"
            className="ghost small"
            onClick={() =>
              void api
                .simulatorAct({ action: "key", device_id: selectedId || undefined, key: "KEYCODE_HOME" })
                .then(() => setTimeout(() => void snap(), 300))
                .catch((e) => toast("Key failed", String(e)))
            }
          >
            <Home size={12} aria-hidden /> Home
          </button>
          <button
            type="button"
            className="ghost small"
            onClick={() =>
              void api
                .simulatorClose({ platform, device_id: selectedId || undefined })
                .then(() => {
                  toast("Stopped device");
                  void refresh();
                })
                .catch((e) => toast("Stop failed", String(e)))
            }
          >
            <Square size={12} aria-hidden /> Stop
          </button>
        </div>
      )}

      {data && data.available.length > 0 && (
        <div className="row gap wrap" style={{ marginTop: 8 }}>
          <span className="small muted">Boot emulator:</span>
          {data.available.map((av) => (
            <button
              key={av.name}
              type="button"
              className="chip small"
              onClick={() =>
                void api
                  .simulatorOpen({ platform: av.platform, target: av.name })
                  .then(() => {
                    toast("Booting emulator", av.name);
                    setTimeout(() => void refresh(), 2500);
                  })
                  .catch((e) => toast("Boot failed", String(e)))
              }
            >
              <Play size={11} aria-hidden /> {av.name}
            </button>
          ))}
        </div>
      )}

      {data && data.devices.length === 0 && (
        <p className="small muted" style={{ marginTop: 8 }}>
          No running Android (`adb`) or iOS (`simctl`) devices found. Connect a device or boot an AVD above.
        </p>
      )}

      {data && data.devices.length > 0 && (
        <>
          <form
            className="row gap"
            style={{ marginTop: 8 }}
            onSubmit={(e) => {
              e.preventDefault();
              if (!typeText.trim()) return;
              void api
                .simulatorAct({ action: "type", device_id: selectedId || undefined, text: typeText })
                .then(() => {
                  setTypeText("");
                  setTimeout(() => void snap(), 300);
                })
                .catch((err) => toast("Type failed", String(err)));
            }}
          >
            <input
              value={typeText}
              onChange={(e) => setTypeText(e.target.value)}
              placeholder="Send text to device…"
              aria-label="Send text to device"
              style={{ flex: 1 }}
            />
            <button type="submit" className="small" disabled={!typeText.trim()}>
              <Send size={12} aria-hidden /> Type
            </button>
          </form>

          <form
            className="row gap"
            style={{ marginTop: 6 }}
            onSubmit={(e) => {
              e.preventDefault();
              if (!openUrl.trim()) return;
              void api
                .simulatorAct({ action: "open_url", device_id: selectedId || undefined, url: openUrl.trim() })
                .then(() => {
                  setOpenUrl("");
                  setTimeout(() => void snap(), 500);
                })
                .catch((err) => toast("Open URL failed", String(err)));
            }}
          >
            <input
              value={openUrl}
              onChange={(e) => setOpenUrl(e.target.value)}
              placeholder="Open URL on device (http://…)"
              aria-label="Open URL on device"
              style={{ flex: 1 }}
            />
            <button type="submit" className="small" disabled={!openUrl.trim()}>
              <ExternalLink size={12} aria-hidden /> Open URL
            </button>
          </form>
        </>
      )}

      {screen && (
        <div className="device-screen-stage" style={{ marginTop: 10 }}>
          <img
            ref={imgRef}
            src={screen}
            alt="Device screen (click to tap)"
            title="Click anywhere on screenshot to tap device at that position"
            onClick={(e) => void handleImageClick(e)}
          />
        </div>
      )}
    </div>
  );
}
