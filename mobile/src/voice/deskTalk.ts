import type { TaskmasterClient } from "../transport/client";
import { speakable, speechPieces } from "./voiceRouting";

/** The phone's part of Talk through the computer. */
export interface DeskPhone {
  playDesk(wav: string, last: boolean): Promise<boolean>;
  /** Android's own voice, for what the computer could not say. */
  sayLive(text: string): Promise<void>;
}

/** Speaks with the computer's voice, one piece ahead. Ends early when the person talks or `alive` says so. */
export async function speakThroughDesk(client: Pick<TaskmasterClient, "synthesizeSpeech">, phone: DeskPhone, text: string, alive: () => boolean, botId?: string): Promise<void> {
  const pieces = speechPieces(speakable(text));
  const make = (i: number) => client.synthesizeSpeech(pieces[i]!, { botId }).then((r) => r.wavBase64, () => "");
  let next = pieces.length ? make(0) : undefined;
  for (let i = 0; next; i++) {
    const wav = await next;
    if (!alive()) return;
    if (!wav) return phone.sayLive(pieces.slice(i).join(" "));
    next = i + 1 < pieces.length ? make(i + 1) : undefined;
    if (!(await phone.playDesk(wav, !next)) || !alive()) return;
  }
}
