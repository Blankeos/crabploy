import { useState, type FormEvent } from "react";
import { api, HttpError, type Me } from "@/api";
import { Button } from "@/components/ui-kit";

export function SignIn({ onSignedIn }: { onSignedIn: (me: Me) => void }) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      onSignedIn(await api.signIn(username.trim(), password));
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
          <label htmlFor="username">Username</label>
          <input
            id="username"
            name="username"
            autoComplete="username"
            autoCapitalize="none"
            spellCheck={false}
            required
            value={username}
            onChange={(e) => setUsername(e.target.value)}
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
        <Button type="submit" block disabled={busy || !username || !password}>
          {busy ? "Signing in…" : "Sign in"}
        </Button>
      </form>
    </main>
  );
}
