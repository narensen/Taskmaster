/* While a person shows Taskmaster how something is done, tell which button was pressed and which words
 * went into which field. Loaded only then, told to stop when it ends. A field for a password, a code or
 * a card is named, never read. */
(function initShow(root) {
  if (root.__taskmasterShow) return;

  const clean = (s) => String(s || "").replace(/\s+/g, " ").trim().slice(0, 120);
  const SECRET = /\b(pass(word|code|wort)?|otp|one.?time|verification|security code|cvv|cvc|card.?number|pin|secret|token|api.?key)\b/i;

  function nameOf(el) {
    const by = clean((el.getAttribute("aria-labelledby") || "").split(/\s+/).map((id) => id && document.getElementById(id)?.textContent).filter(Boolean).join(" "));
    const own = el.matches("input,textarea,select,[contenteditable]") ? "" : el.innerText || el.textContent;
    return clean(el.getAttribute("aria-label") || by || el.labels?.[0]?.innerText || own || el.getAttribute("placeholder") || el.getAttribute("title") || el.getAttribute("alt") || el.getAttribute("name"));
  }

  function isSecret(el) {
    const auto = el.getAttribute("autocomplete") || "";
    return el.type === "password" || /password|one-time-code|^cc-/.test(auto) || SECRET.test(`${nameOf(el)} ${el.name || ""} ${el.id || ""}`.replace(/[_-]/g, " "));
  }

  const tell = (what) => {
    try {
      chrome.runtime.sendMessage({ type: "seen", seen: { ...what, title: clean(document.title), url: location.origin + location.pathname } });
    } catch {
      stop(); // The extension was loaded again. This copy is over.
    }
  };

  function onClick(e) {
    const el = e.target.closest?.("a[href],button,summary,label,[role=button],[role=link],[role=tab],[role=menuitem],[role=option],[role=checkbox],[role=switch],[role=radio],input[type=submit],input[type=button],input[type=checkbox],input[type=radio]");
    const name = el && nameOf(el);
    if (name) tell({ kind: "press", role: el.getAttribute("role") || el.tagName.toLowerCase(), name });
  }

  function onDone(e) {
    const el = e.target;
    if (!el.matches?.("input,textarea,select,[contenteditable]:not([contenteditable=false])") || /^(checkbox|radio|submit|button|hidden)$/.test(el.type || "")) return;
    const name = nameOf(el);
    if (el.type === "file") return el.files?.length ? tell({ kind: "pick", name: name || "file", text: [...el.files].map((f) => f.name).join(", ") }) : undefined;
    const text = clean(el.tagName === "SELECT" ? el.selectedOptions[0]?.textContent : (el.value ?? el.innerText));
    if (!text || el.__taskmasterSaid === text) return;
    el.__taskmasterSaid = text;
    if (isSecret(el)) return tell({ kind: "secret", name: name || "a secret field" });
    tell({ kind: el.tagName === "SELECT" ? "pick" : "type", name, text: String(el.value ?? el.innerText).trim().slice(0, 600) || text });
  }

  const onKey = (e) => e.key === "Enter" && !e.shiftKey && onDone(e);
  function stop() {
    document.removeEventListener("click", onClick, true);
    document.removeEventListener("focusout", onDone, true);
    document.removeEventListener("change", onDone, true);
    document.removeEventListener("keydown", onKey, true);
    delete root.__taskmasterShow;
  }
  document.addEventListener("click", onClick, true);
  document.addEventListener("focusout", onDone, true);
  document.addEventListener("change", onDone, true);
  document.addEventListener("keydown", onKey, true);
  root.__taskmasterShow = { stop };
  if (root.top === root) tell({ kind: "open" });
})(typeof window !== "undefined" ? window : globalThis);
