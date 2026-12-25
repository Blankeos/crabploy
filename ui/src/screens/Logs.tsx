import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { followLogs, HttpError, type AppStatus, type LogLine } from "@/api";
import { Icon } from "@/components/ui-kit";
import { clock, level } from "@/format";
import { serviceName } from "@/stacks";

const BACKFILL = 200;
const KEEP = 2000;

type Tagged = LogLine & { svc: string };
type Conn = "connecting" | "live" | "reconnecting" | "error";

/** Follow one service's logs until `signal` aborts, reconnecting on its own when a mobile network
 *  drops it, and never repeating a line the backfill already gave. */
async function tail(svc: string, signal: AbortSignal, onLine: (l: LogLine) => void, onState: (s: Conn, error?: string) => void) {
  let lastTs = "";
  let delay = 1000;
  for (;;) {
    try {
      onState(lastTs ? "reconnecting" : "connecting");
      let first = true;
      await followLogs(svc, BACKFILL, signal, (l) => {
        if (first) {
          onState("live");
          delay = 1000;
          first = false;
        }
        if (lastTs && l.ts && l.ts <= lastTs) return;
        if (l.ts) lastTs = l.ts;
        onLine(l);
      });
    } catch (e) {
      if (signal.aborted) return;
      if (e instanceof HttpError && e.status < 500) {
        onState("error", e.body.message);
        return;
      }
    }
    if (signal.aborted) return;
    onState("reconnecting");
    await new Promise((r) => setTimeout(r, delay));
    delay = Math.min(delay * 2, 15000);
  }
}

/** Put a line where its time says, so several services' backfills interleave like one log. */
function insert(list: Tagged[], l: Tagged): Tagged[] {
  let i = list.length;
  while (i > 0 && l.ts && list[i - 1].ts > l.ts) i--;
  const next = [...list.slice(0, i), l, ...list.slice(i)];
  return next.length > KEEP ? next.slice(next.length - KEEP) : next;
}

/** Live logs of an app: one service, or every service of a multi-service app together, each line
 *  marked with its service. Chips pick All or one service. */
export function Logs({ services, title }: { services: AppStatus[]; title: string }) {
  const many = services.length > 1;
  const [pick, setPick] = useState<string>("all");
  const following = pick === "all" ? services : services.filter((s) => s.name === pick);
  const key = following.map((s) => s.name).join(" ");
  const [lines, setLines] = useState<Tagged[]>([]);
  const [conns, setConns] = useState<Record<string, { state: Conn; error?: string }>>({});
  const [follow, setFollow] = useState(true);
  const [q, setQ] = useState("");
  const body = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  // The panel fills the screen under the page's header and tabs and scrolls inside itself, so a
  // wheel or a swipe over the log moves the log, never the page. Where the panel starts depends on
  // the header above it, so it is measured (again when the window changes size).
  const [top, setTop] = useState(0);
  useLayoutEffect(() => {
    const measure = () => {
      const el = panel.current;
      if (!el) return;
      const main = el.closest<HTMLElement>(".shell-main");
      const top = el.getBoundingClientRect().top - (main?.getBoundingClientRect().top ?? 0) + (main?.scrollTop ?? 0);
      setTop(Math.round(top));
    };
    measure();
    // once more after the tab's entry motion has settled
    const t = window.setTimeout(measure, 250);
    window.addEventListener("resize", measure);
    return () => {
      window.clearTimeout(t);
      window.removeEventListener("resize", measure);
    };
  }, []);

  useEffect(() => {
    const ctl = new AbortController();
    setLines([]);
    placed.current = 0;
    setConns({});
    for (const name of key.split(" ").filter(Boolean)) {
      void tail(
        name,
        ctl.signal,
        // a line already on its way when the picked service changed belongs to the old view
        (l) => !ctl.signal.aborted && setLines((x) => insert(x, { ...l, svc: name })),
        (state, error) => !ctl.signal.aborted && setConns((c) => ({ ...c, [name]: { state, error } })),
      );
    }
    return () => ctl.abort();
  }, [key]);

  // Where following last put the log. Lines can arrive between that and the scroll event it
  // causes, so "not at the end" alone does not mean the person scrolled: only moving up from
  // there does.
  const placed = useRef(0);
  const toEnd = () => {
    const el = body.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    placed.current = el.scrollTop;
  };
  const atEnd = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight < 32;
  const movedUp = (el: HTMLElement) => !atEnd(el) && el.scrollTop < placed.current - 4;
  useEffect(() => {
    if (!follow) return;
    // A line can also arrive just after the person scrolled up, before the scroll event says so:
    // leave them there instead of pulling them back down.
    if (body.current && movedUp(body.current)) setFollow(false);
    else toEnd();
  }, [lines, follow]);
  const latest = () => {
    setFollow(true);
    toEnd();
  };

  const term = q.trim().toLowerCase();
  const shown = useMemo(() => (term ? lines.filter((l) => l.line.toLowerCase().includes(term)) : lines), [lines, term]);
  const states = Object.values(conns);
  const state: Conn = states.some((c) => c.state === "live")
    ? "live"
    : states.some((c) => c.state === "reconnecting")
      ? "reconnecting"
      : states.length && states.every((c) => c.state === "error")
        ? "error"
        : "connecting";
  const error = states.find((c) => c.error)?.error ?? "";
  const label = (name: string) => serviceName(services.find((s) => s.name === name) ?? ({ name } as AppStatus));
  const tone = (name: string) => services.findIndex((s) => s.name === name) % 4;
  const mark = many && pick === "all";

  return (
    <div className="term" ref={panel} style={{ "--term-top": `${top}px` } as CSSProperties}>
      {many && (
        <div className="term-chips" role="group" aria-label="Which service">
          <button type="button" className="term-chip" aria-pressed={pick === "all"} onClick={() => setPick("all")}>
            All
          </button>
          {services.map((s) => (
            <button key={s.name} type="button" className="term-chip" aria-pressed={pick === s.name} onClick={() => setPick(s.name)}>
              <span className="term-swatch" data-svc={tone(s.name)} aria-hidden="true" />
              {serviceName(s)}
            </button>
          ))}
        </div>
      )}
      <div className="term-bar">
        <label className="search">
          <Icon name="search" small />
          <span className="sr-only">Search these logs</span>
          <input type="search" placeholder="Search" value={q} onChange={(e) => setQ(e.target.value)} />
        </label>
        <button type="button" className="term-toggle" aria-pressed={follow} onClick={() => (follow ? setFollow(false) : latest())}>
          <Icon name="arrow-down-to-line" small />
          Follow
        </button>
      </div>
      <div className="term-status" role="status" aria-live="polite">
        {state === "live"
          ? `Live · ${shown.length} ${term ? "matching " : ""}lines`
          : state === "connecting"
            ? "Connecting…"
            : state === "reconnecting"
              ? "Connection dropped, reconnecting…"
              : error}
      </div>
      <div className="term-view">
        <div
          className="term-body"
          ref={body}
          tabIndex={0}
          aria-label={`Logs of ${pick === "all" ? title : label(pick)}`}
          onScroll={(e) => {
            // scrolling up stops following; coming back to the end follows again
            const el = e.currentTarget;
            if (atEnd(el)) {
              placed.current = el.scrollTop;
              setFollow(true);
            } else if (movedUp(el)) setFollow(false);
          }}
        >
          {shown.map((l, i) => (
            <div key={i} className="logline" data-level={level(l.stream, l.line)}>
              <span className="logline-t">{clock(l.ts)}</span>
              {mark && (
                <span className="logline-s" data-svc={tone(l.svc)}>
                  {label(l.svc)}
                </span>
              )}
              <span className="logline-m">{highlight(l.line, term)}</span>
            </div>
          ))}
        </div>
        {!follow && shown.length > 0 && (
          <button type="button" className="term-jump" onClick={latest}>
            <Icon name="arrow-down-to-line" small />
            Jump to latest
          </button>
        )}
      </div>
    </div>
  );
}

function highlight(text: string, term: string) {
  if (!term) return text;
  const parts: React.ReactNode[] = [];
  const lower = text.toLowerCase();
  let at = 0;
  for (;;) {
    const i = lower.indexOf(term, at);
    if (i < 0) break;
    parts.push(text.slice(at, i), <mark key={i}>{text.slice(i, i + term.length)}</mark>);
    at = i + term.length;
  }
  parts.push(text.slice(at));
  return <Fragment>{parts}</Fragment>;
}
