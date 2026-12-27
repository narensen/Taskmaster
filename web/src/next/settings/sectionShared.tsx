import { Component, useEffect, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";

/** Plain, quiet loading state shared by all Settings sections. */
export function SectionLoading({ label }: { label: string }) {
  return (
    <p className="tm-settings-state" role="status" data-testid="section-loading">
      {label}
    </p>
  );
}

/** Calm error message with a Retry action, shown whenever a section load fails. */
export function SectionError({
  message,
  onRetry,
}: {
  message: string;
  onRetry?: () => void;
}) {
  return (
    <div className="tm-settings-error" role="alert" data-testid="section-error">
      <span>{message}</span>
      {onRetry && (
        <button type="button" className="tm-btn-subtle" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}

/** An older or half-started service may leave a list out. The page shows what did arrive. */
export function listOf<T>(value: T[] | null | undefined): T[] {
  return Array.isArray(value) ? value : [];
}

/** Keeps a broken section to itself, so the rest of Settings stays usable. */
export class SectionGuard extends Component<{ label: string; children: ReactNode }, { broken: boolean }> {
  state = { broken: false };
  static getDerivedStateFromError() {
    return { broken: true };
  }
  render() {
    if (!this.state.broken) return this.props.children;
    // A full reload also recovers from a part of the app that failed to download.
    return <SectionError message={`${this.props.label} couldn’t open.`} onRetry={() => window.location.reload()} />;
  }
}

/** Quiet empty state with a primary line and optional guidance. */
export function SectionEmpty({
  title,
  detail,
  testId = "section-empty",
}: {
  title: string;
  detail?: string;
  testId?: string;
}) {
  return (
    <div className="tm-settings-empty" data-testid={testId}>
      <p>{title}</p>
      {detail && <p className="tm-settings-empty-sub">{detail}</p>}
    </div>
  );
}

/** Accessible toggle switch that follows the new shell's tokens and 44 px phone targets. */
export function SettingSwitch({
  checked,
  disabled,
  label,
  onChange,
  testId,
}: {
  checked: boolean;
  disabled?: boolean;
  label: string;
  onChange: (next: boolean) => void;
  testId?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      className={`tm-switch ${checked ? "is-on" : ""}`}
      onClick={() => onChange(!checked)}
      data-testid={testId}
    >
      <span className="tm-switch-thumb" aria-hidden />
    </button>
  );
}

/** In-place confirmation row (no modals) for destructive or disconnecting actions. */
export function InlineConfirm({
  prompt,
  confirmLabel,
  busy,
  onConfirm,
  onCancel,
  testId,
}: {
  prompt: string;
  confirmLabel: string;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
  testId?: string;
}) {
  return (
    <div className="tm-inline-confirm" role="alert" data-testid={testId}>
      <span className="tm-inline-confirm-text">{prompt}</span>
      <div className="tm-inline-confirm-actions">
        <button
          type="button"
          className="tm-btn-text is-danger"
          disabled={busy}
          onClick={onConfirm}
        >
          {busy ? "Working…" : confirmLabel}
        </button>
        <button type="button" className="tm-btn-text" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
      </div>
    </div>
  );
}

/** One-click clipboard copy button with brief confirmation text. */
export function CopyAction({
  text,
  label = "Copy",
  ariaLabel,
  onCopied,
  testId,
}: {
  text: string;
  label?: string;
  ariaLabel?: string;
  onCopied?: () => void;
  testId?: string;
}) {
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const t = window.setTimeout(() => setCopied(false), 1800);
    return () => window.clearTimeout(t);
  }, [copied]);

  const runCopy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      onCopied?.();
    } catch {
      // Clipboard API may be unavailable in restricted contexts.
    }
  };

  return (
    <button
      type="button"
      className="tm-btn-subtle"
      aria-label={ariaLabel ?? label}
      onClick={() => void runCopy()}
      data-testid={testId}
    >
      {copied ? <Check size={13} strokeWidth={1.8} aria-hidden /> : <Copy size={13} strokeWidth={1.7} aria-hidden />}
      <span>{copied ? "Copied" : label}</span>
    </button>
  );
}

/** Standard subsection block inside a Settings page. */
export function SettingSubsection({
  title,
  description,
  actions,
  children,
  testId,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
  children: ReactNode;
  testId?: string;
}) {
  return (
    <div className="tm-settings-sub" data-testid={testId}>
      <div className="tm-settings-sub-head">
        <div className="tm-settings-sub-titles">
          <h2 className="tm-settings-sub-title">{title}</h2>
          {description && <p className="tm-settings-sub-desc">{description}</p>}
        </div>
        {actions && <div className="tm-settings-sub-actions">{actions}</div>}
      </div>
      {children}
    </div>
  );
}
