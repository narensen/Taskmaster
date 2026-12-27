import { useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useBack } from "./layers";
import { useSheetDismiss } from "./sheet";

/** Everything that comes up from the bottom edge. Drag it down, tap outside, or press back to put it away. */
export function Sheet({ title, close, children, className = "", action }: {
  title: string;
  close: () => void;
  children: ReactNode;
  className?: string;
  action?: ReactNode;
}) {
  const sheet = useRef<HTMLElement>(null);
  const veil = useRef<HTMLDivElement>(null);
  useSheetDismiss(sheet, veil, close);
  useBack(true, close);
  return createPortal(
    <div className="cloud-veil" ref={veil}>
      <section className={"cloud-sheet " + className} role="dialog" aria-label={title} aria-modal="true" ref={sheet}>
        <div className="sheet-grip" aria-hidden="true" />
        <header>
          <h2>{title}</h2>
          {action}
          <button type="button" className="ph-quiet" onClick={close}>Close</button>
        </header>
        <div className="ph-sheet-body">{children}</div>
      </section>
    </div>,
    document.querySelector(".cloud") ?? document.body,
  );
}
