import { useCallback, useEffect, useRef, useState } from "react";
import { AnimatePresence, m } from "motion/react";
import { api, HttpError, runAction, type AppStatus, type DeployInfo, type EnvList, type Me, type Metrics, type StreamLine } from "@/api";
import { Sparkline } from "@/components/Sparkline";
import { Banner, Button, Chip, IconButton, SectionLabel, TopBar } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { Tabs, TabsItem, TabsPanel } from "@/components/ui/tabs";
import { address, ago, appState, bytes, deployLine, imageTag, pct, shortId } from "@/format";
import { useRouter } from "@/router";
import { Env, EnvSheet, envAppOf, MissingBanners, missingFor, type Editing } from "@/screens/Env";
import { Logs } from "@/screens/Logs";
import { Previews } from "@/screens/Previews";

export type AppTab = "overview" | "logs" | "env" | "previews";
const TAB_LABEL: Record<AppTab, string> = { overview: "Overview", logs: "Logs", env: "Env", previews: "Previews" };

export function AppPage({
  name,
  tab,
  apps,
  me,
  refresh,
  usage,
}: {
  name: string;
  tab: AppTab;
  apps: AppStatus[] | null;
  me: Me;
  refresh: () => void;
  usage: Metrics | null;
}) {
  const { go } = useRouter();
  const app = apps?.find((a) => a.name === name);
  // a preview has no previews of its own
  const tabs: AppTab[] = app?.preview ? ["overview", "logs", "env"] : ["overview", "logs", "env", "previews"];
  const index = Math.max(0, tabs.indexOf(tab));
  const base = `/apps/${encodeURIComponent(name)}`;
  const select = (i: number) => go(tabs[i] === "overview" ? base : `${base}/${tabs[i]}`, true);

  if (apps && !app) {
    return (
      <div className="page">
        <TopBar title={name} onBack={() => go("/")} />
        <Banner title="No such app">It may have been destroyed.</Banner>
      </div>
    );
  }

  const url = app?.domain ? `https://${app.domain}` : undefined;
  return (
    <div className="page">
      <TopBar
        title={name}
        sub={app ? address(app) : " "}
        onBack={() => go("/")}
        trail={url && <IconButton icon="external-link" label={`Open ${app?.domain}`} href={url} />}
      />
      <div className="seg">
        <Tabs selectedIndex={index} onSelect={select} idPrefix="app" aria-label="App sections">
          {tabs.map((t, i) => (
            <TabsItem key={t} index={i} label={TAB_LABEL[t]} />
          ))}
        </Tabs>
      </div>
      <AnimatePresence mode="wait" initial={false}>
        <m.div
          key={index}
          initial={{ opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -4 }}
          transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
        >
          {/* every tab has its panel (the tabs point at them); only the selected one has content */}
          {tabs.map((t, i) => (
            <TabsPanel key={t} index={i} selectedIndex={index} idPrefix="app" className="page-panel">
              {app && t === "overview" && <Overview app={app} me={me} refresh={refresh} showLogs={() => select(1)} usage={usage} />}
              {app && t === "logs" && <Logs app={app} apps={apps ?? []} />}
              {app && t === "env" && <Env app={app} me={me} refresh={refresh} />}
              {app && t === "previews" && <Previews app={app} apps={apps ?? []} refresh={refresh} />}
            </TabsPanel>
          ))}
        </m.div>
      </AnimatePresence>
    </div>
  );
}

type Pending =
  | { kind: "rollback"; to: DeployInfo }
  | { kind: "restart" }
  | { kind: "redeploy" }
  | { kind: "destroy" };

function Overview({
  app,
  me,
  refresh,
  showLogs,
  usage,
}: {
  app: AppStatus;
  me: Me;
  refresh: () => void;
  showLogs: () => void;
  usage: Metrics | null;
}) {
  const { go } = useRouter();
  const [deploys, setDeploys] = useState<DeployInfo[] | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const load = useCallback(() => {
    api.deploys(app.name).then((r) => setDeploys(r.deploys)).catch(() => setDeploys([]));
  }, [app.name]);
  useEffect(load, [load]);
  // required names with no value (declared in .env.schema), with the same add sheet as Env
  const envApp = envAppOf(app);
  const [envs, setEnvs] = useState<EnvList | null>(null);
  const [adding, setAdding] = useState<Editing | null>(null);
  const loadEnvs = useCallback(() => {
    api.envs(envApp).then(setEnvs).catch(() => setEnvs(null));
  }, [envApp]);
  useEffect(loadEnvs, [loadEnvs]);
  const target = app.preview ? "preview" : "production";

  const s = appState(app);
  const live = deploys?.find((d) => d.status === "live");
  const failed = deploys?.[0]?.status === "failed" ? deploys[0] : undefined;
  const canDestroy = me.role !== "developer" || !!app.preview;

  return (
    <div className="page-flow">
      <div className="btnrow">
        <Chip tone={s.tone}>{s.label}</Chip>
        {live && <span className="note">{`${imageTag(live.image)} serving since ${ago(live.live_since || live.created_at)}`}</span>}
      </div>

      {failed && (
        <Banner tone="bad" title={`${imageTag(failed.image)} didn't go live`}>
          {failed.error || "The deploy failed."}
          {/* the daemon's reason usually says so already; never say it twice */}
          {live && !/still serving|kept serving/i.test(failed.error ?? "") && " The previous version kept serving."}
          {failed.last_logs && failed.last_logs.length > 0 && (
            <pre className="quote">
              <span className="quote-label">Your app said (its own output, last lines):</span>
              {failed.last_logs.join("\n")}
            </pre>
          )}
        </Banner>
      )}

      <MissingBanners
        missing={missingFor(app, envs, target)}
        canAdd={me.role !== "developer"}
        onAdd={(m) => setAdding({ add: m.key, target: m.target })}
      />
      <EnvSheet
        app={app}
        tab={target}
        editing={adding}
        close={() => setAdding(null)}
        saved={() => {
          loadEnvs();
          refresh();
        }}
      />

      <div className="btnrow">
        {failed ? (
          <>
            <Button onClick={showLogs}>View logs</Button>
            <Button tone="secondary" onClick={() => setPending({ kind: "redeploy" })}>
              Redeploy
            </Button>
          </>
        ) : (
          <>
            <Button tone="secondary" onClick={() => setPending({ kind: "restart" })}>
              Restart
            </Button>
            <Button tone="secondary" onClick={() => setPending({ kind: "redeploy" })}>
              Redeploy
            </Button>
          </>
        )}
      </div>

      {usage?.apps[app.name] && (
        <section className="section" aria-labelledby="usage">
          <SectionLabel note="last 24 hours">
            <span id="usage">CPU and memory</span>
          </SectionLabel>
          <div className="stat-top">
            <span className="row-name">CPU</span>
            <span className="stat-value">
              {[
                usage.apps[app.name].cpu_now != null ? `${pct(usage.apps[app.name].cpu_now!)} of the machine` : null,
                usage.apps[app.name].mem_now != null ? `${bytes(usage.apps[app.name].mem_now!)} memory` : null,
              ]
                .filter(Boolean)
                .join(" · ") || "not running"}
            </span>
          </div>
          <Sparkline
            values={usage.apps[app.name].cpu}
            stepSecs={usage.step_secs}
            now={usage.now}
            label={`${app.name} CPU`}
            format={pct}
            interactive
            className="spark-wide"
          />
        </section>
      )}

      <section className="section" aria-labelledby="hist">
        <SectionLabel note={deploys ? `last ${deploys.length}` : undefined}>
          <span id="hist">Deploy history</span>
        </SectionLabel>
        {deploys === null ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : (
          <ul className="list">
            {deploys.map((d) => {
              const state = d.status === "live" ? "current" : d.status === "failed" ? "failed" : "past";
              const canRollBack = d.status === "superseded";
              return (
                <li key={d.deploy_id}>
                  <div className="row">
                    <span className="deploy-rail">
                      <span className="pip" data-state={state} />
                    </span>
                    <span className="row-main">
                      <span className="row-top">
                        <span className="deploy-ver">{imageTag(d.image)}</span>
                        <span className="row-meta mono">{shortId(d.deploy_id)}</span>
                        {state === "current" && <Chip tone="ok">Live</Chip>}
                        {state === "failed" && <Chip tone="bad">Failed</Chip>}
                        {d.status === "interrupted" && <Chip tone="off">Interrupted</Chip>}
                        {d.status === "deploying" && <Chip tone="warn">Deploying</Chip>}
                      </span>
                      {d.error && (
                        <span className="deploy-msg" data-failed={state === "failed" ? "true" : undefined}>
                          {d.error}
                        </span>
                      )}
                      <span className="row-meta">{deployLine(d)}</span>
                    </span>
                    {canRollBack && (
                      <span className="row-trail">
                        <Button tone="ghost" size="sm" onClick={() => setPending({ kind: "rollback", to: d })}>
                          Roll back
                        </Button>
                      </span>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="section" aria-labelledby="details">
        <SectionLabel>
          <span id="details">Details</span>
        </SectionLabel>
        <dl className="facts">
          <dt>Image</dt>
          <dd>{app.image}</dd>
          <dt>{app.hosts && app.hosts.length > 1 ? "Addresses" : "Address"}</dt>
          <dd>{(app.hosts && app.hosts.length ? app.hosts : [address(app)]).join("\n")}</dd>
          {app.ports && app.ports.length > 0 && (
            <>
              <dt>Ports</dt>
              <dd>{app.ports.join(", ")}</dd>
            </>
          )}
          {app.group && (
            <>
              <dt>Part of</dt>
              <dd>{`${app.group} (service ${app.service})`}</dd>
            </>
          )}
          <dt>Deployed by</dt>
          <dd>{app.deployed_by || "unknown"}</dd>
          <dt>Kind</dt>
          <dd>{app.protected ? `${app.kind}, protected` : app.kind}</dd>
        </dl>
      </section>

      {canDestroy && (
        <section className="section">
          <div className="danger-zone">
            <div className="row-main">
              <h3>Destroy app</h3>
              <p>
                {app.protected
                  ? "This app is protected: the server refuses to destroy it. Use the CLI with --force-protected if you really mean it."
                  : "Removes its containers, its route and its volumes (its data)."}
              </p>
            </div>
            {!app.protected && (
              <Button tone="ghost" onClick={() => setPending({ kind: "destroy" })}>
                Destroy
              </Button>
            )}
          </div>
        </section>
      )}

      <ActionSheet
        app={app}
        pending={pending}
        close={() => setPending(null)}
        done={(destroyed) => {
          refresh();
          // a destroyed app has no history left to ask for
          if (destroyed) go("/");
          else load();
        }}
      />
    </div>
  );
}

function ActionSheet({
  app,
  pending,
  close,
  done,
}: {
  app: AppStatus;
  pending: Pending | null;
  close: () => void;
  done: (destroyed: boolean) => void;
}) {
  const [lines, setLines] = useState<string[]>([]);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [typed, setTyped] = useState("");
  const nameField = useRef<HTMLInputElement>(null);
  const [kept, setKept] = useState<Pending | null>(null);
  if (pending && pending !== kept) {
    setKept(pending);
    setLines([]);
    setResult(null);
    setTyped("");
  }
  const p = pending ?? kept;
  const open = pending !== null;

  const copy = !p
    ? { title: "", desc: "", go: "" }
    : p.kind === "rollback"
      ? {
          title: `Roll back to ${imageTag(p.to.image)}?`,
          desc: `${app.name} switches to ${shortId(p.to.deploy_id)} once it is healthy. The current version keeps serving until then.`,
          go: "Roll back",
        }
      : p.kind === "restart"
        ? {
            title: `Restart ${app.name}?`,
            desc: "Starts the same image again with the current server envs, then switches traffic once it is healthy.",
            go: "Restart",
          }
        : p.kind === "redeploy"
          ? {
              title: `Redeploy ${app.name}?`,
              desc: "Runs the current definition again and pulls its image tag afresh. The running version keeps serving until the new one is healthy.",
              go: "Redeploy",
            }
          : {
              title: `Destroy ${app.name}?`,
              desc: "This removes its containers, its route and its volumes, with the data in them. This cannot be undone.",
              go: "Destroy",
            };

  const run = async () => {
    if (!p) return;
    setBusy(true);
    setResult(null);
    try {
      if (p.kind === "destroy") {
        await api.destroy(app.name);
        setResult({ ok: true, text: `${app.name} was destroyed.` });
        done(true);
        close();
        return;
      }
      const path = `apps/${encodeURIComponent(app.name)}/${p.kind}`;
      const body = p.kind === "rollback" ? { to: p.to.deploy_id } : {};
      const last: StreamLine = await runAction(path, body, (l) => {
        if (l.event) setLines((x) => [...x, `${l.event} ${l.status ?? ""}${l.message ? `: ${l.message}` : ""}`]);
      });
      if (last.ok) setResult({ ok: true, text: `Done: ${shortId(last.deploy_id ?? "")} is live.` });
      else setResult({ ok: false, text: last.error?.message ?? "It did not finish." });
      done(false);
    } catch (e) {
      setResult({ ok: false, text: e instanceof HttpError ? e.body.message : "Could not reach the server." });
    } finally {
      setBusy(false);
    }
  };

  const destroyReady = p?.kind !== "destroy" || typed === app.name;
  return (
    <Sheet
      open={open}
      onOpenChange={(o) => !o && !busy && close()}
      title={copy.title}
      description={copy.desc}
      initialFocus={p?.kind === "destroy" ? nameField : undefined}
    >
      {p?.kind === "destroy" && (
        <div className="field">
          <label htmlFor="confirm-name">
            Type <span className="mono">{app.name}</span> to confirm
          </label>
          <input
            id="confirm-name"
            ref={nameField}
            autoCapitalize="none"
            autoComplete="off"
            spellCheck={false}
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
          />
        </div>
      )}
      {lines.length > 0 && (
        <pre className="progress" aria-live="polite">
          {lines.join("\n")}
        </pre>
      )}
      {result && (
        <Banner tone={result.ok ? "ok" : "bad"} title={result.ok ? "Done" : "It did not work"}>
          {result.text}
        </Banner>
      )}
      <div className="sheet-actions">
        {result?.ok ? (
          <Button block onClick={close}>
            Close
          </Button>
        ) : (
          <>
            <Button block tone={p?.kind === "destroy" ? "danger" : "primary"} disabled={busy || !destroyReady} onClick={run}>
              {busy ? "Working…" : copy.go}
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
