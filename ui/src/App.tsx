import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { api, HttpError, type AppStatus, type Me } from "@/api";
import { Brand, Icon } from "@/components/ui-kit";
import type { IconName } from "@/icon-paths";
import { appState } from "@/format";
import { Link, useRouter } from "@/router";
import { Apps } from "@/screens/Apps";
import { SignIn } from "@/screens/SignIn";
import type { AppTab } from "@/screens/AppPage";

const SECTIONS: { to: string; label: string; icon: IconName }[] = [
  { to: "/", label: "Apps", icon: "layers" },
  { to: "/activity", label: "Activity", icon: "activity" },
  { to: "/people", label: "People", icon: "users" },
  { to: "/server", label: "Server", icon: "server" },
];

const POLL_MS = 10_000;

// The app page (deploy history, logs, the action sheets) loads on first visit to an app, so the
// Apps list is quick on a phone.
const AppPage = lazy(() => import("@/screens/AppPage").then((m) => ({ default: m.AppPage })));
// Activity and People load on first visit too.
const Activity = lazy(() => import("@/screens/Activity").then((m) => ({ default: m.Activity })));
const People = lazy(() => import("@/screens/People").then((m) => ({ default: m.People })));

export function App() {
  const [me, setMe] = useState<Me | null | undefined>(undefined);
  const [apps, setApps] = useState<AppStatus[] | null>(null);
  const [error, setError] = useState("");
  const { path, go } = useRouter();

  useEffect(() => {
    api
      .me()
      .then((m) => setMe({ username: m.username, role: m.role }))
      .catch(() => setMe(null));
  }, []);

  const refresh = useCallback(() => {
    api
      .status()
      .then((r) => {
        setApps(r.apps);
        setError("");
      })
      .catch((e) => {
        if (e instanceof HttpError && e.status === 401) setMe(null);
        else setError(e instanceof HttpError ? e.body.message : "The server did not answer. Retrying.");
      });
  }, []);

  // Poll gently while the tab is visible (status probes each app's health on the server).
  useEffect(() => {
    if (!me) return;
    refresh();
    const t = window.setInterval(() => document.visibilityState === "visible" && refresh(), POLL_MS);
    const vis = () => document.visibilityState === "visible" && refresh();
    document.addEventListener("visibilitychange", vis);
    return () => {
      window.clearInterval(t);
      document.removeEventListener("visibilitychange", vis);
    };
  }, [me, refresh]);

  if (me === undefined) return null;
  if (me === null) {
    return (
      <SignIn
        onSignedIn={(m) => {
          setMe(m);
          go(path === "/signin" ? "/" : path, true);
        }}
      />
    );
  }

  const signOut = async () => {
    await api.signOut().catch(() => {});
    setApps(null);
    setMe(null);
  };

  const needs = (apps ?? []).filter((a) => appState(a).needsYou).length;
  const m = path.match(/^\/apps\/([^/]+)(?:\/(logs|env|previews))?\/?$/);
  let screen;
  if (m) {
    screen = (
      <AppPage
        key={m[1]}
        name={decodeURIComponent(m[1])}
        tab={(m[2] as AppTab | undefined) ?? "overview"}
        apps={apps}
        me={me}
        refresh={refresh}
      />
    );
  } else if (path === "/" || path === "/signin") {
    screen = <Apps apps={apps} error={error} onSignOut={signOut} />;
  } else if (path === "/activity") {
    screen = <Activity apps={apps} />;
  } else if (path === "/people") {
    screen = <People me={me} onSignOut={signOut} />;
  } else {
    const section = SECTIONS.find((s) => s.to === path);
    screen = <Soon title={section?.label ?? "Not found"} known={!!section} />;
  }

  return (
    <div className="shell">
      <aside className="sidebar" aria-label="Sections">
        <Brand name={window.location.host} />
        <nav>
          {SECTIONS.map((s) => (
            <Link key={s.to} to={s.to} className="sideitem">
              <Icon name={s.icon} small />
              {s.label}
              {s.to === "/" && needs > 0 && <span className="nav-count" aria-label={`${needs} need you`}>{needs}</span>}
            </Link>
          ))}
        </nav>
        <div className="sidebar-foot">
          <span className="note">{`${me.username} · ${me.role}`}</span>
          <button type="button" className="sideitem" onClick={signOut}>
            <Icon name="log-out" small />
            Sign out
          </button>
        </div>
      </aside>
      <main className="shell-main">
        <Suspense fallback={<div className="empty" aria-busy="true">Loading…</div>}>{screen}</Suspense>
      </main>
      <nav className="bottomnav" aria-label="Sections">
        {SECTIONS.map((s) => (
          <Link key={s.to} to={s.to}>
            <Icon name={s.icon} />
            {s.label}
            {s.to === "/" && needs > 0 && <span className="nav-count" aria-label={`${needs} need you`}>{needs}</span>}
          </Link>
        ))}
      </nav>
    </div>
  );
}

function Soon({ title, known }: { title: string; known: boolean }) {
  return (
    <div className="page">
      <header className="topbar">
        <div className="topbar-text">
          <h1 className="topbar-title">{title}</h1>
        </div>
      </header>
      <div className="soon">
        <Icon name="history" />
        <h2>{known ? "Coming in the next update" : "Nothing here"}</h2>
        <p>{known ? "For now, the CLI has it: run crabploy --help." : "This page does not exist."}</p>
      </div>
    </div>
  );
}
