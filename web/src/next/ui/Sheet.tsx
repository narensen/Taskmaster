import { X } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";
import "./sheet.css";

/** A small window of the app's own, over the page. Escape and a press beside it close it. */
export function Sheet({ title, lead, onClose, children, foot, testId }: { title: string; lead?: ReactNode; onClose: () => void; children: ReactNode; foot?: ReactNode; testId?: string }) {
  const box = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const el = box.current;
    el?.showModal();
    return () => el?.close();
  }, []);
  return (
    <dialog
      ref={box}
      className="tm-sheet"
      aria-label={title}
      data-testid={testId}
      onCancel={(e) => { e.preventDefault(); onClose(); }}
      onPointerDown={(e) => { if (e.target === box.current) onClose(); }}
      onKeyDown={(e) => e.stopPropagation()}
    >
      <div className="tm-sheet-in">
        <header className="tm-sheet-head">
          <h2>{title}</h2>
          <button type="button" className="tm-icon-btn" aria-label="Close" onClick={onClose}><X size={16} aria-hidden /></button>
        </header>
        <div className="tm-sheet-body">
          {lead && <p className="tm-sheet-lead">{lead}</p>}
          {children}
        </div>
        {foot && <footer className="tm-sheet-foot">{foot}</footer>}
      </div>
    </dialog>
  );
}
