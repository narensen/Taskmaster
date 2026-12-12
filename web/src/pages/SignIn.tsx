import { useEffect, useState } from "react";
import { api, deviceLabel, server, setServer, setToken, signInUrl, type Health, type OwnerAuthStatus } from "../api";
import { Field, Problem, Spinner, useAction } from "../ui";
import { Laptop } from "lucide-react";
import { navigate } from "../router";

/** The one-time code a pairing link carries after `#code=`, if this page was opened from one. */
function linkedCode(): string | null {
  const code = new URLSearchParams(window.location.hash.slice(1)).get("code") ?? new URLSearchParams(window.location.search).get("code");
  return code?.trim() || null;
}

export function SignIn() {
  const [health, setHealth] = useState<Health | null>(null);
  const [authStatus, setAuthStatus] = useState<OwnerAuthStatus | null>(null);
  const [unreachable, setUnreachable] = useState<unknown>(null);
  const [mode, setMode] = useState<"pair" | "password" | "setup">("pair");
  const [code, setCode] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [publicUrl, setPublicUrl] = useState("");
  const [address, setAddress] = useState(server());
  const [editing, setEditing] = useState(false);
  const [pasted, setPasted] = useState("");
  const action = useAction();

  const probe = async () => {
    setUnreachable(null);
    setHealth(null);
    setAuthStatus(null);
    action.clear();
    try {
      const [h, st] = await Promise.all([api.health(), api.authStatus().catch(() => null)]);
      setHealth(h);
      setAuthStatus(st);
      if (st?.username_hint) setUsername((prev) => prev || st.username_hint || "");
      const canPair = h.auth.methods.includes("pairing");
      const login = st?.password_login_enabled || h.auth.methods.includes("password");
      setMode(login && !linkedCode() ? "password" : canPair ? "pair" : "setup");
      setEditing(false);
    } catch (err) {
      setUnreachable(err);
      setEditing(true);
    }
  };

  useEffect(() => {
    void probe();
    // Opened from a pairing link: pair at once, with nothing to type, and take the code out
    // of the address so it is not left in history or shared by accident.
    const linked = linkedCode();
    if (!linked) return;
    const location = new URL(window.location.href);
    location.searchParams.delete("code");
    window.history.replaceState(null, "", location.pathname + location.search);
    setCode(linked);
    setMode("pair");
    void action.run("pair", async () => {
      const me = deviceLabel();
      const { token } = await api.pair(linked.toUpperCase(), me.label, me.kind);
      setToken(token);
      if (window.location.pathname === "/pair") navigate("/", true);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const pair = (event: React.FormEvent) => {
    event.preventDefault();
    void action.run("pair", async () => {
      const me = deviceLabel();
      const { token } = await api.pair(code.trim().toUpperCase(), me.label, me.kind);
      setToken(token);
    });
  };

  const loginPassword = (event: React.FormEvent) => {
    event.preventDefault();
    void action.run("login", async () => {
      const me = deviceLabel();
      const grant = await api.authLogin({
        username: username.trim(),
        password,
        label: me.label,
        kind: me.kind,
      });
      setToken(grant.token);
      if (window.location.pathname === "/pair") navigate("/", true);
    });
  };

  const setupOwner = (event: React.FormEvent) => {
    event.preventDefault();
    void action.run("setup", async () => {
      const me = deviceLabel();
      const grant = await api.authSetup({
        username: username.trim(),
        password,
        label: me.label,
        kind: me.kind,
        public_url: publicUrl.trim() || undefined,
      });
      setToken(grant.token);
      if (window.location.pathname === "/pair") navigate("/", true);
    });
  };

  const methods = health?.auth.methods ?? [];
  const account = methods.includes("account") && health?.auth.sign_in;
  const passwordEnabled = Boolean(authStatus?.password_login_enabled || methods.includes("password"));
  const canSetup = Boolean(authStatus?.can_setup && !passwordEnabled);

  return (
    <main className="signin">
      <div className="signin-card">
        <div className="signin-brand"><Laptop size={19} aria-hidden /> Taskmaster</div>
        <h1>{unreachable ? "Can’t reach Taskmaster" : !health ? "Connecting…" :
          mode === "password" ? "Sign in" : mode === "setup" ? "Create a login" : "Pair this device"}</h1>

        {!health && !unreachable && <Spinner label="Checking the connection" />}
        <Problem error={unreachable ? "Check that Taskmaster is running and the address is correct." : null} onRetry={probe} />

        {health && mode === "password" && passwordEnabled && (
          <form onSubmit={loginPassword} className="stack" data-testid="password-login-form">
            <Field label="Username">
              <input
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                autoComplete="username"
                spellCheck={false}
                placeholder="owner"
                data-testid="login-username"
                autoFocus
              />
            </Field>
            <Field label="Password">
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="current-password"
                placeholder="••••••••"
                data-testid="login-password"
              />
            </Field>
            <button
              className="primary"
              disabled={!username.trim() || password.length < 8 || action.busy !== null}
              data-testid="login-submit"
            >
              {action.busy === "login" ? "Signing in…" : "Sign in"}
            </button>
          </form>
        )}

        {health && mode === "setup" && canSetup && (
          <form onSubmit={setupOwner} className="stack" data-testid="owner-setup-form">
            <Field label="Owner username" hint="Use this login on other devices that can reach this computer.">
              <input
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                autoComplete="username"
                spellCheck={false}
                placeholder="Choose a username"
                data-testid="setup-username"
                autoFocus
              />
            </Field>
            <Field label="Password" hint="Use at least 8 characters.">
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                autoComplete="new-password"
                placeholder="At least 8 characters"
                data-testid="setup-password"
              />
            </Field>
            <Field label="Public HTTPS URL (optional)" hint="Leave blank for a local connection.">
              <input
                value={publicUrl}
                onChange={(e) => setPublicUrl(e.target.value)}
                spellCheck={false}
                placeholder="https://taskmaster.example.com"
                data-testid="setup-public-url"
              />
            </Field>
            <button
              className="primary"
              disabled={!username.trim() || password.length < 8 || action.busy !== null}
              data-testid="setup-submit"
            >
              {action.busy === "setup" ? "Creating login…" : "Create login & sign in"}
            </button>
          </form>
        )}

        {health && mode === "pair" && methods.includes("pairing") && (
          <form onSubmit={pair} className="stack">
            <Field label="Pairing code" hint="Find the code in the startup terminal or daemon log. If you’re signed in elsewhere, open Connect there to create a pairing link.">
              <input
                className="code-input"
                value={code}
                onChange={(e) => setCode(e.target.value)}
                autoComplete="one-time-code"
                autoCapitalize="characters"
                spellCheck={false}
                maxLength={16}
                placeholder="Enter code"
                autoFocus
              />
            </Field>
            <button className="primary" disabled={code.trim().length < 8 || action.busy !== null} data-testid="pair-submit">
              {action.busy === "pair" ? "Pairing…" : "Pair this device"}
            </button>
          </form>
        )}

        {account && (
          <div className="stack">
            {methods.includes("pairing") && <div className="or">or</div>}
            <a className="button" href={signInUrl(account)}>
              Sign in with your account
            </a>
            <details>
              <summary>I have a token</summary>
              <div className="stack">
                <textarea rows={3} aria-label="Account token" value={pasted} onChange={(e) => setPasted(e.target.value)} spellCheck={false} />
                <button className="ghost" disabled={!pasted.trim()} onClick={() => setToken(pasted.trim())}>
                  Use this token
                </button>
              </div>
            </details>
          </div>
        )}

        <Problem error={action.error} />
        {health && (
          <div className="signin-alternatives">
            {(["password", "pair", "setup"] as const).map((method) => {
              if (method === mode || !(method === "password" ? passwordEnabled : method === "pair" ? methods.includes("pairing") : canSetup)) return null;
              return (
                <button key={method} type="button" className="link" data-testid={`signin-tab-${method}`}
                  onClick={() => { action.clear(); setMode(method); setPassword(""); }}>
                  {method === "password" ? "Sign in with a password" : method === "pair" ? "Use a pairing code" : "Create a login"}
                </button>
              );
            })}
            {mode === "pair" && <details><summary>Where is the log?</summary>
              <p>On Linux, open <code>~/.local/state/taskmaster/daemon.log</code> on the computer running Taskmaster. If you set XDG_STATE_HOME, look in its taskmaster folder.</p>
            </details>}
          </div>
        )}

        <div className="server-line">
          {editing ? (
            <form
              className="row"
              onSubmit={(e) => {
                e.preventDefault();
                setServer(address);
                setEditing(false);
                void probe();
              }}
            >
              <input
                value={address}
                onChange={(e) => setAddress(e.target.value)}
                aria-label="Taskmaster server address"
                placeholder="Server address or blank for this server"
                inputMode="url"
                spellCheck={false}
              />
              <button className="ghost small">Connect</button>
            </form>
          ) : (
            <button className="link" onClick={() => setEditing(true)}>
              {server() || "This server"}
              {health && ` · v${health.version}`} · Change address
            </button>
          )}
        </div>
      </div>
    </main>
  );
}
