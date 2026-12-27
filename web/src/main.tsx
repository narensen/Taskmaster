import { liftBoot } from "./boot";
import { isNextRoute } from "./next/routes";

const TOKEN_KEY = "taskmaster.token";

// Account OAuth redirects back with `#token=...` (often on `/signed-in`).
// Store it before choosing the shell so signing in always lands in the bot room.
const handed = new URLSearchParams(window.location.hash.slice(1)).get("token");
if (handed) {
  localStorage.setItem(TOKEN_KEY, handed);
  window.dispatchEvent(new Event("taskmaster-auth"));
  const back =
    window.location.pathname === "/signed-in"
      ? "/"
      : window.location.pathname + window.location.search;
  window.history.replaceState(null, "", back);
}

// Links saved before the new shell name a tab of the old settings screen, which now lives in Studio.
if (window.location.pathname === "/settings" && (new URLSearchParams(window.location.search).has("tab") || window.location.hash)) {
  window.history.replaceState(null, "", `/studio/settings${window.location.search}${window.location.hash}`);
}

const root = document.getElementById("root")!;

const load = isNextRoute(window.location.pathname)
  ? import("./next/entry").then(({ mountNext }) => mountNext(root))
  : import("./legacyEntry").then(({ mountLegacy }) => mountLegacy(root));

void load.then(liftBoot, (err: unknown) => {
  document.getElementById("tm-boot")?.remove();
  const detail = err instanceof Error ? err.message : String(err);
  root.innerHTML = "";
  const box = document.createElement("div");
  box.className = "tm-boot";
  box.setAttribute("role", "alert");
  box.setAttribute("data-testid", "crash-guard");
  const stage = document.createElement("div");
  stage.className = "tm-boot-stage";
  const title = document.createElement("div");
  title.className = "tm-boot-wordmark";
  title.textContent = "This screen stopped working";
  const sub = document.createElement("div");
  sub.className = "tm-boot-sub";
  sub.textContent = "Your bots and chats are safe. Reload to carry on.";
  const btn = document.createElement("button");
  btn.type = "button";
  btn.textContent = "Reload";
  btn.style.cssText =
    "padding:8px 16px;border-radius:8px;border:1px solid var(--tm-boot-line);background:var(--tm-boot-ink);color:var(--tm-boot-bg);font:inherit;cursor:pointer";
  btn.addEventListener("click", () => window.location.reload());
  stage.append(title, sub, btn);
  if (detail) {
    const pre = document.createElement("pre");
    pre.className = "tm-boot-sub";
    pre.style.cssText = "max-width:480px;white-space:pre-wrap;margin:0";
    pre.textContent = detail;
    stage.append(pre);
  }
  box.append(stage);
  root.append(box);
});
