// The app page's Env tab (ADR 0035, v2): the server envs of ADR 0029 for production and previews.
// Names, targets and scopes for every role; values only for a role that may read them, one at a
// time on Reveal (each read is in the audit log). A Developer's page never asks for a value, and
// the daemon would refuse it. A preview's page shows the envs of the app it runs with.
//
// "Missing X" comes only from declared data: a name the app's .env.schema marks as required (sent
// with the deploy as a name) that has no value for the target. Never from reading logs.
import { useCallback, useEffect, useRef, useState } from "react";
import { api, HttpError, runAction, type AppStatus, type EnvInfo, type EnvList, type EnvScope, type EnvTarget, type Me, type MissingEnv } from "@/api";
import { Banner, Button, Chip, FilterPill, IconButton, SectionLabel } from "@/components/ui-kit";
import { Sheet } from "@/components/Sheet";
import { ago } from "@/format";

type Tab = "production" | "preview";

const TARGET_LABEL: Record<EnvTarget, string> = { production: "production", preview: "preview", all: "both" };

/** What the add sheet edits: a row, a new one, or a new one for a missing required name. */
export type Editing = EnvInfo | "new" | { add: string; target: EnvTarget };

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
export function MissingBanners({ missing, canAdd, onAdd }: { missing: MissingEnv[]; canAdd: boolean; onAdd: (m: MissingEnv) => void }) {
  return (
    <>
      {missing.map((m) => {
        const who = m.previews ?? [];
        return (
          <Banner
            key={`${m.key}@${m.target}`}
            tone="warn"
            title={`Missing ${m.key}`}
            action={canAdd ? "Add" : undefined}
            actionLabel={canAdd ? `Add ${m.key}` : undefined}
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

export function Env({ app, me, refresh }: { app: AppStatus; me: Me; refresh: () => void }) {
  const [list, setList] = useState<EnvList | null>(null);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<Tab>(app.preview ? "preview" : "production");
  const [shown, setShown] = useState<Record<string, string>>({});
  const [editing, setEditing] = useState<Editing | null>(null);
  const [applying, setApplying] = useState(false);
  const canRead = me.role !== "developer";
  const envApp = envAppOf(app);

  const load = useCallback(() => {
    api
      .envs(envApp)
      .then((l) => {
        setList(l);
        setError("");
      })
      .catch((e) => setError(e instanceof HttpError ? e.body.message : "Could not load the variables."));
  }, [envApp]);
  useEffect(load, [load]);

  const rows = (list?.envs ?? []).filter((e) => e.target === tab || e.target === "all");
  const count = (t: Tab) => (list?.envs ?? []).filter((e) => e.target === t || e.target === "all").length;
  const rowId = (e: EnvInfo) => `${e.key}@${e.target}`;

  const reveal = async (e: EnvInfo) => {
    const id = rowId(e);
    if (id in shown) {
      setShown(({ [id]: _, ...rest }) => rest);
      return;
    }
    try {
      const v = await api.envValue(envApp, e.key, e.target);
      setShown((s) => ({ ...s, [id]: v.value }));
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "Could not read the value.");
    }
  };

  // What the running deployments need to pick up a change.
  const prodNeeds = list?.needs ?? "";
  const previewsBehind = list?.previews ?? [];
  const needs = tab === "production" ? prodNeeds : previewsBehind.some((p) => p.needs === "rebuild") ? "rebuild" : previewsBehind.length ? "restart" : "";

  return (
    <div className="page-flow">
      <div className="pills" role="group" aria-label="Environment">
        <FilterPill on={tab === "production"} label="Production" count={count("production")} onClick={() => setTab("production")} />
        <FilterPill on={tab === "preview"} label="Preview" count={count("preview")} onClick={() => setTab("preview")} />
      </div>

      {error && <Banner title="Something went wrong">{error}</Banner>}

      <MissingBanners missing={missingFor(app, list, tab)} canAdd={canRead} onAdd={(m) => setEditing({ add: m.key, target: m.target })} />

      {needs === "restart" && (
        <Banner
          tone="warn"
          title="Restart needed"
          action="Apply"
          onAction={() => setApplying(true)}
        >
          {tab === "production"
            ? "A production value changed. Production keeps the old value until it restarts."
            : `A preview value changed. ${previewsBehind.map((p) => p.preview).join(", ")} keep the old value until they restart.`}
        </Banner>
      )}
      {needs === "rebuild" && (
        <Banner tone="warn" title="Rebuild needed">
          A build value changed. Build values are baked into the image, so they take effect with the next{" "}
          <span className="mono">crabploy deploy</span>.
        </Banner>
      )}
      {!canRead && (
        <Banner tone="ok" title="Names only">
          Developers see names and targets. Ask an Admin for values.
        </Banner>
      )}

      <section className="section" aria-labelledby="env-list">
        <SectionLabel note={list ? `${rows.length} variable${rows.length === 1 ? "" : "s"}` : undefined}>
          <span id="env-list">{tab === "production" ? "Production" : "Preview"}</span>
        </SectionLabel>
        {list === null && !error ? (
          <div className="empty" aria-busy="true">Loading…</div>
        ) : rows.length === 0 ? (
          <div className="empty">No variables for {tab === "production" ? "production" : "previews"} yet.</div>
        ) : (
          <ul className="list" aria-label={`${tab} variables`}>
            {rows.map((e) => {
              const id = rowId(e);
              const value = shown[id];
              return (
                <li key={id}>
                  <div className="row">
                    <span className="row-main">
                      <span className="row-top">
                        <span className="row-name mono">{e.key}</span>
                        <Chip tone={e.scope === "build" ? "warn" : "neutral"}>{e.scope}</Chip>
                      </span>
                      {canRead && (
                        <span className="env-value" aria-live="polite">
                          {value === undefined ? <span aria-label="hidden">••••••••••••</span> : value || "(empty)"}
                        </span>
                      )}
                      <span className="row-meta">{`${TARGET_LABEL[e.target]} · ${e.updated_by || "unknown"} ${ago(e.updated_at)}`}</span>
                    </span>
                    {canRead && (
                      <span className="row-trail row-actions">
                        <IconButton icon={value === undefined ? "eye" : "eye-off"} label={`${value === undefined ? "Reveal" : "Hide"} ${e.key}`} onClick={() => reveal(e)} />
                        <IconButton icon="settings-2" label={`Edit ${e.key}`} onClick={() => setEditing(e)} />
                      </span>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
        <p className="note">Build values are baked into the image and need a redeploy. Runtime values need a restart.</p>
      </section>

      {canRead && (
        <Button block tone="secondary" onClick={() => setEditing("new")}>
          Add variable
        </Button>
      )}

      <EnvSheet
        app={app}
        tab={tab}
        editing={editing}
        close={() => setEditing(null)}
        saved={(id) => {
          if (id) setShown(({ [id]: _, ...rest }) => rest);
          load();
          refresh();
        }}
      />
      <ApplySheet
        app={app}
        tab={tab}
        previews={previewsBehind.filter((p) => p.needs === "restart").map((p) => p.name)}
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

export function EnvSheet({
  app,
  tab,
  editing,
  close,
  saved,
}: {
  app: AppStatus;
  tab: Tab;
  editing: Editing | null;
  close: () => void;
  saved: (rowId?: string) => void;
}) {
  const [kept, setKept] = useState<Editing | null>(null);
  const [key, setKey] = useState("");
  const [value, setValue] = useState("");
  const [target, setTarget] = useState<EnvTarget>("production");
  const [scope, setScope] = useState<EnvScope>("runtime");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const keyField = useRef<HTMLInputElement>(null);
  const valueField = useRef<HTMLTextAreaElement>(null);
  if (editing && editing !== kept) {
    setKept(editing);
    setKey(editing === "new" ? "" : "add" in editing ? editing.add : editing.key);
    setValue("");
    setTarget(editing === "new" ? tab : editing.target);
    // like the server: names a framework inlines at build time are build values
    setScope(editing === "new" ? "runtime" : "add" in editing ? (/^(NEXT_PUBLIC_|VITE_|PUBLIC_)/.test(editing.add) ? "build" : "runtime") : editing.scope);
    setError("");
    setConfirmDelete(false);
  }
  const held = editing ?? kept;
  const prefilled = held !== null && held !== "new" && "add" in held ? held.add : "";
  // a row being edited; null for a new one
  const e: EnvInfo | null = held !== null && held !== "new" && !("add" in held) ? held : null;
  const isNew = held !== null && e === null;

  const save = async () => {
    setBusy(true);
    setError("");
    try {
      await api.changeEnvs(envAppOf(app), { set: [{ key: key.trim(), value, scope, target }] });
      saved(isNew || !e ? undefined : `${e.key}@${e.target}`);
      close();
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "Could not save.");
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    if (!e || isNew) return;
    setBusy(true);
    setError("");
    try {
      await api.changeEnvs(envAppOf(app), { remove: [{ key: e.key, target: e.target }] });
      saved(`${e.key}@${e.target}`);
      close();
    } catch (err) {
      setError(err instanceof HttpError ? err.body.message : "Could not delete.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Sheet
      open={editing !== null}
      onOpenChange={(o) => !o && !busy && close()}
      title={e ? `Edit ${e.key}` : prefilled ? `Add ${prefilled}` : "Add variable"}
      description="Stored encrypted on the server. Runtime values apply after a restart, build values after a redeploy."
      initialFocus={isNew && !prefilled ? keyField : valueField}
    >
      {confirmDelete && e ? (
        <Banner title={`Delete ${e.key} for ${TARGET_LABEL[e.target]}?`}>
          Running containers keep the old value until they restart.
        </Banner>
      ) : (
        <div className="form">
          <div className="field">
            <label htmlFor="env-key">Name</label>
            <input
              id="env-key"
              ref={keyField}
              className="mono"
              autoCapitalize="characters"
              autoComplete="off"
              spellCheck={false}
              readOnly={!isNew}
              value={key}
              onChange={(ev) => setKey(ev.target.value.toUpperCase())}
            />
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
              value={value}
              onChange={(ev) => setValue(ev.target.value)}
            />
          </div>
          <div className="field">
            <label htmlFor="env-target">For</label>
            <select id="env-target" value={target} disabled={!isNew} onChange={(ev) => setTarget(ev.target.value as EnvTarget)}>
              <option value="production">Production</option>
              <option value="preview">Previews</option>
              <option value="all">Both</option>
            </select>
          </div>
          <div className="field">
            <label htmlFor="env-scope">When it's read</label>
            <select id="env-scope" value={scope} onChange={(ev) => setScope(ev.target.value as EnvScope)}>
              <option value="runtime">Runtime: when the container starts</option>
              <option value="build">Build: baked into the image</option>
            </select>
            <span className="hint">Never put secrets in build values.</span>
          </div>
        </div>
      )}
      <div aria-live="polite" className="form-error">
        {error}
      </div>
      <div className="sheet-actions">
        {confirmDelete ? (
          <>
            <Button block tone="danger" disabled={busy} onClick={remove}>
              {busy ? "Deleting…" : "Delete"}
            </Button>
            <Button block tone="secondary" disabled={busy} onClick={() => setConfirmDelete(false)}>
              Keep it
            </Button>
          </>
        ) : (
          <>
            <Button block disabled={busy || !key.trim()} onClick={save}>
              {busy ? "Saving…" : "Save"}
            </Button>
            {!isNew && (
              <Button block tone="ghost" disabled={busy} onClick={() => setConfirmDelete(true)}>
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
  app,
  tab,
  previews,
  open,
  close,
  done,
}: {
  app: AppStatus;
  tab: Tab;
  previews: string[];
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
  const targets = tab === "production" ? [envAppOf(app)] : previews;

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
      description={`Restarts ${targets.join(", ")} with the current values. The running version keeps serving until the restarted one is healthy.`}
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
