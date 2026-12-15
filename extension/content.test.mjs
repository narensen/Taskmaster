import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

function makeFakeDom() {
  const events = [];
  const makeEl = (tag, attrs = {}, text = "", rect = { left: 10, top: 20, width: 100, height: 32 }) => {
    const el = {
      tagName: tag.toUpperCase(),
      id: attrs.id || "",
      value: attrs.value || "",
      disabled: Boolean(attrs.disabled),
      isConnected: true,
      isContentEditable: attrs.contenteditable === "true",
      innerText: text,
      textContent: text,
      href: attrs.href || "",
      options: attrs.options || [],
      _attrs: attrs,
      getAttribute(k) {
        return k in this._attrs ? String(this._attrs[k]) : null;
      },
      getBoundingClientRect() {
        return rect;
      },
      scrollIntoView() {},
      focus() {
        events.push(`focus:${this.id || this.tagName}`);
      },
      click() {
        events.push(`click:${this.id || this.tagName}`);
      },
      dispatchEvent(ev) {
        events.push(`ev:${ev.type}:${this.id || this.tagName}`);
        return true;
      },
      ownerDocument: null,
    };
    return el;
  };

  const email = makeEl("input", { id: "email", type: "email", placeholder: "Email address" });
  const pass = makeEl("input", { id: "pw", type: "password", value: "super-secret" });
  const submit = makeEl("button", { id: "go" }, "Continue");
  const hidden = makeEl("button", { id: "hid" }, "Hidden", { left: 0, top: 0, width: 0, height: 0 });
  const recaptcha = makeEl("iframe", { src: "https://www.google.com/recaptcha/api2/anchor", title: "reCAPTCHA" });

  const all = [email, pass, submit, hidden];
  const doc = {
    title: "Sign In",
    activeElement: email,
    body: { innerText: "Welcome back. Sign in to continue." },
    documentElement: { appendChild() {} },
    defaultView: {
      getComputedStyle() {
        return { display: "block", visibility: "visible", opacity: "1" };
      },
      HTMLInputElement: { prototype: {} },
    },
    getElementById(id) {
      return all.find((e) => e.id === id) || null;
    },
    querySelector(sel) {
      if (sel === "#go") return submit;
      if (sel === "#email") return email;
      if (sel === "input[autocomplete='one-time-code']") return null;
      return null;
    },
    querySelectorAll(sel) {
      if (sel === "iframe") return [recaptcha];
      if (sel === "*") return all;
      if (sel.includes("input")) return all;
      return [];
    },
  };
  for (const el of all) el.ownerDocument = doc;
  return { doc, email, pass, submit, events };
}

test("extension content script indexes visible elements, redacts passwords, fills, clicks, and detects CAPTCHA", () => {
  const { doc, email, events } = makeFakeDom();
  globalThis.document = doc;
  globalThis.innerWidth = 1280;
  globalThis.innerHeight = 720;
  globalThis.scrollY = 0;
  globalThis.location = { href: "https://app.example.com/login" };
  globalThis.MouseEvent = class MouseEvent {
    constructor(type) {
      this.type = type;
    }
  };
  globalThis.Event = class Event {
    constructor(type) {
      this.type = type;
    }
  };
  globalThis.KeyboardEvent = class KeyboardEvent {
    constructor(type, opts = {}) {
      this.type = type;
      this.key = opts.key;
    }
  };
  delete globalThis.__taskmasterExt;

  const ext = require("./content.js");
  const snap = ext.snapshotDom({ max_elements: 20 });
  assert.equal(snap.url, "https://app.example.com/login");
  assert.equal(snap.element_count, 3);
  const pwEntry = snap.elements.find((e) => e.selector === "#pw");
  assert.equal(pwEntry.value, "[redacted]");
  assert.equal(snap.challenge_detected.detected, true);
  assert.equal(snap.challenge_detected.kind, "recaptcha");

  const fill = ext.fillElement({ idx: 1, text: "naren@example.com", submit: true });
  assert.equal(fill.ok, true);
  assert.equal(email.value, "naren@example.com");
  assert.equal(fill.filled.submitted, true);

  const click = ext.clickElement({ text: "Continue" });
  assert.equal(click.ok, true);
  assert.ok(events.includes("click:go"));
});
