import type { MouseEvent, ReactNode } from "react";
import {
  Bot,
  FileCode2,
  FileDiff,
  Globe,
  Search,
  ShieldCheck,
  SquareTerminal,
} from "lucide-react";
import { Link } from "../router";
import "./SemanticLink.css";

export type SemanticLinkKind = "agent" | "file" | "runtime";

export interface SemanticLinkProps {
  kind: SemanticLinkKind;
  label: string;
  /** Optional secondary plain-text detail (e.g., "running", "L12-18", "390x844"). */
  meta?: string;
  /** Optional sub-icon hint: e.g. "diff", "preview", "terminal", "research", "review". */
  variant?: "agent" | "research" | "review" | "test" | "file" | "diff" | "terminal" | "preview";
  /** True only when the target represents a failed run/agent/check (uses red accent). */
  failed?: boolean;
  /** Route href when rendered as a link (keeps deep links intact). */
  to?: string;
  /** Click handler; when provided alongside `to`, prevents default navigation unless modified-clicked. */
  onClick?: (e: MouseEvent<HTMLElement>) => void;
  title?: string;
  className?: string;
  testId?: string;
  children?: ReactNode;
}

function SemanticIcon({ kind, variant }: { kind: SemanticLinkKind; variant?: SemanticLinkProps["variant"] }) {
  const Icon =
    variant === "research"
      ? Search
      : variant === "review"
        ? ShieldCheck
        : variant === "test" || variant === "terminal"
          ? SquareTerminal
          : variant === "preview"
            ? Globe
            : variant === "diff"
              ? FileDiff
              : variant === "file"
                ? FileCode2
                : kind === "agent"
                  ? Bot
                  : kind === "file"
                    ? FileCode2
                    : SquareTerminal;
  return (
    <span className="tm-sem-link-ico" aria-hidden="true">
      <Icon size={13} strokeWidth={1.8} />
    </span>
  );
}

export function SemanticLink({
  kind,
  label,
  meta,
  variant,
  failed,
  to,
  onClick,
  title,
  className = "",
  testId,
  children,
}: SemanticLinkProps) {
  const cls = [
    "tm-sem-link",
    failed ? "tm-sem-link--failed" : `tm-sem-link--${kind}`,
    className,
  ]
    .filter(Boolean)
    .join(" ");

  const inner = (
    <>
      <SemanticIcon kind={kind} variant={variant} />
      <span className="tm-sem-link-label">{label}</span>
      {meta && <span className="tm-sem-link-meta">{meta}</span>}
      {children}
    </>
  );

  if (to) {
    return (
      <Link
        to={to}
        className={cls}
        title={title ?? label}
        data-semantic-kind={kind}
        data-semantic-failed={failed ? "true" : undefined}
        data-testid={testId}
        onClick={(e) => {
          if (onClick && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey && e.button === 0) {
            e.preventDefault();
            onClick(e);
          }
        }}
      >
        {inner}
      </Link>
    );
  }

  return (
    <button
      type="button"
      className={cls}
      title={title ?? label}
      data-semantic-kind={kind}
      data-semantic-failed={failed ? "true" : undefined}
      data-testid={testId}
      onClick={(e) => onClick?.(e)}
    >
      {inner}
    </button>
  );
}
