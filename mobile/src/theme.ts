/**
 * Taskmaster mobile design tokens.
 *
 * Dark mode strictly preserves Taskmaster's monochrome architecture (`ink`, `muted`, `line`),
 * reserving chromatic tints exclusively for status signals and unified diff hunks.
 */
export interface ThemePalette {
  mode: "dark" | "light";
  bg: string;
  surface: string;
  surfaceElevated: string;
  ink: string;
  muted: string;
  line: string;
  accentBg: string;
  accentInk: string;
  statusWorking: string;
  statusDone: string;
  statusBlocked: string;
  statusFailed: string;
  diffAddBg: string;
  diffAddInk: string;
  diffDelBg: string;
  diffDelInk: string;
}

export const DARK_THEME: ThemePalette = {
  mode: "dark",
  bg: "#09090B",
  surface: "#111114",
  surfaceElevated: "#18181C",
  ink: "#F4F4F6",
  muted: "#8E8E98",
  line: "#26262C",
  accentBg: "#F4F4F6",
  accentInk: "#09090B",
  statusWorking: "#E4E4E7",
  statusDone: "#22C55E",
  statusBlocked: "#F59E0B",
  statusFailed: "#EF4444",
  diffAddBg: "rgba(34, 197, 94, 0.14)",
  diffAddInk: "#86EFAC",
  diffDelBg: "rgba(239, 68, 68, 0.15)",
  diffDelInk: "#FCA5A5",
};

export const LIGHT_THEME: ThemePalette = {
  mode: "light",
  bg: "#FAFAFA",
  surface: "#FFFFFF",
  surfaceElevated: "#F2F2F5",
  ink: "#111114",
  muted: "#63636E",
  line: "#E4E4E8",
  accentBg: "#111114",
  accentInk: "#FAFAFA",
  statusWorking: "#27272A",
  statusDone: "#15803D",
  statusBlocked: "#B45309",
  statusFailed: "#B91C1C",
  diffAddBg: "rgba(22, 163, 74, 0.12)",
  diffAddInk: "#166534",
  diffDelBg: "rgba(220, 38, 38, 0.12)",
  diffDelInk: "#991B1B",
};

export function themeForScheme(scheme: "light" | "dark" | null | undefined): ThemePalette {
  return scheme === "light" ? LIGHT_THEME : DARK_THEME;
}
