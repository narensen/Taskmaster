import { useEffect, useSyncExternalStore } from "react";
import { prefs, setPrefs, usePrefs } from "../../prefs";

export type NextThemePref = "system" | "light" | "dark";

const THEME_KEY = "taskmaster.next.theme";
const listeners = new Set<() => void>();

function readThemePref(): NextThemePref {
  try {
    const raw = localStorage.getItem(THEME_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // Ignore storage failures.
  }
  return "system";
}

let currentThemePref: NextThemePref = typeof window !== "undefined" ? readThemePref() : "system";

function resolveTheme(pref: NextThemePref, systemDark: boolean): "light" | "dark" {
  return pref === "system" ? (systemDark ? "dark" : "light") : pref;
}

/** Apply initial theme synchronously before React's first paint to avoid light/dark flicker. */
if (typeof document !== "undefined") {
  const sysDark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false;
  document.documentElement.dataset.theme = resolveTheme(currentThemePref, sysDark);
}

export function getNextThemePref(): NextThemePref {
  return currentThemePref;
}

export function setNextThemePref(next: NextThemePref) {
  currentThemePref = next;
  try {
    localStorage.setItem(THEME_KEY, next);
  } catch {
    // Ignore storage failures.
  }
  if (next === "light" || next === "dark") {
    if (prefs().theme !== next) setPrefs({ theme: next });
  }
  for (const l of listeners) l();
}

function subscribeTheme(cb: () => void) {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

function subscribeMedia(cb: () => void) {
  const m = window.matchMedia("(prefers-color-scheme: dark)");
  m.addEventListener("change", cb);
  return () => m.removeEventListener("change", cb);
}

function subscribeReducedMotion(cb: () => void) {
  const m = window.matchMedia("(prefers-reduced-motion: reduce)");
  m.addEventListener("change", cb);
  return () => m.removeEventListener("change", cb);
}

export function useAppearance() {
  const p = usePrefs();
  const themePref = useSyncExternalStore(subscribeTheme, getNextThemePref);
  const systemDark = useSyncExternalStore(
    subscribeMedia,
    () => window.matchMedia("(prefers-color-scheme: dark)").matches,
  );
  const systemReduced = useSyncExternalStore(
    subscribeReducedMotion,
    () => window.matchMedia("(prefers-reduced-motion: reduce)").matches,
  );
  const resolvedTheme: "light" | "dark" =
    themePref === "system" ? (systemDark ? "dark" : "light") : themePref;
  const reducedMotion = !p.motion || systemReduced;
  const textSize = p.fontScale === 13 ? 14 : p.fontScale === 16 ? 16 : p.fontScale === 14 ? 14 : 15;

  useEffect(() => {
    const el = document.documentElement;
    el.dataset.theme = resolvedTheme;
    el.dataset.density = p.density;
    el.dataset.motion = reducedMotion ? "reduced" : "full";
    el.style.setProperty("--text-base", `${textSize}px`);
    document
      .querySelector('meta[name="theme-color"]')
      ?.setAttribute("content", resolvedTheme === "dark" ? "#111110" : "#F7F6F2");
  }, [resolvedTheme, p.density, reducedMotion, textSize]);

  return {
    themePref,
    resolvedTheme,
    motion: p.motion,
    reducedMotion,
    density: p.density,
    textSize,
    setThemePref: setNextThemePref,
    setMotion: (motion: boolean) => setPrefs({ motion }),
    setDensity: (density: "comfortable" | "compact") => setPrefs({ density }),
    setTextSize: (size: 14 | 15 | 16) => setPrefs({ fontScale: size }),
  };
}
