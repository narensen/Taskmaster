import { useState } from "react";
import { ChevronDown, ChevronRight, ExternalLink, FileText, X } from "lucide-react";
import type { BotPage } from "../api";
import { BotMarkdown } from "./BotMarkdown";

function safeExternalUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (/^https?:\/\/\S+$/i.test(trimmed)) return trimmed;
  return null;
}

export function PageView({
  page,
  onClose,
}: {
  page: BotPage;
  onClose: () => void;
}) {
  const [citationsOpen, setCitationsOpen] = useState(false);

  return (
    <div className="bot-page-reader" data-testid={`bot-page-${page.id}`}>
      <div className="bot-page-head row between gap">
        <div className="row gap small">
          <FileText size={14} aria-hidden />
          <h3 className="bot-page-title">{page.title}</h3>
        </div>
        <div className="row gap small">
          <span className="mono small muted">Private · Local</span>
          <button
            type="button"
            className="comp-icon-btn"
            onClick={onClose}
            aria-label="Close Page"
          >
            <X size={14} />
          </button>
        </div>
      </div>

      {page.summary && <p className="bot-page-summary small muted">{page.summary}</p>}

      {page.markdown && (
        <div className="bot-page-body small">
          <BotMarkdown text={page.markdown} />
        </div>
      )}

      {page.citations && page.citations.length > 0 && (
        <div className="bot-page-sources">
          <button
            type="button"
            className="bot-page-sources-toggle small"
            onClick={() => setCitationsOpen((v) => !v)}
          >
            {citationsOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
            <span>Sources ({page.citations.length})</span>
          </button>
          {citationsOpen && (
            <ul className="bot-page-source-list small">
              {page.citations.map((cit, i) => {
                const href = safeExternalUrl(cit);
                return (
                  <li key={i}>
                    {href ? (
                      <a href={href} target="_blank" rel="noopener noreferrer">
                        {cit} <ExternalLink size={11} aria-hidden />
                      </a>
                    ) : (
                      <span>{cit}</span>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
