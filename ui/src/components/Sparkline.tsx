// A sparkline (ADR 0035, v3): one series over the last 24 hours as a thin line over a soft fill,
// in the de-emphasis ink, with the latest point marked. Gaps (the daemon was away) break the
// line. Its accessible name says the latest value, the low and the high. With `interactive`, a
// crosshair follows the pointer or the arrow keys and a tooltip gives the time and the value.
import { useId, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { Metrics } from "@/api";
import { bytes, pct } from "@/format";
import { Figure } from "@/components/ui-kit";

export function Sparkline({
  values,
  stepSecs,
  now,
  label,
  format,
  ceiling,
  interactive,
  className,
}: {
  values: (number | null)[];
  stepSecs: number;
  /** Unix seconds of the last point. */
  now: number;
  /** What it measures, for the accessible name: "CPU". */
  label: string;
  format: (v: number) => string;
  /** The top of the scale when it is fixed (100 for a percentage); else the series' own high. */
  ceiling?: number;
  interactive?: boolean;
  className?: string;
}) {
  const W = 100;
  const H = 32;
  const [at, setAt] = useState<number | null>(null);
  const tipId = useId();
  // Start at the first sample: a daemon that started an hour ago shows its hour across the
  // whole width, not a dot at the end of an empty day.
  const first = values.findIndex((v) => v !== null);
  const full = first === 0;
  const startIdx = Math.max(0, first);
  values = values.slice(startIdx);
  const seen = values.filter((v): v is number => v !== null);
  if (seen.length < 2) {
    // one point is not a line yet
    return interactive ? (
      <span className={["spark", "spark-empty", className].filter(Boolean).join(" ")} role="img" aria-label={`${label}: not enough data yet`}>
        chart in a minute or two
      </span>
    ) : null;
  }
  const hi = Math.max(...seen);
  const lo = Math.min(...seen);
  const top = ceiling ?? Math.max(hi * 1.15, 1e-9);
  const n = values.length;
  const x = (i: number) => (n <= 1 ? W : (i / (n - 1)) * W);
  const y = (v: number) => H - 1 - (Math.min(v, top) / top) * (H - 2);

  // one path per run of values between gaps
  const runs: [number, number][][] = [];
  values.forEach((v, i) => {
    if (v === null) return;
    const prev = values[i - 1];
    if (i === 0 || prev === null || prev === undefined) runs.push([]);
    runs[runs.length - 1].push([x(i), y(v)]);
  });
  const line = runs.map((r) => r.map(([px, py], k) => `${k ? "L" : "M"}${px.toFixed(2)} ${py.toFixed(2)}`).join("")).join("");
  const area = runs
    .filter((r) => r.length > 1)
    .map((r) => `M${r[0][0].toFixed(2)} ${H}` + r.map(([px, py]) => `L${px.toFixed(2)} ${py.toFixed(2)}`).join("") + `L${r[r.length - 1][0].toFixed(2)} ${H}Z`)
    .join("");
  let lastIdx = n - 1;
  while (lastIdx > 0 && values[lastIdx] === null) lastIdx--;
  const last = values[lastIdx];
  const when = (i: number) => new Date((now - (n - 1 - i) * stepSecs) * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  const span = full ? "last 24 hours" : `since ${when(0)}`;
  const name = `${label}, ${span}: now ${last === null ? "unknown" : format(last)}, low ${format(lo)}, high ${format(hi)}`;
  const pick = (e: PointerEvent<SVGSVGElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    setAt(Math.round(((e.clientX - r.left) / r.width) * (n - 1)));
  };
  const key = (e: KeyboardEvent<SVGSVGElement>) => {
    const cur = at ?? lastIdx;
    const move = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : e.key === "Home" ? -n : e.key === "End" ? n : 0;
    if (move) {
      e.preventDefault();
      setAt(Math.max(0, Math.min(n - 1, cur + move)));
    } else if (e.key === "Escape") setAt(null);
  };
  const v = at === null ? null : values[at];

  return (
    <span className={["spark", className].filter(Boolean).join(" ")}>
      <svg
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        role="img"
        aria-label={name}
        aria-describedby={interactive && at !== null ? tipId : undefined}
        tabIndex={interactive ? 0 : undefined}
        onPointerMove={interactive ? pick : undefined}
        onPointerLeave={interactive ? () => setAt(null) : undefined}
        onKeyDown={interactive ? key : undefined}
        onBlur={interactive ? () => setAt(null) : undefined}
      >
        <path className="spark-area" d={area} />
        <path className="spark-line" d={line} vectorEffect="non-scaling-stroke" />
        {at !== null && <line className="spark-cross" x1={x(at)} x2={x(at)} y1={0} y2={H} vectorEffect="non-scaling-stroke" />}
      </svg>
      {last !== null && <span className="spark-dot" style={{ left: `${x(lastIdx)}%`, top: `${(y(last) / H) * 100}%` }} aria-hidden="true" />}
      {interactive && at !== null && (
        <span className="spark-tip" id={tipId} role="status" style={{ left: `${Math.min(Math.max(x(at), 15), 85)}%` }}>
          <strong>{v === null ? "no data" : format(v)}</strong> {when(at)}
        </span>
      )}
    </span>
  );
}

type Series = Metrics["apps"][string];

/** Several services' numbers added up, point by point: a point is missing only when every
 *  service is missing it (a stopped service counts as nothing, not as a gap). */
export function usageOf(usage: Metrics | null, names: string[]): Series | null {
  const parts = names.map((n) => usage?.apps[n]).filter((x): x is Series => !!x);
  if (parts.length === 0) return null;
  if (parts.length === 1) return parts[0];
  const add = (key: "cpu" | "mem") => {
    const n = Math.max(...parts.map((p) => p[key].length));
    return Array.from({ length: n }, (_, i) => {
      const vs = parts.map((p) => p[key][p[key].length - n + i]).filter((v): v is number => v != null);
      return vs.length ? vs.reduce((a, b) => a + b, 0) : null;
    });
  };
  const sum = (key: "cpu_now" | "mem_now") => {
    const vs = parts.map((p) => p[key]).filter((v): v is number => v != null);
    return vs.length ? vs.reduce((a, b) => a + b, 0) : null;
  };
  return { cpu: add("cpu"), mem: add("mem"), cpu_now: sum("cpu_now"), mem_now: sum("mem_now") };
}

/** An app's CPU over the last day and its memory now, for a list row or the app page; for an app
 *  with several services, all of them together. */
export function AppUsage({ name, names, usage, interactive }: { name: string; names?: string[]; usage: Metrics | null; interactive?: boolean }) {
  const a = usageOf(usage, names ?? [name]);
  if (!usage || !a) return null;
  return (
    <span className="row-usage">
      <Sparkline values={a.cpu} stepSecs={usage.step_secs} now={usage.now} label={`${name} CPU`} format={pct} ceiling={undefined} interactive={interactive} />
      <span className="stat-value">{a.mem_now != null ? bytes(a.mem_now) : "stopped"}</span>
    </span>
  );
}

const MIB = 1024 * 1024;
const peakOf = (xs: (number | null)[]) => xs.reduce<number | null>((m, v) => (v == null ? m : m == null ? v : Math.max(m, v)), null);

/** An app's (or a whole stack's) CPU and memory as two figures: the number now, the last day as
 *  a sparkline, and the day's peak under it. */
export function UsageFigures({ series, usage, label }: { series: Series; usage: Metrics; label: string }) {
  const running = series.cpu_now != null || series.mem_now != null;
  // a line needs two points: until then, say when it starts instead of drawing an empty chart
  const drawn = (xs: (number | null)[]) => xs.filter((v) => v != null).length >= 2;
  // (the list's points are 30 minutes apart, so the first line can take up to an hour)
  const wait = usage.step_secs * 2 <= 300 ? "chart starts soon" : usage.step_secs * 2 <= 3600 ? "chart starts within the hour" : "chart starts later today";
  const note = (xs: (number | null)[], peak: string | null) => (!running ? "not running" : !drawn(xs) ? wait : peak && `peak ${peak}`);
  const cpuPeak = peakOf(series.cpu);
  const memPeak = Math.max((peakOf(series.mem) ?? 0) * MIB, series.mem_now ?? 0);
  return (
    <div className="tiles">
      <Figure label="CPU" value={series.cpu_now != null ? pct(series.cpu_now) : null} note={note(series.cpu, cpuPeak != null ? pct(Math.max(cpuPeak, series.cpu_now ?? 0)) : null)}>
        {drawn(series.cpu) && <Sparkline values={series.cpu} stepSecs={usage.step_secs} now={usage.now} label={`${label} CPU`} format={pct} interactive className="spark-wide" />}
      </Figure>
      <Figure label="Memory" value={series.mem_now != null ? bytes(series.mem_now) : null} note={note(series.mem, memPeak ? bytes(memPeak) : null)}>
        {drawn(series.mem) && <Sparkline values={series.mem} stepSecs={usage.step_secs} now={usage.now} label={`${label} memory`} format={(v) => bytes(v * MIB)} interactive className="spark-wide" />}
      </Figure>
    </div>
  );
}
