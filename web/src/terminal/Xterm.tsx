// One xterm.js view. `TerminalSession` drives a shell on the daemon's PTY; `Transcript`
// writes a fixed text (a worker's commands and their output) and takes no input.

import { useEffect, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api, followTerminal } from "../api";
import { usePrefs } from "../prefs";
import { terminalTheme } from "./theme";

const FONT = '"Ubuntu Mono", ui-monospace, monospace';

function make(theme: "dark" | "light", input: boolean): Terminal {
  return new Terminal({
    fontFamily: FONT,
    fontSize: 12.5,
    lineHeight: 1.25,
    cursorBlink: input,
    cursorStyle: "bar",
    cursorWidth: 2,
    disableStdin: !input,
    allowProposedApi: false,
    scrollback: 5000,
    theme: terminalTheme(theme),
    convertEol: !input,
    smoothScrollDuration: 0,
  });
}

function useFit(term: React.MutableRefObject<Terminal | null>, fit: React.MutableRefObject<FitAddon | null>, host: React.RefObject<HTMLDivElement | null>, onSize?: (cols: number, rows: number) => void) {
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (!el.offsetWidth || !el.offsetHeight || !fit.current || !term.current) return;
        fit.current.fit();
        onSize?.(term.current.cols, term.current.rows);
      });
    });
    observer.observe(el);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  }, [term, fit, host, onSize]);
}

/** Something in a terminal one can press. */
export type TerminalLink = { url: string } | { path: string; line: number };
const URL_IN = /https?:\/\/[^\s"'<>`)\]]+[^\s"'<>`)\].,:;!?]/g;
// Only with a line, as in a stack trace: a name with a dot in it is not always a file.
const PLACE_IN = /((?:~|\.{1,2})?\/?(?:[\w@.+-]+\/)*[\w@+-][\w@.+-]*\.[A-Za-z]\w{0,7})(?::|\()(\d+)/g;

/** Places and addresses in one line of text, by where they stand in it. */
export function linksIn(text: string): { from: number; to: number; link: TerminalLink }[] {
  const urls = [...text.matchAll(URL_IN)].map((m) => ({ from: m.index, to: m.index + m[0].length, link: { url: m[0] } }));
  const files = [...text.matchAll(PLACE_IN)].map((m) => ({ from: m.index, to: m.index + m[1]!.length + 1 + m[2]!.length, link: { path: m[1]!, line: Number(m[2]) } }));
  return [...urls, ...files.filter((f) => !urls.some((u) => f.from < u.to && f.to > u.from))];
}

/** Imperative handle for reading selected text, searching output, or reading recent terminal lines. */
export interface TerminalSessionHandle {
  getSelection(): string;
  getRecentOutput(maxLines?: number): string;
  findMatches(query: string): { line: number; text: string }[];
  scrollToLine(line: number): void;
  selectLine(line: number): void;
  focus(): void;
}

/**
 * A live shell. It reconnects from the last byte it saw, so hiding the drawer or losing the
 * stream never repeats or drops output. `active` focuses it.
 */
export function TerminalSession({
  id,
  active,
  onExit,
  onAltScreen,
  onLink,
  handleRef,
}: {
  id: string;
  active: boolean;
  onExit: (code: number | null) => void;
  /** A full-screen program (an editor, a pager) took the screen, or gave it back. */
  onAltScreen?: (on: boolean) => void;
  /** Addresses, and files with a line, can be pressed. */
  onLink?: (link: TerminalLink) => void;
  handleRef?: React.MutableRefObject<TerminalSessionHandle | null>;
}) {
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const { theme } = usePrefs();
  const exitRef = useRef(onExit);
  exitRef.current = onExit;
  const altRef = useRef(onAltScreen);
  altRef.current = onAltScreen;
  const linkRef = useRef(onLink);
  linkRef.current = onLink;

  useEffect(() => {
    const t = make(theme, true);
    const f = new FitAddon();
    t.loadAddon(f);
    t.open(host.current!);
    term.current = t;
    fit.current = f;
    if (handleRef) {
      handleRef.current = {
        getSelection: () => t.getSelection(),
        getRecentOutput: (maxLines = 40) => {
          const buf = t.buffer.active;
          const total = buf.length;
          const lines: string[] = [];
          for (let i = Math.max(0, total - maxLines); i < total; i++) {
            const row = buf.getLine(i);
            if (!row) continue;
            const text = row.translateToString(true);
            if (row.isWrapped && lines.length > 0) {
              lines[lines.length - 1] += text;
            } else {
              lines.push(text);
            }
          }
          while (lines.length > 0 && !lines[lines.length - 1]!.trim()) lines.pop();
          while (lines.length > 0 && !lines[0]!.trim()) lines.shift();
          return lines.join("\n");
        },
        findMatches: (query: string) => {
          const needle = query.trim().toLowerCase();
          if (!needle) return [];
          const buf = t.buffer.active;
          const total = buf.length;
          const matches: { line: number; text: string }[] = [];
          let logicalStart = 0;
          let acc = "";
          const flush = () => {
            if (acc && acc.toLowerCase().includes(needle)) {
              matches.push({ line: logicalStart, text: acc });
            }
          };
          for (let i = 0; i < total; i++) {
            const row = buf.getLine(i);
            if (!row) continue;
            const seg = row.translateToString(true);
            if (row.isWrapped && acc.length > 0) {
              acc += seg;
            } else {
              flush();
              logicalStart = i;
              acc = seg;
            }
          }
          flush();
          return matches;
        },
        scrollToLine: (line: number) => {
          t.scrollToLine(Math.max(0, line));
        },
        selectLine: (line: number) => {
          t.scrollToLine(Math.max(0, line));
          t.selectLines(line, line);
        },
        focus: () => t.focus(),
      };
    }
    try {
      f.fit();
    } catch {
      // Hidden at mount: fitted on the first resize.
    }
    if (linkRef.current) t.registerLinkProvider({
      provideLinks: (y, give) => {
        const text = t.buffer.active.getLine(y - 1)?.translateToString(true) ?? "";
        const found = linksIn(text);
        give(found.length ? found.map(({ from, to, link }) => ({ text: text.slice(from, to), range: { start: { x: from + 1, y }, end: { x: to, y } }, activate: () => linkRef.current?.(link) })) : undefined);
      },
    });
    // Keystrokes in one frame go as one request.
    let pending = "";
    let timer = 0;
    const flush = () => {
      timer = 0;
      const data = pending;
      pending = "";
      if (data) void api.terminalInput(id, data).catch(() => undefined);
    };
    const alt = t.buffer.onBufferChange((buffer) => altRef.current?.(buffer.type === "alternate"));
    const typed = t.onData((data) => {
      pending += data;
      if (!timer) timer = window.setTimeout(flush, 4);
    });
    let offset = 0;
    let stop: (() => void) | null = null;
    let closed = false;
    let reconnect = 0;
    const connect = () => {
      if (closed) return;
      stop = followTerminal(id, offset, {
        data: (bytes, end) => {
          offset = end;
          t.write(bytes);
        },
        exit: (code) => {
          t.write(`\r\n\x1b[2m[the shell ended${code !== null ? ` with ${code}` : ""}]\x1b[0m\r\n`);
          exitRef.current(code);
        },
        lost: () => {
          if (!closed) {
            if (reconnect) window.clearTimeout(reconnect);
            reconnect = window.setTimeout(connect, 800);
          }
        },
      });
    };
    connect();
    return () => {
      closed = true;
      if (reconnect) window.clearTimeout(reconnect);
      stop?.();
      typed.dispose();
      alt.dispose();
      if (timer) window.clearTimeout(timer);
      t.dispose();
      term.current = null;
      if (handleRef) handleRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  useEffect(() => {
    if (term.current) term.current.options.theme = terminalTheme(theme);
  }, [theme]);

  useEffect(() => {
    if (active) requestAnimationFrame(() => term.current?.focus());
  }, [active]);

  const sent = useRef("");
  useFit(term, fit, host, (cols, rows) => {
    const key = `${cols}x${rows}`;
    if (key === sent.current) return;
    sent.current = key;
    void api.resizeTerminal(id, cols, rows).catch(() => undefined);
  });

  return <div ref={host} className="xterm-host" data-terminal={id} />;
}

/** Read-only: writes `text` and what is appended to it. */
export function Transcript({ text, label }: { text: string; label: string }) {
  const host = useRef<HTMLDivElement>(null);
  const term = useRef<Terminal | null>(null);
  const fit = useRef<FitAddon | null>(null);
  const written = useRef(0);
  const { theme } = usePrefs();
  useEffect(() => {
    const t = make(theme, false);
    const f = new FitAddon();
    t.loadAddon(f);
    t.open(host.current!);
    term.current = t;
    fit.current = f;
    written.current = 0;
    return () => {
      t.dispose();
      term.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    const t = term.current;
    if (!t) return;
    if (text.length < written.current) {
      t.reset();
      written.current = 0;
    }
    // Only what is new is written: a growing transcript never redraws.
    t.write(text.slice(written.current));
    written.current = text.length;
  }, [text]);
  useEffect(() => {
    if (term.current) term.current.options.theme = terminalTheme(theme);
  }, [theme]);
  useFit(term, fit, host);
  return <div ref={host} className="xterm-host transcript" role="log" aria-label={label} />;
}
