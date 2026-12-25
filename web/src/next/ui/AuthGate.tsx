import { lazy, Suspense, useEffect, useState, type ReactNode } from "react";
import { setToken, token, tokenFromRedirect } from "../../api";
import { usePrefs } from "../../prefs";
import { useMachines } from "../../remote";

const SignInLazy = lazy(() => import("../../pages/SignIn").then((m) => ({ default: m.SignIn })));

function useSignedIn(): boolean {
  const [signedIn, setSignedIn] = useState(() => {
    const handed = tokenFromRedirect();
    if (handed) {
      setToken(handed);
      window.history.replaceState(null, "", window.location.pathname + window.location.search);
    }
    return token() !== null;
  });

  useEffect(() => {
    const update = () => setSignedIn(token() !== null);
    window.addEventListener("taskmaster-auth", update);
    window.addEventListener("storage", update);
    return () => {
      window.removeEventListener("taskmaster-auth", update);
      window.removeEventListener("storage", update);
    };
  }, []);

  return signedIn;
}

/**
 * Keeps the old app's sign-in and pairing gate before any daemon data loads.
 * Also keeps paired remote machines refreshed via `remote.ts` when configured.
 */
export function AuthGate({ children }: { children: ReactNode }) {
  const signedIn = useSignedIn();
  const p = usePrefs();
  useMachines(p.daemons, signedIn);

  useEffect(() => {
    if (!signedIn) return;
    // If a pairing link is opened while already signed in, drop `#code=` without consuming it.
    if (new URLSearchParams(window.location.hash.slice(1)).has("code")) {
      window.history.replaceState(null, "", window.location.pathname + window.location.search);
    }
  }, [signedIn]);

  if (!signedIn) {
    return (
      <Suspense fallback={<div className="tm-boot-quiet" role="status">Connecting…</div>}>
        <div className="tm-signin-wrap">
          <SignInLazy />
        </div>
      </Suspense>
    );
  }

  return <>{children}</>;
}
