/** Opens a bot's settings menu at a place on the screen, from wherever the bot is shown. */
export interface MenuAt {
  id: string;
  x: number;
  y: number;
}
let show: ((at: MenuAt) => void) | null = null;

export function onBotMenu(fn: (at: MenuAt) => void) {
  show = fn;
  return () => {
    if (show === fn) show = null;
  };
}

export const openBotMenu = (id: string, x: number, y: number) => show?.({ id, x, y });

/** For `onContextMenu`: a right click, a long press, or the menu key, which has no pointer to go by. */
export function botMenuFrom(id: string, e: { preventDefault(): void; clientX: number; clientY: number; currentTarget: Element }) {
  e.preventDefault();
  const box = e.currentTarget.getBoundingClientRect();
  const inside = e.clientX >= box.left && e.clientX <= box.right && e.clientY >= box.top && e.clientY <= box.bottom;
  openBotMenu(id, inside ? e.clientX : box.left + 24, inside ? e.clientY : box.bottom - 4);
}
