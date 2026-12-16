import { useEffect, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  ExternalLink,
  FileSpreadsheet,
  FileText,
  Maximize2,
  Presentation,
  Sparkles,
  X,
} from "lucide-react";
import { api, type DocArtifact } from "../api";
import { toast } from "../overlay";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function KindIcon({ kind }: { kind: string }) {
  if (kind === "pptx") return <Presentation size={15} strokeWidth={1.7} aria-hidden />;
  if (kind === "xlsx") return <FileSpreadsheet size={15} strokeWidth={1.7} aria-hidden />;
  return <FileText size={15} strokeWidth={1.7} aria-hidden />;
}

export function DocPreviewCard({
  artifact,
  onRevisePage,
}: {
  artifact: DocArtifact;
  onRevisePage?: (pageNumber: number, artifact: DocArtifact) => void;
}) {
  const [pageIdx, setPageIdx] = useState(0);
  const [lightbox, setLightbox] = useState(false);
  const [opening, setOpening] = useState(false);

  const pages = artifact.preview_urls ?? [];
  const total = pages.length;
  const safeIdx = Math.min(pageIdx, Math.max(0, total - 1));
  const currentUrl = total > 0 ? api.computerDocAssetUrl(pages[safeIdx]!) : null;
  const downloadUrl = api.computerDocAssetUrl(artifact.download_url);
  const unitLabel = artifact.kind === "pptx" ? "Slide" : "Page";
  const savedPath = artifact.desktop_path || artifact.path;

  const prev = () => setPageIdx((i) => (i > 0 ? i - 1 : Math.max(0, total - 1)));
  const next = () => setPageIdx((i) => (i + 1 < total ? i + 1 : 0));

  useEffect(() => {
    if (!lightbox) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setLightbox(false);
      } else if (e.key === "ArrowLeft" && total > 1) {
        e.preventDefault();
        setPageIdx((i) => (i > 0 ? i - 1 : total - 1));
      } else if (e.key === "ArrowRight" && total > 1) {
        e.preventDefault();
        setPageIdx((i) => (i + 1 < total ? i + 1 : 0));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [lightbox, total]);

  const openLocal = async () => {
    setOpening(true);
    try {
      const res = await api.openComputerDoc(artifact.id);
      toast("Opened locally", res.path);
    } catch (err) {
      toast(err instanceof Error ? err.message : "Could not open file");
    } finally {
      setOpening(false);
    }
  };

  return (
    <>
      <div className="comp-doc-card">
        <div className="comp-doc-head">
          <div className="comp-doc-title-wrap">
            <span className="comp-doc-icon">
              <KindIcon kind={artifact.kind} />
            </span>
            <div className="comp-doc-title-meta">
              <div className="comp-doc-name clip" title={artifact.filename}>
                {artifact.filename}
              </div>
              <div className="comp-doc-sub mono">
                <span>{artifact.kind.toUpperCase()}</span>
                {total > 0 && (
                  <span>
                    {total} {total === 1 ? unitLabel.toLowerCase() : `${unitLabel.toLowerCase()}s`}
                  </span>
                )}
                <span>{formatBytes(artifact.size_bytes)}</span>
                {artifact.source === "edited" && <span>edited</span>}
              </div>
            </div>
          </div>

          <div className="comp-doc-actions">
            {onRevisePage && total > 0 && (
              <button
                type="button"
                className="ghost small"
                onClick={() => onRevisePage(safeIdx + 1, artifact)}
                title={`Ask bot to revise ${unitLabel} ${safeIdx + 1}`}
                data-testid="doc-revise-page-btn"
              >
                <Sparkles size={12} /> Revise {unitLabel} {safeIdx + 1}
              </button>
            )}
            {total > 0 && (
              <button
                type="button"
                className="ghost small"
                onClick={() => setLightbox(true)}
                title="Fullscreen preview"
              >
                <Maximize2 size={12} /> Preview
              </button>
            )}
            <button
              type="button"
              className="ghost small comp-doc-desktop-open"
              disabled={opening}
              onClick={() => void openLocal()}
              title="Open file in your desktop app (LibreOffice)"
            >
              <ExternalLink size={12} /> {opening ? "Opening…" : "Open"}
            </button>
            <a
              className="comp-doc-dl-btn small"
              href={downloadUrl}
              download={artifact.filename}
              title={`Download ${artifact.filename}`}
            >
              <Download size={12} /> Download
            </a>
          </div>
        </div>

        {currentUrl && (
          <div className={`comp-doc-stage ${artifact.kind === "pptx" ? "is-slide" : "is-doc"}`}>
            <button
              type="button"
              className="comp-doc-stage-img-btn"
              onClick={() => setLightbox(true)}
              title="Click for fullscreen preview"
            >
              <img
                src={currentUrl}
                alt={`${artifact.filename} ${unitLabel} ${safeIdx + 1}`}
                loading="lazy"
              />
            </button>

            {total > 1 && (
              <div className="comp-doc-nav">
                <button
                  type="button"
                  className="comp-doc-nav-btn"
                  onClick={prev}
                  aria-label={`Previous ${unitLabel.toLowerCase()}`}
                >
                  <ChevronLeft size={14} />
                </button>
                <span className="comp-doc-counter mono">
                  {unitLabel} {safeIdx + 1} / {total}
                </span>
                <button
                  type="button"
                  className="comp-doc-nav-btn"
                  onClick={next}
                  aria-label={`Next ${unitLabel.toLowerCase()}`}
                >
                  <ChevronRight size={14} />
                </button>
              </div>
            )}

            {total > 1 && (
              <div className="comp-doc-thumbs" role="tablist" aria-label="Slide and page thumbnails">
                {pages.map((url, idx) => (
                  <button
                    key={url}
                    type="button"
                    role="tab"
                    aria-selected={idx === safeIdx}
                    className={`comp-doc-thumb ${idx === safeIdx ? "is-active" : ""}`}
                    onClick={() => setPageIdx(idx)}
                    title={`${unitLabel} ${idx + 1}`}
                  >
                    <img
                      src={api.computerDocAssetUrl(url)}
                      alt={`${unitLabel} ${idx + 1} thumbnail`}
                      loading="lazy"
                    />
                    <span className="comp-doc-thumb-num mono">{idx + 1}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}

        <div className="comp-doc-foot mono">
          <span className="clip" title={savedPath}>
            {savedPath}
          </span>
          <button
            type="button"
            className="ghost small"
            onClick={() => {
              void navigator.clipboard.writeText(savedPath);
              toast("File path copied");
            }}
            title="Copy saved file path"
          >
            <Copy size={11} />
          </button>
        </div>
      </div>

      {lightbox && currentUrl && (
        <div
          className="comp-doc-lightbox"
          role="dialog"
          aria-modal="true"
          aria-label={`Preview ${artifact.filename}`}
          onClick={() => setLightbox(false)}
        >
          <div className="comp-doc-lightbox-inner" onClick={(e) => e.stopPropagation()}>
            <div className="comp-doc-lightbox-head">
              <div className="row gap small">
                <KindIcon kind={artifact.kind} />
                <span className="strong">{artifact.filename}</span>
                {total > 1 && (
                  <span className="muted mono">
                    {unitLabel} {safeIdx + 1} / {total}
                  </span>
                )}
              </div>
              <div className="row gap">
                {onRevisePage && total > 0 && (
                  <button
                    type="button"
                    className="primary small"
                    onClick={() => {
                      setLightbox(false);
                      onRevisePage(safeIdx + 1, artifact);
                    }}
                  >
                    <Sparkles size={12} /> Revise {unitLabel} {safeIdx + 1}
                  </button>
                )}
                <a className="comp-doc-dl-btn small" href={downloadUrl} download={artifact.filename}>
                  <Download size={12} /> Download
                </a>
                <button
                  type="button"
                  className="comp-icon-btn"
                  onClick={() => setLightbox(false)}
                  aria-label="Close preview"
                >
                  <X size={15} />
                </button>
              </div>
            </div>

            <div className="comp-doc-lightbox-stage">
              {total > 1 && (
                <button
                  type="button"
                  className="comp-doc-lb-arrow is-left"
                  onClick={prev}
                  aria-label="Previous"
                >
                  <ChevronLeft size={18} />
                </button>
              )}
              <img src={currentUrl} alt={`${artifact.filename} ${unitLabel} ${safeIdx + 1}`} />
              {total > 1 && (
                <button
                  type="button"
                  className="comp-doc-lb-arrow is-right"
                  onClick={next}
                  aria-label="Next"
                >
                  <ChevronRight size={18} />
                </button>
              )}
            </div>

            {total > 1 && (
              <div className="comp-doc-thumbs is-lightbox">
                {pages.map((url, idx) => (
                  <button
                    key={url}
                    type="button"
                    className={`comp-doc-thumb ${idx === safeIdx ? "is-active" : ""}`}
                    onClick={() => setPageIdx(idx)}
                  >
                    <img
                      src={api.computerDocAssetUrl(url)}
                      alt={`${unitLabel} ${idx + 1}`}
                      loading="lazy"
                    />
                    <span className="comp-doc-thumb-num mono">{idx + 1}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </>
  );
}
