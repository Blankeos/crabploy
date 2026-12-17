// The app page's Previews tab (ADR 0035, v2): each preview deployment of this app with its
// address, version, who deployed it and when it expires, and Delete. "Recently removed" comes
// from the activity feed (what the daemon recorded), not from guesses.
import { useCallback, useEffect, useState } from "react";
import { api, HttpError, type AppStatus, type AuditEntry } from "@/api";
import { Banner, Button, SectionLabel } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { address, ago, imageTag, until } from "@/format";

export function Previews({ app, apps, refresh }: { app: AppStatus; apps: AppStatus[]; refresh: () => void }) {
  const live = apps
    .filter((a) => a.preview && a.name === `${app.name}--${a.preview}`)
    .sort((x, y) => (y.since ?? "").localeCompare(x.since ?? ""));
  const [removed, setRemoved] = useState<AuditEntry[]>([]);
  const [deleting, setDeleting] = useState<AppStatus | null>(null);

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
                  <span className="row-trail">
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
