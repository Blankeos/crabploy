// The app page's Previews tab (ADR 0035, v2): each preview deployment of this app with its
// address, version, who deployed it and when it expires, Extend and Delete. "Recently removed" comes
// from the activity feed (what the daemon recorded), not from guesses.
import { useCallback, useEffect, useState } from "react";
import { api, HttpError, type AppStatus, type AuditEntry, type PreviewDns } from "@/api";
import { Banner, Button, Icon, SectionLabel } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { address, ago, imageTag, until } from "@/format";

const DOCS_URL = "https://crabploy.carloantonioct.workers.dev";

export function Previews({ app, apps, refresh }: { app: AppStatus; apps: AppStatus[]; refresh: () => void }) {
  const live = apps
    .filter((a) => a.preview && a.name === `${app.name}--${a.preview}`)
    .sort((x, y) => (y.since ?? "").localeCompare(x.since ?? ""));
  const [removed, setRemoved] = useState<AuditEntry[]>([]);
  const [deleting, setDeleting] = useState<AppStatus | null>(null);
  const [extending, setExtending] = useState<AppStatus | null>(null);

  const loadRemoved = useCallback(() => {
    api
      .audit({ app: app.name, kind: "apps", limit: 100 })
      .then((r) =>
        setRemoved(
          r.entries.filter((e) => e.action === "destroy" && e.result === "ok" && (e.target ?? "").startsWith(`${app.name}--`)).slice(0, 5),
        ),
      )
      .catch(() => setRemoved([]));
  }, [app.name]);
  useEffect(loadRemoved, [loadRemoved]);

  return (
    <div className="page-flow">
      <p className="note">Every pull request can get its own address. Previews clean themselves up when they expire.</p>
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
            {live.map((p) => (
              <li key={p.name}>
                <div className="row">
                  <span className="row-main">
                    {p.domain ? (
                      <a className="row-url row-link" href={`https://${p.domain}`} target="_blank" rel="noreferrer noopener">
                        {p.domain}
                      </a>
                    ) : (
                      <span className="row-url">{address(p)}</span>
                    )}
                    <span className="row-meta">
                      {[p.preview, imageTag(p.image), until(p.expires_at), p.deployed_by && `by ${p.deployed_by}`].filter(Boolean).join(" · ")}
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
            ))}
          </ul>
        )}
      </section>
      <PreviewAddresses app={app.name} />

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
                    <span className="row-url">{e.target?.slice(app.name.length + 2)}</span>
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

function DeletePreview({ preview, close, done }: { preview: AppStatus | null; close: () => void; done: () => void }) {
  const [kept, setKept] = useState<AppStatus | null>(null);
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
      await api.destroy(p.name);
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
      description={`Removes ${p?.domain || p?.name || "it"} now instead of when it expires. Its containers and volumes go with it.`}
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

function ExtendPreview({ preview, close, done }: { preview: AppStatus | null; close: () => void; done: () => void }) {
  const [kept, setKept] = useState<AppStatus | null>(null);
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
      await api.extend(p.name, secs);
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
