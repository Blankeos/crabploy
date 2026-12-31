// Freeing disk space (ADR 0047), on the Server screen for the Owner and Admins: how much can go,
// the sheet that shows exactly what before anything goes, and the daily run. The server decides
// what may go (GET /v1/server/clean/plan) and checks each thing again when asked to remove it.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type CleanItem, type CleanPlan, type CleanProgress, type CleanRun, type CleanStatus } from "@/api";
import { Banner, Button, Icon, Section } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago, bytes } from "@/format";

const said = (e: unknown, or: string) => (e instanceof HttpError ? e.body.message : or);
const sum = (items: CleanItem[]) => items.reduce((s, i) => s + i.bytes, 0);
const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
const when = (unix: number) => ago(new Date(unix * 1000).toISOString());

/** How a run ended. "cut": the server restarted before it was done. */
type Outcome = CleanRun | "cut";
const CUT = "The server restarted before it was done. Clean up again for the rest.";
const clock = (secs: number) => `${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
const STEPS: Record<string, string> = { checking: "Checking what can go", containers: "Removing containers", images: "Removing images", build_cache: "Clearing build cache" };
const stepName = (p?: CleanProgress) => (p && STEPS[p.step]) || "Cleaning up";
/** "12 of 40", or how long Docker has been at the build cache: it says nothing until it is done. */
const stepCount = (p: CleanProgress) => (p.step === "build_cache" ? clock(p.secs) : p.step === "images" ? `${p.at} of ${p.images}` : p.step === "containers" ? `${p.at} of ${p.containers}` : "");

export function CleanUp({ done }: { done: () => void }) {
  const [plan, setPlan] = useState<CleanPlan | null>(null);
  const [status, setStatus] = useState<CleanStatus | null>(null);
  const [error, setError] = useState("");
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);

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

  // follow a run, whoever started it and also after a reload; nothing is asked when none runs
  const running = !!status?.running;
  const before = useRef<number | undefined>(undefined);
  if (status) before.current = running ? (status.last?.at ?? before.current) : status.last?.at;
  const tell = useRef(done);
  tell.current = done;
  useEffect(() => {
    if (!running) return;
    setOutcome(null);
    let timer = 0;
    let off = false;
    const ask = () =>
      api
        .cleanStatus()
        .then((s) => {
          if (off) return;
          if (s.running) return setStatus(s);
          setOutcome(s.last && s.last.at !== before.current ? s.last : "cut");
          setStatus(s);
          load();
          tell.current();
        })
        .catch(() => {}) // it may be restarting
        .then(() => {
          if (!off) timer = window.setTimeout(ask, 1000);
        });
    timer = window.setTimeout(ask, 500);
    return () => {
      off = true;
      window.clearTimeout(timer);
    };
  }, [running, load]);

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
                  <span className="row-name">{running ? "Cleaning up" : nothing ? "Nothing to clean up" : mine > 0 ? `${bytes(mine)} can go` : `${more} to look at`}</span>
                  {(running || !nothing) && (
                    <span className="row-meta">
                      {running
                        ? [stepName(status.progress), status.progress && stepCount(status.progress)].filter(Boolean).join(" · ")
                        : mine > 0
                          ? `Old images and build cache${more > 0 ? ` · ${more} more` : ""}`
                          : "Unused images and stopped containers, not from your apps"}
                    </span>
                  )}
                </span>
                {(running || !nothing) && (
                  <span className="row-trail">
                    <Button tone="secondary" size="sm" onClick={() => { if (!running) setOutcome(null); setOpen(true); }}>
                      {running ? "Show" : "Clean up"}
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
            {outcome === "cut"
              ? CUT
              : last
                ? `Last ${when(last.at)}${last.by ? "" : ", by itself"}: ${last.error ? "it stopped halfway" : `freed ${bytes(last.freed)}`}.`
              : "The daily run takes old app images and week-old build cache."}
          </p>
          <Announce>{running ? stepName(status.progress) : ""}</Announce>
          <CleanSheet
            open={open}
            plan={plan}
            status={status}
            outcome={outcome}
            started={setStatus}
            refused={load}
            close={() => {
              setOpen(false);
              if (!running) load();
            }}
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

/** Says a change once, politely: the step's name, never the counting. */
const Announce = ({ children }: { children: string }) => (
  <span className="clean-said">
    <span className="sr-only" aria-live="polite">
      {children}
    </span>
  </span>
);

/** What the run goes through: done, at it now, still to come. */
function Steps({ progress: p }: { progress?: CleanProgress }) {
  if (!p || p.step === "checking" || !STEPS[p.step]) return <div className="empty">{stepName(p)}…</div>;
  const steps = [
    { id: "containers", name: "Containers", all: p.containers },
    { id: "images", name: "Images", all: p.images },
    { id: "build_cache", name: "Build cache", all: p.build_cache ? 1 : 0 },
  ].filter((s) => s.all > 0);
  const now = steps.findIndex((s) => s.id === p.step);
  return (
    <ul className="list" aria-label="Progress">
      {steps.map((s, i) => (
        <li key={s.id} aria-current={i === now ? "step" : undefined}>
          <div className="row clean-step">
            <span className="row-main">
              <span className="row-name">{s.name}</span>
              {s.id === "build_cache" && <span className="row-meta">Can take a few minutes</span>}
            </span>
            <span className="row-time">
              {i === now ? stepCount(p) : i < now ? <Icon name="check" small /> : s.id === "build_cache" ? "" : s.all}
              {i < now && <span className="sr-only">Done</span>}
            </span>
          </div>
        </li>
      ))}
    </ul>
  );
}

function CleanSheet({
  open,
  plan,
  status,
  outcome,
  started,
  refused,
  close,
}: {
  open: boolean;
  plan: CleanPlan;
  status: CleanStatus;
  outcome: Outcome | null;
  started: (s: CleanStatus) => void;
  refused: () => void;
  close: () => void;
}) {
  const [picked, setPicked] = useState<Set<GroupId>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // what is safe to repeat is picked; what only someone who knows it should remove is not
  useEffect(() => {
    if (!open) return;
    setPicked(new Set(["app_images", "build_cache"]));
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
  const run = async () => {
    setBusy(true);
    setError("");
    const ids = (id: GroupId, items: CleanItem[]) => (picked.has(id) ? items.map((i) => i.id) : []);
    try {
      const s = await api.clean({
        images: [...ids("app_images", plan.app_images), ...ids("other_images", plan.other_images)],
        containers: ids("containers", plan.containers),
        build_cache: picked.has("build_cache") && plan.build_cache > 0,
      });
      started({ ...s, running: true });
    } catch (e) {
      setError(said(e, "Could not start the clean-up."));
      refused(); // someone else's may be running
    } finally {
      setBusy(false);
    }
  };

  const running = status.running;
  const cut = outcome === "cut";
  const result = outcome === "cut" ? null : outcome;

  return (
    <Sheet open={open} onOpenChange={(o) => !o && !busy && close()} title={running ? "Cleaning up" : result ? "Cleaned up" : cut ? "Not finished" : "Clean up?"} description={running ? "It goes on when you close this." : cut ? CUT : "Frees disk space, not memory. Volumes, running containers and the versions you can roll back to always stay."}>
      <Announce>{running ? stepName(status.progress) : ""}</Announce>
      {running ? (
        <Steps progress={status.progress} />
      ) : cut ? null : result ? (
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
        {running || outcome ? (
          <Button block tone={running ? "secondary" : undefined} onClick={close}>
            Close
          </Button>
        ) : (
          <>
            <Button block tone="danger" disabled={busy || chosen.length === 0} onClick={run}>
              {busy ? "Starting…" : chosen.length === 0 ? "Pick something" : `Free about ${bytes(size)}`}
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
