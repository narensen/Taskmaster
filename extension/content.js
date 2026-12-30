/* Taskmaster Chrome Extension DOM & interaction engine.
 * Injected idempotently into tabs via chrome.scripting.executeScript.
 * Also exports helpers under CommonJS for automated unit testing.
 */
(function initTaskmasterContent(globalScope) {
  // Loaded again before every command. Starting over would forget the numbered elements.
  const VERSION = "2.4.0";
  if (globalScope.__taskmasterExt && globalScope.__taskmasterExt.version === VERSION) {
    return;
  }

  const INTERACTIVE_SELECTOR = [
    "a[href]",
    "button",
    "input:not([type='hidden'])",
    "textarea",
    "select",
    "[role='button']",
    "[role='link']",
    "[role='textbox']",
    "[role='searchbox']",
    "[role='combobox']",
    "[role='checkbox']",
    "[role='radio']",
    "[role='switch']",
    "[role='tab']",
    "[role='menuitem']",
    "[contenteditable='true']",
    "[contenteditable='']",
    "[tabindex]:not([tabindex='-1'])",
  ].join(",");

  let lastElementRefs = new Map();

  function normalizeText(value) {
    return String(value || "").replace(/\s+/g, " ").trim();
  }

  function isVisible(el) {
    if (!el || !el.getBoundingClientRect) return { visible: false, rect: null };
    const style = el.ownerDocument?.defaultView?.getComputedStyle?.(el);
    if (style) {
      if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
        return { visible: false, rect: null };
      }
    }
    const rect = el.getBoundingClientRect();
    return { visible: rect.width >= 2 && rect.height >= 2, rect };
  }

  function collectRoots(rootDoc) {
    const roots = [{ root: rootDoc, offsetX: 0, offsetY: 0 }];
    const queue = [{ node: rootDoc, offsetX: 0, offsetY: 0 }];
    const seen = new Set([rootDoc]);
    while (queue.length > 0 && roots.length < 40) {
      const current = queue.shift();
      let elements = [];
      try {
        elements = current.node.querySelectorAll ? current.node.querySelectorAll("*") : [];
      } catch {
        continue;
      }
      for (const el of elements) {
        if (el.shadowRoot && !seen.has(el.shadowRoot)) {
          seen.add(el.shadowRoot);
          const entry = { root: el.shadowRoot, offsetX: current.offsetX, offsetY: current.offsetY };
          roots.push(entry);
          queue.push({ node: el.shadowRoot, offsetX: current.offsetX, offsetY: current.offsetY });
        }
        if (el.tagName === "IFRAME") {
          try {
            const doc = el.contentDocument;
            if (doc && !seen.has(doc)) {
              seen.add(doc);
              const r = el.getBoundingClientRect();
              const ox = current.offsetX + r.left;
              const oy = current.offsetY + r.top;
              roots.push({ root: doc, offsetX: ox, offsetY: oy });
              queue.push({ node: doc, offsetX: ox, offsetY: oy });
            }
          } catch {
            // Cross-origin iframe; intentionally skipped.
          }
        }
      }
    }
    return roots;
  }

  function labelFor(el) {
    const aria = normalizeText(el.getAttribute?.("aria-label"));
    if (aria) return aria;
    const labelledBy = el.getAttribute?.("aria-labelledby");
    if (labelledBy && el.ownerDocument) {
      const joined = labelledBy
        .split(/\s+/)
        .map((id) => normalizeText(el.ownerDocument.getElementById(id)?.innerText || ""))
        .filter(Boolean)
        .join(" ");
      if (joined) return joined;
    }
    if (el.id && el.ownerDocument) {
      try {
        const lbl = el.ownerDocument.querySelector(`label[for="${CSS.escape(el.id)}"]`);
        if (lbl) {
          const text = normalizeText(lbl.innerText || lbl.textContent);
          if (text) return text;
        }
      } catch {
        // Ignore invalid selector escapes.
      }
    }
    const placeholder = normalizeText(el.getAttribute?.("placeholder"));
    if (placeholder) return placeholder;
    const title = normalizeText(el.getAttribute?.("title"));
    if (title) return title;
    const inner = normalizeText(el.innerText || el.textContent || "");
    if (inner) return inner.slice(0, 120);
    return normalizeText(el.getAttribute?.("name") || el.getAttribute?.("alt") || "");
  }

  function buildSelector(el) {
    if (el.id) {
      return `#${typeof CSS !== "undefined" && CSS.escape ? CSS.escape(el.id) : el.id}`;
    }
    const tag = (el.tagName || "div").toLowerCase();
    const testId = el.getAttribute?.("data-testid");
    if (testId) return `${tag}[data-testid="${testId.replace(/"/g, '\\"')}"]`;
    const aria = el.getAttribute?.("aria-label");
    if (aria && aria.length <= 60) {
      return `${tag}[aria-label="${aria.replace(/"/g, '\\"')}"]`;
    }
    const name = el.getAttribute?.("name");
    if (name) return `${tag}[name="${name.replace(/"/g, '\\"')}"]`;
    const type = el.getAttribute?.("type");
    if (type) return `${tag}[type="${type.replace(/"/g, '\\"')}"]`;
    return tag;
  }

  function detectChallenge(doc, cachedBodyText) {
    try {
      const iframes = Array.from(doc.querySelectorAll("iframe"));
      for (const f of iframes) {
        const src = String(f.getAttribute("src") || "").toLowerCase();
        const title = String(f.getAttribute("title") || "").toLowerCase();
        if (src.includes("recaptcha") || title.includes("recaptcha")) {
          return { detected: true, kind: "recaptcha", detail: "Google reCAPTCHA widget detected" };
        }
        if (src.includes("hcaptcha") || title.includes("hcaptcha")) {
          return { detected: true, kind: "hcaptcha", detail: "hCaptcha widget detected" };
        }
        if (src.includes("challenges.cloudflare.com") || title.includes("cloudflare") || title.includes("turnstile")) {
          return { detected: true, kind: "turnstile", detail: "Cloudflare verification widget detected" };
        }
      }
      const rawBody = cachedBodyText !== undefined ? cachedBodyText : (doc.body?.innerText || "");
      const bodyText = normalizeText(rawBody).toLowerCase().slice(0, 4000);
      if (
        bodyText.includes("verify you are human") ||
        bodyText.includes("checking your browser before accessing") ||
        bodyText.includes("i'm not a robot")
      ) {
        return { detected: true, kind: "anti_bot", detail: "Human verification prompt detected" };
      }
      const otpInput = doc.querySelector("input[autocomplete='one-time-code']");
      if (otpInput && isVisible(otpInput).visible) {
        return { detected: true, kind: "two_factor", detail: "One-time verification code input detected" };
      }
    } catch {
      // Best-effort detection only.
    }
    return { detected: false };
  }

  function showSkydiveToast(doc, text) {
    try {
      const existing = doc.querySelector("[data-tm-skydive-toast]");
      if (existing) existing.remove();
      const banner = doc.createElement("div");
      banner.setAttribute("data-tm-skydive-toast", "1");
      banner.textContent = text;
      banner.style.cssText = [
        "position:fixed",
        "top:16px",
        "right:16px",
        "padding:8px 14px",
        "background:#0c0c0e",
        "color:#f2f2f5",
        "border:1px solid rgba(255,255,255,0.28)",
        "border-radius:10px",
        "font:500 12px/1.35 system-ui,-apple-system,sans-serif",
        "letter-spacing:-0.01em",
        "pointer-events:none",
        "z-index:2147483647",
        "transition:opacity 220ms ease",
      ].join(";");
      doc.documentElement.appendChild(banner);
      setTimeout(() => { banner.style.opacity = "0"; }, 1400);
      setTimeout(() => { banner.remove(); }, 1700);
    } catch {
      // Ignore on restricted pages.
    }
  }

  function flashHighlight(el, actionText) {
    const schedule =
      typeof globalScope.requestAnimationFrame === "function"
        ? globalScope.requestAnimationFrame.bind(globalScope)
        : (fn) => setTimeout(fn, 0);
    schedule(() => {
      try {
        if (!el || !el.isConnected) return;
        const doc = el.ownerDocument;
        const rect = el.getBoundingClientRect();
        const left = Math.max(2, rect.left - 4);
        const top = Math.max(2, rect.top - 4);
        const width = Math.max(12, rect.width + 8);
        const height = Math.max(12, rect.height + 8);

        const ring = doc.createElement("div");
        ring.setAttribute("data-tm-ext-highlight", "1");
        ring.style.cssText = [
          "position:fixed",
          `left:${left}px`,
          `top:${top}px`,
          `width:${width}px`,
          `height:${height}px`,
          "border:1.5px solid #f4f4f6",
          "box-shadow:0 0 0 1px rgba(10,10,12,0.9), 0 0 18px rgba(255,255,255,0.16)",
          "border-radius:6px",
          "pointer-events:none",
          "z-index:2147483647",
          "transition:opacity 260ms ease, transform 220ms ease",
        ].join(";");
        doc.documentElement.appendChild(ring);

        let tagEl = null;
        const label = normalizeText(actionText || "");
        if (label) {
          tagEl = doc.createElement("div");
          tagEl.setAttribute("data-tm-ext-highlight", "1");
          tagEl.textContent = label.slice(0, 48);
          const tagTop = top >= 28 ? top - 24 : top + height + 6;
          tagEl.style.cssText = [
            "position:fixed",
            `left:${left}px`,
            `top:${tagTop}px`,
            "padding:2px 8px",
            "background:#0c0c0e",
            "color:#f4f4f6",
            "border:1px solid rgba(255,255,255,0.24)",
            "border-radius:5px",
            "font:500 11px/1.35 system-ui,-apple-system,sans-serif",
            "pointer-events:none",
            "z-index:2147483647",
            "transition:opacity 260ms ease",
          ].join(";");
          doc.documentElement.appendChild(tagEl);
        }

        setTimeout(() => {
          ring.style.opacity = "0";
          if (tagEl) tagEl.style.opacity = "0";
        }, 620);
        setTimeout(() => {
          ring.remove();
          if (tagEl) tagEl.remove();
        }, 920);
      } catch {
        // Ignore overlay errors on restricted documents.
      }
    });
  }

  function snapshotDom(options = {}) {
    const filter = normalizeText(options.filter || "").toLowerCase();
    const maxElements = Math.min(Math.max(Number(options.max_elements || 100), 10), 180);
    const maxTextChars = Math.min(Math.max(Number(options.max_text_chars || 3000), 400), 8000);
    const includeText = options.include_text !== false;
    const vw = Math.max(globalScope.innerWidth || 1280, 1);
    const vh = Math.max(globalScope.innerHeight || 720, 1);

    lastElementRefs = new Map();
    const elements = [];
    const seen = new Set();
    let idx = 0;

    for (const { root, offsetX, offsetY } of collectRoots(document)) {
      let candidates = [];
      try {
        candidates = root.querySelectorAll(INTERACTIVE_SELECTOR);
      } catch {
        continue;
      }
      for (const el of candidates) {
        if (seen.has(el)) continue;
        const vis = isVisible(el);
        if (!vis.visible) continue;
        seen.add(el);
        const label = labelFor(el);
        const tag = (el.tagName || "").toLowerCase();
        const role = el.getAttribute?.("role") || "";
        const type = el.getAttribute?.("type") || "";
        const href = el.getAttribute?.("href") || "";
        const value =
          tag === "input" || tag === "textarea" || tag === "select"
            ? type === "password"
              ? el.value
                ? "[redacted]"
                : ""
              : String(el.value || "").slice(0, 120)
            : "";

        if (filter) {
          const hay = `${label} ${tag} ${role} ${type} ${href} ${value}`.toLowerCase();
          if (!hay.includes(filter)) continue;
        }

        const rect = vis.rect;
        const cx = rect.left + offsetX + rect.width / 2;
        const cy = rect.top + offsetY + rect.height / 2;
        if (cy < -300 || cy > vh + 2400) continue;

        idx += 1;
        lastElementRefs.set(idx, el);
        const placeholder = normalizeText(el.getAttribute?.("placeholder") || "");
        const expanded = el.getAttribute?.("aria-expanded");
        const selected = el.getAttribute?.("aria-selected");
        const checked = typeof el.checked === "boolean" && (type === "checkbox" || type === "radio") ? el.checked : undefined;
        elements.push({
          idx,
          tag,
          role: role || undefined,
          type: type || undefined,
          label: label.slice(0, 120),
          placeholder: placeholder ? placeholder.slice(0, 80) : undefined,
          value: value || undefined,
          checked,
          expanded: expanded === "true" ? true : expanded === "false" ? false : undefined,
          selected: selected === "true" ? true : undefined,
          disabled: Boolean(el.disabled || el.getAttribute?.("aria-disabled") === "true") || undefined,
          href: href ? href.slice(0, 160) : undefined,
          selector: buildSelector(el),
          x: Math.round((cx / vw) * 1000),
          y: Math.round((cy / vh) * 1000),
        });
        if (elements.length >= maxElements) break;
      }
      if (elements.length >= maxElements) break;
    }

    const normalizedBodyText = normalizeText(document.body?.innerText || "");
    const challenge = detectChallenge(document, normalizedBodyText);
    return {
      url: String(globalScope.location?.href || ""),
      title: String(document.title || ""),
      viewport: { width: vw, height: vh },
      scroll_y: Math.round(globalScope.scrollY || 0),
      element_count: elements.length,
      elements,
      page_text: includeText ? normalizedBodyText.slice(0, maxTextChars) : undefined,
      challenge_detected: challenge,
    };
  }

  function locateElement(options = {}, inputsOnly = false) {
    const idx = options.idx != null ? Number(options.idx) : null;
    if (idx != null && lastElementRefs.has(idx)) {
      const ref = lastElementRefs.get(idx);
      if (ref && ref.isConnected) return ref;
    }
    let cachedRoots = null;
    const getRoots = () => (cachedRoots || (cachedRoots = collectRoots(document)));

    const selector = normalizeText(options.selector || "");
    if (selector) {
      try {
        const direct = document.querySelector(selector);
        if (direct && isVisible(direct).visible) return direct;
      } catch {
        // Ignore malformed selector.
      }
      for (const { root } of getRoots().slice(1)) {
        try {
          const found = root.querySelector(selector);
          if (found && isVisible(found).visible) return found;
        } catch {
          // Ignore malformed selector in a subroot.
        }
      }
    }
    // For a field, `text` is what gets typed and not the field's name.
    const named = inputsOnly ? options.label || options.placeholder : options.text || options.label || options.placeholder;
    const needle = normalizeText(named || "").toLowerCase();
    if (needle) {
      const query = inputsOnly
        ? "input,textarea,select,[contenteditable='true'],[role='textbox'],[role='searchbox']"
        : INTERACTIVE_SELECTOR;
      let best = null;
      let bestScore = 0;
      const scanRoot = (root) => {
        let candidates = [];
        try {
          candidates = root.querySelectorAll(query);
        } catch {
          return;
        }
        for (const el of candidates) {
          if (!isVisible(el).visible) continue;
          const lbl = labelFor(el).toLowerCase();
          if (!lbl) continue;
          let score = 0;
          if (lbl === needle) score = 3;
          else if (lbl.startsWith(needle)) score = 2;
          else if (lbl.includes(needle)) score = 1;
          if (score > bestScore) {
            bestScore = score;
            best = el;
            if (bestScore === 3) return;
          }
        }
      };
      scanRoot(document);
      if (bestScore < 3) {
        for (const { root } of getRoots().slice(1)) {
          scanRoot(root);
          if (bestScore === 3) break;
        }
      }
      if (best) return best;
    }
    return null;
  }

  function clickElement(options = {}) {
    const el = locateElement(options, false);
    if (!el) {
      return { ok: false, error: "Element not found in active tab. Run browser_dom first to see live elements." };
    }
    try {
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    } catch {
      // Ignore if unsupported.
    }
    const elLabel = labelFor(el);
    el.focus?.();
    const opts = { bubbles: true, cancelable: true, view: el.ownerDocument?.defaultView || globalScope };
    const Pointer = typeof PointerEvent === "function" ? PointerEvent : MouseEvent;
    el.dispatchEvent(new Pointer("pointerdown", opts));
    el.dispatchEvent(new MouseEvent("mousedown", opts));
    el.dispatchEvent(new Pointer("pointerup", opts));
    el.dispatchEvent(new MouseEvent("mouseup", opts));
    el.click();
    const challenge = detectChallenge(document);
    flashHighlight(el, elLabel ? `Click · ${elLabel}` : "Click");
    return {
      ok: true,
      clicked: {
        tag: (el.tagName || "").toLowerCase(),
        label: labelFor(el),
        selector: buildSelector(el),
      },
      url: String(globalScope.location?.href || ""),
      challenge_detected: challenge,
    };
  }

  function setNativeValue(el, value) {
    const tag = (el.tagName || "").toLowerCase();
    const win = el.ownerDocument?.defaultView || globalScope;
    const proto =
      tag === "textarea"
        ? win.HTMLTextAreaElement?.prototype
        : tag === "select"
          ? win.HTMLSelectElement?.prototype
          : tag === "input"
            ? win.HTMLInputElement?.prototype
            : null;
    const descriptor = proto && Object.getOwnPropertyDescriptor(proto, "value");
    if (descriptor && descriptor.set) {
      try {
        descriptor.set.call(el, value);
        return;
      } catch {
        // Fall through to direct assignment or textContent.
      }
    }
    if ("value" in el) {
      el.value = value;
    } else {
      el.textContent = value;
    }
  }

  /** A wrapper around a field stands for the field inside it (React, WhatsApp). */
  function editableIn(el) {
    const tag = (el?.tagName || "").toLowerCase();
    if (!el || tag === "input" || tag === "textarea" || tag === "select" || el.isContentEditable) return el;
    return el.querySelector?.('input:not([type="hidden"]):not([type="file"]), textarea, select, [contenteditable="true"]') || el;
  }

  /** Type into a rich editor the way a person does. Setting its text directly leaves the
   * editor's own copy empty, and then Send does nothing. */
  function typeInEditor(el, text, clear) {
    const doc = el.ownerDocument || document;
    const norm = (s) => String(s || "").replace(/\s+/g, " ").trim();
    const before = norm(el.innerText);
    try {
      const sel = doc.defaultView.getSelection();
      const range = doc.createRange();
      range.selectNodeContents(el);
      if (!clear) range.collapse(false);
      sel.removeAllRanges();
      sel.addRange(range);
      // Chrome does not announce text that a script inserts. Editors that build the text themselves
      // (Slate, Lexical) take it from this event and refuse the default.
      const ask = new InputEvent("beforeinput", { bubbles: true, cancelable: true, composed: true, data: text, inputType: "insertText" });
      if (!el.dispatchEvent(ask)) return;
      if (doc.execCommand("insertText", false, text)) {
        const now = norm(el.innerText);
        if (now.includes(norm(text)) || now !== before) return;
      }
    } catch {
      // Fall through to setting the text.
    }
    el.textContent = clear ? text : `${el.textContent || ""}${text}`;
    el.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
  }

  /** Press a key once. Enter submits a form only when the page did not handle it itself.
   * Returns false when Enter did nothing. */
  function strike(el, key) {
    const codes = { Enter: 13, Escape: 27, Tab: 9, Backspace: 8, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, " ": 32 };
    const parts = String(key || "Enter").split("+");
    const last = parts.pop() || "+";
    const mods = parts.map((m) => m.trim().toLowerCase());
    const name = { return: "Enter", enter: "Enter", esc: "Escape", escape: "Escape", space: " ", tab: "Tab" }[last.toLowerCase()] || last;
    const code = codes[name] || (name.length === 1 ? name.toUpperCase().charCodeAt(0) : 0);
    const opts = {
      key: name,
      code: name === " " ? "Space" : /^[a-z]$/i.test(name) ? `Key${name.toUpperCase()}` : name,
      keyCode: code,
      which: code,
      bubbles: true,
      cancelable: true,
      composed: true,
      ctrlKey: mods.includes("ctrl") || mods.includes("control"),
      shiftKey: mods.includes("shift"),
      altKey: mods.includes("alt"),
      metaKey: mods.includes("meta") || mods.includes("cmd"),
    };
    const down = el.dispatchEvent(new KeyboardEvent("keydown", opts));
    const press = down && el.dispatchEvent(new KeyboardEvent("keypress", opts));
    el.dispatchEvent(new KeyboardEvent("keyup", opts));
    if (name !== "Enter" || !down || !press || mods.length) return true;
    const tag = (el.tagName || "").toLowerCase();
    if (tag === "input" && el.form && typeof el.form.requestSubmit === "function") {
      const button = el.form.querySelector?.('button:not([type]),button[type="submit"],input[type="submit"]');
      if (button) button.click();
      else el.form.requestSubmit();
    } else if (tag === "button" || tag === "a" || el.getAttribute?.("role") === "button") {
      el.click();
    } else {
      return false;
    }
    return true;
  }

  /** What a click, or Enter, would send. See commit.js. */
  function readCommit(options = {}) {
    if (typeof commitOf !== "function") return { ok: false, error: "commit.js is missing" };
    const act = String(options.act || "click");
    let commit = null;
    if (act === "press") {
      commit = pressOf(deepActive(), null);
    } else {
      const typing = act === "fill";
      const named = options.idx != null || options.selector || options.label || options.placeholder || (!typing && options.text);
      const el = named ? locateElement(options, typing) : deepActive();
      const target = typing ? editableIn(el) : el;
      if (target) commit = commitOf(target, typing, typing ? String(options.text ?? "") : undefined);
    }
    return { ok: true, found: Boolean(commit), commit, url: String(globalScope.location?.href || "") };
  }

  /** What the page shows about `text`. See look.js. */
  function readReceipt(options = {}) {
    if (typeof lookAtPage !== "function") return { ok: false, error: "look.js is missing" };
    return { ok: true, view: lookAtPage(String(options.text || "").toLowerCase(), collectRoots(document)) };
  }

  function fillElement(options = {}) {
    const text = options.text != null ? String(options.text) : "";
    const clear = options.clear !== false;
    const submit = Boolean(options.submit || options.press_enter);
    const hasLocator =
      options.idx != null || Boolean(options.selector) || Boolean(options.label) || Boolean(options.placeholder);
    const el = hasLocator ? editableIn(locateElement(options, true)) : document.activeElement;
    if (!el) {
      return { ok: false, error: "Input element not found in active tab. Run browser_dom to inspect inputs." };
    }
    try {
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
    } catch {
      // Ignore.
    }
    const elLabel = labelFor(el);
    el.focus?.();

    const tag = (el.tagName || "").toLowerCase();
    if (tag === "select") {
      const opt = Array.from(el.options || []).find(
        (o) => o.value === text || normalizeText(o.text).toLowerCase() === text.toLowerCase()
      );
      if (opt) {
        setNativeValue(el, opt.value);
      } else {
        setNativeValue(el, text);
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    } else if (el.isContentEditable) {
      typeInEditor(el, text, clear);
    } else {
      const next = clear ? text : `${el.value || ""}${text}`;
      setNativeValue(el, next);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }

    // Enter in a text box is only a new line unless the page says otherwise. Submit was asked for.
    if (submit && !strike(el, "Enter") && el.form?.requestSubmit) el.form.requestSubmit();

    const challenge = detectChallenge(document);
    flashHighlight(el, elLabel ? `Type · ${elLabel}` : "Type");

    return {
      ok: true,
      filled: {
        tag,
        label: labelFor(el),
        selector: buildSelector(el),
        submitted: submit,
      },
      url: String(globalScope.location?.href || ""),
      challenge_detected: challenge,
    };
  }

  function decodeBase64Bytes(b64) {
    const raw = atob(String(b64 || ""));
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i += 1) {
      bytes[i] = raw.charCodeAt(i);
    }
    return bytes;
  }

  function scoreFileInput(input, ext, mime) {
    const accept = String(input.getAttribute("accept") || "").trim().toLowerCase();
    const isMedia = mime.startsWith("image/") || mime.startsWith("video/");
    if (!accept || accept === "*" || accept === "*/*") {
      return isMedia ? 60 : 100;
    }
    const parts = accept.split(",").map((s) => s.trim()).filter(Boolean);
    if (ext && parts.some((p) => p === `.${ext}`)) return 120;
    if (mime && parts.some((p) => p === mime)) return 115;
    const major = mime.split("/")[0];
    if (major && parts.some((p) => p === `${major}/*`)) return 105;
    if (!isMedia && parts.every((p) => p.startsWith("image/") || p.startsWith("video/") || p.startsWith("audio/"))) {
      return -50;
    }
    return 20;
  }

  function collectFileInputsDeep(root, out = [], depth = 0) {
    if (!root || depth > 5) return out;
    try {
      const inputs = root.querySelectorAll ? root.querySelectorAll('input[type="file"]') : [];
      for (const el of inputs) out.push(el);
      const all = root.querySelectorAll ? root.querySelectorAll("*") : [];
      for (const el of all) {
        if (el.shadowRoot) {
          collectFileInputsDeep(el.shadowRoot, out, depth + 1);
        }
        if ((el.tagName || "").toLowerCase() === "iframe") {
          try {
            if (el.contentDocument) collectFileInputsDeep(el.contentDocument, out, depth + 1);
          } catch {
            // Cross-origin iframe; ignore.
          }
        }
      }
    } catch {
      // Ignore DOM traversal errors.
    }
    return out;
  }

  function uploadFile(options = {}) {
    const rawList = Array.isArray(options.files) && options.files.length > 0
      ? options.files
      : [{
          filename: options.filename,
          mime: options.mime,
          data_base64: options.data_base64,
        }];
    const dt = new DataTransfer();
    const uploadedMeta = [];
    for (const item of rawList) {
      const filename = String(item?.filename || "upload.bin").trim() || "upload.bin";
      const mime = String(item?.mime || "application/octet-stream").trim();
      const dataBase64 = String(item?.data_base64 || "");
      if (!dataBase64) continue;
      const bytes = decodeBase64Bytes(dataBase64);
      const file = new File([bytes], filename, { type: mime, lastModified: Date.now() });
      dt.items.add(file);
      uploadedMeta.push({ filename, mime, size: bytes.length });
    }
    if (uploadedMeta.length === 0) {
      return { ok: false, error: "data_base64 is required for page.upload" };
    }

    const primary = uploadedMeta[0];
    const ext = primary.filename.includes(".") ? primary.filename.split(".").pop().toLowerCase() : "";
    const forceDrop = Boolean(options.drop);

    if (!forceDrop) {
      let input = null;
      if (options.selector) {
        const found = document.querySelector(String(options.selector));
        if (found) {
          input = found.matches('input[type="file"]') ? found : found.querySelector('input[type="file"]');
        }
      }
      if (!input) {
        const all = collectFileInputsDeep(document);
        if (all.length > 0) {
          let best = null;
          let bestScore = -Infinity;
          all.forEach((cand, idx) => {
            const score = scoreFileInput(cand, ext, primary.mime) + idx * 0.01;
            if (score > bestScore) {
              bestScore = score;
              best = cand;
            }
          });
          input = best;
        }
      }
      if (input) {
        try {
          input.files = dt.files;
        } catch (err) {
          return { ok: false, error: `Could not assign input.files: ${String(err?.message || err)}` };
        }
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.dispatchEvent(new Event("change", { bubbles: true }));
        return {
          ok: true,
          method: "input",
          filename: primary.filename,
          mime: primary.mime,
          size: primary.size,
          count: uploadedMeta.length,
          files: uploadedMeta,
          selector: buildSelector(input),
          accept: String(input.getAttribute("accept") || ""),
          url: String(globalScope.location?.href || ""),
        };
      }
    }

    const dropTarget =
      (options.selector ? document.querySelector(String(options.selector)) : null) ||
      document.querySelector('[contenteditable="true"]') ||
      document.querySelector("main") ||
      document.body;
    if (!dropTarget) {
      return { ok: false, error: "No <input type='file'> or drop target found on the page." };
    }
    for (const type of ["dragenter", "dragover", "drop"]) {
      const ev = new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt });
      dropTarget.dispatchEvent(ev);
    }
    return {
      ok: true,
      method: "drop",
      filename: primary.filename,
      mime: primary.mime,
      size: primary.size,
      count: uploadedMeta.length,
      files: uploadedMeta,
      selector: buildSelector(dropTarget),
      url: String(globalScope.location?.href || ""),
    };
  }

  function pressKey(options = {}) {
    const key = String(options.key || "Enter");
    const target = (typeof deepActive === "function" && deepActive()) || document.activeElement || document.body || document.documentElement;
    strike(target, key);
    return { ok: true, key };
  }

  function scrollPage(options = {}) {
    const dx = Number(options.delta_x || 0);
    const dy = Number(options.delta_y ?? 500);
    globalScope.scrollBy({ left: dx, top: dy, behavior: "instant" });
    return { ok: true, scroll_x: Math.round(globalScope.scrollX || 0), scroll_y: Math.round(globalScope.scrollY || 0) };
  }

  function readPage(options = {}) {
    const mode = String(options.mode || "markdown").toLowerCase();
    const maxChars = Math.min(Math.max(Number(options.max_chars || 10000), 500), 24000);
    const root = options.selector ? document.querySelector(options.selector) || document.body : document.body;
    const challenge = detectChallenge(document);

    if (mode === "links") {
      const seen = new Set();
      const links = [];
      for (const a of (root || document).querySelectorAll("a[href]")) {
        if (!isVisible(a).visible) continue;
        const href = a.href || a.getAttribute("href") || "";
        if (!href || seen.has(href)) continue;
        seen.add(href);
        links.push({ text: labelFor(a), href });
        if (links.length >= 120) break;
      }
      return { ok: true, mode, url: String(globalScope.location?.href || ""), title: document.title, links, challenge_detected: challenge };
    }

    if (mode === "tables") {
      const tables = [];
      for (const tbl of (root || document).querySelectorAll("table")) {
        if (!isVisible(tbl).visible) continue;
        const rows = Array.from(tbl.querySelectorAll("tr")).slice(0, 60).map((tr) =>
          Array.from(tr.querySelectorAll("th,td")).map((cell) => normalizeText(cell.innerText || cell.textContent))
        );
        if (rows.length > 0) tables.push(rows);
        if (tables.length >= 10) break;
      }
      return { ok: true, mode, url: String(globalScope.location?.href || ""), title: document.title, tables, challenge_detected: challenge };
    }

    const articleEl =
      mode === "article"
        ? document.querySelector("main, article, [role='main']") || root
        : root;
    const text = normalizeText(articleEl?.innerText || "").slice(0, maxChars);
    return {
      ok: true,
      mode,
      url: String(globalScope.location?.href || ""),
      title: String(document.title || ""),
      text,
      challenge_detected: challenge,
    };
  }

  function waitForText(options = {}) {
    const rawText = typeof options === "string" ? options : (options.text ?? options.needle ?? "");
    const needle = String(rawText).trim().toLowerCase();
    const timeoutMs = Math.min(Math.max(Number(options?.timeout_ms ?? options?.timeoutMs ?? 5000), 200), 15000);
    if (!needle) {
      return Promise.resolve({ ok: true, settled: true, url: String(globalScope.location?.href || "") });
    }
    const check = () => {
      const body = document.body;
      if (!body) return false;
      // Zero-reflow pre-check on textContent before confirming with a single innerText layout pass.
      if (!String(body.textContent || "").toLowerCase().includes(needle)) return false;
      return normalizeText(body.innerText || "").toLowerCase().includes(needle);
    };
    const buildFound = () => {
      const bodyText = normalizeText(document.body?.innerText || "");
      return {
        ok: true,
        matched_text: rawText,
        url: String(globalScope.location?.href || ""),
        challenge_detected: detectChallenge(document, bodyText),
      };
    };
    if (check()) {
      return Promise.resolve(buildFound());
    }
    return new Promise((resolve) => {
      let done = false;
      let debounceTimer = null;
      let observer = null;
      let pollTimer = null;
      const finish = (result) => {
        if (done) return;
        done = true;
        if (debounceTimer) clearTimeout(debounceTimer);
        if (pollTimer) clearInterval(pollTimer);
        clearTimeout(timeoutTimer);
        if (observer) observer.disconnect();
        resolve(result);
      };
      const runCheck = () => {
        debounceTimer = null;
        if (!done && check()) finish(buildFound());
      };
      const timeoutTimer = setTimeout(() => {
        if (check()) finish(buildFound());
        else finish({ ok: false, matched_text: rawText, timed_out: true });
      }, timeoutMs);
      const target = document.body || document.documentElement;
      if (target && typeof MutationObserver === "function") {
        observer = new MutationObserver(() => {
          if (done || debounceTimer) return;
          debounceTimer = setTimeout(runCheck, 150);
        });
        observer.observe(target, { childList: true, subtree: true, characterData: true });
      } else {
        pollTimer = setInterval(runCheck, 150);
      }
    });
  }

  // Skydive-style global double-Escape kill switch in active Chrome tabs.
  if (typeof globalScope.addEventListener === "function" && typeof chrome !== "undefined" && chrome.runtime?.sendMessage) {
    let lastEscAt = 0;
    globalScope.addEventListener("keydown", (ev) => {
      if (ev.key !== "Escape") return;
      const now = Date.now();
      if (now - lastEscAt <= 450) {
        lastEscAt = 0;
        try {
          chrome.runtime.sendMessage({ type: "set_paused", paused: true }, () => {});
          showSkydiveToast(document, "Taskmaster paused (Esc × 2)");
        } catch {
          // Ignore if extension context invalidated.
        }
      } else {
        lastEscAt = now;
      }
    }, true);
  }

  const api = {
    version: VERSION,
    snapshotDom,
    clickElement,
    fillElement,
    uploadFile,
    pressKey,
    readCommit,
    readReceipt,
    scrollPage,
    readPage,
    waitForText,
    detectChallenge,
    annotateElement: (options = {}) => {
      const el = locateElement(options, false);
      if (!el) return { ok: false, error: "Element not found to annotate" };
      flashHighlight(el, options.label || labelFor(el) || "Look here");
      return { ok: true, label: labelFor(el) };
    },
  };

  globalScope.__taskmasterExt = api;
  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  }
})(typeof window !== "undefined" ? window : globalThis);
