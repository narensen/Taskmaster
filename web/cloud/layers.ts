import { useEffect, useRef } from "react";
import { native } from "./embedded";

/** What is open on top of the first screen, newest last. Android's back button closes the newest. */
const open: (() => void)[] = [];
const tell = () => native("depth", open.length);

window.tmBack = () => open[open.length - 1]?.();

export function useBack(active: boolean, close: () => void) {
  const now = useRef(close);
  now.current = close;
  useEffect(() => {
    if (!active) return;
    const layer = () => now.current();
    open.push(layer);
    tell();
    return () => {
      open.splice(open.indexOf(layer), 1);
      tell();
    };
  }, [active]);
}
