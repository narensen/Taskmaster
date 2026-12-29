import { QUICK, Spring } from "../src/next/motion/spring";
import { calm } from "./feel";

/** How far the app has stepped back behind a sheet: 0 in front, 1 behind. It follows the sheet, so it follows the finger. */
const app = new Spring(0, (p) => {
  const el = document.querySelector<HTMLElement>(".cloud-app");
  if (!el) return;
  const at = Math.max(0, p / 100);
  el.style.transform = at > 0.002 ? `translateY(${(at * 12).toFixed(2)}px) scale(${(1 - at * 0.06).toFixed(4)})` : "";
  el.style.borderRadius = at > 0.002 ? "30px" : "";
});
const sheets = new Map<object, number>();

/** 0 to 1 for one sheet. With several open, the furthest up counts. */
export function stepBack(sheet: object, by: number) {
  if (calm()) return;
  sheets.set(sheet, by);
  app.hold(Math.min(1, Math.max(...sheets.values())) * 100);
}
export function stepUp(sheet: object) {
  if (!sheets.delete(sheet)) return;
  const left = Math.max(0, ...sheets.values()) * 100;
  if (Math.abs(app.value - left) < 0.5 || document.hidden) app.hold(left);
  else app.to(left, QUICK);
}
