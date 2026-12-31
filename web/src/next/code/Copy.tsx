import { useEffect, useRef, useState } from "react";
import { Check, Copy as Icon } from "lucide-react";
import { complain } from "./codeStore";

/** Copies something, and says so where it was pressed. */
export function Copy({ text, what }: { text: string | (() => string); what: string }) {
  const [done, setDone] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = () => navigator.clipboard.writeText(typeof text === "string" ? text : text()).then(() => {
    setDone(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setDone(false), 1500);
  }, (e) => complain(e, "It could not be copied."));
  return <button type="button" className="tm-icon-btn tm-code-copy" data-done={done || undefined} aria-label={done ? "Copied" : `Copy ${what}`} data-tip="Copy" onClick={() => void copy()}>{done ? <Check size={13} strokeWidth={2.2} aria-hidden /> : <Icon size={13} aria-hidden />}</button>;
}
