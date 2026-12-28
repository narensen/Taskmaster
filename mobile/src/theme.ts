// The warm air of Taskmaster's own island, in both light and dark. Status stays legible through words, never colour alone.
export const DARK_THEME = {
  mode: "dark" as const,
  bg: "#1B1520",
  surface: "#282030",
  surfaceElevated: "#352A3D",
  ink: "#FBF3EE",
  muted: "#C3B3BC",
  line: "#473A50",
  accent: "#FF9468",
  accentSoft: "#4A2C2C",
  accentBg: "#F2703A",
  accentInk: "#1B0B03",
  sky: "#3A2440",
  hill: "#3F7F56",
  hillFar: "#345F55",
  danger: "#FF9C93",
  diffAddBg: "#222222",
  diffAddInk: "#FFFFFF",
  diffDelBg: "#121212",
  diffDelInk: "#BCBCBC",
};

export const LIGHT_THEME = {
  mode: "light" as const,
  bg: "#FFF7F1",
  surface: "#FFFFFF",
  surfaceElevated: "#FFECE0",
  ink: "#26170F",
  muted: "#6F5A4E",
  line: "#F1DCCE",
  accent: "#B8430F",
  accentSoft: "#FFE2D2",
  accentBg: "#EE6A33",
  accentInk: "#1B0B03",
  sky: "#FFC9B3",
  hill: "#7CCB8B",
  hillFar: "#B5DDB0",
  danger: "#B3261E",
  diffAddBg: "#E8E8E8",
  diffAddInk: "#111111",
  diffDelBg: "#F5F5F5",
  diffDelInk: "#545454",
};

export type ThemePalette = typeof DARK_THEME | typeof LIGHT_THEME;

export function themeForScheme(scheme: "light" | "dark" | null | undefined): ThemePalette {
  return scheme === "light" ? LIGHT_THEME : DARK_THEME;
}
