/* What the page shows about a message, a payment or a deletion. One read, no change.
 * The daemon runs this same file in the bot's own browser (outcome.rs).
 * `needle` is the text that was typed, in lower case. `roots` is a list of `{ root }`.
 */
function lookAtPage(needle, roots) {
  const lc = (s) => String(s || '').replace(/\s+/g, ' ').trim().toLowerCase();
  const FIELD = 'textarea,input,[contenteditable="true"],[contenteditable=""],[contenteditable="plaintext-only"]';
  const NOTICE = '[role="alert"],[role="status"],[role="alertdialog"],[aria-live],[class*="error" i],[class*="alert" i],[class*="toast" i],[class*="snack" i],[class*="invalid" i],[id*="error" i],[id*="status" i],[id*="notice" i]';
  const STEM = /sen[dt]|submi|post|publish|deliver|thank|receiv|fail|error|wrong|try again|declin|reject|order|payment|purchase|donation|transfer|booking|delet|remov|erased|trash|required|invalid|please|unable|upload/i;
  const BUSY = /^(sending|posting|submitting|publishing|uploading|processing)\b/i;
  const count = (raw) => {
    if (!needle) return 0;
    // A short word is counted only as a line of its own, or after a name: "You: ok". A file name is
    // special enough to be found anywhere.
    if (needle.length < 12 && !/\S\.[a-z0-9]{2,5}$/.test(needle)) return raw.split('\n').map(lc).filter((l) => l === needle || (l.endsWith(`: ${needle}`) && l.length < needle.length + 40)).length;
    return lc(raw).split(needle).length - 1;
  };
  const seen = (el) => { const r = el.getBoundingClientRect(); const s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.opacity !== '0'; };
  let boxed = false, shown = 0, busy = document.readyState === 'loading', hash = 0;
  const lines = [], alerts = [];
  const add = (list, raw, cap) => {
    for (const l of raw.split('\n')) {
      const line = l.replace(/\s+/g, ' ').trim();
      if (line.length < 3 || line.length > 160) continue;
      if (BUSY.test(line)) busy = true;
      if (list.length < cap && STEM.test(line)) list.push(line);
    }
  };
  for (const { root } of roots) {
    const raw = String(root.body ? root.body.innerText : Array.from(root.children || []).map((c) => c.innerText || '').join('\n')).slice(0, 400000);
    shown += count(raw);
    add(lines, raw, 60);
    const hashLen = Math.min(raw.length, 65536);
    for (let i = 0; i < hashLen; i++) hash = (hash * 31 + raw.charCodeAt(i)) | 0;
    for (const f of root.querySelectorAll(FIELD)) {
      const editable = f.tagName !== 'INPUT' && f.tagName !== 'TEXTAREA';
      if (editable && f.parentElement && f.parentElement.closest('[contenteditable="true"],[contenteditable=""]')) continue;
      const v = editable ? f.innerText : (f.type === 'password' ? '' : f.value);
      if (editable) shown -= count(String(v || ''));
      if (needle && lc(v).includes(needle) && seen(f)) boxed = true;
    }
    for (const n of Array.from(root.querySelectorAll(NOTICE)).slice(0, 60)) {
      if (n.matches(FIELD) || n.closest('[role="log"]') || !seen(n)) continue;
      const t = String(n.innerText || '');
      if (t.length <= 300) add(alerts, t, 20);
    }
    if (root.querySelector('[aria-busy="true"]')) busy = true;
  }
  return { url: location.href, boxed, shown: Math.max(0, shown), lines, alerts, busy, hash: String(hash) };
}
