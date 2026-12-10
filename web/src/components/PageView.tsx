import { useState } from "react";
import { ChevronDown, ChevronRight, ExternalLink, FileText, X } from "lucide-react";
import type { BotPage } from "../api";

export function PageView({
  page,
  onClose,
}: {
  page: BotPage;
  onClose: () => void;
}) {
  const [sourcesOpen, setSourcesOpen] = useState(false);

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

      {page.body_markdown && (
        <div className="bot-page-body small">
          {page.body_markdown.split(/\n{2,}/).map((para, idx) => (
            <p key={idx} className="bot-page-para">
              {para}
            </p>
          ))}
        </div>
      )}

      {page.tables && page.tables.length > 0 && (
        <div className="bot-page-tables">
          {page.tables.map((tbl, idx) => (
            <div key={idx} className="bot-page-table-wrap">
              {tbl.title && <div className="strong small">{tbl.title}</div>}
              <table className="table small">
                {tbl.headers.length > 0 && (
                  <thead>
                    <tr>
                      {tbl.headers.map((h, i) => (
                        <th key={i}>{h}</th>
                      ))}
                    </tr>
                  </thead>
                )}
                <tbody>
                  {tbl.rows.map((row, ri) => (
                    <tr key={ri}>
                      {row.map((cell, ci) => (
                        <td key={ci}>{cell}</td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ))}
        </div>
      )}

      {page.sources && page.sources.length > 0 && (
        <div className="bot-page-sources">
          <button
            type="button"
            className="bot-page-sources-toggle small"
            onClick={() => setSourcesOpen((v) => !v)}
          >
            {sourcesOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
            <span>Sources ({page.sources.length})</span>
          </button>
          {sourcesOpen && (
            <ul className="bot-page-source-list small">
              {page.sources.map((src, i) => (
                <li key={i}>
                  {src.url ? (
                    <a href={src.url} target="_blank" rel="noopener noreferrer">
                      {src.title || src.url} <ExternalLink size={11} aria-hidden />
                    </a>
                  ) : (
                    <span>{src.title}</span>
                  )}
                  {src.snippet && <div className="muted small">{src.snippet}</div>}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}
