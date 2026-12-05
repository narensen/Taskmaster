import { useState } from "react";
import { Check, Code2, Copy, Download, ExternalLink } from "lucide-react";
import type { UiPreviewCard } from "../api";
import { toast } from "../overlay";

export function MuseCanvasPanel({ previews }: { previews: UiPreviewCard[] }) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [showCode, setShowCode] = useState(false);
  const [copied, setCopied] = useState(false);

  if (previews.length === 0) {
    return (
      <div className="comp-drawer-placeholder small muted" data-testid="muse-canvas-empty">
        No interactive previews yet. Ask any bot to design a dashboard, interactive mockup, chart,
        or HTML widget via <code>render_ui_preview</code> and it will appear live here.
      </div>
    );
  }

  const active =
    previews.find((p) => p.id === selectedId) ?? previews[previews.length - 1]!;

  const copyHtml = () => {
    void navigator.clipboard?.writeText(active.html).then(
      () => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1600);
        toast("Canvas HTML copied");
      },
      () => {},
    );
  };

  const downloadHtml = () => {
    const blob = new Blob([active.html], { type: "text/html;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${(active.title || "muse-canvas").toLowerCase().replace(/[^a-z0-9]+/g, "-")}.html`;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  const popOut = () => {
    const blob = new Blob([active.html], { type: "text/html;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    window.open(url, "_blank", "noopener,noreferrer");
  };

  return (
    <div className="comp-canvas-panel" data-testid="muse-canvas-panel">
      <div className="comp-canvas-head row between gap wrap">
        <div className="comp-logs-filters">
          {previews.map((p) => (
            <button
              key={p.id}
              type="button"
              className={`comp-log-chip ${p.id === active.id ? "is-on" : ""}`}
              onClick={() => setSelectedId(p.id)}
              title={p.title}
            >
              {p.title || "Preview"}
            </button>
          ))}
        </div>
        <div className="row gap small">
          <button
            type="button"
            className={`ghost small ${showCode ? "is-on" : ""}`}
            onClick={() => setShowCode((v) => !v)}
            title="Inspect HTML source"
          >
            <Code2 size={12} /> {showCode ? "View Render" : "Source"}
          </button>
          <button type="button" className="ghost small" onClick={copyHtml} title="Copy HTML">
            {copied ? <Check size={12} /> : <Copy size={12} />} {copied ? "Copied" : "Copy"}
          </button>
          <button type="button" className="ghost small" onClick={downloadHtml} title="Download HTML">
            <Download size={12} />
          </button>
          <button type="button" className="ghost small" onClick={popOut} title="Open in new tab">
            <ExternalLink size={12} />
          </button>
        </div>
      </div>

      {showCode ? (
        <pre className="comp-md-pre mono comp-canvas-code">
          <code>{active.html}</code>
        </pre>
      ) : (
        <div className="comp-canvas-stage">
          <iframe
            key={active.id}
            title={active.title || "Muse interactive preview"}
            sandbox="allow-scripts"
            srcDoc={active.html}
            className="comp-canvas-iframe"
            style={{ height: Math.max(260, Math.min(active.height ?? 480, 900)) }}
          />
        </div>
      )}
    </div>
  );
}
