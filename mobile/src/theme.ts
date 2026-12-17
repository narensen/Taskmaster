// Keep status legible through text and hierarchy in both color schemes.
export const DARK_THEME = {
  mode: "dark" as const,
  bg: "#121212",
  surface: "#1C1C1C",
  surfaceElevated: "#252525",
  ink: "#F2F2F2",
  muted: "#ADADAD",
  line: "#333333",
  accentBg: "#F5F5F5",
  accentInk: "#101010",
  diffAddBg: "#222222",
  diffAddInk: "#FFFFFF",
  diffDelBg: "#121212",
  diffDelInk: "#BCBCBC",
};

export const LIGHT_THEME = {
  mode: "light" as const,
  bg: "#FFFFFF",
  surface: "#FAFAFA",
  surfaceElevated: "#EEEEEE",
  ink: "#111111",
  muted: "#606060",
  line: "#DCDCDC",
  accentBg: "#161616",
  accentInk: "#FFFFFF",
  diffAddBg: "#E8E8E8",
  diffAddInk: "#111111",
  diffDelBg: "#F5F5F5",
  diffDelInk: "#545454",
};

export type ThemePalette = typeof DARK_THEME | typeof LIGHT_THEME;

export function themeForScheme(scheme: "light" | "dark" | null | undefined): ThemePalette {
  return scheme === "light" ? LIGHT_THEME : DARK_THEME;
}
