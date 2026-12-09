import { useEffect, useState } from "react";
import { RotateCcw } from "lucide-react";
import { toast } from "../overlay";

const THEME_STORAGE_KEY = "taskmaster.customThemeVars.v1";
const SYN_STORAGE_KEY = "taskmaster.synPreset.v1";

export interface CustomThemeVars {
  "--bg"?: string;
  "--ink"?: string;
  "--muted"?: string;
  "--line"?: string;
  "--accent"?: string;
}

const SYN_PRESETS: Record<string, Record<string, string>> = {
  monochrome: {
    "--syn-foreground": "#E6E6E6",
    "--syn-token-keyword": "#E6E6E6",
    "--syn-token-string": "#B5B5B5",
    "--syn-token-comment": "#7A7A7A",
    "--syn-token-function": "#E6E6E6",
  },
  highContrast: {
    "--syn-foreground": "#FFFFFF",
    "--syn-token-keyword": "#FFFFFF",
    "--syn-token-string": "#D4D4D8",
    "--syn-token-comment": "#A1A1AA",
    "--syn-token-function": "#FFFFFF",
  },
  graphite: {
    "--syn-foreground": "#D4D4D8",
    "--syn-token-keyword": "#F4F4F5",
    "--syn-token-string": "#9CA3AF",
    "--syn-token-comment": "#6B7280",
    "--syn-token-function": "#E5E7EB",
  },
};

export function applySavedCustomTheme() {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  try {
    const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (raw) {
      const vars = JSON.parse(raw) as CustomThemeVars;
      for (const [k, v] of Object.entries(vars)) {
        if (v) root.style.setProperty(k, v);
      }
    }
    const synName = window.localStorage.getItem(SYN_STORAGE_KEY);
    if (synName && SYN_PRESETS[synName]) {
      for (const [k, v] of Object.entries(SYN_PRESETS[synName])) {
        root.style.setProperty(k, v);
      }
    }
  } catch {
    // Ignore invalid stored CSS overrides.
  }
}

export function ThemeEditorPanel() {
  const [vars, setVars] = useState<CustomThemeVars>(() => {
    try {
      const raw = window.localStorage.getItem(THEME_STORAGE_KEY);
      return raw ? (JSON.parse(raw) as CustomThemeVars) : {};
    } catch {
      return {};
    }
  });
  const [synPreset, setSynPreset] = useState<string>(() => window.localStorage.getItem(SYN_STORAGE_KEY) || "monochrome");

  useEffect(() => {
    const root = document.documentElement;
    for (const key of ["--bg", "--ink", "--muted", "--line", "--accent"] as const) {
      const val = vars[key];
      if (val) root.style.setProperty(key, val);
      else root.style.removeProperty(key);
    }
    try {
      if (Object.values(vars).some(Boolean)) {
        window.localStorage.setItem(THEME_STORAGE_KEY, JSON.stringify(vars));
      } else {
        window.localStorage.removeItem(THEME_STORAGE_KEY);
      }
    } catch {
      // Ignore quota issues.
    }
  }, [vars]);

  const selectSyn = (name: string) => {
    setSynPreset(name);
    window.localStorage.setItem(SYN_STORAGE_KEY, name);
    const root = document.documentElement;
    for (const [k, v] of Object.entries(SYN_PRESETS[name] ?? SYN_PRESETS.monochrome!)) {
      root.style.setProperty(k, v);
    }
  };

  const resetAll = () => {
    setVars({});
    selectSyn("monochrome");
    const root = document.documentElement;
    for (const key of ["--bg", "--ink", "--muted", "--line", "--accent", "--syn-foreground", "--syn-token-keyword", "--syn-token-string", "--syn-token-comment", "--syn-token-function"]) {
      root.style.removeProperty(key);
    }
    window.localStorage.removeItem(THEME_STORAGE_KEY);
    window.localStorage.removeItem(SYN_STORAGE_KEY);
    toast("Restored default pitch-black monochrome theme");
  };

  return (
    <div className="stack" style={{ gap: 10 }} data-testid="theme-editor-panel">
      <div className="row between gap wrap">
        <strong className="small">Custom Surface &amp; Syntax Tokens</strong>
        <button type="button" className="ghost small" onClick={resetAll}>
          <RotateCcw size={12} aria-hidden /> Reset monochrome defaults
        </button>
      </div>
      <div className="row gap wrap small">
        {(
          [
            ["--bg", "Background", "#000000"],
            ["--ink", "Ink", "#E6E6E6"],
            ["--muted", "Muted", "#7A7A7A"],
            ["--line", "Hairline", "#1F1F1F"],
            ["--accent", "Accent", "#1A1A1A"],
          ] as const
        ).map(([key, label, def]) => (
          <label key={key} className="row gap" style={{ gap: 6 }}>
            <span className="muted">{label}</span>
            <input
              type="color"
              aria-label={label}
              value={vars[key] ?? def}
              onChange={(e) => setVars((prev) => ({ ...prev, [key]: e.target.value }))}
              style={{ width: 28, height: 22, padding: 0, border: "1px solid var(--line)" }}
            />
          </label>
        ))}
      </div>
      <div className="row gap wrap small">
        <span className="muted">Code highlight theme:</span>
        <div className="seg mini" role="radiogroup" aria-label="Code highlight preset">
          {(["monochrome", "highContrast", "graphite"] as const).map((name) => (
            <button
              key={name}
              type="button"
              role="radio"
              aria-checked={synPreset === name}
              className={synPreset === name ? "on" : ""}
              onClick={() => selectSyn(name)}
            >
              {name === "highContrast" ? "High contrast" : name === "graphite" ? "Graphite" : "Monochrome"}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
