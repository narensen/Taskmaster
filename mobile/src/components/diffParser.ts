import type { DiffFileCard, DiffHunk, DiffLine, FlowLayer } from "../types";

export function classifyFlowLayer(path: string): FlowLayer {
  const lower = path.toLowerCase();
  if (
    lower.includes("test") ||
    lower.includes("spec") ||
    lower.includes("__tests__") ||
    lower.includes("e2e/")
  ) {
    return "Tests";
  }
  if (
    lower.includes("types.") ||
    lower.includes("schema") ||
    lower.includes("contract") ||
    lower.includes("proto") ||
    lower.endsWith(".d.ts") ||
    lower.includes("tm-core/")
  ) {
    return "Contracts";
  }
  if (
    lower.endsWith(".tsx") ||
    lower.endsWith(".jsx") ||
    lower.endsWith(".css") ||
    lower.endsWith(".html") ||
    lower.includes("/components/") ||
    lower.includes("/screens/")
  ) {
    return "UI";
  }
  if (
    lower.endsWith(".json") ||
    lower.endsWith(".toml") ||
    lower.endsWith(".yaml") ||
    lower.endsWith(".yml") ||
    lower.includes(".github/")
  ) {
    return "Config";
  }
  return "Core";
}

export function detectRiskTag(path: string): string | undefined {
  const lower = path.toLowerCase();
  if (lower.includes(".env") || lower.includes("secret") || lower.includes("credential")) {
    return "Secret / Env";
  }
  if (lower.includes("auth") || lower.includes("policy") || lower.includes("sandbox") || lower.includes("permission")) {
    return "Security";
  }
  if (lower.endsWith("package-lock.json") || lower.endsWith("cargo.lock") || lower.endsWith("cargo.toml") || lower.endsWith("package.json")) {
    return "Dependencies";
  }
  return undefined;
}

const LAYER_ORDER: Record<FlowLayer, number> = {
  Contracts: 0,
  Core: 1,
  UI: 2,
  Tests: 3,
  Config: 4,
};

/**
 * Parse a unified `git diff` into layer-ordered mobile review cards (`Contracts → Core → UI → Tests → Config`).
 */
export function parseUnifiedDiff(raw: string): DiffFileCard[] {
  if (!raw || !raw.trim()) return [];
  const cards: DiffFileCard[] = [];
  const lines = raw.split(/\r?\n/);

  let current: DiffFileCard | null = null;
  let currentHunk: DiffHunk | null = null;
  let oldLine = 0;
  let newLine = 0;

  const pushCurrent = () => {
    if (current) {
      cards.push(current);
      current = null;
      currentHunk = null;
    }
  };

  for (const line of lines) {
    if (line.startsWith("diff --git ")) {
      pushCurrent();
      const match = /^diff --git a\/(.+?) b\/(.+)$/.exec(line);
      const oldPath = match?.[1];
      const path = match?.[2] ?? line.slice("diff --git ".length).trim();
      current = {
        path,
        oldPath: oldPath && oldPath !== path ? oldPath : undefined,
        additions: 0,
        deletions: 0,
        layer: classifyFlowLayer(path),
        riskTag: detectRiskTag(path),
        hunks: [],
      };
      continue;
    }

    if (!current) continue;

    if (line.startsWith("+++ b/")) {
      const nextPath = line.slice(6).trim();
      if (nextPath && nextPath !== "/dev/null") {
        current.path = nextPath;
        current.layer = classifyFlowLayer(nextPath);
        current.riskTag = detectRiskTag(nextPath);
      }
      continue;
    }
    if (line.startsWith("--- ") || line.startsWith("index ") || line.startsWith("new file") || line.startsWith("deleted file")) {
      continue;
    }

    const hunkMatch = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/.exec(line);
    if (hunkMatch) {
      oldLine = Number(hunkMatch[1]);
      newLine = Number(hunkMatch[2]);
      currentHunk = {
        header: line,
        oldStart: oldLine,
        newStart: newLine,
        lines: [],
      };
      current.hunks.push(currentHunk);
      continue;
    }

    if (!currentHunk) continue;

    let entry: DiffLine;
    if (line.startsWith("+")) {
      current.additions += 1;
      entry = { kind: "add", text: line.slice(1), newLine: newLine++ };
    } else if (line.startsWith("-")) {
      current.deletions += 1;
      entry = { kind: "del", text: line.slice(1), oldLine: oldLine++ };
    } else if (line.startsWith("\\")) {
      entry = { kind: "meta", text: line };
    } else {
      entry = {
        kind: "context",
        text: line.startsWith(" ") ? line.slice(1) : line,
        oldLine: oldLine++,
        newLine: newLine++,
      };
    }
    currentHunk.lines.push(entry);
  }

  pushCurrent();
  cards.sort(
    (a, b) =>
      LAYER_ORDER[a.layer] - LAYER_ORDER[b.layer] || a.path.localeCompare(b.path)
  );
  return cards;
}
