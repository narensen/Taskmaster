const MARK = "Went on while you were away: ";

/** The questions AFK Mode answered, from a job's checkpoints. The daemon writes them (`went_on`). */
export function withoutYou(milestones?: { text: string }[]): string[] {
  return (milestones ?? []).filter((m) => m.text.startsWith(MARK)).map((m) => m.text.slice(MARK.length));
}
