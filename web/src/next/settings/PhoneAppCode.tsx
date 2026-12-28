import { useEffect, useState } from "react";
import { api, type ConnectRoute, type ConnectView } from "../../api";
import { QrCode } from "../../components/QrCode";
import { store } from "../store/clientStore";
import { CopyAction, SectionError, SettingSubsection } from "./sectionShared";

/** Same Wi-Fi first: the app is 50 MB, and nothing else has to be set up on the phone. */
const REACH: ConnectRoute["kind"][] = ["local-network", "network", "public", "tailscale"];

/** The address the phone's browser opens. The one-time code stays behind the `#` and is never sent. */
export function installLink(links: ConnectRoute[], code: string): ConnectRoute | null {
  const way = REACH.map((kind) => links.find((l) => l.kind === kind)).find(Boolean);
  if (!way) return null;
  return { ...way, url: `${new URL(way.url).origin}/get#code=${encodeURIComponent(code)}` };
}

/** One code for a phone without the app: its camera opens this computer, which hands out the app and then connects it. */
export function PhoneAppCode({ view, busy, onLan }: { view: ConnectView | null; busy: boolean; onLan: () => void }) {
  const [app, setApp] = useState<{ version: string; size: number } | null>(null);
  const [made, setMade] = useState<{ way: ConnectRoute; ends: number } | null>(null);
  const [making, setMaking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [over, setOver] = useState(false);

  // Once per open section.
  useEffect(() => {
    let here = true;
    void api.phoneApp().then((a) => here && setApp(a)).catch(() => {});
    return () => { here = false; };
  }, []);

  useEffect(() => {
    if (!made) return;
    setOver(false);
    const timer = window.setTimeout(() => setOver(true), Math.max(0, made.ends - Date.now()));
    return () => window.clearTimeout(timer);
  }, [made]);

  if (!app || !view) return null;
  const reachable = view.routes.some((r) => REACH.includes(r.kind));

  const show = async () => {
    setMaking(true);
    setError(null);
    try {
      const offer = await api.createPairing({ label: "", kind: "phone" });
      const way = installLink(offer.links, offer.code);
      if (way) setMade({ way, ends: Date.parse(offer.expires_at) });
      else setError("A phone can’t reach this computer yet. Turn on the local network first.");
    } catch {
      setError("Couldn’t create the code. Try again.");
    } finally {
      setMaking(false);
    }
  };

  return (
    <SettingSubsection
      title="Get the Android app"
      description="Scan one code with the phone’s camera. It installs the app from this computer, then connects it."
      actions={
        reachable ? (
          <button type="button" className={made ? "tm-btn-text" : "tm-btn-accent"} disabled={making} onClick={() => void show()} data-testid="get-app-btn">
            {making ? "Creating…" : made ? "New code" : "Show code"}
          </button>
        ) : (
          <button type="button" className="tm-btn-accent" disabled={busy} onClick={onLan} data-testid="get-app-lan">
            {busy ? "Turning on…" : "Use local network"}
          </button>
        )
      }
    >
      {error && <SectionError message={error} />}
      {!reachable && <p className="tm-setting-desc">Only this computer can open its address now. A phone needs the local network to fetch the app.</p>}
      {reachable && made && (
        <div className="tm-pair-offer" data-testid="get-app">
          <div className={`tm-pair-qr ${over ? "is-over" : ""}`}>
            <QrCode value={made.way.url} size={208} label="QR code to install the Taskmaster app" />
          </div>
          <div className="tm-pair-side">
            <ol className="tm-get-steps">
              <li>{made.way.kind === "tailscale" ? "Turn on Tailscale on the phone" : made.way.kind === "public" ? "Any network will do" : "Put the phone on the same Wi-Fi"}, then scan this with its camera.</li>
              <li>Tap <b>Install the app</b>. Android asks once if the browser may install apps.</li>
              <li>Go back to the page and tap <b>Connect to this computer</b>.</li>
            </ol>
            <div className="tm-settings-cmd-line">
              <code className="tm-settings-code" data-testid="get-app-url">{made.way.url}</code>
              <CopyAction text={made.way.url} label="Copy link" onCopied={() => store.pushNotice("Install link copied.")} testId="get-app-copy" />
            </div>
            <p className="tm-setting-desc tm-tabular" role="status">
              {over ? "The connect code has ended. Make a new one." : `Version ${app.version} · ${Math.ceil(app.size / 1e6)} MB · connects one phone, within ten minutes`}
            </p>
          </div>
        </div>
      )}
    </SettingSubsection>
  );
}
