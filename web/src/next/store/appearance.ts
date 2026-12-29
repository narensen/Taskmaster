import { useEffect, useMemo, useSyncExternalStore } from "react";
import { dayTurns } from "../motion/move";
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
  const dark = getSystemDark();
  if (resolveTheme(next, dark) === resolveTheme(currentThemePref, dark)) applyTheme(next);
  else dayTurns(() => applyTheme(next));
}

function applyTheme(next: NextThemePref) {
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

const darkMedia = typeof window !== "undefined" ? window.matchMedia("(prefers-color-scheme: dark)") : null;
const reducedMedia = typeof window !== "undefined" ? window.matchMedia("(prefers-reduced-motion: reduce)") : null;

function subscribeMedia(cb: () => void) {
  darkMedia?.addEventListener("change", cb);
  return () => darkMedia?.removeEventListener("change", cb);
}

function getSystemDark() {
  return darkMedia?.matches ?? false;
}

function subscribeReducedMotion(cb: () => void) {
  reducedMedia?.addEventListener("change", cb);
  return () => reducedMedia?.removeEventListener("change", cb);
}

function getSystemReduced() {
  return reducedMedia?.matches ?? false;
}

function setMotion(motion: boolean) {
  setPrefs({ motion });
}

function setDensity(density: "comfortable" | "compact") {
  setPrefs({ density });
}

function setTextSize(size: 14 | 15 | 16) {
  setPrefs({ fontScale: size });
}

export function useAppearance() {
  const p = usePrefs();
  const themePref = useSyncExternalStore(subscribeTheme, getNextThemePref);
  const systemDark = useSyncExternalStore(subscribeMedia, getSystemDark);
  const systemReduced = useSyncExternalStore(subscribeReducedMotion, getSystemReduced);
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

  return useMemo(
    () => ({
      themePref,
      resolvedTheme,
      motion: p.motion,
      reducedMotion,
      density: p.density,
      textSize,
      setThemePref: setNextThemePref,
      setMotion,
      setDensity,
      setTextSize,
    }),
    [themePref, resolvedTheme, p.motion, reducedMotion, p.density, textSize],
  );
}
