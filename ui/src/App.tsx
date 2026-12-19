import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { api, HttpError, type AppStatus, type Me, type Metrics } from "@/api";
import { Brand, Icon } from "@/components/ui-kit";
import type { IconName } from "@/icon-paths";
import { stacks, stackState } from "@/stacks";
import { Link, useRouter } from "@/router";
import { SetupNudge, seesSetup } from "@/components/Setup";
import { Apps } from "@/screens/Apps";
import { SignIn } from "@/screens/SignIn";
import { takeNext } from "@/lib/next";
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
const Server = lazy(() => import("@/screens/Server").then((m) => ({ default: m.Server })));
const Account = lazy(() => import("@/screens/Account").then((m) => ({ default: m.Account })));
// The pages behind emailed links (ADR 0042) load only when one is opened.
const EmailLink = lazy(() => import("@/screens/EmailLinks").then((m) => ({ default: m.EmailLink })));
const LINK_PATHS = ["/forgot-password", "/reset-password", "/invite", "/verify-email"];
// Each app's CPU and memory for the Apps list and the app page: one point per 30 minutes over
// the last day, asked for once a minute (the server samples once a minute).
const USAGE_MS = 60_000;

export function App() {
  const [me, setMe] = useState<Me | null | undefined>(undefined);
  const [apps, setApps] = useState<AppStatus[] | null>(null);
  const [error, setError] = useState("");
  const [usage, setUsage] = useState<Metrics | null>(null);
  const { path, go } = useRouter();

  useEffect(() => {
    api
      .me()
      .then((m) => {
        // back from a Google or GitHub sign-in that a preview started (ADR 0043)
        const next = takeNext();
        if (next) {
          window.location.replace(next);
          return;
        }
        setMe({ user: m.user, role: m.role });
      })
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

  useEffect(() => {
    if (!me) return;
    const load = () => api.metrics(30).then(setUsage, () => setUsage(null));
    load();
    const t = window.setInterval(() => document.visibilityState === "visible" && load(), USAGE_MS);
    return () => window.clearInterval(t);
  }, [me]);

  // the pages behind emailed links work signed in or out
  if (LINK_PATHS.includes(path)) {
    return (
      <Suspense fallback={null}>
        <EmailLink path={path} />
      </Suspense>
    );
  }
  if (me === undefined) return null;
  if (me === null) {
    return (
      <SignIn
        onSignedIn={(m) => {
          const next = takeNext();
          if (next) {
            window.location.replace(next);
            return;
          }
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

  const needs = stacks(apps ?? []).filter((a) => stackState(a).needsYou).length;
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
        usage={usage}
      />
    );
  } else if (path === "/" || path === "/signin") {
    screen = <Apps apps={apps} error={error} usage={usage} nudge={seesSetup(me) ? <SetupNudge me={me} /> : null} />;
  } else if (path === "/activity") {
    screen = <Activity apps={apps} />;
  } else if (path === "/people") {
    screen = <People me={me} onSignOut={signOut} />;
  } else if (path === "/server") {
    screen = <Server me={me} apps={apps} />;
  } else if (path === "/account") {
    screen = <Account me={me} onSignOut={signOut} />;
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
          <Link to="/account" className="sideitem sidebar-who">
            <Icon name="circle-user" small />
            <span className="sidebar-who-text">{me.user}</span>
          </Link>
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
