import { useSyncExternalStore } from "react";
import { setWorldPref, subscribeWorld, worldRuns } from "../world/support";
import { useAppearance, type NextThemePref } from "../store/appearance";

export function AppearanceSection() {
  const appearance = useAppearance();
  const world = useSyncExternalStore(subscribeWorld, worldRuns);

  return (
    <div className="tm-settings-section-body" data-testid="settings-appearance">
      <div className="tm-setting-group">
        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Theme</div>
            <p className="tm-setting-desc">Follows your computer’s setting by default.</p>
          </div>
          <div className="tm-segmented" role="radiogroup" aria-label="Theme">
            {(["system", "light", "dark"] as NextThemePref[]).map((mode) => (
              <button
                key={mode}
                type="button"
                role="radio"
                aria-checked={appearance.themePref === mode}
                className={`tm-seg-btn ${appearance.themePref === mode ? "is-on" : ""}`}
                onClick={() => appearance.setThemePref(mode)}
              >
                {mode === "system" ? "System" : mode === "light" ? "Light" : "Dark"}
              </button>
            ))}
          </div>
        </div>

        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">3D islands</div>
            <p className="tm-setting-desc">Each bot on its own island. Off shows a flat drawing and uses no graphics memory.</p>
          </div>
          <div className="tm-segmented" role="radiogroup" aria-label="3D islands">
            {([true, false] as const).map((on) => (
              <button
                key={String(on)}
                type="button"
                role="radio"
                aria-checked={world === on}
                className={`tm-seg-btn ${world === on ? "is-on" : ""}`}
                onClick={() => setWorldPref(on ? "on" : "off")}
              >
                {on ? "On" : "Off"}
              </button>
            ))}
          </div>
        </div>

        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Motion</div>
            <p className="tm-setting-desc">Subtle state transitions on messages, characters, and the window.</p>
          </div>
          <div className="tm-segmented" role="radiogroup" aria-label="Motion">
            <button
              type="button"
              role="radio"
              aria-checked={appearance.motion}
              className={`tm-seg-btn ${appearance.motion ? "is-on" : ""}`}
              onClick={() => appearance.setMotion(true)}
            >
              On
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={!appearance.motion}
              className={`tm-seg-btn ${!appearance.motion ? "is-on" : ""}`}
              onClick={() => appearance.setMotion(false)}
            >
              Reduced
            </button>
          </div>
        </div>

        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Text size</div>
            <p className="tm-setting-desc">Base reading size across rooms and lists.</p>
          </div>
          <div className="tm-segmented" role="radiogroup" aria-label="Text size">
            {([14, 15, 16] as const).map((sz) => (
              <button
                key={sz}
                type="button"
                role="radio"
                aria-checked={appearance.textSize === sz}
                className={`tm-seg-btn ${appearance.textSize === sz ? "is-on" : ""}`}
                onClick={() => appearance.setTextSize(sz)}
              >
                {sz === 14 ? "Small" : sz === 15 ? "Default" : "Large"}
              </button>
            ))}
          </div>
        </div>

        <div className="tm-setting-row">
          <div className="tm-setting-copy">
            <div className="tm-setting-label">Density</div>
            <p className="tm-setting-desc">Spacing in the rail and room headers.</p>
          </div>
          <div className="tm-segmented" role="radiogroup" aria-label="Density">
            {(["comfortable", "compact"] as const).map((d) => (
              <button
                key={d}
                type="button"
                role="radio"
                aria-checked={appearance.density === d}
                className={`tm-seg-btn ${appearance.density === d ? "is-on" : ""}`}
                onClick={() => appearance.setDensity(d)}
              >
                {d === "comfortable" ? "Comfortable" : "Compact"}
              </button>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
