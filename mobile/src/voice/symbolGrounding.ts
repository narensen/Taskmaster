export interface RepoSymbolIndex {
  files: string[];
  stems: Map<string, string>;
}

/**
 * Build a lightweight repository symbol/path index from `/api/files` so spoken phrases
 * like "open code diff tsx" or "fix api rs" snap cleanly to real repository paths.
 */
export function buildRepoSymbolIndex(files: string[]): RepoSymbolIndex {
  const stems = new Map<string, string>();
  for (const path of files) {
    const base = path.split("/").pop() ?? path;
    const normalizedFull = base.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();
    if (normalizedFull && !stems.has(normalizedFull)) {
      stems.set(normalizedFull, path);
    }
    const stem = base.replace(/\.[^.]+$/, "");
    const spoken = stem
      .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
      .replace(/[-_]+/g, " ")
      .toLowerCase()
      .trim();
    if (spoken.length >= 4 && !stems.has(spoken)) {
      stems.set(spoken, path);
    }
  }
  return { files, stems };
}

/**
 * Ground a raw speech-to-text transcript against repository paths & symbol stems.
 * Returns the grounded transcript plus the matched file hints attached for agent context.
 */
export function groundVoiceTranscript(
  transcript: string,
  index: RepoSymbolIndex
): { text: string; matchedPaths: string[] } {
  const trimmed = transcript.trim();
  if (!trimmed || index.stems.size === 0) {
    return { text: trimmed, matchedPaths: [] };
  }
  const lower = trimmed.toLowerCase().replace(/[^a-z0-9]+/g, " ");
  const matched: string[] = [];
  for (const [spoken, path] of index.stems.entries()) {
    if (spoken.length < 4) continue;
    if (
      lower.includes(` ${spoken} `) ||
      lower.startsWith(`${spoken} `) ||
      lower.endsWith(` ${spoken}`) ||
      lower === spoken
    ) {
      if (!matched.includes(path)) {
        matched.push(path);
      }
      if (matched.length >= 4) break;
    }
  }
  if (matched.length === 0) {
    return { text: trimmed, matchedPaths: [] };
  }
  const suffix = `\n[Referenced files: ${matched.map((p) => `\`${p}\``).join(", ")}]`;
  return { text: `${trimmed}${suffix}`, matchedPaths: matched };
}
