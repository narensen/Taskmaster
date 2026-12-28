/** Set while `scripts/play.sh` builds the app for Google Play. Updates then come from the store alone. */
export const PLAY = process.env.EXPO_PUBLIC_PLAY === "1";
/** For a full-screen panel. The build for Play draws to the edges, and a panel without this gets grey bars there. */
export const TO_THE_EDGE = PLAY ? { statusBarTranslucent: true, navigationBarTranslucent: true } : {};
/** Where a report about a bot's reply goes, and whom the privacy page names. Given at build time. */
export const CONTACT = process.env.EXPO_PUBLIC_CONTACT ?? "";
/** A web address that takes reports, so nobody has to leave the app. Mail is used without it. */
export const REPORT_URL = process.env.EXPO_PUBLIC_REPORT_URL ?? "";

export interface Report { reason: string; note: string; text: string }

export async function sendReport(raw: unknown, openMail: (url: string) => Promise<unknown>, post: typeof fetch = fetch): Promise<"sent" | "mail"> {
  const given = (raw ?? {}) as Partial<Record<keyof Report, unknown>>;
  const cut = (value: unknown, most: number) => (typeof value === "string" ? value.trim().slice(0, most) : "");
  const report: Report = { reason: cut(given.reason, 80), note: cut(given.note, 1000), text: cut(given.text, 4000) };
  if (!report.reason) throw new Error("Choose what is wrong with the reply.");
  if (REPORT_URL) {
    const res = await post(REPORT_URL, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(report) });
    if (!res.ok) throw new Error("The report didn’t go through. Try again.");
    return "sent";
  }
  if (!CONTACT) throw new Error("This build has no address for reports.");
  // A mail app takes only so much in a link.
  const body = `What is wrong: ${report.reason}\n${report.note ? report.note + "\n" : ""}\nThe reply:\n${report.text.slice(0, 1500)}`;
  await openMail(`mailto:${CONTACT}?subject=${encodeURIComponent("Taskmaster: report a reply")}&body=${encodeURIComponent(body)}`);
  return "mail";
}
