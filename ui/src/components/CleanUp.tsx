// Freeing disk space (ADR 0047), on the Server screen for the Owner and Admins: how much can go,
// the sheet that shows exactly what before anything goes, and the daily run. The server decides
// what may go (GET /v1/server/clean/plan) and checks each thing again when asked to remove it.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type CleanItem, type CleanPlan, type CleanRun, type CleanStatus } from "@/api";
import { Banner, Button, Section } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago, bytes } from "@/format";

const said = (e: unknown, or: string) => (e instanceof HttpError ? e.body.message : or);
const sum = (items: CleanItem[]) => items.reduce((s, i) => s + i.bytes, 0);
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
const when = (unix: number) => ago(new Date(unix * 1000).toISOString());

export function CleanUp({ done }: { done: () => void }) {
  const [plan, setPlan] = useState<CleanPlan | null>(null);
  const [status, setStatus] = useState<CleanStatus | null>(null);
  const [error, setError] = useState("");
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);

  const load = useCallback(() => {
    api.cleanPlan().then(
      (r) => {
        setPlan(r.plan);
        setStatus(r.status);
        setError("");
      },
      (e) => setError(said(e, "Could not ask Docker.")),
    );
  }, []);
  useEffect(load, [load]);

  const daily = async (auto: boolean) => {
    setSaving(true);
    try {
      setStatus(await api.cleanDaily(auto));
      setError("");
    } catch (e) {
      setError(said(e, "It did not work."));
    } finally {
      setSaving(false);
    }
  };

  const mine = plan ? sum(plan.app_images) + plan.build_cache : 0;
  const more = plan ? plan.other_images.length + plan.containers.length : 0;
  const nothing = plan !== null && mine === 0 && plan.app_images.length === 0 && more === 0;
  const last = status?.last;

  return (
    <Section id="clean" title="Clean up" note="disk space">
      {error && <Banner title="Clean-up">{error}</Banner>}
      {!plan || !status ? (
        !error && <div className="empty" aria-busy="true">Loading…</div>
      ) : (
        <>
          <ul className="list" aria-label="Clean up">
            <li>
              <div className="row">
                <span className="row-main">
                  <span className="row-name">{nothing ? "Nothing to clean up" : mine > 0 ? `${bytes(mine)} can go` : `${more} to look at`}</span>
                  {!nothing && (
                    <span className="row-meta">
                      {mine > 0 ? `Old images and build cache${more > 0 ? ` · ${more} more` : ""}` : "Unused images and stopped containers, not from your apps"}
                    </span>
                  )}
                </span>
                {!nothing && (
                  <span className="row-trail">
                    <Button tone="secondary" size="sm" disabled={status.running} onClick={() => setOpen(true)}>
                      {status.running ? "Running…" : "Clean up"}
                    </Button>
                  </span>
                )}
              </div>
            </li>
            <li>
              <div className="row">
                <span className="row-main">
                  <span className="row-name">Every day</span>
                  <span className="row-meta">{status.auto && status.next_at ? `On · next ${at(status.next_at)}` : "Off"}</span>
                </span>
                <span className="row-trail">
                  <Button tone="ghost" size="sm" disabled={saving} aria-label={`${status.auto ? "Turn off" : "Turn on"} the daily clean-up`} onClick={() => daily(!status.auto)}>
                    {saving ? "Saving…" : status.auto ? "Turn off" : "Turn on"}
                  </Button>
                </span>
              </div>
            </li>
          </ul>
          <p className="note">
            {last
              ? `Last ${when(last.at)}${last.by ? "" : ", by itself"}: ${last.error ? "it stopped halfway" : `freed ${bytes(last.freed)}`}.`
              : "The daily run takes old app images and week-old build cache."}
          </p>
          <CleanSheet
            open={open}
            plan={plan}
            close={() => {
              setOpen(false);
              load();
            }}
            done={done}
          />
        </>
      )}
    </Section>
  );
}

/** "Sat 04:00", in the reader's own time. */
function at(unix: number): string {
  return new Date(unix * 1000).toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit", hour12: false });
}

type GroupId = "app_images" | "build_cache" | "other_images" | "containers";

function CleanSheet({ open, plan, close, done }: { open: boolean; plan: CleanPlan; close: () => void; done: () => void }) {
  const [picked, setPicked] = useState<Set<GroupId>>(new Set());
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<CleanRun | null>(null);
  const [error, setError] = useState("");
  const timer = useRef<number | null>(null);
  useEffect(() => () => void (timer.current && window.clearTimeout(timer.current)), []);
  // what is safe to repeat is picked; what only someone who knows it should remove is not
  useEffect(() => {
    if (!open) return;
    setPicked(new Set(["app_images", "build_cache"]));
    setResult(null);
    setError("");
  }, [open]);

  const groups = [
    { id: "app_images" as const, name: "Old app images", items: plan.app_images, size: sum(plan.app_images), meta: count(plan.app_images.length, "image") },
    { id: "build_cache" as const, name: "Build cache", items: [], size: plan.build_cache, meta: "The next build is slower" },
    { id: "other_images" as const, name: "Other unused images", items: plan.other_images, size: sum(plan.other_images), meta: `${count(plan.other_images.length, "image")}, not from your apps` },
    { id: "containers" as const, name: "Stopped containers", items: plan.containers, size: sum(plan.containers), meta: `${plan.containers.length}, not from your apps · files outside a volume go` },
  ].filter((g) => g.items.length > 0 || g.size > 0);
  const chosen = groups.filter((g) => picked.has(g.id));
  const size = chosen.reduce((s, g) => s + g.size, 0);

  const toggle = (id: GroupId) => {
    const next = new Set(picked);
    if (!next.delete(id)) next.add(id);
    setPicked(next);
  };
  const follow = () =>
    api.cleanStatus().then(
      (s) => {
        if (s.running) {
          timer.current = window.setTimeout(follow, 1000);
          return;
        }
        setBusy(false);
        setResult(s.last ?? null);
        done();
      },
      () => (timer.current = window.setTimeout(follow, 1000)),
    );
  const run = async () => {
    setBusy(true);
    setError("");
    const ids = (id: GroupId, items: CleanItem[]) => (picked.has(id) ? items.map((i) => i.id) : []);
    try {
      await api.clean({
        images: [...ids("app_images", plan.app_images), ...ids("other_images", plan.other_images)],
        containers: ids("containers", plan.containers),
        build_cache: picked.has("build_cache") && plan.build_cache > 0,
      });
      follow();
    } catch (e) {
      setBusy(false);
      setError(said(e, "Could not start the clean-up."));
    }
  };

  return (
    <Sheet open={open} onOpenChange={(o) => !o && !busy && close()} title={result ? "Cleaned up" : "Clean up?"} description="Frees disk space, not memory. Volumes, running containers and the versions you can roll back to always stay.">
      {result ? (
        <Banner tone={result.error ? "bad" : "ok"} title={result.error ? "It stopped halfway" : `Freed ${bytes(result.freed)}`}>
          {result.error || summary(result)}
        </Banner>
      ) : (
        <ul className="list" aria-label="What can go">
          {groups.map((g) => (
            <li key={g.id}>
              <label className="row clean-group">
                <input type="checkbox" checked={picked.has(g.id)} disabled={busy} onChange={() => toggle(g.id)} />
                <span className="row-main">
                  <span className="row-name">{g.name}</span>
                  <span className="row-meta">{g.meta}</span>
                </span>
                <span className="row-time">{bytes(g.size)}</span>
              </label>
              {g.items.length > 0 && (
                <details className="clean-items">
                  <summary>
                    Show {g.items.length === 1 ? "it" : `all ${g.items.length}`}
                    <span className="sr-only">: {g.name}</span>
                  </summary>
                  <ul aria-label={g.name}>
                    {g.items.map((i) => (
                      <li key={i.id}>
                        <span className="clean-name">{i.name}</span>
                        <span className="row-meta">{[i.detail, bytes(i.bytes)].filter(Boolean).join(" · ")}</span>
                      </li>
                    ))}
                  </ul>
                </details>
              )}
            </li>
          ))}
        </ul>
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {result ? (
          <Button block onClick={close}>
            Close
          </Button>
        ) : (
          <>
            <Button block tone="danger" disabled={busy || chosen.length === 0} onClick={run}>
              {busy ? "Cleaning up…" : chosen.length === 0 ? "Pick something" : `Free about ${bytes(size)}`}
            </Button>
            <Button block tone="secondary" disabled={busy} onClick={close}>
              Cancel
            </Button>
          </>
        )}
      </div>
    </Sheet>
  );
}

function summary(r: CleanRun): string {
  const went = [
    r.images > 0 && count(r.images, "image"),
    r.containers > 0 && count(r.containers, "container"),
    r.build_cache > 0 && `${bytes(r.build_cache)} of build cache`,
  ].filter(Boolean);
  const text = went.length > 0 ? `${went.join(", ")}.` : "Nothing needed to go.";
  return r.kept > 0 ? `${text} ${r.kept} stayed: in use by now.` : text;
}
