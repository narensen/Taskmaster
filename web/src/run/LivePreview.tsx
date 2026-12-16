// The run's live preview: its dev server, started on request and stopped with the run.
// Not the file preview tab (a code table); this is the running app. It always opens: the
// daemon falls back to serving the project's files when there is no dev server, or when
// the dev server dies, and says so here.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Cookie,
  Crosshair,
  ExternalLink as Out,
  Monitor,
  MonitorPlay,
  Moon,
  Network,
  PictureInPicture2,
  Play,
  RefreshCw,
  RotateCw,
  Smartphone,
  Square,
  Tablet,
  Video,
} from "lucide-react";
import { api, type PreviewCapture, type PreviewControlState, type PreviewView, type RunDetail, type SshForwardView } from "../api";
import { toast } from "../overlay";

const TONE: Record<PreviewView["state"], string> = { none: "quiet", starting: "ask", running: "good", stopped: "quiet", failed: "bad" };

const KEY_STYLES = [
  "display",
  "position",
  "color",
  "background-color",
  "font-family",
  "font-size",
  "font-weight",
  "line-height",
  "padding",
  "margin",
  "border",
  "border-radius",
  "width",
  "height",
  "gap",
] as const;

function buildCssSelector(el: Element): string {
  if (el.id) return `#${CSS.escape ? CSS.escape(el.id) : el.id}`;
  const parts: string[] = [];
  let cur: Element | null = el;
  while (cur && cur.nodeType === 1 && cur.tagName.toLowerCase() !== "html") {
    const tag = cur.tagName.toLowerCase();
    if (cur.id) {
      parts.unshift(`#${CSS.escape ? CSS.escape(cur.id) : cur.id}`);
      break;
    }
    let seg = tag;
    const cls = typeof cur.className === "string"
      ? cur.className
          .trim()
          .split(/\s+/)
          .filter((c) => c && !c.startsWith("tm-design-"))
          .slice(0, 2)
      : [];
    if (cls.length) seg += "." + cls.join(".");
    const parent: Element | null = cur.parentElement;
    if (parent) {
      const sameTag = Array.from(parent.children).filter((c) => c.tagName === cur!.tagName);
      if (sameTag.length > 1) {
        seg += `:nth-of-type(${sameTag.indexOf(cur) + 1})`;
      }
    }
    parts.unshift(seg);
    if (tag === "body") break;
    cur = parent;
  }
  return parts.join(" > ");
}

function sourceHint(el: Element): string | null {
  let cur: Element | null = el;
  while (cur) {
    for (const attr of ["data-source", "data-file", "data-source-file", "data-component-path"]) {
      const val = cur.getAttribute(attr);
      if (val && val.trim()) return val.trim();
    }
    cur = cur.parentElement;
  }
  return null;
}

function previewRoutePath(id: string, pathname: string): string {
  const prefix = `/api/runs/${encodeURIComponent(id)}/preview/proxy`;
  let rel = pathname;
  if (rel.startsWith(prefix)) rel = rel.slice(prefix.length);
  if (!rel.startsWith("/")) rel = "/" + rel;
  return rel || "/";
}

function normalizeRoute(raw?: string | null): string {
  const s = (raw ?? "/").trim();
  if (!s) return "/";
  return s.startsWith("/") ? s : `/${s}`;
}

function joinPreviewUrl(base: string, routePath: string): string {
  const cleanBase = base.replace(/\/+$/, "");
  const cleanRoute = normalizeRoute(routePath);
  return cleanRoute === "/" ? `${cleanBase}/` : `${cleanBase}${cleanRoute}`;
}

function isLoopbackHost(): boolean {
  const h = window.location.hostname;
  return h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]";
}

export function LivePreview({
  id,
  detail,
  onCapture,
  autoStart = false,
  autoStartNonce = 0,
  route,
  externalUrl,
  onClearExternalUrl,
  onRouteChange,
  onStatusChange,
}: {
  id: string;
  detail: RunDetail;
  onCapture?: (capture: PreviewCapture) => void;
  autoStart?: boolean;
  autoStartNonce?: number;
  route?: string;
  externalUrl?: string | null;
  onClearExternalUrl?: () => void;
  onRouteChange?: (route: string) => void;
  onStatusChange?: (view: PreviewView | null) => void;
}) {
  const [view, setView] = useState<PreviewView | null>(null);
  const [busy, setBusy] = useState(false);
  const [frame, setFrame] = useState(true);
  const [designMode, setDesignMode] = useState(false);
  const [designNote, setDesignNote] = useState("");
  const designNoteRef = useRef("");
  const [capturing, setCapturing] = useState(false);
  const [viewport, setViewport] = useState<"desktop" | "tablet" | "mobile">("desktop");
  const viewportRef = useRef(viewport);
  viewportRef.current = viewport;
  const [annotateOpen, setAnnotateOpen] = useState(false);
  const [annotateSelector, setAnnotateSelector] = useState("");
  const [annotateNote, setAnnotateNote] = useState("");
  const [control, setControl] = useState<PreviewControlState | null>(null);
  const [controlBusy, setControlBusy] = useState(false);
  const [pip, setPip] = useState(false);
  const [darkFilter, setDarkFilter] = useState(false);
  const [recording, setRecording] = useState(false);
  const [panelTool, setPanelTool] = useState<"none" | "cookies" | "forwards">("none");
  const [cookieJson, setCookieJson] = useState("[]");
  const [forwards, setForwards] = useState<SshForwardView[]>([]);
  const [fwdHost, setFwdHost] = useState("");
  const [fwdLocal, setFwdLocal] = useState("3000");
  const [fwdRemote, setFwdRemote] = useState("3000");
  const [reloadNonce, setReloadNonce] = useState(0);
  const [internalRoute, setInternalRoute] = useState("/");
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);
  const frameDismissedRef = useRef(false);
  const autoKeyRef = useRef("");

  const routes = useMemo(() => {
    const fromPlan = detail.plan?.pages.map((p) => ({ id: p.id, route: normalizeRoute(p.route) })) ?? [];
    const raw = fromPlan.length
      ? fromPlan
      : detail.pages.map((p) => ({ id: p.id, route: normalizeRoute(p.route) }));
    const seen = new Set<string>();
    return raw.filter((item) => {
      if (seen.has(item.route)) return false;
      seen.add(item.route);
      return true;
    });
  }, [detail]);

  useEffect(() => {
    let alive = true;
    void api.previewControl(id).then((st) => {
      if (alive) setControl(st);
    }).catch(() => undefined);
    return () => { alive = false; };
  }, [id]);

  const takeOverBrowser = async () => {
    setControlBusy(true);
    try {
      const next = await api.previewTakeover(id);
      setControl(next);
      toast("Browser control taken over", "Agent browser actions are paused until you return control.", 2800);
    } catch (err) {
      toast("Could not take over browser", err instanceof Error ? err.message : String(err));
    } finally {
      setControlBusy(false);
    }
  };

  const returnBrowserToAgent = async () => {
    setControlBusy(true);
    try {
      const next = await api.previewReturnControl(id);
      setControl(next);
      toast("Returned browser control to agent", undefined, 2400);
    } catch (err) {
      toast("Could not return control", err instanceof Error ? err.message : String(err));
    } finally {
      setControlBusy(false);
    }
  };

  const activeRoute = normalizeRoute(route ?? internalRoute);
  const selectRoute = useCallback(
    (nextRoute: string) => {
      const norm = normalizeRoute(nextRoute);
      setInternalRoute(norm);
      onRouteChange?.(norm);
      frameDismissedRef.current = false;
      setFrame(true);
    },
    [onRouteChange],
  );

  const live = view?.state === "starting" || view?.state === "running";
  const passed = detail.pages.some((p) => p.state === "passed");
  const building = (detail.phase === "planning" || detail.phase === "awaiting_approval") && !passed;
  const reason = building ? "Nothing to preview until the run has started building." : null;
  const hint = !building && detail.active ? "The run is still building: the preview shows what has passed so far." : null;

  const load = useCallback(() => {
    api.preview(id).then(setView).catch(() => {});
  }, [id]);

  useEffect(() => {
    setView(null);
    frameDismissedRef.current = false;
    setFrame(true);
    setDesignMode(false);
    setViewport("desktop");
    setReloadNonce(0);
    setInternalRoute(routes[0]?.route ?? "/");
    autoKeyRef.current = "";
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, load]);

  useEffect(() => {
    onStatusChange?.(view);
  }, [view, onStatusChange]);

  // Auto-embed once the preview server reports running unless the user explicitly collapsed it.
  useEffect(() => {
    if (view?.state === "running" && !frameDismissedRef.current) {
      setFrame(true);
    }
  }, [view?.state]);

  // Follow the server from starting to running, or to its exit.
  useEffect(() => {
    if (!live) return;
    const tick = () => {
      if (document.visibilityState === "visible") load();
    };
    const t = window.setInterval(tick, 1200);
    return () => window.clearInterval(t);
  }, [live, load]);

  const act = useCallback(
    async (action: "start" | "restart" | "stop") => {
      setBusy(true);
      try {
        const next = await (action === "start"
          ? api.startPreview(id)
          : action === "restart"
            ? api.restartPreview(id)
            : api.stopPreview(id));
        setView(next);
        if (action === "stop") {
          setFrame(false);
          setDesignMode(false);
        } else {
          frameDismissedRef.current = false;
          setFrame(true);
          if (action === "restart") setReloadNonce((n) => n + 1);
        }
      } catch (err) {
        const label =
          action === "start"
            ? "The preview did not start"
            : action === "restart"
              ? "The preview did not restart"
              : "The preview did not stop";
        toast(label, err instanceof Error ? err.message : String(err));
        load();
      } finally {
        setBusy(false);
      }
    },
    [id, load],
  );

  useEffect(() => {
    if (!view || building || busy) return;
    const key = autoStartNonce > 0 ? `nonce:${id}:${autoStartNonce}` : autoStart ? `auto:${id}` : "";
    if (!key || autoKeyRef.current === key) return;
    autoKeyRef.current = key;
    if (view.state === "none" || view.state === "stopped") {
      void act("start");
    } else if (view.state === "running") {
      frameDismissedRef.current = false;
      setFrame(true);
    }
  }, [act, autoStart, autoStartNonce, building, busy, id, view]);

  const detachDesignListeners = useCallback(() => {
    cleanupRef.current?.();
    cleanupRef.current = null;
  }, []);

  const attachDesignListeners = useCallback(() => {
    detachDesignListeners();
    if (!designMode) return;
    const iframe = iframeRef.current;
    if (!iframe) return;
    let doc: Document | null = null;
    try {
      doc = iframe.contentDocument;
    } catch {
      return;
    }
    if (!doc || !doc.body) return;

    const overlay = doc.createElement("div");
    overlay.setAttribute("data-tm-design-overlay", "true");
    overlay.style.position = "fixed";
    overlay.style.pointerEvents = "none";
    overlay.style.zIndex = "2147483647";
    overlay.style.border = "2px solid #ffffff";
    overlay.style.outline = "1px solid #111111";
    overlay.style.background = "rgba(255, 255, 255, 0.12)";
    overlay.style.boxSizing = "border-box";
    overlay.style.display = "none";
    doc.body.appendChild(overlay);

    const rectBox = doc.createElement("div");
    rectBox.setAttribute("data-tm-design-region", "true");
    rectBox.style.position = "fixed";
    rectBox.style.pointerEvents = "none";
    rectBox.style.zIndex = "2147483647";
    rectBox.style.border = "2px dashed #38bdf8";
    rectBox.style.background = "rgba(56, 189, 248, 0.14)";
    rectBox.style.boxSizing = "border-box";
    rectBox.style.display = "none";
    doc.body.appendChild(rectBox);

    let dragOrigin: { x: number; y: number } | null = null;
    let draggedRegion = false;

    const onDown = (e: MouseEvent) => {
      if (e.button !== 0 || !e.shiftKey) return;
      dragOrigin = { x: e.clientX, y: e.clientY };
      draggedRegion = false;
      rectBox.style.display = "block";
      rectBox.style.left = `${e.clientX}px`;
      rectBox.style.top = `${e.clientY}px`;
      rectBox.style.width = "0px";
      rectBox.style.height = "0px";
      e.preventDefault();
    };

    const onMove = (e: MouseEvent) => {
      if (dragOrigin) {
        const left = Math.min(dragOrigin.x, e.clientX);
        const top = Math.min(dragOrigin.y, e.clientY);
        const width = Math.abs(e.clientX - dragOrigin.x);
        const height = Math.abs(e.clientY - dragOrigin.y);
        rectBox.style.left = `${left}px`;
        rectBox.style.top = `${top}px`;
        rectBox.style.width = `${width}px`;
        rectBox.style.height = `${height}px`;
        if (width >= 14 || height >= 14) draggedRegion = true;
        return;
      }
      const target = e.target instanceof Element ? e.target : null;
      if (!target || target === overlay || target === rectBox || target === doc!.documentElement || target === doc!.body) {
        overlay.style.display = "none";
        return;
      }
      const rect = target.getBoundingClientRect();
      overlay.style.display = "block";
      overlay.style.left = `${rect.left}px`;
      overlay.style.top = `${rect.top}px`;
      overlay.style.width = `${rect.width}px`;
      overlay.style.height = `${rect.height}px`;
    };

    const onUp = (e: MouseEvent) => {
      if (!dragOrigin) return;
      const start = dragOrigin;
      dragOrigin = null;
      rectBox.style.display = "none";
      const x = Math.round(Math.min(start.x, e.clientX));
      const y = Math.round(Math.min(start.y, e.clientY));
      const width = Math.round(Math.abs(e.clientX - start.x));
      const height = Math.round(Math.abs(e.clientY - start.y));
      if (width < 14 || height < 14) {
        draggedRegion = false;
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      const target = doc!.elementFromPoint(x + width / 2, y + height / 2) ?? doc!.body;
      const selector = `${buildCssSelector(target)} [region ${width}x${height}]`;
      const path = previewRoutePath(id, doc!.location?.pathname || "/");
      const source_file = sourceHint(target);
      const note = designNoteRef.current.trim() || null;
      setCapturing(true);
      void api
        .previewCapture(id, {
          selector,
          outer_html: (target.outerHTML || "").trim().slice(0, 1200),
          styles: { width: `${width}px`, height: `${height}px` },
          path,
          source_file,
          text: (target.textContent || "").trim().slice(0, 200) || null,
          note,
          region: { x, y, width, height },
        })
        .then((capture) => {
          const vp =
            viewportRef.current === "mobile"
              ? "360x780 (mobile)"
              : viewportRef.current === "tablet"
                ? "768x1024 (tablet)"
                : "desktop";
          onCapture?.({ ...capture, viewport: vp });
          setDesignNote("");
          designNoteRef.current = "";
          toast(`Captured region ${width}x${height}`, `Routed to ${capture.owner}`, 2500);
        })
        .catch((err) => {
          toast("Could not capture region", err instanceof Error ? err.message : String(err));
        })
        .finally(() => setCapturing(false));
    };

    const onLeave = () => {
      overlay.style.display = "none";
    };

    const onClick = (e: MouseEvent) => {
      if (draggedRegion) {
        draggedRegion = false;
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      const target = e.target instanceof Element ? e.target : null;
      if (!target || target === overlay || target === rectBox) return;
      e.preventDefault();
      e.stopPropagation();

      const selector = buildCssSelector(target);
      const outer_html = (target.outerHTML || "").trim().slice(0, 1200);
      const computed = doc!.defaultView?.getComputedStyle(target);
      const styles: Record<string, string> = {};
      if (computed) {
        for (const prop of KEY_STYLES) {
          const v = computed.getPropertyValue(prop).trim();
          if (v) styles[prop] = v;
        }
      }
      const path = previewRoutePath(id, doc!.location?.pathname || "/");
      const source_file = sourceHint(target);
      const text = (target.textContent || "").trim().slice(0, 200) || null;
      const note = designNoteRef.current.trim() || null;

      setCapturing(true);
      void api
        .previewCapture(id, { selector, outer_html, styles, path, source_file, text, note })
        .then((capture) => {
          const vp =
            viewportRef.current === "mobile"
              ? "360x780 (mobile)"
              : viewportRef.current === "tablet"
                ? "768x1024 (tablet)"
                : "desktop";
          onCapture?.({ ...capture, viewport: vp });
          setDesignNote("");
          designNoteRef.current = "";
          toast(`Captured ${capture.selector}`, `Routed to ${capture.owner}`, 2500);
        })
        .catch((err) => {
          toast("Could not capture element", err instanceof Error ? err.message : String(err));
        })
        .finally(() => setCapturing(false));
    };

    doc.addEventListener("mousedown", onDown, true);
    doc.addEventListener("mousemove", onMove, true);
    doc.addEventListener("mouseup", onUp, true);
    doc.addEventListener("mouseleave", onLeave, true);
    doc.addEventListener("click", onClick, true);

    cleanupRef.current = () => {
      doc?.removeEventListener("mousedown", onDown, true);
      doc?.removeEventListener("mousemove", onMove, true);
      doc?.removeEventListener("mouseup", onUp, true);
      doc?.removeEventListener("mouseleave", onLeave, true);
      doc?.removeEventListener("click", onClick, true);
      overlay.remove();
      rectBox.remove();
    };
  }, [designMode, detachDesignListeners, id, onCapture]);

  useEffect(() => {
    if (!designMode || !frame) {
      detachDesignListeners();
      return;
    }
    attachDesignListeners();
    return detachDesignListeners;
  }, [designMode, frame, attachDesignListeners, detachDesignListeners]);

  if (externalUrl) {
    return (
      <section className="live-preview" data-testid="live-preview" data-state="external" data-external-url={externalUrl}>
        <div className="row between gap wrap">
          <div className="row gap wrap">
            <span className="lp-ico" aria-hidden>
              <MonitorPlay size={14} />
            </span>
            <span className="strong">Action preview</span>
            <span className="small muted" data-testid="live-preview-state">ready</span>
            <a
              href={externalUrl}
              target="_blank"
              rel="noreferrer"
              className="small row gap lp-url mono"
              data-testid="live-preview-url"
              title="Open exact ready preview URL in a separate tab"
            >
              {externalUrl} <Out size={12} aria-hidden />
            </a>
          </div>
          <div className="row gap wrap">
            <button
              type="button"
              className="ghost small"
              onClick={() => setReloadNonce((n) => n + 1)}
              title="Reload preview iframe"
            >
              <RotateCw size={12} aria-hidden /> Reload
            </button>
            {onClearExternalUrl && (
              <button
                type="button"
                className="ghost small"
                onClick={onClearExternalUrl}
              >
                Close URL
              </button>
            )}
          </div>
        </div>
        <div className="lp-stage" data-viewport={viewport}>
          <iframe
            key={`${externalUrl}-${reloadNonce}`}
            src={externalUrl}
            title={`Preview ${externalUrl}`}
            className="lp-frame"
            data-testid="live-preview-iframe"
          />
        </div>
      </section>
    );
  }

  if (!view) return null;

  const toggleDesignMode = () => {
    setDesignMode((on) => {
      const next = !on;
      if (next) {
        frameDismissedRef.current = false;
        setFrame(true);
      }
      return next;
    });
  };

  const loopback = isLoopbackHost();
  const useProxy = designMode || !loopback;
  const directUrl = view.url ? joinPreviewUrl(view.url, activeRoute) : "";
  const proxyUrl = api.previewProxyUrl(id, activeRoute);
  const frameSrc = useProxy ? proxyUrl : directUrl;
  const openUrl = loopback && directUrl ? directUrl : proxyUrl;

  return (
    <section className="live-preview" data-testid="live-preview" data-state={view.state}>
      <div className="row between gap wrap">
        <div className="row gap wrap">
          <span className="lp-ico" aria-hidden>
            <MonitorPlay size={14} />
          </span>
          <span className="strong">Live preview</span>
          <span className={`badge ${TONE[view.state]}`} data-testid="live-preview-state">
            {view.state === "none" ? "not started" : view.state}
          </span>
          {live && openUrl && (
            <a
              href={openUrl}
              target="_blank"
              rel="noreferrer"
              className="small row gap lp-url mono"
              data-testid="live-preview-url"
              title="Open preview in a separate browser tab"
            >
              {loopback && view.url ? view.url : "open tab"} <Out size={12} aria-hidden />
            </a>
          )}
        </div>
        <div className="row gap wrap">
          {onCapture && (
            <button
              type="button"
              className={`ghost small ${annotateOpen ? "on" : ""}`}
              data-testid="preview-annotate-toggle"
              aria-expanded={annotateOpen}
              onClick={() => setAnnotateOpen((v) => !v)}
            >
              <Crosshair size={12} aria-hidden /> Annotate
            </button>
          )}
          {live && view.state === "running" && (
            <>
              <div className="seg mini" role="group" aria-label="Preview viewport">
                <button
                  type="button"
                  className={viewport === "desktop" ? "on" : ""}
                  onClick={() => setViewport("desktop")}
                  title="Full width desktop preview"
                  aria-label="Desktop viewport"
                >
                  <Monitor size={12} aria-hidden />
                </button>
                <button
                  type="button"
                  className={viewport === "tablet" ? "on" : ""}
                  onClick={() => setViewport("tablet")}
                  title="Tablet preview (768px)"
                  aria-label="Tablet viewport"
                >
                  <Tablet size={12} aria-hidden />
                </button>
                <button
                  type="button"
                  className={viewport === "mobile" ? "on" : ""}
                  onClick={() => setViewport("mobile")}
                  title="Mobile preview (360px)"
                  aria-label="Mobile viewport"
                >
                  <Smartphone size={12} aria-hidden />
                </button>
              </div>
              <button
                type="button"
                className={`ghost small ${darkFilter ? "on" : ""}`}
                onClick={() => setDarkFilter((d) => !d)}
                title="Invert light previews to inspect dark contrast"
                aria-pressed={darkFilter}
              >
                <Moon size={12} aria-hidden /> Dark
              </button>
              <button
                type="button"
                className={`ghost small ${pip ? "on" : ""}`}
                onClick={() => setPip((p) => !p)}
                title="Dock preview as floating Picture-in-Picture corner window"
                aria-pressed={pip}
              >
                <PictureInPicture2 size={12} aria-hidden /> {pip ? "Unpin PiP" : "PiP"}
              </button>
              <button
                type="button"
                className={`ghost small ${recording ? "on" : ""}`}
                onClick={() => {
                  const action = recording ? "stop" : "start";
                  void api
                    .previewRecord(id, { action })
                    .then((res) => {
                      setRecording(res.recording);
                      toast(res.recording ? "Recording preview…" : "Saved preview recording", res.path ?? "");
                    })
                    .catch((e) => toast("Recording unavailable", e instanceof Error ? e.message : String(e)));
                }}
                title="Start or stop browser video recording"
              >
                <Video size={12} aria-hidden /> {recording ? "Stop rec" : "Record"}
              </button>
              <button
                type="button"
                className={`ghost small ${panelTool === "cookies" ? "on" : ""}`}
                onClick={() => setPanelTool((t) => (t === "cookies" ? "none" : "cookies"))}
                title="Import browser cookies JSON into preview session"
              >
                <Cookie size={12} aria-hidden /> Cookies
              </button>
              <button
                type="button"
                className={`ghost small ${panelTool === "forwards" ? "on" : ""}`}
                onClick={() => {
                  const next = panelTool === "forwards" ? "none" : "forwards";
                  setPanelTool(next);
                  if (next === "forwards") void api.previewForwards(id).then(setForwards).catch(() => {});
                }}
                title="Manage SSH port forwards for remote preview servers"
              >
                <Network size={12} aria-hidden /> Forward
              </button>
              <button
                type="button"
                className="ghost small"
                onClick={() => setReloadNonce((n) => n + 1)}
                title="Reload the preview frame"
                data-testid="live-preview-reload"
              >
                <RotateCw size={12} aria-hidden /> Reload
              </button>
              <button
                type="button"
                className="ghost small"
                disabled={busy}
                onClick={() => void act("restart")}
                title="Restart the preview server (picks up latest build or merged changes)"
                data-testid="live-preview-restart"
              >
                <RefreshCw size={12} aria-hidden /> Restart
              </button>
              <button
                type="button"
                className={`ghost small ${designMode ? "on" : ""}`}
                aria-pressed={designMode}
                disabled={capturing}
                onClick={toggleDesignMode}
                data-testid="design-mode-toggle"
                title="Hover to highlight and click any element to capture its selector and styles into the composer"
              >
                <Crosshair size={12} aria-hidden /> {designMode ? "Design mode on" : "Design mode"}
              </button>
              {control?.mode === "user" ? (
                <button
                  type="button"
                  className="small"
                  disabled={controlBusy}
                  data-testid="preview-return-btn"
                  onClick={() => void returnBrowserToAgent()}
                  title="Explicitly hand browser control back to the agent"
                >
                  Return control to agent
                </button>
              ) : (
                <button
                  type="button"
                  className="ghost small"
                  disabled={controlBusy}
                  data-testid="preview-takeover-btn"
                  onClick={() => void takeOverBrowser()}
                  title="Pause agent browser actions and take manual control of the preview"
                >
                  Take over browser
                </button>
              )}
              <button
                type="button"
                className="ghost small"
                onClick={() =>
                  setFrame((f) => {
                    const next = !f;
                    frameDismissedRef.current = !next;
                    return next;
                  })
                }
              >
                {frame ? "Hide frame" : "Show here"}
              </button>
            </>
          )}
          {live ? (
            <button type="button" className="small" disabled={busy} onClick={() => void act("stop")} data-testid="live-preview-stop">
              <Square size={12} aria-hidden /> Stop
            </button>
          ) : (
            <button
              type="button"
              className="primary small"
              disabled={busy || !!reason}
              title={reason ?? "Start the preview server for this run"}
              onClick={() => void act("start")}
              data-testid="live-preview-start"
            >
              <Play size={12} aria-hidden /> {view.state === "none" ? "Start preview" : "Start again"}
            </button>
          )}
        </div>
      </div>

      {annotateOpen && onCapture && (
        <form
          className="lp-annotate-bar"
          data-testid="preview-annotate-form"
          onSubmit={(e) => {
            e.preventDefault();
            const selector = annotateSelector.trim() || "main";
            const note = annotateNote.trim();
            if (!note && !annotateSelector.trim()) return;
            const vp =
              viewport === "mobile"
                ? "360x780 (mobile)"
                : viewport === "tablet"
                  ? "768x1024 (tablet)"
                  : "desktop";
            const matchedPage =
              detail.mode === "agent" ? undefined : detail.plan?.pages.find((p) => p.route === route);
            onCapture({
              owner: matchedPage ? `page:${matchedPage.id}` : "master",
              page: matchedPage?.id ?? null,
              source_file: null,
              selector,
              outer_html: "",
              styles: {},
              path: route || "/",
              viewport: vp,
              note: note || null,
            });
            setAnnotateSelector("");
            setAnnotateNote("");
            setAnnotateOpen(false);
            toast("Attached preview annotation", `${route || "/"} (${vp})`, 2200);
          }}
        >
          <div className="row gap wrap">
            <select
              className="small"
              aria-label="Annotation viewport"
              data-testid="preview-annotate-viewport"
              value={viewport}
              onChange={(e) => setViewport(e.target.value as "desktop" | "tablet" | "mobile")}
            >
              <option value="desktop">Desktop</option>
              <option value="tablet">Tablet (768px)</option>
              <option value="mobile">Mobile (360px)</option>
            </select>
            <input
              type="text"
              className="mono small"
              aria-label="Preview selector"
              data-testid="preview-annotate-selector"
              placeholder="Selector (e.g. header .cta)"
              value={annotateSelector}
              onChange={(e) => setAnnotateSelector(e.target.value)}
            />
          </div>
          <div className="row gap">
            <input
              type="text"
              className="small grow"
              aria-label="Preview annotation note"
              data-testid="preview-annotate-note"
              placeholder="What should change in this preview?"
              value={annotateNote}
              onChange={(e) => setAnnotateNote(e.target.value)}
            />
            <button
              type="submit"
              className="primary small"
              data-testid="preview-attach-note"
              disabled={!annotateNote.trim() && !annotateSelector.trim()}
            >
              Attach to message
            </button>
          </div>
        </form>
      )}

      {view.state === "running" && routes.length > 0 && (
        <div className="lp-routes" role="group" aria-label="Preview routes">
          {routes.map((r) => (
            <button
              key={r.route}
              type="button"
              className={`lp-route-chip mono ${activeRoute === r.route ? "on" : ""}`}
              onClick={() => selectRoute(r.route)}
              title={`Preview route ${r.route} (${r.id})`}
            >
              {r.route}
            </button>
          ))}
        </div>
      )}

      {designMode && live && view.state === "running" && (
        <div className="lp-design-bar" data-testid="design-mode-hint">
          <span className="small muted">
            Click an element or <strong>Shift+Drag</strong> a region to route styles &amp; DOM context to the owning agent.
          </span>
          <input
            type="text"
            className="small"
            value={designNote}
            onChange={(e) => {
              setDesignNote(e.target.value);
              designNoteRef.current = e.target.value;
            }}
            placeholder="Optional instruction before click/drag (e.g. tighten spacing)"
            aria-label="Design capture instruction"
          />
        </div>
      )}
      {!live && reason && <div className="muted small">{reason}</div>}
      {hint && <div className="muted small">{hint}</div>}
      {live && view.reason && (
        <div className="small lp-note" data-testid="live-preview-note">
          {view.reason}
        </div>
      )}
      {control?.mode === "user" && (
        <div className="preview-note row between gap wrap" data-testid="preview-takeover-banner">
          <span>
            You have browser control (agent actions paused{control.rejected_stale_actions > 0 ? ` · ${control.rejected_stale_actions} stale action(s) rejected` : ""}). Use Design mode or Annotate to attach feedback, then return control when ready.
          </span>
          <button
            type="button"
            className="small"
            disabled={controlBusy}
            onClick={() => void returnBrowserToAgent()}
          >
            Return to agent
          </button>
        </div>
      )}
      {panelTool === "cookies" && (
        <div className="card stack" style={{ marginTop: 8, gap: 6 }} data-testid="preview-cookies-panel">
          <div className="row between">
            <strong className="small">Import Session Cookies (JSON)</strong>
            <button type="button" className="ghost small" onClick={() => setPanelTool("none")}>Close</button>
          </div>
          <textarea
            rows={3}
            className="mono small"
            value={cookieJson}
            onChange={(e) => setCookieJson(e.target.value)}
            placeholder='[{"name":"session","value":"...","domain":"127.0.0.1"}]'
          />
          <div className="row gap wrap">
            <button
              type="button"
              className="btn small"
              onClick={() => {
                try {
                  const parsed = JSON.parse(cookieJson) as unknown[];
                  void api
                    .previewCookies(id, Array.isArray(parsed) ? parsed : [])
                    .then((r) => toast("Imported cookies", `Saved ${r.saved} (${r.cdp_injected} injected via CDP)`))
                    .catch((e) => toast("Import failed", String(e)));
                } catch {
                  toast("Invalid JSON", "Provide a JSON array of cookie objects");
                }
              }}
            >
              Apply cookies
            </button>
            <button
              type="button"
              className="ghost small"
              onClick={() => {
                const domain = window.location.hostname || "127.0.0.1";
                const entries = document.cookie
                  .split(";")
                  .map((part) => part.trim())
                  .filter(Boolean)
                  .map((part) => {
                    const eq = part.indexOf("=");
                    if (eq <= 0) return null;
                    return { name: part.slice(0, eq).trim(), value: part.slice(eq + 1).trim(), domain, path: "/" };
                  })
                  .filter(Boolean);
                if (!entries.length) {
                  toast("No readable document cookies on this origin", "HttpOnly cookies can still be pasted as JSON above.");
                  return;
                }
                setCookieJson(JSON.stringify(entries, null, 2));
                void api
                  .previewCookies(id, entries as unknown[])
                  .then((r) => toast("Synced browser session cookies", `Saved ${r.saved} (${r.cdp_injected} injected via CDP)`))
                  .catch((e) => toast("Sync failed", String(e)));
              }}
            >
              Sync browser session
            </button>
          </div>
        </div>
      )}
      {panelTool === "forwards" && (
        <div className="card stack" style={{ marginTop: 8, gap: 6 }} data-testid="preview-forwards-panel">
          <div className="row between">
            <strong className="small">SSH Port Forwards</strong>
            <button type="button" className="ghost small" onClick={() => setPanelTool("none")}>Close</button>
          </div>
          <form
            className="row gap wrap"
            onSubmit={(e) => {
              e.preventDefault();
              void api
                .startPreviewForward(id, { host: fwdHost.trim(), local_port: Number(fwdLocal), remote_port: Number(fwdRemote) })
                .then((fwd) => {
                  setForwards((prev) => [...prev, fwd]);
                  toast("SSH tunnel active", `127.0.0.1:${fwd.local_port} -> ${fwd.host}:${fwd.remote_port}`);
                })
                .catch((err) => toast("Forward failed", err instanceof Error ? err.message : String(err)));
            }}
          >
            <input placeholder="user@host" value={fwdHost} onChange={(e) => setFwdHost(e.target.value)} style={{ flex: 1, minWidth: 120 }} />
            <input placeholder="Local port" value={fwdLocal} onChange={(e) => setFwdLocal(e.target.value)} style={{ width: 82 }} />
            <input placeholder="Remote port" value={fwdRemote} onChange={(e) => setFwdRemote(e.target.value)} style={{ width: 82 }} />
            <button type="submit" className="btn small" disabled={!fwdHost.trim()}>Forward</button>
          </form>
          {forwards.map((f) => (
            <div key={f.id} className="row between small">
              <span className="mono">127.0.0.1:{f.local_port} → {f.host}:{f.remote_port}</span>
              <button
                type="button"
                className="ghost small"
                onClick={() =>
                  void api.stopPreviewForward(id, f.id).then(() => setForwards((prev) => prev.filter((x) => x.id !== f.id)))
                }
              >
                Stop
              </button>
            </div>
          ))}
        </div>
      )}
      {view.command && <div className="muted small clip mono lp-cmd">$ {view.command}</div>}
      {view.state === "failed" && (
        <div className="live-preview-fail small" data-testid="live-preview-failure">
          <div className="strong">{view.reason ?? "The dev server failed."}</div>
          {view.output && <pre>{view.output}</pre>}
        </div>
      )}
      {/* Only once it answers: a frame loaded while the server is starting stays broken. */}
      {frame && view.state === "running" && frameSrc && (
        <div className={`lp-frame-stage ${viewport === "mobile" ? "is-mobile" : viewport === "tablet" ? "is-tablet" : ""} ${pip ? "is-pip" : ""}`}>
          <iframe
            ref={iframeRef}
            key={`${useProxy ? "proxy" : "direct"}:${activeRoute}:${view.url}:${view.started ?? ""}:${reloadNonce}`}
            className={`live-preview-frame ${designMode ? "is-design-mode" : ""} ${darkFilter ? "is-dark-filter" : ""}`}
            title="Live preview"
            src={frameSrc}
            data-testid="live-preview-frame"
            onLoad={() => {
              if (designMode) attachDesignListeners();
            }}
          />
          <div className="lp-float-toolbar" data-testid="live-preview-toolbar" role="toolbar" aria-label="Visual editor actions">
            <button
              type="button"
              className={`lp-float-btn ${designMode ? "on" : ""}`}
              onClick={toggleDesignMode}
              disabled={capturing}
              aria-pressed={designMode}
            >
              <Crosshair size={12} aria-hidden />
              <span>{designMode ? "Click element…" : "Edit Element"}</span>
            </button>
            <button
              type="button"
              className="lp-float-btn"
              onClick={() => setViewport((v) => (v === "desktop" ? "mobile" : "desktop"))}
              title="Toggle Desktop / Mobile viewport"
            >
              {viewport === "desktop" ? <Smartphone size={12} aria-hidden /> : <Monitor size={12} aria-hidden />}
              <span>{viewport === "desktop" ? "Mobile" : "Desktop"}</span>
            </button>
            <button type="button" className="lp-float-btn" onClick={() => setReloadNonce((n) => n + 1)} title="Refresh preview">
              <RotateCw size={12} aria-hidden />
              <span>Reload</span>
            </button>
            {openUrl && (
              <a className="lp-float-btn" href={openUrl} target="_blank" rel="noreferrer noopener">
                <Out size={12} aria-hidden />
                <span>Open</span>
              </a>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
