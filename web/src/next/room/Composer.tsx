import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { ArrowUp, ChevronUp, Mic, MicOff, Moon, Paperclip, Square, X } from "lucide-react";
import { api, type BrowseEntry, type DocArtifact } from "../../api";
import type { VoiceController, VoicePhase } from "../../voice";
import { store, useStore } from "../store/clientStore";
import { filesAreHere } from "../ui/filesHere";

const FilePicker = lazy(() => import("../ui/FilePicker").then((m) => ({ default: m.FilePicker })));
const MAX_FILE_BYTES = 25 * 1024 * 1024;

const DRAFT_PREFIX = "taskmaster.next.draft.v1:";
const DRAFT_SAVE_DEBOUNCE_MS = 300;

function readSavedDraft(botId: string): string {
  if (typeof localStorage === "undefined") return "";
  try {
    return localStorage.getItem(`${DRAFT_PREFIX}${botId}`) ?? "";
  } catch {
    return "";
  }
}

function writeSavedDraft(botId: string, value: string): void {
  if (typeof localStorage === "undefined") return;
  try {
    const key = `${DRAFT_PREFIX}${botId}`;
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch {
    // Ignore storage quota or private mode failures.
  }
}

const ComposerBar = memo(function ComposerBar({
  uploading,
  isRunning,
  runningSessionId,
  voicePhase,
  canSend,
  afk,
  onAfk,
  onPickFile,
  onToggleVoice,
  onStop,
}: {
  uploading: boolean;
  isRunning: boolean;
  runningSessionId: string | null;
  voicePhase: VoicePhase;
  canSend: boolean;
  afk: boolean;
  onAfk: () => void;
  onPickFile: () => void;
  onToggleVoice: () => void;
  onStop: () => void;
}) {
  return (
    <div className="tm-composer-bar">
      <div className="tm-composer-left">
        <button
          type="button"
          className="tm-icon-btn"
          aria-label="Attach file"
          data-tip="Attach file"
          disabled={uploading || isRunning}
          onClick={onPickFile}
        >
          <Paperclip size={16} strokeWidth={1.7} aria-hidden />
        </button>
        <button
          type="button"
          className={`tm-icon-btn ${voicePhase === "listening" ? "is-recording" : ""}`}
          aria-label={voicePhase === "listening" ? "Stop voice input" : "Voice input"}
          data-tip={voicePhase === "listening" ? "Stop listening" : "Dictate"}
          onClick={onToggleVoice}
        >
          {voicePhase === "listening" ? (
            <MicOff size={16} strokeWidth={1.7} aria-hidden />
          ) : (
            <Mic size={16} strokeWidth={1.7} aria-hidden />
          )}
        </button>
        <button
          type="button"
          className="tm-afk-btn"
          aria-pressed={afk}
          aria-label="AFK Mode"
          data-tip={afk ? "I’m back" : "Finish without asking me"}
          onClick={onAfk}
          data-testid="afk-toggle"
        >
          <Moon size={14} strokeWidth={1.8} aria-hidden />
          <span>AFK</span>
        </button>
      </div>

      <div className="tm-composer-right">
        {isRunning && runningSessionId && (
          <button
            type="button"
            className="tm-btn-subtle tm-stop-btn"
            onClick={onStop}
            data-testid="composer-stop-btn"
          >
            <Square size={12} strokeWidth={2} aria-hidden />
            <span>Stop</span>
          </button>
        )}
        <button
          type="submit"
          className="tm-btn-accent tm-send-btn"
          disabled={!canSend}
          aria-label={isRunning ? "Add to the running work" : "Send message"}
          data-testid="composer-send-btn"
        >
          <ArrowUp size={15} strokeWidth={2} aria-hidden />
          <span>{isRunning ? "Add" : "Send"}</span>
        </button>
      </div>
    </div>
  );
});

/** Newer messages stand below the work, so the end of the chat looks finished while the bot still works. */
const WorkAbove = memo(function WorkAbove({ sessionId, botName, onShow }: { sessionId: string; botName: string; onShow: (id: string) => void }) {
  const task = useStore(useCallback((s) => s.sessions.find((x) => x.id === sessionId)?.task.split("\n")[0]?.trim() ?? "", [sessionId]));
  return (
    <button type="button" className="tm-work-above" onClick={() => onShow(sessionId)} data-testid="work-above">
      <span className="tm-work-above-text">{botName} is still working{task ? ` on “${task}”` : ""}</span>
      <span className="tm-work-above-go">Show <ChevronUp size={14} aria-hidden /></span>
    </button>
  );
});

export const Composer = memo(function Composer({
  botId,
  botName,
  runningSessionId,
  workAbove,
  onShowWork,
  afk,
  inputRef,
  fillDraftRef,
}: {
  botId: string;
  botName: string;
  afk: boolean;
  runningSessionId: string | null;
  workAbove: boolean;
  onShowWork: (sessionId: string) => void;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  fillDraftRef?: React.MutableRefObject<((next: string) => void) | null>;
}) {
  const [draft, setDraft] = useState(() => readSavedDraft(botId));
  const [sending, setSending] = useState(false);
  const [uploading, setUploading] = useState(false);
  const [attached, setAttached] = useState<DocArtifact[]>([]);
  const [voicePhase, setVoicePhase] = useState<VoicePhase>("idle");
  const [interim, setInterim] = useState("");
  const fileRef = useRef<HTMLInputElement>(null);
  const voiceRef = useRef<VoiceController | null>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const botIdRef = useRef(botId);
  const prevDraftRef = useRef("");
  const lastHeightRef = useRef(0);
  const baseHeightRef = useRef(0);

  // Switch drafts when changing bots and persist across webview reloads (debounced off the typing hot path).
  useEffect(() => {
    if (botIdRef.current !== botId) {
      writeSavedDraft(botIdRef.current, draftRef.current);
      botIdRef.current = botId;
      setDraft(readSavedDraft(botId));
    }
  }, [botId]);

  useEffect(() => {
    const timer = window.setTimeout(() => writeSavedDraft(botId, draft), DRAFT_SAVE_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [botId, draft]);

  useEffect(() => {
    const flush = () => writeSavedDraft(botIdRef.current, draftRef.current);
    window.addEventListener("pagehide", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      flush();
    };
  }, []);

  useEffect(() => {
    if (!fillDraftRef) return;
    fillDraftRef.current = setDraft;
    return () => {
      if (fillDraftRef.current === setDraft) fillDraftRef.current = null;
    };
  }, [fillDraftRef]);

  useEffect(() => () => {
    voiceRef.current?.dispose();
    voiceRef.current = null;
  }, []);

  // 1 mounted composer × ~25 keystrokes/sec while typing.
  // One height read each, and no reset to "auto" while the text only grows.
  useLayoutEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    const prev = prevDraftRef.current;
    prevDraftRef.current = draft;

    if (!draft) {
      if (lastHeightRef.current !== 0) {
        el.style.height = "";
        lastHeightRef.current = 0;
      }
      return;
    }

    if (baseHeightRef.current === 0) baseHeightRef.current = el.clientHeight || 26;
    const base = baseHeightRef.current;

    const grew = draft.length >= prev.length && draft.startsWith(prev);
    if (grew || lastHeightRef.current <= base) {
      const next = Math.min(el.scrollHeight, 168);
      if (next > Math.max(lastHeightRef.current, base)) {
        el.style.height = `${next}px`;
        lastHeightRef.current = next;
      }
      return;
    }

    // Expanded multi-line text may have shrunk, so measure natural height once.
    el.style.height = "auto";
    const next = Math.min(el.scrollHeight, 168);
    el.style.height = `${next}px`;
    lastHeightRef.current = next;
  }, [draft, inputRef]);

  const ensureVoice = async (): Promise<VoiceController> => {
    if (voiceRef.current) return voiceRef.current;
    const { VoiceController: Ctor } = await import("../../voice");
    const vc = new Ctor({
      onPhase: setVoicePhase,
      onInterim: setInterim,
      onTranscript: (text) => {
        setInterim("");
        const clean = text.trim();
        if (!clean) return;
        const next = draftRef.current.trim() ? `${draftRef.current.trim()} ${clean}` : clean;
        setDraft(next);
        inputRef.current?.focus();
      },
      onError: (msg) => store.pushNotice(msg, "error"),
    });
    voiceRef.current = vc;
    return vc;
  };

  const uploadFiles = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    setUploading(true);
    try {
      for (const file of Array.from(files)) {
        if (file.size > MAX_FILE_BYTES) {
          store.pushNotice(`${file.name} is over the 25 MB limit.`, "error");
          continue;
        }
        const b64 = await new Promise<string>((resolve, reject) => {
          const reader = new FileReader();
          reader.onload = () => {
            const raw = String(reader.result ?? "");
            const idx = raw.indexOf(",");
            resolve(idx >= 0 ? raw.slice(idx + 1) : raw);
          };
          reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
          reader.readAsDataURL(file);
        });
        const uploaded = await api.uploadComputerFile({ name: file.name, data_base64: b64 });
        setAttached((prev) => [...prev.filter((d) => d.id !== uploaded.id), uploaded]);
      }
    } catch (err) {
      store.pushNotice(err instanceof Error ? err.message : "Could not attach file.", "error");
    } finally {
      setUploading(false);
      if (fileRef.current) fileRef.current.value = "";
    }
  };

  const submit = async () => {
    const text = draft.trim();
    if (!text || sending) return;
    setSending(true);
    const ids = attached.map((d) => d.id);
    setDraft("");
    writeSavedDraft(botId, "");
    const ok = await store.sendMessage(botId, text, ids);
    // The box stays open while a message goes out, so keep what was written or added meanwhile.
    if (ok) setAttached((now) => now.filter((d) => !ids.includes(d.id)));
    else {
      const here = botIdRef.current === botId;
      const since = (here ? draftRef.current : readSavedDraft(botId)).trim();
      const back = since ? `${text}\n${since}` : text;
      if (here) setDraft(back);
      writeSavedDraft(botId, back);
    }
    setSending(false);
    requestAnimationFrame(() => {
      const active = document.activeElement;
      if (!active || active === document.body || active === inputRef.current) {
        inputRef.current?.focus();
      }
    });
  };

  const onFormSubmit = (e: FormEvent) => {
    e.preventDefault();
    void submit();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submit();
    }
  };

  const [picking, setPicking] = useState(false);
  const closePicker = useCallback(() => {
    setPicking(false);
    // The page behind a window takes focus only once the window is gone.
    requestAnimationFrame(() => inputRef.current?.focus());
  }, [inputRef]);
  const systemPicker = useCallback(() => {
    setPicking(false);
    fileRef.current?.click();
  }, []);
  const onPickFile = useCallback(() => {
    if (filesAreHere()) setPicking(true);
    else fileRef.current?.click();
  }, []);
  const attachPicked = useCallback(async (files: BrowseEntry[]) => {
    closePicker();
    setUploading(true);
    for (const file of files) {
      try {
        const doc = await api.pickComputerFile(file.path);
        setAttached((prev) => [...prev.filter((d) => d.id !== doc.id), doc]);
      } catch (err) {
        store.pushNotice(err instanceof Error ? err.message : `Could not attach ${file.name}.`, "error");
      }
    }
    setUploading(false);
  }, [closePicker]);

  const voicePhaseRef = useRef(voicePhase);
  voicePhaseRef.current = voicePhase;
  const onToggleVoice = useCallback(() => {
    void (async () => {
      const vc = await ensureVoice();
      if (voicePhaseRef.current === "listening") {
        await vc.stopListening();
      } else if (voicePhaseRef.current === "speaking") {
        vc.stopSpeaking();
      } else {
        await vc.startListening({ autoVad: false });
      }
    })();
  }, []);

  const onStop = useCallback(() => {
    if (runningSessionId) void store.stopSession(runningSessionId);
  }, [runningSessionId]);

  const onAfk = useCallback(() => void store.setAfk(botId, !afk), [botId, afk]);

  const isRunning = Boolean(runningSessionId);
  const canSend = !sending && draft.trim().length > 0;

  return (
    <form className="tm-composer" onSubmit={onFormSubmit} data-testid="room-composer">
      {(attached.length > 0 || voicePhase !== "idle" || interim) && (
        <div className="tm-composer-strip">
          {attached.map((doc) => (
            <span key={doc.id} className="tm-attached-item">
              <span>{doc.filename}</span>
              <button
                type="button"
                aria-label={`Remove ${doc.filename}`}
                onClick={() => setAttached((prev) => prev.filter((d) => d.id !== doc.id))}
              >
                <X size={12} aria-hidden />
              </button>
            </span>
          ))}
          {voicePhase === "listening" && <span className="tm-voice-note">Listening… {interim}</span>}
          {voicePhase === "processing" && <span className="tm-voice-note">Transcribing…</span>}
        </div>
      )}

      {workAbove && runningSessionId && <WorkAbove sessionId={runningSessionId} botName={botName} onShow={onShowWork} />}

      {afk && (
        <p className="tm-afk-line" role="status" data-testid="afk-line">
          {isRunning ? `${botName} goes on until it’s done.` : `Give ${botName} a goal and leave.`} It only asks about payments and secrets.
        </p>
      )}

      <div className={`tm-composer-box ${afk ? "is-afk" : ""}`}>
        <textarea
          ref={inputRef}
          rows={1}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKeyDown}
          aria-label={isRunning ? `Add to what ${botName} is doing` : `Message ${botName}`}
          placeholder={isRunning ? `Add something while ${botName} works…` : afk ? "What should be done when you’re back?" : `Message ${botName}…`}
          data-testid="composer-input"
        />

        <input ref={fileRef} type="file" multiple hidden onChange={(e) => void uploadFiles(e.target.files)} />
        <ComposerBar
          uploading={uploading}
          isRunning={isRunning}
          runningSessionId={runningSessionId}
          voicePhase={voicePhase}
          canSend={canSend}
          afk={afk}
          onAfk={onAfk}
          onPickFile={onPickFile}
          onToggleVoice={onToggleVoice}
          onStop={onStop}
        />
      </div>
      {picking && (
        <Suspense fallback={null}>
          <FilePicker title="Attach files" action="Attach" multiple maxBytes={MAX_FILE_BYTES} onPick={(files) => void attachPicked(files)} onClose={closePicker} onSystem={systemPicker} />
        </Suspense>
      )}
    </form>
  );
});
