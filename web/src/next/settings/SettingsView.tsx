import { ArrowLeft, ArrowUpRight, ChevronRight } from "lucide-react";
import { useAppearance, type NextThemePref } from "../store/appearance";
import { go } from "../store/router";
import "./settings.css";

interface SettingsLink {
  id: string;
  label: string;
  description: string;
  href: string;
}

const EXTERNAL_SECTIONS: SettingsLink[] = [
  {
    id: "engines",
    label: "Engines",
    description: "Choose which AI providers and models your bots run on.",
    href: "/providers",
  },
  {
    id: "connections",
    label: "Connections",
    description: "Manage accounts, mail, calendars, and external tools.",
    href: "/connectors",
  },
  {
    id: "devices",
    label: "Devices",
    description: "Pair phones, browsers, and other computers with Taskmaster.",
    href: "/connect",
  },
  {
    id: "voice",
    label: "Voice",
    description: "Configure dictation, spoken replies, and wake word.",
    href: "/studio/settings?tab=alerts#voice",
  },
  {
    id: "memory",
    label: "Memory",
    description: "Review and edit what your bots remember about you.",
    href: "/studio/settings?tab=memory",
  },
  {
    id: "advanced",
    label: "Advanced",
    description: "Approvals, sandbox limits, diagnostics, exports, and updates.",
    href: "/studio/settings?tab=operations",
  },
];

export function SettingsView({
  section,
  onMobileBack,
}: {
  section: string | null;
  onMobileBack: () => void;
}) {
  const appearance = useAppearance();
  const isAppearance = section === "appearance";

  if (isAppearance) {
    return (
      <section className="tm-page" aria-label="Appearance settings" data-testid="settings-appearance">
        <header className="tm-page-head">
          <div className="tm-page-head-inner">
            <button
              type="button"
              className="tm-icon-btn"
              aria-label="Back to Settings"
              onClick={() => go("/settings")}
            >
              <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
            </button>
            <div className="tm-page-titles">
              <h1>Appearance</h1>
              <p className="tm-page-sub">Theme, motion, text size, and spacing.</p>
            </div>
          </div>
        </header>

        <div className="tm-page-scroll">
          <div className="tm-page-column">
            <div className="tm-setting-group">
              <div className="tm-setting-row">
                <div>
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
                <div>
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
                <div>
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
                <div>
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
        </div>
      </section>
    );
  }

  return (
    <section className="tm-page" aria-label="Settings" data-testid="settings-page">
      <header className="tm-page-head">
        <div className="tm-page-head-inner">
          <button
            type="button"
            className="tm-icon-btn tm-mobile-back"
            aria-label="Back to bots"
            onClick={onMobileBack}
          >
            <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
          </button>
          <div className="tm-page-titles">
            <h1>Settings</h1>
            <p className="tm-page-sub">Engines, connections, devices, and appearance.</p>
          </div>
        </div>
      </header>

      <div className="tm-page-scroll">
        <div className="tm-page-column">
          <nav className="tm-settings-list" aria-label="Settings sections">
            {EXTERNAL_SECTIONS.slice(0, 5).map((item) => (
              <a key={item.id} href={item.href} className="tm-settings-item">
                <div className="tm-settings-copy">
                  <span className="tm-settings-title">{item.label}</span>
                  <span className="tm-settings-desc">{item.description}</span>
                </div>
                <ArrowUpRight size={16} strokeWidth={1.6} className="tm-settings-arrow" aria-hidden />
              </a>
            ))}

            <button
              type="button"
              className="tm-settings-item"
              onClick={() => go("/settings/appearance")}
              data-testid="settings-appearance-link"
            >
              <div className="tm-settings-copy">
                <span className="tm-settings-title">Appearance</span>
                <span className="tm-settings-desc">
                  Theme ({appearance.themePref}), motion, text size, and spacing.
                </span>
              </div>
              <ChevronRight size={16} strokeWidth={1.6} className="tm-settings-arrow" aria-hidden />
            </button>

            {EXTERNAL_SECTIONS.slice(5).map((item) => (
              <a key={item.id} href={item.href} className="tm-settings-item">
                <div className="tm-settings-copy">
                  <span className="tm-settings-title">{item.label}</span>
                  <span className="tm-settings-desc">{item.description}</span>
                </div>
                <ArrowUpRight size={16} strokeWidth={1.6} className="tm-settings-arrow" aria-hidden />
              </a>
            ))}
          </nav>
        </div>
      </div>
    </section>
  );
}
