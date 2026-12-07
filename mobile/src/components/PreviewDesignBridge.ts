import type { DesignAnnotation } from "../types";

/**
 * JavaScript injected into the mobile Live Preview WebView for Touch Design Mode.
 * When active (`window.__TM_DESIGN_MODE__ = true`), tapping any element intercepts
 * navigation, highlights the bounding box with a crisp monochrome outline, and posts
 * structured selector + geometry context back to React Native.
 */
export const TOUCH_DESIGN_BRIDGE_JS = `
(function() {
  if (window.__TM_DESIGN_BRIDGE_INSTALLED__) return;
  window.__TM_DESIGN_BRIDGE_INSTALLED__ = true;
  window.__TM_DESIGN_MODE__ = false;

  var box = document.createElement('div');
  box.id = '__tm_design_box__';
  box.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #F4F4F6;background:rgba(244,244,246,0.12);border-radius:4px;display:none;transition:all 80ms ease;';
  document.documentElement.appendChild(box);

  function selectorFor(el) {
    if (!el || el.nodeType !== 1) return '';
    if (el.id) return '#' + el.id;
    var parts = [];
    var cur = el;
    while (cur && cur.nodeType === 1 && parts.length < 4) {
      var tag = cur.tagName.toLowerCase();
      var cls = (typeof cur.className === 'string' ? cur.className : '')
        .trim()
        .split(/\\s+/)
        .filter(Boolean)
        .slice(0, 2);
      parts.unshift(cls.length ? tag + '.' + cls.join('.') : tag);
      cur = cur.parentElement;
    }
    return parts.join(' > ');
  }

  document.addEventListener('click', function(ev) {
    if (!window.__TM_DESIGN_MODE__) return;
    ev.preventDefault();
    ev.stopPropagation();
    var target = ev.target;
    if (!target || target === box) return;
    var r = target.getBoundingClientRect();
    box.style.left = r.left + 'px';
    box.style.top = r.top + 'px';
    box.style.width = r.width + 'px';
    box.style.height = r.height + 'px';
    box.style.display = 'block';

    var payload = {
      type: 'design_select',
      selector: selectorFor(target),
      tag: (target.tagName || '').toLowerCase(),
      text: (target.innerText || target.textContent || '').trim().slice(0, 120),
      classes: (typeof target.className === 'string' ? target.className : '').trim().split(/\\s+/).filter(Boolean).slice(0, 8),
      rect: {
        x: Math.round(r.left),
        y: Math.round(r.top),
        width: Math.round(r.width),
        height: Math.round(r.height)
      }
    };
    if (window.ReactNativeWebView && window.ReactNativeWebView.postMessage) {
      window.ReactNativeWebView.postMessage(JSON.stringify(payload));
    }
  }, true);
})();
true;
`;

export function toggleDesignModeScript(enabled: boolean): string {
  return `
    window.__TM_DESIGN_MODE__ = ${enabled ? "true" : "false"};
    (function(){
      var b = document.getElementById('__tm_design_box__');
      if (b && !window.__TM_DESIGN_MODE__) b.style.display = 'none';
    })();
    true;
  `;
}

export function parseDesignMessage(raw: string): DesignAnnotation | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (parsed.type !== "design_select") return null;
    const rect = (parsed.rect ?? {}) as Record<string, unknown>;
    return {
      selector: String(parsed.selector ?? ""),
      tag: String(parsed.tag ?? ""),
      text: String(parsed.text ?? ""),
      classes: Array.isArray(parsed.classes) ? parsed.classes.map(String) : [],
      rect: {
        x: Number(rect.x ?? 0),
        y: Number(rect.y ?? 0),
        width: Number(rect.width ?? 0),
        height: Number(rect.height ?? 0),
      },
    };
  } catch {
    return null;
  }
}

export function formatDesignSteeringNote(
  annotation: DesignAnnotation,
  instruction: string
): string {
  const snippet = annotation.text ? ` ("${annotation.text.slice(0, 60)}")` : "";
  return `[Design Mode target \`${annotation.selector}\`${snippet} @ ${annotation.rect.width}x${annotation.rect.height}]: ${instruction.trim()}`;
}
