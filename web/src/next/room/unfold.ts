import { useCallback, useEffect, useLayoutEffect, useState, type RefObject } from "react";
import { useStore } from "../store/clientStore";
import { isWorldBusy } from "../world/busy";

/** Enough turns to fill most views. */
const FIRST = 3;
const STEP = 2;
/** The camera and the sheet are on their way for this long at least. */
const SETTLE_MS = 350;
const LOOK_AGAIN_MS = 120;

/** How many of the newest turns to show next. */
export function nextTurns(shown: number, all: number): number {
  return shown + STEP >= all ? Infinity : shown + STEP;
}

/**
 * A room opens with the turns that fill the view, so building the ones above never holds up the flight to it.
 * Those follow once the camera has landed, a few at a time, or at once when the person moves up.
 * `hold` runs before turns go in above, so the reader's place can be kept.
 */
export function useUnfold(
  botId: string,
  ids: readonly string[],
  whole: boolean,
  scroller: RefObject<HTMLElement | null>,
  column: RefObject<HTMLElement | null>,
  hold: () => void,
): { ids: readonly string[]; done: boolean; unfold: () => void } {
  const [open, setOpen] = useState({ botId, turns: FIRST });
  const turns = open.botId === botId ? open.turns : FIRST;
  const count = ids.length;
  const done = whole || turns >= count;
  // A turn whose text is still on its way says nothing yet about the room it will take.
  // Once unfolded, short-circuit in O(1) so completed rooms stop scanning sessionDetails on every store tick.
  const loaded = useStore(
    useCallback((s) => done || ids.slice(-turns).every((id) => Boolean(s.sessionDetails[id])), [done, ids, turns]),
  );

  const show = useCallback((next: number) => {
    hold();
    setOpen({ botId, turns: next });
  }, [botId, hold]);
  const unfold = useCallback(() => show(Infinity), [show]);

  // Short turns leave room at the top. It is filled before anything is painted.
  useLayoutEffect(() => {
    if (done || !loaded || !scroller.current || !column.current) return;
    if (column.current.offsetHeight < scroller.current.clientHeight * 1.25) show(nextTurns(turns, count));
  }, [done, loaded, turns, count, show, scroller, column]);

  useEffect(() => {
    // Once everything has been shown, later turns and older pages are shown as they come.
    if (count > 0 && done && turns !== Infinity) return void setOpen({ botId, turns: Infinity });
    const el = scroller.current;
    if (done || !el) return;
    const more = () => {
      if (isWorldBusy()) timer = window.setTimeout(more, LOOK_AGAIN_MS);
      else show(nextTurns(turns, count));
    };
    let timer = window.setTimeout(more, turns > FIRST ? 32 : SETTLE_MS);
    const up = (e: Event) => {
      if (!(e instanceof WheelEvent) || e.deltaY < 0) unfold();
    };
    const kinds = ["wheel", "touchstart", "pointerdown", "keydown"] as const;
    for (const kind of kinds) el.addEventListener(kind, up, { passive: true });
    return () => {
      window.clearTimeout(timer);
      for (const kind of kinds) el.removeEventListener(kind, up);
    };
  }, [botId, done, turns, count, show, unfold, scroller]);

  return { ids: done ? ids : ids.slice(-turns), done, unfold };
}
