// Where the machine's memory goes, for the Server screen (ADR 0035): the memory card's bar split
// into its parts, the disk card's bar with its warning mark, and the ring with its legend.
// Identity is never colour alone: the legend names every part with its amount and share, and the
// bar and ring carry a text name for screen readers.
import { bytes } from "@/format";

export type Part = { key: string; name: string; bytes: number; color: string; hatch?: boolean };

const APP_COLORS = ["var(--color-part-1)", "var(--color-part-2)", "var(--color-part-3)", "var(--color-part-4)"];

/** The machine's memory in parts: the 4 biggest apps in their own colours, the rest of the apps
 *  together, crabployd, Docker itself (when the server can read it), and everything else Linux
 *  holds; plus what is free. `null` until the sampler has the machine's numbers. */
export function memoryParts(
  host: { mem_used?: number | null; mem_total?: number | null; daemon_rss?: number | null; docker_mem?: number | null },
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
  if (host.docker_mem != null) parts.push({ key: "docker", name: "Docker", bytes: host.docker_mem, color: "var(--color-ink-2)" });
  const counted = parts.reduce((s, p) => s + p.bytes, 0);
  parts.push({
    key: "system",
    name: host.docker_mem != null ? "Linux and other" : "Docker, Linux and other",
    bytes: Math.max(0, used - counted),
    color: "var(--color-ink-3)",
    hatch: true,
  });
  return { parts, used, total, free: Math.max(0, total - used) };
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
export function MemoryRing({ parts, used, total, free, listLabel }: { parts: Part[]; used: number; total: number; free: number; listLabel: string }) {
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
        {[...parts, { key: "free", name: "Free", bytes: free, color: "var(--color-line)" } as Part].map((x) => (
          <li key={x.key} data-free={x.key === "free" || undefined}>
            <span className="parts-swatch" data-hatch={x.hatch || undefined} style={{ backgroundColor: x.color }} aria-hidden="true" />
            <span className="parts-name">{x.name}</span>
            <span className="parts-value">{bytes(x.bytes)}</span>
            <span className="parts-share">{share(x.bytes, total)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
