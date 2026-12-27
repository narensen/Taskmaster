import { useEffect, useState } from "react";
import { Copy, Minus, Square, X } from "lucide-react";
import { ownTitleBar, windowControls } from "../../desktop";

const HEADS = ".tm-room-head, .tm-page-head, .tm-settings-nav-head, .tm-settings-detail-head, .tm-window-head, .tm-rail-head, .tm-signin-wrap, .tm-crash, .tm-talk-heard";
const BUSY = "button, a, input, textarea, select, label, summary, form, [role=button]";

/** The top of the window, whatever is drawn there: under the 3D view there is no header to take hold of. */
const TOP = 52;

function movesWindow(e: MouseEvent): boolean {
  const at = e.target;
  if (e.button !== 0 || !(at instanceof Element) || at.closest(BUSY)) return false;
  if (at.closest(HEADS)) return true;
  // A window that floats over the page, such as a menu, keeps its own clicks.
  return e.clientY < TOP && !at.closest("[popover], [role=menu], [role=dialog], dialog:not(.tm-talk)");
}

/** The desktop window has no frame of its own: its top edge and every header move it, and a double click fills the screen. */
export function useWindowDrag() {
  useEffect(() => {
    if (!ownTitleBar()) return;
    document.documentElement.dataset.ownWindow = "";
    const onDown = (e: MouseEvent) => {
      if (!movesWindow(e)) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.detail === 2) windowControls.toggleMaximize();
      else windowControls.drag();
    };
    // The 3D view would turn while the window moves.
    const onPress = (e: PointerEvent) => {
      if (movesWindow(e)) e.stopPropagation();
    };
    document.addEventListener("pointerdown", onPress, true);
    document.addEventListener("mousedown", onDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPress, true);
      document.removeEventListener("mousedown", onDown, true);
      delete document.documentElement.dataset.ownWindow;
    };
  }, []);
}

/** Minimize, maximize and close, at the end of whichever header is on top. Nothing in a browser or on a Mac. */
export function WindowButtons() {
  const own = ownTitleBar();
  const [max, setMax] = useState(false);
  useEffect(() => {
    if (!own) return;
    let live = true;
    let stop: (() => void) | null = null;
    const read = () => void windowControls.isMaximized().then((v) => live && setMax(v)).catch(() => undefined);
    read();
    void windowControls.onResized(read).then((s) => (live ? (stop = s) : s())).catch(() => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, [own]);
  if (!own) return null;
  return (
    <div className="tm-win" role="group" aria-label="Window" data-testid="window-buttons">
      <button type="button" className="tm-win-btn" aria-label="Minimize" onClick={windowControls.minimize}>
        <Minus size={15} strokeWidth={1.7} aria-hidden />
      </button>
      <button type="button" className="tm-win-btn" aria-label={max ? "Restore" : "Maximize"} onClick={windowControls.toggleMaximize}>
        {max ? <Copy size={13} strokeWidth={1.7} className="tm-win-restore" aria-hidden /> : <Square size={12} strokeWidth={1.8} aria-hidden />}
      </button>
      <button type="button" className="tm-win-btn is-close" aria-label="Close window" onClick={windowControls.close}>
        <X size={16} strokeWidth={1.7} aria-hidden />
      </button>
    </div>
  );
}
