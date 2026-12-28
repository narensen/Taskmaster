import { useEffect } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { eyeInk } from "../src/next/ui/BotMark";
import { CHARACTERS } from "../src/next/ui/characters";
import { takePortrait } from "../src/next/world/portraits";
import { worldRuns } from "../src/next/world/support";
import { host, rpc } from "./embedded";
import { lookOf, type Portrait } from "./Face";

/** Raise the number when the pictures get better, so every phone takes them again. */
const KEY = "tm.phone.faces.2";
const PX = 640;

/** The drawing of a bot as a picture, for a phone that takes no 3D stills. */
async function drawn(shape: Parameters<typeof takePortrait>[0], colour: string): Promise<string | null> {
  const { backTop, backSide, back, body, front, frontSide, frontTop, eyes, pale } = CHARACTERS[shape];
  const ink = shape === "chad" ? "#FFFDF5" : pale ? "#151412" : eyeInk(colour);
  const [x, w, h] = [eyes.x ?? 24, 2.3 * eyes.scale, 4.4 * eyes.scale];
  const box = document.createElement("div");
  const root = createRoot(box);
  flushSync(() => root.render(
    <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width={PX} height={PX} fill={colour}
      style={{ "--mark-body": colour, "--mark-shade": `color-mix(in oklab, ${colour} 70%, #14110d)`, "--mark-light": `color-mix(in oklab, ${colour} 42%, #fffdf6)` } as React.CSSProperties}>
      {backSide}{backTop}{back}{body}{front}{frontSide}{frontTop}
      {[-1, 1].map((side) => <rect key={side} x={x + side * eyes.gap - w / 2} y={eyes.y - h / 2} width={w} height={h} rx={w / 2} fill={ink} />)}
    </svg>,
  ));
  const picture = new Image();
  picture.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(new XMLSerializer().serializeToString(box.firstElementChild!));
  root.unmount();
  await picture.decode();
  const canvas = Object.assign(document.createElement("canvas"), { width: PX, height: PX });
  canvas.getContext("2d")!.drawImage(picture, 0, 0);
  return canvas.toDataURL("image/png");
}

/** Gives the phone each bot's face, for notifications and calls while the app is closed. Once per bot, and again when its look changes. */
export function useFacesOnPhone(bots: Portrait[]) {
  const looks = bots.map((b) => { const l = lookOf(b); return b.id + "|" + l.shape + "|" + l.body; }).join("\n");
  useEffect(() => {
    if (!host?.faces || !looks) return;
    let alive = true;
    void (async () => {
      let given: string[] = [];
      try { given = JSON.parse(localStorage.getItem(KEY) ?? "[]") as string[]; } catch { /* given again */ }
      for (const look of looks.split("\n")) {
        if (given.includes(look)) continue;
        const [bot, shape, colour] = look.split("|") as [string, Parameters<typeof takePortrait>[0], string];
        const still = await takePortrait(shape, colour, 12_000);
        const picture = still ?? (await drawn(shape, colour).catch(() => null)) ?? "";
        if (!alive) return;
        await rpc("keepFaces", [{ bot, colour, picture }]);
        // The drawing will do for now. The next start of the app tries for the still again.
        if (!still && worldRuns()) continue;
        given = [...given.filter((x) => !x.startsWith(bot + "|")), look].slice(-60);
        localStorage.setItem(KEY, JSON.stringify(given));
      }
    })().catch(() => {});
    return () => { alive = false; };
  }, [looks]);
}
