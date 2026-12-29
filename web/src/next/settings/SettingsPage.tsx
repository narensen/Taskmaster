import { lazy, Suspense, useEffect, useRef, useSyncExternalStore, type ComponentType, type CSSProperties } from "react";
import { ArrowLeft, ChevronRight } from "lucide-react";
import { useMarker } from "../motion/move";
import { go } from "../store/router";
import { SectionGuard, SectionLoading } from "./sectionShared";
import "./settings.css";

export type SettingsSectionId =
  | "engines"
  | "connections"
  | "devices"
  | "voice"
  | "check-ins"
  | "memory"
  | "appearance"
  | "advanced";

interface SectionDef {
  id: SettingsSectionId;
  label: string;
  description: string;
  component: ComponentType;
}

const EnginesSection = lazy(() =>
  import("./EnginesSection").then((m) => ({ default: m.EnginesSection })),
);
const ConnectionsSection = lazy(() =>
  import("./ConnectionsSection").then((m) => ({ default: m.ConnectionsSection })),
);
const DevicesSection = lazy(() =>
  import("./DevicesSection").then((m) => ({ default: m.DevicesSection })),
);
const VoiceSection = lazy(() =>
  import("./VoiceSection").then((m) => ({ default: m.VoiceSection })),
);
const CheckinsSection = lazy(() =>
  import("./CheckinsSection").then((m) => ({ default: m.CheckinsSection })),
);
const MemorySection = lazy(() =>
  import("./MemorySection").then((m) => ({ default: m.MemorySection })),
);
const AppearanceSection = lazy(() =>
  import("./AppearanceSection").then((m) => ({ default: m.AppearanceSection })),
);
const AdvancedSection = lazy(() =>
  import("./AdvancedSection").then((m) => ({ default: m.AdvancedSection })),
);

const SECTIONS: SectionDef[] = [
  {
    id: "engines",
    label: "Engines",
    description: "Installed AI engines, sign-in, limits, and default model.",
    component: EnginesSection,
  },
  {
    id: "connections",
    label: "Connections",
    description: "Connected accounts, tools, and what each bot may use.",
    component: ConnectionsSection,
  },
  {
    id: "devices",
    label: "Devices",
    description: "Pair a phone or browser, and manage signed-in devices.",
    component: DevicesSection,
  },
  {
    id: "voice",
    label: "Voice",
    description: "Dictation, spoken replies, and wake word.",
    component: VoiceSection,
  },
  {
    id: "check-ins",
    label: "Check-ins",
    description: "Morning catch-up, quiet hours, and how often bots write first.",
    component: CheckinsSection,
  },
  {
    id: "memory",
    label: "Memory",
    description: "What your bots remember about you.",
    component: MemorySection,
  },
  {
    id: "appearance",
    label: "Appearance",
    description: "Theme, motion, text size, and spacing.",
    component: AppearanceSection,
  },
  {
    id: "advanced",
    label: "Advanced",
    description: "Approvals, sandbox, export, logs, and updates.",
    component: AdvancedSection,
  },
];

const SECTION_MAP = new Map<string, SectionDef>(SECTIONS.map((s) => [s.id, s]));

function subscribePhone(cb: () => void) {
  const m = window.matchMedia("(max-width: 768px)");
  m.addEventListener("change", cb);
  return () => m.removeEventListener("change", cb);
}

function isPhoneViewport(): boolean {
  return typeof window !== "undefined" && window.matchMedia("(max-width: 768px)").matches;
}

export function SettingsPage({
  section,
  onMobileBack,
}: {
  section: string | null;
  onMobileBack: () => void;
}) {
  const isPhone = useSyncExternalStore(subscribePhone, isPhoneViewport, () => false);
  const requested = section ? SECTION_MAP.get(section.toLowerCase()) ?? null : null;

  // On desktop, always show an open section beside the list; on a phone, `/settings` is the list screen.
  const activeDef: SectionDef | null = requested ?? (isPhone ? null : SECTIONS[0]!);

  // If an unrecognized `/settings/<unknown>` slug is opened on a phone, settle back to `/settings`.
  useEffect(() => {
    if (section && !requested) {
      go(isPhone ? "/settings" : "/settings/engines", true);
    }
  }, [section, requested, isPhone]);

  const list = useRef<HTMLElement>(null);
  const mark = useRef<HTMLDivElement>(null);
  useMarker(list, mark, activeDef?.id ?? "");
  const at = SECTIONS.findIndex((x) => x.id === activeDef?.id);
  const was = useRef({ at, dir: 1 });
  if (was.current.at !== at) was.current = { at, dir: at > was.current.at ? 1 : -1 };

  const ActiveComponent = activeDef?.component ?? null;
  const mobileModeClass = isPhone
    ? activeDef
      ? "is-mobile-section"
      : "is-mobile-list"
    : "";

  return (
    <section
      className={`tm-settings-shell ${mobileModeClass}`}
      aria-label="Settings"
      data-testid="settings-page"
    >
      <div className="tm-settings-layout">
        <div className="tm-settings-nav-pane" data-testid="settings-nav">
          <header className="tm-settings-nav-head">
            <button
              type="button"
              className="tm-icon-btn tm-mobile-back"
              aria-label="Back to bots"
              onClick={onMobileBack}
              data-testid="settings-mobile-bots-back"
            >
              <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
            </button>
            <h1>Settings</h1>
          </header>

          <div className="tm-settings-nav-scroll">
            <nav ref={list} className="tm-settings-list tm-flow" aria-label="Settings sections">
              <div ref={mark} className="tm-flow-mark" aria-hidden><i /></div>
              {SECTIONS.map((item) => {
                const isCurrent = activeDef?.id === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    className={`tm-settings-item ${isCurrent ? "is-current" : ""}`}
                    aria-current={isCurrent ? "page" : undefined}
                    onClick={() => go(`/settings/${item.id}`)}
                    data-testid={`settings-nav-${item.id}`}
                  >
                    <div className="tm-settings-copy">
                      <span className="tm-settings-title">{item.label}</span>
                      <span className="tm-settings-desc">{item.description}</span>
                    </div>
                    <ChevronRight size={16} strokeWidth={1.6} className="tm-settings-chevron" aria-hidden />
                  </button>
                );
              })}
            </nav>
          </div>
        </div>

        <div className="tm-settings-detail-pane" style={{ "--dir": was.current.dir } as CSSProperties} data-testid="settings-detail">
          {activeDef && ActiveComponent && (
            <>
              <header className="tm-settings-detail-head">
                <div className="tm-settings-detail-head-inner">
                  <button
                    type="button"
                    className="tm-icon-btn tm-settings-section-back"
                    aria-label="Back to Settings"
                    onClick={() => go("/settings")}
                    data-testid="settings-section-back"
                  >
                    <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
                  </button>
                  <div key={activeDef.id} className="tm-settings-detail-titles">
                    {isPhone ? <h1>{activeDef.label}</h1> : <h2>{activeDef.label}</h2>}
                    <p className="tm-settings-detail-sub">{activeDef.description}</p>
                  </div>
                </div>
              </header>

              <div className="tm-settings-detail-scroll">
                <div className="tm-settings-detail-col">
                  <SectionGuard key={activeDef.id} label={activeDef.label}>
                  <Suspense fallback={<SectionLoading label={`Loading ${activeDef.label.toLowerCase()}…`} />}>
                    <ActiveComponent />
                  </Suspense>
                  </SectionGuard>
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </section>
  );
}
