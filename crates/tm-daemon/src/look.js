// Lets the person point at something on their own page. Taskmaster puts this script into a page it
// shows through its preview address. It does nothing until the Code screen around it asks.
(() => {
  if (window.__taskmasterLook || window.parent === window || window.parent !== window.top) return;
  window.__taskmasterLook = true;

  const HOME = /^(https?:\/\/(localhost|127\.0\.0\.1|\[::1\]|tauri\.localhost)(:\d+)?|tauri:\/\/localhost)$/;
  let home = null;
  let picking = false;
  let at = null;
  let host = null, veil, box, tag;

  const tell = (what) => { if (home) window.parent.postMessage({ taskmaster: "look", ...what }, home); };
  const clip = (s, n) => { const t = String(s ?? ""); return t.length > n ? `${t.slice(0, n)}…` : t; };
  const quiet = (f) => { try { return f() ?? null; } catch { return null; } };

  /* What is under the pointer, down through open shadow roots. A drawing counts as one thing. */
  function under(x, y) {
    veil.style.pointerEvents = "none";
    let el = document.elementFromPoint(x, y);
    while (el?.shadowRoot) {
      const inner = el.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === el) break;
      el = inner;
    }
    veil.style.pointerEvents = "auto";
    return el?.ownerSVGElement ? el.closest("svg") ?? el : el;
  }

  const one = (root, sel) => quiet(() => root.querySelectorAll(sel).length === 1);
  function within(el, root) {
    const steps = [];
    for (let n = el; n && n.nodeType === 1; n = n.parentElement) {
      const name = CSS.escape(n.localName);
      const test = n.getAttribute("data-testid");
      const own = [n.id && `#${CSS.escape(n.id)}`, test && `[data-testid=${JSON.stringify(test)}]`].find((s) => s && one(root, s));
      if (own) { steps.unshift(own); break; }
      const same = n.parentElement ? [...n.parentElement.children].filter((c) => c.localName === n.localName) : [];
      steps.unshift(same.length > 1 ? `${name}:nth-of-type(${same.indexOf(n) + 1})` : name);
      if (steps.length > 1 && one(root, steps.join(" > "))) break;
    }
    return steps.join(" > ");
  }
  function selectorOf(el) {
    const root = el.getRootNode();
    return root instanceof ShadowRoot ? `${selectorOf(root.host)} >> ${within(el, root)}` : within(el, root);
  }
  function find(selector) {
    let root = document, el = null;
    for (const part of selector.split(" >> ")) { el = root?.querySelector(part); root = el?.shadowRoot; }
    return el;
  }

  /* Where it comes from, when the framework's development build says so. Nothing is guessed. */
  const fromUrl = (url) => quiet(() => { const u = new URL(url, location.href); return u.origin === location.origin && !/node_modules|\/@|\.vite/.test(u.pathname) ? u.pathname.slice(1) : null; });
  function sourceOf(el) {
    let file = null, line = null;
    const names = [];
    const marked = el.closest("[data-astro-source-file],[data-inspector-relative-path]");
    if (marked) {
      file = marked.getAttribute("data-astro-source-file") ?? marked.getAttribute("data-inspector-relative-path");
      line = parseInt(marked.getAttribute("data-astro-source-loc") ?? marked.getAttribute("data-inspector-line") ?? "", 10) || null;
    }
    const key = Object.keys(el).find((k) => k.startsWith("__reactFiber$") || k.startsWith("__reactInternalInstance$"));
    for (let f = key ? el[key] : null, deep = 0; f && deep < 60 && names.length < 3; f = f.return, deep++) {
      if (!file && f._debugSource) { file = f._debugSource.fileName; line = f._debugSource.lineNumber; }
      if (!file && f._debugStack) {
        // The lines in here are those of the built file, so only the name is told.
        for (const [url] of String(f._debugStack.stack).matchAll(/https?:\/\/[^\s)]+/g)) if ((file = fromUrl(url.replace(/(:\d+){1,2}$/, "")))) break;
      }
      const t = f.type;
      const name = t && typeof t !== "string" ? t.displayName ?? t.name ?? t.render?.name ?? t.type?.name : null;
      if (name && /^[A-Z]\w{2,}/.test(name)) names.push(name);
    }
    for (let v = el.__vueParentComponent; v && names.length < 3; v = v.parent) {
      if (!file && v.type?.__file) file = v.type.__file;
      const name = v.type?.name ?? v.type?.__name;
      if (name) names.push(name);
    }
    const svelte = el.__svelte_meta?.loc;
    if (!file && svelte) { file = svelte.file; line = (svelte.line ?? -1) + 1 || null; }
    return { file: file ? clip(file, 300) : null, line: file ? line : null, components: names.map((n) => clip(n, 60)) };
  }

  const DULL = { display: "block", "background-color": "rgba(0, 0, 0, 0)", "font-weight": "400", padding: "0px", margin: "0px", "border-radius": "0px", gap: "normal" };
  function styleOf(el) {
    const now = getComputedStyle(el);
    return ["display", "color", "background-color", "font-size", "font-weight", "padding", "margin", "border-radius", "gap"]
      .map((p) => [p, now.getPropertyValue(p)]).filter(([p, v]) => v && v !== DULL[p]).map(([p, v]) => `${p}: ${v}`).join("; ");
  }
  function htmlOf(el) {
    const shown = el.cloneNode(el.outerHTML.length < 1200);
    for (const n of [shown, ...shown.querySelectorAll("input")]) if (n.localName === "input" && /password|hidden/i.test(n.type)) n.removeAttribute("value");
    return clip(shown.outerHTML, 1200);
  }
  function wordsOf(el) { return clip((el.getAttribute("aria-label") || el.innerText || el.getAttribute("alt") || el.getAttribute("placeholder") || "").replace(/\s+/g, " ").trim(), 120); }

  function pick(el, more) {
    const r = el.getBoundingClientRect();
    tell({
      type: "picked", more, url: location.href, selector: clip(selectorOf(el), 600), tag: el.localName, words: wordsOf(el), html: htmlOf(el), styles: clip(styleOf(el), 600),
      size: [Math.round(r.width), Math.round(r.height)], ...(quiet(() => sourceOf(el)) ?? { file: null, line: null, components: [] }),
    });
  }

  function build() {
    host = document.createElement("taskmaster-look");
    host.setAttribute("popover", "manual");
    host.setAttribute("aria-hidden", "true");
    host.style.cssText = "all:initial;position:fixed;inset:0;width:auto;height:auto;margin:0;padding:0;border:0;background:none;overflow:hidden;pointer-events:none;z-index:2147483647";
    const root = host.attachShadow({ mode: "closed" });
    veil = document.createElement("div");
    box = document.createElement("div");
    tag = document.createElement("div");
    veil.style.cssText = "position:absolute;inset:0;cursor:crosshair;touch-action:none;pointer-events:auto";
    box.style.cssText = "position:absolute;left:0;top:0;box-sizing:border-box;border-radius:3px;outline:2px solid #d9562b;box-shadow:0 0 0 4px rgba(255,255,255,.75);background:rgba(217,86,43,.12);pointer-events:none;display:none";
    tag.style.cssText = "position:absolute;left:0;top:0;max-width:min(420px,calc(100% - 12px));padding:3px 8px;border-radius:6px;background:#211d19;color:#fff;font:500 12px/1.5 ui-monospace,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;pointer-events:none;display:none";
    root.append(veil, box, tag);
    veil.addEventListener("pointermove", (e) => mark(under(e.clientX, e.clientY)));
    veil.addEventListener("pointerleave", () => mark(null));
    for (const kind of ["pointerdown", "mousedown", "pointerup", "mouseup", "dblclick", "contextmenu"]) veil.addEventListener(kind, (e) => { e.preventDefault(); e.stopPropagation(); });
    veil.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const el = under(e.clientX, e.clientY);
      if (!el) return;
      pick(el, e.shiftKey);
      if (!e.shiftKey) stop();
    });
    // The page still scrolls under the pointer, inner lists too.
    veil.addEventListener("wheel", (e) => {
      e.preventDefault();
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? innerHeight : 1;
      const dx = e.deltaX * unit, dy = e.deltaY * unit;
      for (let n = under(e.clientX, e.clientY); n; n = n.parentElement) {
        const before = [n.scrollLeft, n.scrollTop];
        const root = n === document.scrollingElement;
        if (!root && !/auto|scroll/.test(getComputedStyle(n).overflow)) continue;
        n.scrollBy({ left: dx, top: dy, behavior: "instant" });
        if (n.scrollLeft !== before[0] || n.scrollTop !== before[1]) break;
      }
      mark(under(e.clientX, e.clientY));
    }, { passive: false });
  }

  let name = null;
  function mark(el) {
    if (el && el !== at) name = quiet(() => sourceOf(el).components[0]);
    at = el;
    const on = Boolean(el?.isConnected);
    box.style.display = tag.style.display = on ? "block" : "none";
    if (!on) return;
    const r = el.getBoundingClientRect();
    box.style.width = `${r.width}px`;
    box.style.height = `${r.height}px`;
    box.style.transform = `translate(${r.left}px,${r.top}px)`;
    tag.textContent = `${name ? `${name} · ` : ""}${el.localName}${el.id ? `#${el.id}` : ""}  ${Math.round(r.width)} × ${Math.round(r.height)}`;
    const h = tag.offsetHeight, w = tag.offsetWidth;
    const y = r.top - h - 6 >= 4 ? r.top - h - 6 : Math.min(r.bottom + 6, innerHeight - h - 4);
    tag.style.transform = `translate(${Math.max(4, Math.min(r.left, innerWidth - w - 6))}px,${Math.max(4, y)}px)`;
  }

  /* In front of everything, also of an open dialog, which leaves the rest of the page dead. */
  function raise() {
    if (!host) build();
    const dialog = quiet(() => [...document.querySelectorAll("dialog:modal")].at(-1));
    (dialog ?? document.documentElement).append(host);
    quiet(() => host.showPopover());
  }
  function start() {
    if (picking) return;
    picking = true;
    raise();
    veil.style.display = "block";
  }
  function stop() {
    if (!picking) return;
    picking = false;
    mark(null);
    host.remove();
    tell({ type: "stopped" });
  }

  let shown = 0;
  function show(selector) {
    clearTimeout(shown);
    if (picking) return;
    const el = selector ? quiet(() => find(selector)) : null;
    if (!el) { if (host) { mark(null); host.remove(); } return; }
    raise();
    veil.style.display = "none";
    el.scrollIntoView({ block: "nearest", behavior: "instant" });
    mark(el);
    shown = setTimeout(() => show(null), 8000);
  }

  const next = { ArrowUp: (n) => n.parentElement, ArrowDown: (n) => n.firstElementChild, ArrowLeft: (n) => n.previousElementSibling, ArrowRight: (n) => n.nextElementSibling };
  window.addEventListener("keydown", (e) => {
    if (!picking) return;
    if (e.key === "Escape") stop();
    else if (e.key === "Enter" && at) { pick(at, e.shiftKey); if (!e.shiftKey) stop(); }
    else if (next[e.key]) { const to = at ? next[e.key](at) : document.body; if (to && to !== host) { to.scrollIntoView({ block: "nearest", behavior: "instant" }); mark(to); } }
    else return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }, true);

  let was = null;
  const here = () => { if (home && location.href !== was) { was = location.href; tell({ type: "here", url: was }); } };
  window.addEventListener("message", (e) => {
    if (e.source !== window.parent || e.data?.taskmaster !== "look" || !HOME.test(e.origin)) return;
    e.stopImmediatePropagation();
    home = e.origin;
    here();
    if (e.data.pick === true) start();
    else if (e.data.pick === false) stop();
    if ("show" in e.data) show(typeof e.data.show === "string" ? e.data.show : null);
  });
  // A page that changes its address without loading says so only to some, so it is looked up after what the person does.
  const later = () => setTimeout(here, 60);
  for (const kind of ["popstate", "hashchange", "click", "keyup"]) window.addEventListener(kind, later, true);
  window.parent.postMessage({ taskmaster: "look", type: "hello" }, "*");
})();
