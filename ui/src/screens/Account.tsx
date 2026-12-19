// Your account (ADR 0040): the signed-in person's own email, role and ways to sign in. Change or
// set a password, and turn Google or GitHub off or on for this account. The daemon checks all of
// it again: the current password, its rate limit, and that you always keep one way in.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type AccountInfo, type AccountProvider, type Me } from "@/api";
import { Banner, Button, Facts, Icon, SectionLabel, TopBar } from "@/components/ui-kit";
import { ProviderLogo } from "@/components/ProviderLogo";
import { Sheet } from "@/components/Sheet";

const ROLE = { owner: "Owner", admin: "Admin", developer: "Developer" } as const;
const MIN = 10;

type Open = { kind: "password" } | { kind: "remove"; p: AccountProvider };

export function Account({ me, onSignOut }: { me: Me; onSignOut: () => void }) {
  const [a, setA] = useState<AccountInfo | null>(null);
  const [error, setError] = useState("");
  const [done, setDone] = useState("");
  const [open, setOpen] = useState<Open | null>(null);
  const [busy, setBusy] = useState("");

  const load = useCallback(() => {
    api.account().then(
      (r) => {
        setA(r);
        setError("");
      },
      (e) => setError(e instanceof HttpError ? e.body.message : "Could not load your account."),
    );
  }, []);
  useEffect(load, [load]);

  // how this account signs in: the password, then each linked provider, each with its mark
  const methods = a
    ? [
        ...(a.password ? [{ key: "password", label: "Password", mark: <Icon name="key-round" small /> }] : []),
        ...a.providers.filter((p) => p.linked).map((p) => ({ key: p.provider, label: p.label, mark: <ProviderLogo provider={p.provider} small /> })),
      ]
    : [];
  // another way in when this provider goes: a password, or another provider tied to the account
  const otherWay = (p: AccountProvider) => !!a && (a.password || a.providers.some((o) => o.provider !== p.provider && o.linked && !o.off));

  const sendVerify = async () => {
    setBusy("verify");
    setError("");
    try {
      await api.sendVerify();
      setDone(`We emailed a link to ${me.user}. Open it to verify your email.`);
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "It did not work.");
    } finally {
      setBusy("");
    }
  };

  const toggleAlerts = async (on: boolean) => {
    setBusy("alerts");
    setError("");
    try {
      await api.setAlerts(on);
      setDone(on ? "Alerts are on. You get one email per problem, and one when it is over." : "Alerts are off for you.");
      load();
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "It did not work.");
    } finally {
      setBusy("");
    }
  };

  const link = async (p: AccountProvider) => {
    setBusy(p.provider);
    setError("");
    try {
      if (p.off) await api.signinOn(p.provider);
      // the provider's sign-in ties it to this account (by your email) and comes back here
      window.location.assign(`/auth/oidc/${p.provider}/dashboard`);
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "It did not work.");
      setBusy("");
    }
  };

  return (
    <div className="page">
      <TopBar title="Your account" sub={me.user} />
      {error && <Banner title="Something went wrong">{error}</Banner>}
      {done && (
        <Banner tone="ok" title="Saved">
          {done}
        </Banner>
      )}

      <section className="section" aria-labelledby="acct">
        <SectionLabel>
          <span id="acct">Account</span>
        </SectionLabel>
        <Facts
          label="Account"
          rows={[
            ["Email", me.user],
            a && ["Verified", a.email_verified ? "Yes" : "Not yet"],
            ["Role", ROLE[me.role]],
            a && [
              "Signs in with",
              methods.length ? (
                <span className="signin-methods">
                  {methods.map((m) => (
                    <span key={m.key} className="signin-method">
                      {m.mark}
                      {m.label}
                    </span>
                  ))}
                </span>
              ) : (
                "nothing yet"
              ),
            ],
          ]}
        />
        {a && a.email && !a.email_verified && (
          <Button block tone="secondary" disabled={busy !== ""} onClick={sendVerify}>
            {busy === "verify" ? "Sending…" : "Email me a verification link"}
          </Button>
        )}
      </section>

      {a && a.alerts !== undefined && (
        <section className="section" aria-labelledby="alerts">
          <SectionLabel>
            <span id="alerts">Alerts</span>
          </SectionLabel>
          {a.email ? (
            <ul className="list" aria-label="Alerts">
              <li>
                <div className="row">
                  <span className="row-main">
                    <span className="row-name">Email me when something breaks</span>
                    <span className="row-meta">
                      {a.alerts
                        ? "On · failed deploys, apps down, backups, disk, certificates"
                        : "Off · you get no alert emails"}
                    </span>
                  </span>
                  <span className="row-trail">
                    <Button tone="ghost" size="sm" disabled={busy !== ""} onClick={() => toggleAlerts(!a.alerts)}>
                      {busy === "alerts" ? "Saving…" : a.alerts ? "Turn off" : "Turn on"}
                    </Button>
                  </span>
                </div>
              </li>
            </ul>
          ) : (
            <p className="note">This server does not send email yet, so alerts are off. Set up SMTP to get them (see Email in the docs).</p>
          )}
        </section>
      )}

      <section className="section" aria-labelledby="pw">
        <SectionLabel>
          <span id="pw">Password</span>
        </SectionLabel>
        {a === null ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : (
          <>
            <p className="note">
              {a.password
                ? "Changing it signs you out everywhere else. This device stays signed in."
                : `You sign in with ${a.providers.filter((p) => p.linked).map((p) => p.label).join(" or ") || "another provider"}. A password lets you sign in without it too.`}
            </p>
            <Button block tone="secondary" onClick={() => setOpen({ kind: "password" })}>
              {a.password ? "Change password" : "Set a password"}
            </Button>
          </>
        )}
      </section>

      {a && a.providers.length > 0 && (
        <section className="section" aria-labelledby="providers">
          <SectionLabel>
            <span id="providers">Google and GitHub</span>
          </SectionLabel>
          <ul className="list" aria-label="Sign-in providers">
            {a.providers.map((p) => (
              <li key={p.provider}>
                <div className="row">
                  <span className="row-logo" data-dim={p.linked ? undefined : "true"}>
                    <ProviderLogo provider={p.provider} />
                  </span>
                  <span className="row-main">
                    <span className="row-name">{p.label}</span>
                    <span className="row-meta">
                      {p.linked
                        ? "Linked · signs you in"
                        : p.off
                          ? "Off · does not sign you in"
                          : `Not linked yet · ${p.label} with ${me.user} signs you in`}
                    </span>
                  </span>
                  <span className="row-trail">
                    {p.linked ? (
                      <Button tone="ghost" size="sm" className="text-danger" aria-label={`Remove ${p.label}`} onClick={() => setOpen({ kind: "remove", p })}>
                        Remove
                      </Button>
                    ) : (
                      <Button tone="ghost" size="sm" aria-label={`Link ${p.label}`} disabled={busy !== ""} onClick={() => link(p)}>
                        {busy === p.provider ? "Opening…" : "Link"}
                      </Button>
                    )}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="section">
        <Button block tone="secondary" onClick={onSignOut}>
          Sign out of this device
        </Button>
      </section>

      <PasswordSheet
        open={open?.kind === "password"}
        email={me.user}
        hasPassword={!!a?.password}
        close={() => setOpen(null)}
        saved={() => {
          setOpen(null);
          setDone(a?.password ? "Password changed. Your other sessions were signed out." : "Password set. You can now sign in with it too.");
          load();
        }}
      />
      <RemoveSheet
        p={open?.kind === "remove" ? open.p : null}
        blocked={open?.kind === "remove" && !otherWay(open.p)}
        close={() => setOpen(null)}
        removed={(p) => {
          setOpen(null);
          setDone(`${p.label} no longer signs you in. Link it again here any time.`);
          load();
        }}
      />
    </div>
  );
}

function PasswordSheet({ open, email, hasPassword, close, saved }: { open: boolean; email: string; hasPassword: boolean; close: () => void; saved: () => void }) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [was, setWas] = useState(false);
  const first = useRef<HTMLInputElement>(null);
  if (open !== was) {
    setWas(open);
    if (open) {
      setCurrent("");
      setNext("");
      setAgain("");
      setError("");
    }
  }
  const short = next.length > 0 && next.length < MIN;
  const differs = again.length > 0 && again !== next;
  const ready = next.length >= MIN && again === next && (!hasPassword || current.length > 0);

  const save = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready || busy) return;
    setBusy(true);
    setError("");
    try {
      await api.setPassword(email, next, hasPassword ? current : undefined);
      saved();
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "It did not work.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet
      open={open}
      onOpenChange={(v) => !v && !busy && close()}
      title={hasPassword ? "Change password" : "Set a password"}
      description={hasPassword ? "Your other devices and the CLI sign out. This one stays signed in." : "Then you can sign in with your email and this password too."}
      initialFocus={first}
    >
      <form className="form" onSubmit={save}>
        {/* tells the browser's password manager which account this password is for */}
        <input className="sr-only" type="email" name="username" autoComplete="username" value={email} readOnly tabIndex={-1} aria-hidden="true" />
        {hasPassword && (
          <div className="field">
            <label htmlFor="pw-current">Current password</label>
            <input id="pw-current" ref={first} type="password" name="current-password" autoComplete="current-password" value={current} onChange={(e) => setCurrent(e.target.value)} />
          </div>
        )}
        <div className="field">
          <label htmlFor="pw-new">New password</label>
          <input
            id="pw-new"
            ref={hasPassword ? undefined : first}
            type="password"
            name="new-password"
            autoComplete="new-password"
            minLength={MIN}
            aria-invalid={short || undefined}
            aria-describedby="pw-new-hint"
            value={next}
            onChange={(e) => setNext(e.target.value)}
          />
          <span className="hint" id="pw-new-hint">
            At least {MIN} characters.
          </span>
        </div>
        <div className="field">
          <label htmlFor="pw-again">New password again</label>
          <input id="pw-again" type="password" name="confirm-password" autoComplete="new-password" aria-invalid={differs || undefined} value={again} onChange={(e) => setAgain(e.target.value)} />
          {differs && <span className="hint text-danger">The two passwords differ.</span>}
        </div>
        <div aria-live="polite" className="form-error">
          {error}
        </div>
        <div className="sheet-actions">
          <Button block type="submit" disabled={!ready || busy}>
            {busy ? "Saving…" : hasPassword ? "Change password" : "Set password"}
          </Button>
          <Button block tone="secondary" type="button" disabled={busy} onClick={close}>
            Cancel
          </Button>
        </div>
      </form>
    </Sheet>
  );
}

function RemoveSheet({ p, blocked, close, removed }: { p: AccountProvider | null; blocked: boolean; close: () => void; removed: (p: AccountProvider) => void }) {
  const [kept, setKept] = useState<AccountProvider | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  if (p && p !== kept) {
    setKept(p);
    setError("");
  }
  const shown = p ?? kept;
  const remove = async () => {
    if (!shown) return;
    setBusy(true);
    setError("");
    try {
      await api.signinOff(shown.provider);
      removed(shown);
    } catch (e) {
      setError(e instanceof HttpError ? (e.body.hint ? `${e.body.message}. ${e.body.hint}` : e.body.message) : "It did not work.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Sheet
      open={p !== null}
      onOpenChange={(v) => !v && !busy && close()}
      title={blocked ? `${shown?.label} is your only way in` : `Remove ${shown?.label}?`}
      description={
        blocked
          ? "Set a password first, then you can remove it."
          : `${shown?.label} stops signing you in to this account, until you link it again here. Sessions you have now stay signed in.`
      }
    >
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {!blocked && (
          <Button block tone="danger" disabled={busy} onClick={remove}>
            {busy ? "Removing…" : `Remove ${shown?.label}`}
          </Button>
        )}
        <Button block tone="secondary" disabled={busy} onClick={close}>
          {blocked ? "OK" : "Keep it"}
        </Button>
      </div>
    </Sheet>
  );
}
