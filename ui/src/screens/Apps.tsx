import { useMemo, useState } from "react";
import type { AppStatus, Metrics } from "@/api";
import { AppUsage } from "@/components/Sparkline";
import { Banner, FilterPill, IconButton, SearchField, StatusDot, TopBar } from "@/components/ui-kit";
import { address, ago, appState, until } from "@/format";
import { Link } from "@/router";

type Filter = "all" | "needs" | "previews";

export function Apps({
  apps,
  error,
  onSignOut,
  usage,
  onAddEmail,
}: {
  apps: AppStatus[] | null;
  error: string;
  onSignOut: () => void;
  usage: Metrics | null;
  /** Set for an account from before emails (ADR 0038): it should add one. */
  onAddEmail?: () => void;
}) {
  const [q, setQ] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const list = apps ?? [];
  const needs = list.filter((a) => appState(a).needsYou);
  const previews = list.filter((a) => a.preview);

  const shown = useMemo(() => {
    const term = q.trim().toLowerCase();
    return list
      .filter((a) => (filter === "needs" ? appState(a).needsYou : filter === "previews" ? !!a.preview : true))
      .filter((a) => !term || a.name.toLowerCase().includes(term) || a.domain.toLowerCase().includes(term))
      .sort((a, b) => Number(appState(b).needsYou) - Number(appState(a).needsYou) || a.name.localeCompare(b.name));
  }, [list, q, filter]);

  const count = list.filter((a) => !a.preview).length;
  return (
    <div className="page">
      <TopBar
        title="Apps"
        sub={`${window.location.host} · ${count} ${count === 1 ? "app" : "apps"}`}
        trail={<IconButton icon="log-out" label="Sign out" onClick={onSignOut} />}
      />
      {error && <Banner title="Can't reach the server">{error}</Banner>}
      {onAddEmail && (
        <Banner tone="warn" title="Add your email" action="Add email" onAction={onAddEmail}>
          Accounts sign in with an email now. Yours has none yet.
        </Banner>
      )}
      {needs.length > 0 && (
        <Banner
          title={`${needs.length} ${needs.length === 1 ? "app needs" : "apps need"} you`}
          action={filter === "needs" ? undefined : "Review"}
          onAction={() => setFilter("needs")}
        >
          {needs.map((a) => `${a.name}: ${appState(a).label.toLowerCase()}`).join(" · ")}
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
            const s = appState(a);
            const who = a.deployed_by ? `by ${a.deployed_by}` : "";
            const meta = a.preview
              ? [`preview ${a.preview}`, until(a.expires_at)].filter(Boolean).join(" · ")
              : [who, ago(a.latest_at || a.since)].filter(Boolean).join(" · ");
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
                    <span className="row-url">{address(a)}</span>
                    {meta && <span className="row-meta">{meta}</span>}
                  </span>
                  <AppUsage name={a.name} usage={usage} />
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
