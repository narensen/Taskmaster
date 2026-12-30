import { memo, useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import { Laptop, Monitor, RefreshCw, Server, Smartphone } from "lucide-react";
import {
  api,
  type ConnectRoute,
  type ConnectView,
  type Device,
  type DeviceKind,
  type PairingOffer,
} from "../../api";
import { QrCode } from "../../components/QrCode";
import { ago } from "../../format";
import { store } from "../store/clientStore";
import { PhoneAppCode } from "./PhoneAppCode";
import {
  CopyAction,
  InlineConfirm,
  SectionEmpty,
  SectionError,
  SectionLoading,
  SettingSubsection,
  SettingSwitch,
  listOf,
} from "./sectionShared";

const ROUTE_LABEL: Record<ConnectRoute["kind"], string> = {
  "this-computer": "This computer",
  "local-network": "Local network",
  tailscale: "Tailscale",
  public: "Public web",
  network: "Network",
  anywhere: "Any network",
};

const KIND_LABEL: Record<DeviceKind, string> = {
  phone: "Phone",
  browser: "Browser",
  desktop: "Desktop app",
  machine: "Another computer",
  agent: "External tool",
};

function DeviceIcon({ kind }: { kind: DeviceKind | string }) {
  const props = { size: 15, strokeWidth: 1.7, "aria-hidden": true } as const;
  if (kind === "phone") return <Smartphone {...props} />;
  if (kind === "desktop") return <Monitor {...props} />;
  if (kind === "machine") return <Server {...props} />;
  return <Laptop {...props} />;
}

function PairedDeviceRow({
  device,
  onChanged,
}: {
  device: Device;
  onChanged: () => Promise<void>;
}) {
  const [editing, setEditing] = useState(false);
  const [nameDraft, setNameDraft] = useState(device.label);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [busy, setBusy] = useState<"rename" | "remove" | null>(null);
  const [rowError, setRowError] = useState<string | null>(null);

  useEffect(() => {
    setNameDraft(device.label);
  }, [device.label]);

  const saveRename = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = nameDraft.trim();
    if (!trimmed || trimmed === device.label) {
      setEditing(false);
      return;
    }
    setBusy("rename");
    setRowError(null);
    try {
      await api.renameDevice(device.id, trimmed);
      setEditing(false);
      await onChanged();
      store.pushNotice(`Renamed to ${trimmed}.`);
    } catch {
      setRowError("Couldn’t rename this device. Try again.");
    } finally {
      setBusy(null);
    }
  };

  const removeDevice = async () => {
    setBusy("remove");
    setRowError(null);
    try {
      await api.revokeDevice(device.id);
      setConfirmRemove(false);
      await onChanged();
      store.pushNotice(`${device.label} removed.`);
    } catch {
      setRowError("Couldn’t remove this device. Try again.");
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="tm-setting-row-block" data-testid={`device-row-${device.id}`}>
      <div className="tm-setting-row-top">
        <div className="tm-setting-copy">
          {editing ? (
            <form className="tm-settings-form-row" onSubmit={(e) => void saveRename(e)}>
              <label className="tm-settings-field" htmlFor={`device-rename-${device.id}`}>
                <span>Device name</span>
                <input
                  id={`device-rename-${device.id}`}
                  className="tm-input"
                  value={nameDraft}
                  maxLength={60}
                  onChange={(e) => setNameDraft(e.target.value)}
                  disabled={busy !== null}
                />
              </label>
              <button type="submit" className="tm-btn-accent" disabled={busy !== null || !nameDraft.trim()}>
                {busy === "rename" ? "Saving…" : "Save"}
              </button>
              <button
                type="button"
                className="tm-btn-text"
                disabled={busy !== null}
                onClick={() => {
                  setNameDraft(device.label);
                  setEditing(false);
                }}
              >
                Cancel
              </button>
            </form>
          ) : (
            <>
              <div className="tm-setting-label">
                <DeviceIcon kind={device.kind} />
                <span>{device.label}</span>
                {device.current && <span className="tm-setting-status">· This device</span>}
              </div>
              <p className="tm-setting-desc">
                {KIND_LABEL[device.kind] ?? device.kind}
                {device.created ? ` · paired ${ago(device.created)}` : ""}
                {device.last_seen ? ` · last seen ${ago(device.last_seen)}` : ""}
              </p>
            </>
          )}
        </div>

        {!editing && (
          <div className="tm-setting-actions">
            <button
              type="button"
              className="tm-btn-text"
              disabled={busy !== null}
              onClick={() => setEditing(true)}
            >
              Rename
            </button>
            <button
              type="button"
              className="tm-btn-text is-danger"
              disabled={busy !== null}
              onClick={() => setConfirmRemove(true)}
              data-testid={`device-remove-${device.id}`}
            >
              Remove
            </button>
          </div>
        )}
      </div>

      {rowError && <SectionError message={rowError} />}

      {confirmRemove && (
        <InlineConfirm
          prompt={
            device.current
              ? `Sign out and remove ${device.label}? You will need to sign in again here.`
              : `Remove ${device.label}? It will be signed out right away.`
          }
          confirmLabel={device.current ? "Sign out" : "Confirm remove"}
          busy={busy === "remove"}
          onConfirm={() => void removeDevice()}
          onCancel={() => setConfirmRemove(false)}
          testId={`device-confirm-${device.id}`}
        />
      )}
    </div>
  );
}

/** Isolated 1 s countdown leaf so ticking never re-renders the QR code or device list; pauses when hidden. */
const PairingCountdown = memo(function PairingCountdown({
  expiresAt,
  label,
}: {
  expiresAt: string;
  label?: string;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    let timer: number | null = null;
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      setNowMs(Date.now());
      if (timer === null) timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [expiresAt]);

  const secsLeft = Math.max(0, Math.round((Date.parse(expiresAt) - nowMs) / 1000));
  const expired = secsLeft === 0;
  return (
    <p className="tm-setting-desc tm-tabular">
      {expired
        ? "This link expired. Create a new link above."
        : `Works once · expires in ${Math.floor(secsLeft / 60)}:${String(secsLeft % 60).padStart(2, "0")}${
            label ? ` · pairs as “${label}”` : ""
          }`}
    </p>
  );
});

export function DevicesSection() {
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [connectView, setConnectView] = useState<ConnectView | null>(null);
  const [devices, setDevices] = useState<Device[]>([]);

  const [label, setLabel] = useState("");
  const [kind, setKind] = useState<"phone" | "browser">("phone");
  const [offer, setOffer] = useState<PairingOffer | null>(null);
  const [routeIndex, setRouteIndex] = useState(0);
  const [makingOffer, setMakingOffer] = useState(false);
  const [offerError, setOfferError] = useState<string | null>(null);
  const [netBusy, setNetBusy] = useState<"local" | "lan" | "tailscale" | "anywhere" | null>(null);
  const [netError, setNetError] = useState<string | null>(null);

  const load = useCallback(async (isRefresh = false) => {
    if (isRefresh) setRefreshing(true);
    else setLoading(true);
    setError(null);

    // One batch of requests per open section (no background polling).
    const [viewRes, devRes] = await Promise.allSettled([api.connect(), api.devices()]);
    if (viewRes.status === "rejected" && devRes.status === "rejected") {
      setError("Couldn’t load paired devices.");
      setLoading(false);
      setRefreshing(false);
      return;
    }
    if (viewRes.status === "fulfilled") setConnectView(viewRes.value);
    if (devRes.status === "fulfilled") setDevices(listOf(devRes.value));
    if (devRes.status === "rejected") {
      setError("Couldn’t load the list of paired devices.");
    }
    setLoading(false);
    setRefreshing(false);
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  // Frequency x cardinality: 1 load x N paired devices (typically <= 20).
  const pairedDevices = useMemo(
    () => devices.filter((d) => d.kind !== "agent"),
    [devices],
  );

  // This device stays, or the person would sign themselves out in the middle.
  const others = useMemo(() => pairedDevices.filter((d) => !d.current), [pairedDevices]);
  const [askAll, setAskAll] = useState(false);
  const [removingAll, setRemovingAll] = useState(false);
  const removeAll = async () => {
    setRemovingAll(true);
    const done = await Promise.allSettled(others.map((d) => api.revokeDevice(d.id)));
    const left = done.filter((r) => r.status === "rejected").length;
    setRemovingAll(false);
    setAskAll(false);
    await load(true);
    if (left) setError(`Couldn’t remove ${left} of ${others.length} devices. Try again.`);
    else store.pushNotice(`${others.length} devices removed.`);
  };

  const createPairing = async (e: FormEvent) => {
    e.preventDefault();
    setMakingOffer(true);
    setOfferError(null);
    try {
      const created = await api.createPairing({ label: label.trim(), kind });
      setOffer(created);
      // The phone app opens the road from any network by itself. A browser can only open a web address.
      const own = created.links.findIndex((l) => l.kind === "anywhere");
      const away = created.links.findIndex((l) => l.kind !== "this-computer" && l.kind !== "anywhere");
      const web = created.links.findIndex((l) => l.kind !== "anywhere");
      setRouteIndex(Math.max(0, kind === "phone" ? (own >= 0 ? own : away >= 0 ? away : web) : web));
    } catch {
      setOfferError("Couldn’t create a pairing link. Try again.");
    } finally {
      setMakingOffer(false);
    }
  };

  const switchNetwork = async (mode: "local" | "lan" | "tailscale") => {
    setNetBusy(mode);
    setNetError(null);
    try {
      const updated = await api.setConnectNetwork(mode);
      setConnectView(updated);
      store.pushNotice(
        mode === "lan"
          ? "Local network access turned on."
          : mode === "tailscale"
            ? "Tailscale access turned on."
            : "Switched back to this computer only.",
      );
    } catch {
      setNetError("Couldn’t change network access. Check your network and try again.");
    } finally {
      setNetBusy(null);
    }
  };

  const switchAnywhere = async (on: boolean) => {
    setNetBusy("anywhere");
    setNetError(null);
    try {
      setConnectView(await api.setAnywhere(on));
      setOffer(null);
    } catch {
      setNetError(on ? "Couldn’t open the connection for phones. Try again." : "Couldn’t turn it off. Try again.");
    } finally {
      setNetBusy(null);
    }
  };

  if (loading) {
    return <SectionLoading label="Loading devices…" />;
  }

  if (error && !connectView && devices.length === 0) {
    return <SectionError message={error} onRetry={() => void load(false)} />;
  }

  const activeLink = offer?.links[routeIndex] ?? offer?.links[0] ?? null;
  const netMode = connectView?.network_mode ?? (connectView?.only_this_computer ? "local" : "lan");
  const anywhere = connectView?.anywhere;
  const canSwitchNetwork = Boolean(connectView) && netMode !== "all";

  return (
    <div className="tm-settings-section-body" data-testid="settings-devices">
      {error && <SectionError message={error} onRetry={() => void load(true)} />}

      <PhoneAppCode view={connectView} busy={netBusy !== null} onLan={() => void switchNetwork("lan")} />

      <SettingSubsection
        title="Pair a phone or browser"
        description="Create a one-time QR code or pairing code. Anyone who opens it gets signed in."
      >
        {connectView && (
          <div className="tm-setting-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Network access</div>
              <p className="tm-setting-desc">
                {connectView.routes.length > 0
                  ? connectView.routes.map((r) => `${ROUTE_LABEL[r.kind]} (${r.address})`).join(" · ")
                  : connectView.only_this_computer
                    ? "This computer only"
                    : "Available on your network"}
              </p>
            </div>
            {canSwitchNetwork && (
              <div className="tm-setting-actions">
                {netMode !== "lan" && (
                  <button
                    type="button"
                    className="tm-btn-subtle"
                    disabled={netBusy !== null}
                    onClick={() => void switchNetwork("lan")}
                  >
                    {netBusy === "lan" ? "Turning on…" : "Use local network"}
                  </button>
                )}
                {netMode !== "tailscale" && (
                  <button
                    type="button"
                    className="tm-btn-subtle"
                    disabled={netBusy !== null}
                    onClick={() => void switchNetwork("tailscale")}
                  >
                    {netBusy === "tailscale" ? "Turning on…" : "Use Tailscale"}
                  </button>
                )}
                {!connectView.only_this_computer && connectView.can_disconnect !== false && (
                  <button
                    type="button"
                    className="tm-btn-text"
                    disabled={netBusy !== null}
                    onClick={() => void switchNetwork("local")}
                  >
                    {netBusy === "local" ? "Turning off…" : "This computer only"}
                  </button>
                )}
              </div>
            )}
          </div>
        )}

        {anywhere?.available && (
          <div className="tm-setting-row" data-testid="anywhere-row">
            <div className="tm-setting-copy">
              <div className="tm-setting-label">Reach this computer from anywhere</div>
              <p className="tm-setting-desc">
                The Taskmaster app on your phone connects straight to this computer, on the same Wi-Fi or far away.
                When no straight way exists it goes through a relay of the iroh project, which can’t read it.
                This computer has to be on and awake.
              </p>
              {anywhere.on && (
                <p className="tm-setting-status" role="status">
                  {anywhere.phones > 0
                    ? `${anywhere.phones} ${anywhere.phones === 1 ? "phone" : "phones"} connected`
                    : anywhere.far
                      ? "Ready. Create a pairing link and scan it with the app."
                      : "Ready on this network. No relay was found for far away yet."}
                </p>
              )}
            </div>
            <div className="tm-setting-actions">
              <SettingSwitch
                checked={anywhere.on}
                disabled={netBusy !== null}
                label="Reach this computer from anywhere"
                onChange={(on) => void switchAnywhere(on)}
                testId="anywhere-switch"
              />
            </div>
          </div>
        )}

        {netError && <SectionError message={netError} />}

        <form className="tm-settings-form-row" onSubmit={(e) => void createPairing(e)} data-testid="pair-form">
          <label className="tm-settings-field" htmlFor="tm-pair-label">
            <span>Device name</span>
            <input
              id="tm-pair-label"
              className="tm-input"
              value={label}
              maxLength={60}
              placeholder={kind === "phone" ? "My phone" : "Work browser"}
              onChange={(e) => setLabel(e.target.value)}
              data-testid="pair-label-input"
            />
          </label>

          <div className="tm-settings-field tm-settings-field-auto">
            <span className="tm-settings-field-label">Device type</span>
            <div className="tm-segmented" role="radiogroup" aria-label="Device type">
              {(["phone", "browser"] as const).map((opt) => (
                <button
                  key={opt}
                  type="button"
                  role="radio"
                  aria-checked={kind === opt}
                  className={`tm-seg-btn ${kind === opt ? "is-on" : ""}`}
                  onClick={() => setKind(opt)}
                >
                  {opt === "phone" ? "Phone" : "Browser"}
                </button>
              ))}
            </div>
          </div>

          <button
            type="submit"
            className="tm-btn-accent"
            disabled={makingOffer}
            data-testid="pair-create-btn"
          >
            {makingOffer ? "Creating…" : offer ? "Create new link" : "Create pairing link"}
          </button>
        </form>

        {offerError && <SectionError message={offerError} />}

        {offer && activeLink && (
          <div className="tm-pair-offer" data-testid="pair-offer">
            <div className="tm-pair-qr">
              <QrCode
                value={activeLink.url}
                size={184}
                label={`QR code to pair ${offer.label || "a device"} at ${activeLink.address}`}
              />
            </div>

            <div className="tm-pair-side">
              {offer.links.length > 1 && (
                <div className="tm-segmented" role="radiogroup" aria-label="Address for this device">
                  {offer.links.map((l, idx) => (
                    <button
                      key={l.url}
                      type="button"
                      role="radio"
                      aria-checked={idx === routeIndex}
                      className={`tm-seg-btn ${idx === routeIndex ? "is-on" : ""}`}
                      onClick={() => setRouteIndex(idx)}
                    >
                      {ROUTE_LABEL[l.kind]}
                    </button>
                  ))}
                </div>
              )}

              <div className="tm-settings-cmd-line">
                <code className="tm-settings-code" data-testid="pair-offer-url">
                  {activeLink.url}
                </code>
                <CopyAction
                  text={activeLink.url}
                  label="Copy link"
                  onCopied={() => store.pushNotice("Pairing link copied.")}
                  testId="pair-copy-link"
                />
              </div>

              {offer.code && (
                <div className="tm-settings-cmd-line">
                  <code className="tm-settings-code" data-testid="pair-offer-code">
                    {offer.code}
                  </code>
                  <CopyAction
                    text={offer.code}
                    label="Copy code"
                    onCopied={() => store.pushNotice("Pairing code copied.")}
                    testId="pair-copy-code"
                  />
                </div>
              )}

              <PairingCountdown expiresAt={offer.expires_at} label={offer.label} />

              {activeLink.kind === "anywhere" && (
                <p className="tm-setting-status">Scan it with the Taskmaster app on your phone. A browser can’t open it.</p>
              )}

              {activeLink.kind === "this-computer" && kind === "phone" && (
                <p className="tm-setting-status is-warn">
                  Only this computer can open this address. Turn on access from anywhere or your local network above, then create a new link for a phone.
                </p>
              )}
            </div>
          </div>
        )}
      </SettingSubsection>

      <SettingSubsection
        title="Paired devices"
        description="Removing a device signs it out right away."
        actions={
          <button
            type="button"
            className="tm-btn-text"
            disabled={refreshing}
            onClick={() => void load(true)}
            data-testid="devices-refresh"
          >
            <RefreshCw size={13} strokeWidth={1.7} aria-hidden />
            <span>{refreshing ? "Refreshing…" : "Refresh"}</span>
          </button>
        }
      >
        {pairedDevices.length === 0 ? (
          <SectionEmpty
            title="No devices paired yet."
            detail="Create a pairing link above to connect a phone or another browser."
          />
        ) : (
          <div className="tm-setting-group" data-testid="devices-list">
            {pairedDevices.map((device) => (
              <PairedDeviceRow
                key={device.id}
                device={device}
                onChanged={() => load(true)}
              />
            ))}
          </div>
        )}
        {others.length > 1 && (askAll ? (
          <InlineConfirm
            prompt={`Remove ${others.length} devices? They are signed out right away. This device stays.`}
            confirmLabel="Remove all"
            busy={removingAll}
            onConfirm={() => void removeAll()}
            onCancel={() => setAskAll(false)}
            testId="devices-remove-all-confirm"
          />
        ) : (
          <button type="button" className="tm-btn-text is-danger" onClick={() => setAskAll(true)} data-testid="devices-remove-all">Remove all other devices</button>
        ))}
      </SettingSubsection>
    </div>
  );
}
