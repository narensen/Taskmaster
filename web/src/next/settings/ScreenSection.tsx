import { useEffect, useState } from "react";
import { api } from "../../api";
import { store } from "../store/clientStore";
import { SettingSubsection, SettingSwitch } from "./sectionShared";

/** GNOME asks before an app may use the screen, and forgets easily. This is the person's way to say yes for good. */
export function ScreenSection() {
  const [on, setOn] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let gone = false;
    void Promise.all([api.computerStatus(), api.computerSettings()]).then(([status, settings]) => {
      if (!gone && status.wayland && settings.screen_without_asking !== undefined) setOn(settings.screen_without_asking);
    }, () => undefined);
    return () => { gone = true; };
  }, []);
  if (on === null) return null;
  const change = async (next: boolean) => {
    setBusy(true);
    try {
      const saved = await api.updateComputerSettings({ ...(await api.computerSettings()), screen_without_asking: next });
      setOn(saved.screen_without_asking === true);
    } catch {
      store.pushNotice("Couldn’t save that. Try again.", "error");
    }
    setBusy(false);
  };
  return (
    <SettingSubsection title="Your screen" description="For jobs you ask a bot to do on this screen, not on its own computer.">
      <div className="tm-setting-group">
        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Use it without asking</div>
            <p className="tm-setting-desc">GNOME’s sharing window no longer opens. Its orange mark in the top bar still shows when a bot sees your screen, and a press on it stops the bot. Paying and deleting still ask you.</p>
          </div>
          <SettingSwitch checked={on} disabled={busy} label="Use my screen without asking" onChange={(next) => void change(next)} testId="screen-without-asking" />
        </div>
      </div>
    </SettingSubsection>
  );
}
