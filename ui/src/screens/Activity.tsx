// The Activity screen (ADR 0035, v2): the audit log in plain words, newest first, by day. Every
// role reads it; for Developers the daemon leaves out IP addresses and token ids. Filters: what
// kind (everything, deploys, access), one app, one person. More loads as you scroll.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type AppStatus, type AuditEntry, type AuditQuery } from "@/api";
import { Banner, Button, Chip, FilterPill, IconButton, SectionLabel, Select, TopBar } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago, clock } from "@/format";

const PAGE = 50;
type Kind = NonNullable<AuditQuery["kind"]>;

export function Activity({ apps }: { apps: AppStatus[] | null }) {
  const [kind, setKind] = useState<Kind>("all");
  const [app, setApp] = useState("");
  const [actor, setActor] = useState("");
  const [entries, setEntries] = useState<AuditEntry[]>([]);
  const [done, setDone] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [filtering, setFiltering] = useState(false);
  const seen = useRef(new Set<string>());
  const gen = useRef(0);
  // the filter now on screen: a page asked for under another filter is never shown
  const showing = useRef("");
  const filter = `${kind}|${app}|${actor}`;
  // the list belongs to one filter: on a change it empties in the same render, so the old list
  // is never on screen under the new filter
  const [listFor, setListFor] = useState(filter);
  if (listFor !== filter) {
    setListFor(filter);
    setEntries([]);
    setDone(false);
    setBusy(true);
  }

  const more = useCallback(
    async (reset: boolean) => {
      if (!reset && showing.current !== filter) return;
      const g = reset ? ++gen.current : gen.current;
      // a new filter never shows the old list under it, even for a moment
      if (reset) {
        setEntries([]);
        setDone(false);
      }
      setBusy(true);
      try {
        const before = reset ? undefined : entries.at(-1)?.id;
        const r = await api.audit({ kind, app: app || undefined, actor: actor || undefined, before, limit: PAGE });
        if (g !== gen.current || showing.current !== filter) return; // a newer filter took over
        r.entries.forEach((e) => e.actor !== "-" && seen.current.add(e.actor));
        setEntries((old) => (reset ? r.entries : [...old, ...r.entries]));
        setDone(r.entries.length < PAGE);
        setError("");
      } catch (e) {
        if (g === gen.current) setError(e instanceof HttpError ? e.body.message : "Could not load the activity.");
      } finally {
        if (g === gen.current) setBusy(false);
      }
    },
    [kind, app, actor, entries, filter],
  );

  // a new filter starts again from the newest
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => {
    showing.current = filter;
    void more(true);
  }, [filter]);

  // load the next page when the end of the list comes into view
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = end.current;
    if (!el || done || busy) return;
    const io = new IntersectionObserver((xs) => xs.some((x) => x.isIntersecting) && more(false), { rootMargin: "400px" });
    io.observe(el);
    return () => io.disconnect();
  }, [done, busy, more]);

  const days = groupByDay(entries);
  const filters = [app && `app ${app}`, actor && `by ${actor}`].filter(Boolean).join(", ");

  return (
    <div className="page">
      <TopBar
        title="Activity"
        sub={filters ? filters : "who did what, newest first"}
        trail={<IconButton icon="list-filter" label="Filter by app or person" onClick={() => setFiltering(true)} />}
      />
      <div className="pills" role="group" aria-label="Show">
        <FilterPill on={kind === "all"} label="Everything" onClick={() => setKind("all")} />
        <FilterPill on={kind === "apps"} label="Deploys" onClick={() => setKind("apps")} />
        <FilterPill on={kind === "access"} label="Access" onClick={() => setKind("access")} />
      </div>
      {error && <Banner title="Something went wrong">{error}</Banner>}
      {days.length === 0 && !busy && !error && <div className="empty">Nothing recorded{filters ? " for this filter" : ""} yet.</div>}
      {days.map(([day, list]) => (
        <section className="section" key={day} aria-label={day}>
          <SectionLabel>{day}</SectionLabel>
          <ul className="list">
            {list.map((e) => {
              const d = describe(e);
              return (
                <li key={e.id}>
                  <div className="row">
                    <span className="row-main">
                      <span className="row-text">{d.title}</span>
                      {d.meta && <span className="row-meta">{d.meta}</span>}
                    </span>
                    <span className="row-trail row-end">
                      <time className="row-time" dateTime={e.at} title={new Date(e.at).toLocaleString()}>
                        {clock(e.at)}
                      </time>
                      {e.result !== "ok" && <Chip tone={e.result === "denied" ? "warn" : "bad"}>{e.result === "denied" ? "refused" : "failed"}</Chip>}
                    </span>
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
      <div ref={end} className="list-end" aria-live="polite">
        {busy ? "Loading…" : done && entries.length > 0 ? "That's everything." : ""}
      </div>
      {!done && !busy && entries.length > 0 && (
        <Button tone="secondary" block onClick={() => more(false)}>
          Load more
        </Button>
      )}
      <p className="note">Secret values are never recorded.</p>

      <Sheet open={filtering} onOpenChange={setFiltering} title="Filter activity" description="One app (with its previews), or one person.">
        <div className="form">
          <div className="field">
            <label htmlFor="f-app">App</label>
            <Select id="f-app" value={app} onChange={(e) => setApp(e.target.value)}>
              <option value="">Any app</option>
              {(apps ?? [])
                .filter((a) => !a.preview)
                .map((a) => (
                  <option key={a.name} value={a.name}>
                    {a.name}
                  </option>
                ))}
            </Select>
          </div>
          <div className="field">
            <label htmlFor="f-actor">Person</label>
            <Select id="f-actor" value={actor} onChange={(e) => setActor(e.target.value)}>
              <option value="">Anyone</option>
              {[...seen.current].sort().map((u) => (
                <option key={u} value={u}>
                  {u}
                </option>
              ))}
            </Select>
          </div>
        </div>
        <div className="sheet-actions">
          <Button block onClick={() => setFiltering(false)}>
            Show
          </Button>
          <Button
            block
            tone="secondary"
            onClick={() => {
              setApp("");
              setActor("");
              setFiltering(false);
            }}
          >
            Clear filters
          </Button>
        </div>
      </Sheet>
    </div>
  );
}

function groupByDay(entries: AuditEntry[]): [string, AuditEntry[]][] {
  const out: [string, AuditEntry[]][] = [];
  const today = new Date().toDateString();
  const yesterday = new Date(Date.now() - 86_400_000).toDateString();
  for (const e of entries) {
    const d = new Date(e.at);
    const ds = d.toDateString();
    const label = ds === today ? "Today" : ds === yesterday ? "Yesterday" : d.toLocaleDateString(undefined, { weekday: "long", month: "short", day: "numeric" });
    const last = out.at(-1);
    if (last && last[0] === label) last[1].push(e);
    else out.push([label, [e]]);
  }
  return out;
}

/** One entry in plain words: only what the log says, nothing guessed. */
export function describe(e: AuditEntry): { title: string; meta: string } {
  const who = e.actor === "-" ? "Someone" : e.actor;
  const t = e.target ?? "";
  const [base, preview] = t.includes("--") ? [t.slice(0, t.indexOf("--")), t.slice(t.indexOf("--") + 2)] : [t, ""];
  const app = preview ? `${base} preview ${preview}` : t;
  const ok = e.result === "ok";
  // "carlo restarted shop", or when refused or failed "carlo tried to restart shop"
  const tried = (verb: string, what: string) => {
    const [past, base] = VERBS[verb];
    return ok ? `${who} ${past} ${what}` : `${who} tried to ${base} ${what}`;
  };
  let title: string;
  switch (e.action) {
    case "deploy":
      title = ok ? `${who} deployed ${app}` : `${who}'s deploy of ${app} didn't go live`;
      break;
    case "rollback":
      title = tried("rolled back", app);
      break;
    case "restart":
      title = tried("restarted", app);
      break;
    case "redeploy":
      title = tried("redeployed", app);
      break;
    case "destroy":
      title = preview ? tried("deleted", `preview ${preview} of ${base}`) : tried("destroyed", app);
      break;
    case "extend":
      title = tried("extended", `preview ${preview} of ${base}`);
      break;
    case "cleanup":
      title = tried("cleaned up", "expired previews");
      break;
    case "env.set":
      title = tried("changed", `env values on ${app}`);
      break;
    case "env.rm":
      title = tried("removed", `env values from ${app}`);
      break;
    case "env.rename":
      title = tried("renamed", `env values on ${app}`);
      break;
    case "env.move":
      title = tried("moved", `env values on ${app}`);
      break;
    case "env.read":
      title = tried("revealed", `env values of ${app}`);
      break;
    case "login":
      title = ok ? `${who} signed in` : `Someone failed to sign in${t ? ` as ${t}` : ""}`;
      break;
    case "login.google":
      title = ok ? `${who} signed in with Google` : "A Google sign-in failed";
      break;
    case "logout":
      title = `${who} signed out`;
      break;
    case "setup":
      title = ok ? `${who} set up the server` : "Someone tried the setup code";
      break;
    case "user.add":
      title = tried("added", t);
      break;
    case "user.rm":
      title = tried("removed", t);
      break;
    case "user.set-role":
      title = tried("changed the role of", t);
      break;
    case "user.passwd":
      title = tried("changed the password of", t);
      break;
    case "user.email":
      title = tried("changed the email of", t);
      break;
    case "owner.transfer":
      title = tried("handed the Owner role to", t);
      break;
    case "key.add":
      title = tried("created", "an API key");
      break;
    case "key.roll":
      title = tried("rolled", "an API key");
      break;
    case "key.revoke":
    case "key.revoke-many":
      title = tried("deleted", "API keys");
      break;
    case "session.revoke":
      title = tried("signed out", "a session");
      break;
    case "session.revoke-all":
      title = tried("signed out", `every session of ${t}`);
      break;
    case "backup-run":
      title = tried("started", "a backup");
      break;
    case "backup-verify":
      title = tried("started", "a restore test");
      break;
    case "server.clean":
      title = e.actor === "-" ? `The daily clean-up ${ok ? "ran" : "stopped halfway"}` : tried("cleaned up", "the server");
      break;
    case "server.clean-daily":
      title = tried("changed", "the daily clean-up");
      break;
    case "restore":
      title = tried("restored", "a backup");
      break;
    default:
      title = `${who} ${e.action}${t ? ` ${t}` : ""}`;
  }
  const meta = [e.detail, e.ip && `from ${e.ip}`, ago(e.at)].filter(Boolean).join(" · ");
  return { title, meta };
}

const VERBS: Record<string, [string, string]> = {
  "rolled back": ["rolled back", "roll back"],
  restarted: ["restarted", "restart"],
  redeployed: ["redeployed", "redeploy"],
  deleted: ["deleted", "delete"],
  extended: ["extended", "extend"],
  destroyed: ["destroyed", "destroy"],
  "cleaned up": ["cleaned up", "clean up"],
  changed: ["changed", "change"],
  removed: ["removed", "remove"],
  renamed: ["renamed", "rename"],
  moved: ["moved", "move"],
  revealed: ["revealed", "reveal"],
  added: ["added", "add"],
  "changed the role of": ["changed the role of", "change the role of"],
  "changed the password of": ["changed the password of", "change the password of"],
  "changed the email of": ["changed the email of", "change the email of"],
  "handed the Owner role to": ["handed the Owner role to", "hand the Owner role to"],
  created: ["created", "create"],
  rolled: ["rolled", "roll"],
  "signed out": ["signed out", "sign out"],
  started: ["started", "start"],
  restored: ["restored", "restore"],
};
