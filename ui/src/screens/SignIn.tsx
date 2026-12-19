import { useEffect, useState, type FormEvent } from "react";
import { api, HttpError, type Me } from "@/api";
import { Button } from "@/components/ui-kit";
import { ProviderLogo } from "@/components/ProviderLogo";

// Why a Google or GitHub sign-in came back without a session (the daemon sends a fixed code and
// the provider's name, never text).
const PROVIDERS: Record<string, string> = { google: "Google", github: "GitHub" };
const SIGNIN_ERRORS: Record<string, (p: string) => string> = {
  cancelled: (p) => `The ${p} sign-in was cancelled.`,
  "no-access": (p) => `That ${p} account has no access to this server. Ask an Admin to invite your email.`,
  expired: () => "That sign-in took too long. Try again.",
  failed: (p) => `${p} sign-in did not work. Try again, or use your password.`,
  off: (p) => `${p} sign-in is not set up on this server.`,
  "turned-off": (p) => `${p} sign-in is turned off for your account. Sign in another way, then link it again under Your account.`,
  busy: () => "Too many sign-ins from here. Wait a few minutes.",
};

function reasonFromUrl(): string {
  const q = new URLSearchParams(window.location.search);
  const say = SIGNIN_ERRORS[q.get("signin") ?? ""];
  return say ? say(PROVIDERS[q.get("provider") ?? ""] ?? "That") : "";
}

export function SignIn({ onSignedIn }: { onSignedIn: (me: Me) => void }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState(reasonFromUrl);
  const [busy, setBusy] = useState(false);
  const [methods, setMethods] = useState({ google: false, github: false });

  useEffect(() => {
    api.authMethods().then(
      (m) => setMethods({ google: m.google, github: !!m.github }),
      () => setMethods({ google: false, github: false }),
    );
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
      {(methods.google || methods.github) && (
        <div className="or" aria-hidden="true">
          or
        </div>
      )}
      {methods.google && (
        <>
          {/* a full-page navigation: the daemon sends the browser to Google and back */}
          <a className="btn btn-google" data-tone="secondary" data-block="true" href="/auth/oidc/google/dashboard">
            <ProviderLogo provider="google" />
            Continue with Google
          </a>
        </>
      )}
      {methods.github && (
        <a className="btn btn-google" data-tone="secondary" data-block="true" href="/auth/oidc/github/dashboard">
          <ProviderLogo provider="github" />
          Continue with GitHub
        </a>
      )}
      <p className="signin-foot">
        Lost access? On the server run <span className="mono">crabployd reset-admin</span>
      </p>
    </main>
  );
}
