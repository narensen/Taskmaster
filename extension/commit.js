/* What a press would send, pay for or delete, read from the page. It changes nothing.
 * The daemon runs this same file in the bot's own browser (commit_gate.rs), so keep it to plain
 * function declarations: it is loaded again before every command.
 */
function commitOf(el, enter, text) {
  const clean = (s) => String(s || '').replace(/\s+/g, ' ').trim();
  const up = (n) => n.parentElement || (n.getRootNode && n.getRootNode().host) || null;
  const names = (b) => [b.getAttribute('aria-label'), b.innerText || b.textContent, b.tagName === 'INPUT' && !/^(text|email|tel|url|number|password|search|)$/.test(b.getAttribute('type') || '') ? b.value : '', b.getAttribute('title'), b.getAttribute('data-tooltip')].map(clean).filter((s) => s && s.length < 200);
  const BTN = 'button,input[type="submit"],input[type="image"],input[type="button"],[role="button"],[role="menuitem"]';
  const FIELD = 'textarea,input,[contenteditable="true"],[contenteditable=""],[contenteditable="plaintext-only"]';
  const isWrite = (f) => {
    if (f.tagName === 'INPUT' && !/^(text|email|tel|url|number|file|)$/.test((f.getAttribute('type') || '').toLowerCase())) return false;
    if (/searchbox/.test(f.getAttribute('role') || '') || f.getAttribute('name') === 'q' || /search/i.test((f.getAttribute('aria-label') || '') + (f.getAttribute('placeholder') || ''))) return false;
    return !(f.parentElement && f.parentElement.closest('[contenteditable="true"],[contenteditable=""]'));
  };
  const b = enter ? el : (el.closest(BTN + ',a') || el);
  let scope = b.closest('form,[role="dialog"],dialog');
  let whole = false;
  if (!scope) {
    scope = up(b) || b;
    while (up(scope) && !Array.from(scope.querySelectorAll(FIELD)).some(isWrite)) scope = up(scope);
    if (enter) { let n = scope; for (let i = 0; i < 4 && up(n) && !n.querySelector(BTN); i++) n = up(n); scope = n; }
    whole = scope === document.body || scope === document.documentElement;
  }
  const fields = Array.from(scope.querySelectorAll(FIELD)).filter(isWrite);
  if (enter && isWrite(el) && !fields.includes(el)) fields.push(el);
  const values = [];
  let wrote = false;
  for (const f of fields.slice(0, 40)) {
    if (f.type === 'file') { for (const x of Array.from(f.files || [])) { values.push(x.name); wrote = true; } continue; }
    const v = f === el && typeof text === 'string' ? text : ('value' in f && f.tagName !== 'DIV' ? f.value : f.innerText);
    if (!clean(v)) continue;
    values.push(String(v).slice(0, 4000));
    if (f.tagName !== 'INPUT') wrote = true;
  }
  const form = scope.tagName === 'FORM' ? scope : null;
  const labels = enter ? [el.getAttribute('aria-label'), el.getAttribute('placeholder'), el.getAttribute('data-placeholder')].map(clean).filter(Boolean) : names(b);
  const password = Boolean(scope.querySelector('input[type="password"]'));
  return {
    labels, enter: Boolean(enter), values, page: location.href,
    link: b.tagName === 'A' && b.getAttribute('role') !== 'button',
    buttons: enter && !whole ? Array.from(scope.querySelectorAll(BTN)).slice(0, 30).flatMap(names) : [],
    harmless: password || Boolean(form && ((form.getAttribute('method') || '').toLowerCase() === 'get' || form.getAttribute('role') === 'search')) || (enter && !isWrite(el)),
    unnamed_submit: !enter && !labels.length && wrote && Boolean(form) && (b.type === 'submit' || b.type === 'image'),
  };
}
function deepActive() {
  let el = document.activeElement;
  for (let i = 0; el && i < 8; i++) {
    let sub = el.shadowRoot && el.shadowRoot.activeElement;
    if (!sub && el.tagName === 'IFRAME') { try { sub = el.contentDocument && el.contentDocument.activeElement; } catch (e) {} }
    if (!sub) break;
    el = sub;
  }
  return el;
}
function pressOf(el, text) {
  if (!el || el === document.body) return null;
  const field = el.isContentEditable || el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && !/^(submit|button|image|checkbox|radio|file)$/.test(el.type));
  return commitOf(el, field, text);
}
