import { store } from "../store/clientStore";
import { code, type CodeThread } from "./codeApi";
import { codeStore, complain } from "./codeStore";
import type { MenuItem } from "./Menu";
import { wakeTimes, wakeWords } from "./snoozeTimes";

export function snooze(thread: CodeThread, at: number | null): Promise<void> {
  return code.change(thread.id, { sleeps: at }).then((t) => {
    codeStore.put(t);
    if (at) store.pushNotice(`“${t.title}” comes back ${wakeWords(at)}, or when it needs you.`, "info", { label: "Undo", run: () => void snooze(t, null) });
  }, (e) => complain(e, "That could not be saved."));
}

export const snoozeItems = (thread: CodeThread): MenuItem[] => wakeTimes().map((w) => ({ label: w.label, run: () => void snooze(thread, Math.round(w.at.getTime() / 1000)) }));
