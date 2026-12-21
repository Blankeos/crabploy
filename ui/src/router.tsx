// A tiny History API router: the daemon serves index.html for every non-/v1/ path, so these
// URLs survive a reload (ADR 0035).
import { createContext, useContext, useEffect, useState, type MouseEvent, type ReactNode } from "react";

const Ctx = createContext<{ path: string; go: (to: string, replace?: boolean) => void }>({
  path: "/",
  go: () => {},
});

// The main pane scrolls, not the window (the shell is one screen tall): a route change starts it
// at the top.
function toTop() {
  window.scrollTo(0, 0);
  document.querySelector<HTMLElement>(".shell-main")?.scrollTo(0, 0);
}

export function Router({ children }: { children: ReactNode }) {
  const [path, setPath] = useState(() => window.location.pathname);
  useEffect(() => {
    const on = () => {
      setPath(window.location.pathname);
      toTop();
    };
    window.addEventListener("popstate", on);
    return () => window.removeEventListener("popstate", on);
  }, []);
  const go = (to: string, replace = false) => {
    if (to === window.location.pathname) return;
    if (replace) window.history.replaceState(null, "", to);
    else window.history.pushState(null, "", to);
    setPath(to);
    toTop();
  };
  return <Ctx.Provider value={{ path, go }}>{children}</Ctx.Provider>;
}

export const useRouter = () => useContext(Ctx);

export function Link({
  to,
  className,
  children,
  ...rest
}: { to: string; className?: string; children: ReactNode } & React.AnchorHTMLAttributes<HTMLAnchorElement>) {
  const { go, path } = useRouter();
  const onClick = (e: MouseEvent<HTMLAnchorElement>) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    go(to);
  };
  const current =
    to === "/" ? path === "/" || path.startsWith("/apps/") : path === to || path.startsWith(to + "/");
  return (
    <a href={to} className={className} onClick={onClick} aria-current={current ? "page" : undefined} {...rest}>
      {children}
    </a>
  );
}
