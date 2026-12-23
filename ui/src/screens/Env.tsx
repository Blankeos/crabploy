// The app page's Env tab (ADR 0035, v2): the server envs of ADR 0029 for production and previews.
// Names, targets and scopes for every role; values only for a role that may read them, one at a
// time on Reveal (each read is in the audit log). A Developer's page never asks for a value, and
// the daemon would refuse it. A preview's page shows the envs of the app it runs with.
//
// "Missing X" comes only from declared data: a name the app's .env.schema marks as required (sent
// with the deploy as a name) that has no value for the target. Never from reading logs.
import { useEffect, useRef, useState } from "react";
import { api, HttpError, runAction, type AppStatus, type EnvChanges, type EnvInfo, type EnvList, type EnvScope, type EnvTarget, type Me, type MissingEnv } from "@/api";
import { Banner, Button, Chip, FilterPill, Icon, IconButton, Section, Select } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { defaultScope, lastWins, parseDotenv, type DotenvEntry } from "@/dotenv";
import { ago } from "@/format";
import { serviceName } from "@/stacks";

type Tab = "production" | "preview";
const SIDES: Tab[] = ["production", "preview"];
const SIDE_LABEL = { production: "Production", preview: "Previews" };

const TARGET_LABEL: Record<EnvTarget, string> = { production: "production", preview: "preview", all: "both" };

/** What the add sheet edits: a row, a new one, or a new one for a missing required name. */
export type Editing = EnvInfo | "new" | { add: string; target: EnvTarget };

/** One service and its server envs (null while they are not known). */
export type EnvService = { app: AppStatus; list: EnvList | null };

/** The app whose server envs this page shows and changes: a preview's own app, else itself. */
export const envAppOf = (app: AppStatus) => app.env_from || app.name;

/** The missing names that concern this page: a preview's page only its own. */
export function missingFor(app: AppStatus, list: EnvList | null, target: "production" | "preview"): MissingEnv[] {
  return (list?.missing ?? []).filter((m) => m.target === target && (!app.preview || (m.previews ?? []).includes(app.preview)));
}

function andList(xs: string[]): string {
  return xs.length <= 1 ? xs.join("") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`;
}

/** One notice per required name with no value. Admins and Owners get an Add action. */
export function MissingBanners({ missing, service, canAdd, onAdd }: { missing: MissingEnv[]; service?: string; canAdd: boolean; onAdd: (m: MissingEnv) => void }) {
  return (
    <>
      {missing.map((m) => {
        const who = m.previews ?? [];
        return (
          <Banner
            key={`${m.key}@${m.target}`}
            tone="warn"
            title={service ? `Missing ${m.key} for ${service}` : `Missing ${m.key}`}
            action={canAdd ? "Add" : undefined}
            actionLabel={canAdd ? `Add ${m.key}${service ? ` for ${service}` : ""}` : undefined}
            onAction={() => onAdd(m)}
          >
            Required by <span className="mono">.env.schema</span>.{" "}
            {m.target === "production"
              ? "Production has no value for it."
              : `${andList(who)} ${who.length === 1 ? "runs" : "run"} without it.`}
            {!canAdd && " Ask an Admin to add it."}
          </Banner>
        );
      })}
    </>
  );
}

/** Server envs for one service or every service of a multi-service app. Each row, reveal, edit,
 *  add and restart is scoped to the service that owns it; an all-services view labels each row. */
export function Env({
  apps,
  services = apps,
  me,
  refresh,
  show,
}: {
  /** The services whose envs are listed. */
  apps: AppStatus[];
  /** Every service an env can be added to. */
  services?: AppStatus[];
  me: Me;
  refresh: () => void;
  /** List this service's envs: one was added to it from another service's list. */
  show?: (name: string) => void;
}) {
  const multiple = apps.length > 1;
  const [known, setLists] = useState<{ app: AppStatus; list: EnvList }[] | null>(null);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<Tab>(apps[0].preview ? "preview" : "production");
  const [shown, setShown] = useState<Record<string, string>>({});
  const [editTarget, setEditTarget] = useState<{ app?: AppStatus; value: Editing } | null>(null);
  // after a save, bring what it needs next (a restart, a rebuild) into view
  const next = useRef<HTMLDivElement>(null);
  const showNext = useRef(false);
  const [applying, setApplying] = useState(false);
  const canRead = me.role !== "developer";

  const lists = known && known.filter(({ app }) => apps.some((x) => x.name === app.name));

  const load = () =>
    Promise.all(services.map(async (app) => ({ app, list: await api.envs(envAppOf(app)) })))
      .then((all) => {
        setLists(all);
        setError("");
      })
      .catch((e) => setError(e instanceof HttpError ? e.body.message : "Could not load the variables."));
  const loadKey = services.map(envAppOf).join(" ");
  useEffect(() => {
    void load();
  }, [loadKey]);
  useEffect(() => {
    if (showNext.current) next.current?.scrollIntoView({ block: "center" });
    showNext.current = false;
  }, [known]);

  // Logs colors each service by its place in the app's service list; the Env rows and pills use the same index.
  const tone = (app: AppStatus) => apps.findIndex((x) => x.name === app.name);
  const rows = (lists ?? []).flatMap(({ app, list }) =>
    list.envs
      .filter((e) => e.target === tab || e.target === "all")
      .map((env) => ({ app, env, id: `${multiple ? `${app.name}:` : ""}${env.key}@${env.target}` }))
  );
  const count = (t: Tab) =>
    (lists ?? []).reduce(
      (n, { list }) => n + list.envs.filter((e) => e.target === t || e.target === "all").length,
      0
    );

  const reveal = async (app: AppStatus, e: EnvInfo, id: string) => {
    if (id in shown) {
      setShown(({ [id]: _, ...rest }) => rest);
      return;
    }
    try {
      const v = await api.envValue(envAppOf(app), e.key, e.target);
      setShown((s) => ({ ...s, [id]: v.value }));
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "Could not read the value.");
    }
  };

  // Services can need different things at once, so a restart and a rebuild are told apart.
  const restarts = (lists ?? []).filter(({ list }) => list.needs === "restart").map(({ app }) => app);
  const restartApps = restarts.map(envAppOf);
  const previewsBehind = (lists ?? []).flatMap(({ list }) => list.previews ?? []);
  const previewRestarts = previewsBehind.filter((p) => p.needs === "restart");
  const applyTargets = tab === "production" ? restartApps : previewRestarts.map((p) => p.name);
  const needsRestart = applyTargets.length > 0;
  const needsRebuild =
    tab === "production"
      ? (lists ?? []).some(({ list }) => list.needs === "rebuild")
      : previewsBehind.some((p) => p.needs === "rebuild");

  return (
    <div className="page-flow">
      <div className="pills-bar">
        <div className="pills" role="group" aria-label="Environment">
          <FilterPill on={tab === "production"} label="Production" count={count("production")} onClick={() => setTab("production")} />
          <FilterPill on={tab === "preview"} label="Preview" count={count("preview")} onClick={() => setTab("preview")} />
        </div>
        {canRead && (
          <Button size="sm" disabled={!lists} onClick={() => {
            // which names are set already, as of now
            void load();
            setEditTarget({ app: multiple ? undefined : apps[0], value: "new" });
          }}>
            <Icon name="plus" small />
            Add Env
          </Button>
        )}
      </div>

      {error && <Banner title="Something went wrong">{error}</Banner>}

      {(lists ?? []).map(({ app, list }) => (
        <MissingBanners
          key={app.name}
          service={multiple ? serviceName(app) : undefined}
          missing={missingFor(app, list, tab)}
          canAdd={canRead}
          onAdd={(m) => setEditTarget({ app, value: { add: m.key, target: m.target } })}
        />
      ))}

      {(needsRestart || needsRebuild) && (
        <div className="notices" ref={next}>
          {needsRestart && (
            <Banner tone="warn" title="Restart needed" action="Restart" onAction={() => setApplying(true)}>
              {tab === "production"
                ? `${multiple ? andList(restarts.map(serviceName)) : "Production"} ${restarts.length > 1 ? "keep" : "keeps"} the old values until then.`
                : `${andList([...new Set(previewRestarts.map((p) => p.preview))])} ${new Set(previewRestarts.map((p) => p.preview)).size > 1 ? "keep" : "keeps"} the old values until then.`}
            </Banner>
          )}
          {needsRebuild && (
            <Banner tone="warn" title="Redeploy needed">
              Build values are baked into the image. Run <span className="mono">crabploy deploy</span> to use them.
            </Banner>
          )}
        </div>
      )}
      {!canRead && (
        <Banner tone="ok" title="Names only">
          Developers see names and targets. Ask an Admin for values.
        </Banner>
      )}

      <Section
        id="env-list"
        title={tab === "production" ? "Production" : "Preview"}
        note={lists ? `${rows.length} variable${rows.length === 1 ? "" : "s"}` : undefined}
      >
        {lists === null && !error ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : rows.length === 0 ? (
          <div className="empty">No variables for {tab === "production" ? "production" : "previews"} yet.</div>
        ) : (
          <ul className="list" aria-label={`${tab} variables`}>
            {rows.map(({ app, env, id }) => {
              const value = shown[id];
              const service = multiple ? serviceName(app) : undefined;
              const suffix = service ? ` for ${service}` : "";
              return (
                <li key={id}>
                  <div className="row">
                    <span className="row-main">
                      <span className="row-top">
                        <span className="row-name mono">{env.key}</span>
                        {service && <Chip svc={tone(app)}>{service}</Chip>}
                        <Chip tone={env.scope === "build" ? "warn" : "neutral"}>{env.scope}</Chip>
                      </span>
                      {canRead && (
                        <span className="env-value" aria-live="polite">
                          {value === undefined ? <span aria-label="hidden">••••••••••••</span> : value || "(empty)"}
                        </span>
                      )}
                      <span className="row-meta">{`${TARGET_LABEL[env.target]} · ${env.updated_by || "unknown"} ${ago(env.updated_at)}`}</span>
                    </span>
                    {canRead && (
                      <span className="row-trail row-actions">
                        <IconButton
                          icon={value === undefined ? "eye-off" : "eye"}
                          label={`${value === undefined ? "Reveal" : "Hide"} ${env.key}${suffix}`}
                          pressed={value !== undefined}
                          onClick={() => void reveal(app, env, id)}
                        />
                        <IconButton
                          icon="settings-2"
                          label={`Edit ${env.key}${suffix}`}
                          onClick={() => setEditTarget({ app, value: env })}
                        />
                      </span>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
        <p className="note">Build values need a redeploy; runtime values, a restart.</p>
      </Section>

      <EnvSheet
        services={known ?? []}
        app={editTarget?.app}
        tab={tab}
        editing={editTarget?.value ?? null}
        close={() => setEditTarget(null)}
        saved={(targets, to) => {
          setShown({});
          if (!apps.some((x) => x.name === to.name)) show?.(to.name);
          // show what was saved, even when it was all for the other side
          if (targets.every((t) => t !== "all" && t !== tab)) setTab(targets[0] as Tab);
          showNext.current = true;
          load();
          refresh();
        }}
      />
      <ApplySheet
        targets={applyTargets}
        open={applying}
        close={() => setApplying(false)}
        done={() => {
          load();
          refresh();
        }}
      />
    </div>
  );
}

/** Add one variable, or several from a pasted .env, and change, rename or delete one. One service
 *  at a time. For a new one with several services the person picks it first: `app` is the one
 *  picked already, and without it nothing is assumed. */
export function EnvSheet({
  services,
  app: given,
  tab,
  editing,
  close,
  saved,
}: {
  services: EnvService[];
  app?: AppStatus;
  tab: Tab;
  editing: Editing | null;
  close: () => void;
  saved: (targets: EnvTarget[], app: AppStatus) => void;
}) {
  const [kept, setKept] = useState<Editing | null>(null);
  const [open, setOpen] = useState(false);
  const [picked, setPicked] = useState("");
  const [key, setKey] = useState("");
  const [value, setValue] = useState("");
  // in an edit, a value nobody typed in stays as it is on the server
  const [typed, setTyped] = useState(false);
  const [target, setTarget] = useState<EnvTarget>("production");
  // unset: the scope the name has already, else the default for its name (like the server)
  const [scope, setScope] = useState<EnvScope>();
  // a pasted .env, to look over before it is saved
  const [pasted, setPasted] = useState<ReturnType<typeof parseDotenv> | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const keyField = useRef<HTMLTextAreaElement>(null);
  const valueField = useRef<HTMLTextAreaElement>(null);
  const serviceField = useRef<HTMLSelectElement>(null);
  const review = useRef<HTMLParagraphElement>(null);
  if (open !== (editing !== null)) {
    setOpen(editing !== null);
    if (editing) {
      setKept(editing);
      setPicked(given?.name ?? "");
      setKey(editing === "new" ? "" : "add" in editing ? editing.add : editing.key);
      setTarget(editing === "new" ? tab : editing.target);
      setScope(editing !== "new" && "scope" in editing ? editing.scope : undefined);
      setError("");
      setConfirmDelete(false);
      setTyped(false);
      setValue("");
      setPasted(null);
    }
  }
  // values stay in the page no longer than the sheet: gone once it has slid away
  useEffect(() => {
    if (open) return;
    const t = setTimeout(() => {
      setValue("");
      setPasted(null);
    }, 500);
    return () => clearTimeout(t);
  }, [open]);
  const reviewing = pasted !== null;
  useEffect(() => {
    if (reviewing) (serviceField.current?.value === "" ? serviceField : review).current?.focus();
  }, [reviewing]);

  const held = editing ?? kept;
  const prefilled = held !== null && held !== "new" && "add" in held ? held.add : "";
  // a row being edited; null for a new one
  const e: EnvInfo | null = held !== null && held !== "new" && !("add" in held) ? held : null;
  const isNew = held !== null && e === null;
  const app = services.find((s) => s.app.name === picked)?.app;
  const asks = held === "new" && services.length > 1;
  const existing = services.find((s) => s.app.name === app?.name)?.list?.envs ?? [];
  const inPlace = (k: string, t: EnvTarget) => existing.find((x) => x.key === k && x.target === t);

  const name = key.trim();
  const taken = (name !== e?.key || target !== e.target) && inPlace(name, target);
  const oneScope = scope ?? inPlace(name, target)?.scope ?? defaultScope(name);

  const renamed = e !== null && name !== e.key;
  const moved = e !== null && target !== e.target;
  const rescoped = e !== null && oneScope !== e.scope;
  // what a move means for production and for previews: one goes without, or keeps a value of its own
  const others = existing.filter((x) => x.key === e?.key && x.target !== e.target).map((x) => x.target);
  const covers = (t: EnvTarget | undefined, side: Tab) => t === side || t === "all";
  const loses = SIDES.filter((t) => covers(e?.target, t) && !covers(target, t) && !others.some((x) => covers(x, t)));
  const keeps = SIDES.filter((t) => target === "all" && others.includes(t));
  const unchanged = !(renamed || moved || rescoped || typed) && e !== null;

  const all = (pasted?.entries ?? []).map((x) => ({ ...x, target: x.target ?? target }));
  const rows = lastWins(all).map((x) => {
    const old = inPlace(x.key, x.target);
    return { ...x, old, scope: x.scope ?? old?.scope ?? defaultScope(x.key) };
  });
  const twice = [...new Set(all.filter((x, i) => all.some((y, j) => j > i && y.key === x.key && y.target === x.target)).map((x) => x.key))];
  const change = (r: { key: string; target: EnvTarget }, to: EnvScope | null) =>
    setPasted(
      pasted && {
        ...pasted,
        entries: pasted.entries.flatMap((x): DotenvEntry[] =>
          x.key !== r.key || (x.target ?? target) !== r.target ? [x] : to ? [{ ...x, scope: to }] : [],
        ),
      },
    );

  // The name field takes a whole .env too: `NAME=value` fills both fields, more lines are reviewed.
  const typeName = (text: string) => {
    if (e) return setKey(text.replace(/\s/g, ""));
    if (!/[=\n]/.test(text)) return setKey(text.toUpperCase());
    const found = parseDotenv(text);
    const [one, more] = found.entries;
    if (!one) return setKey(text.replace(/\s+/g, " ").trim());
    setError("");
    if (more || found.skipped.length) return setPasted(found);
    setKey(one.key);
    setValue(one.value);
    setScope(one.scope);
    if (one.target) setTarget(one.target);
    valueField.current?.focus();
  };

  const send = async (changes: EnvChanges, targets: EnvTarget[], failed: string) => {
    if (!app) return;
    setBusy(true);
    setError("");
    try {
      await api.changeEnvs(envAppOf(app), changes);
      saved(targets, app);
      close();
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : failed);
    } finally {
      setBusy(false);
    }
  };
  const save = () => {
    const set = pasted ? rows.map(({ key, value, scope, target }) => ({ key, value, scope, target })) : [{ key: name, value, scope: oneScope, target }];
    // the server renames in one step, so the value is never read into the page for it
    const rename = e && (renamed || moved || rescoped) ? [{ key: e.key, to: name, target: e.target, to_target: target, scope: oneScope }] : [];
    void send({ rename, set: e && !typed ? [] : set }, [...set.map((x) => x.target), ...(e ? [e.target] : [])], "Could not save.");
  };
  const remove = () => e && void send({ remove: [{ key: e.key, target: e.target }] }, [e.target], "Could not delete.");
  const n = rows.length;

  return (
    <Sheet
      open={editing !== null}
      onOpenChange={(o) => !o && !busy && close()}
      title={e ? `Edit ${e.key}` : prefilled ? `Add ${prefilled}` : pasted ? "Add Envs" : "Add Env"}
      description={pasted ? undefined : "Stored encrypted. Runtime values apply on restart, build values on redeploy."}
      initialFocus={!isNew || prefilled ? valueField : asks && !given ? serviceField : keyField}
    >
      {confirmDelete && e ? (
        <Banner title={`Delete ${e.key} for ${TARGET_LABEL[e.target]}?`}>
          Running containers keep the old value until they restart.
        </Banner>
      ) : (
        <div className="form" data-inline={pasted ? "true" : undefined}>
          {asks && (
            <div className="field">
              <label htmlFor="env-service">Service</label>
              <Select id="env-service" ref={serviceField} value={picked} onChange={(ev) => setPicked(ev.target.value)}>
                <option value="" disabled>
                  Choose a service
                </option>
                {services.map(({ app }) => (
                  <option key={app.name} value={app.name}>
                    {serviceName(app)}
                  </option>
                ))}
              </Select>
            </div>
          )}
          {!pasted && (
            <>
              <div className="field">
                <label htmlFor="env-key">Name</label>
                <textarea
                  id="env-key"
                  ref={keyField}
                  className="mono one-line"
                  rows={1}
                  autoCapitalize="characters"
                  autoComplete="off"
                  spellCheck={false}
                  readOnly={!!prefilled}
                  aria-describedby="env-key-hint"
                  value={key}
                  onChange={(ev) => typeName(ev.target.value)}
                />
                <span className="hint" id="env-key-hint" aria-live="polite">
                  {e
                    ? taken && !moved
                      ? `Already set for ${TARGET_LABEL[target]}. Pick another name.`
                      : renamed && "Your app must read the new name."
                    : taken
                      ? "Already set. Saving replaces its value."
                      : !prefilled && "Or paste a whole .env here."}
                </span>
              </div>
              <div className="field">
                <label htmlFor="env-value">{isNew ? "Value" : "New value"}</label>
                <textarea
                  id="env-value"
                  ref={valueField}
                  className="mono"
                  rows={3}
                  autoComplete="off"
                  spellCheck={false}
                  aria-describedby={e ? "env-value-hint" : undefined}
                  value={value}
                  onChange={(ev) => {
                    setValue(ev.target.value);
                    setTyped(true);
                  }}
                />
                {e && (
                  <span className="hint" id="env-value-hint">
                    {!typed ? "Stays as it is unless you type a new one." : !value && "Saves an empty value."}
                  </span>
                )}
              </div>
            </>
          )}
          <div className="field">
            <label htmlFor="env-target">For</label>
            <Select id="env-target" value={target} aria-describedby="env-target-hint" onChange={(ev) => setTarget(ev.target.value as EnvTarget)}>
              <option value="production">Production</option>
              <option value="preview">Previews</option>
              <option value="all">Both</option>
            </Select>
            {moved && (
              <span className="hint" id="env-target-hint" role="status">
                {taken
                  ? `${name} is already set for ${TARGET_LABEL[target]}. Pick another.`
                  : loses.length
                    ? `${SIDE_LABEL[loses[0]]} will have no ${e.key}.`
                    : keeps.length > 0 && `${SIDE_LABEL[keeps[0]]} ${keeps[0] === "preview" ? "keep their" : "keeps its"} own value.`}
              </span>
            )}
          </div>
          {!pasted && (
            <div className="field">
              <label htmlFor="env-scope">When it's read</label>
              <Select id="env-scope" value={oneScope} onChange={(ev) => setScope(ev.target.value as EnvScope)}>
                <option value="runtime">Runtime: when the container starts</option>
                <option value="build">Build: baked into the image</option>
              </Select>
              <span className="hint">Never put secrets in build values.</span>
            </div>
          )}
        </div>
      )}
      {pasted && (
        <>
          {(pasted.skipped.length > 0 || twice.length > 0) && (
            <Banner tone="warn" title="Check your paste">
              {pasted.skipped.length > 0 && `Skipped line${pasted.skipped.length > 1 ? "s" : ""} ${andList(pasted.skipped.map(String))}: not NAME=value. `}
              {twice.length > 0 && `${andList(twice)} ${twice.length > 1 ? "are" : "is"} there twice: the last one counts.`}
            </Banner>
          )}
          <p className="note" ref={review} tabIndex={-1} role="status">
            {`${n} variable${n === 1 ? "" : "s"}`}
            {app && `, ${rows.filter((r) => r.old).length} already set`}
            {rows.some((r) => r.scope === "build") && ". Never put secrets in build values."}
          </p>
          <ul className="list" aria-label="Pasted variables">
            {rows.map((r) => (
              <li key={`${r.key}@${r.target}`}>
                <div className="row">
                  <span className="row-main">
                    <span className="row-name mono">{r.key}</span>
                    <span className="env-value one-line">{r.value || "(empty)"}</span>
                    <span className="row-meta">
                      {TARGET_LABEL[r.target]}
                      {app && (r.old ? <> · <b className="replaces">replaces the current value</b></> : " · new")}
                    </span>
                  </span>
                  <span className="row-trail row-actions">
                    <Button
                      size="sm"
                      tone="secondary"
                      aria-label={`${r.scope}: when ${r.key} is read. Change it`}
                      onClick={() => change(r, r.scope === "build" ? "runtime" : "build")}
                    >
                      {r.scope}
                    </Button>
                    <IconButton icon="x" label={`Leave out ${r.key}`} onClick={() => change(r, null)} />
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions" data-sticky={pasted ? "true" : undefined}>
        {confirmDelete ? (
          <>
            <Button block tone="danger" disabled={busy} onClick={remove}>
              {busy ? "Deleting…" : "Delete variable"}
            </Button>
            <Button block tone="secondary" disabled={busy} onClick={() => setConfirmDelete(false)}>
              Keep it
            </Button>
          </>
        ) : (
          <>
            <Button block disabled={busy || !app || (pasted ? n === 0 : !name) || unchanged || (e !== null && !!taken)} onClick={save}>
              {busy ? "Saving…" : pasted ? `Save ${n}` : "Save"}
            </Button>
            {!isNew && (
              <Button block tone="ghost" danger disabled={busy} onClick={() => setConfirmDelete(true)}>
                Delete variable
              </Button>
            )}
            <Button block tone="secondary" disabled={busy} onClick={close}>
              Cancel
            </Button>
          </>
        )}
      </div>
    </Sheet>
  );
}

/** Apply runtime changes: restart production, or each preview that is behind. */
function ApplySheet({
  targets,
  open,
  close,
  done,
}: {
  targets: string[];
  open: boolean;
  close: () => void;
  done: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [wasOpen, setWasOpen] = useState(false);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) setResult(null);
  }
  const run = async () => {
    setBusy(true);
    setResult(null);
    try {
      for (const name of targets) {
        const last = await runAction(`apps/${encodeURIComponent(name)}/restart`, {}, () => {});
        if (!last.ok) throw new Error(last.error?.message ?? `${name} did not restart.`);
      }
      setResult({ ok: true, text: `Restarted ${targets.join(", ")} with the new values.` });
      done();
    } catch (e) {
      setResult({ ok: false, text: e instanceof HttpError ? e.body.message : e instanceof Error ? e.message : "It did not work." });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet
      open={open}
      onOpenChange={(o) => !o && !busy && close()}
      title="Apply the new values?"
      description={`Restarts ${targets.join(", ")} with the current values. The running version serves until the new one is healthy.`}
    >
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
            <Button block disabled={busy || targets.length === 0} onClick={run}>
              {busy ? "Restarting…" : "Restart and apply"}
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
