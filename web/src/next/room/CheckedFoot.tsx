import { memo, useId, useState, type ReactNode } from "react";
import { Check, ChevronRight, CircleAlert, CircleQuestionMark } from "lucide-react";
import type { CheckState } from "../store/humanize";

const WORD: Record<CheckState, string> = { confirmed: "Confirmed", missing: "Missing", unknown: "Unclear" };
const GLYPH = { confirmed: Check, missing: CircleAlert, unknown: CircleQuestionMark };

/** The foot of a reply: what was looked at after the work. Anything missing is said without a tap. */
export const CheckedFoot = memo(function CheckedFoot({ items, children }: { items: { text: string; state: CheckState }[]; children?: ReactNode }) {
  const [open, setOpen] = useState(false);
  const listId = useId();
  const count = (state: CheckState) => items.filter((i) => i.state === state).length;
  const missing = count("missing");
  const unknown = count("unknown");
  const worst: CheckState = missing ? "missing" : unknown ? "unknown" : "confirmed";
  const Glyph = GLYPH[worst];
  const label = ["Checked", missing && `${missing} missing`, unknown && `${unknown} unclear`].filter(Boolean).join(", ");
  const shown = open ? items : items.filter((i) => i.state === "missing");
  const line = (
    <>
      <Glyph size={14} strokeWidth={1.9} aria-hidden />
      <span>{label}</span>
    </>
  );

  return (
    <>
      <div className="tm-reply-foot">
        {items.length === 0 ? null : missing === items.length ? (
          <p className={`tm-checked is-${worst}`} style={{ margin: 0 }} data-testid="checked-line">{line}</p>
        ) : (
          <button
            type="button"
            className={`tm-checked is-${worst}`}
            aria-expanded={open}
            aria-controls={listId}
            onClick={() => setOpen((v) => !v)}
            data-testid="checked-line"
          >
            {line}
            <ChevronRight size={13} className={`tm-chev ${open ? "is-open" : ""}`} aria-hidden />
          </button>
        )}
        {children}
      </div>
      {items.length > 0 && (
        <ul id={listId} className="tm-checked-list" hidden={shown.length === 0} data-testid="checked-list">
          {shown.map((item) => (
            <li key={`${item.state}:${item.text}`} className={`is-${item.state}`}>
              <span className="tm-checked-state">{WORD[item.state]}</span>
              <span>{item.text}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
});
