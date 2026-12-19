// The Server screen (ADR 0035, v3): the machine (CPU and memory over 24 hours, disk), memory by
// app, the daemon itself, backups, and the Crabploy version with "update available" and Upgrade.
// The numbers come from the daemon's minute sampler (GET /v1/metrics); upgrades go through the
// server's one upgrade feature (ADR 0036), never a path of the dashboard's own.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, type AppStatus, type BackupList, type Job, type Me, type Metrics, type ServerVersion, type UpgradeStatus } from "@/api";
import { Banner, Button, Facts, SectionLabel, TopBar } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { SetupList, seesSetup, setupCount, useSetup } from "@/components/Setup";
import { Sparkline } from "@/components/Sparkline";
import { MarkedMeter, MemoryRing, PartsMeter, memoryParts } from "@/components/Usage";
import { ago, bytes, pct } from "@/format";

const POLL_MS = 60_000;

export function Server({ me, apps }: { me: Me; apps: AppStatus[] | null }) {
  const owner = me.role === "owner";
  const [m, setM] = useState<Metrics | null>(null);
  const [ver, setVer] = useState<ServerVersion | null>(null);
  const [backups, setBackups] = useState<BackupList | null>(null);
  const [error, setError] = useState("");
  const [sheet, setSheet] = useState<"upgrade" | "backup" | "verify" | null>(null);
  const setup = useSetup(me);

  const load = useCallback(() => {
    const fail = (e: unknown) => setError(e instanceof HttpError ? e.body.message : "Could not reach the server.");
    api.metrics(1, "now").then((r) => {
      setM(r);
      setError("");
    }, fail);
    api.serverVersion().then(setVer, () => setVer(null));
    if (owner) api.backups().then(setBackups, () => setBackups(null));
  }, [owner]);
  useEffect(() => {
    load();
    const t = window.setInterval(() => document.visibilityState === "visible" && load(), POLL_MS);
    return () => window.clearInterval(t);
  }, [load]);

  const h = m?.host;
  const cpuText = (v: number) => pct(v);
  // one slice per app: a multi-service app's services together under its name
  const appOf = new Map((apps ?? []).map((a) => [a.name, a.group || a.name]));
  const byApp = new Map<string, number>();
  for (const [name, a] of Object.entries(m?.apps ?? {})) {
    if (a.mem_now == null) continue;
    const key = appOf.get(name) ?? name;
    byApp.set(key, (byApp.get(key) ?? 0) + a.mem_now);
  }
  const memRows = [...byApp.entries()].map(([name, mem]) => ({ name, mem })).sort((x, y) => y.mem - x.mem);
  const split = h ? memoryParts(h, memRows) : null;
  const memPct = h?.mem_used != null && h.mem_total ? Math.round((h.mem_used / h.mem_total) * 100) : null;
  const diskPct = h?.disk_used != null && h.disk_total ? Math.round((h.disk_used / h.disk_total) * 100) : null;
  const lastBackup = backups?.objects.reduce<number | null>((t, o) => (t === null || o.at > t ? o.at : t), null) ?? null;
  const lastRunSize = lastBackup === null ? 0 : (backups?.objects ?? []).filter((o) => Math.abs(o.at - lastBackup) < 3600).reduce((s, o) => s + o.size, 0);

  return (
    <div className="page">
      <TopBar title="Server" sub={ver ? `${window.location.host} · v${ver.version}` : window.location.host} />
      {error && <Banner title="Something went wrong">{error}</Banner>}

      {ver?.update_available && ver.latest && (
        <Banner
          tone="warn"
          title={`Crabploy ${ver.latest} is available`}
          action={owner && ver.upgrade_service ? "Upgrade" : undefined}
          onAction={() => setSheet("upgrade")}
        >
          {`You run ${ver.version}. `}
          {owner
            ? ver.upgrade_service
              ? "Upgrading backs up first and goes back by itself if the new version fails. Apps keep serving."
              : "On the server, run: sudo crabployd upgrade"
            : "The Owner can upgrade."}
        </Banner>
      )}
      {owner && ver?.check_error && !ver.update_available && (
        <p className="note">{`Could not check for a newer release: ${ver.check_error}`}</p>
      )}

      {seesSetup(me) && setup.setup && (
        <section className="section" aria-labelledby="setup">
          <SectionLabel note={`${setupCount(setup.setup).done} of ${setupCount(setup.setup).total} set up`}>
            <span id="setup">Setup</span>
          </SectionLabel>
          <SetupList setup={setup.setup} />
          <div className="btnrow">
            <Button tone="secondary" disabled={setup.checking} onClick={setup.load}>
              {setup.checking ? "Checking…" : "Check again"}
            </Button>
          </div>
        </section>
      )}

      <section className="section" aria-labelledby="box">
        <SectionLabel note={h?.cpus ? `${h.cpus} CPU${h.cpus === 1 ? "" : "s"}` : undefined}>
          <span id="box">This box</span>
        </SectionLabel>
        {!m ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : (
          <>
            <div className="tiles">
              <div className="tile">
                <span className="tile-label">Memory</span>
                <span className="tile-figure">{memPct === null ? "–" : <>{memPct}<span className="tile-unit">%</span></>}</span>
                {split && <PartsMeter parts={split.parts} used={split.used} total={split.total} label="Memory in use" />}
                <span className="tile-note">{h?.mem_used != null && h.mem_total ? `${bytes(h.mem_used)} of ${bytes(h.mem_total)}` : "unknown"}</span>
              </div>
              <div className="tile">
                <span className="tile-label">Disk</span>
                <span className="tile-figure">{diskPct === null ? "–" : <>{diskPct}<span className="tile-unit">%</span></>}</span>
                {h?.disk_used != null && h.disk_total ? <MarkedMeter value={h.disk_used} max={h.disk_total} label="Disk in use" warnAt={0.85} /> : null}
                <span className="tile-note">{h?.disk_used != null && h.disk_total ? `${bytes(h.disk_used)} of ${bytes(h.disk_total)}` : "unknown"}</span>
              </div>
            </div>
            <ul className="list" aria-label="This box over 24 hours">
              <li>
                <div className="row stat">
                  <span className="row-main">
                    <span className="stat-top">
                      <span className="row-name">CPU</span>
                      <span className="stat-value">{h?.cpu_now != null ? `${pct(h.cpu_now)} of the machine` : "measuring…"}</span>
                    </span>
                    <Sparkline values={h!.cpu} stepSecs={m.step_secs} now={m.now} label="CPU" format={cpuText} ceiling={1000} interactive className="spark-wide" />
                  </span>
                </div>
              </li>
              <li>
                <div className="row stat">
                  <span className="row-main">
                    <span className="stat-top">
                      <span className="row-name">Memory</span>
                      <span className="stat-value">{memPct === null ? "unknown" : `${memPct}% now`}</span>
                    </span>
                    <Sparkline values={h!.mem} stepSecs={m.step_secs} now={m.now} label="Memory in use" format={cpuText} ceiling={1000} interactive className="spark-wide" />
                  </span>
                </div>
              </li>
            </ul>
          </>
        )}
      </section>

      {split && (
        <section className="section" aria-labelledby="bymem">
          <SectionLabel note={`of ${bytes(split.total)}`}>
            <span id="bymem">Memory by app</span>
          </SectionLabel>
          <MemoryRing parts={split.parts} used={split.used} total={split.total} free={split.free} listLabel="Memory by app" />
        </section>
      )}

      <section className="section" aria-labelledby="backups">
        <SectionLabel>
          <span id="backups">Backups</span>
        </SectionLabel>
        {!owner ? (
          <p className="note">Backups and restores are for the Owner.</p>
        ) : !backups ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : !backups.configured ? (
          <p className="note">
            No backups are set up. On your computer, run <span className="mono">crabploy backup init</span>.
          </p>
        ) : (
          <>
            {backups.last_error && (
              <Banner title="The last backup had a problem">{backups.last_error}</Banner>
            )}
            <Facts
              rows={[
                ["Last backup", lastBackup ? `${ago(new Date(lastBackup * 1000).toISOString())} · ${bytes(lastRunSize)}` : "none yet"],
                [
                  "Where",
                  backups.config ? (
                    <>
                      {backups.config.bucket}
                      <span className="fact-sub">{hostOf(backups.config.endpoint)}</span>
                    </>
                  ) : (
                    "unknown"
                  ),
                ],
                ["Encrypted", backups.config?.recipients.length ? `yes, for ${backups.config.recipients.length} key${backups.config.recipients.length === 1 ? "" : "s"}` : "no"],
                ["Next", backups.next_at ? inTime(backups.next_at) : "not scheduled"],
              ]}
            />
            <div className="btnrow">
              <Button tone="secondary" onClick={() => setSheet("backup")}>
                Back up now
              </Button>
              <Button tone="secondary" onClick={() => setSheet("verify")}>
                Test a restore
              </Button>
            </div>
          </>
        )}
      </section>
      <p className="note">Sampled once a minute on the server and kept for 24 hours in memory.</p>

      <UpgradeSheet open={sheet === "upgrade"} ver={ver} close={() => setSheet(null)} done={load} />
      <BackupSheet open={sheet === "backup"} close={() => setSheet(null)} done={load} />
      <Sheet open={sheet === "verify"} onOpenChange={(o) => !o && setSheet(null)} title="Test a restore" description="Checking a backup decrypts needs your private backup key, which never goes to the server or to this browser.">
        <p className="note">
          On the computer that has the key, run:
        </p>
        <pre className="progress">crabploy backup verify --identity crabploy-backup-identity.txt</pre>
        <p className="note">(The file <span className="mono">crabploy backup init</span> wrote; yours may have another name or place.)</p>
        <p className="note">It downloads the newest backups and checks that each one opens, without touching the live data.</p>
        <div className="sheet-actions">
          <Button block onClick={() => setSheet(null)}>
            Done
          </Button>
        </div>
      </Sheet>
    </div>
  );
}

function hostOf(endpoint: string): string {
  try {
    return new URL(endpoint).host;
  } catch {
    return endpoint;
  }
}

function inTime(unix: number): string {
  const s = Math.round(unix - Date.now() / 1000);
  if (s <= 60) return "any minute";
  const h = Math.round(s / 3600);
  return h < 1 ? `in ${Math.round(s / 60)} min` : h < 48 ? `in ${h}h` : `in ${Math.round(h / 24)} days`;
}

function UpgradeSheet({ open, ver, close, done }: { open: boolean; ver: ServerVersion | null; close: () => void; done: () => void }) {
  const [status, setStatus] = useState<UpgradeStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const timer = useRef<number | null>(null);
  useEffect(() => () => void (timer.current && window.clearTimeout(timer.current)), []);
  const finished = (s: UpgradeStatus) => ["succeeded", "up_to_date", "rolled_back", "failed"].includes(s.state);

  const follow = (id: string) => {
    api
      .upgradeStatus()
      .then((s) => {
        if (s.id === id) setStatus(s);
        if (s.id === id && finished(s)) {
          setBusy(false);
          done();
          return;
        }
        timer.current = window.setTimeout(() => follow(id), 2000);
      })
      // while the daemon restarts on the new version, it does not answer for a moment
      .catch(() => (timer.current = window.setTimeout(() => follow(id), 2000)));
  };
  const run = async () => {
    setBusy(true);
    setError("");
    try {
      const r = await api.upgrade();
      setStatus({ id: r.id, state: "requested", from: r.from, to: r.to, by: "", steps: [], message: "" });
      follow(r.id);
    } catch (e) {
      setBusy(false);
      setError(e instanceof HttpError ? e.body.message : "Could not start the upgrade.");
    }
  };
  const ok = status?.state === "succeeded" || status?.state === "up_to_date";
  return (
    <Sheet
      open={open}
      onOpenChange={(o) => !o && !busy && close()}
      title={`Upgrade to ${ver?.latest ?? "the newest release"}?`}
      description="The server backs up its state, installs the new version and restarts the daemon. If the new version does not come up healthy, the previous one is put back by itself. Apps keep serving throughout."
    >
      {status && (
        <pre className="progress" aria-live="polite">
          {[`${status.state.replace("_", " ")}`, ...status.steps].join("\n")}
        </pre>
      )}
      {status && finished(status) && (
        <Banner tone={ok ? "ok" : "bad"} title={ok ? "Done" : status.state === "rolled_back" ? "Rolled back" : "It did not work"}>
          {status.message || (ok ? `Now running ${status.to}.` : "")}
        </Banner>
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {status && finished(status) ? (
          <Button block onClick={close}>
            Close
          </Button>
        ) : (
          <>
            <Button block disabled={busy} onClick={run}>
              {busy ? "Upgrading…" : "Upgrade"}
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

function BackupSheet({ open, close, done }: { open: boolean; close: () => void; done: () => void }) {
  const [job, setJob] = useState<Job | null>(null);
  const [error, setError] = useState("");
  const timer = useRef<number | null>(null);
  useEffect(() => () => void (timer.current && window.clearTimeout(timer.current)), []);
  const running = job?.running ?? false;
  const follow = (id: string) =>
    api.job(id).then(
      (j) => {
        setJob(j);
        if (j.running) timer.current = window.setTimeout(() => follow(id), 1500);
        else done();
      },
      () => (timer.current = window.setTimeout(() => follow(id), 1500)),
    );
  const run = async () => {
    setError("");
    try {
      const r = await api.backupNow();
      setJob({ id: r.job, kind: "backup", running: true, progress: [] });
      follow(r.job);
    } catch (e) {
      setError(e instanceof HttpError ? e.body.message : "Could not start the backup.");
    }
  };
  return (
    <Sheet open={open} onOpenChange={(o) => !o && !running && close()} title="Back up now?" description="Saves the server's state and every app's data, encrypted, to your backup bucket. Apps keep running.">
      {job && job.progress.length > 0 && (
        <pre className="progress" aria-live="polite">
          {job.progress.join("\n")}
        </pre>
      )}
      {job && !job.running && (
        <Banner tone={job.ok ? "ok" : "bad"} title={job.ok ? "Done" : "It did not work"}>
          {job.ok ? "The backup finished." : job.error ?? "The backup failed."}
        </Banner>
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {job && !job.running ? (
          <Button block onClick={close}>
            Close
          </Button>
        ) : (
          <>
            <Button block disabled={running} onClick={run}>
              {running ? "Backing up…" : "Back up now"}
            </Button>
            <Button block tone="secondary" disabled={running} onClick={close}>
              Cancel
            </Button>
          </>
        )}
      </div>
    </Sheet>
  );
}
