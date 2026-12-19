// The app page's Previews tab (ADR 0035, v2): each preview deployment of this app with its
// address, version, who deployed it and when it expires, Extend and Delete. "Recently removed" comes
// from the activity feed (what the daemon recorded), not from guesses.
import { useCallback, useEffect, useState } from "react";
import { api, HttpError, type AppStatus, type PreviewDns } from "@/api";
import { Banner, Button, Icon, SectionLabel } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago, imageTag, until } from "@/format";
import { previewsOf, serviceName, stackAddress, stackDomain, type Stack } from "@/stacks";

const DOCS_URL = "https://crabploy.carloantonioct.workers.dev";

/** The previews of the app `name` (a multi-service app's preview is all its services together:
 *  one row, and Extend or Delete acts on every one of them). */
// how a preview opens, for its row (ADR 0043)
const accessWord = (a?: string) => (a === "sign-in" || a === "public" ? a : "");

export function Previews({
  name,
  services,
  dnsApp,
  apps,
  refresh,
}: {
  name: string;
  services: string[];
  /** The app whose preview addresses to read from DNS: the app itself, or its web service. */
  dnsApp: string;
  apps: AppStatus[];
  refresh: () => void;
}) {
  const live = previewsOf(apps, name);
  const [removed, setRemoved] = useState<{ id: string | number; label: string; actor: string; at: string }[]>([]);
  const [deleting, setDeleting] = useState<Stack | null>(null);
  const [extending, setExtending] = useState<Stack | null>(null);
  const svcKey = services.join(" ");

  const loadRemoved = useCallback(() => {
    // a multi-service preview is removed one service at a time: `shop--pr-7-web`, `shop--pr-7-db`
    const svcs = svcKey.split(" ").filter(Boolean);
    const labelOf = (target: string) => {
      const rest = target.slice(name.length + 2);
      const svc = svcs.find((x) => rest.endsWith(`-${x}`));
      return svc ? rest.slice(0, rest.length - svc.length - 1) : rest;
    };
    api
      .audit({ app: name, kind: "apps", limit: 100 })
      .then((r) => {
        const seen = new Set<string>();
        const out: { id: string | number; label: string; actor: string; at: string }[] = [];
        for (const e of r.entries) {
          if (e.action !== "destroy" || e.result !== "ok" || !(e.target ?? "").startsWith(`${name}--`)) continue;
          const label = labelOf(e.target ?? "");
          if (seen.has(label)) continue;
          seen.add(label);
          out.push({ id: e.id, label, actor: e.actor, at: e.at });
        }
        setRemoved(out.slice(0, 5));
      })
      .catch(() => setRemoved([]));
  }, [name, svcKey]);
  useEffect(loadRemoved, [loadRemoved]);
  // who can open them (ADR 0043): the same for every preview on a server
  const access = apps.find((a) => a.preview && a.access)?.access;

  return (
    <div className="page-flow">
      <p className="note">Every pull request can get its own address. Previews clean themselves up when they expire.</p>
      {access === "sign-in" && (
        <p className="note" data-testid="preview-access">
          <strong>Sign-in required.</strong> Only people signed in to this server can open a preview. CI and webhooks use{" "}
          <span className="mono">crabploy preview bypass {name}</span>.{" "}
          <a href={`${DOCS_URL}/previews#who-can-open-a-preview`} target="_blank" rel="noreferrer noopener">
            How it works
          </a>
        </p>
      )}
      {access === "public" && (
        <p className="note" data-testid="preview-access">
          <strong>Public.</strong> Anyone with a preview's link can open it.
        </p>
      )}
      <section className="section" aria-labelledby="pv-live">
        <SectionLabel note={String(live.length)}>
          <span id="pv-live">Live previews</span>
        </SectionLabel>
        {live.length === 0 ? (
          <div className="empty">
            No previews. <span className="mono">crabploy deploy --preview pr-42</span> makes one.
          </div>
        ) : (
          <ul className="list" aria-label="Live previews">
            {live.map((p) => {
              const web = p.members.find((m) => m.domain) ?? p.members[0];
              const domain = stackDomain(p);
              return (
                <li key={p.name}>
                  <div className="row">
                    <span className="row-main">
                      {domain ? (
                        <a className="row-url row-link" href={`https://${domain}`} target="_blank" rel="noreferrer noopener">
                          {domain}
                        </a>
                      ) : (
                        <span className="row-url">{stackAddress(p)}</span>
                      )}
                      <span className="row-meta">
                        {[p.preview, accessWord(web.access), imageTag(web.image), p.grouped && `${p.members.length} services`, until(p.expires_at), web.deployed_by && `by ${web.deployed_by}`]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                    </span>
                    <span className="row-trail row-actions">
                      <Button tone="ghost" size="sm" aria-label={`Extend preview ${p.preview}`} onClick={() => setExtending(p)}>
                        Extend
                      </Button>
                      <Button tone="ghost" size="sm" className="text-danger" aria-label={`Delete preview ${p.preview}`} onClick={() => setDeleting(p)}>
                        Delete
                      </Button>
                    </span>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </section>
      <PreviewAddresses app={dnsApp} />

      {removed.length > 0 && (
        <section className="section" aria-labelledby="pv-gone">
          <SectionLabel>
            <span id="pv-gone">Recently removed</span>
          </SectionLabel>
          <ul className="list" aria-label="Recently removed previews">
            {removed.map((e) => (
              <li key={e.id}>
                <div className="row">
                  <span className="row-main">
                    <span className="row-url">{e.label}</span>
                    <span className="row-meta">{`removed by ${e.actor} · ${ago(e.at)}`}</span>
                  </span>
                  <span className="row-trail note">Gone</span>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}
      <p className="note">Previews use the Preview env values.</p>

      <ExtendPreview
        preview={extending}
        close={() => setExtending(null)}
        done={() => {
          refresh();
          loadRemoved();
        }}
      />
      <DeletePreview
        preview={deleting}
        close={() => setDeleting(null)}
        done={() => {
          refresh();
          loadRemoved();
        }}
      />
    </div>
  );
}

function DeletePreview({ preview, close, done }: { preview: Stack | null; close: () => void; done: () => void }) {
  const [kept, setKept] = useState<Stack | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  if (preview && preview !== kept) {
    setKept(preview);
    setError("");
  }
  const p = preview ?? kept;
  const run = async () => {
    if (!p) return;
    setBusy(true);
    setError("");
    try {
      // every service of the preview, its databases last
      for (const m of p.members) await api.destroy(m.name);
      done();
      close();
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "Could not delete it.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Sheet
      open={preview !== null}
      onOpenChange={(o) => !o && !busy && close()}
      title={`Delete preview ${p?.preview ?? ""}?`}
      description={`Removes ${(p && stackDomain(p)) || p?.name || "it"} now instead of when it expires. ${p?.grouped ? `All ${p.members.length} of its services (${p.members.map(serviceName).join(", ")}), their containers and volumes go with it.` : "Its containers and volumes go with it."}`}
    >
      {error && <Banner title="It did not work">{error}</Banner>}
      <div className="sheet-actions">
        <Button block tone="danger" disabled={busy} onClick={run}>
          {busy ? "Deleting…" : "Delete preview"}
        </Button>
        <Button block tone="secondary" disabled={busy} onClick={close}>
          Cancel
        </Button>
      </div>
    </Sheet>
  );
}

const KEEP: [string, number][] = [
  ["1 day", 86_400],
  ["3 days", 3 * 86_400],
  ["7 days", 7 * 86_400],
  ["14 days", 14 * 86_400],
  ["30 days", 30 * 86_400],
];

const day = (ms: number) => new Date(ms).toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

function ExtendPreview({ preview, close, done }: { preview: Stack | null; close: () => void; done: () => void }) {
  const [kept, setKept] = useState<Stack | null>(null);
  const [secs, setSecs] = useState(7 * 86_400);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  if (preview && preview !== kept) {
    setKept(preview);
    setSecs(7 * 86_400);
    setError("");
  }
  const p = preview ?? kept;
  const current = p?.expires_at ? Date.parse(p.expires_at) : 0;
  const target = Date.now() + secs * 1000;
  // extending never shortens a preview: the server would change nothing
  const longer = target > current;
  const run = async () => {
    if (!p) return;
    setBusy(true);
    setError("");
    try {
      for (const m of p.members) await api.extend(m.name, secs);
      done();
      close();
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "Could not extend it.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Sheet
      open={preview !== null}
      onOpenChange={(o) => !o && !busy && close()}
      title={`Keep preview ${p?.preview ?? ""} longer`}
      description={current ? `It expires ${day(current)}. A new push never shortens what you pick here.` : undefined}
    >
      {error && <Banner title="It did not work">{error}</Banner>}
      <div className="form">
        <div className="field">
          <label htmlFor="pv-keep">Keep it for</label>
          <select id="pv-keep" value={secs} onChange={(e) => setSecs(Number(e.target.value))}>
            {KEEP.map(([label, s]) => (
              <option key={s} value={s}>
                {label} from now
              </option>
            ))}
          </select>
          <span className="hint" aria-live="polite">
            {longer ? `Until ${day(target)}` : "It already lives longer than that."}
          </span>
        </div>
      </div>
      <div className="sheet-actions">
        <Button block disabled={busy || !longer} onClick={run}>
          {busy ? "Extending…" : "Extend"}
        </Button>
        <Button block tone="secondary" disabled={busy} onClick={close}>
          Cancel
        </Button>
      </div>
    </Sheet>
  );
}

/** Which addresses the app's previews get, read live from DNS each time (nothing is stored), so
 * "Check again" after adding the record shows the answer at once (ADR 0041). */
function PreviewAddresses({ app }: { app: string }) {
  const [dns, setDns] = useState<PreviewDns | null>(null);
  const [checking, setChecking] = useState(false);
  const check = useCallback(() => {
    setChecking(true);
    api
      .previewDns(app)
      .then(setDns)
      .catch(() => setDns(null))
      .finally(() => setChecking(false));
  }, [app]);
  useEffect(check, [check]);
  if (!dns || dns.state === "none") return null;
  // `pr-<n>` stays together; the rest may wrap on a phone
  const addr = (text = "") => {
    const [head, rest] = text.startsWith("pr-<n>") ? ["pr-<n>", text.slice(6)] : ["", text];
    return (
      <span className="addr">
        {head && <span className="whitespace-nowrap">{head}</span>}
        {rest}
      </span>
    );
  };
  if (dns.state === "own") {
    return (
      <div className="note preview-dns" data-testid="preview-dns" data-state="own">
        <p className="preview-dns-line">
          <Icon name="check" small />
          <span>
            Preview addresses: {addr(dns.own)}. Wildcard DNS points here.
          </span>
        </p>
      </div>
    );
  }
  const h = dns.hint;
  return (
    <div className="note preview-dns" data-testid="preview-dns" data-state="generated">
      <p>
        Previews use a generated address ({addr(dns.generated)}). For {addr(dns.own)}, keep your {addr(dns.domain)} record and add{" "}
        {addr(h ? `${h.record} → ${h.value}` : `*.${dns.domain}`)} next to it (DNS only).
      </p>
      <p className="preview-dns-actions">
        <a className="row-link" href={`${DOCS_URL}/previews#nice-preview-addresses`} target="_blank" rel="noreferrer noopener">
          How
        </a>
        <button type="button" className="row-link" disabled={checking} onClick={check}>
          {checking ? "Checking…" : "Check again"}
        </button>
      </p>
    </div>
  );
}
