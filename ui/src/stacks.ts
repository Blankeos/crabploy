// An app as people think of it: one crabploy.toml, one name, with its services inside (ADR 0035).
// The daemon's status lists one entry per service (`docmost-db` with group `docmost` and service
// `db`); the dashboard groups them here the same way `crabploy ls` does, so a multi-service app
// is one row, one page and one slice of the memory ring, never three apps.
import type { AppStatus } from "@/api";
import type { Tone } from "@/components/ui-kit";
import { address, appState } from "@/format";

export interface Stack {
  /** The app's name: the group of a multi-service app, else the app itself. */
  name: string;
  /** Its services, web first, databases last; one for a single-service app. */
  members: AppStatus[];
  /** Several services under one name. */
  grouped: boolean;
  /** The preview label (`pr-7`), for a preview of an app. */
  preview?: string;
  expires_at?: string;
}

export const stackKey = (a: AppStatus) => a.group || a.name;

/** web (has an address) first, then workers, databases last; by name inside each. */
function order(a: AppStatus): number {
  if (a.kind === "database") return 2;
  return a.domain || a.hosts?.length ? 0 : 1;
}

export function stacks(apps: AppStatus[]): Stack[] {
  const by = new Map<string, AppStatus[]>();
  for (const a of apps) {
    const k = stackKey(a);
    const list = by.get(k);
    if (list) list.push(a);
    else by.set(k, [a]);
  }
  return [...by.entries()].map(([name, members]) => {
    members.sort((x, y) => order(x) - order(y) || x.name.localeCompare(y.name));
    const first = members[0];
    return {
      name,
      members,
      grouped: !!first.group,
      preview: first.preview || undefined,
      expires_at: first.expires_at || undefined,
    };
  });
}

/** The multi-service app called `name`, if there is one (not a single service of one). */
export function groupNamed(apps: AppStatus[], name: string): Stack | undefined {
  const members = apps.filter((a) => a.group === name);
  return members.length ? stacks(members)[0] : undefined;
}

/** A service's short name inside its app: `db`, or the app's own name when it stands alone. */
export const serviceName = (a: AppStatus) => a.service || a.name;

/** What a service is, in a word. */
export function serviceKind(a: AppStatus): "web" | "database" | "ports" | "worker" {
  if (a.kind === "database") return "database";
  if (a.domain || a.hosts?.length) return "web";
  if (a.ports?.length) return "ports";
  return "worker";
}

const RANK: Record<Tone, number> = { bad: 4, warn: 3, ok: 2, off: 1 };

/** The app's state is its most pressing service's: one down service makes the app need you, and a
 *  database without an HTTP check does not make a running app look unchecked. */
export function stackState(s: Stack): ReturnType<typeof appState> {
  return s.members.map(appState).reduce((a, b) => (RANK[b.tone] > RANK[a.tone] ? b : a));
}

/** Where the app answers: its web service's address, else the first service's. */
export function stackAddress(s: Stack): string {
  const web = s.members.find((m) => m.domain) ?? s.members.find((m) => m.ports?.length) ?? s.members[0];
  return address(web);
}

/** The service whose address the app answers on, for "open" links. */
export const stackDomain = (s: Stack) => s.members.find((m) => m.domain)?.domain;

/** The newest deploy across the services: when and by whom. */
export function stackDeployed(s: Stack): { at: string; by: string } {
  let at = "";
  let by = "";
  for (const m of s.members) {
    const t = m.latest_at || m.since;
    if (t && (!at || Date.parse(t) > Date.parse(at))) {
      at = t;
      by = m.deployed_by ?? "";
    }
  }
  return { at, by };
}

/** The previews of the app `name`, one stack per preview, newest first. */
export function previewsOf(apps: AppStatus[], name: string): Stack[] {
  return stacks(apps.filter((a) => a.preview && stackKey(a) === `${name}--${a.preview}`)).sort((x, y) =>
    (y.members[0].since ?? "").localeCompare(x.members[0].since ?? ""),
  );
}
