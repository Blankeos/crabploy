// The People screen (ADR 0035, v2): accounts and roles, API keys, and signed-in sessions. What
// each role may do follows the permission table (ADR 0030): Admins invite Developers, only the
// Owner makes Admins or changes roles; keys are for Admins and the Owner; a Developer sees and
// ends only their own sessions. The daemon checks all of it again.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type KeyInfo, type Me, type NewSecret, type Role, type SessionInfo, type UserInfo } from "@/api";
import { Banner, Button, IconButton, SectionLabel, TopBar } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago } from "@/format";

const ROLE: Record<Role, string> = { owner: "Owner", admin: "Admin", developer: "Developer" };

type Open =
  | { kind: "invite" }
  | { kind: "my-email" }
  | { kind: "manage"; user: UserInfo }
  | { kind: "new-key" }
  | { kind: "roll"; key: KeyInfo }
  | { kind: "delete-key"; key: KeyInfo }
  | { kind: "end-session"; session: SessionInfo };

export function People({ me, onSignOut, onMe }: { me: Me; onSignOut: () => void; onMe: (m: Me) => void }) {
  const admin = me.role !== "developer";
  const [users, setUsers] = useState<UserInfo[] | null>(null);
  const [keys, setKeys] = useState<KeyInfo[] | null>(null);
  const [sessions, setSessions] = useState<SessionInfo[] | null>(null);
  // the providers this server signs in with, as people read them: "Google", "GitHub", "Google or GitHub"
  const [providers, setProviders] = useState("");
  const [error, setError] = useState("");
  const [open, setOpen] = useState<Open | null>(null);

  const load = useCallback(() => {
    const fail = (e: unknown) => setError(e instanceof HttpError ? e.body.message : "Could not load everything.");
    api.sessions().then((r) => setSessions(r.sessions.filter((s) => !s.revoked)), fail);
    if (admin) {
      api.users().then((r) => setUsers(r.users), fail);
      api.keys().then((r) => setKeys(r.keys.filter((k) => !k.revoked)), fail);
      api.authMethods().then(
        (m) => setProviders([m.google && "Google", m.github && "GitHub"].filter(Boolean).join(" or ")),
        () => setProviders(""),
      );
    }
  }, [admin]);
  useEffect(load, [load]);

  const mayManage = (u: UserInfo) =>
    u.user !== me.user && u.role !== "owner" && (me.role === "owner" || (me.role === "admin" && u.role === "developer"));
  const counts = [
    users && `${users.length} people`,
    keys && `${keys.length} keys`,
    sessions && `${sessions.length} session${sessions.length === 1 ? "" : "s"}`,
  ]
    .filter(Boolean)
    .join(" · ");

  return (
    <div className="page">
      <TopBar
        title="People & access"
        sub={counts || " "}
        trail={admin && <IconButton icon="user-plus" label="Invite someone" onClick={() => setOpen({ kind: "invite" })} />}
      />
      {error && <Banner title="Something went wrong">{error}</Banner>}
      {!me.email && (
        <Banner tone="warn" title="Add your email" action="Add email" onAction={() => setOpen({ kind: "my-email" })}>
          You sign in with it from then on, instead of {me.user}.
        </Banner>
      )}
      {!admin && (
        <Banner tone="ok" title="Your sessions only">
          Inviting people and API keys are for Admins and the Owner.
        </Banner>
      )}

      {admin && (
        <section className="section" aria-labelledby="people">
          <SectionLabel>
            <span id="people">People</span>
          </SectionLabel>
          {users === null ? (
            <div className="empty" aria-busy="true">Loading…</div>
          ) : (
            <ul className="list" aria-label="People">
              {users.map((u) => {
                const you = u.user === me.user;
                const seen = u.last_login ? `signed in ${ago(u.last_login)}` : `added ${ago(u.created_at)}, not signed in yet`;
                const body = (
                  <>
                    <span className="row-main">
                      <span className="row-name">{you ? `${u.user} (you)` : u.user}</span>
                      <span className="row-meta">{[u.email ? null : "no email yet", u.google ? "Google" : null, u.github ? "GitHub" : null, seen].filter(Boolean).join(" · ")}</span>
                    </span>
                    <span className="row-trail note">{ROLE[u.role]}</span>
                  </>
                );
                return (
                  <li key={u.user}>
                    {you ? (
                      <button type="button" className="row row-button" onClick={() => setOpen({ kind: "my-email" })}>
                        <span className="sr-only">Change your email: </span>
                        {body}
                      </button>
                    ) : mayManage(u) ? (
                      <button type="button" className="row row-button" onClick={() => setOpen({ kind: "manage", user: u })}>
                        {/* the name is the row's own text, so it says what a sighted person sees */}
                        <span className="sr-only">Manage </span>
                        {body}
                      </button>
                    ) : (
                      <div className="row">{body}</div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          <Button block tone="secondary" onClick={() => setOpen({ kind: "invite" })}>
            Invite someone
          </Button>
        </section>
      )}

      {admin && (
        <section className="section" aria-labelledby="keys">
          <SectionLabel note="for CI and agents">
            <span id="keys">API keys</span>
          </SectionLabel>
          {keys === null ? (
            <div className="empty" aria-busy="true">Loading…</div>
          ) : keys.length === 0 ? (
            <div className="empty">No API keys.</div>
          ) : (
            <ul className="list" aria-label="API keys">
              {keys.map((k) => (
                <li key={k.id}>
                  <div className="row">
                    <span className="row-main">
                      <span className="row-name mono">{k.label}</span>
                      <span className="row-meta">
                        {[ROLE[k.role], k.last_used ? `last used ${ago(k.last_used)}` : "never used", `by ${k.owner}`, k.expires_at && `expires ${ago(k.expires_at).replace(" ago", "")}`]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                    </span>
                    <span className="row-trail row-actions">
                      <Button tone="ghost" size="sm" aria-label={`Roll ${k.label}`} onClick={() => setOpen({ kind: "roll", key: k })}>
                        Roll
                      </Button>
                      <Button tone="ghost" size="sm" className="text-danger" aria-label={`Delete ${k.label}`} onClick={() => setOpen({ kind: "delete-key", key: k })}>
                        Delete
                      </Button>
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
          <Button block tone="secondary" onClick={() => setOpen({ kind: "new-key" })}>
            New API key
          </Button>
        </section>
      )}

      <section className="section" aria-labelledby="sessions">
        <SectionLabel>
          <span id="sessions">{admin ? "Signed in" : "Your sessions"}</span>
        </SectionLabel>
        {sessions === null ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : (
          <ul className="list" aria-label="Sessions">
            {sessions.map((s) => (
              <li key={s.id}>
                <div className="row">
                  <span className="row-main">
                    <span className="row-name">{device(s)}</span>
                    <span className="row-meta">
                      {[s.current ? "this device" : null, admin && s.user !== me.user ? s.user : null, s.last_used ? `last seen ${ago(s.last_used)}` : `signed in ${ago(s.created_at)}`, s.ip]
                        .filter(Boolean)
                        .join(" · ")}
                    </span>
                  </span>
                  <span className="row-trail">
                    {s.current ? (
                      <span className="note">This one</span>
                    ) : (
                      <Button tone="ghost" size="sm" className="text-danger" aria-label={`Sign out ${device(s)}${s.user !== me.user ? ` of ${s.user}` : ""}`} onClick={() => setOpen({ kind: "end-session", session: s })}>
                        Sign out
                      </Button>
                    )}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        )}
        <Button block tone="secondary" onClick={onSignOut}>
          Sign out of this device
        </Button>
      </section>

      <PeopleSheet me={me} providers={providers} open={open} close={() => setOpen(null)} changed={load} onMe={onMe} />
    </div>
  );
}

/** "iPhone · Safari", "Mac · Chrome", or "crabploy CLI · carlo-mbp". */
export function device(s: SessionInfo): string {
  const ua = s.user_agent ?? "";
  if (!ua || /^crabploy/i.test(ua)) return `crabploy CLI${s.label && s.label !== "browser" ? ` · ${s.label}` : ""}`;
  const os = /iPhone/.test(ua) ? "iPhone" : /iPad/.test(ua) ? "iPad" : /Android/.test(ua) ? "Android" : /Mac OS X|Macintosh/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : "Browser";
  const browser = /Edg\//.test(ua) ? "Edge" : /CriOS|Chrome\//.test(ua) ? "Chrome" : /FxiOS|Firefox\//.test(ua) ? "Firefox" : /Safari\//.test(ua) ? "Safari" : "";
  return browser ? `${os} · ${browser}` : os;
}

/** A readable throwaway password the Admin passes on once (the person can change it). */
function newPassword(): string {
  const words = "amber basil cedar delta ember fjord glade harbor indigo juniper kelp lagoon maple nectar orbit pebble quartz river saffron tidal umber velvet willow yarrow zephyr".split(" ");
  const pick = (n: number) => Array.from(crypto.getRandomValues(new Uint32Array(n)), (x) => words[x % words.length]);
  const digits = crypto.getRandomValues(new Uint32Array(1))[0] % 100;
  return `${pick(4).join("-")}-${String(digits).padStart(2, "0")}`;
}

function PeopleSheet({ me, providers, open, close, changed, onMe }: { me: Me; providers: string; open: Open | null; close: () => void; changed: () => void; onMe: (m: Me) => void }) {
  const [kept, setKept] = useState<Open | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [secret, setSecret] = useState<{ title: string; lines: [string, string][]; note: string } | null>(null);
  const [name, setName] = useState("");
  const [role, setRole] = useState<Role>("developer");
  const [password, setPassword] = useState("");
  const [label, setLabel] = useState("");
  const [removing, setRemoving] = useState(false);
  const first = useRef<HTMLInputElement>(null);
  if (open && open !== kept) {
    setKept(open);
    setError("");
    setSecret(null);
    setRemoving(false);
    setName("");
    setLabel("");
    setPassword(newPassword());
    setRole(open.kind === "manage" ? open.user.role : open.kind === "roll" || open.kind === "delete-key" ? open.key.role : "developer");
  }
  const o = open ?? kept;
  const isEmail = /^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(name);
  // with Google or GitHub on, an invitation needs no password: they sign in there
  const googleOnly = providers !== "";

  const act = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError("");
    try {
      await fn();
      changed();
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "It did not work.");
    } finally {
      setBusy(false);
    }
  };
  const shown = (s: NewSecret, verb: string) =>
    setSecret({
      title: `${verb} ${s.label}`,
      lines: [["Key", s.key]],
      note: "Copy it now: it is shown once and never again. Put it in your CI's secrets as CRABPLOY_TOKEN.",
    });

  let title = "";
  let desc = "";
  let body: React.ReactNode = null;
  let primary: { label: string; danger?: boolean; disabled?: boolean; run: () => Promise<void> } | null = null;

  if (o?.kind === "invite") {
    title = "Invite someone";
    desc = googleOnly
      ? `They sign in with ${providers} using this email. Nothing to pass on.`
      : "They sign in with this email and the password below. They can change it after signing in.";
    body = (
      <div className="form">
        <div className="field">
          <label htmlFor="inv-name">Email</label>
          <input id="inv-name" ref={first} type="email" inputMode="email" autoCapitalize="none" autoComplete="off" spellCheck={false} value={name} onChange={(e) => setName(e.target.value.trim())} />
        </div>
        <div className="field">
          <label htmlFor="inv-role">Role</label>
          <select id="inv-role" value={role} onChange={(e) => setRole(e.target.value as Role)}>
            <option value="developer">Developer</option>
            {me.role === "owner" && <option value="admin">Admin</option>}
          </select>
          <span className="hint">Developers deploy, roll back and read logs. They never see env values.</span>
        </div>
        {!googleOnly && (
          <div className="field">
            <label htmlFor="inv-pass">Password</label>
            <input id="inv-pass" className="mono" autoComplete="new-password" spellCheck={false} value={password} onChange={(e) => setPassword(e.target.value)} />
          </div>
        )}
      </div>
    );
    primary = {
      label: "Invite",
      disabled: !isEmail,
      run: () =>
        act(async () => {
          const r = await api.addUser({ email: name, role, password: googleOnly ? "" : password });
          setSecret({
            title: `${r.user} can sign in`,
            lines: googleOnly ? [["Email", r.user]] : [["Email", r.user], ["Password", password]],
            note: googleOnly
              ? `They choose Continue with ${providers.replace(" or ", " or with ")} on the sign-in screen, with this email.`
              : "Pass these on privately. The password is not shown again.",
          });
        }),
    };
  } else if (o?.kind === "manage") {
    const u = o.user;
    title = `Manage ${u.user}`;
    desc = removing
      ? `Removes ${u.user}'s account and signs them out everywhere. API keys they made keep working until you delete them.`
      : `${ROLE[u.role]}${u.last_login ? ` · signed in ${ago(u.last_login)}` : ""}`;
    body = removing ? null : me.role === "owner" ? (
      <div className="form">
        <div className="field">
          <label htmlFor="mg-role">Role</label>
          <select id="mg-role" value={role} onChange={(e) => setRole(e.target.value as Role)}>
            <option value="developer">Developer</option>
            <option value="admin">Admin</option>
          </select>
          <span className="hint">The change applies to their next request, and lowers their API keys with them.</span>
        </div>
      </div>
    ) : null;
    primary = removing
      ? { label: `Remove ${u.user}`, danger: true, run: () => act(async () => void (await api.removeUser(u.user), close())) }
      : me.role === "owner"
        ? { label: "Save role", disabled: role === u.role, run: () => act(async () => void (await api.setRole(u.user, role), close())) }
        : null;
  } else if (o?.kind === "my-email") {
    title = me.email ? "Change your email" : "Add your email";
    desc = me.email ? "You sign in with the new one from then on. You stay signed in here." : `You sign in with it from then on, instead of ${me.user}. You stay signed in here.`;
    body = (
      <div className="form">
        <div className="field">
          <label htmlFor="my-email">Email</label>
          <input id="my-email" ref={first} type="email" inputMode="email" autoCapitalize="none" autoComplete="email" spellCheck={false} placeholder={me.email} value={name} onChange={(e) => setName(e.target.value.trim())} />
          {googleOnly && <span className="hint">{providers} sign-in uses this address too.</span>}
        </div>
      </div>
    );
    primary = {
      label: "Save email",
      disabled: !isEmail || name.toLowerCase() === me.email,
      run: () =>
        act(async () => {
          const r = await api.setEmail(me.user, name);
          onMe({ ...me, user: r.user, email: r.user });
          close();
        }),
    };
  } else if (o?.kind === "new-key") {
    title = "New API key";
    desc = "For CI and agents. The key is shown once.";
    body = (
      <div className="form">
        <div className="field">
          <label htmlFor="key-label">Label</label>
          <input id="key-label" ref={first} className="mono" autoCapitalize="none" autoComplete="off" spellCheck={false} placeholder="github-actions" value={label} onChange={(e) => setLabel(e.target.value.trim())} />
        </div>
        <div className="field">
          <label htmlFor="key-role">Role</label>
          <select id="key-role" value={role} onChange={(e) => setRole(e.target.value as Role)}>
            <option value="developer">Developer</option>
            <option value="admin">Admin</option>
          </select>
          <span className="hint">A key never has more power than you.</span>
        </div>
      </div>
    );
    primary = { label: "Create key", disabled: !label, run: () => act(async () => shown(await api.addKey(label, role), "New key")) };
  } else if (o?.kind === "roll") {
    title = `Roll ${o.key.label}?`;
    desc = "Makes a new secret for the same key, shown once. The old secret stops working at once.";
    primary = { label: "Roll key", run: () => act(async () => shown(await api.rollKey(o.key.id), "New secret for")) };
  } else if (o?.kind === "delete-key") {
    const k = o.key;
    title = `Delete ${k.label}?`;
    desc = `${k.last_used ? `Last used ${ago(k.last_used)}` : "Never used"}. It stops working immediately: anything still using it gets refused.`;
    primary = { label: "Delete key", danger: true, run: () => act(async () => void (await api.deleteKey(k.id), close())) };
  } else if (o?.kind === "end-session") {
    const s = o.session;
    title = "Sign this session out?";
    desc = `${device(s)}${s.user !== me.user ? ` (${s.user})` : ""} needs to sign in again.`;
    primary = { label: "Sign out", danger: true, run: () => act(async () => void (await api.endSession(s.id), close())) };
  }

  return (
    <Sheet open={open !== null} onOpenChange={(v) => !v && !busy && close()} title={secret ? secret.title : title} description={secret ? secret.note : desc} initialFocus={secret ? undefined : first}>
      {secret ? (
        <dl className="facts secret" aria-live="polite">
          {secret.lines.map(([k, v]) => (
            <SecretLine key={k} name={k} value={v} />
          ))}
        </dl>
      ) : (
        body
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {secret ? (
          <Button block onClick={close}>
            Done
          </Button>
        ) : (
          <>
            {primary && (
              <Button block tone={primary.danger ? "danger" : "primary"} disabled={busy || primary.disabled} onClick={primary.run}>
                {busy ? "Working…" : primary.label}
              </Button>
            )}
            {o?.kind === "manage" && !removing && (
              <Button block tone="ghost" className="text-danger" disabled={busy} onClick={() => setRemoving(true)}>
                Remove access
              </Button>
            )}
            <Button block tone="secondary" disabled={busy} onClick={removing ? () => setRemoving(false) : close}>
              {removing ? "Keep them" : "Cancel"}
            </Button>
          </>
        )}
      </div>
    </Sheet>
  );
}

function SecretLine({ name, value }: { name: string; value: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <>
      <dt>{name}</dt>
      <dd className="secret-value">
        <span className="mono">{value}</span>
        <Button
          tone="ghost"
          size="sm"
          aria-label={`Copy ${name.toLowerCase()}`}
          onClick={() => navigator.clipboard?.writeText(value).then(() => setCopied(true), () => setCopied(false))}
        >
          {copied ? "Copied" : "Copy"}
        </Button>
      </dd>
    </>
  );
}
