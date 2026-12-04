// xterm stays pitch black in both theme prefs. ANSI red, green, and yellow stay in the
// status lanes. Blue, magenta, and cyan are ink steps so a prompt does not turn rainbow.

import type { ITheme } from "@xterm/xterm";

function css(name: string, fallback: string): string {
  const root = document.querySelector(".shell") ?? document.documentElement;
  return getComputedStyle(root).getPropertyValue(name).trim() || fallback;
}

export function terminalTheme(theme: "dark" | "light"): ITheme {
  const bg = css("--term-bg", "#000000");
  const ink = css("--ink", "#E6E6E6");
  void theme;
  return {
    background: bg,
    foreground: ink,
    cursor: ink,
    cursorAccent: bg,
    selectionBackground: "#2A2A2A",
    selectionInactiveBackground: "#1A1A1A",
    black: "#000000",
    red: "#F87171",
    green: "#16A34A",
    yellow: "#D97706",
    blue: "#E6E6E6",
    magenta: "#B5B5B5",
    cyan: "#A3A3A3",
    white: "#E6E6E6",
    brightBlack: "#5C5C5C",
    brightRed: "#F87171",
    brightGreen: "#16A34A",
    brightYellow: "#D97706",
    brightBlue: "#E6E6E6",
    brightMagenta: "#E6E6E6",
    brightCyan: "#B5B5B5",
    brightWhite: "#E6E6E6",
  };
}
