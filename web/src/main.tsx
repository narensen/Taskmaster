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

const root = document.getElementById("root")!;

if (isNextRoute(window.location.pathname)) {
  void import("./next/entry").then(({ mountNext }) => mountNext(root));
} else {
  void import("./legacyEntry").then(({ mountLegacy }) => mountLegacy(root));
}
