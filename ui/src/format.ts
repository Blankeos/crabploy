import type { AppStatus, DeployInfo } from "@/api";
import type { Tone } from "@/components/ui-kit";

export function ago(iso?: string): string {
  if (!iso) return "";
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.round((Date.now() - t) / 1000));
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h ago`;
  const d = Math.round(h / 24);
  if (d === 1) return "yesterday";
  if (d < 30) return `${d} days ago`;
  return new Date(t).toLocaleDateString();
}

export function until(iso?: string): string {
  if (!iso) return "";
  const s = Math.round((Date.parse(iso) - Date.now()) / 1000);
  if (s <= 0) return "expiring now";
  const h = Math.round(s / 3600);
  if (h < 24) return `expires in ${Math.max(1, h)}h`;
  return `expires in ${Math.round(h / 24)}d`;
}

/** What the Apps list says about one app, from what the daemon knows. */
export function appState(a: AppStatus): { tone: Tone; label: string; needsYou: boolean } {
  if (a.build === "building") return { tone: "warn", label: "Building", needsYou: false };
  if (a.build === "queued") return { tone: "warn", label: "Queued", needsYou: false };
  if (a.latest === "deploying") return { tone: "warn", label: "Deploying", needsYou: false };
  if (a.health === "unhealthy") return { tone: "bad", label: "Down", needsYou: true };
  if (a.latest === "failed") return { tone: "bad", label: "Deploy failed", needsYou: true };
  if (a.needs === "restart") return { tone: "warn", label: "Restart needed", needsYou: true };
  if (a.needs === "rebuild") return { tone: "warn", label: "Rebuild needed", needsYou: true };
  if (a.health === "healthy") return { tone: "ok", label: "Running", needsYou: false };
  return { tone: "off", label: "No health check", needsYou: false };
}

/** The address line: domain, or the raw ports of a game server, or "internal". */
export function address(a: AppStatus): string {
  if (a.domain) return a.domain;
  if (a.ports?.length) return a.ports.map((p) => (p.includes("/") ? p.replace("/", " ") : `tcp ${p}`)).join(" · ");
  return "internal (no public address)";
}

/** `ghcr.io/x/shop:1.4.2` -> `1.4.2`; a server build's tag is its deploy id, shown short. */
export function imageTag(image: string): string {
  const at = image.lastIndexOf("@");
  if (at >= 0) return image.slice(at + 1, at + 20);
  const colon = image.lastIndexOf(":");
  if (colon > image.lastIndexOf("/")) return image.slice(colon + 1);
  return "latest";
}

export function shortId(id: string): string {
  return id.length > 10 ? id.slice(0, 10) : id;
}

export function deployLine(d: DeployInfo): string {
  const who = d.created_by ? `by ${d.created_by}` : "";
  return [who, ago(d.created_at)].filter(Boolean).join(" · ");
}

/** A log line's level, for highlighting only: stderr or an obvious error word. */
export function level(stream: string, line: string): "info" | "warn" | "error" {
  if (/\b(error|fatal|panic|exception|traceback)\b/i.test(line)) return "error";
  if (/\bwarn(ing)?\b/i.test(line)) return "warn";
  return stream === "stderr" ? "warn" : "info";
}

export function clock(ts: string): string {
  const t = Date.parse(ts);
  if (Number.isNaN(t)) return "";
  return new Date(t).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

/** Bytes as people read them: 812 MB, 1.4 GB. */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v >= 10 || i === 0 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** Tenths of a percent as a percentage: 123 -> "12%", 8 -> "0.8%". */
export function pct(tenths: number): string {
  return tenths < 100 ? `${(tenths / 10).toFixed(1)}%` : `${Math.round(tenths / 10)}%`;
}
