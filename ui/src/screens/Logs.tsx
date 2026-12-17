import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { followLogs, HttpError, type AppStatus, type LogLine } from "@/api";
import { Icon } from "@/components/ui-kit";
import { clock, level } from "@/format";

const BACKFILL = 200;
const KEEP = 2000;

/** Live tail of one service's logs, reconnecting on its own when a mobile network drops it. */
export function Logs({ app, apps }: { app: AppStatus; apps: AppStatus[] }) {
  const services = app.group ? apps.filter((a) => a.group === app.group && !a.preview) : [app];
  const [service, setService] = useState(app.name);
  const [lines, setLines] = useState<LogLine[]>([]);
  const [state, setState] = useState<"connecting" | "live" | "reconnecting" | "error">("connecting");
  const [error, setError] = useState("");
  const [follow, setFollow] = useState(true);
  const [q, setQ] = useState("");
  const body = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const ctl = new AbortController();
    let lastTs = "";
    let delay = 1000;
    setLines([]);
    setError("");
    (async () => {
      for (;;) {
        try {
          setState(lastTs ? "reconnecting" : "connecting");
          let first = true;
          await followLogs(service, BACKFILL, ctl.signal, (l) => {
            if (first) {
              setState("live");
              delay = 1000;
              first = false;
            }
            // After a reconnect the backfill repeats lines we already have: keep only newer ones.
            if (lastTs && l.ts && l.ts <= lastTs) return;
            if (l.ts) lastTs = l.ts;
            setLines((x) => (x.length >= KEEP ? [...x.slice(x.length - KEEP + 1), l] : [...x, l]));
          });
        } catch (e) {
          if (ctl.signal.aborted) return;
          if (e instanceof HttpError && e.status < 500) {
            setState("error");
            setError(e.body.message);
            return;
          }
        }
        if (ctl.signal.aborted) return;
        setState("reconnecting");
        await new Promise((r) => setTimeout(r, delay));
        delay = Math.min(delay * 2, 15000);
      }
    })();
    return () => ctl.abort();
  }, [service]);

  useEffect(() => {
    if (follow && body.current) body.current.scrollTop = body.current.scrollHeight;
  }, [lines, follow]);

  const term = q.trim().toLowerCase();
  const shown = useMemo(() => (term ? lines.filter((l) => l.line.toLowerCase().includes(term)) : lines), [lines, term]);

  return (
    <div className="term">
      <div className="term-bar">
        {services.length > 1 && (
          <select className="term-select" aria-label="Service" value={service} onChange={(e) => setService(e.target.value)}>
            {services.map((s) => (
              <option key={s.name} value={s.name}>
                {s.service || s.name}
              </option>
            ))}
          </select>
        )}
        <label className="search">
          <Icon name="search" small />
          <span className="sr-only">Search these logs</span>
          <input type="search" placeholder="Search" value={q} onChange={(e) => setQ(e.target.value)} />
        </label>
        <button type="button" className="term-toggle" aria-pressed={follow} onClick={() => setFollow((f) => !f)}>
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
      <div
        className="term-body"
        ref={body}
        tabIndex={0}
        aria-label={`Logs of ${service}`}
        onScroll={(e) => {
          const el = e.currentTarget;
          const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
          if (!atBottom && follow) setFollow(false);
        }}
      >
        {shown.map((l, i) => (
          <div key={i} className="logline" data-level={level(l.stream, l.line)}>
            <span className="logline-t">{clock(l.ts)}</span>
            <span className="logline-m">{highlight(l.line, term)}</span>
          </div>
        ))}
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
