import { useEffect, useState } from "react";
import { api, type RsiDraft, type RsiReportResponse } from "../api";
import { useSettings } from "../query";

export interface RsiPromptProps {
  kind: "run" | "review" | "manual";
  run?: string;
  review?: string;
  error?: string;
  /** Compact strip vs standalone card */
  compact?: boolean;
}

function dismissKey(props: RsiPromptProps): string {
  const err = (props.error ?? "").slice(0, 120);
  return `taskmaster.rsi.dismissed.${props.kind}:${props.run ?? props.review ?? "global"}:${err}`;
}

export function RsiPrompt(props: RsiPromptProps) {
  const settings = useSettings();
  const askOnError = settings.data?.rsi?.ask_on_error ?? true;
  const storageKey = dismissKey(props);

  const [dismissed, setDismissed] = useState<boolean>(() => {
    try {
      return sessionStorage.getItem(storageKey) === "1";
    } catch {
      return false;
    }
  });
  const [stage, setStage] = useState<"ask" | "loading" | "preview" | "submitting" | "done">("ask");
  const [draft, setDraft] = useState<RsiDraft | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [created, setCreated] = useState<RsiReportResponse | null>(null);

  useEffect(() => {
    try {
      setDismissed(sessionStorage.getItem(storageKey) === "1");
    } catch {
      setDismissed(false);
    }
    setStage("ask");
    setDraft(null);
    setCreated(null);
    setErr(null);
  }, [storageKey]);

  if (!askOnError || dismissed) {
    return null;
  }

  const openPreview = async () => {
    setStage("loading");
    setErr(null);
    try {
      const next = await api.rsiDraft({
        kind: props.kind,
        run: props.run,
        review: props.review,
        error: props.error,
      });
      setDraft(next);
      setTitle(next.title);
      setBody(next.body);
      setStage("preview");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setStage("ask");
    }
  };

  const dismiss = () => {
    try {
      sessionStorage.setItem(storageKey, "1");
    } catch {
      // ignore storage errors
    }
    setDismissed(true);
  };

  const submit = async () => {
    if (!draft) return;
    setStage("submitting");
    setErr(null);
    try {
      const resp = await api.rsiReport({
        repo: draft.repo,
        title: title.trim(),
        body: body.trim(),
        labels: draft.labels,
        consent: true,
      });
      setCreated(resp);
      setStage("done");
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setStage("preview");
    }
  };

  const targetRepo = draft?.repo || settings.data?.rsi?.repo?.trim() || "narensen/Taskmaster";

  return (
    <div
      className={`rsi-prompt${props.compact ? " rsi-compact" : ""}`}
      data-testid="rsi-prompt"
      role="region"
      aria-label="True RSI issue prompt"
    >
      {stage === "ask" && (
        <div className="rsi-ask">
          <div className="rsi-ask-copy">
            <strong>Pull a GitHub issue for this error?</strong>
            <span className="muted small">
              Taskmaster can draft a redacted issue on <span className="mono">{targetRepo}</span> for your review. Nothing is submitted without confirmation.
            </span>
          </div>
          {err && <p className="error-line small">{err}</p>}
          <div className="flow-actions">
            <button type="button" className="small" data-testid="rsi-open" onClick={() => void openPreview()}>
              Review &amp; pull issue…
            </button>
            <button type="button" className="ghost small" data-testid="rsi-dismiss" onClick={dismiss}>
              Dismiss
            </button>
          </div>
        </div>
      )}

      {stage === "loading" && (
        <div className="rsi-ask">
          <span className="muted small">Preparing redacted GitHub issue preview…</span>
        </div>
      )}

      {(stage === "preview" || stage === "submitting") && draft && (
        <div className="rsi-preview" data-testid="rsi-preview">
          <div className="rsi-preview-head">
            <div>
              <strong>GitHub issue preview</strong>{" "}
              <span className="mono small muted">→ {draft.repo}</span>
            </div>
            <span className="muted small">Tokens, keys, and home paths are scrubbed</span>
          </div>
          <label className="rsi-field">
            <span className="small muted">Issue title</span>
            <input
              type="text"
              data-testid="rsi-title"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              disabled={stage === "submitting"}
            />
          </label>
          <label className="rsi-field">
            <span className="small muted">Issue description</span>
            <textarea
              rows={8}
              data-testid="rsi-body"
              value={body}
              onChange={(e) => setBody(e.target.value)}
              disabled={stage === "submitting"}
            />
          </label>
          {err && <p className="error-line small">{err}</p>}
          <div className="flow-actions">
            {draft.can_post ? (
              <>
                <button
                  type="button"
                  className="primary small"
                  data-testid="rsi-submit"
                  disabled={stage === "submitting" || !title.trim() || !body.trim()}
                  onClick={() => void submit()}
                >
                  {stage === "submitting" ? "Creating issue…" : "Confirm & create GitHub issue"}
                </button>
                <a
                  href={draft.github_url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="btn small ghost"
                  data-testid="rsi-github-url"
                >
                  Open in GitHub
                </a>
              </>
            ) : (
              <a
                href={draft.github_url}
                target="_blank"
                rel="noopener noreferrer"
                className="btn primary small"
                data-testid="rsi-github-url"
              >
                Open pre-filled issue on GitHub
              </a>
            )}
            <button
              type="button"
              className="ghost small"
              data-testid="rsi-cancel"
              disabled={stage === "submitting"}
              onClick={() => {
                setStage("ask");
                setErr(null);
              }}
            >
              Cancel
            </button>
          </div>
        </div>
      )}

      {stage === "done" && created && (
        <div className="rsi-done" data-testid="rsi-created">
          <strong>Issue created on {created.repo}:</strong>{" "}
          <a href={created.url} target="_blank" rel="noopener noreferrer" className="mono">
            {created.url}
          </a>
        </div>
      )}
    </div>
  );
}
