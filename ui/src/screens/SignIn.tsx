import { useEffect, useState, type FormEvent } from "react";
import { api, HttpError, type Me } from "@/api";
import { Button } from "@/components/ui-kit";

// Why a Google sign-in came back without a session (the daemon sends a fixed code, never text).
const GOOGLE_ERRORS: Record<string, string> = {
  cancelled: "The Google sign-in was cancelled.",
  "no-access": "That Google account has no access to this server. Ask an Admin to invite your email.",
  expired: "That sign-in took too long. Try again.",
  failed: "Google sign-in did not work. Try again, or use your password.",
  off: "Google sign-in is not set up on this server.",
  busy: "Too many sign-ins from here. Wait a few minutes.",
};

export function SignIn({ onSignedIn }: { onSignedIn: (me: Me) => void }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState(() => GOOGLE_ERRORS[new URLSearchParams(window.location.search).get("google") ?? ""] ?? "");
  const [busy, setBusy] = useState(false);
  const [google, setGoogle] = useState(false);

  useEffect(() => {
    api.authMethods().then((m) => setGoogle(m.google), () => setGoogle(false));
    // the reason is shown once; a reload should not show it again
    if (window.location.search) window.history.replaceState(null, "", window.location.pathname);
  }, []);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      onSignedIn(await api.signIn(email.trim(), password));
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "Could not reach the server.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <main className="signin">
      <div className="signin-head">
        <picture>
          <source srcSet="/img/crabploy-mark-red-dark.svg" media="(prefers-color-scheme: dark)" />
          <img src="/img/crabploy-mark-red.svg" alt="" width={48} height={30} />
        </picture>
        <h1>Sign in</h1>
        <div className="signin-host">{window.location.host}</div>
      </div>
      <form className="form" onSubmit={submit} noValidate>
        <div className="field">
          <label htmlFor="email">Email</label>
          {/* noValidate on the form: an account from before emails still types its old name (ADR 0038) */}
          <input
            id="email"
            name="email"
            type="email"
            inputMode="email"
            autoComplete="username"
            autoCapitalize="none"
            spellCheck={false}
            required
            value={email}
            onChange={(e) => setEmail(e.target.value)}
          />
        </div>
        <div className="field">
          <label htmlFor="password">Password</label>
          <input
            id="password"
            name="password"
            type="password"
            autoComplete="current-password"
            required
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        </div>
        <div aria-live="polite" className="form-error">
          {error}
        </div>
        <Button type="submit" block disabled={busy || !email || !password}>
          {busy ? "Signing in…" : "Sign in"}
        </Button>
      </form>
      {google && (
        <>
          <div className="or" aria-hidden="true">
            or
          </div>
          {/* a full-page navigation: the daemon sends the browser to Google and back */}
          <a className="btn btn-google" data-tone="secondary" data-block="true" href="/auth/oidc/google/dashboard">
            <svg className="icon" viewBox="0 0 24 24" aria-hidden="true">
              <path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.27-4.74 3.27-8.1z" />
              <path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84A11 11 0 0 0 12 23z" />
              <path fill="#FBBC05" d="M5.84 14.1A6.6 6.6 0 0 1 5.5 12c0-.73.13-1.44.34-2.1V7.06H2.18A11 11 0 0 0 1 12c0 1.78.43 3.46 1.18 4.94l3.66-2.84z" />
              <path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15A10.95 10.95 0 0 0 12 1 11 11 0 0 0 2.18 7.06l3.66 2.84C6.71 7.3 9.14 5.38 12 5.38z" />
            </svg>
            Continue with Google
          </a>
        </>
      )}
      <p className="signin-foot">
        Lost access? On the server run <span className="mono">crabployd reset-admin</span>
      </p>
    </main>
  );
}
