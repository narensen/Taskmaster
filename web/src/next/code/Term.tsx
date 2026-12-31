import { useEffect, useState } from "react";
import { api } from "../../api";
import { TerminalSession } from "../../terminal/Xterm";
import { says } from "./codeStore";

/** The shell of each thread. It runs on while the person is elsewhere, and is there when they come back. */
const shells = new Map<string, Promise<string>>();

function shellOf(threadId: string): Promise<string> {
  let had = shells.get(threadId);
  if (!had) {
    had = api.openTerminal(90, 24, { thread_id: threadId }).then((t) => t.id);
    had.catch(() => shells.delete(threadId));
    shells.set(threadId, had);
  }
  return had;
}

export function Term({ threadId }: { threadId: string }) {
  const [id, setId] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [nth, setNth] = useState(0);
  const [over, setOver] = useState(false);
  useEffect(() => {
    let live = true;
    setId(null);
    setOver(false);
    setProblem(null);
    shellOf(threadId).then((t) => live && setId(t), (e) => live && setProblem(says(e, "The terminal did not open.")));
    return () => { live = false; };
  }, [threadId, nth]);
  const again = () => { shells.delete(threadId); setNth(nth + 1); };
  return (
    // `shell` is where the terminal's own theme reads its colours from. It is dark in both themes.
    <div className="tm-code-term shell" data-testid="code-terminal">
      {problem && <p>{problem} <button type="button" className="tm-btn-text" onClick={again}>Try again</button></p>}
      {id && <TerminalSession key={id} id={id} active={!over} onExit={() => setOver(true)} />}
      {over && <p>The shell ended. <button type="button" className="tm-btn-text" onClick={again}>Start a new one</button></p>}
    </div>
  );
}
