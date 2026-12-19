import { useMemo, useState, type ReactNode } from "react";
import type { AppStatus, Metrics } from "@/api";
import { AppUsage } from "@/components/Sparkline";
import { Banner, FilterPill, IconButton, SearchField, StatusDot, TopBar } from "@/components/ui-kit";
import { ago, appState, until } from "@/format";
import { Link, useRouter } from "@/router";
import { serviceName, stackAddress, stackDeployed, stacks, stackState, type Stack } from "@/stacks";

type Filter = "all" | "needs" | "previews";

export function Apps({
  apps,
  error,
  usage,
  nudge,
}: {
  apps: AppStatus[] | null;
  error: string;
  usage: Metrics | null;
  /** The setup checklist's reminder, for Owner and Admins (ADR 0043). */
  nudge?: ReactNode;
}) {
  const [q, setQ] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  // one row per app: the services of a multi-service app are inside it, never rows of their own
  const list = useMemo(() => stacks(apps ?? []), [apps]);
  const needs = list.filter((a) => stackState(a).needsYou);
  const previews = list.filter((a) => a.preview);

  const shown = useMemo(() => {
    const term = q.trim().toLowerCase();
    const hit = (s: Stack) =>
      s.name.toLowerCase().includes(term) || s.members.some((m) => m.domain.toLowerCase().includes(term) || serviceName(m).toLowerCase().includes(term));
    return list
      .filter((a) => (filter === "needs" ? stackState(a).needsYou : filter === "previews" ? !!a.preview : true))
      .filter((a) => !term || hit(a))
      .sort((a, b) => Number(stackState(b).needsYou) - Number(stackState(a).needsYou) || a.name.localeCompare(b.name));
  }, [list, q, filter]);

  const count = list.filter((a) => !a.preview).length;
  return (
    <div className="page">
      <TopBar
        title="Apps"
        sub={`${window.location.host} · ${count} ${count === 1 ? "app" : "apps"}`}
        trail={<AccountButton />}
      />
      {error && <Banner title="Can't reach the server">{error}</Banner>}
      {nudge}
      {needs.length > 0 && (
        <Banner
          title={`${needs.length} ${needs.length === 1 ? "app needs" : "apps need"} you`}
          action={filter === "needs" ? undefined : "Review"}
          onAction={() => setFilter("needs")}
        >
          {needs.map((a) => `${a.name}: ${stackState(a).label.toLowerCase()}`).join(" · ")}
        </Banner>
      )}
      <SearchField value={q} onChange={setQ} placeholder="Search apps" label="Search apps" />
      <div className="pills stack-tight" role="group" aria-label="Filter apps">
        <FilterPill on={filter === "all"} label="All" count={list.length} onClick={() => setFilter("all")} />
        <FilterPill on={filter === "needs"} label="Needs you" count={needs.length} onClick={() => setFilter("needs")} />
        <FilterPill on={filter === "previews"} label="Previews" count={previews.length} onClick={() => setFilter("previews")} />
      </div>
      {apps === null ? (
        <div className="empty" aria-busy="true">Loading…</div>
      ) : shown.length === 0 ? (
        <div className="empty">
          {list.length === 0 ? "No apps yet. Run crabploy deploy in a folder with a crabploy.toml." : "Nothing matches."}
        </div>
      ) : (
        <ul className="list" aria-label="Apps">
          {shown.map((a) => {
            const s = stackState(a);
            const d = stackDeployed(a);
            const who = d.by ? `by ${d.by}` : "";
            const meta = a.preview
              ? [`preview ${a.preview}`, until(a.expires_at)].filter(Boolean).join(" · ")
              : [who, ago(d.at)].filter(Boolean).join(" · ");
            return (
              <li key={a.name}>
                <Link to={`/apps/${encodeURIComponent(a.name)}`} className="row" data-tone={s.tone}>
                  <span className="row-dot">
                    <StatusDot tone={s.tone} />
                  </span>
                  <span className="row-main">
                    <span className="row-top">
                      <span className="row-name">{a.name}</span>
                      <span className="row-state">{s.label}</span>
                    </span>
                    <span className="row-url">{stackAddress(a)}</span>
                    {a.grouped && <ServicesHint stack={a} />}
                    {meta && <span className="row-meta">{meta}</span>}
                  </span>
                  <AppUsage name={a.name} names={a.members.map((m) => m.name)} usage={usage} />
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** "3 services" and each service with its own status dot: what the app is made of, at a glance.
 *  The row's own state already says when one of them needs you. */
function ServicesHint({ stack }: { stack: Stack }) {
  return (
    <span className="row-meta stack-hint">
      <span>{`${stack.members.length} services`}</span>
      {stack.members.map((m) => (
        <span key={m.name} className="stack-svc">
          <StatusDot tone={appState(m).tone} />
          {serviceName(m)}
        </span>
      ))}
    </span>
  );
}

/** The way to your account page (sign out is there too). */
function AccountButton() {
  const { go } = useRouter();
  return <IconButton icon="circle-user" label="Your account" onClick={() => go("/account")} />;
}
