// The pages behind the links the server emails (ADR 0042): forgot password, choose a new
// password (a reset link or an invitation), and verify an email. They work signed out, look like
// the sign-in screen, and never say whether an account exists.
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { api, HttpError } from "@/api";
import { Banner, Button } from "@/components/ui-kit";
import { useRouter } from "@/router";

const MIN = 10;

function tokenFromUrl(): string {
  return new URLSearchParams(window.location.search).get("token") ?? "";
}

function Frame({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className="signin">
      <div className="signin-head">
        <picture>
          <source srcSet="/img/crabploy-mark-red-dark.svg" media="(prefers-color-scheme: dark)" />
          <img src="/img/crabploy-mark-red.svg" alt="" width={48} height={30} />
        </picture>
        <h1>{title}</h1>
        <div className="signin-host">{window.location.host}</div>
      </div>
      {children}
    </main>
  );
}

function message(e: unknown): string {
  if (e instanceof HttpError) return e.body.hint ? `${e.body.message}. ${e.body.hint}` : e.body.message;
  return "Could not reach the server.";
}

export function EmailLink({ path }: { path: string }) {
  if (path === "/forgot-password") return <Forgot />;
  if (path === "/verify-email") return <Verify />;
  return <NewPassword invite={path === "/invite"} />;
}

function BackToSignIn({ label = "Back to sign in" }: { label?: string }) {
  const { go } = useRouter();
  return (
    <Button block tone="secondary" onClick={() => go("/", true)}>
      {label}
    </Button>
  );
}

function Forgot() {
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState("");

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError("");
    try {
      await api.forgotPassword(email.trim());
      setSent(true);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  };

  if (sent) {
    return (
      <Frame title="Check your email">
        <div className="form">
          <p className="note">
            If an account here uses <span className="mono">{email.trim()}</span>, a link to choose a new password is on its way. It works for 30 minutes.
          </p>
          <BackToSignIn />
        </div>
      </Frame>
    );
  }
  return (
    <Frame title="Forgot password">
      <form className="form" onSubmit={submit} noValidate>
        <p className="note">We email you a link to choose a new one.</p>
        <div className="field">
          <label htmlFor="forgot-email">Email</label>
          <input
            id="forgot-email"
            type="email"
            inputMode="email"
            autoComplete="username"
            autoCapitalize="none"
            spellCheck={false}
            value={email}
            onChange={(e) => setEmail(e.target.value)}
          />
        </div>
        <div aria-live="polite" className="form-error">
          {error}
        </div>
        <Button type="submit" block disabled={busy || !email.trim()}>
          {busy ? "Sending…" : "Email me a link"}
        </Button>
        <BackToSignIn />
      </form>
    </Frame>
  );
}

function NewPassword({ invite }: { invite: boolean }) {
  const [token] = useState(tokenFromUrl);
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState("");
  const [error, setError] = useState("");
  const first = useRef<HTMLInputElement>(null);

  useEffect(() => {
    // the token stays in memory only: a reload or a shared screenshot does not carry it on
    if (window.location.search) window.history.replaceState(null, "", window.location.pathname);
    first.current?.focus();
  }, []);

  const short = next.length > 0 && next.length < MIN;
  const differs = again.length > 0 && again !== next;
  const ready = !!token && next.length >= MIN && again === next;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!ready || busy) return;
    setBusy(true);
    setError("");
    try {
      const r = await api.resetPassword(token, next);
      setDone(r.user);
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  };

  if (done) {
    return (
      <Frame title={invite ? "You're all set" : "Password changed"}>
        <div className="form">
          <Banner tone="ok" title={invite ? "Password set" : "Password changed"}>
            Sign in as {done} with your new password.{invite ? "" : " Every other session was signed out."}
          </Banner>
          <BackToSignIn label="Sign in" />
        </div>
      </Frame>
    );
  }
  if (!token) {
    return (
      <Frame title="This link is incomplete">
        <div className="form">
          <p className="note">Open the link from the email again, the whole of it.</p>
          <BackToSignIn />
        </div>
      </Frame>
    );
  }
  return (
    <Frame title={invite ? "Choose your password" : "Choose a new password"}>
      <form className="form" onSubmit={submit}>
        <div className="field">
          <label htmlFor="link-pw-new">New password</label>
          <input
            id="link-pw-new"
            ref={first}
            type="password"
            name="new-password"
            autoComplete="new-password"
            minLength={MIN}
            aria-invalid={short || undefined}
            aria-describedby="link-pw-hint"
            value={next}
            onChange={(e) => setNext(e.target.value)}
          />
          <span className="hint" id="link-pw-hint">
            At least {MIN} characters.
          </span>
        </div>
        <div className="field">
          <label htmlFor="link-pw-again">New password again</label>
          <input
            id="link-pw-again"
            type="password"
            name="confirm-password"
            autoComplete="new-password"
            aria-invalid={differs || undefined}
            value={again}
            onChange={(e) => setAgain(e.target.value)}
          />
          {differs && <span className="hint text-danger">The two passwords differ.</span>}
        </div>
        <div aria-live="polite" className="form-error">
          {error}
        </div>
        <Button type="submit" block disabled={!ready || busy}>
          {busy ? "Saving…" : invite ? "Set my password" : "Change password"}
        </Button>
      </form>
    </Frame>
  );
}

function Verify() {
  const [token] = useState(tokenFromUrl);
  const [state, setState] = useState<{ ok?: string; error?: string }>({});
  const asked = useRef(false);

  useEffect(() => {
    if (window.location.search) window.history.replaceState(null, "", window.location.pathname);
    if (asked.current) return;
    asked.current = true;
    if (!token) {
      setState({ error: "This link is incomplete. Open the link from the email again, the whole of it." });
      return;
    }
    api.verifyEmail(token).then(
      (r) => setState({ ok: r.user }),
      (e) => setState({ error: message(e) }),
    );
  }, [token]);

  return (
    <Frame title={state.ok ? "Email verified" : state.error ? "Not verified" : "Verifying…"}>
      <div className="form" aria-live="polite">
        {state.ok && (
          <Banner tone="ok" title="Thanks">
            {state.ok} is verified. You can sign in now.
          </Banner>
        )}
        {state.error && <Banner title="That did not work">{state.error}</Banner>}
        {(state.ok || state.error) && <BackToSignIn label="Go to the dashboard" />}
      </div>
    </Frame>
  );
}
