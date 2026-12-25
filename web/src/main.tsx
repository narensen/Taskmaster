import { setToken, tokenFromRedirect } from "./api";
import { isNextRoute } from "./next/routes";

// Account OAuth redirects back with `#token=...` (often on `/signed-in`).
// Store it before choosing the shell so signing in always lands in the bot room.
const handed = tokenFromRedirect();
if (handed) {
  setToken(handed);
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

if (isNextRoute(window.location.pathname)) {
  void import("./next/entry").then(({ mountNext }) => mountNext(root));
} else {
  void import("./legacyEntry").then(({ mountLegacy }) => mountLegacy(root));
}
