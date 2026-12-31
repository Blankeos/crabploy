// Where the machine's memory goes, for the Server screen (ADR 0035): the memory card's bar split
// into its parts, the disk card's bar with its warning mark, and the ring with its legend.
// Identity is never colour alone: the legend names every part with its amount and share, and the
// bar and ring carry a text name for screen readers.
import { useState } from "react";
import { Icon } from "@/components/ui-kit";
import { bytes } from "@/format";

export type Part = { key: string; name: string; bytes: number; color: string; hatch?: boolean; inside?: Inside };
/** What an openable part is made of. `hint` says it in a word or two while it is closed. */
export type Inside = { hint: string; ports: boolean; rows: { name: string; bytes: number }[]; cache: number };
type DockerMem = { engine?: number | null; ports?: number | null; port_helpers?: number; engine_cache?: number | null; builds?: number | null; others: { name?: string; mem: number }[] };

const APP_COLORS = ["var(--color-part-1)", "var(--color-part-2)", "var(--color-part-3)", "var(--color-part-4)"];

/** The machine's memory in parts: the 4 biggest apps in their own colours, the rest of the apps
 *  together, crabployd, what Docker holds besides the apps (its own programs, builds, and the
 *  containers Crabploy did not make, each named inside), and everything else Linux holds; plus what is free. `null` until the sampler has the machine's numbers. */
export function memoryParts(
  host: { mem_used?: number | null; mem_total?: number | null; daemon_rss?: number | null; docker?: DockerMem },
  apps: { name: string; mem: number }[],
): { parts: Part[]; used: number; total: number; free: number } | null {
  const used = host.mem_used;
  const total = host.mem_total;
  if (used == null || !total) return null;
  const sorted = [...apps].sort((a, b) => b.mem - a.mem);
  const parts: Part[] = sorted.slice(0, APP_COLORS.length).map((a, i) => ({ key: `app:${a.name}`, name: a.name, bytes: a.mem, color: APP_COLORS[i] }));
  const rest = sorted.slice(APP_COLORS.length);
  if (rest.length > 0) {
    parts.push({
      key: "apps:rest",
      name: rest.length === 1 ? rest[0].name : `${rest.length} more apps`,
      bytes: rest.reduce((s, a) => s + a.mem, 0),
      color: "var(--color-ink-3)",
    });
  }
  if (host.daemon_rss != null) parts.push({ key: "crabployd", name: "crabployd", bytes: host.daemon_rss, color: "var(--color-part-daemon)" });
  const inside = dockerRows(host.docker);
  if (inside.length > 0) {
    const others = host.docker?.others.length ?? 0;
    parts.push({
      key: "docker",
      name: "Docker",
      bytes: inside.reduce((s, r) => s + r.bytes, 0),
      color: "var(--color-ink-2)",
      inside: {
        ports: !!host.docker?.ports,
        hint: others > 0 ? `${others} other container${others === 1 ? "" : "s"}` : "",
        rows: inside,
        cache: host.docker?.engine_cache ?? 0,
      },
    });
  }
  const counted = parts.reduce((s, p) => s + p.bytes, 0);
  parts.push({
    key: "system",
    name: host.docker?.engine != null ? "Linux and other" : "Docker, Linux and other",
    bytes: Math.max(0, used - counted),
    color: "var(--color-ink-3)",
    hatch: true,
  });
  return { parts, used, total, free: Math.max(0, total - used) };
}

function dockerRows(d?: DockerMem): { name: string; bytes: number }[] {
  if (!d) return [];
  return [
    ...d.others.map((o) => ({ name: o.name || "Another container", bytes: o.mem })),
    ...(d.ports ? [{ name: `Port helpers (${d.port_helpers})`, bytes: d.ports }] : []),
    ...(d.builds ? [{ name: "Builds", bytes: d.builds }] : []),
    ...(d.engine != null ? [{ name: "Docker itself", bytes: d.engine }] : []),
  ];
}

function share(n: number, total: number): string {
  const p = (n / total) * 100;
  return p > 0 && p < 1 ? "<1%" : `${Math.round(p)}%`;
}

/** The memory card's bar: each part its own block, free memory as the empty track. */
export function PartsMeter({ parts, used, total, label }: { parts: Part[]; used: number; total: number; label: string }) {
  const p = Math.round((used / total) * 100);
  return (
    <span
      className="parts"
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={p}
      aria-valuetext={`${p}%: ${bytes(used)} of ${bytes(total)}`}
    >
      {parts
        .filter((x) => x.bytes > 0)
        .map((x) => (
          <span key={x.key} className="parts-block" data-hatch={x.hatch || undefined} style={{ flexGrow: x.bytes, backgroundColor: x.color }} />
        ))}
      <span className="parts-free" style={{ flexGrow: Math.max(0, total - used) }} />
    </span>
  );
}

/** One measure with the point where it starts to warn marked on the track. */
export function MarkedMeter({ value, max, label, warnAt }: { value: number; max: number; label: string; warnAt: number }) {
  const s = Math.max(0, Math.min(1, value / max));
  return (
    <span
      className="meter meter-marked"
      data-tone={s >= warnAt ? "warn" : undefined}
      role="meter"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(s * 100)}
      aria-valuetext={`${Math.round(s * 100)}%, warns at ${Math.round(warnAt * 100)}%`}
    >
      <span className="meter-fill" style={{ width: `${s * 100}%` }} />
      <span className="meter-mark" aria-hidden="true" style={{ left: `${warnAt * 100}%` }} />
    </span>
  );
}

const R = 70;
const STROKE = 16;
const C = 2 * Math.PI * R;
const GAP = 2;

/** The ring of the same parts, with what is in use in its middle, and the legend under it. */
export function MemoryRing({ parts, used, total, free, cache, listLabel }: { parts: Part[]; used: number; total: number; free: number; cache: number; listLabel: string }) {
  let at = 0;
  const arcs = parts
    .filter((x) => x.bytes > 0)
    .map((x) => {
      const len = (x.bytes / total) * C;
      const arc = (
        <circle
          key={x.key}
          r={R}
          cx={84}
          cy={84}
          fill="none"
          stroke={x.color}
          strokeOpacity={x.hatch ? 0.55 : 1}
          strokeWidth={STROKE}
          strokeDasharray={`${Math.max(0.8, len - GAP)} ${C}`}
          strokeDashoffset={-at}
        />
      );
      at += len;
      return arc;
    });
  return (
    <div className="mem-ring-wrap">
      <div className="mem-ring" role="img" aria-label={`Memory: ${bytes(used)} of ${bytes(total)} in use, in ${parts.length} parts listed below`}>
        <svg viewBox="0 0 168 168" aria-hidden="true">
          <circle r={R} cx={84} cy={84} fill="none" stroke="var(--color-line)" strokeWidth={STROKE} />
          {arcs}
        </svg>
        <span className="mem-ring-in" aria-hidden="true">
          <span className="mem-ring-value">{bytes(used)}</span>
          <span className="mem-ring-note">in use</span>
        </span>
      </div>
      <ul className="parts-legend" aria-label={listLabel}>
        {parts.map((x) => (
          <LegendRow key={x.key} part={x} total={total} />
        ))}
        <li data-free>
          <span className="parts-row">
            <span className="parts-swatch" style={{ backgroundColor: "var(--color-line)" }} aria-hidden="true" />
            <span className="parts-name">
              Free{cache > 0 && <span className="parts-hint">{bytes(Math.min(cache, free))} is disk cache</span>}
            </span>
            <span className="parts-value">{bytes(free)}</span>
            <span className="parts-share">{share(free, total)}</span>
          </span>
        </li>
      </ul>
    </div>
  );
}

/** One part of the legend. A part made of several things opens on a tap to name them. */
function LegendRow({ part, total }: { part: Part; total: number }) {
  const [open, setOpen] = useState(false);
  const { inside } = part;
  const id = `inside-${part.key}`;
  const cells = (
    <>
      <span className="parts-swatch" data-hatch={part.hatch || undefined} style={{ backgroundColor: part.color }} aria-hidden="true" />
      <span className="parts-name">
        {part.name}
        {inside?.hint && <span className="parts-hint"> {inside.hint}</span>}
        {inside && <Icon name={open ? "chevron-up" : "chevron-down"} small />}
      </span>
      <span className="parts-value">{bytes(part.bytes)}</span>
      <span className="parts-share">{share(part.bytes, total)}</span>
    </>
  );
  if (!inside) {
    return (
      <li>
        <span className="parts-row">{cells}</span>
      </li>
    );
  }
  return (
    <li>
      <button type="button" className="parts-row parts-open" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
        {cells}
      </button>
      <div className="parts-inside" id={id} data-open={open || undefined} inert={!open}>
        <div className="parts-inside-clip">
          <ul aria-label={`Inside ${part.name}`}>
            {inside.rows.map((r, i) => (
              <li key={i} className="parts-row">
                <span className="parts-name">{r.name}</span>
                <span className="parts-value">{bytes(r.bytes)}</span>
                <span className="parts-share">{share(r.bytes, total)}</span>
              </li>
            ))}
          </ul>
          <p className="note">
            {[
              inside.hint && "Crabploy did not make the other containers and never stops them.",
              inside.ports && "Docker runs a small helper for every published port.",
              inside.cache > 0 && `Its ${bytes(inside.cache)} of disk cache counts as free: Linux takes it back when needed.`,
            ]
              .filter(Boolean)
              .join(" ")}
          </p>
        </div>
      </div>
    </li>
  );
}
